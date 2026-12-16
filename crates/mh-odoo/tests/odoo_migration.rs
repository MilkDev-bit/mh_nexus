//! Migración de Odoo: preparación con enlaces propuestos, corrección manual,
//! confirmación idempotente, folios conservados y archivo histórico.

use mh_core::{CompanyId, UserId};
use mh_db::testing::TestDb;
use mh_db::{begin_company_tx, load_membership, Membership, Tx};
use mh_odoo::{OdooError, RecordFilter, SetLink};
use rust_decimal_macros::dec;
use serde_json::json;
use uuid::Uuid;

async fn ctx(db: &TestDb, c: CompanyId, u: UserId) -> (Tx, Membership) {
    let mut tx = begin_company_tx(&db.app, c, u).await.expect("tx");
    let m = load_membership(&mut tx, u)
        .await
        .expect("m")
        .expect("miembro");
    (tx, m)
}

const UUID_A: &str = "0A1B2C3D-4E5F-4061-8273-94A5B6C7D8E9";

fn package() -> serde_json::Value {
    json!({
      "format": "mh-odoo-v1",
      "company_vat": "MSE150301AB1",
      "exported_at": "2026-12-10T12:00:00Z",
      "partners": [
        {"odoo_id": 7, "name": "Cadena Ficticia", "vat": "CFI010101AB1", "fiscal_regime": "601", "zip": "64000", "customer": true},
        {"odoo_id": 8, "name": "Aceros Ficticios", "vat": "no-es-rfc", "fiscal_regime": "601", "zip": "1", "supplier": true},
        {"odoo_id": 9, "name": "Contacto suelto", "vat": null, "fiscal_regime": null, "zip": null}
      ],
      "projects": [
        {"odoo_id": 30, "name": "Remodelación Tienda Apodaca", "stage": "WM Activas", "active": true,
         "sale_order_odoo_id": null,
         "lines": [
           {"sequence": 10, "description": "Cemento gris", "unit": "bulto", "quantity": "40", "unit_cost": "215.50"},
           {"sequence": 20, "description": "Varilla 3/8", "unit": "pza", "quantity": "-1", "unit_cost": "120"}
         ]},
        {"odoo_id": 31, "name": "Bodega Santa Catarina", "stage": "Obras Terminadas MH", "active": false,
         "sale_order_odoo_id": null, "lines": []}
      ],
      "sale_orders": [
        {"odoo_id": 500, "name": "S00412", "partner_odoo_id": 7, "state": "sale", "date": "2026-03-01",
         "currency": "MXN", "client_order_ref": "OC-778", "project_name": "Remodelación tienda Apodaca",
         "project_odoo_id": null,
         "lines": [{"description": "Remodelación", "unit": "servicio", "quantity": "1", "unit_price": "100000", "tax_rate": "0.16"}]},
        {"odoo_id": 501, "name": "S00413", "partner_odoo_id": 7, "state": "draft", "date": null,
         "currency": "MXN", "client_order_ref": null, "project_name": null, "project_odoo_id": null,
         "lines": [{"description": "Extra", "unit": null, "quantity": "1", "unit_price": "10", "tax_rate": "0.10"}]}
      ],
      "invoices": [
        {"odoo_id": 900, "name": "INV/2026/0007", "move_type": "out_invoice", "state": "posted",
         "partner_odoo_id": 7, "invoice_date": "2026-04-01", "currency": "MXN",
         "amount_untaxed": "50000.00", "amount_tax": "8000.00", "amount_total": "58000.00",
         "amount_residual": "8000.00", "payment_state": "partial", "cfdi_uuid": UUID_A,
         "cfdi_usage": "G03", "invoice_origin": "S00412", "project_odoo_id": null, "project_name": null},
        {"odoo_id": 901, "name": "BILL/2026/0003", "move_type": "in_invoice", "state": "posted",
         "partner_odoo_id": 8, "invoice_date": "2026-04-03", "currency": "MXN",
         "amount_untaxed": "1000.00", "amount_tax": "160.00", "amount_total": "1160.00",
         "amount_residual": "0.00", "payment_state": "paid", "cfdi_uuid": null,
         "cfdi_usage": null, "invoice_origin": null, "project_odoo_id": null, "project_name": "Bodega Santa Catarina"},
        {"odoo_id": 902, "name": "INV/2026/0008", "move_type": "out_invoice", "state": "draft",
         "partner_odoo_id": 7, "invoice_date": "2026-04-05", "currency": "MXN",
         "amount_untaxed": "1.00", "amount_tax": "0.16", "amount_total": "1.16",
         "amount_residual": "1.16", "payment_state": "not_paid", "cfdi_uuid": null,
         "cfdi_usage": null, "invoice_origin": null, "project_odoo_id": null, "project_name": null}
      ],
      "expenses": [
        {"odoo_id": 70, "name": "Viáticos Apodaca", "date": "2026-04-10", "employee": "Juan Pérez",
         "total_amount": "1500.00", "currency": "MXN", "state": "done", "project_odoo_id": 30, "project_name": null}
      ]
    })
}

