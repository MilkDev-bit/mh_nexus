//! Pruebas de aislamiento entre razones sociales (RLS forzado).
//!
//! Todas las consultas se ejecutan con el rol de aplicación `mh_app_test`
//! (no dueño, sin BYPASSRLS), salvo cuando se indica `admin`.

use mh_core::{CompanyId, Permission, UserId};
use mh_db::testing::TestDb;
use mh_db::{begin_company_tx, begin_user_tx, load_membership, resolve_session};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use sqlx::Row;
use uuid::Uuid;

type R = anyhow::Result<()>;

/// Tablas operativas con company_id (todas deben estar aisladas).
const TENANT_TABLES: &[&str] = &[
    "companies",
    "user_company_roles",
    "company_sequences",
    "audit_log",
    "parties",
    "products",
    "sales_orders",
    "projects",
    "project_budget_lines",
    "sales_order_lines",
    "purchase_orders",
    "purchase_order_lines",
    "purchase_receipts",
    "stock_movements",
    "supplier_invoices",
    "connector_keys",
    "inbox_events",
    "outbox_events",
    "project_expenses",
    "invoices",
    "invoice_lines",
    "customer_payments",
    "payment_allocations",
];

fn sqlstate(e: &sqlx::Error) -> Option<String> {
    e.as_database_error()
        .and_then(|d| d.code())
        .map(|c| c.into_owned())
}

async fn count(tx: &mut mh_db::Tx, table: &str) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar(&format!("SELECT count(*) FROM mh.{table}"))
            .fetch_one(&mut **tx)
            .await?,
    )
}

async fn distinct_companies(tx: &mut mh_db::Tx, table: &str) -> anyhow::Result<Vec<Uuid>> {
    Ok(
        sqlx::query_scalar(&format!("SELECT DISTINCT company_id FROM mh.{table}"))
            .fetch_all(&mut **tx)
            .await?,
    )
}

