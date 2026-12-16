//! Flujo de inicio de sesión por etapas:
//!
//!   contraseña → [cambio obligatorio] → [alta de TOTP | código TOTP] → sesión
//!
//! Cada etapa entrega o consume un reto opaco (10 min, 5 intentos). No se
//! emite sesión sin segundo factor.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::tokens::{opaque_token, random_bytes, recovery_code, recovery_hash, sha256};
use crate::{password, totp, AuthError, AuthKey, SESSION_TTL_HOURS, TOTP_ISSUER};

pub const RECOVERY_CODES: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    ChangePassword,
    Enroll,
    Mfa,
}

impl Stage {
    fn as_str(self) -> &'static str {
        match self {
            Self::ChangePassword => "change_password",
            Self::Enroll => "enroll",
            Self::Mfa => "mfa",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "change_password" => Self::ChangePassword,
            "enroll" => Self::Enroll,
            "mfa" => Self::Mfa,
            _ => return None,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct LoginStep {
    pub challenge: String,
    pub next: Stage,
}

#[derive(Debug, Serialize)]
pub struct EnrollInfo {
    /// Secreto en base32 para captura manual.
    pub secret: String,
    pub otpauth_uri: String,
}

#[derive(Debug, Serialize)]
pub struct SessionIssued {
    pub token: String,
    pub expires_at: DateTime<Utc>,
    /// Solo al dar de alta el MFA: se muestran una única vez.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_codes: Option<Vec<String>>,
}

pub enum FinishInput {
    Code(String),
    Recovery(String),
}

#[derive(sqlx::FromRow)]
struct LookupRow {
    user_id: Uuid,
    password_hash: String,
    locked: bool,
    must_change_password: bool,
    mfa_enabled: bool,
}

#[derive(sqlx::FromRow)]
struct ChallengeRow {
    user_id: Uuid,
    email: String,
    display_name: String,
    stage: String,
    password_hash: String,
    mfa_nonce: Option<Vec<u8>>,
    mfa_secret_ct: Option<Vec<u8>>,
    mfa_last_step: i64,
    mfa_enabled: bool,
}

fn next_after_password(must_change: bool, mfa_enabled: bool) -> Stage {
    if must_change {
        Stage::ChangePassword
    } else if mfa_enabled {
        Stage::Mfa
    } else {
        Stage::Enroll
    }
}

/// Paso 1. Responde igual si el correo no existe, la contraseña es
/// incorrecta o la cuenta está bloqueada.
pub async fn login(pool: &PgPool, email: &str, pw: &str) -> Result<LoginStep, AuthError> {
    if email.len() > 254 || pw.chars().count() > password::MAX_CHARS {
        return Err(AuthError::InvalidCredentials);
    }
    let row: Option<LookupRow> = sqlx::query_as(
        "SELECT user_id, password_hash, locked, must_change_password, mfa_enabled
         FROM mh.auth_lookup($1)",
    )
    .bind(email)
    .fetch_optional(pool)
    .await?;
    let ok = password::verify(pw.to_owned(), row.as_ref().map(|r| r.password_hash.clone())).await?;
    let Some(row) = row else {
        return Err(AuthError::InvalidCredentials);
    };
    if row.locked {
        return Err(AuthError::InvalidCredentials);
    }
    if !ok {
        sqlx::query("SELECT mh.auth_password_failed($1)")
            .bind(row.user_id)
            .execute(pool)
            .await?;
        return Err(AuthError::InvalidCredentials);
    }
    let next = next_after_password(row.must_change_password, row.mfa_enabled);
    let (challenge, hash) = opaque_token();
    sqlx::query("SELECT mh.auth_password_ok($1, $2, $3)")
        .bind(row.user_id)
        .bind(&hash)
        .bind(next.as_str())
        .execute(pool)
        .await?;
    Ok(LoginStep { challenge, next })
}

async fn take(
    tx: &mut sqlx::PgConnection,
    challenge: &str,
    expect: &[Stage],
) -> Result<(ChallengeRow, Stage, Vec<u8>), AuthError> {
    let hash = sha256(challenge.as_bytes());
    let row: Option<ChallengeRow> = sqlx::query_as(
        "SELECT user_id, email, display_name, stage, password_hash, mfa_nonce, mfa_secret_ct,
                mfa_last_step, mfa_enabled
         FROM mh.auth_challenge($1)",
    )
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await?;
    let row = row.ok_or(AuthError::ChallengeInvalid)?;
    let stage = Stage::parse(&row.stage).ok_or(AuthError::ChallengeInvalid)?;
    if !expect.contains(&stage) {
        return Err(AuthError::ChallengeInvalid);
    }
    Ok((row, stage, hash))
}

/// Paso 2 (solo con contraseña temporal): fija la contraseña definitiva.
pub async fn change_password(
    pool: &PgPool,
    challenge: &str,
    new_pw: &str,
) -> Result<LoginStep, AuthError> {
    let mut tx = pool.begin().await?;
    let (row, _, hash) = take(&mut tx, challenge, &[Stage::ChangePassword]).await?;
    password::check_policy(new_pw, &row.email, &row.display_name)?;
    if password::verify(new_pw.to_owned(), Some(row.password_hash.clone())).await? {
        return Err(AuthError::WeakPassword("igual_a_la_temporal"));
    }
    let phc = password::hash(new_pw.to_owned()).await?;
    let next = if row.mfa_enabled {
        Stage::Mfa
    } else {
        Stage::Enroll
    };
    let ok: bool = sqlx::query_scalar("SELECT mh.auth_change_password($1, $2, $3)")
        .bind(&hash)
        .bind(&phc)
        .bind(next.as_str())
        .fetch_one(&mut *tx)
        .await?;
    if !ok {
        return Err(AuthError::ChallengeInvalid);
    }
    tx.commit().await?;
    // El mismo reto sigue sirviendo para la etapa siguiente.
    Ok(LoginStep {
        challenge: challenge.to_owned(),
        next,
    })
}

/// Paso 3a: genera (o regenera) el secreto TOTP pendiente de confirmar.
pub async fn enroll_start(
    pool: &PgPool,
    key: Option<&AuthKey>,
    challenge: &str,
) -> Result<EnrollInfo, AuthError> {
    let key = key.ok_or(AuthError::Unavailable)?;
    let mut tx = pool.begin().await?;
    let (row, _, hash) = take(&mut tx, challenge, &[Stage::Enroll]).await?;
    let secret = random_bytes::<{ totp::SECRET_BYTES }>();
    let (nonce, ct) = key
        .seal(row.user_id, &secret)
        .ok_or_else(|| AuthError::Internal("cifrado".into()))?;
    let ok: bool = sqlx::query_scalar("SELECT mh.auth_mfa_set_pending($1, $2, $3)")
        .bind(&hash)
        .bind(&nonce)
        .bind(&ct)
        .fetch_one(&mut *tx)
        .await?;
    if !ok {
        return Err(AuthError::ChallengeInvalid);
    }
    tx.commit().await?;
    Ok(EnrollInfo {
        secret: totp::encode_secret(&secret),
        otpauth_uri: totp::otpauth_uri(TOTP_ISSUER, &row.email, &secret),
    })
}

async fn fail(pool: &PgPool, hash: &[u8]) -> Result<AuthError, AuthError> {
    sqlx::query("SELECT mh.auth_challenge_failed($1, 'mfa_failed')")
        .bind(hash)
        .execute(pool)
        .await?;
    Ok(AuthError::CodeInvalid)
}

/// Paso 3b: confirma el alta (código TOTP) o valida el segundo factor
/// (TOTP o código de recuperación) y emite la sesión.
pub async fn finish(
    pool: &PgPool,
    key: Option<&AuthKey>,
    challenge: &str,
    input: FinishInput,
    now_unix: i64,
) -> Result<SessionIssued, AuthError> {
    let mut tx = pool.begin().await?;
    let (row, stage, hash) = take(&mut tx, challenge, &[Stage::Enroll, Stage::Mfa]).await?;

    let (step, recovery): (Option<i64>, Option<Vec<u8>>) = match &input {
        FinishInput::Code(code) => {
            let key = key.ok_or(AuthError::Unavailable)?;
            let (Some(n), Some(ct)) = (&row.mfa_nonce, &row.mfa_secret_ct) else {
                // Alta sin secreto generado todavía.
                return Err(AuthError::ChallengeInvalid);
            };
            let secret = key
                .open(row.user_id, n, ct)
                .ok_or_else(|| AuthError::Internal("secreto TOTP indescifrable".into()))?;
            match totp::verify(&secret, code, now_unix, row.mfa_last_step) {
                Some(s) => (Some(s), None),
                None => {
                    drop(tx);
                    return Err(fail(pool, &hash).await?);
                }
            }
        }
        FinishInput::Recovery(code) if stage == Stage::Mfa => (None, Some(recovery_hash(code))),
        FinishInput::Recovery(_) => return Err(AuthError::ChallengeInvalid),
    };

    let codes: Option<Vec<String>> =
        (stage == Stage::Enroll).then(|| (0..RECOVERY_CODES).map(|_| recovery_code()).collect());
    let code_hashes: Vec<Vec<u8>> = codes.iter().flatten().map(|c| recovery_hash(c)).collect();
    let (token, token_hash) = opaque_token();
    let user: Option<Uuid> =
        sqlx::query_scalar("SELECT mh.auth_finish($1, $2, $3, $4, $5, make_interval(hours => $6))")
            .bind(&hash)
            .bind(step)
            .bind(recovery.as_deref())
            .bind(&code_hashes)
            .bind(&token_hash)
            .bind(SESSION_TTL_HOURS as i32)
            .fetch_one(&mut *tx)
            .await?;
    if user.is_none() {
        drop(tx);
        return Err(fail(pool, &hash).await?);
    }
    tx.commit().await?;
    Ok(SessionIssued {
        token,
        expires_at: Utc::now() + chrono::Duration::hours(SESSION_TTL_HOURS),
        recovery_codes: codes,
    })
}

/// Cierra la sesión del token presentado.
pub async fn logout(pool: &PgPool, token: &str) -> Result<bool, AuthError> {
    Ok(sqlx::query_scalar("SELECT mh.auth_logout($1)")
        .bind(sha256(token.as_bytes()))
        .fetch_one(pool)
        .await?)
}
