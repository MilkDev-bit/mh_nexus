//! Base de datos desechable para pruebas de aislamiento.
//!
//! Requiere `MH_TEST_ADMIN_URL` apuntando a un PostgreSQL 16+ de pruebas
//! con un rol administrativo (puede crear bases y roles). Cada prueba crea
//! su propia base `mh_test_<uuid>`, aplica migraciones como administrador y
//! se conecta como `mh_app_test`, un rol de login que solo es miembro de
//! `mh_app_rw` (sin BYPASSRLS, no dueño). Todos los datos son ficticios.

use crate::{connect, migrate, DbError};
use mh_core::{CompanyId, UserId};
use sha2_shim::sha256;
use sqlx::postgres::{PgConnectOptions, PgPool};
use sqlx::ConnectOptions;
use std::str::FromStr;
use uuid::Uuid;

pub const APP_TEST_ROLE: &str = "mh_app_test";
const APP_TEST_PASSWORD: &str = "solo-pruebas-locales";
/// Rol de login del worker de indexación (miembro de `mh_worker_rw`).
pub const WORKER_TEST_ROLE: &str = "mh_worker_test";

/// Tres razones sociales ficticias, con la estructura real descrita.
#[derive(Debug, Clone)]
pub struct Seed {
    pub mh: CompanyId,
    pub mjgv: CompanyId,
    pub cfn: CompanyId,
    /// Miembro de MH (sales + CAN_VIEW_PROFITABILITY) y de MJGV (operations).
    pub ana: UserId,
    /// Miembro solo de MH (operations).
    pub beto: UserId,
    /// Miembro de CFN; su membresía en MH está revocada.
    pub carla: UserId,
    /// Compras en MH (crea OC).
    pub dana: UserId,
    /// Compras en MH (aprueba OC de otros).
    pub eli: UserId,
    /// Admin de MH (llaves de conectores).
    pub fer: UserId,
    /// Facturación en MH (CFDI de ingresos y cobranza).
    pub gil: UserId,
    /// Contabilidad en MH (pólizas y conciliación bancaria).
    pub hugo: UserId,
    /// RH (nómina) en MH.
    pub iris: UserId,
    pub ana_token: String,
    pub beto_token: String,
    pub carla_token: String,
    pub dana_token: String,
    pub eli_token: String,
    pub fer_token: String,
    pub gil_token: String,
    pub hugo_token: String,
    pub iris_token: String,
    pub expired_token: String,
}

pub struct TestDb {
    pub name: String,
    pub admin: PgPool,
    pub app: PgPool,
    /// Conexión como worker de indexación RAG (sin acceso al resto del ERP).
    pub worker: PgPool,
    pub seed: Seed,
    root: PgPool,
}

fn admin_url() -> String {
    std::env::var("MH_TEST_ADMIN_URL").unwrap_or_else(|_| {
        panic!(
            "Define MH_TEST_ADMIN_URL (p. ej. postgres://mh_admin:admin@127.0.0.1:5433/postgres). \
             `docker compose up -d postgres` levanta uno local."
        )
    })
}

