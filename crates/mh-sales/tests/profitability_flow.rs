//! Rentabilidad por Obra contra PostgreSQL real. Solo cuentan compras
//! recibidas, salidas netas de almacén y gastos capturados en Nexus.

use chrono::NaiveDate;
use mh_core::{CompanyId, UserId};
use mh_db::testing::TestDb;
use mh_db::{begin_company_tx, load_membership, Membership, Tx};
use mh_sales::profitability::{self as pr, NewExpense};
use mh_sales::purchases::{self as pu, FromShortages, NewStockMovement, PoAction, ReceiveLine};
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

async fn project_and_supplier(db: &TestDb, c: CompanyId) -> anyhow::Result<(Uuid, Uuid, Uuid)> {
    Ok(sqlx::query_as(
        "SELECT p.id, b.id, (SELECT id FROM mh.parties WHERE company_id = p.company_id AND is_supplier)
           FROM mh.projects p JOIN mh.project_budget_lines b ON b.project_id = p.id WHERE p.company_id = $1",
    )
    .bind(c.0)
    .fetch_one(&db.admin)
    .await?)
}

fn expense(category: &str, amount: Decimal) -> NewExpense {
    NewExpense {
        category: category.into(),
        description: "Cuadrilla semana 50".into(),
        supplier_id: None,
        reference: Some("REC-0001".into()),
        expense_date: NaiveDate::from_ymd_opt(2026, 12, 14).expect("fecha"),
        amount,
    }
}

fn movement(kind: &str, project: Uuid, q: Decimal) -> NewStockMovement {
    NewStockMovement {
        kind: kind.into(),
        project_id: project,
        budget_line_id: None,
        product_id: None,
        description: "Cemento de almacén".into(),
        unit: "saco".into(),
        quantity: q,
        unit_cost: dec!(190),
        employee_ref: None,
    }
}

/// OC aprobada (2304) con 5 de 12.5 sacos recibidos, salida neta de 1 saco
/// a 190, un gasto de 10,000 vigente y otro de 500 cancelado.
async fn scenario(db: &TestDb) -> anyhow::Result<Uuid> {
    let s = &db.seed;
    let (project, _line, supplier) = project_and_supplier(db, s.mh).await?;
    let (mut tx, m) = ctx(db, s.mh, s.dana).await?;
    let po = pu::requisition_from_shortages(
        &mut tx,
        &m,
        project,
        FromShortages {
            supplier_id: supplier,
            budget_line_ids: vec![],
        },
    )
    .await?;
    tx.commit().await?;
    let (mut tx, m) = ctx(db, s.mh, s.eli).await?;
    let po = pu::po_action(
        &mut tx,
        &m,
        po.summary.id,
        PoAction::Approve,
        po.summary.row_version,
    )
    .await?;
    let line = po.lines[0].id;
    pu::receive(
        &mut tx,
        &m,
        po.summary.id,
        vec![ReceiveLine {
            line_id: line,
            quantity: dec!(5),
        }],
    )
    .await?;
    pu::register_stock_movement(&mut tx, &m, movement("issue", project, dec!(2))).await?;
    pu::register_stock_movement(&mut tx, &m, movement("return", project, dec!(1))).await?;
    tx.commit().await?;

    let (mut tx, m) = ctx(db, s.mh, s.dana).await?;
    pr::create_expense(&mut tx, &m, project, expense("mano_de_obra", dec!(10000))).await?;
    let wrong = pr::create_expense(&mut tx, &m, project, expense("fletes", dec!(500))).await?;
    pr::cancel_expense(
        &mut tx,
        &m,
        wrong.id,
        wrong.row_version,
        "capturado dos veces",
    )
    .await?;
    tx.commit().await?;
    Ok(project)
}

#[tokio::test]
async fn real_cost_is_only_what_nexus_recorded() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let project = scenario(&db).await?;

    // Ana: Ventas + CAN_VIEW_PROFITABILITY.
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    let all = pr::list(&mut tx, &m).await?;
    assert_eq!(all.projects.len(), 1);
    let p = &all.projects[0];
    assert_eq!(p.contrato_mxn, dec!(150000));
    assert_eq!(p.presupuesto, dec!(2304));
    assert_eq!(p.compras, dec!(921.60)); // 5 × 184.32, solo lo recibido
    assert_eq!(p.almacen, dec!(190)); // 2 salidas − 1 devolución, a 190
    assert_eq!(p.gastos, dec!(10000)); // el gasto cancelado no cuenta
    assert_eq!(p.costo_real, dec!(11111.60));
    assert_eq!(p.comprometido, dec!(1382.40)); // 7.5 × 184.32 aún por recibir
    assert_eq!(p.costo_proyectado, dec!(12494.00));
    assert_eq!(p.margen, dec!(138888.40));
    assert_eq!(p.margen_pct, Some(dec!(92.59)));
    assert_eq!(p.ejercido_pct, Some(dec!(482.27)));
    assert!(p.alertas.contains(&"costo_sobre_presupuesto"));
    assert_eq!(all.summary.margen, dec!(138888.40));

    let d = pr::detail(&mut tx, &m, project).await?;
    let cat = |b: &str| {
        d.por_categoria
            .iter()
            .find(|x| x.bucket == b)
            .map(|x| x.monto)
    };
    assert_eq!(cat("mano_de_obra"), Some(dec!(10000)));
    assert_eq!(cat("compras"), Some(dec!(921.60)));
    assert_eq!(cat("almacen"), Some(dec!(190)));
    assert_eq!(cat("fletes"), None);
    assert_eq!(d.por_mes.last().map(|x| x.acumulado), Some(dec!(11111.60)));
    tx.rollback().await?;
    Ok(())
}