#[tokio::test]
async fn app_role_is_not_owner_nor_bypassrls() -> R {
    let db = TestDb::new().await?;
    let row = sqlx::query(
        "SELECT rolsuper, rolbypassrls,
                pg_has_role(current_user, 'mh_owner', 'MEMBER') AS is_owner_member
         FROM pg_roles WHERE rolname = current_user",
    )
    .fetch_one(&db.app)
    .await?;
    assert!(!row.get::<bool, _>("rolsuper"));
    assert!(!row.get::<bool, _>("rolbypassrls"));
    assert!(!row.get::<bool, _>("is_owner_member"));
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn every_company_table_has_forced_rls_and_policy() -> R {
    let db = TestDb::new().await?;
    let rows: Vec<(String, bool, bool, i64, String)> = sqlx::query_as(
        "SELECT c.relname::text, c.relrowsecurity, c.relforcerowsecurity,
                (SELECT count(*) FROM pg_policy p WHERE p.polrelid = c.oid),
                pg_get_userbyid(c.relowner)::text
         FROM pg_class c
         JOIN pg_namespace n ON n.oid = c.relnamespace
         JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'company_id' AND NOT a.attisdropped
         WHERE n.nspname = 'mh' AND c.relkind = 'r'
         ORDER BY 1",
    )
    .fetch_all(&db.admin)
    .await?;
    let names: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    for t in TENANT_TABLES {
        assert!(names.contains(t), "falta tabla {t}");
    }
    for (name, rls, force, policies, owner) in &rows {
        assert!(*rls && *force, "{name} sin RLS forzada");
        assert!(*policies > 0, "{name} sin política");
        assert_eq!(owner, "mh_owner", "{name} con dueño inesperado");
    }
    // Todas las columnas company_id son NOT NULL.
    let nullable: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.columns c
         JOIN information_schema.tables t USING (table_schema, table_name)
         WHERE c.table_schema = 'mh' AND c.column_name = 'company_id' AND c.is_nullable = 'YES'
           AND t.table_type = 'BASE TABLE'",
    )
    .fetch_one(&db.admin)
    .await?;
    assert_eq!(nullable, 0);
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn without_context_nothing_is_visible_or_writable() -> R {
    let db = TestDb::new().await?;
    let mut tx = db.app.begin().await?;
    for t in TENANT_TABLES {
        assert_eq!(count(&mut tx, t).await?, 0, "{t} visible sin contexto");
    }
    let err = sqlx::query(
        "INSERT INTO mh.parties (company_id, is_customer, legal_name) VALUES ($1, true, 'X')",
    )
    .bind(db.seed.mh.0)
    .execute(&mut *tx)
    .await
    .expect_err("insert sin contexto debe fallar");
    assert_eq!(sqlstate(&err).as_deref(), Some("42501"));
    drop(tx);
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn each_company_sees_only_its_rows() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    for (company, user) in [(s.mh, s.ana), (s.mjgv, s.ana), (s.cfn, s.carla)] {
        let mut tx = begin_company_tx(&db.app, company, user).await?;
        for t in TENANT_TABLES {
            let seen = distinct_companies(&mut tx, t).await?;
            match *t {
                // companies y user_company_roles también muestran filas
                // propias del usuario (selector); se prueban aparte.
                "companies" | "user_company_roles" => {}
                // Tablas sin filas en la semilla: su aislamiento se prueba en
                // purchases_flow.rs, connectors_flow.rs e invoicing_flow.rs.
                "purchase_orders"
                | "purchase_order_lines"
                | "purchase_receipts"
                | "stock_movements"
                | "supplier_invoices"
                | "connector_keys"
                | "inbox_events"
                | "outbox_events"
                | "project_expenses"
                | "invoices"
                | "invoice_lines"
                | "customer_payments"
                | "payment_allocations" => assert!(seen.iter().all(|c| *c == company.0)),
                _ => assert_eq!(seen, vec![company.0], "{t} mezcla empresas"),
            }
        }
        tx.rollback().await?;
    }
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn cannot_insert_or_move_rows_into_another_company() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let mut tx = begin_company_tx(&db.app, s.mh, s.ana).await?;

    // INSERT apuntando a otra empresa.
    let err = sqlx::query(
        "INSERT INTO mh.parties (company_id, is_customer, legal_name) VALUES ($1, true, 'Intruso')",
    )
    .bind(s.mjgv.0)
    .execute(&mut *tx)
    .await
    .expect_err("RLS WITH CHECK debe rechazar");
    assert_eq!(sqlstate(&err).as_deref(), Some("42501"));
    tx.rollback().await?;

    // UPDATE que intenta mover una fila propia a otra empresa.
    let mut tx = begin_company_tx(&db.app, s.mh, s.ana).await?;
    let err = sqlx::query("UPDATE mh.parties SET company_id = $1")
        .bind(s.mjgv.0)
        .execute(&mut *tx)
        .await
        .expect_err("no se puede mover a otra empresa");
    assert_eq!(sqlstate(&err).as_deref(), Some("42501"));
    tx.rollback().await?;

    // UPDATE/DELETE sobre filas ajenas no afecta nada (invisibles).
    let mut tx = begin_company_tx(&db.app, s.mh, s.ana).await?;
    let n = sqlx::query("UPDATE mh.projects SET name = 'hackeado' WHERE company_id = $1")
        .bind(s.mjgv.0)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    assert_eq!(n, 0);
    let n = sqlx::query("DELETE FROM mh.project_budget_lines WHERE company_id = $1")
        .bind(s.mjgv.0)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    assert_eq!(n, 0);
    tx.commit().await?;

    let untouched: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mh.projects WHERE company_id = $1 AND name = 'hackeado'",
    )
    .bind(s.mjgv.0)
    .fetch_one(&db.admin)
    .await?;
    assert_eq!(untouched, 0);
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn composite_fks_block_cross_company_links_even_for_admin() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let mjgv_so: Uuid = sqlx::query_scalar("SELECT id FROM mh.sales_orders WHERE company_id = $1")
        .bind(s.mjgv.0)
        .fetch_one(&db.admin)
        .await?;
    // Proyecto de MH ligado a OV de MJGV: la FK compuesta lo impide.
    let err = sqlx::query(
        "INSERT INTO mh.projects (company_id, name, sales_order_id) VALUES ($1, 'Cruzado', $2)",
    )
    .bind(s.mh.0)
    .bind(mjgv_so)
    .execute(&db.admin)
    .await
    .expect_err("FK compuesta debe fallar");
    assert_eq!(sqlstate(&err).as_deref(), Some("23503"));
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn active_project_requires_sales_order() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let mut tx = begin_company_tx(&db.app, s.mh, s.ana).await?;
    let err = sqlx::query("INSERT INTO mh.projects (company_id, name) VALUES ($1, 'Sin OV')")
        .bind(s.mh.0)
        .execute(&mut *tx)
        .await
        .expect_err("proyecto activo sin OV");
    assert_eq!(sqlstate(&err).as_deref(), Some("23514"));
    tx.rollback().await?;

    // En borrador sí se permite (se liga antes de activarse).
    let mut tx = begin_company_tx(&db.app, s.mh, s.ana).await?;
    sqlx::query(
        "INSERT INTO mh.projects (company_id, name, status) VALUES ($1, 'Borrador', 'draft')",
    )
    .bind(s.mh.0)
    .execute(&mut *tx)
    .await?;
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn budget_subtotal_is_exact_decimal() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let mut tx = begin_company_tx(&db.app, s.mh, s.ana).await?;
    let sub: Decimal = sqlx::query_scalar("SELECT subtotal FROM mh.project_budget_lines")
        .fetch_one(&mut *tx)
        .await?;
    assert_eq!(sub, dec!(2304));
    assert_eq!(sub, mh_core::budget_line_subtotal(dec!(12.5), dec!(184.32)));
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn context_does_not_leak_between_pooled_transactions() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    // Pool de una sola conexión: garantiza que se reutiliza la misma.
    let opts = db.app.connect_options().as_ref().clone();
    let one = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await?;
    let mut tx = begin_company_tx(&one, s.mh, s.ana).await?;
    assert!(count(&mut tx, "projects").await? > 0);
    tx.commit().await?;

    let mut tx = one.begin().await?;
    let setting: Option<String> =
        sqlx::query_scalar("SELECT nullif(current_setting('app.current_company_id', true), '')")
            .fetch_one(&mut *tx)
            .await?;
    assert_eq!(setting, None, "el contexto sobrevivió a la transacción");
    assert_eq!(count(&mut tx, "projects").await?, 0);
    tx.rollback().await?;
    one.close().await;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn memberships_and_company_selector() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;

    // Selector: Ana ve MH y MJGV, nunca CFN.
    let mut tx = begin_user_tx(&db.app, s.ana).await?;
    let mut ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM mh.companies")
        .fetch_all(&mut *tx)
        .await?;
    ids.sort();
    let mut expected = vec![s.mh.0, s.mjgv.0];
    expected.sort();
    assert_eq!(ids, expected);
    // Ana solo ve sus propias membresías, no las de Beto ni Carla.
    let others: i64 =
        sqlx::query_scalar("SELECT count(*) FROM mh.user_company_roles WHERE user_id <> $1")
            .bind(s.ana.0)
            .fetch_one(&mut *tx)
            .await?;
    assert_eq!(others, 0);
    tx.rollback().await?;

    // Carla fue revocada en MH: no hay membresía vigente ni la ve en el selector.
    let mut tx = begin_company_tx(&db.app, s.mh, s.carla).await?;
    assert!(load_membership(&mut tx, s.carla).await?.is_none());
    tx.rollback().await?;
    let mut tx = begin_user_tx(&db.app, s.carla).await?;
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM mh.companies")
        .fetch_all(&mut *tx)
        .await?;
    assert_eq!(ids, vec![s.cfn.0]);
    tx.rollback().await?;

    // Permisos por empresa: rentabilidad en MH, no en MJGV.
    let mut tx = begin_company_tx(&db.app, s.mh, s.ana).await?;
    let m = load_membership(&mut tx, s.ana).await?.expect("miembro");
    assert!(m.has(Permission::ViewProfitability));
    tx.rollback().await?;
    let mut tx = begin_company_tx(&db.app, s.mjgv, s.ana).await?;
    let m = load_membership(&mut tx, s.ana).await?.expect("miembro");
    assert!(!m.has(Permission::ViewProfitability));
    tx.rollback().await?;

    // Beto no pertenece a MJGV.
    let mut tx = begin_company_tx(&db.app, s.mjgv, s.beto).await?;
    assert!(load_membership(&mut tx, s.beto).await?.is_none());
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn cannot_grant_membership_in_another_company() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let mut tx = begin_company_tx(&db.app, s.mh, s.ana).await?;
    let err = sqlx::query(
        "INSERT INTO mh.user_company_roles (company_id, user_id, role) VALUES ($1, $2, 'admin')",
    )
    .bind(s.cfn.0)
    .bind(s.ana.0)
    .execute(&mut *tx)
    .await
    .expect_err("no puede auto-otorgarse acceso a otra empresa");
    assert_eq!(sqlstate(&err).as_deref(), Some("42501"));
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn folios_are_independent_per_company() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let next = |c: CompanyId, u: UserId| {
        let pool = db.app.clone();
        async move {
            let mut tx = begin_company_tx(&pool, c, u).await?;
            let v: i64 = sqlx::query_scalar("SELECT mh.next_folio('A')")
                .fetch_one(&mut *tx)
                .await?;
            tx.commit().await?;
            anyhow::Ok(v)
        }
    };
    assert_eq!(next(s.mh, s.ana).await?, 1);
    assert_eq!(next(s.mh, s.ana).await?, 2);
    assert_eq!(next(s.mjgv, s.ana).await?, 1);
    assert_eq!(next(s.mh, s.beto).await?, 3);

    // Concurrencia: 20 folios en paralelo, sin huecos ni repetidos.
    let mut handles = Vec::new();
    for _ in 0..20 {
        handles.push(tokio::spawn(next(s.cfn, s.carla)));
    }
    let mut got = Vec::new();
    for h in handles {
        got.push(h.await??);
    }
    got.sort();
    assert_eq!(got, (1..=20).collect::<Vec<i64>>());

    // Sin contexto no hay folio.
    let err = sqlx::query_scalar::<_, i64>("SELECT mh.next_folio('A')")
        .fetch_one(&db.app)
        .await
        .expect_err("sin empresa activa");
    assert_eq!(sqlstate(&err).as_deref(), Some("42501"));
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn audit_log_is_append_only() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let mut tx = begin_company_tx(&db.app, s.mh, s.ana).await?;
    sqlx::query(
        "INSERT INTO mh.audit_log (company_id, actor_id, action, entity) VALUES ($1, $2, 'test', 'x')",
    )
    .bind(s.mh.0)
    .bind(s.ana.0)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    // El rol de app ni siquiera tiene permiso de UPDATE/DELETE.
    let mut tx = begin_company_tx(&db.app, s.mh, s.ana).await?;
    let err = sqlx::query("DELETE FROM mh.audit_log")
        .execute(&mut *tx)
        .await
        .expect_err("sin DELETE");
    assert_eq!(sqlstate(&err).as_deref(), Some("42501"));
    tx.rollback().await?;

    // Y aun el administrador choca con el trigger de inmutabilidad.
    let err = sqlx::query("UPDATE mh.audit_log SET action = 'borrado'")
        .execute(&db.admin)
        .await
        .expect_err("trigger inmutable");
    assert_eq!(sqlstate(&err).as_deref(), Some("42501"));
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn sessions_resolve_only_valid_tokens_and_stay_private() -> R {
    use sha2::{Digest, Sha256};
    let db = TestDb::new().await?;
    let s = &db.seed;
    let h = |t: &str| Sha256::digest(t.as_bytes()).to_vec();

    assert_eq!(
        resolve_session(&db.app, &h(&s.ana_token)).await?,
        Some(s.ana)
    );
    assert_eq!(resolve_session(&db.app, &h(&s.expired_token)).await?, None);
    assert_eq!(resolve_session(&db.app, &h("inexistente")).await?, None);

    // La app no puede listar sesiones de otros usuarios.
    let mut tx = begin_user_tx(&db.app, s.beto).await?;
    let visible: i64 = sqlx::query_scalar("SELECT count(*) FROM mh.sessions")
        .fetch_one(&mut *tx)
        .await?;
    assert_eq!(visible, 1, "Beto solo debe ver su propia sesión");
    tx.rollback().await?;

    // Revocación inmediata.
    let revoked: bool = sqlx::query_scalar("SELECT mh.revoke_session($1)")
        .bind(h(&s.beto_token))
        .fetch_one(&db.app)
        .await?;
    assert!(revoked);
    assert_eq!(resolve_session(&db.app, &h(&s.beto_token)).await?, None);
    db.drop().await;
    Ok(())
}
