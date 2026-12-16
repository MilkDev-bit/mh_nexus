"""Extracción de texto. Solo los tipos que acepta la API."""

from __future__ import annotations

import io

from pypdf import PdfReader

MAX_PAGES = 500


def extract_text(mime: str, data: bytes) -> str:
    if mime in ("text/plain", "text/markdown"):
        return data.decode("utf-8")
    if mime == "application/pdf":
        reader = PdfReader(io.BytesIO(data))
        if reader.is_encrypted:
            raise ValueError("PDF cifrado: no se indexa")
        if len(reader.pages) > MAX_PAGES:
            raise ValueError(f"PDF de más de {MAX_PAGES} páginas")
        return "\n\n".join((p.extract_text() or "") for p in reader.pages)
    raise ValueError(f"tipo no soportado: {mime}")
