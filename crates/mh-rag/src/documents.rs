//! Documentos de la razón social activa: subida, listado, archivo e
//! integrantes de obra. Todas las funciones reciben la transacción del
//! contexto de empresa (RLS + política de rol/obra).

use crate::chunk::chunk_text;
use crate::embed::{self, Embedder};
use crate::storage::ObjectStore;
use crate::RagError;
use chrono::{DateTime, Utc};
use mh_core::{CompanyId, Role};
use mh_db::{Membership, Tx};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

pub const MAX_BYTES: usize = 10 * 1024 * 1024;
const ROLES: [&str; 7] = [
    "operations",
    "hr",
    "sales",
    "billing",
    "purchasing",
    "payments",
    "admin",
];

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Document {
    pub id: Uuid,
    pub title: String,
    pub file_name: String,
    pub mime: String,
    pub size_bytes: i32,
    pub project_id: Option<Uuid>,
    pub project_name: Option<String>,
    pub allowed_roles: Vec<String>,
    pub status: String,
    pub status_detail: Option<String>,
    pub chunk_count: i32,
    pub embedding_model: Option<String>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub indexed_at: Option<DateTime<Utc>>,
    pub row_version: i64,
    pub storage_backend: String,
    pub ocr_used: bool,
}

pub struct NewDocument {
    pub title: String,
    pub file_name: String,
    pub bytes: Vec<u8>,
    pub project_id: Option<Uuid>,
    pub allowed_roles: Vec<String>,
}

fn role_name(r: Role) -> &'static str {
    match r {
        Role::Operations => "operations",
        Role::Hr => "hr",
        Role::Sales => "sales",
        Role::Billing => "billing",
        Role::Purchasing => "purchasing",
        Role::Payments => "payments",
        Role::Accounting => "accounting",
        Role::Admin => "admin",
    }
}

pub fn is_admin(m: &Membership) -> bool {
    m.roles.contains(&Role::Admin)
}

/// Tipo por extensión, confirmado con el contenido.
pub fn detect_mime(file_name: &str, bytes: &[u8]) -> Result<&'static str, RagError> {
    let lower = file_name.to_ascii_lowercase();
    let mime = if lower.ends_with(".pdf") {
        if !bytes.starts_with(b"%PDF-") {
            return Err(RagError::Invalid("el archivo no es un PDF válido".into()));
        }
        "application/pdf"
    } else if lower.ends_with(".md") || lower.ends_with(".txt") {
        if std::str::from_utf8(bytes).is_err() {
            return Err(RagError::Invalid("el texto debe estar en UTF-8".into()));
        }
        if lower.ends_with(".md") {
            "text/markdown"
        } else {
            "text/plain"
        }
    } else {
        return Err(RagError::Invalid(
            "formatos aceptados: .pdf, .txt, .md".into(),
        ));
    };
    Ok(mime)
}

const SELECT: &str = "SELECT d.id, d.title, d.file_name, d.mime, d.size_bytes, d.project_id, \
    p.name AS project_name, d.allowed_roles, d.status, d.status_detail, d.chunk_count, \
    d.embedding_model, d.created_by, d.created_at, d.indexed_at, d.row_version, \
    d.storage_backend, d.ocr_used \
    FROM mh.documents d LEFT JOIN mh.projects p ON p.company_id = d.company_id AND p.id = d.project_id";

