"""Extracción de texto. Si un PDF no trae texto (escaneado), se usa OCR
(Tesseract, español + inglés) página por página."""

from __future__ import annotations

import io

from pypdf import PdfReader

MAX_PAGES = 500
MAX_OCR_PAGES = 100
# Menos de esto por página en promedio = probablemente escaneado.
MIN_CHARS_PER_PAGE = 25
OCR_DPI = 300


def _ocr_pdf(data: bytes) -> str:
    import pypdfium2 as pdfium
    import pytesseract

    pdf = pdfium.PdfDocument(data)
    try:
        n = len(pdf)
        if n > MAX_OCR_PAGES:
            raise ValueError(f"PDF escaneado de más de {MAX_OCR_PAGES} páginas: divídelo")
        texts = []
        for i in range(n):
            img = pdf[i].render(scale=OCR_DPI / 72).to_pil()
            texts.append(pytesseract.image_to_string(img, lang="spa+eng", timeout=120))
        return "\n\n".join(texts)
    finally:
        pdf.close()


def extract_text(mime: str, data: bytes) -> tuple[str, bool]:
    """Devuelve (texto, se_uso_ocr)."""
    if mime in ("text/plain", "text/markdown"):
        return data.decode("utf-8"), False
    if mime == "application/pdf":
        reader = PdfReader(io.BytesIO(data))
        if reader.is_encrypted:
            raise ValueError("PDF cifrado: no se indexa")
        pages = len(reader.pages)
        if pages > MAX_PAGES:
            raise ValueError(f"PDF de más de {MAX_PAGES} páginas")
        text = "\n\n".join((p.extract_text() or "") for p in reader.pages)
        if len(text.strip()) >= MIN_CHARS_PER_PAGE * max(pages, 1):
            return text, False
        return _ocr_pdf(data), True
    raise ValueError(f"tipo no soportado: {mime}")
