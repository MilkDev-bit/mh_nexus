//! Mensajería: rutas HTTP (contenido, con RLS) y WebSocket (solo avisos).

use crate::context::CompanyContext;
use crate::error::ApiError;
use crate::AppState;
use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use mh_core::{CompanyId, UserId};
use mh_db::{begin_company_tx, load_membership, resolve_session};
use mh_messaging::hub::{ClientEvent, Event, EventKind};
use mh_messaging::store::{self, ConversationRow, MessageRow, NewGroup, NewMessage, Person};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

type Res<T> = Result<T, ApiError>;

pub async fn people(mut ctx: CompanyContext) -> Res<Json<Vec<Person>>> {
    let r = store::directory(&mut ctx.tx).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn list(mut ctx: CompanyContext) -> Res<Json<Vec<ConversationRow>>> {
    let r = store::list(&mut ctx.tx, ctx.user).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum OpenBody {
    Group { title: String, members: Vec<Uuid> },
    Direct { user_id: Uuid },
    Project { project_id: Uuid },
}

pub async fn open(
    State(st): State<AppState>,
    mut ctx: CompanyContext,
    Json(b): Json<OpenBody>,
) -> Res<(StatusCode, Json<ConversationRow>)> {
    let (c, u) = (ctx.company, ctx.user);
    let id = match b {
        OpenBody::Group { title, members } => {
            store::create_group(&mut ctx.tx, c, u, NewGroup { title, members }).await?
        }
        OpenBody::Direct { user_id } => store::open_direct(&mut ctx.tx, c, u, user_id).await?,
        OpenBody::Project { project_id } => {
            store::open_project(&mut ctx.tx, c, u, project_id).await?
        }
    };
    let row = store::get(&mut ctx.tx, u, id).await?;
    let users = member_ids(&mut ctx, id).await?;
    ctx.tx.commit().await?;
    st.hub
        .publish(Event {
            company_id: c.0,
            users,
            conversation_id: id,
            message_id: None,
            kind: EventKind::Membership,
        })
        .await;
    Ok((StatusCode::CREATED, Json(row)))
}

async fn member_ids(ctx: &mut CompanyContext, id: Uuid) -> Res<Vec<Uuid>> {
    Ok(store::members(&mut ctx.tx, id)
        .await?
        .into_iter()
        .map(|p| p.user_id)
        .collect())
}

pub async fn get(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<ConversationRow>> {
    let r = store::get(&mut ctx.tx, ctx.user, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn members(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<Vec<Person>>> {
    let r = store::members(&mut ctx.tx, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddMembersBody {
    user_ids: Vec<Uuid>,
}

pub async fn add_members(
    State(st): State<AppState>,
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<AddMembersBody>,
) -> Res<Json<Vec<Person>>> {
    if b.user_ids.is_empty() || b.user_ids.len() > store::MAX_GROUP_MEMBERS {
        return Err(ApiError::Unprocessable(
            "lista de integrantes inválida".into(),
        ));
    }
    store::add_members(&mut ctx.tx, ctx.company, id, &b.user_ids).await?;
    let r = store::members(&mut ctx.tx, id).await?;
    ctx.tx.commit().await?;
    st.hub
        .publish(Event {
            company_id: ctx.company.0,
            users: r.iter().map(|p| p.user_id).collect(),
            conversation_id: id,
            message_id: None,
            kind: EventKind::Membership,
        })
        .await;
    Ok(Json(r))
}

pub async fn remove_member(
    State(st): State<AppState>,
    mut ctx: CompanyContext,
    Path((id, user)): Path<(Uuid, Uuid)>,
) -> Res<StatusCode> {
    // Avisa a todos los que estaban, incluida la persona que sale.
    let users = member_ids(&mut ctx, id).await?;
    store::remove_member(&mut ctx.tx, id, user).await?;
    ctx.tx.commit().await?;
    st.hub
        .publish(Event {
            company_id: ctx.company.0,
            users,
            conversation_id: id,
            message_id: None,
            kind: EventKind::Membership,
        })
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct Page {
    before: Option<Uuid>,
}

pub async fn messages(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Query(p): Query<Page>,
) -> Res<Json<Vec<MessageRow>>> {
    let r = store::messages(&mut ctx.tx, id, p.before).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendBody {
    body: String,
    client_id: Uuid,
}

pub async fn send(
    State(st): State<AppState>,
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<SendBody>,
) -> Res<(StatusCode, Json<MessageRow>)> {
    let (row, ev) = store::send(
        &mut ctx.tx,
        ctx.company,
        ctx.user,
        id,
        NewMessage {
            body: b.body,
            client_id: b.client_id,
        },
    )
    .await?;
    ctx.tx.commit().await?;
    st.hub.publish(ev).await;
    Ok((StatusCode::CREATED, Json(row)))
}

pub async fn retract(
    State(st): State<AppState>,
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
) -> Res<Json<MessageRow>> {
    let (row, ev) = store::retract(&mut ctx.tx, ctx.company, ctx.user, id).await?;
    ctx.tx.commit().await?;
    st.hub.publish(ev).await;
    Ok(Json(row))
}

pub async fn mark_read(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<StatusCode> {
    store::mark_read(&mut ctx.tx, ctx.user, id).await?;
    ctx.tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// WebSocket
// ---------------------------------------------------------------------------

/// Tiempo para mandar el mensaje de autenticación tras conectar.
const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
/// Cada cuánto se vuelve a validar sesión y membresía.
const REVALIDATE: Duration = Duration::from_secs(30);
const MAX_FRAME: usize = 4 * 1024;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ClientHello {
    Auth { token: String, company_id: Uuid },
}

/// `GET /api/v1/ws`. El token NO va en la URL (quedaría en bitácoras de
/// proxies): llega en el primer mensaje `{type:"auth", token, company_id}`.
/// El navegador no manda cookies que sirvan aquí, así que otro sitio no
/// puede abrir la conexión en nombre del usuario; además se exige mismo origen.
pub async fn ws(
    State(st): State<AppState>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    if !same_origin(&headers) {
        return Err(ApiError::Forbidden);
    }
    Ok(upgrade
        .max_message_size(MAX_FRAME)
        .max_frame_size(MAX_FRAME)
        .on_upgrade(move |socket| session(st, socket)))
}

fn same_origin(h: &HeaderMap) -> bool {
    let Some(origin) = h.get("origin").and_then(|v| v.to_str().ok()) else {
        return true; // clientes que no son navegador
    };
    let host = h
        .get("x-forwarded-host")
        .or_else(|| h.get("host"))
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let origin_host = origin.split("://").nth(1).unwrap_or("");
    if !host.is_empty() && origin_host.eq_ignore_ascii_case(host) {
        return true;
    }
    std::env::var("MH_ALLOWED_ORIGINS")
        .ok()
        .map(|v| v.split(',').any(|o| o.trim().eq_ignore_ascii_case(origin)))
        .unwrap_or(false)
}

async fn close(mut socket: WebSocket, code: u16, reason: &'static str) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: Utf8Bytes::from_static(reason),
        })))
        .await;
}

/// ¿Sigue vigente la sesión y la membresía en la empresa?
async fn still_valid(st: &AppState, token_hash: &[u8], company: CompanyId, user: UserId) -> bool {
    match resolve_session(&st.pool, token_hash).await {
        Ok(Some(u)) if u == user => {}
        _ => return false,
    }
    let Ok(mut tx) = begin_company_tx(&st.pool, company, user).await else {
        return false;
    };
    let ok = matches!(load_membership(&mut tx, user).await, Ok(Some(_)));
    let _ = tx.commit().await;
    ok
}

async fn session(st: AppState, mut socket: WebSocket) {
    // 1) Autenticación.
    let hello = match tokio::time::timeout(AUTH_TIMEOUT, socket.recv()).await {
        Ok(Some(Ok(Message::Text(t)))) => serde_json::from_str::<ClientHello>(&t).ok(),
        _ => None,
    };
    let Some(ClientHello::Auth { token, company_id }) = hello else {
        return close(socket, 4400, "auth_requerida").await;
    };
    let token_hash = Sha256::digest(token.as_bytes()).to_vec();
    drop(token);
    let user = match resolve_session(&st.pool, &token_hash).await {
        Ok(Some(u)) => u,
        _ => return close(socket, 4401, "sesion_invalida").await,
    };
    let company = CompanyId(company_id);
    if !still_valid(&st, &token_hash, company, user).await {
        return close(socket, 4403, "sin_acceso").await;
    }
    let mut rx = st.hub.subscribe();
    if socket
        .send(Message::Text(r#"{"type":"ready"}"#.into()))
        .await
        .is_err()
    {
        return;
    }
    let mut tick = tokio::time::interval(REVALIDATE);
    tick.tick().await;

    // 2) Bucle: avisos del hub, revalidación periódica y mensajes del cliente.
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                Ok(ev) if ev.is_for(company.0, user.0) => {
                    let Ok(json) = serde_json::to_string(&ClientEvent::from(&ev)) else { continue };
                    if socket.send(Message::Text(json.into())).await.is_err() { return; }
                }
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => {
                    // Se perdieron avisos: el cliente recarga todo.
                    if socket.send(Message::Text(r#"{"type":"resync"}"#.into())).await.is_err() { return; }
                }
                Err(RecvError::Closed) => return close(socket, 1012, "reinicio").await,
            },
            _ = tick.tick() => {
                if !still_valid(&st, &token_hash, company, user).await {
                    return close(socket, 4403, "sin_acceso").await;
                }
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                // El cliente no manda nada más que ping/pong.
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(_)) => return close(socket, 4400, "mensaje_no_esperado").await,
            },
        }
    }
}
