//! Compras contra PostgreSQL real: requisición desde faltantes, aprobación
//! por otra persona, recepción, almacén, XML de proveedor y ejecución.

use mh_core::{CompanyId, UserId};
use mh_db::testing::TestDb;
use mh_db::{begin_company_tx, load_membership, Membership, Tx};
use mh_sales::purchases::{
    self as pu, FromShortages, NewPoLine, NewPurchaseOrder, NewStockMovement, PoAction, ReceiveLine,
};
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

struct Ids {
    project: Uuid,
    budget_line: Uuid,
    supplier: Uuid,
}

async fn ids(db: &TestDb, c: CompanyId) -> anyhow::Result<Ids> {
    let (project, budget_line): (Uuid, Uuid) = sqlx::query_as(
        "SELECT p.id, b.id FROM mh.projects p JOIN mh.project_budget_lines b ON b.project_id = p.id WHERE p.company_id = $1",
    )
    .bind(c.0)
    .fetch_one(&db.admin)
    .await?;
    let supplier: Uuid =
        sqlx::query_scalar("SELECT id FROM mh.parties WHERE company_id = $1 AND is_supplier")
            .bind(c.0)
            .fetch_one(&db.admin)
            .await?;
    Ok(Ids {
        project,
        budget_line,
        supplier,
    })
}

fn mv(
    kind: &str,
    project: Uuid,
    line: Option<Uuid>,
    q: Decimal,
    cost: Decimal,
) -> NewStockMovement {
    NewStockMovement {
        kind: kind.into(),
        project_id: project,
        budget_line_id: line,
        product_id: None,
        description: "Cemento 50 kg".into(),
        unit: "saco".into(),
        quantity: q,
        unit_cost: cost,
        employee_ref: Some("EMP-001".into()),
    }
}

