//! Conectores con los otros sistemas de MH: llaves HMAC por razón social,
//! bandeja de entrada idempotente y bandeja de salida.
//!
//! Regla: la razón social de un webhook la decide la llave que lo firmó,
//! nunca un campo del cuerpo. Un evento firmado con la llave de MH solo
//! puede tocar datos de MH (RLS con `begin_system_tx`).

pub mod crypto;
pub mod handlers;
pub mod signature;

use chrono::{DateTime, Utc};
use mh_core::{CompanyId, Role};
use mh_db::{Membership, Tx};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

pub use crypto::MasterKey;

/// Cuerpo máximo de un webhook.
pub const MAX_BODY: usize = 64 * 1024;

pub const SOURCES: [&str; 4] = [
    "contrataciones-mh",
    "checador",
    "mh_soluciones",
    "capacitaciones-mh",
];

#[derive(Debug, thiserror::Error)]
pub enum ConnectorError {
    /// Llave desconocida/revocada, firma inválida o fuera de tiempo. Una sola
    /// respuesta para todos los casos: no se revela cuál falló.
    #[error("no autenticado")]
    Unauthenticated,
    #[error("sin permiso")]
    Forbidden,
    #[error("no encontrado")]
    NotFound,
    #[error("conflicto: {0}")]
    Conflict(String),
    #[error("inválido: {0}")]
    Invalid(String),
    /// Falta la llave maestra en el servicio.
    #[error("conectores no configurados")]
    Unavailable,
    #[error(transparent)]
    Db(sqlx::Error),
}

impl From<sqlx::Error> for ConnectorError {
    fn from(e: sqlx::Error) -> Self {
        let Some(db) = e.as_database_error() else {
            return Self::Db(e);
        };
        let msg = db.message().to_string();
        match db.code().as_deref() {
            Some("MH409") => Self::Conflict(msg),
            Some("MH422") => Self::Invalid(msg),
            Some("23505") => Self::Conflict("ya_existe_una_llave_vigente".into()),
            Some("23514") | Some("23502") | Some("22P02") => {
                Self::Invalid("regla_de_validacion".into())
            }
            Some("42501") => Self::Forbidden,
            _ => Self::Db(e),
        }
    }
}

impl From<mh_db::DbError> for ConnectorError {
    fn from(e: mh_db::DbError) -> Self {
        match e {
            mh_db::DbError::Sqlx(e) => e.into(),
            mh_db::DbError::Migrate(_) => Self::Unavailable,
        }
    }
}

fn require_admin(m: &Membership) -> Result<(), ConnectorError> {
    if m.has_any_role(&[Role::Admin]) {
        Ok(())
    } else {
        Err(ConnectorError::Forbidden)
    }
}

// ---------------------------------------------------------------------
// Llaves (solo admin de la razón social activa)
// ---------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ConnectorKey {
    pub id: Uuid,
    pub key_id: String,
    pub source_system: String,
    pub created_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
}

/// Respuesta de alta: el secreto se entrega UNA vez y no se vuelve a mostrar.
#[derive(Debug, Serialize)]
pub struct IssuedKey {
    #[serde(flatten)]
    pub key: ConnectorKey,
    pub secret: String,
}

const KEY_COLS: &str =
    "id, key_id, source_system::text AS source_system, created_at, revoked_at, last_used_at";

pub async fn list_keys(tx: &mut Tx, m: &Membership) -> Result<Vec<ConnectorKey>, ConnectorError> {
    require_admin(m)?;
    Ok(sqlx::query_as(&format!(
        "SELECT {KEY_COLS} FROM mh.connector_keys ORDER BY revoked_at IS NOT NULL, created_at DESC"
    ))
    .fetch_all(&mut **tx)
    .await?)
}

pub async fn create_key(
    tx: &mut Tx,
    m: &Membership,
    master: Option<&MasterKey>,
    company: CompanyId,
    source_system: &str,
) -> Result<IssuedKey, ConnectorError> {
    require_admin(m)?;
    let master = master.ok_or(ConnectorError::Unavailable)?;
    if !SOURCES.contains(&source_system) {
        return Err(ConnectorError::Invalid("sistema_desconocido".into()));
    }
    let key_id = crypto::new_key_id();
    let secret = crypto::new_secret();
    let (nonce, ct) = master
        .seal(company, &key_id, &secret)
        .map_err(|_| ConnectorError::Unavailable)?;
    let key: ConnectorKey = sqlx::query_as(&format!(
        "INSERT INTO mh.connector_keys (company_id, key_id, source_system, secret_nonce, secret_ciphertext)
         VALUES (mh.current_company_id(), $1, $2, $3, $4) RETURNING {KEY_COLS}"
    ))
    .bind(&key_id)
    .bind(source_system)
    .bind(nonce)
    .bind(ct)
    .fetch_one(&mut **tx)
    .await?;
    Ok(IssuedKey {
        key,
        secret: crypto::encode_secret(&secret),
    })
}

