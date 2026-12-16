"""Lectura de originales. 'db' = mh.document_blobs; 'r2' = Cloudflare R2 (API S3)
con un token de SOLO LECTURA (R2_ENDPOINT, R2_BUCKET, R2_ACCESS_KEY_ID,
R2_SECRET_ACCESS_KEY). El contenido se verifica contra el SHA-256 registrado."""

from __future__ import annotations

import hashlib
import os

_client = None


def _r2():
    global _client
    if _client is None:
        import boto3
        from botocore.config import Config

        names = ("R2_ENDPOINT", "R2_BUCKET", "R2_ACCESS_KEY_ID", "R2_SECRET_ACCESS_KEY")
        missing = [n for n in names if not os.environ.get(n)]
        if missing:
            raise RuntimeError(f"faltan variables de R2: {missing}")
        _client = boto3.client(
            "s3",
            endpoint_url=os.environ["R2_ENDPOINT"],
            aws_access_key_id=os.environ["R2_ACCESS_KEY_ID"],
            aws_secret_access_key=os.environ["R2_SECRET_ACCESS_KEY"],
            region_name="auto",
            config=Config(signature_version="s3v4", s3={"addressing_style": "path"},
                          connect_timeout=10, read_timeout=60, retries={"max_attempts": 3}),
        )
    return _client


def read_original(cur, backend: str, company_id: str, document_id: str, sha256: bytes) -> bytes:
    if backend == "r2":
        obj = _r2().get_object(Bucket=os.environ["R2_BUCKET"], Key=f"{company_id}/{document_id}")
        data = obj["Body"].read()
    else:
        cur.execute("SELECT content FROM mh.document_blobs WHERE document_id = %s", (document_id,))
        (data,) = cur.fetchone()
        data = bytes(data)
    if hashlib.sha256(data).digest() != bytes(sha256):
        raise ValueError("el original no coincide con su SHA-256 registrado")
    return data
