//! Avisos en tiempo real.
//!
//! Un aviso dice solo "en la conversación X de la empresa E hay un mensaje
//! nuevo o retirado" y a qué usuarios va. No lleva texto: el cliente pide el
//! contenido por HTTP, con RLS. Con varias instancias de la API los avisos se
//! reparten por Redis (canal `{env}:chat-events`); con una sola basta el
//! canal en memoria.

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::sync::broadcast;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Message,
    Retracted,
    Membership,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Event {
    pub company_id: Uuid,
    /// Destinatarios: integrantes de la conversación al momento del aviso.
    pub users: Vec<Uuid>,
    pub conversation_id: Uuid,
    pub message_id: Option<Uuid>,
    pub kind: EventKind,
}

impl Event {
    /// ¿Debe recibirlo esta conexión (usuario + empresa activa)?
    pub fn is_for(&self, company: Uuid, user: Uuid) -> bool {
        self.company_id == company && self.users.contains(&user)
    }
}

/// Lo que se envía al navegador: sin la lista de destinatarios.
#[derive(Debug, Serialize)]
pub struct ClientEvent {
    #[serde(rename = "type")]
    pub kind: EventKind,
    pub conversation_id: Uuid,
    pub message_id: Option<Uuid>,
}

impl From<&Event> for ClientEvent {
    fn from(e: &Event) -> Self {
        Self {
            kind: e.kind,
            conversation_id: e.conversation_id,
            message_id: e.message_id,
        }
    }
}

#[derive(Clone)]
pub struct Hub {
    local: broadcast::Sender<Event>,
    redis: Option<RedisBus>,
}

#[derive(Clone)]
struct RedisBus {
    conn: redis::aio::ConnectionManager,
    channel: String,
}

impl Default for Hub {
    fn default() -> Self {
        Self::local()
    }
}

impl Hub {
    /// Una sola instancia de la API.
    pub fn local() -> Self {
        let (local, _) = broadcast::channel(1024);
        Self { local, redis: None }
    }

    /// Varias instancias: publica en Redis y reenvía lo recibido al canal local.
    pub async fn with_redis(env: &str, url: &str) -> Result<Self, redis::RedisError> {
        let client = redis::Client::open(url)?;
        let conn = tokio::time::timeout(
            Duration::from_secs(5),
            redis::aio::ConnectionManager::new(client.clone()),
        )
        .await
        .map_err(|_| {
            redis::RedisError::from((redis::ErrorKind::Io, "tiempo agotado conectando a Redis"))
        })??;
        let channel = format!("{env}:chat-events");
        let hub = Self {
            local: broadcast::channel(1024).0,
            redis: Some(RedisBus {
                conn,
                channel: channel.clone(),
            }),
        };
        let local = hub.local.clone();
        tokio::spawn(async move {
            loop {
                if let Err(e) = relay(&client, &channel, &local).await {
                    tracing::warn!(error = %e, "suscripción de avisos en Redis caída; reintento en 2 s");
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
        Ok(hub)
    }

    pub fn backend(&self) -> &'static str {
        if self.redis.is_some() {
            "redis"
        } else {
            "memoria"
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.local.subscribe()
    }

    /// Publicar SIEMPRE después del commit. Si Redis falla, al menos avisa
    /// a las conexiones de esta instancia.
    pub async fn publish(&self, ev: Event) {
        if let Some(bus) = &self.redis {
            let mut conn = bus.conn.clone();
            match serde_json::to_string(&ev) {
                Ok(payload) => {
                    let r: Result<i64, _> = redis::cmd("PUBLISH")
                        .arg(&bus.channel)
                        .arg(payload)
                        .query_async(&mut conn)
                        .await;
                    match r {
                        Ok(_) => return,
                        Err(e) => {
                            tracing::warn!(error = %e, "no se pudo publicar el aviso en Redis")
                        }
                    }
                }
                Err(e) => tracing::error!(error = %e, "aviso no serializable"),
            }
        }
        let _ = self.local.send(ev);
    }
}

async fn relay(
    client: &redis::Client,
    channel: &str,
    local: &broadcast::Sender<Event>,
) -> Result<(), redis::RedisError> {
    let mut pubsub = client.get_async_pubsub().await?;
    pubsub.subscribe(channel).await?;
    let mut stream = pubsub.into_on_message();
    while let Some(msg) = stream.next().await {
        let payload: String = match msg.get_payload() {
            Ok(p) => p,
            Err(_) => continue,
        };
        match serde_json::from_str::<Event>(&payload) {
            Ok(ev) => {
                let _ = local.send(ev);
            }
            Err(e) => tracing::warn!(error = %e, "aviso inválido en Redis: se ignora"),
        }
    }
    Err(redis::RedisError::from((
        redis::ErrorKind::Io,
        "la suscripción terminó",
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_goes_only_to_members_of_that_company() {
        let (c, u, other) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let ev = Event {
            company_id: c,
            users: vec![u],
            conversation_id: Uuid::new_v4(),
            message_id: None,
            kind: EventKind::Message,
        };
        assert!(ev.is_for(c, u));
        assert!(!ev.is_for(c, other));
        assert!(!ev.is_for(Uuid::new_v4(), u));
        let json = serde_json::to_value(ClientEvent::from(&ev)).unwrap_or_default();
        assert!(
            json.get("users").is_none(),
            "el navegador no recibe destinatarios"
        );
        assert_eq!(json["type"], "message");
    }

    #[tokio::test]
    async fn local_hub_delivers_after_publish() {
        let hub = Hub::local();
        let mut rx = hub.subscribe();
        let ev = Event {
            company_id: Uuid::new_v4(),
            users: vec![Uuid::new_v4()],
            conversation_id: Uuid::new_v4(),
            message_id: Some(Uuid::new_v4()),
            kind: EventKind::Retracted,
        };
        hub.publish(ev.clone()).await;
        assert_eq!(rx.recv().await.ok(), Some(ev));
    }
}

#[cfg(test)]
mod redis_tests {
    use super::*;

    /// Dos instancias de la API comparten avisos por Redis.
    #[tokio::test]
    async fn two_instances_share_notices_through_redis() {
        let Ok(url) = std::env::var("MH_TEST_REDIS_URL") else {
            eprintln!("MH_TEST_REDIS_URL no definida: se omite");
            return;
        };
        let a = Hub::with_redis("test", &url).await.expect("a");
        let b = Hub::with_redis("test", &url).await.expect("b");
        let mut rx = b.subscribe();
        tokio::time::sleep(Duration::from_millis(300)).await; // suscripción lista
        let ev = Event {
            company_id: Uuid::new_v4(),
            users: vec![Uuid::new_v4()],
            conversation_id: Uuid::new_v4(),
            message_id: Some(Uuid::new_v4()),
            kind: EventKind::Message,
        };
        a.publish(ev.clone()).await;
        let got = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("a tiempo")
            .expect("recibido");
        assert_eq!(got, ev);
    }
}