pub async fn revoke_key(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
) -> Result<ConnectorKey, ConnectorError> {
    require_admin(m)?;
    sqlx::query_as(&format!(
        "UPDATE mh.connector_keys SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL RETURNING {KEY_COLS}"
    ))
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(ConnectorError::NotFound)
}

// ---------------------------------------------------------------------
// Recepción de webhooks
// ---------------------------------------------------------------------

/// Sobre común de todo evento entrante.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub event_id: String,
    pub event_type: String,
    #[serde(default)]
    pub occurred_at: Option<DateTime<Utc>>,
    pub data: Value,
}

#[derive(Debug, Serialize)]
pub struct Receipt {
    pub inbox_id: Uuid,
    /// `processed`, `failed`, `ignored` o `duplicate`.
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub struct SignedRequest<'a> {
    pub key_id: &'a str,
    pub timestamp: &'a str,
    pub signature: &'a str,
    pub body: &'a [u8],
}

/// Verifica la firma, guarda el evento una sola vez y lo procesa.
pub async fn receive(
    pool: &PgPool,
    master: Option<&MasterKey>,
    req: SignedRequest<'_>,
    now: i64,
) -> Result<Receipt, ConnectorError> {
    let master = master.ok_or(ConnectorError::Unavailable)?;
    if req.body.len() > MAX_BODY || req.key_id.len() > 80 {
        return Err(ConnectorError::Invalid("cuerpo_demasiado_grande".into()));
    }
    // 1) key_id → razón social (directorio sin secretos). Desconocida = 401 genérico.
    let company: Option<Uuid> = sqlx::query_scalar("SELECT mh.connector_key_company($1)")
        .bind(req.key_id)
        .fetch_one(pool)
        .await?;
    let Some(company) = company else {
        return Err(ConnectorError::Unauthenticated);
    };
    let company = CompanyId(company);
    // Desde aquí todo corre con esa empresa activa: RLS limita cada lectura.
    let mut tx = mh_db::begin_system_tx(pool, company).await?;
    let row: Option<(Uuid, String, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT id, source_system::text, secret_nonce, secret_ciphertext
           FROM mh.connector_keys WHERE key_id = $1 AND revoked_at IS NULL",
    )
    .bind(req.key_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((key_uuid, source, nonce, ct)) = row else {
        return Err(ConnectorError::Unauthenticated);
    };
    let secret = master
        .open(company, req.key_id, &nonce, &ct)
        .map_err(|_| ConnectorError::Unauthenticated)?;
    // 2) Firma y ventana de tiempo (antes de parsear el cuerpo).
    signature::verify(&secret, req.timestamp, req.signature, req.body, now)
        .map_err(|_| ConnectorError::Unauthenticated)?;
    // 3) Sobre.
    let env: Envelope = serde_json::from_slice(req.body)
        .map_err(|_| ConnectorError::Invalid("sobre_invalido".into()))?;
    if env.event_id.is_empty() || env.event_id.len() > 200 {
        return Err(ConnectorError::Invalid("event_id_invalido".into()));
    }
    let payload: Value = serde_json::from_slice(req.body)
        .map_err(|_| ConnectorError::Invalid("sobre_invalido".into()))?;
    let hash = Sha256::digest(req.body).to_vec();

    // 4) Bandeja de entrada (idempotente) + procesamiento, en la empresa de la llave.
    sqlx::query("UPDATE mh.connector_keys SET last_used_at = now() WHERE id = $1")
        .bind(key_uuid)
        .execute(&mut *tx)
        .await?;
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO mh.inbox_events (company_id, key_id, source_system, event_id, event_type, occurred_at, payload, payload_sha256)
         VALUES (mh.current_company_id(), $1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (company_id, source_system, event_id) DO NOTHING
         RETURNING id",
    )
    .bind(key_uuid)
    .bind(&source)
    .bind(&env.event_id)
    .bind(&env.event_type)
    .bind(env.occurred_at)
    .bind(&payload)
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(inbox_id) = inserted else {
        // Reintento del emisor: mismo resultado, sin volver a aplicar.
        let (id, prev_hash, status): (Uuid, Vec<u8>, String) = sqlx::query_as(
            "SELECT id, payload_sha256, status FROM mh.inbox_events WHERE source_system = $1 AND event_id = $2",
        )
        .bind(&source)
        .bind(&env.event_id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        if prev_hash != hash {
            return Err(ConnectorError::Conflict(
                "event_id_reutilizado_con_otro_contenido".into(),
            ));
        }
        return Ok(Receipt {
            inbox_id: id,
            status: format!("duplicate:{status}"),
            error: None,
        });
    };
    let r = process(&mut tx, inbox_id).await?;
    tx.commit().await?;
    Ok(r)
}

/// Aplica un evento de la bandeja dentro de un SAVEPOINT: si el manejador
/// falla, el evento queda guardado como `failed` con su error.
async fn process(tx: &mut Tx, inbox_id: Uuid) -> Result<Receipt, ConnectorError> {
    let (source, event_type, payload): (String, String, Value) = sqlx::query_as(
        "SELECT source_system::text, event_type, payload FROM mh.inbox_events WHERE id = $1",
    )
    .bind(inbox_id)
    .fetch_one(&mut **tx)
    .await?;
    let data = payload.get("data").cloned().unwrap_or(Value::Null);
    let event_id = payload
        .get("event_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    let mut sp = sqlx::Acquire::begin(&mut **tx).await?;
    let outcome = handlers::dispatch(&mut sp, &source, &event_type, &event_id, &data).await;
    let (status, result_ref, error) = match outcome {
        Ok(handlers::Outcome::Applied(id)) => {
            sp.commit().await?;
            ("processed", Some(id), None)
        }
        Ok(handlers::Outcome::Ignored) => {
            sp.rollback().await?;
            ("ignored", None, None)
        }
        Err(e) => {
            sp.rollback().await?;
            ("failed", None, Some(e))
        }
    };
    sqlx::query(
        "UPDATE mh.inbox_events
            SET status = $2, attempts = attempts + 1, last_error = $3, result_ref = $4,
                processed_at = CASE WHEN $2 = 'failed' THEN NULL ELSE now() END
          WHERE id = $1",
    )
    .bind(inbox_id)
    .bind(status)
    .bind(&error)
    .bind(result_ref)
    .execute(&mut **tx)
    .await?;
    Ok(Receipt {
        inbox_id,
        status: status.into(),
        error,
    })
}

// ---------------------------------------------------------------------
// Bandejas (consulta y reintento; solo admin)
// ---------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct InboxEvent {
    pub id: Uuid,
    pub source_system: String,
    pub event_id: String,
    pub event_type: String,
    pub received_at: DateTime<Utc>,
    pub status: String,
    pub attempts: i32,
    pub last_error: Option<String>,
    pub result_ref: Option<Uuid>,
}

const INBOX_COLS: &str =
    "id, source_system::text AS source_system, event_id, event_type, received_at, status, attempts, last_error, result_ref";

pub async fn list_inbox(
    tx: &mut Tx,
    m: &Membership,
    status: Option<&str>,
) -> Result<Vec<InboxEvent>, ConnectorError> {
    require_admin(m)?;
    Ok(sqlx::query_as(&format!(
        "SELECT {INBOX_COLS} FROM mh.inbox_events WHERE ($1::text IS NULL OR status = $1)
         ORDER BY received_at DESC LIMIT 200"
    ))
    .bind(status)
    .fetch_all(&mut **tx)
    .await?)
}

/// Reintenta un evento fallido (p. ej. tras dar de alta la obra o el producto).
pub async fn retry(tx: &mut Tx, m: &Membership, id: Uuid) -> Result<Receipt, ConnectorError> {
    require_admin(m)?;
    let status: Option<String> =
        sqlx::query_scalar("SELECT status FROM mh.inbox_events WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    match status.as_deref() {
        None => Err(ConnectorError::NotFound),
        Some("failed") => process(tx, id).await,
        Some(_) => Err(ConnectorError::Conflict(
            "solo_se_reintentan_eventos_fallidos".into(),
        )),
    }
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct OutboxEvent {
    pub id: Uuid,
    pub topic: String,
    pub aggregate_id: Uuid,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
    pub status: String,
    pub attempts: i32,
}

pub async fn list_outbox(tx: &mut Tx, m: &Membership) -> Result<Vec<OutboxEvent>, ConnectorError> {
    require_admin(m)?;
    Ok(sqlx::query_as(
        "SELECT id, topic, aggregate_id, payload, created_at, status, attempts
           FROM mh.outbox_events ORDER BY created_at DESC LIMIT 200",
    )
    .fetch_all(&mut **tx)
    .await?)
}
