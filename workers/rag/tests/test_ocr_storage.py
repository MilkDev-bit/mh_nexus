"""OCR de PDF escaneado y lectura de originales desde R2 (moto como S3 local)."""

from __future__ import annotations

import hashlib
import io
import os
import shutil
import uuid

import pytest

from mh_rag_worker import storage
from mh_rag_worker.extract import extract_text


def _scanned_pdf(text: str) -> bytes:
    from PIL import Image, ImageDraw, ImageFont

    img = Image.new("RGB", (1700, 600), "white")
    draw = ImageDraw.Draw(img)
    try:
        font = ImageFont.truetype("DejaVuSans.ttf", 56)
    except OSError:
        font = ImageFont.load_default(size=56)
    draw.text((80, 200), text, fill="black", font=font)
    buf = io.BytesIO()
    img.save(buf, format="PDF", resolution=150)
    return buf.getvalue()


@pytest.mark.skipif(shutil.which("tesseract") is None, reason="sin tesseract")
def test_scanned_pdf_goes_through_ocr():
    text, ocr = extract_text("application/pdf", _scanned_pdf("Bitacora de obra cimentacion"))
    assert ocr is True
    assert "cimentacion" in text.lower()


def test_plain_text_does_not_use_ocr():
    assert extract_text("text/plain", "hola".encode()) == ("hola", False)


ENDPOINT = os.environ.get("MH_TEST_S3_ENDPOINT")


@pytest.mark.skipif(not ENDPOINT, reason="sin MH_TEST_S3_ENDPOINT")
def test_r2_read_verifies_hash(monkeypatch):
    import boto3

    bucket = f"mh-test-{uuid.uuid4().hex[:8]}"
    for k, v in {"R2_ENDPOINT": ENDPOINT, "R2_BUCKET": bucket,
                 "R2_ACCESS_KEY_ID": "test", "R2_SECRET_ACCESS_KEY": "test"}.items():
        monkeypatch.setenv(k, v)
    monkeypatch.setattr(storage, "_client", None)
    s3 = boto3.client("s3", endpoint_url=ENDPOINT, aws_access_key_id="test",
                      aws_secret_access_key="test", region_name="us-east-1")
    s3.create_bucket(Bucket=bucket)
    company, doc = str(uuid.uuid4()), str(uuid.uuid4())
    body = b"contenido original"
    s3.put_object(Bucket=bucket, Key=f"{company}/{doc}", Body=body)

    assert storage.read_original(None, "r2", company, doc, hashlib.sha256(body).digest()) == body
    with pytest.raises(ValueError, match="SHA-256"):
        storage.read_original(None, "r2", company, doc, hashlib.sha256(b"otro").digest())