#[tokio::test]
async fn only_profitability_viewers_see_margins() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let project = scenario(&db).await?;

    // Operaciones y Compras (sin el permiso) no ven rentabilidad.
    for u in [s.beto, s.dana] {
        let (mut tx, m) = ctx(&db, s.mh, u).await?;
        assert!(matches!(
            pr::list(&mut tx, &m).await,
            Err(SalesError::Forbidden)
        ));
        assert!(matches!(
            pr::detail(&mut tx, &m, project).await,
            Err(SalesError::Forbidden)
        ));
        tx.rollback().await?;
    }
    // Compras sí consulta y captura gastos; Operaciones no.
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    assert_eq!(pr::list_expenses(&mut tx, &m, project).await?.len(), 2);
    tx.rollback().await?;
    let (mut tx, m) = ctx(&db, s.mh, s.beto).await?;
    assert!(matches!(
        pr::list_expenses(&mut tx, &m, project).await,
        Err(SalesError::Forbidden)
    ));
    assert!(matches!(
        pr::create_expense(&mut tx, &m, project, expense("otros", dec!(1))).await,
        Err(SalesError::Forbidden)
    ));
    tx.rollback().await?;
    // Admin de la empresa ve rentabilidad aunque no tenga el permiso explícito.
    let (mut tx, m) = ctx(&db, s.mh, s.fer).await?;
    assert_eq!(pr::list(&mut tx, &m).await?.projects.len(), 1);
    tx.rollback().await?;
    Ok(())
}

#[tokio::test]
async fn other_companies_never_mix() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let project = scenario(&db).await?;
    // Carla administra CFN y tiene CAN_VIEW_PROFITABILITY ahí.
    let (mut tx, m) = ctx(&db, s.cfn, s.carla).await?;
    let all = pr::list(&mut tx, &m).await?;
    assert_eq!(all.projects.len(), 1);
    assert_eq!(all.projects[0].name, "Obra CFN");
    assert_eq!(all.projects[0].costo_real, Decimal::ZERO);
    assert!(matches!(
        pr::detail(&mut tx, &m, project).await,
        Err(SalesError::NotFound)
    ));
    assert!(matches!(
        pr::list_expenses(&mut tx, &m, project).await,
        Err(SalesError::NotFound)
    ));
    // Ni capturar un gasto en la obra de MH.
    assert!(matches!(
        pr::create_expense(&mut tx, &m, project, expense("otros", dec!(1))).await,
        Err(SalesError::NotFound)
    ));
    tx.rollback().await?;
    Ok(())
}

#[tokio::test]
async fn expenses_are_immutable_and_cancelled_once() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (project, _, _) = project_and_supplier(&db, s.mh).await?;
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let e =
        pr::create_expense(&mut tx, &m, project, expense("renta_equipo", dec!(4500.50))).await?;
    assert!(matches!(
        pr::create_expense(&mut tx, &m, project, expense("comida", dec!(1))).await,
        Err(SalesError::Invalid(_))
    ));
    tx.commit().await?;

    // La app no puede cambiar el importe.
    let (mut tx, _) = ctx(&db, s.mh, s.dana).await?;
    let upd = sqlx::query("UPDATE mh.project_expenses SET amount = 1 WHERE id = $1")
        .bind(e.id)
        .execute(&mut *tx)
        .await;
    assert!(upd.is_err());
    tx.rollback().await?;

    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    assert!(matches!(
        pr::cancel_expense(&mut tx, &m, e.id, e.row_version + 7, "x").await,
        Err(SalesError::Conflict(_))
    ));
    assert!(matches!(
        pr::cancel_expense(&mut tx, &m, e.id, e.row_version, "  ").await,
        Err(SalesError::Invalid(_))
    ));
    let c = pr::cancel_expense(&mut tx, &m, e.id, e.row_version, "factura equivocada").await?;
    assert!(c.cancelled_at.is_some());
    assert!(matches!(
        pr::cancel_expense(&mut tx, &m, e.id, c.row_version, "otra vez").await,
        Err(SalesError::Conflict(_))
    ));
    tx.commit().await?;
    // Queda en la bitácora con el usuario.
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mh.audit_log WHERE entity = 'project_expense' AND entity_id = $1 AND actor_id = $2",
    )
    .bind(e.id)
    .bind(s.dana.0)
    .fetch_one(&db.admin)
    .await?;
    assert_eq!(n, 2);
    Ok(())
}