/// Requisición por Dana y aprobación por Eli. Devuelve (po, línea, versión).
async fn approved_po(db: &TestDb) -> anyhow::Result<(Uuid, Uuid)> {
    let s = &db.seed;
    let i = ids(db, s.mh).await?;
    let (mut tx, m) = ctx(db, s.mh, s.dana).await?;
    let po = pu::requisition_from_shortages(
        &mut tx,
        &m,
        i.project,
        FromShortages {
            supplier_id: i.supplier,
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
    tx.commit().await?;
    let line = po.lines.first().map(|l| l.id).expect("línea");
    Ok((po.summary.id, line))
}

#[tokio::test]
async fn requisition_from_shortages_and_maker_checker() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let i = ids(&db, s.mh).await?;
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let po = pu::requisition_from_shortages(
        &mut tx,
        &m,
        i.project,
        FromShortages {
            supplier_id: i.supplier,
            budget_line_ids: vec![],
        },
    )
    .await?;
    assert_eq!(po.summary.folio, "P00001");
    assert_eq!(po.summary.status, "draft");
    assert_eq!(po.lines.len(), 1);
    assert_eq!(po.lines[0].quantity, dec!(12.5));
    assert_eq!(po.lines[0].unit_cost, dec!(184.32));
    assert_eq!(po.summary.amount_untaxed, dec!(2304));
    // Quien crea no aprueba.
    let err = pu::po_action(
        &mut tx,
        &m,
        po.summary.id,
        PoAction::Approve,
        po.summary.row_version,
    )
    .await
    .expect_err("maker");
    assert!(matches!(err, SalesError::Conflict(_)), "{err:?}");
    tx.rollback().await?;

    let (po_id, _) = approved_po(&db).await?;
    let (mut tx, m) = ctx(&db, s.mh, s.eli).await?;
    let po = pu::get_purchase_order(&mut tx, &m, po_id).await?;
    assert_eq!(po.summary.status, "approved");
    assert_eq!(po.summary.approved_by, Some(s.eli.0));
    assert_eq!(po.summary.created_by, Some(s.dana.0));
    // Ya comprometido: no quedan faltantes.
    let err = pu::requisition_from_shortages(
        &mut tx,
        &m,
        i.project,
        FromShortages {
            supplier_id: i.supplier,
            budget_line_ids: vec![],
        },
    )
    .await
    .expect_err("sin faltantes");
    assert!(
        matches!(err, SalesError::Invalid(ref d) if d == "sin_faltantes"),
        "{err:?}"
    );
    let e = pu::execution(&mut tx, &m, i.project).await?;
    assert_eq!(e.lines[0].committed_qty, dec!(12.5));
    assert_eq!(e.lines[0].pending_qty, dec!(0));
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn receipts_are_partial_bounded_and_move_status() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let i = ids(&db, s.mh).await?;
    let (po, line) = approved_po(&db).await?;
    let rcv = |q: Decimal| {
        vec![ReceiveLine {
            line_id: line,
            quantity: q,
        }]
    };

    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let p = pu::receive(&mut tx, &m, po, rcv(dec!(5))).await?;
    assert_eq!(p.summary.status, "partially_received");
    tx.commit().await?;

    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let err = pu::receive(&mut tx, &m, po, rcv(dec!(10)))
        .await
        .expect_err("exceso");
    assert!(matches!(err, SalesError::Invalid(_)), "{err:?}");
    tx.rollback().await?;

    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let p = pu::receive(&mut tx, &m, po, rcv(dec!(7.5))).await?;
    assert_eq!(p.summary.status, "received");
    tx.commit().await?;
    // Ya recibida: no se cancela.
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    assert!(matches!(
        pu::po_action(&mut tx, &m, po, PoAction::Cancel, p.summary.row_version).await,
        Err(SalesError::Conflict(_))
    ));
    tx.rollback().await?;

    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    let e = pu::execution(&mut tx, &m, i.project).await?;
    let l = &e.lines[0];
    assert_eq!(
        (l.committed_qty, l.received_qty, l.pending_qty),
        (dec!(0), dec!(12.5), dec!(0))
    );
    assert_eq!(e.totals.as_ref().map(|t| t.recibido), Some(dec!(2304)));
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn draft_po_cannot_be_received() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let i = ids(&db, s.mh).await?;
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let po = pu::requisition_from_shortages(
        &mut tx,
        &m,
        i.project,
        FromShortages {
            supplier_id: i.supplier,
            budget_line_ids: vec![],
        },
    )
    .await?;
    tx.commit().await?;
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let err = pu::receive(
        &mut tx,
        &m,
        po.summary.id,
        vec![ReceiveLine {
            line_id: po.lines[0].id,
            quantity: dec!(1),
        }],
    )
    .await
    .expect_err("borrador");
    assert!(matches!(err, SalesError::Conflict(_)), "{err:?}");
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn stock_issues_returns_alerts_and_warehouse_rule() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let i = ids(&db, s.mh).await?;
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    // Salida de almacén: 14 sacos a 190 (más que lo presupuestado y más caro).
    pu::register_stock_movement(
        &mut tx,
        &m,
        mv("issue", i.project, Some(i.budget_line), dec!(14), dec!(190)),
    )
    .await?;
    pu::register_stock_movement(
        &mut tx,
        &m,
        mv("return", i.project, Some(i.budget_line), dec!(1), dec!(190)),
    )
    .await?;
    let err = pu::register_stock_movement(
        &mut tx,
        &m,
        mv(
            "return",
            i.project,
            Some(i.budget_line),
            dec!(50),
            dec!(190),
        ),
    )
    .await
    .expect_err("devolución excesiva");
    assert!(matches!(err, SalesError::Invalid(_)), "{err:?}");
    tx.rollback().await?;

    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    pu::register_stock_movement(
        &mut tx,
        &m,
        mv("issue", i.project, Some(i.budget_line), dec!(14), dec!(190)),
    )
    .await?;
    pu::register_stock_movement(
        &mut tx,
        &m,
        mv("return", i.project, Some(i.budget_line), dec!(1), dec!(190)),
    )
    .await?;
    // Consumo sin partida: fuera de presupuesto.
    let mut extra = mv("issue", i.project, None, dec!(3), dec!(100));
    extra.description = "Guantes EPP".into();
    extra.unit = "par".into();
    pu::register_stock_movement(&mut tx, &m, extra).await?;
    // Compra para almacén general (sin obra): no toca la obra.
    let wh = pu::create_purchase_order(
        &mut tx,
        &m,
        NewPurchaseOrder {
            supplier_id: i.supplier,
            project_id: None,
            notes: None,
            lines: vec![NewPoLine {
                budget_line_id: None,
                product_id: None,
                description: "Cemento stock".into(),
                unit: "saco".into(),
                quantity: dec!(100),
                unit_cost: dec!(180),
            }],
        },
    )
    .await?;
    assert_eq!(wh.summary.project_id, None);
    tx.commit().await?;

    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let e = pu::execution(&mut tx, &m, i.project).await?;
    let l = &e.lines[0];
    assert_eq!(
        (l.issued_qty, l.returned_qty, l.pending_qty),
        (dec!(14), dec!(1), dec!(-0.5))
    );
    assert!(l.over_quantity, "exceso acumulado");
    assert!(l.over_cost, "costo superior al presupuesto");
    assert_eq!(e.unbudgeted.len(), 1);
    let t = e.totals.expect("totales");
    assert_eq!(t.salidas, dec!(2660));
    assert_eq!(t.devoluciones, dec!(190));
    assert_eq!(t.fuera_de_presupuesto, dec!(300));
    // 2304 - 2660 + 190 - 300 = -466 (negativo = exceso, se muestra en rojo)
    assert_eq!(t.pendiente, dec!(-466));
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn operations_sees_quantities_not_costs_and_cannot_buy() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let i = ids(&db, s.mh).await?;
    let (mut tx, m) = ctx(&db, s.mh, s.beto).await?;
    let e = pu::execution(&mut tx, &m, i.project).await?;
    assert!(!e.costs_visible);
    assert!(e.totals.is_none());
    assert!(e
        .lines
        .iter()
        .all(|l| l.budget_amt.is_none() && l.pending_amt.is_none()));
    assert_eq!(e.lines[0].budget_qty, dec!(12.5));
    assert!(matches!(
        pu::list_purchase_orders(&mut tx, &m, None).await,
        Err(SalesError::Forbidden)
    ));
    assert!(matches!(
        pu::requisition_from_shortages(
            &mut tx,
            &m,
            i.project,
            FromShortages {
                supplier_id: i.supplier,
                budget_line_ids: vec![]
            }
        )
        .await,
        Err(SalesError::Forbidden)
    ));
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn cross_company_references_fail() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let mh = ids(&db, s.mh).await?;
    let mjgv = ids(&db, s.mjgv).await?;
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    // Obra de otra empresa → no existe.
    assert!(matches!(
        pu::requisition_from_shortages(
            &mut tx,
            &m,
            mjgv.project,
            FromShortages {
                supplier_id: mh.supplier,
                budget_line_ids: vec![]
            }
        )
        .await,
        Err(SalesError::NotFound)
    ));
    tx.rollback().await?;
    // Partida de explosión de otra empresa dentro de una OC propia → inválido.
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let err = pu::create_purchase_order(
        &mut tx,
        &m,
        NewPurchaseOrder {
            supplier_id: mh.supplier,
            project_id: Some(mh.project),
            notes: None,
            lines: vec![NewPoLine {
                budget_line_id: Some(mjgv.budget_line),
                product_id: None,
                description: "x".into(),
                unit: "u".into(),
                quantity: dec!(1),
                unit_cost: dec!(1),
            }],
        },
    )
    .await
    .expect_err("cruzada");
    assert!(matches!(err, SalesError::Invalid(_)), "{err:?}");
    tx.rollback().await?;
    // Proveedor de otra empresa → inválido.
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let err = pu::create_purchase_order(
        &mut tx,
        &m,
        NewPurchaseOrder {
            supplier_id: mjgv.supplier,
            project_id: None,
            notes: None,
            lines: vec![NewPoLine {
                budget_line_id: None,
                product_id: None,
                description: "x".into(),
                unit: "u".into(),
                quantity: dec!(1),
                unit_cost: dec!(1),
            }],
        },
    )
    .await
    .expect_err("proveedor ajeno");
    assert!(matches!(err, SalesError::Invalid(_)), "{err:?}");
    tx.rollback().await?;
    // Salida a obra ajena → inválido.
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let err = pu::register_stock_movement(
        &mut tx,
        &m,
        mv("issue", mjgv.project, None, dec!(1), dec!(1)),
    )
    .await
    .expect_err("obra ajena");
    assert!(matches!(err, SalesError::Invalid(_)), "{err:?}");
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

fn cfdi(uuid: &str, issuer: &str, receiver: &str, subtotal: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<cfdi:Comprobante xmlns:cfdi="http://www.sat.gob.mx/cfd/4" xmlns:tfd="http://www.sat.gob.mx/TimbreFiscalDigital"
  Version="4.0" TipoDeComprobante="I" SubTotal="{subtotal}" Total="{subtotal}" Moneda="MXN">
  <cfdi:Emisor Rfc="{issuer}"/><cfdi:Receptor Rfc="{receiver}"/>
  <cfdi:Complemento><tfd:TimbreFiscalDigital UUID="{uuid}"/></cfdi:Complemento>
</cfdi:Comprobante>"#
    )
}

#[tokio::test]
async fn supplier_xml_is_reconciled_against_receipts() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (po, line) = approved_po(&db).await?;
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    pu::receive(
        &mut tx,
        &m,
        po,
        vec![ReceiveLine {
            line_id: line,
            quantity: dec!(12.5),
        }],
    )
    .await?;
    tx.commit().await?;

    let u1 = "11111111-2222-4333-8444-555555555555";
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let inv = pu::upload_supplier_invoice(
        &mut tx,
        &m,
        po,
        cfdi(u1, "PFI200101AA1", "MSE150301AB1", "2304.00").as_bytes(),
    )
    .await?;
    assert_eq!(inv.match_status, "matched", "{}", inv.match_detail);
    assert_eq!(inv.sat_status, "pending");
    tx.commit().await?;

    // Mismo UUID otra vez → conflicto.
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let err = pu::upload_supplier_invoice(
        &mut tx,
        &m,
        po,
        cfdi(u1, "PFI200101AA1", "MSE150301AB1", "2304.00").as_bytes(),
    )
    .await
    .expect_err("dup");
    assert!(matches!(err, SalesError::Conflict(_)), "{err:?}");
    tx.rollback().await?;

    // Factura dirigida a OTRA razón social del grupo → rechazada.
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let err = pu::upload_supplier_invoice(
        &mut tx,
        &m,
        po,
        cfdi(
            "21111111-2222-4333-8444-555555555555",
            "PFI200101AA1",
            "GOVM900215XY9",
            "2304.00",
        )
        .as_bytes(),
    )
    .await
    .expect_err("receptor");
    assert!(
        matches!(err, SalesError::Invalid(ref d) if d == "el_receptor_no_es_la_razon_social_activa"),
        "{err:?}"
    );
    tx.rollback().await?;

    // Importe distinto → se guarda como mismatch con detalle.
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let inv = pu::upload_supplier_invoice(
        &mut tx,
        &m,
        po,
        cfdi(
            "31111111-2222-4333-8444-555555555555",
            "XAXX010101AAA",
            "MSE150301AB1",
            "2500.00",
        )
        .as_bytes(),
    )
    .await?;
    assert_eq!(inv.match_status, "mismatch");
    let problems = inv.match_detail["problemas"]
        .as_array()
        .map(|a| a.len())
        .unwrap_or(0);
    assert_eq!(problems, 2, "{}", inv.match_detail);
    tx.rollback().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn approval_is_audited_with_approver() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (po, _) = approved_po(&db).await?;
    let rows: Vec<(String, Option<Uuid>)> = sqlx::query_as(
        "SELECT action, actor_id FROM mh.audit_log WHERE entity = 'purchase_order' AND entity_id = $1 ORDER BY id",
    )
    .bind(po)
    .fetch_all(&db.admin)
    .await?;
    assert_eq!(rows.first(), Some(&("create".to_string(), Some(s.dana.0))));
    assert!(rows.contains(&("status_change".to_string(), Some(s.eli.0))));
    db.drop().await;
    Ok(())
}
