-- no-transaction
-- =====================================================================
-- MH Nexus · 010_storage_ocr.sql
-- Originales en R2 (o en la base, en desarrollo) y marca de OCR.
-- =====================================================================
BEGIN;
SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, pg_catalog;

-- Dónde vive el original. 'db' = mh.document_blobs; 'r2' = Cloudflare R2
-- con la llave storage_key = {company_id}/{document_id}.
ALTER TABLE mh.documents
  ADD COLUMN storage_backend text NOT NULL DEFAULT 'db' CHECK (storage_backend IN ('db', 'r2')),
  -- El texto se obtuvo por OCR (PDF escaneado): puede tener errores de lectura.
  ADD COLUMN ocr_used boolean NOT NULL DEFAULT false;

GRANT SELECT (storage_backend) ON mh.documents TO mh_worker_rw;
GRANT UPDATE (ocr_used) ON mh.documents TO mh_worker_rw;

COMMIT;
