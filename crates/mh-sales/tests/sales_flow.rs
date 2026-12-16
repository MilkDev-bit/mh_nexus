//! Flujo de Ventas y Explosión de Insumos contra PostgreSQL real, con el
//! rol de aplicación y tres razones sociales ficticias.

use mh_core::{CompanyId, UserId};
use mh_db::testing::TestDb;
use mh_db::{begin_company_tx, load_membership, Membership, Tx};
use mh_sales::orders::{self, Action, NewLine, NewQuotation};
use mh_sales::projects::{self, BudgetLinePatch, NewBudgetLine, NewProject};
use mh_sales::SalesError;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use uuid::Uuid;

type R = anyhow::Result<()>;

async fn ctx(db: &TestDb, c: CompanyId, u: UserId) -> anyhow::Result<(Tx, Membership)> {
    let mut tx = begin_company_tx(&db.app, c, u).await?;
    let m = load_membership(&mut tx, u).await?.expect("miembro");
    Ok((tx, m))
}

async fn customer(tx: &mut Tx) -> anyhow::Result<Uuid> {
    Ok(
        sqlx::query_scalar("SELECT id FROM mh.parties WHERE is_customer LIMIT 1")
            .fetch_one(&mut **tx)
            .await?,
    )
}

fn line(desc: &str, q: Decimal, p: Decimal) -> NewLine {
    NewLine {
        sequence: None,
        product_id: None,
        description: desc.into(),
        unit: None,
        quantity: q,
        unit_price: p,
        tax_rate: None,
    }
}

fn quotation(customer_id: Uuid, lines: Vec<NewLine>) -> NewQuotation {
    NewQuotation {
        customer_id,
        nombre_proyecto_obra: "Remodelación tienda 1234".into(),
        folio_oc_cliente: Some("OC-998".into()),
        currency_id: None,
        terms_doc: None,
        lines,
    }
}