pub async fn upload(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    store: &ObjectStore,
    n: NewDocument,
) -> Result<Document, RagError> {
    let title = n.title.trim().to_owned();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(RagError::Invalid(
            "el título debe tener de 1 a 200 caracteres".into(),
        ));
    }
    let file_name: String = n
        .file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    if n.bytes.is_empty() || n.bytes.len() > MAX_BYTES {
        return Err(RagError::Invalid(
            "el archivo debe pesar entre 1 byte y 10 MB".into(),
        ));
    }
    let mime = detect_mime(&file_name, &n.bytes)?;
    let mut roles: Vec<String> = n
        .allowed_roles
        .iter()
        .map(|r| r.trim().to_owned())
        .collect();
    roles.sort();
    roles.dedup();
    if roles.is_empty() || roles.iter().any(|r| !ROLES.contains(&r.as_str())) {
        return Err(RagError::Invalid(
            "indica al menos un rol válido que podrá consultarlo".into(),
        ));
    }
    let mine: Vec<&str> = m.roles.iter().map(|r| role_name(*r)).collect();
    if !is_admin(m) && !roles.iter().any(|r| mine.contains(&r.as_str())) {
        return Err(RagError::Invalid(
            "incluye al menos uno de tus roles; si no, no podrías consultar el documento".into(),
        ));
    }
    if let Some(p) = n.project_id {
        let ok: Option<(bool,)> = sqlx::query_as(
            "SELECT mh.is_company_admin() OR EXISTS (SELECT 1 FROM mh.project_members \
             WHERE company_id = mh.current_company_id() AND project_id = $1 AND user_id = mh.current_user_id()) \
             FROM mh.projects WHERE id = $1",
        )
        .bind(p)
        .fetch_optional(&mut **tx)
        .await?;
        match ok {
            None => return Err(RagError::NotFound),
            Some((false,)) => {
                return Err(RagError::Invalid("no eres integrante de esa obra".into()))
            }
            Some((true,)) => {}
        }
    }
    let sha = Sha256::digest(&n.bytes).to_vec();
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO mh.documents (company_id, id, title, file_name, mime, size_bytes, sha256, \
           project_id, allowed_roles, storage_key, storage_backend) \
         VALUES (mh.current_company_id(), $1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(id)
    .bind(&title)
    .bind(&file_name)
    .bind(mime)
    .bind(i32::try_from(n.bytes.len()).unwrap_or(i32::MAX))
    .bind(&sha)
    .bind(n.project_id)
    .bind(&roles)
    .bind(format!("{company}/{id}"))
    .bind(store.backend())
    .execute(&mut **tx)
    .await
    .map_err(|e| match RagError::from(e) {
        RagError::Conflict(_) => {
            RagError::Conflict("ese archivo ya se subió en esta empresa".into())
        }
        o => o,
    })?;
    match store {
        ObjectStore::Database => {
            sqlx::query(
                "INSERT INTO mh.document_blobs (company_id, document_id, content) \
                 VALUES (mh.current_company_id(), $1, $2)",
            )
            .bind(id)
            .bind(&n.bytes)
            .execute(&mut **tx)
            .await?;
        }
        // Se sube ANTES de confirmar la fila: si R2 falla, no queda un
        // documento sin original. Si después falla el commit, queda un objeto
        // huérfano en R2 (inofensivo: nadie lo referencia).
        ObjectStore::R2(r2) => r2.put(&format!("{company}/{id}"), n.bytes, mime).await?,
    }
    get(tx, id).await
}

pub async fn get(tx: &mut Tx, id: Uuid) -> Result<Document, RagError> {
    sqlx::query_as::<_, Document>(&format!("{SELECT} WHERE d.id = $1"))
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(RagError::NotFound)
}

pub async fn list(tx: &mut Tx) -> Result<Vec<Document>, RagError> {
    Ok(sqlx::query_as::<_, Document>(&format!(
        "{SELECT} WHERE d.status <> 'archived' ORDER BY d.created_at DESC LIMIT 500"
    ))
    .fetch_all(&mut **tx)
    .await?)
}

/// Archiva (borra sus fragmentos). Quien lo subió o un admin.
pub async fn archive(
    tx: &mut Tx,
    m: &Membership,
    user: Uuid,
    id: Uuid,
    row_version: i64,
) -> Result<Document, RagError> {
    let d = get(tx, id).await?;
    if !is_admin(m) && d.created_by != Some(user) {
        return Err(RagError::Forbidden);
    }
    let n = sqlx::query(
        "UPDATE mh.documents SET status = 'archived', status_detail = NULL \
         WHERE id = $1 AND row_version = $2 AND status <> 'archived'",
    )
    .bind(id)
    .bind(row_version)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(RagError::Conflict(
            "el documento cambió o ya está archivado".into(),
        ));
    }
    get(tx, id).await
}

