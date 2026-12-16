use crate::context::{Authenticated, CompanyContext};
use crate::error::ApiError;
use crate::AppState;
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use rust_decimal::Decimal;
use serde::Serialize;
use uuid::Uuid;

pub async fn healthz() -> &'static str {
    "ok"
}

pub async fn readyz(State(s): State<AppState>) -> StatusCode {
    match sqlx::query("SELECT 1").execute(&s.pool).await {
        Ok(_) => StatusCode::OK,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

#[derive(Serialize, sqlx::FromRow)]
pub struct CompanyBadge {
    pub id: Uuid,
    pub legal_name: String,
    pub rfc: String,
    pub badge_color: String,
}

/// Razones sociales donde el usuario tiene membresía vigente (selector).
pub async fn my_companies(
    State(s): State<AppState>,
    auth: Authenticated,
) -> Result<Json<Vec<CompanyBadge>>, ApiError> {
    let mut tx = mh_db::begin_user_tx(&s.pool, auth.user).await?;
    let rows = sqlx::query_as::<_, CompanyBadge>(
        "SELECT id, legal_name, rfc::text AS rfc, badge_color::text AS badge_color
         FROM mh.companies ORDER BY legal_name",
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(rows))
}

#[derive(Serialize)]
pub struct ActiveContext {
    pub company_id: Uuid,
    pub user_id: Uuid,
    pub roles: Vec<mh_core::Role>,
    pub permissions: Vec<mh_core::Permission>,
}

pub async fn active_context(ctx: CompanyContext) -> Json<ActiveContext> {
    Json(ActiveContext {
        company_id: ctx.company.0,
        user_id: ctx.user.0,
        roles: ctx.membership.roles,
        permissions: ctx.membership.permissions,
    })
}

#[derive(Serialize, sqlx::FromRow)]
pub struct ProjectRow {
    pub id: Uuid,
    pub name: String,
    pub stage: String,
    pub status: String,
    pub external_obra_id: Option<String>,
    pub sales_order_folio: Option<String>,
    pub sales_order_id: Option<Uuid>,
    pub currency_id: String,
    /// Decimal serializado como cadena.
    pub contract_amount: Decimal,
    /// Costo presupuestado: `null` si el usuario no puede ver costos.
    pub budget_total: Option<Decimal>,
    pub row_version: i64,
}

/// Tablero de obras de la razón social activa (vista Kanban).
pub async fn list_projects(mut ctx: CompanyContext) -> Result<Json<Vec<ProjectRow>>, ApiError> {
    let m = &ctx.membership;
    let costs = m.has_any_role(&[mh_core::Role::Purchasing])
        || m.has(mh_core::Permission::ViewProfitability);
    let rows = sqlx::query_as::<_, ProjectRow>(
        "SELECT p.id, p.name, p.stage, p.status, p.external_obra_id,
                so.folio AS sales_order_folio, p.sales_order_id, p.currency_id::text AS currency_id,
                p.contract_amount::numeric AS contract_amount, p.row_version,
                CASE WHEN $1 THEN
                  coalesce((SELECT sum(b.subtotal) FROM mh.project_budget_lines b
                            WHERE b.company_id = p.company_id AND b.project_id = p.id), 0)
                END AS budget_total
         FROM mh.projects p
         LEFT JOIN mh.sales_orders so
           ON so.company_id = p.company_id AND so.id = p.sales_order_id
         ORDER BY p.created_at DESC",
    )
    .bind(costs)
    .fetch_all(&mut *ctx.tx)
    .await?;
    ctx.tx.commit().await?;
    Ok(Json(rows))
}
