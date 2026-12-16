//! Almacén de originales.
//! * `Database`: tabla `mh.document_blobs` (desarrollo y pruebas).
//! * `R2`: Cloudflare R2 por su API compatible con S3 (firma SigV4), llave
//!   `{company_id}/{document_id}`. El SHA-256 del contenido viaja firmado en
//!   `x-amz-content-sha256`, así R2 rechaza un cuerpo alterado; el worker lo
//!   vuelve a comprobar contra `mh.documents.sha256` al leer.
//!
//! Llaves separadas: la API usa un token de R2 con escritura; el worker, uno
//! de solo lectura. Ninguna llave de R2 sale del backend.

use crate::RagError;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::time::Duration;

#[derive(Clone)]
pub enum ObjectStore {
    Database,
    R2(R2),
}

#[derive(Clone)]
pub struct R2 {
    /// p. ej. `https://<cuenta>.r2.cloudflarestorage.com`
    endpoint: String,
    host: String,
    bucket: String,
    access_key: String,
    secret_key: String,
    client: reqwest::Client,
}

impl ObjectStore {
    /// Lee `R2_ENDPOINT`, `R2_BUCKET`, `R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY`.
    /// Si falta alguna, usa la base de datos. Si están a medias, es un error.
    pub fn from_env() -> Result<Self, String> {
        let vars = [
            "R2_ENDPOINT",
            "R2_BUCKET",
            "R2_ACCESS_KEY_ID",
            "R2_SECRET_ACCESS_KEY",
        ];
        let vals: Vec<Option<String>> = vars
            .iter()
            .map(|v| std::env::var(v).ok().filter(|s| !s.trim().is_empty()))
            .collect();
        if vals.iter().all(Option::is_none) {
            return Ok(Self::Database);
        }
        if vals.iter().any(Option::is_none) {
            return Err(format!("R2 a medias: define las cuatro variables {vars:?}"));
        }
        let v: Vec<String> = vals.into_iter().flatten().collect();
        R2::new(&v[0], &v[1], &v[2], &v[3]).map(Self::R2)
    }

    pub fn backend(&self) -> &'static str {
        match self {
            Self::Database => "db",
            Self::R2(_) => "r2",
        }
    }
}

impl R2 {
    pub fn new(
        endpoint: &str,
        bucket: &str,
        access_key: &str,
        secret_key: &str,
    ) -> Result<Self, String> {
        let endpoint = endpoint.trim_end_matches('/').to_owned();
        let url =
            reqwest::Url::parse(&endpoint).map_err(|e| format!("R2_ENDPOINT inválido: {e}"))?;
        let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
        if url.scheme() != "https" && !local {
            return Err("R2_ENDPOINT debe usar https".into());
        }
        let host = match url.port() {
            Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };
        if bucket.is_empty()
            || !bucket
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err("R2_BUCKET inválido".into());
        }
        Ok(Self {
            endpoint,
            host,
            bucket: bucket.to_owned(),
            access_key: access_key.to_owned(),
            secret_key: secret_key.to_owned(),
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .map_err(|e| e.to_string())?,
        })
    }

    fn path(&self, key: &str) -> String {
        format!("/{}/{}", self.bucket, key)
    }

    pub async fn put(&self, key: &str, body: Vec<u8>, content_type: &str) -> Result<(), RagError> {
        let hash = hex::encode(Sha256::digest(&body));
        let now = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let headers = vec![
            ("content-type".to_owned(), content_type.to_owned()),
            ("host".to_owned(), self.host.clone()),
            ("x-amz-content-sha256".to_owned(), hash.clone()),
            ("x-amz-date".to_owned(), now.clone()),
        ];
        let auth = sign(
            &self.access_key,
            &self.secret_key,
            "auto",
            "PUT",
            &self.path(key),
            &headers,
            &hash,
            &now,
        );
        let r = self
            .client
            .put(format!("{}{}", self.endpoint, self.path(key)))
            .header("content-type", content_type)
            .header("x-amz-content-sha256", &hash)
            .header("x-amz-date", &now)
            .header("authorization", auth)
            .body(body)
            .send()
            .await
            .map_err(|e| RagError::Upstream(format!("r2: {e}")))?;
        if !r.status().is_success() {
            return Err(RagError::Upstream(format!("r2: PUT HTTP {}", r.status())));
        }
        Ok(())
    }

    pub async fn get(&self, key: &str) -> Result<Vec<u8>, RagError> {
        let hash = hex::encode(Sha256::digest(b""));
        let now = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let headers = vec![
            ("host".to_owned(), self.host.clone()),
            ("x-amz-content-sha256".to_owned(), hash.clone()),
            ("x-amz-date".to_owned(), now.clone()),
        ];
        let auth = sign(
            &self.access_key,
            &self.secret_key,
            "auto",
            "GET",
            &self.path(key),
            &headers,
            &hash,
            &now,
        );
        let r = self
            .client
            .get(format!("{}{}", self.endpoint, self.path(key)))
            .header("x-amz-content-sha256", &hash)
            .header("x-amz-date", &now)
            .header("authorization", auth)
            .send()
            .await
            .map_err(|e| RagError::Upstream(format!("r2: {e}")))?;
        if !r.status().is_success() {
            return Err(RagError::Upstream(format!("r2: GET HTTP {}", r.status())));
        }
        Ok(r.bytes()
            .await
            .map_err(|e| RagError::Upstream(format!("r2: {e}")))?
            .to_vec())
    }
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).unwrap_or_else(|_| unreachable!());
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

