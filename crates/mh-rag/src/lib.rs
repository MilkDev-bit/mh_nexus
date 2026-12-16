//! Documentos y asistente IA con RAG por razón social.
//!
//! Garantías:
//! * Todo pasa por una transacción con `app.current_company_id` fijado: RLS
//!   limita documentos y fragmentos a la empresa activa, y una política
//!   restrictiva los limita además al rol y a la obra del usuario. El filtro
//!   ocurre en PostgreSQL, ANTES de recuperar fragmentos y ANTES de llamar al
//!   modelo.
//! * El modelo solo recibe fragmentos ya autorizados, envueltos como datos no
//!   confiables. Sus citas se verifican contra los fragmentos entregados.
//! * El asistente no ejecuta acciones: no tiene herramientas ni escribe en el
//!   ERP (solo deja su bitácora).
//! * La caché de respuestas se segmenta por `{env}:{company_id}` y por la
//!   huella de acceso (roles + obras) del usuario.

pub mod assistant;
pub mod cache;
pub mod chunk;
pub mod documents;
pub mod embed;
pub mod error;
pub mod llm;
pub mod queue;
pub mod storage;

pub use error::RagError;

/// Nombre del entorno (`MH_ENV`): solo minúsculas, para prefijar llaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvName(String);

impl EnvName {
    pub fn parse(s: &str) -> Option<Self> {
        let ok = !s.is_empty() && s.len() <= 16 && s.bytes().all(|b| b.is_ascii_lowercase());
        ok.then(|| Self(s.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
