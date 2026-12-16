//! Mensajería por HTTP y WebSocket: el aviso llega solo a integrantes de la
//! empresa activa, sin contenido; sin autenticación o sin membresía se cierra.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use identity_api::{router, AppState};
use mh_core::CompanyId;
use mh_db::testing::TestDb;
use serde_json::{json, Value};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;
use tower::ServiceExt;

type R = anyhow::Result<()>;
type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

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

async fn serve(app: Router) -> anyhow::Result<String> {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = l.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(l, app).await;
    });
    Ok(format!("ws://{addr}/api/v1/ws"))
}

async fn connect(url: &str, token: &str, company: CompanyId) -> anyhow::Result<(Ws, Value)> {
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await?;
    ws.send(Message::Text(
        json!({"type":"auth","token":token,"company_id":company.0})
            .to_string()
            .into(),
    ))
    .await?;
    let first = next(&mut ws).await?;
    Ok((ws, first))
}

async fn next(ws: &mut Ws) -> anyhow::Result<Value> {
    match tokio::time::timeout(Duration::from_secs(3), ws.next()).await {
        Ok(Some(Ok(Message::Text(t)))) => Ok(serde_json::from_str(&t)?),
        Ok(Some(Ok(Message::Close(Some(f))))) => Ok(json!({"closed": u16::from(f.code)})),
        Ok(other) => anyhow::bail!("inesperado: {other:?}"),
        Err(_) => Ok(json!({"timeout": true})),
    }
}

#[tokio::test]
async fn realtime_notice_reaches_only_members_and_carries_no_text() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let app = router(AppState::new(db.app.clone(), None));
    let url = serve(app.clone()).await?;

    let (mut beto, hello) = connect(&url, &s.beto_token, s.mh).await?;
    assert_eq!(hello["type"], "ready");
    let (mut dana, _) = connect(&url, &s.dana_token, s.mh).await?;
    // ana conectada a MJGV: no debe recibir avisos de MH.
    let (mut ana_mjgv, _) = connect(&url, &s.ana_token, s.mjgv).await?;

    let (st, conv) = req(
        &app,
        Method::POST,
        "/api/v1/conversations",
        &s.ana_token,
        s.mh,
        Some(json!({"kind":"direct","user_id": s.beto.0})),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{conv}");
    let id = conv["id"].as_str().unwrap_or_default().to_owned();
    assert_eq!(next(&mut beto).await?["type"], "membership");

    let (st, m) = req(
        &app,
        Method::POST,
        &format!("/api/v1/conversations/{id}/messages"),
        &s.ana_token,
        s.mh,
        Some(json!({"body":"Texto confidencial de obra","client_id": uuid::Uuid::new_v4()})),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let ev = next(&mut beto).await?;
    assert_eq!(ev["type"], "message");
    assert_eq!(ev["conversation_id"], id.as_str());
    assert_eq!(ev["message_id"], m["id"]);
    assert!(
        !ev.to_string().contains("confidencial"),
        "el aviso no lleva texto"
    );

    assert_eq!(
        next(&mut dana).await?,
        json!({"timeout": true}),
        "dana no es integrante"
    );
    assert_eq!(
        next(&mut ana_mjgv).await?,
        json!({"timeout": true}),
        "otra empresa"
    );

    // beto lee por HTTP; dana no puede.
    let (st, msgs) = req(
        &app,
        Method::GET,
        &format!("/api/v1/conversations/{id}/messages"),
        &s.beto_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(msgs[0]["body"], "Texto confidencial de obra");
    let (st, _) = req(
        &app,
        Method::GET,
        &format!("/api/v1/conversations/{id}/messages"),
        &s.dana_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // Con la empresa de otra razón social tampoco existe.
    let (st, _) = req(
        &app,
        Method::GET,
        &format!("/api/v1/conversations/{id}/messages"),
        &s.ana_token,
        s.mjgv,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NOT_FOUND);

    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn websocket_rejects_bad_auth_foreign_company_and_cross_origin() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let url = serve(router(AppState::new(db.app.clone(), None))).await?;

    let (_, first) = connect(&url, "x".repeat(40).as_str(), s.mh).await?;
    assert_eq!(first["closed"], 4401);
    // carla tiene MH revocado.
    let (_, first) = connect(&url, &s.carla_token, s.mh).await?;
    assert_eq!(first["closed"], 4403);
    let (_, first) = connect(&url, &s.expired_token, s.mh).await?;
    assert_eq!(first["closed"], 4401);

    // Sin mensaje de autenticación: se cierra al vencer el plazo (no se espera aquí);
    // un mensaje que no es auth se rechaza de inmediato.
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await?;
    ws.send(Message::Text("{\"type\":\"hola\"}".into())).await?;
    assert_eq!(next(&mut ws).await?["closed"], 4400);

    // Origen distinto: 403 antes de abrir el WebSocket.
    let mut r = url.as_str().into_client_request_compat()?;
    r.headers_mut()
        .insert("origin", "https://sitio-ajeno.example".parse()?);
    assert!(tokio_tungstenite::connect_async(r).await.is_err());

    db.drop().await;
    Ok(())
}

trait IntoReq {
    fn into_client_request_compat(
        self,
    ) -> anyhow::Result<tokio_tungstenite::tungstenite::handshake::client::Request>;
}
impl IntoReq for &str {
    fn into_client_request_compat(
        self,
    ) -> anyhow::Result<tokio_tungstenite::tungstenite::handshake::client::Request> {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        Ok(self.into_client_request()?)
    }
}
