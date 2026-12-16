//! Documentos, integrantes de obra y asistente IA.

use crate::context::CompanyContext;
use crate::error::ApiError;
use crate::AppState;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use base64::Engine;
use mh_rag::assistant::{self, AskRequest, AskResponse, QueryLog};
use mh_rag::documents::{self as docs, AddMember, Document, NewDocument, ProjectMember};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

type Res<T> = Result<T, ApiError>;

/// Tamaño máximo del cuerpo de subida (10 MB en base64 ≈ 13.4 MB).
pub const UPLOAD_BODY_LIMIT: usize = 14 * 1024 * 1024;

pub async fn status(
    State(st): State<AppState>,
    ctx: CompanyContext,
) -> Res<Json<serde_json::Value>> {
    drop(ctx);
    let a = &st.rag.assistant;
    Ok(Json(json!({
        "provider": a.provider.name(),
        "model": a.provider.model(),
        "embedding_model": a.embedder.model(),
        "simulation": { "answer": a.provider.is_simulated(), "embeddings": a.embedder.is_simulated() },
        "cache": a.cache.enabled(),
        "storage": st.rag.store.backend(),
        "indexing": if st.rag.broker.is_some() { "celery" }
                    else if st.rag.inline_worker.is_some() { "en_linea" } else { "sin_worker" },
    })))
}

pub async fn list(mut ctx: CompanyContext) -> Res<Json<Vec<Document>>> {
    let r = docs::list(&mut ctx.tx).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadBody {
    title: String,
    file_name: String,
    content_base64: String,
    #[serde(default)]
    project_id: Option<Uuid>,
    allowed_roles: Vec<String>,
}

#[derive(Serialize)]
pub struct Uploaded {
    #[serde(flatten)]
    document: Document,
    queued: bool,
}

async fn enqueue(st: &AppState, company: mh_core::CompanyId, id: Uuid) -> bool {
    if let Some(b) = &st.rag.broker {
        match b.enqueue_index(company, id).await {
            Ok(_) => return true,
            Err(e) => {
                tracing::error!(error = %e, "no se pudo encolar la indexación");
                return false;
            }
        }
    }
    if let Some(w) = st.rag.inline_worker.clone() {
        let emb = st.rag.assistant.embedder.clone();
        let store = st.rag.store.clone();
        tokio::spawn(async move {
            if let Err(e) = docs::index_as_worker(&w, company, id, &emb, &store).await {
                tracing::error!(error = %e, "indexación en línea falló");
            }
        });
        return true;
    }
    false
}

pub async fn upload(
    State(st): State<AppState>,
    mut ctx: CompanyContext,
    Json(b): Json<UploadBody>,
) -> Res<(StatusCode, Json<Uploaded>)> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b.content_base64.as_bytes())
        .map_err(|_| ApiError::Unprocessable("contenido base64 inválido".into()))?;
    let d = docs::upload(
        &mut ctx.tx,
        ctx.company,
        &ctx.membership,
        &st.rag.store,
        NewDocument {
            title: b.title,
            file_name: b.file_name,
            bytes,
            project_id: b.project_id,
            allowed_roles: b.allowed_roles,
        },
    )
    .await?;
    docs::mark_for_indexing(&mut ctx.tx, &ctx.membership, ctx.user.0, d.id).await?;
    let d = docs::get(&mut ctx.tx, d.id).await?;
    ctx.tx.commit().await?;
    let queued = enqueue(&st, ctx.company, d.id).await;
    Ok((
        StatusCode::CREATED,
        Json(Uploaded {
            document: d,
            queued,
        }),
    ))
}

pub async fn reindex(
    State(st): State<AppState>,
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
) -> Res<Json<serde_json::Value>> {
    docs::mark_for_indexing(&mut ctx.tx, &ctx.membership, ctx.user.0, id).await?;
    ctx.tx.commit().await?;
    let queued = enqueue(&st, ctx.company, id).await;
    Ok(Json(json!({ "queued": queued })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveBody {
    row_version: i64,
}

pub async fn archive(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<ArchiveBody>,
) -> Res<Json<Document>> {
    let r = docs::archive(&mut ctx.tx, &ctx.membership, ctx.user.0, id, b.row_version).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn ask(
    State(st): State<AppState>,
    ctx: CompanyContext,
    Json(b): Json<AskRequest>,
) -> Res<Json<AskResponse>> {
    let CompanyContext {
        user,
        company,
        membership,
        tx,
    } = ctx;
    let r = assistant::ask(
        &st.rag.assistant,
        tx,
        &st.pool,
        company,
        user,
        &membership,
        b,
    )
    .await?;
    Ok(Json(r))
}

pub async fn history(mut ctx: CompanyContext) -> Res<Json<Vec<QueryLog>>> {
    let r = assistant::history(&mut ctx.tx).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn list_members(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
) -> Res<Json<Vec<ProjectMember>>> {
    let r = docs::list_members(&mut ctx.tx, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn add_member(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<AddMember>,
) -> Res<StatusCode> {
    docs::add_member(&mut ctx.tx, &ctx.membership, id, b.user_id).await?;
    ctx.tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove_member(
    mut ctx: CompanyContext,
    Path((id, user)): Path<(Uuid, Uuid)>,
) -> Res<StatusCode> {
    docs::remove_member(&mut ctx.tx, &ctx.membership, id, user).await?;
    ctx.tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
