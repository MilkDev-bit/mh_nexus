//! Inicio de sesión real (contraseña + TOTP obligatorio), cierre de sesión,
//! perfil propio y administración de usuarios de la razón social activa.
//!
//! Las respuestas de error no distinguen "no existe", "contraseña mala" ni
//! "bloqueada": todas son 401 `credenciales_invalidas`.

use crate::context::{bearer, Authenticated, CompanyContext};
use crate::error::ApiError;
use crate::AppState;
use axum::extract::{Path, State};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::Json;
use mh_auth::flow::{self, EnrollInfo};
use mh_auth::users::{self, CreatedUser, Member, Profile};
use mh_auth::{FinishInput, LoginStep, SessionIssued};
use mh_core::{Permission, Role};
use serde::Deserialize;
use uuid::Uuid;

type Res<T> = Result<T, ApiError>;

#[derive(Deserialize)]
pub struct LoginBody {
    email: String,
    password: String,
}

pub async fn login(State(st): State<AppState>, Json(b): Json<LoginBody>) -> Res<Json<LoginStep>> {
    Ok(Json(flow::login(&st.pool, &b.email, &b.password).await?))
}

#[derive(Deserialize)]
pub struct ChangePasswordBody {
    challenge: String,
    new_password: String,
}

pub async fn change_password(
    State(st): State<AppState>,
    Json(b): Json<ChangePasswordBody>,
) -> Res<Json<LoginStep>> {
    Ok(Json(
        flow::change_password(&st.pool, &b.challenge, &b.new_password).await?,
    ))
}

#[derive(Deserialize)]
pub struct ChallengeBody {
    challenge: String,
}

pub async fn enroll_start(
    State(st): State<AppState>,
    Json(b): Json<ChallengeBody>,
) -> Res<Json<EnrollInfo>> {
    Ok(Json(
        flow::enroll_start(&st.pool, st.auth_key.as_deref(), &b.challenge).await?,
    ))
}

#[derive(Deserialize)]
pub struct FinishBody {
    challenge: String,
    code: Option<String>,
    recovery_code: Option<String>,
}

pub async fn finish(
    State(st): State<AppState>,
    Json(b): Json<FinishBody>,
) -> Res<Json<SessionIssued>> {
    let input = match (b.code, b.recovery_code) {
        (Some(c), None) => FinishInput::Code(c),
        (None, Some(r)) => FinishInput::Recovery(r),
        _ => return Err(ApiError::BadRequest("manda_code_o_recovery_code")),
    };
    let now = chrono::Utc::now().timestamp();
    Ok(Json(
        flow::finish(&st.pool, st.auth_key.as_deref(), &b.challenge, input, now).await?,
    ))
}

/// Revoca el token presentado. Idempotente: 204 aunque ya estuviera cerrado.
pub async fn logout(State(st): State<AppState>, parts: Parts) -> Res<StatusCode> {
    let token = bearer(&parts)?;
    flow::logout(&st.pool, token).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn me(State(st): State<AppState>, auth: Authenticated) -> Res<Json<Profile>> {
    Ok(Json(users::profile(&st.pool, auth.user).await?))
}

pub async fn members(mut ctx: CompanyContext) -> Res<Json<Vec<Member>>> {
    let rows = users::members(&mut ctx.tx, &ctx.membership).await?;
    ctx.tx.commit().await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct NewUserBody {
    email: String,
    display_name: String,
    role: Role,
    #[serde(default)]
    permissions: Vec<Permission>,
}

pub async fn create_user(
    mut ctx: CompanyContext,
    Json(b): Json<NewUserBody>,
) -> Res<(StatusCode, Json<CreatedUser>)> {
    let out = users::create_user(
        &mut ctx.tx,
        &ctx.membership,
        &b.email,
        &b.display_name,
        b.role,
        &b.permissions,
    )
    .await?;
    ctx.tx.commit().await?;
    let status = if out.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(out)))
}

pub async fn revoke_role(
    mut ctx: CompanyContext,
    Path((id, role)): Path<(Uuid, String)>,
) -> Res<StatusCode> {
    let role: Role = role
        .parse()
        .map_err(|_| ApiError::BadRequest("rol_invalido"))?;
    users::revoke_role(&mut ctx.tx, &ctx.membership, id, role).await?;
    ctx.tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
