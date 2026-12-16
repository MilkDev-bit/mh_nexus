//! Inicio de sesión real por HTTP: alta por admin, cambio de contraseña,
//! alta TOTP, sesión utilizable, cierre de sesión y errores genéricos.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use identity_api::{router, AppState};
use mh_auth::{totp, AuthKey};
use mh_core::CompanyId;
use mh_db::testing::TestDb;
use serde_json::{json, Value};
use tower::ServiceExt;

type R = anyhow::Result<()>;

async fn call(
    db: &TestDb,
    key: bool,
    method: Method,
    path: &str,
    token: Option<&str>,
    company: Option<CompanyId>,
    body: Option<Value>,
) -> anyhow::Result<(StatusCode, Value)> {
    let mut b = Request::builder().method(method).uri(path);
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    if let Some(c) = company {
        b = b.header("x-company-id", c.to_string());
    }
    let r = match body {
        Some(v) => b
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&v)?))?,
        None => b.body(Body::empty())?,
    };
    let k = key.then(|| AuthKey::from_hex(&"6b".repeat(32)).expect("llave"));
    let res = router(AppState::new(db.app.clone(), None).with_auth_key(k))
        .oneshot(r)
        .await?;
    let status = res.status();
    let bytes = res.into_body().collect().await?.to_bytes();
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn now_code(secret: &str) -> String {
    let s = data_encoding::BASE32_NOPAD
        .decode(secret.as_bytes())
        .expect("base32");
    totp::code_at(&s, totp::step_at(chrono::Utc::now().timestamp()))
}