/// Encabezado `Authorization` de AWS SigV4 para S3 (sin query string).
/// `headers` en minúsculas y ordenados por nombre.
#[allow(clippy::too_many_arguments)]
pub fn sign(
    access_key: &str,
    secret_key: &str,
    region: &str,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    payload_hash: &str,
    amz_date: &str,
) -> String {
    let date = &amz_date[..8];
    let canonical_headers: String = headers
        .iter()
        .map(|(k, v)| format!("{k}:{}\n", v.trim()))
        .collect();
    let signed: Vec<&str> = headers.iter().map(|(k, _)| k.as_str()).collect();
    let signed = signed.join(";");
    let canonical = format!("{method}\n{path}\n\n{canonical_headers}\n{signed}\n{payload_hash}");
    let scope = format!("{date}/{region}/s3/aws4_request");
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        hex::encode(Sha256::digest(canonical.as_bytes()))
    );
    let k = hmac(format!("AWS4{secret_key}").as_bytes(), date.as_bytes());
    let k = hmac(&k, region.as_bytes());
    let k = hmac(&k, b"s3");
    let k = hmac(&k, b"aws4_request");
    let sig = hex::encode(hmac(&k, to_sign.as_bytes()));
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed}, Signature={sig}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ejemplo oficial de AWS («GET Object», documentación de SigV4 para S3).
    #[test]
    fn matches_aws_documented_signature() {
        let h = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let auth = sign(
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            "us-east-1",
            "GET",
            "/test.txt",
            &[
                h("host", "examplebucket.s3.amazonaws.com"),
                h("range", "bytes=0-9"),
                h("x-amz-content-sha256", empty),
                h("x-amz-date", "20130524T000000Z"),
            ],
            empty,
            "20130524T000000Z",
        );
        assert!(
            auth.ends_with(
                "Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
            ),
            "{auth}"
        );
    }

    #[test]
    fn rejects_plain_http_and_bad_bucket() {
        assert!(R2::new("http://x.r2.cloudflarestorage.com", "b", "a", "s").is_err());
        assert!(R2::new("https://x.r2.cloudflarestorage.com", "Bucket_1", "a", "s").is_err());
        assert!(R2::new("https://x.r2.cloudflarestorage.com", "mh-docs", "a", "s").is_ok());
    }
}
