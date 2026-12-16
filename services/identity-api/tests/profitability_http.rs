//! Rentabilidad por HTTP: permisos, decimales como texto y aislamiento.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use identity_api::{router, AppState};
use mh_core::CompanyId;
use mh_db::testing::TestDb;
use serde_json::{json, Value};
use tower::ServiceExt;

type R = anyhow::Result<()>;

async fn req(
    db: &TestDb,
    method: Method,
    path: &str,
    token: &str,
    company: CompanyId,
    body: Option<Value>,
) -> anyhow::Result<(StatusCode, Value)> {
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
    let res = router(AppState::new(db.app.clone(), None))
        .oneshot(r)
        .await?;
    let status = res.status();
    let bytes = res.into_body().collect().await?.to_bytes();
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

#[tokio::test]
async fn expenses_feed_profitability_for_viewers_only() -> R {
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
    let pid = projects[0]["id"].as_str().expect("id").to_string();
    let path = format!("/api/v1/projects/{pid}/expenses");

    // Importe como número JSON: rechazado.
    let (st, _) = req(&db, Method::POST, &path, &s.dana_token, s.mh, Some(json!({
        "category": "subcontrato", "description": "Impermeabilización", "expense_date": "2026-12-10", "amount": 25000
    }))).await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let (st, e) = req(&db, Method::POST, &path, &s.dana_token, s.mh, Some(json!({
        "category": "subcontrato", "description": "Impermeabilización", "expense_date": "2026-12-10", "amount": "25000.00"
    }))).await?;
    assert_eq!(st, StatusCode::CREATED, "{e}");

    // Operaciones no captura gastos.
    let (st, _) = req(
        &db,
        Method::POST,
        &path,
        &s.beto_token,
        s.mh,
        Some(json!({
            "category": "otros", "description": "x", "expense_date": "2026-12-10", "amount": "1"
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Rentabilidad: Ana (permiso) sí, Dana y Beto no.
    let (st, p) = req(
        &db,
        Method::GET,
        "/api/v1/profitability",
        &s.ana_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert_eq!(p["projects"][0]["gastos"], "25000.00");
    assert_eq!(p["projects"][0]["margen"], "125000.00");
    assert_eq!(p["projects"][0]["margen_pct"], "83.33");
    assert_eq!(p["summary"]["obras"], 1);
    for t in [&s.dana_token, &s.beto_token] {
        let (st, _) = req(&db, Method::GET, "/api/v1/profitability", t, s.mh, None).await?;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }
    let (st, d) = req(
        &db,
        Method::GET,
        &format!("/api/v1/projects/{pid}/profitability"),
        &s.ana_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(d["por_categoria"][0]["bucket"], "subcontrato");
    assert_eq!(d["por_mes"][0]["mes"], "2026-12");

    // Desde CFN la obra de MH no existe.
    let (st, _) = req(
        &db,
        Method::GET,
        &format!("/api/v1/projects/{pid}/profitability"),
        &s.carla_token,
        s.cfn,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Cancelar con versión vieja: 409; con la correcta: deja de contar.
    let id = e["id"].as_str().expect("id");
    let (st, _) = req(
        &db,
        Method::POST,
        &format!("/api/v1/expenses/{id}/cancel"),
        &s.dana_token,
        s.mh,
        Some(json!({ "row_version": 99, "reason": "duplicado" })),
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = req(
        &db,
        Method::POST,
        &format!("/api/v1/expenses/{id}/cancel"),
        &s.dana_token,
        s.mh,
        Some(json!({ "row_version": e["row_version"], "reason": "duplicado" })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (_, p) = req(
        &db,
        Method::GET,
        "/api/v1/profitability",
        &s.ana_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(p["projects"][0]["gastos"], "0.00");
    Ok(())
}
