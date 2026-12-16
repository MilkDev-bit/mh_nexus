//! Conectores por HTTP: alta de llave (admin), webhook firmado, idempotencia.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use http_body_util::BodyExt;
use identity_api::{router, AppState};
use mh_connectors::{signature, MasterKey};
use mh_core::CompanyId;
use mh_db::testing::TestDb;
use serde_json::{json, Value};
use tower::ServiceExt;

type R = anyhow::Result<()>;

const MASTER: &str = "8f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0";

fn app(db: &TestDb, with_key: bool) -> axum::Router {
    let mk = with_key.then(|| MasterKey::from_hex(MASTER).expect("llave"));
    router(AppState::new(db.app.clone(), mk))
}

async fn call(app: axum::Router, req: Request<Body>) -> anyhow::Result<(StatusCode, Value)> {
    let res = app.oneshot(req).await?;
    let status = res.status();
    let bytes = res.into_body().collect().await?.to_bytes();
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn user_req(
    method: Method,
    path: &str,
    token: &str,
    company: CompanyId,
    body: Option<Value>,
) -> anyhow::Result<Request<Body>> {
    let b = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("x-company-id", company.to_string());
    Ok(match body {
        Some(v) => b
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&v)?))?,
        None => b.body(Body::empty())?,
    })
}

fn webhook(
    key_id: &str,
    secret: &[u8],
    body: &[u8],
    ts: i64,
    sig_override: Option<&str>,
) -> anyhow::Result<Request<Body>> {
    let sig = sig_override
        .map(str::to_string)
        .unwrap_or_else(|| signature::sign(secret, ts, body));
    Ok(Request::builder()
        .method(Method::POST)
        .uri("/api/v1/webhooks/inbound")
        .header("content-type", "application/json")
        .header("x-mh-key-id", key_id)
        .header("x-mh-timestamp", ts.to_string())
        .header("x-mh-signature", sig)
        .body(Body::from(body.to_vec()))?)
}

#[tokio::test]
async fn admin_issues_key_and_signed_webhook_lands_once() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();

    // Compras no administra conectores.
    let (st, _) = call(
        app(&db, true),
        user_req(
            Method::POST,
            "/api/v1/connectors/keys",
            &s.dana_token,
            s.mh,
            Some(json!({"source_system": "contrataciones-mh"})),
        )?,
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Sin llave maestra: 503.
    let (st, _) = call(
        app(&db, false),
        user_req(
            Method::POST,
            "/api/v1/connectors/keys",
            &s.fer_token,
            s.mh,
            Some(json!({"source_system": "contrataciones-mh"})),
        )?,
    )
    .await?;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);

    let (st, k) = call(
        app(&db, true),
        user_req(
            Method::POST,
            "/api/v1/connectors/keys",
            &s.fer_token,
            s.mh,
            Some(json!({"source_system": "contrataciones-mh"})),
        )?,
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{k}");
    let key_id = k["key_id"].as_str().expect("key_id").to_string();
    let secret = URL_SAFE_NO_PAD.decode(
        k["secret"]
            .as_str()
            .expect("secret")
            .trim_start_matches("whsec_"),
    )?;

    // El listado nunca devuelve el secreto.
    let (st, list) = call(
        app(&db, true),
        user_req(
            Method::GET,
            "/api/v1/connectors/keys",
            &s.fer_token,
            s.mh,
            None,
        )?,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list.as_array().map(Vec::len), Some(1));
    assert!(list[0].get("secret").is_none());

    let body = serde_json::to_vec(&json!({
        "event_id": "inv-http-1", "event_type": "inventory.issued",
        "data": { "obra_id": "OBRA-MH-1", "sku": "CEM-50", "description": "Cemento 50 kg", "unit": "saco", "quantity": "2" }
    }))?;
    let now = chrono::Utc::now().timestamp();

    // Firma inválida, vieja o sin llave maestra.
    let (st, e) = call(
        app(&db, true),
        webhook(
            &key_id,
            b"otro-secreto-cualquiera-de-32-by",
            &body,
            now,
            None,
        )?,
    )
    .await?;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert_eq!(e["error"], "no_autenticado");
    let (st, _) = call(
        app(&db, true),
        webhook(&key_id, &secret, &body, now - 600, None)?,
    )
    .await?;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = call(
        app(&db, false),
        webhook(&key_id, &secret, &body, now, None)?,
    )
    .await?;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);

    // Válido: 202 registrado (solo bitácora); reintento: 200 duplicado.
    let (st, r) = call(app(&db, true), webhook(&key_id, &secret, &body, now, None)?).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{r}");
    assert_eq!(r["status"], "ignored");
    let (st, r2) = call(app(&db, true), webhook(&key_id, &secret, &body, now, None)?).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r2["status"], "duplicate:ignored");

    // NO cuenta en la Explosión: solo compras y gastos registrados en Nexus.
    let (_, projects) = call(
        app(&db, true),
        user_req(Method::GET, "/api/v1/projects", &s.beto_token, s.mh, None)?,
    )
    .await?;
    let pid = projects[0]["id"].as_str().expect("id").to_string();
    let (_, ex) = call(
        app(&db, true),
        user_req(
            Method::GET,
            &format!("/api/v1/projects/{pid}/execution"),
            &s.beto_token,
            s.mh,
            None,
        )?,
    )
    .await?;
    let issued: rust_decimal::Decimal = ex["lines"][0]["issued_qty"]
        .as_str()
        .expect("qty")
        .parse()?;
    assert_eq!(issued, rust_decimal::Decimal::ZERO);

    // Bandeja visible para admin.
    let (st, inbox) = call(
        app(&db, true),
        user_req(
            Method::GET,
            "/api/v1/connectors/inbox",
            &s.fer_token,
            s.mh,
            None,
        )?,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(inbox.as_array().map(Vec::len), Some(1));

    // Cuerpo de más de 64 KiB: 413 antes de verificar nada.
    let big = vec![b' '; 70 * 1024];
    let (st, _) = call(app(&db, true), webhook(&key_id, &secret, &big, now, None)?).await?;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);

    // Revocar: el webhook deja de funcionar.
    let id = list[0]["id"].as_str().expect("id").to_string();
    let (st, _) = call(
        app(&db, true),
        user_req(
            Method::POST,
            &format!("/api/v1/connectors/keys/{id}/revoke"),
            &s.fer_token,
            s.mh,
            None,
        )?,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let body2 = serde_json::to_vec(
        &json!({"event_id": "inv-http-2", "event_type": "inventory.issued", "data": {}}),
    )?;
    let (st, _) = call(
        app(&db, true),
        webhook(&key_id, &secret, &body2, now, None)?,
    )
    .await?;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    Ok(())
}
