//! Documentos y asistente por HTTP: subida, indexación, aislamiento,
//! límite de consultas y bitácora.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use base64::Engine;
use http_body_util::BodyExt;
use identity_api::{router, AppState, RagState};
use mh_core::CompanyId;
use mh_db::testing::TestDb;
use serde_json::{json, Value};
use tower::ServiceExt;

type R = anyhow::Result<()>;

fn app(db: &TestDb) -> Router {
    let mut rag = RagState::simulated();
    rag.inline_worker = Some(db.worker.clone());
    router(AppState::new(db.app.clone(), None).with_rag(rag))
}

async fn req(
    app: &Router,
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
    let res = app.clone().oneshot(r).await?;
    let status = res.status();
    let bytes = res.into_body().collect().await?.to_bytes();
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn b64(s: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(s)
}

async fn wait_indexed(app: &Router, token: &str, c: CompanyId, id: &str) -> anyhow::Result<Value> {
    for _ in 0..50 {
        let (_, list) = req(app, Method::GET, "/api/v1/documents", token, c, None).await?;
        if let Some(d) = list
            .as_array()
            .into_iter()
            .flatten()
            .find(|d| d["id"] == id)
        {
            if d["status"] == "indexed" {
                return Ok(d.clone());
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    anyhow::bail!("no se indexó")
}

#[tokio::test]
async fn upload_index_and_ask_respect_company_and_role() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let app = app(&db);

    let (st, d) = req(&app, Method::POST, "/api/v1/documents", &s.fer_token, s.mh, Some(json!({
        "title": "Reglamento de obra", "file_name": "reglamento.md",
        "content_base64": b64("# Reglamento\n\nHorario de obra: de 8:00 a 18:00. Casco obligatorio."),
        "allowed_roles": ["operations"]
    }))).await?;
    assert_eq!(st, StatusCode::CREATED, "{d}");
    assert_eq!(d["queued"], true);
    let id = d["id"].as_str().expect("id").to_owned();
    let doc = wait_indexed(&app, &s.fer_token, s.mh, &id).await?;
    assert_eq!(doc["embedding_model"], "sim-hash-v1");

    // Operaciones (beto) pregunta y recibe cita del documento.
    let (st, a) = req(
        &app,
        Method::POST,
        "/api/v1/assistant/ask",
        &s.beto_token,
        s.mh,
        Some(json!({ "question": "¿Cuál es el horario de obra?" })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{a}");
    assert_eq!(a["citations"][0]["document_id"], id.as_str());
    assert_eq!(a["simulation"]["answer"], true);

    // Ventas (ana) en MH: no lo ve en la lista ni en el asistente.
    let (_, l) = req(
        &app,
        Method::GET,
        "/api/v1/documents",
        &s.ana_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(l.as_array().map(Vec::len), Some(0));
    let (_, a) = req(
        &app,
        Method::POST,
        "/api/v1/assistant/ask",
        &s.ana_token,
        s.mh,
        Some(json!({ "question": "¿Cuál es el horario de obra?" })),
    )
    .await?;
    assert_eq!(a["no_information"], true);
    // ana en MJGV tampoco (otra empresa).
    let (_, a) = req(
        &app,
        Method::POST,
        "/api/v1/assistant/ask",
        &s.ana_token,
        s.mjgv,
        Some(json!({ "question": "¿Cuál es el horario de obra?" })),
    )
    .await?;
    assert_eq!(a["retrieved"], 0);
    // carla (revocada en MH): 403.
    let (st, _) = req(
        &app,
        Method::POST,
        "/api/v1/assistant/ask",
        &s.carla_token,
        s.mh,
        Some(json!({ "question": "horario" })),
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // Campos extra (p. ej. intentar forzar empresa o roles) se rechazan.
    let (st, _) = req(
        &app,
        Method::POST,
        "/api/v1/assistant/ask",
        &s.beto_token,
        s.mh,
        Some(json!({ "question": "horario", "company_id": s.mjgv.to_string() })),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    // Estado: todo simulado y sin caché, anunciado.
    let (_, stt) = req(
        &app,
        Method::GET,
        "/api/v1/assistant/status",
        &s.beto_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(stt["simulation"]["embeddings"], true);
    assert_eq!(stt["cache"], false);
    assert_eq!(stt["indexing"], "en_linea");

    // Integrantes de obra: solo admin.
    let (_, projects) = req(
        &app,
        Method::GET,
        "/api/v1/projects",
        &s.fer_token,
        s.mh,
        None,
    )
    .await?;
    let pid = projects[0]["id"].as_str().expect("pid").to_owned();
    let (st, _) = req(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{pid}/members"),
        &s.beto_token,
        s.mh,
        Some(json!({ "user_id": s.dana.to_string() })),
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = req(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{pid}/members"),
        &s.fer_token,
        s.mh,
        Some(json!({ "user_id": s.dana.to_string() })),
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (_, m) = req(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{pid}/members"),
        &s.fer_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(m.as_array().map(Vec::len), Some(1));

    // Archivar: deja de responder.
    let (st, _) = req(
        &app,
        Method::POST,
        &format!("/api/v1/documents/{id}/archive"),
        &s.fer_token,
        s.mh,
        Some(json!({ "row_version": doc["row_version"] })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (_, a) = req(
        &app,
        Method::POST,
        "/api/v1/assistant/ask",
        &s.beto_token,
        s.mh,
        Some(json!({ "question": "¿Cuál es el horario de obra?" })),
    )
    .await?;
    assert_eq!(a["retrieved"], 0);
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn rate_limit_and_upload_validation() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let app = app(&db);
    // Tipo no permitido y base64 inválido.
    let (st, _) = req(&app, Method::POST, "/api/v1/documents", &s.beto_token, s.mh, Some(json!({
        "title": "x", "file_name": "x.exe", "content_base64": b64("MZ"), "allowed_roles": ["operations"]
    }))).await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let (st, _) = req(&app, Method::POST, "/api/v1/documents", &s.beto_token, s.mh, Some(json!({
        "title": "x", "file_name": "x.txt", "content_base64": "%%%", "allowed_roles": ["operations"]
    }))).await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    // 20 consultas por minuto por usuario; la 21 responde 429.
    let mut last = StatusCode::OK;
    for _ in 0..21 {
        let (st, _) = req(
            &app,
            Method::POST,
            "/api/v1/assistant/ask",
            &s.beto_token,
            s.mh,
            Some(json!({ "question": "pregunta de prueba" })),
        )
        .await?;
        last = st;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    // El límite es por usuario: otro usuario sigue pudiendo.
    let (st, _) = req(
        &app,
        Method::POST,
        "/api/v1/assistant/ask",
        &s.fer_token,
        s.mh,
        Some(json!({ "question": "pregunta de prueba" })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    db.drop().await;
    Ok(())
}
