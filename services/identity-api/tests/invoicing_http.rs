//! Facturación y cobranza por HTTP: decimales como texto, roles, 503 sin
//! PAC, descarga del XML y aislamiento entre razones sociales.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use identity_api::{router, AppState};
use mh_core::CompanyId;
use mh_db::testing::TestDb;
use mh_invoicing::pac::Pac;
use serde_json::{json, Value};
use tower::ServiceExt;

type R = anyhow::Result<()>;

struct Resp {
    status: StatusCode,
    json: Value,
    text: String,
    content_type: String,
    disposition: String,
}

async fn call(
    db: &TestDb,
    pac: bool,
    method: Method,
    path: &str,
    token: &str,
    company: CompanyId,
    body: Option<Value>,
) -> anyhow::Result<Resp> {
    let b = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("x-company-id", company.to_string());
    let r = match body {
        Some(v) => b
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&v)?))?,
        None => b.body(Body::empty())?,
    };
    let state = AppState::new(db.app.clone(), None).with_pac(pac.then_some(Pac::Simulated));
    let res = router(state).oneshot(r).await?;
    let status = res.status();
    let h = |k: &str| {
        res.headers()
            .get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    };
    let (content_type, disposition) = (h("content-type"), h("content-disposition"));
    let bytes = res.into_body().collect().await?.to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok(Resp {
        status,
        json: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        text,
        content_type,
        disposition,
    })
}