#[tokio::test]
async fn stage_review_and_commit() -> anyhow::Result<()> {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let bytes = serde_json::to_vec(&package())?;

    // Solo admin.
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await;
    assert!(matches!(
        mh_odoo::stage(&mut tx, s.mh, &m, &bytes).await,
        Err(OdooError::Forbidden)
    ));
    drop(tx);

    // Paquete de otra razón social: rechazado.
    let (mut tx, m) = ctx(&db, s.mh, s.fer).await;
    let mut other = package();
    other["company_vat"] = json!("GOVM900215XY9");
    assert!(matches!(
        mh_odoo::stage(&mut tx, s.mh, &m, &serde_json::to_vec(&other)?).await,
        Err(OdooError::Invalid(_))
    ));
    drop(tx);

    let (mut tx, m) = ctx(&db, s.mh, s.fer).await;
    let batch = mh_odoo::stage(&mut tx, s.mh, &m, &bytes).await?;
    assert_eq!(batch.status, "staged");
    let recs = mh_odoo::records(
        &mut tx,
        &m,
        batch.id,
        RecordFilter {
            model: None,
            only_problems: false,
            offset: 0,
        },
    )
    .await?;
    let find = |model: &str, id: i64| {
        recs.iter()
            .find(|r| r.model == model && r.odoo_id == id)
            .expect("registro")
    };
    // Enlaces propuestos.
    let so = find("sale_order", 500);
    assert_eq!(so.link_project_odoo_id, Some(30));
    assert_eq!(so.link_method.as_deref(), Some("nombre_exacto"));
    let inv = find("invoice", 900);
    assert_eq!(
        inv.link_project_odoo_id, None,
        "la orden S00412 aún no tiene obra en el paquete"
    );
    let bill = find("invoice", 901);
    assert_eq!(bill.link_project_odoo_id, Some(31));
    assert_eq!(
        find("expense", 70).link_method.as_deref(),
        Some("campo_proyecto")
    );
    // Problemas.
    assert!(find("partner", 8)
        .problems
        .iter()
        .any(|p| p.starts_with("RFC inválido")));
    assert!(find("partner", 9).skipped);
    assert!(find("sale_order", 501).skipped, "IVA 10 % no soportado");
    assert!(find("invoice", 902).skipped, "borrador");
    // Corrección manual: la factura 900 a la obra 30.
    mh_odoo::set_link(
        &mut tx,
        &m,
        batch.id,
        SetLink {
            model: "invoice".into(),
            odoo_id: 900,
            project_odoo_id: Some(30),
            project_id: None,
        },
    )
    .await?;
    // No se puede enlazar a una obra que no viene en el paquete.
    assert!(mh_odoo::set_link(
        &mut tx,
        &m,
        batch.id,
        SetLink {
            model: "invoice".into(),
            odoo_id: 900,
            project_odoo_id: Some(99),
            project_id: None,
        },
    )
    .await
    .is_err());
    tx.commit().await?;

    // El mismo paquete no se prepara dos veces.
    let (mut tx, m) = ctx(&db, s.mh, s.fer).await;
    assert!(matches!(
        mh_odoo::stage(&mut tx, s.mh, &m, &bytes).await,
        Err(OdooError::Conflict(_))
    ));
    drop(tx);

    let (mut tx, m) = ctx(&db, s.mh, s.fer).await;
    let done = mh_odoo::commit(&mut tx, s.mh, &m, batch.id).await?;
    assert_eq!(done.status, "committed");
    let r = done.result.expect("resultado");
    assert_eq!(r["partners"]["created"], 2);
    assert_eq!(r["partners"]["skipped"], 1);
    assert_eq!(r["sale_orders"]["created"], 1);
    assert_eq!(r["projects"]["created"], 2);
    assert_eq!(r["invoices"]["created"], 2);
    assert_eq!(r["invoices"]["skipped"], 1);
    assert_eq!(r["expenses"]["created"], 1);

    // Folio conservado, estado y obra activa ligada a la orden.
    let (folio, status, total): (String, String, rust_decimal::Decimal) = sqlx::query_as(
        "SELECT folio, status, amount_total FROM mh.sales_orders WHERE odoo_ref = 'sale.order:500'",
    )
    .fetch_one(&mut *tx)
    .await?;
    assert_eq!((folio.as_str(), status.as_str()), ("S00412", "sale_order"));
    assert_eq!(total, dec!(116000.00));
    let (pstatus, stage, lines): (String, String, i64) = sqlx::query_as(
        "SELECT p.status, p.stage, (SELECT count(*) FROM mh.project_budget_lines l WHERE l.project_id = p.id) \
         FROM mh.projects p WHERE odoo_ref = 'project.project:30'",
    )
    .fetch_one(&mut *tx)
    .await?;
    assert_eq!(
        (pstatus.as_str(), stage.as_str(), lines),
        ("active", "wm_activas", 1)
    );
    let (stage31,): (String,) =
        sqlx::query_as("SELECT stage FROM mh.projects WHERE odoo_ref = 'project.project:31'")
            .fetch_one(&mut *tx)
            .await?;
    assert_eq!(stage31, "terminadas_mh");
    // El siguiente folio nuevo no choca con los migrados.
    let (next,): (i64,) = sqlx::query_as("SELECT mh.next_folio('S')")
        .fetch_one(&mut *tx)
        .await?;
    assert!(next > 412, "{next}");
    // Proveedor con RFC inválido: sin RFC.
    let (rfc,): (Option<String>,) =
        sqlx::query_as("SELECT rfc::text FROM mh.parties WHERE odoo_ref = 'res.partner:8'")
            .fetch_one(&mut *tx)
            .await?;
    assert_eq!(rfc, None);
    tx.commit().await?;

    // Contabilidad consulta el histórico; conserva UUID, saldo y obra.
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    let h = mh_odoo::historical_invoices(&mut tx, &m, None).await?;
    assert_eq!(h.len(), 2);
    let a = h
        .iter()
        .find(|x| x.name == "INV/2026/0007")
        .expect("factura");
    assert_eq!(a.cfdi_uuid, Some(Uuid::parse_str(UUID_A)?));
    assert_eq!(a.amount_residual, dec!(8000.00));
    assert_eq!(a.sales_order_folio.as_deref(), Some("S00412"));
    assert_eq!(
        a.project_name.as_deref(),
        Some("Remodelación Tienda Apodaca")
    );
    // No se edita (solo admin corrige la obra).
    assert!(
        mh_odoo::relink_invoice(&mut tx, &m, a.id, mh_odoo::Relink { project_id: None })
            .await
            .is_err()
    );
    drop(tx);
    let (mut tx, m) = ctx(&db, s.mh, s.fer).await;
    let r = sqlx::query(
        "UPDATE mh.historical_invoices SET amount_total = 1 WHERE name = 'INV/2026/0007'",
    )
    .execute(&mut *tx)
    .await;
    assert!(r.is_err(), "importes del histórico no se editan");
    drop(tx);
    let (mut tx, m2) = ctx(&db, s.mh, s.fer).await;
    let _ = m;
    mh_odoo::relink_invoice(&mut tx, &m2, a.id, mh_odoo::Relink { project_id: None }).await?;
    tx.commit().await?;

    // Ventas no ve el histórico; otra razón social tampoco.
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await;
    assert!(matches!(
        mh_odoo::historical_invoices(&mut tx, &m, None).await,
        Err(OdooError::Forbidden)
    ));
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM mh.historical_invoices")
        .fetch_one(&mut *tx)
        .await?;
    assert_eq!(n, 0);
    drop(tx);
    let (mut tx, _) = ctx(&db, s.mjgv, s.ana).await;
    let (n,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM mh.projects WHERE odoo_ref IS NOT NULL")
            .fetch_one(&mut *tx)
            .await?;
    assert_eq!(n, 0);
    drop(tx);

    // Un paquete posterior con los mismos registros no duplica nada.
    let (mut tx, m) = ctx(&db, s.mh, s.fer).await;
    let mut again = package();
    again["exported_at"] = json!("2026-12-11T12:00:00Z");
    let b2 = mh_odoo::stage(&mut tx, s.mh, &m, &serde_json::to_vec(&again)?).await?;
    let d2 = mh_odoo::commit(&mut tx, s.mh, &m, b2.id).await?;
    let r2 = d2.result.expect("resultado");
    assert_eq!(r2["sale_orders"]["created"], 0);
    assert_eq!(r2["sale_orders"]["existing"], 1);
    assert_eq!(r2["projects"]["existing"], 2);
    assert_eq!(r2["invoices"]["existing"], 2);
    // Un lote confirmado no se vuelve a confirmar.
    assert!(matches!(
        mh_odoo::commit(&mut tx, s.mh, &m, b2.id).await,
        Err(OdooError::Conflict(_))
    ));
    drop(tx);

    db.drop().await;
    Ok(())
}
