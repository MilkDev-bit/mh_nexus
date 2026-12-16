//! Redis de caché (separado del broker de colas).
//!
//! Toda llave se construye con [`Keys`], que exige el prefijo
//! `{env}:{company_id}:`; no hay forma de escribir una llave sin empresa.
//! Si Redis falla, la caché se omite (se registra) y el límite de consultas
//! usa un contador en memoria: el asistente sigue funcionando sin mezclar
//! datos entre empresas.

use crate::EnvName;
use mh_core::{CompanyId, UserId};
use redis::aio::ConnectionManager;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct Keys {
    env: EnvName,
}

impl Keys {
    pub fn new(env: EnvName) -> Self {
        Self { env }
    }
    fn base(&self, company: CompanyId) -> String {
        format!("{}:{}", self.env.as_str(), company)
    }
    /// Respuesta del asistente, segmentada por huella de acceso.
    pub fn answer(&self, company: CompanyId, access: &str, index_ver: &str, q: &str) -> String {
        format!("{}:rag:ans:{access}:{index_ver}:{q}", self.base(company))
    }
    /// Contador de consultas por usuario y minuto.
    pub fn rate(&self, company: CompanyId, user: UserId, minute: i64) -> String {
        format!("{}:rl:asistente:{user}:{minute}", self.base(company))
    }
}

pub struct Cache {
    pub keys: Keys,
    redis: Option<ConnectionManager>,
    local_rate: Mutex<HashMap<String, (u32, Instant)>>,
}

/// Consultas por usuario por minuto.
pub const RATE_PER_MINUTE: u32 = 20;
pub const ANSWER_TTL_SECS: u64 = 600;

impl Cache {
    pub fn disabled(env: EnvName) -> Self {
        Self {
            keys: Keys::new(env),
            redis: None,
            local_rate: Mutex::new(HashMap::new()),
        }
    }

    /// Conecta a `REDIS_CACHE_URL` (`redis://` o `rediss://` con TLS).
    pub async fn connect(env: EnvName, url: &str) -> Result<Self, redis::RedisError> {
        let client = redis::Client::open(url)?;
        let mgr = tokio::time::timeout(Duration::from_secs(5), ConnectionManager::new(client))
            .await
            .map_err(|_| {
                redis::RedisError::from((redis::ErrorKind::Io, "tiempo agotado conectando a Redis"))
            })??;
        Ok(Self {
            keys: Keys::new(env),
            redis: Some(mgr),
            local_rate: Mutex::new(HashMap::new()),
        })
    }

    pub fn enabled(&self) -> bool {
        self.redis.is_some()
    }

    pub async fn get(&self, key: &str) -> Option<String> {
        let mut con = self.redis.clone()?;
        match redis::cmd("GET")
            .arg(key)
            .query_async::<Option<String>>(&mut con)
            .await
        {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(error = %e, "caché Redis no disponible (GET)");
                None
            }
        }
    }

    pub async fn set(&self, key: &str, value: &str, ttl: u64) {
        let Some(mut con) = self.redis.clone() else {
            return;
        };
        if let Err(e) = redis::cmd("SET")
            .arg(key)
            .arg(value)
            .arg("EX")
            .arg(ttl)
            .query_async::<()>(&mut con)
            .await
        {
            tracing::warn!(error = %e, "caché Redis no disponible (SET)");
        }
    }

    /// `true` si el usuario aún tiene cupo este minuto.
    pub async fn allow(&self, company: CompanyId, user: UserId) -> bool {
        let minute = chrono::Utc::now().timestamp() / 60;
        let key = self.keys.rate(company, user, minute);
        if let Some(mut con) = self.redis.clone() {
            let r: Result<(u32,), _> = redis::pipe()
                .atomic()
                .cmd("INCR")
                .arg(&key)
                .cmd("EXPIRE")
                .arg(&key)
                .arg(70)
                .ignore()
                .query_async(&mut con)
                .await;
            match r {
                Ok((n,)) => return n <= RATE_PER_MINUTE,
                Err(e) => tracing::warn!(error = %e, "límite en Redis no disponible; uso memoria"),
            }
        }
        let mut m = self.local_rate.lock().unwrap_or_else(|p| p.into_inner());
        m.retain(|_, (_, t)| t.elapsed() < Duration::from_secs(120));
        let e = m.entry(key).or_insert((0, Instant::now()));
        e.0 += 1;
        e.0 <= RATE_PER_MINUTE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn every_key_starts_with_env_and_company() {
        let k = Keys::new(EnvName::parse("prod").expect("env"));
        let c = CompanyId(Uuid::nil());
        let u = UserId(Uuid::nil());
        let p = format!("prod:{}:", Uuid::nil());
        assert!(k.answer(c, "ab", "1-1", "q").starts_with(&p));
        assert!(k.rate(c, u, 5).starts_with(&p));
        assert!(EnvName::parse("Prod").is_none());
        assert!(EnvName::parse("prod:x").is_none());
    }
}
