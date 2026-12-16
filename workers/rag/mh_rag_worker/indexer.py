"""Indexa un documento bajo RLS de la empresa indicada.

El worker se conecta con su propio rol (miembro de mh_worker_rw): solo puede
leer documentos y escribir fragmentos de la empresa que fija por
transacción. La regla de acceso (roles/obra) la hereda cada fragmento del
documento en PostgreSQL; el worker no la decide.
"""

from __future__ import annotations

import os
import uuid

import psycopg

from .chunking import chunk_text
from .embeddings import Embedder, to_pg
from .extract import extract_text
from .storage import read_original


class Skip(Exception):
    """El documento ya no debe indexarse (archivado / no existe)."""


def _connect() -> psycopg.Connection:
    url = os.environ["WORKER_DATABASE_URL"]
    return psycopg.connect(url, autocommit=False, connect_timeout=10)


def _set_company(cur: psycopg.Cursor, company_id: str) -> None:
    cur.execute("SELECT set_config('app.current_company_id', %s, true)", (company_id,))


def index_document(company_id: str, document_id: str, embedder: Embedder | None = None) -> int:
    # Solo identificadores bien formados.
    company_id = str(uuid.UUID(company_id))
    document_id = str(uuid.UUID(document_id))
    embedder = embedder or Embedder()
    with _connect() as conn:
        try:
            with conn.cursor() as cur:
                _set_company(cur, company_id)
                cur.execute(
                    "SELECT mime, status, storage_backend, sha256 FROM mh.documents "
                    "WHERE id = %s FOR UPDATE",
                    (document_id,),
                )
                row = cur.fetchone()
                if row is None:
                    raise Skip("no existe en esta empresa")
                mime, status, backend, sha = row
                if status == "archived":
                    raise Skip("archivado")
                data = read_original(cur, backend, company_id, document_id, sha)
                cur.execute("UPDATE mh.documents SET status = 'indexing' WHERE id = %s", (document_id,))
                text, ocr = extract_text(mime, data)
                chunks = chunk_text(text)
                if not chunks:
                    raise ValueError("el documento no tiene texto extraíble (¿PDF escaneado?)")
                vectors = embedder.embed_documents(chunks)
                cur.execute("DELETE FROM mh.document_chunks WHERE document_id = %s", (document_id,))
                for i, (c, v) in enumerate(zip(chunks, vectors)):
                    cur.execute(
                        "INSERT INTO mh.document_chunks (company_id, document_id, ordinal, content, "
                        "embedding, embedding_model, allowed_roles) "
                        "VALUES (mh.current_company_id(), %s, %s, %s, %s::text::extensions.vector, %s, '{}')",
                        (document_id, i, c, to_pg(v), embedder.model),
                    )
                cur.execute(
                    "UPDATE mh.documents SET status = 'indexed', chunk_count = %s, embedding_model = %s, "
                    "indexed_at = now(), ocr_used = %s, status_detail = %s WHERE id = %s",
                    (len(chunks), embedder.model, ocr,
                     "texto obtenido por OCR: puede tener errores de lectura" if ocr else None,
                     document_id),
                )
            conn.commit()
            return len(chunks)
        except Skip:
            conn.rollback()
            return 0
        except Exception as e:
            conn.rollback()
            _mark_failed(conn, company_id, document_id, str(e)[:400])
            raise


def _mark_failed(conn: psycopg.Connection, company_id: str, document_id: str, detail: str) -> None:
    with conn.cursor() as cur:
        _set_company(cur, company_id)
        cur.execute(
            "UPDATE mh.documents SET status = 'failed', status_detail = %s "
            "WHERE id = %s AND status <> 'archived'",
            (detail, document_id),
        )
    conn.commit()
