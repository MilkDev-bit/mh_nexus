//! identity-api: gateway público. Autentica, resuelve la razón social activa
//! (`X-Company-Id`) y valida membresía vigente antes de tocar cualquier dato.

pub mod accounting_routes;
pub mod auth_routes;
pub mod connector_routes;
pub mod context;
pub mod error;
pub mod invoicing_routes;
pub mod messaging_routes;
pub mod odoo_routes;
pub mod payroll_routes;
pub mod profitability_routes;
pub mod purchase_routes;
pub mod rag_routes;
pub mod routes;
pub mod sales_routes;

use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, patch, post};
use axum::Router;
use mh_auth::AuthKey;
use mh_connectors::MasterKey;
use mh_invoicing::pac::Pac;
use sqlx::PgPool;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    /// Llave maestra de conectores (`MH_CONNECTOR_MASTER_KEY`). Sin ella los
    /// webhooks y el alta de llaves responden 503.
    pub connector_key: Option<Arc<MasterKey>>,
    /// PAC de timbrado (`MH_PAC_MODE`). Sin él, timbrar/cancelar responde 503.
    pub pac: Option<Pac>,
    /// Llave del secreto TOTP (`MH_AUTH_MASTER_KEY`). Sin ella el alta y la
    /// verificación del segundo factor responden 503.
    pub auth_key: Option<Arc<AuthKey>>,
    /// Documentos y asistente (proveedores simulados si faltan llaves).
    pub rag: Arc<RagState>,
    /// Avisos de mensajería en tiempo real (memoria o Redis).
    pub hub: mh_messaging::hub::Hub,
}

pub struct RagState {
    pub assistant: mh_rag::assistant::Assistant,
    /// Broker de Celery (`REDIS_BROKER_URL`).
    pub broker: Option<mh_rag::queue::Broker>,
    /// Solo desarrollo: indexa en el proceso con un pool del rol worker.
    pub inline_worker: Option<PgPool>,
    /// Originales: R2 (`R2_*`) o la base de datos.
    pub store: mh_rag::storage::ObjectStore,
}

impl RagState {
    /// Sin Redis ni llaves: caché apagada, proveedores simulados.
    pub fn simulated() -> Self {
        Self {
            assistant: mh_rag::assistant::Assistant {
                cache: mh_rag::cache::Cache::disabled(
                    mh_rag::EnvName::parse("dev").unwrap_or_else(|| unreachable!()),
                ),
                embedder: mh_rag::embed::Embedder::Simulated,
                provider: mh_rag::llm::ChatProvider::Simulated,
            },
            broker: None,
            inline_worker: None,
            store: mh_rag::storage::ObjectStore::Database,
        }
    }
}

impl AppState {
    pub fn new(pool: PgPool, connector_key: Option<MasterKey>) -> Self {
        Self {
            pool,
            connector_key: connector_key.map(Arc::new),
            pac: None,
            auth_key: None,
            rag: Arc::new(RagState::simulated()),
            hub: mh_messaging::hub::Hub::local(),
        }
    }

    pub fn with_hub(mut self, hub: mh_messaging::hub::Hub) -> Self {
        self.hub = hub;
        self
    }

    pub fn with_rag(mut self, rag: RagState) -> Self {
        self.rag = Arc::new(rag);
        self
    }

    pub fn with_auth_key(mut self, key: Option<AuthKey>) -> Self {
        self.auth_key = key.map(Arc::new);
        self
    }

