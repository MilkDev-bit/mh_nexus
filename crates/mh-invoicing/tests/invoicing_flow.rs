//! Facturación CFDI 4.0 (ingreso), cobranza y REP con el PAC simulado.

use mh_core::{CompanyId, UserId};
use mh_db::testing::TestDb;
use mh_db::{begin_company_tx, load_membership, Membership, Tx};
use mh_invoicing::invoices::{self as inv, CancelInvoice, NewInvoice, NewInvoiceLine};
use mh_invoicing::pac::Pac;
use mh_invoicing::payments::{self as pay, CancelPayment, NewAllocation, NewPayment};
use mh_invoicing::{catalogs, xml};
use mh_sales::SalesError;
use quick_xml::events::Event;
use quick_xml::Reader;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use uuid::Uuid;

type R = anyhow::Result<()>;
const PAC: Option<&Pac> = Some(&Pac::Simulated);

async fn ctx(db: &TestDb, c: CompanyId, u: UserId) -> anyhow::Result<(Tx, Membership)> {
    let mut tx = begin_company_tx(&db.app, c, u).await?;
    let m = load_membership(&mut tx, u).await?.expect("miembro");
    Ok((tx, m))
}

/// OV confirmada de MH y su única partida (1 × 150,000.00 + IVA 16 %).
async fn mh_order(tx: &mut Tx) -> anyhow::Result<(Uuid, Uuid)> {
    let r: (Uuid, Uuid) = sqlx::query_as(
        "SELECT o.id, l.id FROM mh.sales_orders o JOIN mh.sales_order_lines l ON l.order_id = o.id LIMIT 1",
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(r)
}

fn new_invoice(line: Uuid, qty: Decimal, metodo: &str, forma: &str) -> NewInvoice {
    NewInvoice {
        serie: None,
        uso_cfdi: "G03".into(),
        metodo_pago: metodo.into(),
        forma_pago: forma.into(),
        condiciones_pago: Some("Estimación 1".into()),
        receptor_nombre: None,
        tipo_cambio: None,
        project_id: None,
        replaces_invoice_id: None,
        lines: vec![NewInvoiceLine {
            sales_order_line_id: line,
            quantity: qty,
            clave_prod_serv: Some("72141100".into()),
            clave_unidad: "E48".into(),
            no_identificacion: None,
            objeto_imp: None,
            iva_retention_rate: None,
        }],
    }
}

/// Valor del atributo en el primer elemento `name` que lo tenga. Recorre el
/// documento completo, así que además verifica que esté bien formado.
fn attr(xml_text: &str, name: &str, key: &str) -> Option<String> {
    let mut r = Reader::from_str(xml_text);
    let mut found = None;
    loop {
        match r.read_event().expect("XML bien formado") {
            Event::Eof => return found,
            Event::Start(e) | Event::Empty(e)
                if found.is_none() && e.name().as_ref() == name.as_bytes() =>
            {
                found = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.as_ref() == key.as_bytes())
                    .map(|a| a.unescape_value().expect("valor").into_owned());
            }
            _ => {}
        }
    }
}

async fn profit(db: &TestDb) -> anyhow::Result<(Decimal, Decimal, Decimal)> {
    let s = &db.seed;
    let mut tx = begin_company_tx(&db.app, s.mh, s.fer).await?;
    let r: (Decimal, Decimal, Decimal) = sqlx::query_as(
        "SELECT facturado, cobrado, por_cobrar FROM mh.project_profitability WHERE external_obra_id = 'OBRA-MH-1'",
    )
    .fetch_one(&mut *tx)
    .await?;
    Ok(r)
}

