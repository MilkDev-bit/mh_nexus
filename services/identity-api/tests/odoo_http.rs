//! Migrador de Odoo por HTTP: solo admin, JSON, vista previa y confirmación.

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

#[tokio::test]
async fn odoo_migration_over_http() -> anyhow::Result<()> {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let app = router(AppState::new(db.app.clone(), None));
    let pkg = serde_json::to_vec(&json!({
        "format": "mh-odoo-v1", "company_vat": "MSE150301AB1", "exported_at": null,
        "partners": [{"odoo_id": 1, "name": "Cliente Ficticio", "vat": "CFI010101AB1",
                      "fiscal_regime": "601", "zip": "64000", "customer": true}],
        "sale_orders": [{"odoo_id": 2, "name": "S00901", "partner_odoo_id": 1, "state": "sale",
                         "date": null, "currency": "MXN", "client_order_ref": null,
                         "project_name": "Obra HTTP", "project_odoo_id": 3,
                         "lines": [{"description": "Servicio", "unit": null, "quantity": "2",
                                    "unit_price": "500", "tax_rate": "0.16"}]}],
        "projects": [{"odoo_id": 3, "name": "Obra HTTP", "stage": "MH", "active": true,
                      "sale_order_odoo_id": 2, "lines": []}]
    }))?;
    let path = "/api/v1/odoo/batches";

    let (st, _) = req(
        &app,
        Method::POST,
        path,
        &s.fer_token,
        s.mh,
        Some(("text/plain", pkg.clone())),
    )
    .await?;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    for t in [&s.ana_token, &s.hugo_token] {
        let (st, _) = req(
            &app,
            Method::POST,
            path,
            t,
            s.mh,
            Some(("application/json", pkg.clone())),
        )
        .await?;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }
    let (st, b) = req(
        &app,
        Method::POST,
        path,
        &s.fer_token,
        s.mh,
        Some(("application/json", pkg.clone())),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{b}");
    let id = b["id"].as_str().unwrap_or_default().to_string();
    let (st, recs) = req(
        &app,
        Method::GET,
        &format!("{path}/{id}/records?model=sale_order"),
        &s.fer_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(recs[0]["link_method"], "campo_proyecto");
    assert_eq!(recs[0]["link_project_name"], "Obra HTTP");
    let (st, done) = req(
        &app,
        Method::POST,
        &format!("{path}/{id}/commit"),
        &s.fer_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{done}");
    assert_eq!(done["status"], "committed");
    assert_eq!(done["result"]["projects"]["created"], 1);
    let (st, _) = req(
        &app,
        Method::POST,
        &format!("{path}/{id}/discard"),
        &s.fer_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    // Otra razón social no ve el lote.
    let (st, _) = req(
        &app,
        Method::GET,
        &format!("{path}/{id}"),
        &s.ana_token,
        s.mjgv,
        None,
    )
    .await?;
    assert!(
        st == StatusCode::FORBIDDEN || st == StatusCode::NOT_FOUND,
        "{st}"
    );

    db.drop().await;
    Ok(())
}
