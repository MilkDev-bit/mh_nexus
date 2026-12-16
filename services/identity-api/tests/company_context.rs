//! Pruebas HTTP de CompanyContext: autenticación, X-Company-Id, membresía
//! vigente y aislamiento de respuestas entre razones sociales.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use identity_api::{router, AppState};
use mh_db::testing::TestDb;
use serde_json::Value;
use tower::ServiceExt;

type R = anyhow::Result<()>;

async fn call(
    db: &TestDb,
    path: &str,
    token: Option<&str>,
    company: Option<String>,
) -> anyhow::Result<(StatusCode, Value)> {
    let mut req = Request::get(path);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    if let Some(c) = company {
        req = req.header("x-company-id", c);
    }
    let res = router(AppState::new(db.app.clone(), None))
        .oneshot(req.body(Body::empty())?)
        .await?;
    let status = res.status();
    let bytes = res.into_body().collect().await?.to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Ok((status, json))
}

#[tokio::test]
async fn health_endpoints() -> R {
    let db = TestDb::new().await?;
    assert_eq!(call(&db, "/healthz", None, None).await?.0, StatusCode::OK);
    assert_eq!(call(&db, "/readyz", None, None).await?.0, StatusCode::OK);
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn rejects_missing_invalid_or_expired_tokens() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let c = Some(s.mh.to_string());
    assert_eq!(
        call(&db, "/api/v1/projects", None, c.clone()).await?.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&db, "/api/v1/projects", Some("corto"), c.clone())
            .await?
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(
            &db,
            "/api/v1/projects",
            Some("x".repeat(40).as_str()),
            c.clone()
        )
        .await?
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&db, "/api/v1/projects", Some(&s.expired_token), c)
            .await?
            .0,
        StatusCode::UNAUTHORIZED
    );
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn requires_valid_company_header() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (st, body) = call(&db, "/api/v1/projects", Some(&s.ana_token), None).await?;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "falta_x_company_id");
    let (st, _) = call(
        &db,
        "/api/v1/projects",
        Some(&s.ana_token),
        Some("no-es-uuid".into()),
    )
    .await?;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn non_member_and_unknown_company_look_identical() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    // Ana no es miembro de CFN; una empresa inexistente responde igual.
    let a = call(
        &db,
        "/api/v1/projects",
        Some(&s.ana_token),
        Some(s.cfn.to_string()),
    )
    .await?;
    let b = call(
        &db,
        "/api/v1/projects",
        Some(&s.ana_token),
        Some(uuid::Uuid::new_v4().to_string()),
    )
    .await?;
    assert_eq!(a.0, StatusCode::FORBIDDEN);
    assert_eq!(a, b);
    // Carla, revocada en MH, pierde MH pero conserva CFN.
    let (st, _) = call(
        &db,
        "/api/v1/projects",
        Some(&s.carla_token),
        Some(s.mh.to_string()),
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = call(
        &db,
        "/api/v1/projects",
        Some(&s.carla_token),
        Some(s.cfn.to_string()),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn projects_are_scoped_to_active_company() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (st, mh) = call(
        &db,
        "/api/v1/projects",
        Some(&s.ana_token),
        Some(s.mh.to_string()),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (_, mjgv) = call(
        &db,
        "/api/v1/projects",
        Some(&s.ana_token),
        Some(s.mjgv.to_string()),
    )
    .await?;
    let names = |v: &Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p["name"].as_str().map(String::from))
            .collect()
    };
    assert_eq!(names(&mh), vec!["Obra MH"]);
    assert_eq!(names(&mjgv), vec!["Obra MJGV"]);
    // Decimales viajan como cadenas.
    assert_eq!(mh[0]["sales_order_folio"], "S00001");
    assert!(mh[0]["contract_amount"].is_string());
    assert!(mh[0]["budget_total"].is_string());
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn selector_and_context_show_per_company_permissions() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (st, list) = call(&db, "/api/v1/me/companies", Some(&s.ana_token), None).await?;
    assert_eq!(st, StatusCode::OK);
    let rfcs: Vec<&str> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["rfc"].as_str())
        .collect();
    assert_eq!(rfcs.len(), 2);
    assert!(rfcs.contains(&"MSE150301AB1") && rfcs.contains(&"GOVM900215XY9"));

    let (_, ctx_mh) = call(
        &db,
        "/api/v1/context",
        Some(&s.ana_token),
        Some(s.mh.to_string()),
    )
    .await?;
    assert_eq!(
        ctx_mh["permissions"],
        serde_json::json!(["CAN_VIEW_PROFITABILITY"])
    );
    let (_, ctx_mjgv) = call(
        &db,
        "/api/v1/context",
        Some(&s.ana_token),
        Some(s.mjgv.to_string()),
    )
    .await?;
    assert_eq!(ctx_mjgv["permissions"], serde_json::json!([]));
    assert_eq!(ctx_mjgv["roles"], serde_json::json!(["operations"]));
    db.drop().await;
    Ok(())
}