impl TestDb {
    pub async fn new() -> Result<Self, DbError> {
        let root_opts = PgConnectOptions::from_str(&admin_url())?;
        let root = connect(root_opts.to_url_lossy().as_str(), 2).await?;
        let name = format!("mh_test_{}", Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE DATABASE {name}"))
            .execute(&root)
            .await?;

        let admin = connect(root_opts.clone().database(&name).to_url_lossy().as_str(), 4).await?;
        migrate(&admin).await?;

        // Rol de login para la app: global al clúster, idempotente.
        sqlx::raw_sql(&format!(
            "DO $$ BEGIN
               IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{APP_TEST_ROLE}') THEN
                 CREATE ROLE {APP_TEST_ROLE} LOGIN PASSWORD '{APP_TEST_PASSWORD}'
                   NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE IN ROLE mh_app_rw;
               END IF;
             EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL;
             END $$;"
        ))
        .execute(&admin)
        .await?;
        sqlx::query(&format!("GRANT CONNECT ON DATABASE {name} TO mh_app_rw"))
            .execute(&admin)
            .await?;
        sqlx::raw_sql(&format!(
            "DO $$ BEGIN
               IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{WORKER_TEST_ROLE}') THEN
                 CREATE ROLE {WORKER_TEST_ROLE} LOGIN PASSWORD '{APP_TEST_PASSWORD}'
                   NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE IN ROLE mh_worker_rw;
               END IF;
             EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL;
             END $$;"
        ))
        .execute(&admin)
        .await?;
        sqlx::query(&format!("GRANT CONNECT ON DATABASE {name} TO mh_worker_rw"))
            .execute(&admin)
            .await?;

        let app_opts = root_opts
            .clone()
            .database(&name)
            .username(APP_TEST_ROLE)
            .password(APP_TEST_PASSWORD);
        let app = connect(app_opts.to_url_lossy().as_str(), 4).await?;
        let worker_opts = root_opts
            .clone()
            .database(&name)
            .username(WORKER_TEST_ROLE)
            .password(APP_TEST_PASSWORD);
        let worker = connect(worker_opts.to_url_lossy().as_str(), 2).await?;

        let seed = seed(&admin).await?;
        Ok(Self {
            name,
            admin,
            app,
            worker,
            seed,
            root,
        })
    }

    /// URL de conexión del rol de aplicación (para levantar la API en e2e).
    pub fn app_url(&self) -> String {
        self.app.connect_options().to_url_lossy().to_string()
    }

    /// Cierra conexiones y borra la base.
    pub async fn drop(self) {
        self.app.close().await;
        self.worker.close().await;
        self.admin.close().await;
        let _ = sqlx::query(&format!(
            "DROP DATABASE IF EXISTS {} WITH (FORCE)",
            self.name
        ))
        .execute(&self.root)
        .await;
        self.root.close().await;
    }
}

/// Borra una base de pruebas por nombre (usado por `mh-dev-seed --drop`).
pub async fn drop_database(name: &str) -> Result<(), DbError> {
    let root = connect(&admin_url(), 1).await?;
    sqlx::query(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
        .execute(&root)
        .await?;
    root.close().await;
    Ok(())
}

/// Inserta datos ficticios como administrador (sin RLS).
async fn seed(admin: &PgPool) -> Result<Seed, DbError> {
    let (mh, mjgv, cfn) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let (ana, beto, carla) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let (dana, eli, fer) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let gil = Uuid::new_v4();
    let hugo = Uuid::new_v4();
    let iris = Uuid::new_v4();

    let mut tx = admin.begin().await?;
    for (cid, kind, name, rfc, regime, color) in [
        (
            mh,
            "moral",
            "MH Soluciones Empresariales (ficticia)",
            "MSE150301AB1",
            "601",
            "#14B8A6",
        ),
        (
            mjgv,
            "fisica",
            "María José González Velázquez (ficticia)",
            "GOVM900215XY9",
            "612",
            "#A855F7",
        ),
        (
            cfn,
            "moral",
            "Constructora Ficticia del Norte",
            "CFN180710Q42",
            "601",
            "#F59E0B",
        ),
    ] {
        sqlx::query(
            "INSERT INTO mh.companies (id, person_kind, legal_name, rfc, tax_regime, postal_code, badge_color)
             VALUES ($1, $2, $3, $4, $5, '64000', $6)",
        )
        .bind(cid).bind(kind).bind(name).bind(rfc).bind(regime).bind(color)
        .execute(&mut *tx).await?;
    }
    for (uid, email) in [
        (ana, "ana@ejemplo.test"),
        (beto, "beto@ejemplo.test"),
        (carla, "carla@ejemplo.test"),
        (dana, "dana@ejemplo.test"),
        (eli, "eli@ejemplo.test"),
        (fer, "fer@ejemplo.test"),
        (gil, "gil@ejemplo.test"),
        (hugo, "hugo@ejemplo.test"),
        (iris, "iris@ejemplo.test"),
    ] {
        sqlx::query("INSERT INTO mh.users (id, email, display_name) VALUES ($1, $2, $2)")
            .bind(uid)
            .bind(email)
            .execute(&mut *tx)
            .await?;
    }
    for (cid, uid, role, perms, revoked) in [
        (mh, ana, "sales", vec!["CAN_VIEW_PROFITABILITY"], false),
        (mjgv, ana, "operations", vec![], false),
        (mh, beto, "operations", vec![], false),
        (cfn, carla, "admin", vec!["CAN_VIEW_PROFITABILITY"], false),
        (mh, carla, "sales", vec![], true),
        (mh, dana, "purchasing", vec![], false),
        (mh, eli, "purchasing", vec![], false),
        (mh, fer, "admin", vec![], false),
        (mh, gil, "billing", vec![], false),
        (mh, hugo, "accounting", vec![], false),
        (mh, iris, "hr", vec![], false),
    ] {
        sqlx::query(
            "INSERT INTO mh.user_company_roles (company_id, user_id, role, permissions, revoked_at)
             VALUES ($1, $2, $3, $4, CASE WHEN $5 THEN now() END)",
        )
        .bind(cid)
        .bind(uid)
        .bind(role)
        .bind(perms)
        .bind(revoked)
        .execute(&mut *tx)
        .await?;
    }

    // Una cadena cliente → cotización → OV → obra → explosión por empresa.
    // Se fija el contexto de cada empresa porque los triggers (folio,
    // auditoría) dependen de él, igual que en producción.
    for (cid, tag, actor) in [(mh, "MH", ana), (mjgv, "MJGV", ana), (cfn, "CFN", carla)] {
        sqlx::query(
            "SELECT set_config('app.current_company_id', $1, true), set_config('app.current_user_id', $2, true)",
        )
        .bind(cid.to_string()).bind(actor.to_string())
        .execute(&mut *tx).await?;
        let customer = Uuid::new_v4();
        let so = Uuid::new_v4();
        let project = Uuid::new_v4();
        let product = Uuid::new_v4();
        // Datos fiscales ficticios del cliente (RFC con formato válido, no real).
        sqlx::query(
            "INSERT INTO mh.parties (company_id, id, is_customer, legal_name, rfc, tax_regime, postal_code)
             VALUES ($1,$2,true,$3,'CFI010101AB1','601','64000')",
        )
        .bind(cid).bind(customer).bind(format!("Cliente {tag}")).execute(&mut *tx).await?;
        sqlx::query(
            "INSERT INTO mh.parties (company_id, is_supplier, legal_name, rfc) VALUES ($1,true,$2,'PFI200101AA1')",
        )
        .bind(cid).bind(format!("Proveedor {tag}")).execute(&mut *tx).await?;
        sqlx::query(
            "INSERT INTO mh.sales_orders (company_id, id, customer_id, nombre_proyecto_obra)
             VALUES ($1,$2,$3,$4)",
        )
        .bind(cid)
        .bind(so)
        .bind(customer)
        .bind(format!("Obra {tag}"))
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO mh.sales_order_lines (company_id, order_id, description, quantity, unit_price)
             VALUES ($1,$2,'Obra civil a precio alzado','1','150000.00')",
        )
        .bind(cid).bind(so).execute(&mut *tx).await?;
        sqlx::query(
            "UPDATE mh.sales_orders SET status = 'sale_order' WHERE company_id = $1 AND id = $2",
        )
        .bind(cid)
        .bind(so)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO mh.projects (company_id, id, external_obra_id, name, sales_order_id, contract_amount)
             VALUES ($1,$2,$3,$4,$5,'150000.00')",
        )
        .bind(cid).bind(project).bind(format!("OBRA-{tag}-1")).bind(format!("Obra {tag}")).bind(so)
        .execute(&mut *tx).await?;
        sqlx::query("INSERT INTO mh.products (company_id, id, sku, name, unit) VALUES ($1,$2,'CEM-50','Cemento 50 kg','saco')")
            .bind(cid).bind(product).execute(&mut *tx).await?;
        sqlx::query(
            "INSERT INTO mh.project_budget_lines (company_id, project_id, product_id, description, unit, quantity, unit_cost)
             VALUES ($1,$2,$3,'Cemento 50 kg','saco','12.5','184.32')",
        )
        .bind(cid).bind(project).bind(product).execute(&mut *tx).await?;
    }
    sqlx::query(
        "SELECT set_config('app.current_company_id', '', true), set_config('app.current_user_id', '', true)",
    )
    .execute(&mut *tx).await?;