#[tokio::test]
async fn admin_creates_user_who_signs_in_with_mfa() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let post = Method::POST;

    // Solo admin: ana (ventas) recibe 403; fer (admin MH) crea la cuenta.
    let body =
        json!({"email": "rosa@ejemplo.test", "display_name": "Rosa Ficticia", "role": "billing"});
    let (st, _) = call(
        &db,
        true,
        post.clone(),
        "/api/v1/admin/users",
        Some(&s.ana_token),
        Some(s.mh),
        Some(body.clone()),
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = call(
        &db,
        true,
        post.clone(),
        "/api/v1/admin/users",
        Some(&s.fer_token),
        Some(s.mh),
        Some(body.clone()),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    let temp = v["temporary_password"]
        .as_str()
        .expect("temporal")
        .to_string();
    // Repetir el alta no reemite contraseña.
    let (st, v) = call(
        &db,
        true,
        post.clone(),
        "/api/v1/admin/users",
        Some(&s.fer_token),
        Some(s.mh),
        Some(body),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert!(v.get("temporary_password").is_none());
    let (st, _) = call(
        &db,
        true,
        post.clone(),
        "/api/v1/admin/users",
        Some(&s.fer_token),
        Some(s.mh),
        Some(json!({"email": "x@ejemplo.test", "display_name": "X", "role": "jefe"})),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "rol desconocido");

    // Errores genéricos.
    let (st, v) = call(
        &db,
        true,
        post.clone(),
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({"email": "rosa@ejemplo.test", "password": "equivocada pero larga"})),
    )
    .await?;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert_eq!(v["error"], "credenciales_invalidas");
    let (st2, v2) = call(
        &db,
        true,
        post.clone(),
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({"email": "nadie@ejemplo.test", "password": "equivocada pero larga"})),
    )
    .await?;
    assert_eq!((st2, v2), (st, v), "correo inexistente responde idéntico");

    let (st, v) = call(
        &db,
        true,
        post.clone(),
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({"email": "rosa@ejemplo.test", "password": temp})),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["next"], "change_password");
    let ch = v["challenge"].as_str().expect("reto").to_string();

    let (st, v) = call(
        &db,
        true,
        post.clone(),
        "/api/v1/auth/password",
        None,
        None,
        Some(json!({"challenge": ch, "new_password": "rosa2026rosa2026"})),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "contrasena_debil");
    assert_eq!(v["detalle"], "contiene_tu_correo");
    let (st, v) = call(
        &db,
        true,
        post.clone(),
        "/api/v1/auth/password",
        None,
        None,
        Some(json!({"challenge": ch, "new_password": "nubes de agosto sobre el cerro"})),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["next"], "enroll");

    // Sin llave del servidor: 503.
    let (st, _) = call(
        &db,
        false,
        post.clone(),
        "/api/v1/auth/mfa/enroll",
        None,
        None,
        Some(json!({"challenge": ch})),
    )
    .await?;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
    let (st, v) = call(
        &db,
        true,
        post.clone(),
        "/api/v1/auth/mfa/enroll",
        None,
        None,
        Some(json!({"challenge": ch})),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{v}");
    let secret = v["secret"].as_str().expect("secreto").to_string();
    assert!(v["otpauth_uri"]
        .as_str()
        .expect("uri")
        .starts_with("otpauth://totp/MH%20Nexus:rosa%40ejemplo.test?"));

    let (st, _) = call(
        &db,
        true,
        post.clone(),
        "/api/v1/auth/mfa",
        None,
        None,
        Some(json!({"challenge": ch})),
    )
    .await?;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, v) = call(
        &db,
        true,
        post.clone(),
        "/api/v1/auth/mfa",
        None,
        None,
        Some(json!({"challenge": ch, "code": now_code(&secret)})),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{v}");
    let token = v["token"].as_str().expect("token").to_string();
    assert_eq!(v["recovery_codes"].as_array().map(Vec::len), Some(10));

    // La sesión sirve: perfil, selector y contexto en MH con rol billing.
    let (st, v) = call(
        &db,
        true,
        Method::GET,
        "/api/v1/me",
        Some(&token),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["email"], "rosa@ejemplo.test");
    assert_eq!(v["mfa_enrolled"], true);
    assert_eq!(v["recovery_codes_left"], 10);
    let (_, v) = call(
        &db,
        true,
        Method::GET,
        "/api/v1/me/companies",
        Some(&token),
        None,
        None,
    )
    .await?;
    assert_eq!(v.as_array().map(Vec::len), Some(1), "solo MH");
    let (st, v) = call(
        &db,
        true,
        Method::GET,
        "/api/v1/context",
        Some(&token),
        Some(s.mh),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["roles"], json!(["billing"]));
    let (st, _) = call(
        &db,
        true,
        Method::GET,
        "/api/v1/context",
        Some(&token),
        Some(s.cfn),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Lista de miembros (admin) refleja el estado.
    let (st, v) = call(
        &db,
        true,
        Method::GET,
        "/api/v1/admin/users",
        Some(&s.fer_token),
        Some(s.mh),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let rosa = v
        .as_array()
        .and_then(|a| a.iter().find(|m| m["email"] == "rosa@ejemplo.test"))
        .expect("rosa");
    assert_eq!(rosa["mfa_enrolled"], true);
    assert_eq!(rosa["must_change_password"], false);
    assert_eq!(rosa["roles"], json!(["billing"]));
    let (st, _) = call(
        &db,
        true,
        Method::GET,
        "/api/v1/admin/users",
        Some(&s.ana_token),
        Some(s.mh),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Cerrar sesión: el token deja de servir.
    let (st, _) = call(
        &db,
        true,
        post.clone(),
        "/api/v1/auth/logout",
        Some(&token),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _) = call(
        &db,
        true,
        Method::GET,
        "/api/v1/me",
        Some(&token),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Revocar rol por HTTP; el propio admin no puede quitarse admin.
    let rid = rosa["user_id"].as_str().expect("id").to_string();
    let (st, _) = call(
        &db,
        true,
        post.clone(),
        &format!("/api/v1/admin/users/{rid}/roles/billing/revoke"),
        Some(&s.fer_token),
        Some(s.mh),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _) = call(
        &db,
        true,
        post.clone(),
        &format!("/api/v1/admin/users/{}/roles/admin/revoke", s.fer.0),
        Some(&s.fer_token),
        Some(s.mh),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    db.drop().await;
    Ok(())
}