#[tokio::test]
async fn ppd_invoice_partial_payment_and_rep() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let (order, line) = mh_order(&mut tx).await?;

    // Estimación del 40 %: 60,000.00 + IVA 9,600.00.
    let d = inv::create(
        &mut tx,
        &m,
        order,
        new_invoice(line, dec!(0.4), "PPD", "99"),
    )
    .await?;
    assert_eq!(d.summary.status, "draft");
    assert_eq!(d.summary.folio, None);
    assert_eq!(d.summary.subtotal, dec!(60000.00));
    assert_eq!(d.summary.total, dec!(69600.00));
    assert_eq!(d.summary.receptor_nombre, "CLIENTE MH");
    assert!(d.summary.project_id.is_some(), "la obra se toma de la OV");
    tx.commit().await?;

    // No se puede facturar más de lo vendido (0.4 + 0.7 > 1).
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let over = inv::create(
        &mut tx,
        &m,
        order,
        new_invoice(line, dec!(0.7), "PPD", "99"),
    )
    .await;
    assert!(
        matches!(over, Err(SalesError::Invalid(ref e)) if e.contains("se facturarían")),
        "{over:?}"
    );
    drop(tx);

    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let st = inv::stamp(&mut tx, &m, PAC, d.summary.id, d.summary.row_version).await?;
    assert_eq!(st.summary.status, "stamped");
    assert_eq!(st.summary.folio, Some(1));
    assert_eq!(st.summary.stamp_mode.as_deref(), Some("simulado"));
    let uuid = st.summary.cfdi_uuid.expect("uuid");
    let (_, x) = inv::xml(&mut tx, &m, d.summary.id).await?;
    assert!(
        x.contains("SIMULACION MH Nexus"),
        "el XML se declara simulado"
    );
    assert!(
        !x.contains("Sello=") && !x.contains("TimbreFiscalDigital"),
        "sin sello ni timbre inventados"
    );
    assert_eq!(
        attr(&x, "cfdi:Comprobante", "Version").as_deref(),
        Some("4.0")
    );
    assert_eq!(attr(&x, "cfdi:Comprobante", "Folio").as_deref(), Some("1"));
    assert_eq!(
        attr(&x, "cfdi:Comprobante", "SubTotal").as_deref(),
        Some("60000.00")
    );
    assert_eq!(
        attr(&x, "cfdi:Comprobante", "Total").as_deref(),
        Some("69600.00")
    );
    assert_eq!(
        attr(&x, "cfdi:Comprobante", "MetodoPago").as_deref(),
        Some("PPD")
    );
    assert_eq!(
        attr(&x, "cfdi:Comprobante", "FormaPago").as_deref(),
        Some("99")
    );
    assert_eq!(
        attr(&x, "cfdi:Comprobante", "Exportacion").as_deref(),
        Some("01")
    );
    assert_eq!(
        attr(&x, "cfdi:Comprobante", "LugarExpedicion").as_deref(),
        Some("64000")
    );
    assert_eq!(
        attr(&x, "cfdi:Emisor", "Rfc").as_deref(),
        Some("MSE150301AB1")
    );
    assert_eq!(attr(&x, "cfdi:Receptor", "UsoCFDI").as_deref(), Some("G03"));
    assert_eq!(
        attr(&x, "cfdi:Receptor", "DomicilioFiscalReceptor").as_deref(),
        Some("64000")
    );
    assert_eq!(
        attr(&x, "cfdi:Concepto", "Cantidad").as_deref(),
        Some("0.4")
    );
    assert_eq!(
        attr(&x, "cfdi:Concepto", "ObjetoImp").as_deref(),
        Some("02")
    );
    assert_eq!(
        attr(&x, "cfdi:Traslado", "TasaOCuota").as_deref(),
        Some("0.160000")
    );
    assert_eq!(
        attr(&x, "cfdi:Impuestos", "TotalImpuestosTrasladados").as_deref(),
        Some("9600.00")
    );
    tx.commit().await?;

    // Pago de la mitad: parcialidad 1, saldo 34,800.00.
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let customer = st.summary.customer_id;
    let p = pay::create(
        &mut tx,
        &m,
        NewPayment {
            customer_id: customer,
            paid_at: chrono::Utc::now(),
            forma_pago: "03".into(),
            amount: dec!(34800.00),
            reference: Some("SPEI 123".into()),
            allocations: vec![NewAllocation {
                invoice_id: d.summary.id,
                amount: dec!(34800.00),
            }],
        },
    )
    .await?;
    assert_eq!(p.allocations[0].num_parcialidad, 1);
    assert_eq!(p.allocations[0].saldo_anterior, dec!(69600.00));
    assert_eq!(p.allocations[0].saldo_insoluto, dec!(34800.00));
    assert!(p.rep_required);
    assert_eq!(p.rep_status, "pendiente");
    tx.commit().await?;
    assert_eq!(
        profit(&db).await?,
        (dec!(60000.00), dec!(30000.00), dec!(34800.00))
    );

    // Un cobro mayor al saldo se rechaza.
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let too_much = pay::create(
        &mut tx,
        &m,
        NewPayment {
            customer_id: customer,
            paid_at: chrono::Utc::now(),
            forma_pago: "03".into(),
            amount: dec!(40000),
            reference: None,
            allocations: vec![NewAllocation {
                invoice_id: d.summary.id,
                amount: dec!(40000),
            }],
        },
    )
    .await;
    assert!(
        matches!(too_much, Err(SalesError::Invalid(ref e)) if e.contains("excede el saldo")),
        "{too_much:?}"
    );
    drop(tx);

    // REP con el impuesto prorrateado.
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let rep = pay::stamp_rep(&mut tx, &m, PAC, p.id, p.row_version).await?;
    assert_eq!(rep.rep_status, "timbrado");
    assert_eq!(rep.rep_folio, Some(1));
    let (_, rx) = pay::rep_xml(&mut tx, &m, p.id).await?;
    assert_eq!(
        attr(&rx, "cfdi:Comprobante", "TipoDeComprobante").as_deref(),
        Some("P")
    );
    assert_eq!(
        attr(&rx, "cfdi:Comprobante", "Moneda").as_deref(),
        Some("XXX")
    );
    assert_eq!(
        attr(&rx, "cfdi:Receptor", "UsoCFDI").as_deref(),
        Some("CP01")
    );
    assert_eq!(
        attr(&rx, "pago20:Totales", "MontoTotalPagos").as_deref(),
        Some("34800.00")
    );
    assert_eq!(
        attr(&rx, "pago20:Totales", "TotalTrasladosBaseIVA16").as_deref(),
        Some("30000.00")
    );
    assert_eq!(
        attr(&rx, "pago20:Totales", "TotalTrasladosImpuestoIVA16").as_deref(),
        Some("4800.00")
    );
    assert_eq!(
        attr(&rx, "pago20:DoctoRelacionado", "IdDocumento"),
        Some(uuid.to_string().to_uppercase())
    );
    assert_eq!(
        attr(&rx, "pago20:DoctoRelacionado", "ImpSaldoInsoluto").as_deref(),
        Some("34800.00")
    );
    assert_eq!(
        attr(&rx, "pago20:TrasladoDR", "BaseDR").as_deref(),
        Some("30000.00")
    );

    tx.commit().await?;

    // Con cobro vigente, la factura no se cancela.
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let st2 = inv::get(&mut tx, &m, d.summary.id).await?;
    let blocked = inv::cancel(
        &mut tx,
        &m,
        PAC,
        d.summary.id,
        CancelInvoice {
            row_version: st2.summary.row_version,
            motivo: "02".into(),
            replacement_invoice_id: None,
        },
    )
    .await;
    assert!(
        matches!(blocked, Err(SalesError::Conflict(ref e)) if e.contains("cobros vigentes")),
        "{blocked:?}"
    );
    drop(tx);

    // Cancelar el cobro cancela su REP; luego sí se cancela la factura.
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let c = pay::cancel(
        &mut tx,
        &m,
        PAC,
        p.id,
        CancelPayment {
            row_version: rep.row_version,
            reason: "Depósito devuelto".into(),
        },
    )
    .await?;
    assert_eq!(
        (c.status.as_str(), c.rep_status.as_str()),
        ("cancelled", "cancelado")
    );
    let st3 = inv::get(&mut tx, &m, d.summary.id).await?;
    assert_eq!(st3.summary.saldo, dec!(69600.00));
    let cx = inv::cancel(
        &mut tx,
        &m,
        PAC,
        d.summary.id,
        CancelInvoice {
            row_version: st3.summary.row_version,
            motivo: "02".into(),
            replacement_invoice_id: None,
        },
    )
    .await?;
    assert_eq!(cx.summary.status, "cancelled");
    assert_eq!(cx.header.cancel_motivo.as_deref(), Some("02"));
    tx.commit().await?;
    assert_eq!(profit(&db).await?, (dec!(0.00), dec!(0.00), dec!(0.00)));

    // La bitácora guarda timbrado y cancelación.
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mh.audit_log WHERE entity = 'invoice' AND entity_id = $1 AND action = 'status_change'",
    )
    .bind(d.summary.id)
    .fetch_one(&db.admin)
    .await?;
    assert_eq!(n, 2);
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn discarded_drafts_free_the_quantity_and_folios_have_no_gaps() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let (order, line) = mh_order(&mut tx).await?;
    let a = inv::create(
        &mut tx,
        &m,
        order,
        new_invoice(line, dec!(0.6), "PUE", "03"),
    )
    .await?;
    let b = inv::create(
        &mut tx,
        &m,
        order,
        new_invoice(line, dec!(0.4), "PUE", "03"),
    )
    .await?;
    let ov = inv::invoiceable(&mut tx, &m, order).await?;
    assert_eq!(ov.lines[0].disponible, dec!(0));
    inv::discard(&mut tx, &m, a.summary.id, a.summary.row_version).await?;
    let ov = inv::invoiceable(&mut tx, &m, order).await?;
    assert_eq!(ov.lines[0].disponible, dec!(0.6));
    // El borrador descartado no consumió folio.
    let sb = inv::stamp(&mut tx, &m, PAC, b.summary.id, b.summary.row_version).await?;
    assert_eq!(sb.summary.folio, Some(1));

    // PUE: el cobro no requiere REP.
    let p = pay::create(
        &mut tx,
        &m,
        NewPayment {
            customer_id: sb.summary.customer_id,
            paid_at: chrono::Utc::now(),
            forma_pago: "03".into(),
            amount: dec!(69600.00),
            reference: None,
            allocations: vec![NewAllocation {
                invoice_id: b.summary.id,
                amount: dec!(69600.00),
            }],
        },
    )
    .await?;
    assert!(!p.rep_required);
    assert_eq!(p.rep_status, "no_aplica");
    let r = pay::stamp_rep(&mut tx, &m, PAC, p.id, p.row_version).await;
    assert!(matches!(r, Err(SalesError::Invalid(_))), "{r:?}");
    tx.commit().await?;
    assert_eq!(
        profit(&db).await?,
        (dec!(60000.00), dec!(60000.00), dec!(0.00))
    );
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn substitution_with_motivo_01() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let (order, line) = mh_order(&mut tx).await?;
    let a = inv::create(&mut tx, &m, order, new_invoice(line, dec!(1), "PPD", "99")).await?;
    let a = inv::stamp(&mut tx, &m, PAC, a.summary.id, a.summary.row_version).await?;

    // Sin sustituta timbrada, el motivo 01 no procede.
    let early = inv::cancel(
        &mut tx,
        &m,
        PAC,
        a.summary.id,
        CancelInvoice {
            row_version: a.summary.row_version,
            motivo: "01".into(),
            replacement_invoice_id: None,
        },
    )
    .await;
    assert!(matches!(early, Err(SalesError::Invalid(_))), "{early:?}");

    // La sustituta puede facturar la misma cantidad: la original deja de contar.
    let mut n = new_invoice(line, dec!(1), "PPD", "99");
    n.uso_cfdi = "I01".into();
    n.replaces_invoice_id = Some(a.summary.id);
    let b = inv::create(&mut tx, &m, order, n).await?;
    let b = inv::stamp(&mut tx, &m, PAC, b.summary.id, b.summary.row_version).await?;
    assert_eq!(b.summary.folio, Some(2));
    let (_, bx) = inv::xml(&mut tx, &m, b.summary.id).await?;
    assert_eq!(
        attr(&bx, "cfdi:CfdiRelacionados", "TipoRelacion").as_deref(),
        Some("04")
    );
    assert_eq!(
        attr(&bx, "cfdi:CfdiRelacionado", "UUID"),
        a.summary.cfdi_uuid.map(|u| u.to_string().to_uppercase())
    );

    tx.commit().await?;

    // Con sustituta timbrada, cancelar con 02 se rechaza; con 01 procede.
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let a = inv::get(&mut tx, &m, a.summary.id).await?;
    let wrong = inv::cancel(
        &mut tx,
        &m,
        PAC,
        a.summary.id,
        CancelInvoice {
            row_version: a.summary.row_version,
            motivo: "02".into(),
            replacement_invoice_id: None,
        },
    )
    .await;
    assert!(matches!(wrong, Err(SalesError::Invalid(_))), "{wrong:?}");
    drop(tx);
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let a = inv::get(&mut tx, &m, a.summary.id).await?;
    let c = inv::cancel(
        &mut tx,
        &m,
        PAC,
        a.summary.id,
        CancelInvoice {
            row_version: a.summary.row_version,
            motivo: "01".into(),
            replacement_invoice_id: Some(b.summary.id),
        },
    )
    .await?;
    assert_eq!(c.summary.status, "cancelled");
    assert_eq!(c.header.cancel_replacement_uuid, b.summary.cfdi_uuid);
    assert_eq!(c.replaced_by.len(), 1);
    let ov = inv::invoiceable(&mut tx, &m, order).await?;
    assert_eq!(ov.lines[0].disponible, dec!(0));
    tx.commit().await?;
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn fiscal_rules_are_enforced() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let (order, line) = mh_order(&mut tx).await?;
    let cases: Vec<(NewInvoice, &str)> = vec![
        (
            {
                let mut n = new_invoice(line, dec!(1), "PPD", "99");
                n.uso_cfdi = "D01".into();
                n
            },
            "UsoCFDI",
        ),
        (new_invoice(line, dec!(1), "PPD", "03"), "PPD"),
        (new_invoice(line, dec!(1), "PUE", "99"), "PUE"),
        (
            {
                let mut n = new_invoice(line, dec!(1), "PUE", "03");
                n.receptor_nombre = Some("Cliente MH, S.A. de C.V.".into());
                n
            },
            "régimen societario",
        ),
        (
            {
                let mut n = new_invoice(line, dec!(1), "PUE", "03");
                n.lines[0].clave_prod_serv = None;
                n
            },
            "ClaveProdServ",
        ),
    ];
    for (n, expect) in cases {
        let (mut t, m) = ctx(&db, s.mh, s.gil).await?;
        let r = inv::create(&mut t, &m, order, n).await;
        assert!(
            matches!(r, Err(SalesError::Invalid(ref e)) if e.contains(expect)),
            "{expect}: {r:?}"
        );
    }

    // Sin PAC configurado: 503, no un timbre inventado.
    let d = inv::create(&mut tx, &m, order, new_invoice(line, dec!(1), "PUE", "03")).await?;
    let r = inv::stamp(&mut tx, &m, None, d.summary.id, d.summary.row_version).await;
    assert!(matches!(r, Err(SalesError::Unavailable)), "{r:?}");
    let d = inv::stamp(&mut tx, &m, PAC, d.summary.id, d.summary.row_version).await?;
    tx.commit().await?;

    // Timbrada = inmutable, aun con SQL directo del rol de la app.
    for sql in [
        "UPDATE mh.invoices SET status = 'draft' WHERE id = $1",
        "UPDATE mh.invoices SET xml = '<x/>' WHERE id = $1",
        "UPDATE mh.invoices SET folio = 99 WHERE id = $1",
        "UPDATE mh.invoices SET subtotal = 1 WHERE id = $1",
        "DELETE FROM mh.invoices WHERE id = $1",
        "DELETE FROM mh.invoice_lines WHERE invoice_id = $1",
    ] {
        let mut tx = begin_company_tx(&db.app, s.mh, s.gil).await?;
        let r = sqlx::query(sql).bind(d.summary.id).execute(&mut *tx).await;
        assert!(r.is_err(), "{sql} debió fallar");
    }

    // Cliente sin datos fiscales.
    sqlx::query("UPDATE mh.parties SET rfc = NULL WHERE id = $1")
        .bind(d.summary.customer_id)
        .execute(&db.admin)
        .await?;
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let r = inv::create(
        &mut tx,
        &m,
        order,
        new_invoice(line, dec!(0.1), "PUE", "03"),
    )
    .await;
    assert!(
        matches!(r, Err(SalesError::Invalid(ref e)) if e.contains("RFC")),
        "{r:?}"
    );
    drop(tx);

    // Una OV no confirmada no se factura; una OV con facturas no se cancela.
    let mut tx = begin_company_tx(&db.app, s.mh, s.fer).await?;
    let q: Uuid = sqlx::query_scalar(
        "INSERT INTO mh.sales_orders (company_id, customer_id, nombre_proyecto_obra)
         SELECT company_id, customer_id, 'Otra' FROM mh.sales_orders WHERE id = $1 RETURNING id",
    )
    .bind(order)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let r = inv::create(&mut tx, &m, q, new_invoice(line, dec!(1), "PUE", "03")).await;
    assert!(matches!(r, Err(SalesError::Conflict(_))), "{r:?}");
    drop(tx);
    let mut tx = begin_company_tx(&db.app, s.mh, s.fer).await?;
    let r = sqlx::query("UPDATE mh.sales_orders SET status = 'cancelled' WHERE id = $1")
        .bind(order)
        .execute(&mut *tx)
        .await;
    assert!(r.is_err(), "OV con factura vigente no se cancela");
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn roles_and_company_isolation() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await?;
    let (order, line) = mh_order(&mut tx).await?;
    let d = inv::create(&mut tx, &m, order, new_invoice(line, dec!(1), "PUE", "03")).await?;
    tx.commit().await?;

    // Ventas consulta pero no factura; Operaciones y Compras no ven facturas.
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await?;
    assert_eq!(inv::list(&mut tx, &m, &Default::default()).await?.len(), 1);
    let r = inv::create(
        &mut tx,
        &m,
        order,
        new_invoice(line, dec!(0.1), "PUE", "03"),
    )
    .await;
    assert!(matches!(r, Err(SalesError::Forbidden)));
    drop(tx);
    for who in [s.beto, s.dana] {
        let (mut tx, m) = ctx(&db, s.mh, who).await?;
        assert!(matches!(
            inv::list(&mut tx, &m, &Default::default()).await,
            Err(SalesError::Forbidden)
        ));
        assert!(matches!(
            pay::list(&mut tx, &m).await,
            Err(SalesError::Forbidden)
        ));
    }

    // Otra razón social no ve la factura ni puede facturar la OV de MH.
    let (mut tx, m) = ctx(&db, s.cfn, s.carla).await?;
    assert!(inv::list(&mut tx, &m, &Default::default())
        .await?
        .is_empty());
    assert!(matches!(
        inv::get(&mut tx, &m, d.summary.id).await,
        Err(SalesError::NotFound)
    ));
    let r = inv::create(
        &mut tx,
        &m,
        order,
        new_invoice(line, dec!(0.1), "PUE", "03"),
    )
    .await;
    assert!(matches!(r, Err(SalesError::NotFound)), "{r:?}");
    let r = inv::stamp(&mut tx, &m, PAC, d.summary.id, d.summary.row_version).await;
    assert!(matches!(r, Err(SalesError::NotFound)), "{r:?}");
    drop(tx);

    // Ni con SQL directo se apunta una partida de CFN a la OV de MH.
    let mut tx = begin_company_tx(&db.app, s.cfn, s.carla).await?;
    let r = sqlx::query(
        "INSERT INTO mh.invoice_lines (company_id, invoice_id, sales_order_line_id, quantity, clave_prod_serv,
                                       clave_unidad, description, unit, unit_price, tax_rate)
         VALUES (mh.current_company_id(), $1, $2, 1, '72141100', 'E48', '-', '-', 0, 0)",
    )
    .bind(d.summary.id)
    .bind(line)
    .execute(&mut *tx)
    .await;
    assert!(r.is_err());
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn concurrent_invoices_never_exceed_sold_quantity() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let (mut t1, m1) = ctx(&db, s.mh, s.gil).await?;
    let (order, line) = mh_order(&mut t1).await?;
    inv::create(
        &mut t1,
        &m1,
        order,
        new_invoice(line, dec!(0.6), "PUE", "03"),
    )
    .await?;

    let app = db.app.clone();
    let (mh, gil) = (s.mh, s.gil);
    let second = tokio::spawn(async move {
        let mut t2 = begin_company_tx(&app, mh, gil).await.expect("tx");
        let m2 = load_membership(&mut t2, gil)
            .await
            .expect("m")
            .expect("miembro");
        // Se bloquea en la partida de la OV hasta que t1 termine.
        let r = inv::create(
            &mut t2,
            &m2,
            order,
            new_invoice(line, dec!(0.6), "PUE", "03"),
        )
        .await;
        r.map(|_| ())
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(
        !second.is_finished(),
        "la segunda factura espera el bloqueo"
    );
    t1.commit().await?;
    let r = second.await?;
    assert!(
        matches!(r, Err(SalesError::Invalid(ref e)) if e.contains("se facturarían")),
        "{r:?}"
    );
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn catalog_rules_match_the_database() -> R {
    let db = TestDb::new().await?;
    let usos: Vec<&str> = catalogs::USOS
        .iter()
        .map(|u| u.code)
        .chain(["ZZZ"])
        .collect();
    let regs: Vec<&str> = catalogs::REGIMENES
        .iter()
        .map(|r| r.code)
        .chain(["999"])
        .collect();
    let mut checked = 0;
    for reg in &regs {
        for rfc in ["CFI010101AB1", "GOVM900215XY9"] {
            let db_ok: bool = sqlx::query_scalar("SELECT mh.sat_regimen_ok($1, $2)")
                .bind(rfc)
                .bind(reg)
                .fetch_one(&db.admin)
                .await?;
            assert_eq!(
                db_ok,
                catalogs::regimen_ok(rfc, reg),
                "régimen {reg} con {rfc}"
            );
        }
        for uso in &usos {
            let db_ok: bool = sqlx::query_scalar("SELECT mh.sat_uso_ok($1, $2)")
                .bind(reg)
                .bind(uso)
                .fetch_one(&db.admin)
                .await?;
            assert_eq!(
                db_ok,
                catalogs::uso_ok(reg, uso),
                "uso {uso} con régimen {reg}"
            );
            checked += 1;
        }
    }
    for f in catalogs::FORMAS_PAGO
        .iter()
        .map(|f| f.code)
        .chain(["07", "100"])
    {
        let db_ok: bool = sqlx::query_scalar("SELECT mh.sat_forma_pago_ok($1)")
            .bind(f)
            .fetch_one(&db.admin)
            .await?;
        assert_eq!(db_ok, catalogs::forma_pago_ok(f), "forma {f}");
    }
    assert!(checked > 500);
    let _ = xml::money(Decimal::ZERO);
    db.drop().await;
    Ok(())
}