/// Deja el documento listo para (re)indexar y registra el encolado.
pub async fn mark_for_indexing(
    tx: &mut Tx,
    m: &Membership,
    user: Uuid,
    id: Uuid,
) -> Result<(), RagError> {
    let d = get(tx, id).await?;
    if !is_admin(m) && d.created_by != Some(user) {
        return Err(RagError::Forbidden);
    }
    if d.status == "archived" {
        return Err(RagError::Conflict("el documento está archivado".into()));
    }
    sqlx::query(
        "UPDATE mh.documents SET status = 'pending', status_detail = NULL, enqueued_at = now() WHERE id = $1",
    )
    .bind(id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Integrantes de obra
// ---------------------------------------------------------------------
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ProjectMember {
    pub user_id: Uuid,
    pub display_name: String,
    pub email: String,
    pub added_at: DateTime<Utc>,
}

pub async fn list_members(tx: &mut Tx, project: Uuid) -> Result<Vec<ProjectMember>, RagError> {
    let exists: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM mh.projects WHERE id = $1")
        .bind(project)
        .fetch_optional(&mut **tx)
        .await?;
    exists.ok_or(RagError::NotFound)?;
    Ok(sqlx::query_as::<_, ProjectMember>(
        "SELECT m.user_id, c.display_name, c.email, m.added_at \
         FROM mh.project_members m JOIN mh.company_members() c ON c.user_id = m.user_id \
         WHERE m.project_id = $1 ORDER BY c.display_name",
    )
    .bind(project)
    .fetch_all(&mut **tx)
    .await?)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddMember {
    pub user_id: Uuid,
}

pub async fn add_member(
    tx: &mut Tx,
    m: &Membership,
    project: Uuid,
    user: Uuid,
) -> Result<(), RagError> {
    if !is_admin(m) {
        return Err(RagError::Forbidden);
    }
    let ok: Option<(bool,)> = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM mh.user_company_roles WHERE company_id = mh.current_company_id() \
           AND user_id = $2 AND revoked_at IS NULL) FROM mh.projects WHERE id = $1",
    )
    .bind(project)
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?;
    match ok {
        None => Err(RagError::NotFound),
        Some((false,)) => Err(RagError::Invalid(
            "la persona no es miembro de esta empresa".into(),
        )),
        Some((true,)) => {
            sqlx::query(
                "INSERT INTO mh.project_members (company_id, project_id, user_id) \
                 VALUES (mh.current_company_id(), $1, $2) ON CONFLICT DO NOTHING",
            )
            .bind(project)
            .bind(user)
            .execute(&mut **tx)
            .await?;
            Ok(())
        }
    }
}

pub async fn remove_member(
    tx: &mut Tx,
    m: &Membership,
    project: Uuid,
    user: Uuid,
) -> Result<(), RagError> {
    if !is_admin(m) {
        return Err(RagError::Forbidden);
    }
    let n = sqlx::query("DELETE FROM mh.project_members WHERE project_id = $1 AND user_id = $2")
        .bind(project)
        .bind(user)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(RagError::NotFound);
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Indexación (lado worker). Implementación de referencia en Rust para
// pruebas; el worker de Python hace lo mismo (y además extrae PDF).
// ---------------------------------------------------------------------
pub async fn index_as_worker(
    worker: &PgPool,
    company: CompanyId,
    document: Uuid,
    embedder: &Embedder,
    store: &ObjectStore,
) -> Result<usize, RagError> {
    let mut tx = mh_db::begin_system_tx(worker, company).await?;
    let row: Option<(String, String, String, Vec<u8>)> = sqlx::query_as(
        "SELECT mime, status, storage_backend, sha256 FROM mh.documents WHERE id = $1 FOR UPDATE",
    )
    .bind(document)
    .fetch_optional(&mut *tx)
    .await?;
    let (mime, status, backend, sha) = row.ok_or(RagError::NotFound)?;
    if status == "archived" {
        return Err(RagError::Conflict("archivado".into()));
    }
    if mime == "application/pdf" {
        return Err(RagError::Invalid(
            "PDF: lo extrae el worker de Python".into(),
        ));
    }
    let content: Vec<u8> = match (backend.as_str(), store) {
        ("r2", ObjectStore::R2(r2)) => r2.get(&format!("{company}/{document}")).await?,
        ("r2", ObjectStore::Database) => return Err(RagError::Unavailable),
        _ => {
            sqlx::query_scalar("SELECT content FROM mh.document_blobs WHERE document_id = $1")
                .bind(document)
                .fetch_one(&mut *tx)
                .await?
        }
    };
    // Integridad: el original debe ser exactamente el que se registró.
    if Sha256::digest(&content).as_slice() != sha.as_slice() {
        return Err(RagError::Conflict(
            "el original no coincide con su SHA-256".into(),
        ));
    }
    sqlx::query("UPDATE mh.documents SET status = 'indexing' WHERE id = $1")
        .bind(document)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM mh.document_chunks WHERE document_id = $1")
        .bind(document)
        .execute(&mut *tx)
        .await?;
    let text = String::from_utf8_lossy(&content);
    let chunks = chunk_text(&text);
    for (i, c) in chunks.iter().enumerate() {
        let v = match embedder {
            Embedder::Simulated => embed::simulated(c),
            other => other.embed_query(c).await?,
        };
        sqlx::query(
            "INSERT INTO mh.document_chunks (company_id, document_id, ordinal, content, embedding, \
               embedding_model, allowed_roles) \
             VALUES (mh.current_company_id(), $1, $2, $3, $4::text::extensions.vector, $5, '{}')",
        )
        .bind(document)
        .bind(i32::try_from(i).unwrap_or(i32::MAX))
        .bind(c)
        .bind(embed::to_pg(&v))
        .bind(embedder.model())
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE mh.documents SET status = 'indexed', chunk_count = $2, embedding_model = $3, \
           indexed_at = now(), status_detail = NULL WHERE id = $1",
    )
    .bind(document)
    .bind(i32::try_from(chunks.len()).unwrap_or(i32::MAX))
    .bind(embedder.model())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(chunks.len())
}
