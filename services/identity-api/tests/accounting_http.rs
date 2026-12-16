//! Contabilidad y bancos por HTTP: permisos, cuadre, CSV y aislamiento.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use identity_api::{router, AppState};
use mh_core::CompanyId;
use mh_db::testing::TestDb;
use serde_json::{json, Value};
use tower::ServiceExt;

async fn req(
    app: &Router,
    method: Method,
    path: &str,
    token: &str,
    company: CompanyId,
    body: Option<(&str, Vec<u8>)>,
) -> anyhow::Result<(StatusCode, Value)> {
    let b = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("x-company-id", company.to_string());
    let r = match body {
        Some((ct, bytes)) => b.header("content-type", ct).body(Body::from(bytes))?,
        None => b.body(Body::empty())?,
    };
    let res = app.clone().oneshot(r).await?;
    let status = res.status();
    let bytes = res.into_body().collect().await?.to_bytes();
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn j(v: Value) -> Option<(&'static str, Vec<u8>)> {
    Some((
        "application/json",
        serde_json::to_vec(&v).unwrap_or_default(),
    ))
}

#[tokio::test]
async fn accounting_flow_over_http() -> anyhow::Result<()> {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let app = router(AppState::new(db.app.clone(), None));
    let h = s.hugo_token.as_str();

    // Facturación no entra.
    let (st, _) = req(
        &app,
        Method::GET,
        "/api/v1/accounting/accounts",
        &s.gil_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, v) = req(
        &app,
        Method::POST,
        "/api/v1/accounting/accounts/base",
        h,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, accts) = req(
        &app,
        Method::GET,
        "/api/v1/accounting/accounts",
        h,
        s.mh,
        None,
    )
    .await?;
    let id = |code: &str| {
        accts
            .as_array()
            .into_iter()
            .flatten()
            .find(|a| a["code"] == code)
            .map(|a| a["id"].clone())
            .unwrap_or(Value::Null)
    };

    let (st, e) = req(
        &app,
        Method::POST,
        "/api/v1/accounting/entries",
        h,
        s.mh,
        j(json!({
            "kind": "ingreso", "entry_date": "2026-12-04", "concept": "Cobro",
            "lines": [
                {"account_id": id("102-01"), "debit": "1160.00"},
                {"account_id": id("105-01"), "credit": "1160.00"}
            ]
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{e}");
    assert_eq!(e["total"], "1160.00", "importes como texto");
    let eid = e["id"].as_str().unwrap_or_default().to_owned();
    // Versión vieja: 409.
    let (st, _) = req(
        &app,
        Method::POST,
        &format!("/api/v1/accounting/entries/{eid}/post"),
        h,
        s.mh,
        j(json!({"row_version": 99})),
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, p) = req(
        &app,
        Method::POST,
        &format!("/api/v1/accounting/entries/{eid}/post"),
        h,
        s.mh,
        j(json!({"row_version": e["row_version"]})),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert_eq!(p["folio"], 1);

    let (st, b) = req(
        &app,
        Method::POST,
        "/api/v1/banks/accounts",
        h,
        s.mh,
        j(json!({
            "name": "Operativa", "bank_name": "Banco Ficticio", "account_last4": "0042",
            "ledger_account_id": id("102-01")
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{b}");
    let bid = b["id"].as_str().unwrap_or_default().to_owned();
    let csv = b"fecha,descripcion,referencia,cargo,abono\n2026-12-05,SPEI,R1,,1160.00\n".to_vec();
    let (st, _) = req(
        &app,
        Method::POST,
        &format!("/api/v1/banks/accounts/{bid}/import"),
        h,
        s.mh,
        Some(("application/json", csv.clone())),
    )
    .await?;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, r) = req(
        &app,
        Method::POST,
        &format!("/api/v1/banks/accounts/{bid}/import"),
        h,
        s.mh,
        Some(("text/csv", csv)),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["inserted"], 1);
    let (_, lines) = req(
        &app,
        Method::GET,
        &format!("/api/v1/banks/accounts/{bid}/lines?status=pending"),
        h,
        s.mh,
        None,
    )
    .await?;
    let lid = lines[0]["id"].as_str().unwrap_or_default().to_owned();
    let (_, c) = req(
        &app,
        Method::GET,
        &format!("/api/v1/banks/lines/{lid}/candidates"),
        h,
        s.mh,
        None,
    )
    .await?;
    let (st, m) = req(
        &app,
        Method::POST,
        &format!("/api/v1/banks/lines/{lid}/match"),
        h,
        s.mh,
        j(json!({"entry_id": c[0]["entry_id"], "line_no": c[0]["line_no"]})),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{m}");
    assert_eq!(m["status"], "matched");

    // Desde otra razón social (ana en MJGV) la póliza no existe.
    let (st, _) = req(
        &app,
        Method::GET,
        &format!("/api/v1/accounting/entries/{eid}"),
        &s.ana_token,
        s.mjgv,
        None,
    )
    .await?;
    assert!(st == StatusCode::FORBIDDEN || st == StatusCode::NOT_FOUND);

    let (st, tb) = req(
        &app,
        Method::GET,
        "/api/v1/accounting/trial-balance?year=2026&month=12",
        h,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tb["balanced"], true);
    db.drop().await;
    Ok(())
}
