//! Flujo HTTP de Compras: requisición desde faltantes → aprobación por otra
//! persona → recepción → XML del proveedor → ejecución de la Explosión.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use identity_api::{router, AppState};
use mh_core::CompanyId;
use mh_db::testing::TestDb;
use serde_json::{json, Value};
use tower::ServiceExt;

type R = anyhow::Result<()>;

async fn send(
    db: &TestDb,
    method: Method,
    path: &str,
    token: &str,
    company: CompanyId,
    content_type: Option<&str>,
    body: Vec<u8>,
) -> anyhow::Result<(StatusCode, Value)> {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("x-company-id", company.to_string());
    if let Some(ct) = content_type {
        b = b.header("content-type", ct);
    }
    let res = router(AppState::new(db.app.clone(), None))
        .oneshot(b.body(Body::from(body))?)
        .await?;
    let status = res.status();
    let bytes = res.into_body().collect().await?.to_bytes();
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn req(
    db: &TestDb,
    method: Method,
    path: &str,
    token: &str,
    company: CompanyId,
    body: Option<Value>,
) -> anyhow::Result<(StatusCode, Value)> {
    match body {
        Some(v) => {
            send(
                db,
                method,
                path,
                token,
                company,
                Some("application/json"),
                serde_json::to_vec(&v)?,
            )
            .await
        }
        None => send(db, method, path, token, company, None, Vec::new()).await,
    }
}

fn dec(v: &Value) -> rust_decimal::Decimal {
    v.as_str()
        .expect("decimal como texto")
        .parse()
        .expect("decimal válido")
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
async fn requisition_approve_receive_invoice_execution() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();

    let (st, projects) = req(
        &db,
        Method::GET,
        "/api/v1/projects",
        &s.dana_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let project = projects[0]["id"].as_str().expect("id").to_string();
    let (st, suppliers) = req(
        &db,
        Method::GET,
        "/api/v1/parties?kind=supplier",
        &s.dana_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let supplier = suppliers[0]["id"].clone();

    // Ventas no compra.
    let (st, _) = req(
        &db,
        Method::POST,
        &format!("/api/v1/projects/{project}/requisitions"),
        &s.ana_token,
        s.mh,
        Some(json!({ "supplier_id": supplier })),
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Requisición desde faltantes (dana).
    let (st, po) = req(
        &db,
        Method::POST,
        &format!("/api/v1/projects/{project}/requisitions"),
        &s.dana_token,
        s.mh,
        Some(json!({ "supplier_id": supplier })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{po}");
    assert_eq!(po["folio"], "P00001");
    assert_eq!(
        dec(&po["amount_untaxed"]),
        "2304".parse::<rust_decimal::Decimal>()?
    );
    let id = po["id"].as_str().expect("id").to_string();
    let line = po["lines"][0]["id"].clone();

    // La misma persona no aprueba su OC.
    let (st, _) = req(
        &db,
        Method::POST,
        &format!("/api/v1/purchases/orders/{id}/actions"),
        &s.dana_token,
        s.mh,
        Some(json!({ "action": "approve", "row_version": po["row_version"] })),
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);

    // Otra persona de Compras sí.
    let (st, po) = req(
        &db,
        Method::POST,
        &format!("/api/v1/purchases/orders/{id}/actions"),
        &s.eli_token,
        s.mh,
        Some(json!({ "action": "approve", "row_version": po["row_version"] })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{po}");
    assert_eq!(po["status"], "approved");

    // Recepción con cantidad como número JSON → rechazada; como texto, aceptada.
    let (st, _) = req(
        &db,
        Method::POST,
        &format!("/api/v1/purchases/orders/{id}/receipts"),
        &s.dana_token,
        s.mh,
        Some(json!({ "lines": [{ "line_id": line, "quantity": 12.5 }] })),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let (st, po) = req(
        &db,
        Method::POST,
        &format!("/api/v1/purchases/orders/{id}/receipts"),
        &s.dana_token,
        s.mh,
        Some(json!({ "lines": [{ "line_id": line, "quantity": "12.5" }] })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{po}");
    assert_eq!(po["status"], "received");

    // XML: exige Content-Type XML.
    let xml = cfdi(
        "11111111-2222-4333-8444-555555555555",
        "PFI200101AA1",
        "MSE150301AB1",
        "2304.00",
    );
    let path = format!("/api/v1/purchases/orders/{id}/invoices");
    let (st, _) = send(
        &db,
        Method::POST,
        &path,
        &s.dana_token,
        s.mh,
        Some("application/json"),
        xml.clone().into_bytes(),
    )
    .await?;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, inv) = send(
        &db,
        Method::POST,
        &path,
        &s.dana_token,
        s.mh,
        Some("application/xml"),
        xml.into_bytes(),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{inv}");
    assert_eq!(inv["match_status"], "matched");
    assert_eq!(inv["sat_status"], "pending");

    // XML con DOCTYPE (XXE) → rechazado.
    let evil =
        "<?xml version=\"1.0\"?><!DOCTYPE x [<!ENTITY e SYSTEM \"file:///etc/passwd\">]><x>&e;</x>";
    let (st, _) = send(
        &db,
        Method::POST,
        &path,
        &s.dana_token,
        s.mh,
        Some("application/xml"),
        evil.as_bytes().to_vec(),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    // Cuerpo > 2 MiB → 413 antes de parsear.
    let big = vec![b' '; 2 * 1024 * 1024 + 10];
    let (st, _) = send(
        &db,
        Method::POST,
        &path,
        &s.dana_token,
        s.mh,
        Some("application/xml"),
        big,
    )
    .await?;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);

    // Salida a obra: la registra almacén/Compras (lleva costo); Operaciones no.
    let (st, b) = req(
        &db,
        Method::GET,
        &format!("/api/v1/projects/{project}/budget-lines"),
        &s.beto_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let bl = b["lines"][0]["id"].clone();
    let (st, mv) = req(
        &db, Method::POST, "/api/v1/stock-movements", &s.dana_token, s.mh,
        Some(json!({ "kind": "issue", "project_id": project, "budget_line_id": bl,
                     "description": "Cemento", "unit": "saco", "quantity": "10", "unit_cost": "184.32" })),
    ).await?;
    assert_eq!(st, StatusCode::CREATED, "{mv}");
    let (st, _) = req(
        &db,
        Method::POST,
        "/api/v1/stock-movements",
        &s.beto_token,
        s.mh,
        Some(
            json!({ "kind": "issue", "project_id": project, "budget_line_id": bl,
                     "description": "Cemento", "unit": "saco", "quantity": "1", "unit_cost": "0" }),
        ),
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Operaciones ve cantidades, no costos.
    let (st, ex) = req(
        &db,
        Method::GET,
        &format!("/api/v1/projects/{project}/execution"),
        &s.beto_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{ex}");
    assert_eq!(ex["costs_visible"], false);
    assert!(ex["lines"][0]["budget_amt"].is_null());
    assert!(ex["totals"].is_null());
    assert_eq!(
        ex["lines"][0]["issued_qty"]
            .as_str()
            .map(|v| v.trim_end_matches('0').trim_end_matches('.')),
        Some("10")
    );

    // Compras ve importes.
    let (st, ex) = req(
        &db,
        Method::GET,
        &format!("/api/v1/projects/{project}/execution"),
        &s.dana_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ex["costs_visible"], true);
    assert!(ex["totals"]["recibido"].is_string());
    Ok(())
}

#[tokio::test]
async fn purchase_order_of_another_company_is_404() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (_, projects) = req(
        &db,
        Method::GET,
        "/api/v1/projects",
        &s.dana_token,
        s.mh,
        None,
    )
    .await?;
    let project = projects[0]["id"].as_str().expect("id").to_string();
    let (_, suppliers) = req(
        &db,
        Method::GET,
        "/api/v1/parties?kind=supplier",
        &s.dana_token,
        s.mh,
        None,
    )
    .await?;
    let (st, po) = req(
        &db,
        Method::POST,
        &format!("/api/v1/projects/{project}/requisitions"),
        &s.dana_token,
        s.mh,
        Some(json!({ "supplier_id": suppliers[0]["id"] })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let id = po["id"].as_str().expect("id");

    // carla administra CFN: con su empresa activa, la OC de MH no existe.
    let (st, _) = req(
        &db,
        Method::GET,
        &format!("/api/v1/purchases/orders/{id}"),
        &s.carla_token,
        s.cfn,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // Y su membresía revocada en MH no le abre la puerta.
    let (st, _) = req(
        &db,
        Method::GET,
        &format!("/api/v1/purchases/orders/{id}"),
        &s.carla_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // El listado de CFN no trae nada de MH.
    let (st, list) = req(
        &db,
        Method::GET,
        "/api/v1/purchases/orders",
        &s.carla_token,
        s.cfn,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert!(list
        .as_array()
        .expect("lista")
        .iter()
        .all(|o| o["id"] != po["id"]));
    Ok(())
}
