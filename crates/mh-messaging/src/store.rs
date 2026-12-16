//! Casos de uso sobre una transacción con la empresa y el usuario fijados.
//! Todo pasa por RLS; aquí solo se valida forma y se devuelven tipos.

use crate::hub::{Event, EventKind};
use crate::MessagingError;
use chrono::{DateTime, Utc};
use mh_core::{CompanyId, UserId};
use mh_db::Tx;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_BODY_CHARS: usize = 4000;
pub const MAX_GROUP_MEMBERS: usize = 200;
pub const PAGE: i64 = 50;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Person {
    pub user_id: Uuid,
    pub display_name: String,
    pub active: bool,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ConversationRow {
    pub id: Uuid,
    pub kind: String,
    pub project_id: Option<Uuid>,
    /// Título del grupo, nombre de la obra o, en directas, el nombre de la otra persona.
    pub title: String,
    pub member_count: i64,
    pub unread: i64,
    pub last_message_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct MessageRow {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub author_id: Uuid,
    pub author_name: String,
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub retracted: bool,
}

#[derive(Debug, Deserialize)]
pub struct NewGroup {
    pub title: String,
    pub members: Vec<Uuid>,
}

#[derive(Debug, Deserialize)]
pub struct NewMessage {
    pub body: String,
    pub client_id: Uuid,
}

pub async fn directory(tx: &mut Tx) -> Result<Vec<Person>, MessagingError> {
    Ok(sqlx::query_as(
        "SELECT user_id, display_name, active FROM mh.company_directory() ORDER BY display_name",
    )
    .fetch_all(&mut **tx)
    .await?)
}

const LIST_SQL: &str = "\
SELECT c.id, c.kind, c.project_id, \
       coalesce(CASE c.kind \
         WHEN 'project' THEN p.name \
         WHEN 'direct' THEN (SELECT d.display_name FROM mh.company_directory() d \
                             JOIN mh.conversation_members o ON o.user_id = d.user_id \
                             WHERE o.company_id = c.company_id AND o.conversation_id = c.id \
                               AND o.user_id <> $1 LIMIT 1) \
         ELSE c.title END, c.title, '(sin título)') AS title, \
       (SELECT count(*) FROM mh.conversation_members x \
         WHERE x.company_id = c.company_id AND x.conversation_id = c.id) AS member_count, \
       (SELECT count(*) FROM mh.messages m \
         WHERE m.company_id = c.company_id AND m.conversation_id = c.id \
           AND m.author_id <> $1 AND m.created_at > coalesce(me.last_read_at, '-infinity')) AS unread, \
       c.last_message_at, c.created_at \
FROM mh.conversations c \
JOIN mh.conversation_members me \
  ON me.company_id = c.company_id AND me.conversation_id = c.id AND me.user_id = $1 \
LEFT JOIN mh.projects p ON p.company_id = c.company_id AND p.id = c.project_id";

pub async fn list(tx: &mut Tx, user: UserId) -> Result<Vec<ConversationRow>, MessagingError> {
    Ok(sqlx::query_as(&format!(
        "{LIST_SQL} ORDER BY coalesce(c.last_message_at, c.created_at) DESC LIMIT 200"
    ))
    .bind(user.0)
    .fetch_all(&mut **tx)
    .await?)
}

pub async fn get(tx: &mut Tx, user: UserId, id: Uuid) -> Result<ConversationRow, MessagingError> {
    sqlx::query_as(&format!("{LIST_SQL} WHERE c.id = $2"))
        .bind(user.0)
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(MessagingError::NotFound)
}

async fn add_member(
    tx: &mut Tx,
    company: CompanyId,
    conversation: Uuid,
    member: Uuid,
) -> Result<(), MessagingError> {
    sqlx::query(
        "INSERT INTO mh.conversation_members (company_id, conversation_id, user_id) \
         VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(company.0)
    .bind(conversation)
    .bind(member)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn create_group(
    tx: &mut Tx,
    company: CompanyId,
    user: UserId,
    g: NewGroup,
) -> Result<Uuid, MessagingError> {
    let title = g.title.trim();
    if title.is_empty() || title.chars().count() > 120 {
        return Err(MessagingError::Invalid(
            "título de 1 a 120 caracteres".into(),
        ));
    }
    if g.members.len() > MAX_GROUP_MEMBERS {
        return Err(MessagingError::Invalid(format!(
            "máximo {MAX_GROUP_MEMBERS} integrantes"
        )));
    }
    let (id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO mh.conversations (company_id, kind, title, created_by) \
         VALUES ($1, 'group', $2, $3) RETURNING id",
    )
    .bind(company.0)
    .bind(title)
    .bind(user.0)
    .fetch_one(&mut **tx)
    .await?;
    add_member(tx, company, id, user.0).await?;
    for m in g.members {
        add_member(tx, company, id, m).await?;
    }
    Ok(id)
}

/// Abre (o reutiliza) la conversación directa con otra persona de la empresa.
pub async fn open_direct(
    tx: &mut Tx,
    company: CompanyId,
    user: UserId,
    other: Uuid,
) -> Result<Uuid, MessagingError> {
    if other == user.0 {
        return Err(MessagingError::Invalid(
            "no puedes escribirte a ti mismo".into(),
        ));
    }
    let (a, b) = if user.0 < other {
        (user.0, other)
    } else {
        (other, user.0)
    };
    let key = format!("{a}:{b}");
    // RLS oculta la fila si aún no somos integrantes: por eso se busca con la función.
    if let Some((id,)) = sqlx::query_as::<_, (Uuid,)>(
        "SELECT id FROM mh.conversations WHERE company_id = $1 AND direct_key = $2",
    )
    .bind(company.0)
    .bind(&key)
    .fetch_optional(&mut **tx)
    .await?
    {
        return Ok(id);
    }
    let (id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO mh.conversations (company_id, kind, direct_key, created_by) \
         VALUES ($1, 'direct', $2, $3) RETURNING id",
    )
    .bind(company.0)
    .bind(&key)
    .bind(user.0)
    .fetch_one(&mut **tx)
    .await?;
    add_member(tx, company, id, user.0).await?;
    add_member(tx, company, id, other).await?;
    Ok(id)
}

/// Chat de una obra: se crea con los integrantes de la obra. Solo los abre
/// un integrante de la obra o un admin; quien llegue después a la obra se
/// agrega con [`add_members`].
pub async fn open_project(
    tx: &mut Tx,
    company: CompanyId,
    user: UserId,
    project: Uuid,
) -> Result<Uuid, MessagingError> {
    let (is_admin, is_member, exists): (bool, bool, bool) = sqlx::query_as(
        "SELECT mh.is_company_admin(), \
                EXISTS (SELECT 1 FROM mh.project_members WHERE company_id = $1 AND project_id = $2 AND user_id = $3), \
                EXISTS (SELECT 1 FROM mh.projects WHERE company_id = $1 AND id = $2)",
    )
    .bind(company.0)
    .bind(project)
    .bind(user.0)
    .fetch_one(&mut **tx)
    .await?;
    if !exists {
        return Err(MessagingError::NotFound);
    }
    if !is_admin && !is_member {
        return Err(MessagingError::Forbidden);
    }
    // RLS oculta el chat si aún no estoy en él: se busca con la función.
    let (existing,): (Option<Uuid>,) = sqlx::query_as("SELECT mh.project_conversation_id($1)")
        .bind(project)
        .fetch_one(&mut **tx)
        .await?;
    if let Some(id) = existing {
        if !is_member_of(tx, id).await? {
            // Existe pero no estoy: entro si soy integrante de la obra o admin.
            add_member(tx, company, id, user.0).await?;
        }
        return Ok(id);
    }
    let (id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO mh.conversations (company_id, kind, project_id, title, created_by) \
         SELECT $1, 'project', $2, p.name, $3 FROM mh.projects p WHERE p.company_id = $1 AND p.id = $2 \
         RETURNING id",
    )
    .bind(company.0)
    .bind(project)
    .bind(user.0)
    .fetch_one(&mut **tx)
    .await?;
    add_member(tx, company, id, user.0).await?;
    let members: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT pm.user_id FROM mh.project_members pm \
         WHERE pm.company_id = $1 AND pm.project_id = $2 AND mh.is_active_company_member(pm.user_id)",
    )
    .bind(company.0)
    .bind(project)
    .fetch_all(&mut **tx)
    .await?;
    for (m,) in members {
        add_member(tx, company, id, m).await?;
    }
    Ok(id)
}

async fn is_member_of(tx: &mut Tx, conversation: Uuid) -> Result<bool, MessagingError> {
    let (ok,): (bool,) = sqlx::query_as("SELECT mh.is_conversation_member($1)")
        .bind(conversation)
        .fetch_one(&mut **tx)
        .await?;
    Ok(ok)
}

async fn require_member(tx: &mut Tx, conversation: Uuid) -> Result<(), MessagingError> {
    if is_member_of(tx, conversation).await? {
        Ok(())
    } else {
        // Igual que "no existe": no se revela si la conversación existe.
        Err(MessagingError::NotFound)
    }
}

pub async fn members(tx: &mut Tx, conversation: Uuid) -> Result<Vec<Person>, MessagingError> {
    require_member(tx, conversation).await?;
    Ok(sqlx::query_as(
        "SELECT d.user_id, d.display_name, d.active FROM mh.conversation_members m \
         JOIN mh.company_directory() d ON d.user_id = m.user_id \
         WHERE m.conversation_id = $1 ORDER BY d.display_name",
    )
    .bind(conversation)
    .fetch_all(&mut **tx)
    .await?)
}

pub async fn add_members(
    tx: &mut Tx,
    company: CompanyId,
    conversation: Uuid,
    users: &[Uuid],
) -> Result<(), MessagingError> {
    require_member(tx, conversation).await?;
    for u in users {
        add_member(tx, company, conversation, *u).await?;
    }
    Ok(())
}

pub async fn remove_member(
    tx: &mut Tx,
    conversation: Uuid,
    member: Uuid,
) -> Result<(), MessagingError> {
    let r = sqlx::query(
        "DELETE FROM mh.conversation_members WHERE conversation_id = $1 AND user_id = $2",
    )
    .bind(conversation)
    .bind(member)
    .execute(&mut **tx)
    .await?;
    if r.rows_affected() == 0 {
        return Err(MessagingError::NotFound);
    }
    Ok(())
}

const MSG_SQL: &str = "\
SELECT m.id, m.conversation_id, m.author_id, \
       coalesce(d.display_name, '(persona)') AS author_name, \
       m.body, m.created_at, m.retracted_at IS NOT NULL AS retracted \
FROM mh.messages m LEFT JOIN mh.company_directory() d ON d.user_id = m.author_id";

/// Página de mensajes, del más nuevo al más viejo. `before` = id del último
/// mensaje recibido para pedir la página anterior.
pub async fn messages(
    tx: &mut Tx,
    conversation: Uuid,
    before: Option<Uuid>,
) -> Result<Vec<MessageRow>, MessagingError> {
    require_member(tx, conversation).await?;
    Ok(sqlx::query_as(&format!(
        "{MSG_SQL} WHERE m.conversation_id = $1 AND ($2::uuid IS NULL OR (m.created_at, m.id) < \
           (SELECT b.created_at, b.id FROM mh.messages b WHERE b.conversation_id = $1 AND b.id = $2)) \
         ORDER BY m.created_at DESC, m.id DESC LIMIT {PAGE}"
    ))
    .bind(conversation)
    .bind(before)
    .fetch_all(&mut **tx)
    .await?)
}

async fn member_ids(tx: &mut Tx, conversation: Uuid) -> Result<Vec<Uuid>, MessagingError> {
    let rows: Vec<(Uuid,)> =
        sqlx::query_as("SELECT user_id FROM mh.conversation_members WHERE conversation_id = $1")
            .bind(conversation)
            .fetch_all(&mut **tx)
            .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

/// Envía un mensaje. Devuelve el mensaje y el aviso para publicar DESPUÉS
/// del commit. Reintentar con el mismo `client_id` devuelve el mismo mensaje.
pub async fn send(
    tx: &mut Tx,
    company: CompanyId,
    user: UserId,
    conversation: Uuid,
    m: NewMessage,
) -> Result<(MessageRow, Event), MessagingError> {
    let body = m.body.trim();
    if body.is_empty() || body.chars().count() > MAX_BODY_CHARS {
        return Err(MessagingError::Invalid(format!(
            "el mensaje debe tener de 1 a {MAX_BODY_CHARS} caracteres"
        )));
    }
    require_member(tx, conversation).await?;
    let inserted: Option<(Uuid,)> = sqlx::query_as(
        "INSERT INTO mh.messages (company_id, conversation_id, author_id, body, client_id) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (company_id, conversation_id, author_id, client_id) DO NOTHING \
         RETURNING id",
    )
    .bind(company.0)
    .bind(conversation)
    .bind(user.0)
    .bind(body)
    .bind(m.client_id)
    .fetch_optional(&mut **tx)
    .await?;
    let id = match inserted {
        Some((id,)) => id,
        None => {
            // Reintento: el mensaje ya existía.
            let (id,): (Uuid,) = sqlx::query_as(
                "SELECT id FROM mh.messages \
                 WHERE conversation_id = $1 AND author_id = $2 AND client_id = $3",
            )
            .bind(conversation)
            .bind(user.0)
            .bind(m.client_id)
            .fetch_one(&mut **tx)
            .await?;
            id
        }
    };
    mark_read(tx, user, conversation).await?;
    let row = message(tx, id).await?;
    let ev = Event {
        company_id: company.0,
        users: member_ids(tx, conversation).await?,
        conversation_id: conversation,
        message_id: Some(id),
        kind: EventKind::Message,
    };
    Ok((row, ev))
}

async fn message(tx: &mut Tx, id: Uuid) -> Result<MessageRow, MessagingError> {
    sqlx::query_as(&format!("{MSG_SQL} WHERE m.id = $1"))
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(MessagingError::NotFound)
}

pub async fn retract(
    tx: &mut Tx,
    company: CompanyId,
    user: UserId,
    id: Uuid,
) -> Result<(MessageRow, Event), MessagingError> {
    let row = message(tx, id).await?;
    if row.author_id != user.0 {
        return Err(MessagingError::Forbidden);
    }
    if row.retracted {
        return Err(MessagingError::Conflict(
            "el mensaje ya fue retirado".into(),
        ));
    }
    sqlx::query("UPDATE mh.messages SET retracted_at = now() WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    let row = message(tx, id).await?;
    let ev = Event {
        company_id: company.0,
        users: member_ids(tx, row.conversation_id).await?,
        conversation_id: row.conversation_id,
        message_id: Some(id),
        kind: EventKind::Retracted,
    };
    Ok((row, ev))
}

pub async fn mark_read(
    tx: &mut Tx,
    user: UserId,
    conversation: Uuid,
) -> Result<(), MessagingError> {
    let r = sqlx::query(
        "UPDATE mh.conversation_members SET last_read_at = now() \
         WHERE conversation_id = $1 AND user_id = $2",
    )
    .bind(conversation)
    .bind(user.0)
    .execute(&mut **tx)
    .await?;
    if r.rows_affected() == 0 {
        return Err(MessagingError::NotFound);
    }
    Ok(())
}