#[tokio::test]
async fn folios_are_sequential_per_company() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let mut folios = Vec::new();
    for (c, u) in [(s.mh, s.ana), (s.mh, s.ana), (s.mjgv, s.ana)] {
        let (mut tx, mut m) = ctx(&db, c, u).await?;
        m.roles.push(mh_core::Role::Sales); // simula rol de ventas para la prueba de folios
        let cust = customer(&mut tx).await?;
        let o = orders::create_quotation(&mut tx, &m, quotation(cust, vec![])).await?;
        tx.commit().await?;
        folios.push(o.summary.folio);
    }
    // S00001 lo usó la semilla en cada empresa.
    assert_eq!(folios, vec!["S00002", "S00003", "S00002"]);
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn totals_are_exact_decimals_with_line_tax_rounding() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    let cust = customer(&mut tx).await?;
    let o = orders::create_quotation(
        &mut tx,
        &m,
        quotation(
            cust,
            vec![
                line("Mano de obra", dec!(3), dec!(33.333333)),
                line("Flete", dec!(1), dec!(0.10)),
            ],
        ),
    )
    .await?;
    // 99.999999 + 0.10 = 100.099999 → 100.10 ; IVA: 16.00 + 0.02 = 16.02
    assert_eq!(o.summary.amount_untaxed, dec!(100.10));
    assert_eq!(o.summary.amount_tax, dec!(16.02));
    assert_eq!(o.summary.amount_total, dec!(116.12));
    assert_eq!(o.lines.len(), 2);
    assert_eq!(o.lines[0].sequence, 10);
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn state_machine_and_line_locking() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    let cust = customer(&mut tx).await?;

    // Confirmar sin importe falla.
    let empty = orders::create_quotation(&mut tx, &m, quotation(cust, vec![])).await?;
    let err = orders::transition(
        &mut tx,
        &m,
        empty.summary.id,
        Action::Confirm,
        empty.summary.row_version,
    )
    .await
    .expect_err("sin importe");
    assert!(matches!(err, SalesError::Invalid(_)), "{err:?}");
    tx.rollback().await?;

    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    let o = orders::create_quotation(
        &mut tx,
        &m,
        quotation(cust, vec![line("Trabajo", dec!(1), dec!(1000))]),
    )
    .await?;
    let id = o.summary.id;
    let o = orders::transition(&mut tx, &m, id, Action::Send, o.summary.row_version).await?;
    assert_eq!(o.summary.status, "quotation_sent");
    // Versión vieja → conflicto.
    let err = orders::transition(&mut tx, &m, id, Action::Confirm, 1)
        .await
        .expect_err("stale");
    assert!(
        matches!(err, SalesError::Conflict(ref d) if d == "version_desactualizada"),
        "{err:?}"
    );
    let o = orders::transition(&mut tx, &m, id, Action::Confirm, o.summary.row_version).await?;
    assert_eq!(o.summary.status, "sale_order");
    tx.commit().await?;
    let v = o.summary.row_version;

    // Cada intento fallido va en su propia transacción, como una petición HTTP.
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    assert!(matches!(
        orders::transition(&mut tx, &m, id, Action::Confirm, v).await,
        Err(SalesError::Conflict(_))
    ));
    tx.rollback().await?;
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    assert!(matches!(
        orders::transition(&mut tx, &m, id, Action::Send, v).await,
        Err(SalesError::Conflict(_))
    ));
    tx.rollback().await?;
    // Partidas bloqueadas tras confirmar.
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    let err = orders::add_line(&mut tx, &m, id, line("Extra", dec!(1), dec!(5)))
        .await
        .expect_err("bloqueada");
    assert!(matches!(err, SalesError::Conflict(_)), "{err:?}");
    tx.rollback().await?;

    // Cancelar → reabrir → editar.
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    let o = orders::create_quotation(
        &mut tx,
        &m,
        quotation(cust, vec![line("T", dec!(1), dec!(10))]),
    )
    .await?;
    let o = orders::transition(
        &mut tx,
        &m,
        o.summary.id,
        Action::Cancel,
        o.summary.row_version,
    )
    .await?;
    let o = orders::transition(
        &mut tx,
        &m,
        o.summary.id,
        Action::Reopen,
        o.summary.row_version,
    )
    .await?;
    let o = orders::add_line(&mut tx, &m, o.summary.id, line("T2", dec!(2), dec!(10))).await?;
    assert_eq!(o.summary.amount_untaxed, dec!(30));
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn order_with_active_project_cannot_be_cancelled() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    let (id, v): (Uuid, i64) =
        sqlx::query_as("SELECT id, row_version FROM mh.sales_orders WHERE folio = 'S00001'")
            .fetch_one(&mut *tx)
            .await?;
    let err = orders::transition(&mut tx, &m, id, Action::Cancel, v)
        .await
        .expect_err("obra activa");
    assert!(matches!(err, SalesError::Conflict(_)), "{err:?}");
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn audit_records_status_and_amount_changes_with_actor() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    let cust = customer(&mut tx).await?;
    let o = orders::create_quotation(
        &mut tx,
        &m,
        quotation(cust, vec![line("T", dec!(2), dec!(50))]),
    )
    .await?;
    orders::transition(
        &mut tx,
        &m,
        o.summary.id,
        Action::Confirm,
        o.summary.row_version,
    )
    .await?;
    tx.commit().await?;

    let rows: Vec<(String, Option<Uuid>, serde_json::Value)> = sqlx::query_as(
        "SELECT action, actor_id, data FROM mh.audit_log WHERE entity_id = $1 ORDER BY id",
    )
    .bind(o.summary.id)
    .fetch_all(&db.admin)
    .await?;
    let actions: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(actions, vec!["create", "amount_change", "status_change"]);
    assert!(rows.iter().all(|r| r.1 == Some(s.ana.0)));
    assert_eq!(rows[1].2["to"], "116.000000");
    assert_eq!(rows[2].2["to"], "sale_order");
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn roles_and_cross_company_references_are_enforced() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    // Beto (operaciones) no crea cotizaciones, pero sí las consulta.
    let (mut tx, m) = ctx(&db, s.mh, s.beto).await?;
    let cust = customer(&mut tx).await?;
    assert!(matches!(
        orders::create_quotation(&mut tx, &m, quotation(cust, vec![])).await,
        Err(SalesError::Forbidden)
    ));
    assert_eq!(orders::list_orders(&mut tx, &m, None).await?.len(), 1);
    tx.rollback().await?;

    // Cliente de otra razón social → inválido (no se revela que existe).
    let mjgv_customer: Uuid = sqlx::query_scalar("SELECT id FROM mh.parties WHERE company_id = $1")
        .bind(s.mjgv.0)
        .fetch_one(&db.admin)
        .await?;
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    let err = orders::create_quotation(&mut tx, &m, quotation(mjgv_customer, vec![]))
        .await
        .expect_err("cruzado");
    assert!(
        matches!(err, SalesError::Invalid(ref d) if d == "cliente_invalido"),
        "{err:?}"
    );
    tx.rollback().await?;

    // Orden de otra razón social → 404 al leer y al operar.
    let mjgv_order: Uuid =
        sqlx::query_scalar("SELECT id FROM mh.sales_orders WHERE company_id = $1")
            .bind(s.mjgv.0)
            .fetch_one(&db.admin)
            .await?;
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    assert!(matches!(
        orders::get_order(&mut tx, &m, mjgv_order).await,
        Err(SalesError::NotFound)
    ));
    assert!(matches!(
        orders::transition(&mut tx, &m, mjgv_order, Action::Cancel, 1).await,
        Err(SalesError::NotFound)
    ));
    // Proyecto ligado a OV de otra empresa → inválido.
    let p = NewProject {
        name: "Cruzada".into(),
        sales_order_id: mjgv_order,
        external_obra_id: None,
        stage: None,
        fx_rate: None,
        fx_date: None,
        fx_source: None,
    };
    assert!(matches!(
        projects::create_project(&mut tx, &m, p).await,
        Err(SalesError::Invalid(_))
    ));
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn project_from_quotation_inherits_amount_and_moves_on_kanban() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    let cust = customer(&mut tx).await?;
    let o = orders::create_quotation(
        &mut tx,
        &m,
        quotation(cust, vec![line("T", dec!(4), dec!(250))]),
    )
    .await?;
    let pid = projects::create_project(
        &mut tx,
        &m,
        NewProject {
            name: "Tienda 1234".into(),
            sales_order_id: o.summary.id,
            external_obra_id: Some("MATRIX-77".into()),
            stage: Some("wm_activas".into()),
            fx_rate: None,
            fx_date: None,
            fx_source: None,
        },
    )
    .await?;
    tx.commit().await?;
    let amount: Decimal =
        sqlx::query_scalar("SELECT contract_amount::numeric FROM mh.projects WHERE id = $1")
            .bind(pid)
            .fetch_one(&db.admin)
            .await?;
    assert_eq!(amount, dec!(1000));

    // Ventas no mueve tarjetas; Operaciones sí, con versión.
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    assert!(matches!(
        projects::move_stage(&mut tx, &m, pid, "terminadas_mh", 1).await,
        Err(SalesError::Forbidden)
    ));
    tx.rollback().await?;
    let (mut tx, m) = ctx(&db, s.mh, s.beto).await?;
    let v = projects::move_stage(&mut tx, &m, pid, "terminadas_mh", 1).await?;
    assert_eq!(v, 2);
    assert!(matches!(
        projects::move_stage(&mut tx, &m, pid, "mh", 1).await,
        Err(SalesError::Conflict(_))
    ));
    assert!(matches!(
        projects::move_stage(&mut tx, &m, pid, "inventada", 2).await,
        Err(SalesError::Invalid(_))
    ));
    tx.commit().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn explosion_hides_costs_and_controls_who_edits_them() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let project: Uuid = sqlx::query_scalar("SELECT id FROM mh.projects WHERE company_id = $1")
        .bind(s.mh.0)
        .fetch_one(&db.admin)
        .await?;

    // Ana (CAN_VIEW_PROFITABILITY en MH) ve costos.
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    let e = projects::explosion(&mut tx, &m, project).await?;
    assert!(e.costs_visible);
    assert_eq!(e.presupuestado, Some(dec!(2304)));
    tx.rollback().await?;

    // Beto (operaciones) ve cantidades, no costos.
    let (mut tx, m) = ctx(&db, s.mh, s.beto).await?;
    let e = projects::explosion(&mut tx, &m, project).await?;
    assert!(!e.costs_visible);
    assert!(e
        .lines
        .iter()
        .all(|l| l.unit_cost.is_none() && l.subtotal.is_none()));
    assert_eq!(e.presupuestado, None);
    let line_id = e.lines[0].id;
    let v = e.lines[0].row_version;

    // Beto no puede tocar costos…
    let patch = |rv, q: Option<Decimal>, c: Option<Decimal>| BudgetLinePatch {
        row_version: rv,
        description: None,
        quantity: q,
        unit_cost: c,
        sequence: None,
    };
    assert!(matches!(
        projects::update_budget_line(&mut tx, &m, project, line_id, patch(v, None, Some(dec!(1))))
            .await,
        Err(SalesError::Forbidden)
    ));
    // …pero sí cantidades, con control de versión.
    let v2 = projects::update_budget_line(
        &mut tx,
        &m,
        project,
        line_id,
        patch(v, Some(dec!(20)), None),
    )
    .await?;
    assert_eq!(v2, v + 1);
    assert!(matches!(
        projects::update_budget_line(
            &mut tx,
            &m,
            project,
            line_id,
            patch(v, Some(dec!(21)), None)
        )
        .await,
        Err(SalesError::Conflict(_))
    ));
    // Alta de partida sin costo (lo captura Compras después).
    let new_id = projects::add_budget_line(
        &mut tx,
        &m,
        project,
        NewBudgetLine {
            sequence: None,
            product_id: None,
            description: "Varilla 3/8".into(),
            unit: "pza".into(),
            quantity: dec!(100),
            unit_cost: None,
        },
    )
    .await?;
    projects::delete_budget_line(&mut tx, &m, project, new_id, 1).await?;
    tx.commit().await?;

    // El cambio de cantidad quedó auditado con el actor.
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mh.audit_log WHERE entity = 'project_budget_line' AND entity_id = $1
           AND action = 'update' AND actor_id = $2",
    )
    .bind(line_id)
    .bind(s.beto.0)
    .fetch_one(&db.admin)
    .await?;
    assert_eq!(n, 1);

    // Carla (admin de CFN) no ve la obra de MH: 404.
    let (mut tx, m) = ctx(&db, s.cfn, s.carla).await?;
    assert!(matches!(
        projects::explosion(&mut tx, &m, project).await,
        Err(SalesError::NotFound)
    ));
    assert!(matches!(
        projects::update_budget_line(
            &mut tx,
            &m,
            project,
            line_id,
            patch(v2, Some(dec!(1)), None)
        )
        .await,
        Err(SalesError::NotFound)
    ));
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn unsafe_rich_text_is_rejected() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    let cust = customer(&mut tx).await?;
    let mut q = quotation(cust, vec![]);
    q.terms_doc =
        Some(serde_json::json!({"type":"doc","content":[{"type":"image","attrs":{"src":"x"}}]}));
    assert!(matches!(
        orders::create_quotation(&mut tx, &m, q).await,
        Err(SalesError::Invalid(_))
    ));
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}