    pub fn with_pac(mut self, pac: Option<Pac>) -> Self {
        self.pac = pac;
        self
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(routes::healthz))
        .route("/readyz", get(routes::readyz))
        .route("/api/v1/auth/login", post(auth_routes::login))
        .route("/api/v1/auth/password", post(auth_routes::change_password))
        .route("/api/v1/auth/mfa/enroll", post(auth_routes::enroll_start))
        .route("/api/v1/auth/mfa", post(auth_routes::finish))
        .route("/api/v1/auth/logout", post(auth_routes::logout))
        .route("/api/v1/me", get(auth_routes::me))
        .route(
            "/api/v1/admin/users",
            get(auth_routes::members).post(auth_routes::create_user),
        )
        .route(
            "/api/v1/admin/users/{id}/roles/{role}/revoke",
            post(auth_routes::revoke_role),
        )
        .route("/api/v1/me/companies", get(routes::my_companies))
        .route("/api/v1/ws", get(messaging_routes::ws))
        .route(
            "/api/v1/accounting/accounts",
            get(accounting_routes::accounts).post(accounting_routes::create_account),
        )
        .route(
            "/api/v1/accounting/accounts/base",
            post(accounting_routes::load_base_chart),
        )
        .route(
            "/api/v1/accounting/accounts/{id}",
            patch(accounting_routes::update_account),
        )
        .route(
            "/api/v1/accounting/periods",
            get(accounting_routes::list_periods),
        )
        .route(
            "/api/v1/accounting/periods/{year}/{month}/close",
            post(accounting_routes::close_period),
        )
        .route(
            "/api/v1/accounting/periods/{year}/{month}/reopen",
            post(accounting_routes::reopen_period),
        )
        .route(
            "/api/v1/accounting/entries",
            get(accounting_routes::list_entries).post(accounting_routes::create_entry),
        )
        .route(
            "/api/v1/accounting/entries/{id}",
            get(accounting_routes::get_entry)
                .put(accounting_routes::update_entry)
                .delete(accounting_routes::delete_entry),
        )
        .route(
            "/api/v1/accounting/entries/{id}/post",
            post(accounting_routes::post_entry),
        )
        .route(
            "/api/v1/accounting/entries/{id}/reverse",
            post(accounting_routes::reverse_entry),
        )
        .route(
            "/api/v1/accounting/trial-balance",
            get(accounting_routes::trial_balance),
        )
        .route(
            "/api/v1/banks/accounts",
            get(accounting_routes::bank_accounts).post(accounting_routes::create_bank_account),
        )
        .route(
            "/api/v1/banks/accounts/{id}/import",
            post(accounting_routes::import_statement).layer(DefaultBodyLimit::max(
                mh_accounting::banks::MAX_CSV_BYTES + 1024,
            )),
        )
        .route(
            "/api/v1/banks/accounts/{id}/lines",
            get(accounting_routes::statement_lines),
        )
        .route(
            "/api/v1/banks/lines/{id}/candidates",
            get(accounting_routes::candidates),
        )
        .route(
            "/api/v1/banks/lines/{id}/match",
            post(accounting_routes::match_line),
        )
        .route(
            "/api/v1/banks/lines/{id}/ignore",
            post(accounting_routes::ignore_line),
        )
        .route(
            "/api/v1/banks/lines/{id}/reopen",
            post(accounting_routes::reopen_line),
        )
        .route(
            "/api/v1/banks/lines/{id}/entry",
            post(accounting_routes::entry_from_line),
        )
        .route(
            "/api/v1/payroll/receipts/import",
            post(payroll_routes::import).layer(DefaultBodyLimit::max(
                mh_payroll::cfdi_nomina::MAX_XML_BYTES + 1024,
            )),
        )
        .route("/api/v1/payroll/runs", get(payroll_routes::runs))
        .route("/api/v1/payroll/runs/{id}", get(payroll_routes::run))
        .route(
            "/api/v1/payroll/runs/{id}/receipts",
            get(payroll_routes::receipts),
        )
        .route(
            "/api/v1/payroll/runs/{id}/control",
            patch(payroll_routes::control_net),
        )
        .route(
            "/api/v1/payroll/runs/{id}/entry",
            post(payroll_routes::entry),
        )
        .route(
            "/api/v1/payroll/receipts/{id}/lines",
            get(payroll_routes::receipt_lines),
        )
        .route(
            "/api/v1/payroll/receipts/{id}/cancel",
            post(payroll_routes::cancel_receipt),
        )
        .route(
            "/api/v1/payroll/receipts/{id}/allocations",
            get(payroll_routes::allocations).post(payroll_routes::set_allocations),
        )
        .route(
            "/api/v1/payroll/runs/{id}/allocations",
            get(payroll_routes::run_allocations).post(payroll_routes::allocate_run),
        )
        .route(
            "/api/v1/odoo/batches",
            get(odoo_routes::batches)
                .post(odoo_routes::stage)
                .layer(DefaultBodyLimit::max(
                    mh_odoo::package::MAX_PACKAGE_BYTES + 1024,
                )),
        )
        .route("/api/v1/odoo/batches/{id}", get(odoo_routes::batch))
        .route(
            "/api/v1/odoo/batches/{id}/records",
            get(odoo_routes::records),
        )
        .route(
            "/api/v1/odoo/batches/{id}/links",
            patch(odoo_routes::set_link),
        )
        .route(
            "/api/v1/odoo/batches/{id}/commit",
            post(odoo_routes::commit),
        )
        .route(
            "/api/v1/odoo/batches/{id}/discard",
            post(odoo_routes::discard),
        )
        .route(
            "/api/v1/odoo/historical-invoices",
            get(odoo_routes::historical_invoices),
        )
        .route(
            "/api/v1/odoo/historical-invoices/{id}",
            patch(odoo_routes::relink_invoice),
        )
        .route("/api/v1/messaging/people", get(messaging_routes::people))
        .route(
            "/api/v1/conversations",
            get(messaging_routes::list).post(messaging_routes::open),
        )
        .route("/api/v1/conversations/{id}", get(messaging_routes::get))
        .route(
            "/api/v1/conversations/{id}/members",
            get(messaging_routes::members).post(messaging_routes::add_members),
        )
        .route(
            "/api/v1/conversations/{id}/members/{user}",
            delete(messaging_routes::remove_member),
        )
        .route(
            "/api/v1/conversations/{id}/messages",
            get(messaging_routes::messages)
                .post(messaging_routes::send)
                .layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            "/api/v1/conversations/{id}/read",
            post(messaging_routes::mark_read),
        )
        .route(
            "/api/v1/messages/{id}/retract",
            post(messaging_routes::retract),
        )
        .route("/api/v1/context", get(routes::active_context))
        .route(
            "/api/v1/projects",
            get(routes::list_projects).post(sales_routes::create_project),
        )
        .route(
            "/api/v1/projects/{id}/stage",
            patch(sales_routes::move_stage),
        )
        .route(
            "/api/v1/projects/{id}/budget-lines",
            get(sales_routes::explosion).post(sales_routes::add_budget_line),
        )
        .route(
            "/api/v1/projects/{id}/budget-lines/{line}",
            patch(sales_routes::update_budget_line).delete(sales_routes::delete_budget_line),
        )
        .route(
            "/api/v1/parties",
            get(sales_routes::list_parties).post(sales_routes::create_party),
        )
        .route(
            "/api/v1/products",
            get(sales_routes::list_products).post(sales_routes::create_product),
        )
        .route(
            "/api/v1/sales/orders",
            get(sales_routes::list_orders).post(sales_routes::create_order),
        )
        .route("/api/v1/sales/orders/{id}", get(sales_routes::get_order))
        .route(
            "/api/v1/sales/orders/{id}/lines",
            post(sales_routes::add_order_line),
        )
        .route(
            "/api/v1/sales/orders/{id}/lines/{line}",
            delete(sales_routes::delete_order_line),
        )
        .route(
            "/api/v1/sales/orders/{id}/actions",
            post(sales_routes::order_action),
        )
        .route(
            "/api/v1/purchases/orders",
            get(purchase_routes::list).post(purchase_routes::create),
        )
        .route("/api/v1/purchases/orders/{id}", get(purchase_routes::get))
        .route(
            "/api/v1/purchases/orders/{id}/actions",
            post(purchase_routes::action),
        )
        .route(
            "/api/v1/purchases/orders/{id}/receipts",
            post(purchase_routes::receive),
        )
        .route(
            "/api/v1/purchases/orders/{id}/invoices",
            post(purchase_routes::upload_invoice).layer(DefaultBodyLimit::max(2 * 1024 * 1024)),
        )
        .route(
            "/api/v1/projects/{id}/requisitions",
            post(purchase_routes::requisition),
        )
        .route(
            "/api/v1/projects/{id}/execution",
            get(purchase_routes::execution),
        )
        .route(
            "/api/v1/stock-movements",
            post(purchase_routes::stock_movement),
        )
        .route(
            "/api/v1/webhooks/inbound",
            post(connector_routes::inbound).layer(DefaultBodyLimit::max(mh_connectors::MAX_BODY)),
        )
        .route(
            "/api/v1/connectors/keys",
            get(connector_routes::list_keys).post(connector_routes::create_key),
        )
        .route(
            "/api/v1/connectors/keys/{id}/revoke",
            post(connector_routes::revoke_key),
        )
        .route("/api/v1/connectors/inbox", get(connector_routes::inbox))
        .route(
            "/api/v1/connectors/inbox/{id}/retry",
            post(connector_routes::retry),
        )
        .route("/api/v1/connectors/outbox", get(connector_routes::outbox))
        .route("/api/v1/profitability", get(profitability_routes::list))
        .route(
            "/api/v1/projects/{id}/profitability",
            get(profitability_routes::detail),
        )
        .route(
            "/api/v1/projects/{id}/expenses",
            get(profitability_routes::list_expenses).post(profitability_routes::create_expense),
        )
        .route(
            "/api/v1/expenses/{id}/cancel",
            post(profitability_routes::cancel_expense),
        )
        .route(
            "/api/v1/invoicing/catalogs",
            get(invoicing_routes::catalogs),
        )
        .route("/api/v1/invoices", get(invoicing_routes::list))
        .route("/api/v1/invoices/{id}", get(invoicing_routes::get))
        .route("/api/v1/invoices/{id}/stamp", post(invoicing_routes::stamp))
        .route(
            "/api/v1/invoices/{id}/discard",
            post(invoicing_routes::discard),
        )
        .route(
            "/api/v1/invoices/{id}/cancel",
            post(invoicing_routes::cancel),
        )
        .route("/api/v1/invoices/{id}/xml", get(invoicing_routes::xml))
        .route(
            "/api/v1/sales/orders/{id}/invoices",
            get(invoicing_routes::invoiceable).post(invoicing_routes::create),
        )
        .route(
            "/api/v1/payments",
            get(invoicing_routes::list_payments).post(invoicing_routes::create_payment),
        )
        .route("/api/v1/payments/{id}", get(invoicing_routes::get_payment))
        .route(
            "/api/v1/payments/{id}/rep",
            post(invoicing_routes::stamp_rep),
        )
        .route(
            "/api/v1/payments/{id}/cancel",
            post(invoicing_routes::cancel_payment),
        )
        .route(
            "/api/v1/payments/{id}/rep/xml",
            get(invoicing_routes::rep_xml),
        )
        .route("/api/v1/assistant/status", get(rag_routes::status))
        .route("/api/v1/assistant/ask", post(rag_routes::ask))
        .route("/api/v1/assistant/history", get(rag_routes::history))
        .route(
            "/api/v1/documents",
            get(rag_routes::list)
                .post(rag_routes::upload)
                .layer(DefaultBodyLimit::max(rag_routes::UPLOAD_BODY_LIMIT)),
        )
        .route("/api/v1/documents/{id}/archive", post(rag_routes::archive))
        .route("/api/v1/documents/{id}/reindex", post(rag_routes::reindex))
        .route(
            "/api/v1/projects/{id}/members",
            get(rag_routes::list_members).post(rag_routes::add_member),
        )
        .route(
            "/api/v1/projects/{id}/members/{user}",
            delete(rag_routes::remove_member),
        )
        // Límite general de cuerpo: 256 KiB (el XML tiene su propio límite).
        .layer(DefaultBodyLimit::max(256 * 1024))
        .with_state(state)
}