    let tok = |who: &str| format!("tok-{who}-{}", Uuid::new_v4().simple());
    let (ana_token, beto_token, carla_token, expired_token) =
        (tok("ana"), tok("beto"), tok("carla"), tok("old"));
    let (dana_token, eli_token, fer_token) = (tok("dana"), tok("eli"), tok("fer"));
    let gil_token = tok("gil");
    let hugo_token = tok("hugo");
    let iris_token = tok("iris");
    for (t, uid, expired) in [
        (&dana_token, dana, false),
        (&eli_token, eli, false),
        (&fer_token, fer, false),
        (&gil_token, gil, false),
        (&hugo_token, hugo, false),
        (&iris_token, iris, false),
        (&ana_token, ana, false),
        (&beto_token, beto, false),
        (&carla_token, carla, false),
        (&expired_token, ana, true),
    ] {
        sqlx::query(
            "INSERT INTO mh.sessions (token_hash, user_id, created_at, expires_at)
             VALUES ($1, $2,
                     CASE WHEN $3 THEN now() - interval '2 days' ELSE now() END,
                     CASE WHEN $3 THEN now() - interval '1 day' ELSE now() + interval '8 hours' END)",
        )
        .bind(sha256(t.as_bytes())).bind(uid).bind(expired)
        .execute(&mut *tx).await?;
    }
    tx.commit().await?;

    Ok(Seed {
        mh: CompanyId(mh),
        mjgv: CompanyId(mjgv),
        cfn: CompanyId(cfn),
        ana: UserId(ana),
        beto: UserId(beto),
        carla: UserId(carla),
        dana: UserId(dana),
        eli: UserId(eli),
        fer: UserId(fer),
        gil: UserId(gil),
        hugo: UserId(hugo),
        iris: UserId(iris),
        ana_token,
        beto_token,
        carla_token,
        dana_token,
        eli_token,
        fer_token,
        gil_token,
        hugo_token,
        iris_token,
        expired_token,
    })
}

mod sha2_shim {
    use sha2::{Digest, Sha256};
    pub fn sha256(b: &[u8]) -> Vec<u8> {
        Sha256::digest(b).to_vec()
    }
}
