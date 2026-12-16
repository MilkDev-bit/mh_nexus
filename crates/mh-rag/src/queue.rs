//! Publicación de tareas en el broker de Celery (Redis separado de la caché).
//!
//! Protocolo de mensajes v2 de Celery, serializado SOLO en JSON. El cuerpo
//! lleva únicamente identificadores (`company_id`, `document_id`): nunca
//! secretos, archivos ni texto de documentos. El worker lee el documento de
//! PostgreSQL con su propio rol y bajo RLS de esa empresa.

use crate::{EnvName, RagError};
use base64::Engine;
use mh_core::CompanyId;
use redis::aio::ConnectionManager;
use serde_json::json;
use std::time::Duration;
use uuid::Uuid;

/// Única tarea que la API puede encolar (el worker tiene la misma lista).
pub const INDEX_TASK: &str = "mh.rag.index_document";

#[derive(Clone)]
pub struct Broker {
    queue: String,
    con: ConnectionManager,
}

impl Broker {
    /// Conecta a `REDIS_BROKER_URL`. La cola es `{env}.rag_index`.
    pub async fn connect(env: &EnvName, url: &str) -> Result<Self, redis::RedisError> {
        let client = redis::Client::open(url)?;
        let con = tokio::time::timeout(Duration::from_secs(5), ConnectionManager::new(client))
            .await
            .map_err(|_| {
                redis::RedisError::from((
                    redis::ErrorKind::Io,
                    "tiempo agotado conectando al broker",
                ))
            })??;
        Ok(Self {
            queue: queue_name(env),
            con,
        })
    }

    pub fn queue(&self) -> &str {
        &self.queue
    }

    pub async fn enqueue_index(
        &self,
        company: CompanyId,
        document: Uuid,
    ) -> Result<Uuid, RagError> {
        let task_id = Uuid::new_v4();
        let msg = celery_message(&self.queue, task_id, company, document);
        let mut con = self.con.clone();
        redis::cmd("LPUSH")
            .arg(&self.queue)
            .arg(msg.to_string())
            .query_async::<i64>(&mut con)
            .await
            .map_err(|e| RagError::Upstream(format!("broker: {e}")))?;
        Ok(task_id)
    }
}

pub fn queue_name(env: &EnvName) -> String {
    format!("{}.rag_index", env.as_str())
}

/// Mensaje Celery v2 (kombu/Redis) con cuerpo JSON en base64.
pub fn celery_message(
    queue: &str,
    task_id: Uuid,
    company: CompanyId,
    document: Uuid,
) -> serde_json::Value {
    let kwargs = json!({ "company_id": company.to_string(), "document_id": document.to_string() });
    let body =
        json!([[], kwargs, { "callbacks": null, "errbacks": null, "chain": null, "chord": null }]);
    let b64 = base64::engine::general_purpose::STANDARD.encode(body.to_string());
    json!({
        "body": b64,
        "content-encoding": "utf-8",
        "content-type": "application/json",
        "headers": {
            "lang": "py",
            "task": INDEX_TASK,
            "id": task_id.to_string(),
            "shadow": null, "eta": null, "expires": null, "group": null, "group_index": null,
            "retries": 0, "timelimit": [null, null],
            "root_id": task_id.to_string(), "parent_id": null,
            "argsrepr": "()",
            "kwargsrepr": kwargs.to_string(),
            "origin": "identity-api",
            "ignore_result": true
        },
        "properties": {
            "correlation_id": task_id.to_string(),
            "reply_to": "",
            "delivery_mode": 2,
            "delivery_info": { "exchange": "", "routing_key": queue },
            "priority": 0,
            "body_encoding": "base64",
            "delivery_tag": Uuid::new_v4().to_string()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_carries_only_ids_as_json() {
        let c = CompanyId(Uuid::new_v4());
        let d = Uuid::new_v4();
        let m = celery_message("dev.rag_index", Uuid::new_v4(), c, d);
        assert_eq!(m["content-type"], "application/json");
        assert_eq!(m["headers"]["task"], INDEX_TASK);
        let raw = base64::engine::general_purpose::STANDARD
            .decode(m["body"].as_str().expect("body"))
            .expect("b64");
        let body: serde_json::Value = serde_json::from_slice(&raw).expect("json");
        let kw = body[1].as_object().expect("kwargs");
        assert_eq!(kw.len(), 2);
        assert_eq!(kw["company_id"], c.to_string());
        assert_eq!(kw["document_id"], d.to_string());
    }
}
