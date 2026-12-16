//! Embeddings. Dos proveedores:
//! * `Simulated`: vector determinista por hashing de palabras (1024 dim).
//!   NO es semántico: sirve para pruebas y para operar sin llave. Se marca
//!   `sim-hash-v1` en cada fragmento y en cada respuesta.
//! * `Voyage`: API de Voyage AI (`voyage-3.5`, 1024 dim) con `VOYAGE_API_KEY`.
//!
//! Los fragmentos guardan el modelo; la búsqueda solo compara vectores del
//! mismo modelo.
// Aritmética de punto flotante permitida aquí: son vectores, no dinero.
#![allow(clippy::float_arithmetic)]

use crate::RagError;
use sha2::{Digest, Sha256};
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

pub const DIM: usize = 1024;
pub const SIMULATED_MODEL: &str = "sim-hash-v1";
pub const VOYAGE_MODEL: &str = "voyage-3.5";

#[derive(Clone)]
pub enum Embedder {
    Simulated,
    Voyage {
        key: String,
        client: reqwest::Client,
    },
}

impl Embedder {
    pub fn from_env() -> Self {
        match std::env::var("VOYAGE_API_KEY") {
            Ok(k) if !k.trim().is_empty() => Self::Voyage {
                key: k,
                client: reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(30))
                    .build()
                    .unwrap_or_default(),
            },
            _ => Self::Simulated,
        }
    }

    pub fn model(&self) -> &'static str {
        match self {
            Self::Simulated => SIMULATED_MODEL,
            Self::Voyage { .. } => VOYAGE_MODEL,
        }
    }

    pub fn is_simulated(&self) -> bool {
        matches!(self, Self::Simulated)
    }

    /// Embedding de una consulta.
    pub async fn embed_query(&self, text: &str) -> Result<Vec<f32>, RagError> {
        match self {
            Self::Simulated => Ok(simulated(text)),
            Self::Voyage { key, client } => {
                let body = serde_json::json!({
                    "input": [text], "model": VOYAGE_MODEL, "input_type": "query",
                    "output_dimension": DIM
                });
                let r = client
                    .post("https://api.voyageai.com/v1/embeddings")
                    .bearer_auth(key)
                    .json(&body)
                    .send()
                    .await
                    .map_err(|e| RagError::Upstream(format!("voyage: {e}")))?;
                if !r.status().is_success() {
                    return Err(RagError::Upstream(format!("voyage: HTTP {}", r.status())));
                }
                let v: serde_json::Value = r
                    .json()
                    .await
                    .map_err(|e| RagError::Upstream(format!("voyage: {e}")))?;
                let emb: Vec<f32> = v["data"][0]["embedding"]
                    .as_array()
                    .ok_or_else(|| RagError::Upstream("voyage: respuesta sin embedding".into()))?
                    .iter()
                    .filter_map(|x| x.as_f64().map(|f| f as f32))
                    .collect();
                if emb.len() != DIM {
                    return Err(RagError::Upstream("voyage: dimensión inesperada".into()));
                }
                Ok(emb)
            }
        }
    }
}

/// Minúsculas, sin acentos, palabras alfanuméricas de 2+ caracteres.
pub fn tokens(text: &str) -> Vec<String> {
    let folded: String = text
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect();
    folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.chars().count() >= 2)
        .map(str::to_owned)
        .collect()
}

/// Vector determinista: cada palabra suma ±1 en la posición dada por su
/// SHA-256; luego se normaliza (L2).
pub fn simulated(text: &str) -> Vec<f32> {
    let mut v = vec![0f32; DIM];
    for t in tokens(text) {
        let h = Sha256::digest(t.as_bytes());
        let idx = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as usize % DIM;
        v[idx] += if h[4] & 1 == 1 { -1.0 } else { 1.0 };
    }
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm == 0.0 {
        v[0] = 1.0;
    } else {
        v.iter_mut().for_each(|x| *x /= norm);
    }
    v
}

/// Literal de pgvector: `[0.1,0.2,...]`.
pub fn to_pg(v: &[f32]) -> String {
    let mut s = String::with_capacity(v.len() * 10);
    s.push('[');
    for (i, x) in v.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{x}"));
    }
    s.push(']');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_fold_accents_and_case() {
        assert_eq!(
            tokens("Ubicación: CIMENTACIÓN, losa-2 y A"),
            ["ubicacion", "cimentacion", "losa"]
        );
    }

    #[test]
    fn simulated_is_deterministic_and_normalized() {
        let a = simulated("cimbra de losa nivel 2");
        assert_eq!(a, simulated("Cimbra  de LOSA nivel 2"));
        let n: f32 = a.iter().map(|x| x * x).sum();
        assert!((n - 1.0).abs() < 1e-5);
        assert_eq!(simulated("").iter().filter(|x| **x != 0.0).count(), 1);
    }
}