#[tokio::test]
async fn invoice_stamp_collect_and_profitability() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let orders = call(
        &db,
        true,
        Method::GET,
        "/api/v1/sales/orders",
        &s.gil_token,
        s.mh,
        None,
    )
    .await;
    // Facturación no necesariamente lista OV; Ventas sí.
    let orders = match orders {
        Ok(r) if r.status == StatusCode::OK => r.json,
        _ => {
            call(
                &db,
                true,
                Method::GET,
                "/api/v1/sales/orders",
                &s.ana_token,
                s.mh,
                None,
            )
            .await?
            .json
        }
    };
    let order = orders
        .as_array()
        .and_then(|a| a.first())
        .and_then(|o| o["id"].as_str())
        .expect("OV")
        .to_string();
    let path = format!("/api/v1/sales/orders/{order}/invoices");
    let inv = call(&db, true, Method::GET, &path, &s.gil_token, s.mh, None).await?;
    assert_eq!(inv.status, StatusCode::OK, "{}", inv.json);
    assert_eq!(inv.json["faltantes"], json!([]));
    assert_eq!(inv.json["lines"][0]["disponible"], "1.000000");
    let line = inv.json["lines"][0]["id"]
        .as_str()
        .expect("partida")
        .to_string();

    let body = |qty: Value| {
        json!({
            "uso_cfdi": "G03", "metodo_pago": "PPD", "forma_pago": "99",
            "lines": [{ "sales_order_line_id": line, "quantity": qty, "clave_prod_serv": "72141100", "clave_unidad": "E48" }]
        })
    };
    // Cantidad como número JSON: rechazada (los decimales viajan como texto).
    let r = call(
        &db,
        true,
        Method::POST,
        &path,
        &s.gil_token,
        s.mh,
        Some(body(json!(0.4))),
    )
    .await?;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    // Campo desconocido (p. ej. intentar fijar el precio): rechazado.
    let mut extra = body(json!("0.4"));
    extra["lines"][0]["unit_price"] = json!("1.00");
    let r = call(
        &db,
        true,
        Method::POST,
        &path,
        &s.gil_token,
        s.mh,
        Some(extra),
    )
    .await?;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    // Ventas consulta pero no factura.
    let r = call(
        &db,
        true,
        Method::POST,
        &path,
        &s.ana_token,
        s.mh,
        Some(body(json!("0.4"))),
    )
    .await?;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    let r = call(
        &db,
        true,
        Method::POST,
        &path,
        &s.gil_token,
        s.mh,
        Some(body(json!("0.4"))),
    )
    .await?;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    assert_eq!(r.json["total"], "69600.00");
    assert_eq!(r.json["iva_trasladado"], "9600.00");
    let id = r.json["id"].as_str().expect("id").to_string();
    let rv = r.json["row_version"].clone();

    // Sin PAC configurado: 503.
    let stamp = format!("/api/v1/invoices/{id}/stamp");
    let r = call(
        &db,
        false,
        Method::POST,
        &stamp,
        &s.gil_token,
        s.mh,
        Some(json!({ "row_version": rv })),
    )
    .await?;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    let r = call(
        &db,
        true,
        Method::POST,
        &stamp,
        &s.gil_token,
        s.mh,
        Some(json!({ "row_version": rv })),
    )
    .await?;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["stamp_mode"], "simulado");
    assert_eq!(r.json["folio"], 1);
    let customer = r.json["customer_id"].as_str().expect("cliente").to_string();

    let x = call(
        &db,
        true,
        Method::GET,
        &format!("/api/v1/invoices/{id}/xml"),
        &s.gil_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(x.status, StatusCode::OK);
    assert!(x.content_type.starts_with("application/xml"));
    assert_eq!(
        x.disposition,
        "attachment; filename=\"F1_CFI010101AB1.xml\""
    );
    assert!(x.text.contains("Folio=\"1\"") && x.text.contains("SIMULACION"));

    // Otra razón social: 404 (no se distingue de "no existe").
    let r = call(
        &db,
        true,
        Method::GET,
        &format!("/api/v1/invoices/{id}"),
        &s.carla_token,
        s.cfn,
        None,
    )
    .await?;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    // La cabecera de otra empresa sin membresía: 403.
    let r = call(
        &db,
        true,
        Method::GET,
        &format!("/api/v1/invoices/{id}"),
        &s.gil_token,
        s.cfn,
        None,
    )
    .await?;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // Operaciones no ve facturas.
    let r = call(
        &db,
        true,
        Method::GET,
        "/api/v1/invoices",
        &s.beto_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // Cobro parcial y REP.
    let r = call(
        &db,
        true,
        Method::POST,
        "/api/v1/payments",
        &s.gil_token,
        s.mh,
        Some(json!({
            "customer_id": customer, "paid_at": "2026-12-15T17:00:00Z", "forma_pago": "03",
            "amount": "34800.00", "reference": "SPEI 123",
            "allocations": [{ "invoice_id": id, "amount": "34800.00" }]
        })),
    )
    .await?;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    assert_eq!(r.json["rep_status"], "pendiente");
    assert_eq!(r.json["rep_due_on"], "2027-01-05");
    let pid = r.json["id"].as_str().expect("cobro").to_string();
    let list = call(
        &db,
        true,
        Method::GET,
        "/api/v1/payments",
        &s.gil_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(list.json["resumen"]["por_cobrar"], "34800.00");
    assert_eq!(list.json["resumen"]["reps_pendientes"], 1);
    let r = call(
        &db,
        true,
        Method::POST,
        &format!("/api/v1/payments/{pid}/rep"),
        &s.gil_token,
        s.mh,
        Some(json!({ "row_version": r.json["row_version"] })),
    )
    .await?;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["rep_status"], "timbrado");
    let x = call(
        &db,
        true,
        Method::GET,
        &format!("/api/v1/payments/{pid}/rep/xml"),
        &s.gil_token,
        s.mh,
        None,
    )
    .await?;
    assert!(
        x.text.contains("FechaPago=\"2026-12-15T11:00:00\""),
        "hora del centro"
    );
    assert!(x.text.contains("MontoTotalPagos=\"34800.00\""));

    // Rentabilidad sobre lo facturado y cobrado (Ana tiene CAN_VIEW_PROFITABILITY).
    let p = call(
        &db,
        true,
        Method::GET,
        "/api/v1/profitability",
        &s.ana_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(p.status, StatusCode::OK);
    let o = &p.json["projects"][0];
    assert_eq!(o["facturado"], "60000.00");
    assert_eq!(o["cobrado"], "30000.00");
    assert_eq!(o["por_cobrar"], "34800.00");
    assert_eq!(o["por_facturar"], "90000.00");
    assert_eq!(o["flujo"], "30000.00");
    assert_eq!(p.json["summary"]["facturado"], "60000.00");

    // Catálogos y modo del PAC visibles para la interfaz.
    let c = call(
        &db,
        true,
        Method::GET,
        "/api/v1/invoicing/catalogs",
        &s.beto_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(c.status, StatusCode::OK);
    assert_eq!(c.json["pac_mode"], "simulado");
    assert!(c.json["usos"].as_array().is_some_and(|u| u.len() > 20));
    db.drop().await;
    Ok(())
}
