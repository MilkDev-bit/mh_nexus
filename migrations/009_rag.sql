-- no-transaction
-- =====================================================================
-- MH Nexus · 009_rag.sql
-- Documentos y asistente IA con RAG híbrido (pgvector + tsvector).
--
-- Reglas:
--   * Cada documento y cada fragmento pertenece a UNA razón social
--     (company_id NOT NULL, RLS forzada, llaves compuestas).
--   * Además de la empresa, el acceso se filtra por ROL y por OBRA dentro
--     de la base de datos (política RESTRICTIVA): un fragmento que el
--     usuario no puede ver nunca sale de PostgreSQL, ni siquiera hacia el
--     modelo. El filtro ocurre ANTES de recuperar y ANTES de responder.
--   * Admin de la empresa ve todo lo de su empresa.
--   * El worker de indexación entra con su propio rol (mh_worker_rw): solo
--     lee documentos y escribe fragmentos de la empresa que fija por
--     transacción. No puede leer nada más del ERP.
--   * El asistente no modifica nada: sus consultas quedan en bitácora.
--
-- Requiere la extensión pgvector (la plantilla "Postgres" estándar de
-- Railway no la trae; usa una plantilla con pgvector).
-- =====================================================================

BEGIN;

DO $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_available_extensions WHERE name = 'vector') THEN
    RAISE EXCEPTION 'Falta la extensión pgvector en este servidor PostgreSQL. '
      'En Railway usa una plantilla de Postgres con pgvector; en Docker, la imagen pgvector/pgvector:pg16.';
  END IF;
END $$;

CREATE SCHEMA IF NOT EXISTS extensions;
CREATE EXTENSION IF NOT EXISTS vector WITH SCHEMA extensions;

DO $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'mh_worker_rw') THEN
    CREATE ROLE mh_worker_rw NOLOGIN NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB;
  END IF;
END $$;
GRANT USAGE ON SCHEMA extensions TO mh_owner, mh_app_rw, mh_worker_rw;
GRANT USAGE ON SCHEMA mh TO mh_worker_rw;

SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, extensions, pg_catalog;

-- ---------------------------------------------------------------------
-- Integrantes de obra (para limitar documentos de una obra)
-- ---------------------------------------------------------------------
CREATE TABLE mh.project_members (
  company_id  uuid NOT NULL REFERENCES mh.companies(id),
  project_id  uuid NOT NULL,
  user_id     uuid NOT NULL REFERENCES mh.users(id),
  added_by    uuid,
  added_at    timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, project_id, user_id),
  FOREIGN KEY (company_id, project_id) REFERENCES mh.projects(company_id, id)
);
CREATE INDEX pm_user_idx ON mh.project_members (company_id, user_id);

-- Roles vigentes del usuario actual en la empresa activa.
CREATE FUNCTION mh.current_roles() RETURNS text[]
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT coalesce(array_agg(role ORDER BY role), '{}')
  FROM mh.user_company_roles
  WHERE company_id = mh.current_company_id()
    AND user_id = mh.current_user_id()
    AND revoked_at IS NULL
$$;

-- ¿Puede el usuario actual leer un documento con estos roles y esta obra?
CREATE FUNCTION mh.can_read_document(p_roles text[], p_project uuid) RETURNS boolean
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
DECLARE r text[] := mh.current_roles();
BEGIN
  IF mh.current_user_id() IS NULL THEN
    RETURN false;
  END IF;
  IF 'admin' = ANY (r) THEN
    RETURN true;
  END IF;
  IF NOT (r && p_roles) THEN
    RETURN false;
  END IF;
  RETURN p_project IS NULL OR EXISTS (
    SELECT 1 FROM mh.project_members m
    WHERE m.company_id = mh.current_company_id()
      AND m.project_id = p_project AND m.user_id = mh.current_user_id());
END $$;

-- ---------------------------------------------------------------------
-- Documentos
-- ---------------------------------------------------------------------
CREATE TABLE mh.documents (
  company_id     uuid NOT NULL REFERENCES mh.companies(id),
  id             uuid NOT NULL DEFAULT gen_random_uuid(),
  title          text NOT NULL CHECK (length(btrim(title)) BETWEEN 1 AND 200),
  file_name      text NOT NULL CHECK (length(file_name) BETWEEN 1 AND 200),
  mime           text NOT NULL CHECK (mime IN ('text/plain', 'text/markdown', 'application/pdf')),
  size_bytes     integer NOT NULL CHECK (size_bytes BETWEEN 1 AND 10485760),
  sha256         bytea NOT NULL CHECK (length(sha256) = 32),
  project_id     uuid,
  allowed_roles  text[] NOT NULL CHECK (cardinality(allowed_roles) >= 1 AND allowed_roles <@ ARRAY[
                   'operations','hr','sales','billing','purchasing','payments','admin']::text[]),
  status         text NOT NULL DEFAULT 'pending'
                   CHECK (status IN ('pending', 'indexing', 'indexed', 'failed', 'archived')),
  status_detail  text CHECK (length(status_detail) <= 500),
  chunk_count    integer NOT NULL DEFAULT 0 CHECK (chunk_count >= 0),
  embedding_model text,
  storage_key    text NOT NULL,  -- {company_id}/{document_id}: partición por empresa
  created_by     uuid,
  created_at     timestamptz NOT NULL DEFAULT now(),
  indexed_at     timestamptz,
  enqueued_at    timestamptz,
  row_version    bigint NOT NULL DEFAULT 1,
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, sha256),
  FOREIGN KEY (company_id, project_id) REFERENCES mh.projects(company_id, id),
  CHECK (storage_key = company_id::text || '/' || id::text)
);

-- Almacén de objetos de respaldo. En producción el original va a R2 con la
-- misma llave {company_id}/{document_id}; esta tabla es el adaptador local.
CREATE TABLE mh.document_blobs (
  company_id   uuid NOT NULL,
  document_id  uuid NOT NULL,
  content      bytea NOT NULL,
  PRIMARY KEY (company_id, document_id),
  FOREIGN KEY (company_id, document_id) REFERENCES mh.documents(company_id, id) ON DELETE CASCADE
);

CREATE TABLE mh.document_chunks (
  company_id     uuid NOT NULL,
  document_id    uuid NOT NULL,
  ordinal        integer NOT NULL CHECK (ordinal >= 0),
  id             uuid NOT NULL DEFAULT gen_random_uuid(),
  content        text NOT NULL CHECK (length(content) BETWEEN 1 AND 8000),
  tsv            tsvector GENERATED ALWAYS AS (to_tsvector('spanish', content)) STORED,
  embedding      vector(1024) NOT NULL,
  embedding_model text NOT NULL,
  -- copia de la regla de acceso del documento (la fija el trigger)
  project_id     uuid,
  allowed_roles  text[] NOT NULL,
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, document_id, ordinal),
  FOREIGN KEY (company_id, document_id) REFERENCES mh.documents(company_id, id) ON DELETE CASCADE
);
CREATE INDEX dc_tsv_idx ON mh.document_chunks USING gin (tsv);
CREATE INDEX dc_company_idx ON mh.document_chunks (company_id, document_id);
CREATE INDEX dc_embedding_idx ON mh.document_chunks USING hnsw (embedding vector_cosine_ops);

CREATE TABLE mh.assistant_queries (
  company_id     uuid NOT NULL REFERENCES mh.companies(id),
  id             uuid NOT NULL DEFAULT gen_random_uuid(),
  user_id        uuid NOT NULL,
  project_id     uuid,
  question       text NOT NULL CHECK (length(question) BETWEEN 1 AND 2000),
  answer         text NOT NULL,
  cited_chunks   uuid[] NOT NULL DEFAULT '{}',
  retrieved      integer NOT NULL DEFAULT 0,
  provider       text NOT NULL,
  model          text,
  simulated      boolean NOT NULL,
  from_cache     boolean NOT NULL DEFAULT false,
  flags          text[] NOT NULL DEFAULT '{}',
  created_at     timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, id),
  FOREIGN KEY (company_id, project_id) REFERENCES mh.projects(company_id, id)
);
CREATE INDEX aq_user_idx ON mh.assistant_queries (company_id, user_id, created_at DESC);

-- ---------------------------------------------------------------------
-- Reglas de integridad
-- ---------------------------------------------------------------------
CREATE FUNCTION mh.documents_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    NEW.created_by := mh.current_user_id();
    NEW.status := 'pending'; NEW.chunk_count := 0; NEW.indexed_at := NULL;
    PERFORM mh.audit('create', 'document', NEW.id, jsonb_build_object(
      'title', NEW.title, 'project_id', NEW.project_id, 'roles', NEW.allowed_roles));
    RETURN NEW;
  END IF;
  -- La regla de acceso y la identidad del archivo no cambian: se archiva y se sube de nuevo.
  IF (NEW.company_id, NEW.id, NEW.title, NEW.file_name, NEW.mime, NEW.size_bytes, NEW.sha256,
      NEW.project_id, NEW.allowed_roles, NEW.storage_key, NEW.created_by, NEW.created_at)
     IS DISTINCT FROM
     (OLD.company_id, OLD.id, OLD.title, OLD.file_name, OLD.mime, OLD.size_bytes, OLD.sha256,
      OLD.project_id, OLD.allowed_roles, OLD.storage_key, OLD.created_by, OLD.created_at) THEN
    RAISE EXCEPTION 'un documento no se edita: archívalo y súbelo de nuevo' USING ERRCODE = 'MH409';
  END IF;
  IF OLD.status = 'archived' AND NEW.status <> 'archived' THEN
    RAISE EXCEPTION 'el documento está archivado' USING ERRCODE = 'MH409';
  END IF;
  IF NEW.status = 'archived' AND OLD.status <> 'archived' THEN
    PERFORM mh.audit('archive', 'document', NEW.id, '{}'::jsonb);
  END IF;
  NEW.row_version := OLD.row_version + 1;
  RETURN NEW;
END $$;
CREATE TRIGGER documents_guard BEFORE INSERT OR UPDATE ON mh.documents
  FOR EACH ROW EXECUTE FUNCTION mh.documents_guard();

-- Al archivar se borran los fragmentos (dejan de ser recuperables).
CREATE FUNCTION mh.documents_after_archive() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
BEGIN
  DELETE FROM mh.document_chunks WHERE company_id = NEW.company_id AND document_id = NEW.id;
  RETURN NULL;
END $$;
CREATE TRIGGER documents_after_archive AFTER UPDATE OF status ON mh.documents
  FOR EACH ROW WHEN (NEW.status = 'archived' AND OLD.status <> 'archived')
  EXECUTE FUNCTION mh.documents_after_archive();

-- El fragmento hereda la regla de acceso de su documento (no la decide quien escribe).
CREATE FUNCTION mh.document_chunks_inherit() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
DECLARE d record;
BEGIN
  SELECT project_id, allowed_roles, status INTO d
  FROM mh.documents WHERE company_id = NEW.company_id AND id = NEW.document_id;
  IF NOT FOUND OR d.status NOT IN ('pending', 'indexing') THEN
    RAISE EXCEPTION 'el documento no está en indexación' USING ERRCODE = 'MH409';
  END IF;
  NEW.project_id := d.project_id;
  NEW.allowed_roles := d.allowed_roles;
  RETURN NEW;
END $$;
CREATE TRIGGER document_chunks_inherit BEFORE INSERT ON mh.document_chunks
  FOR EACH ROW EXECUTE FUNCTION mh.document_chunks_inherit();

CREATE FUNCTION mh.project_members_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NOT mh.is_company_admin() THEN
    RAISE EXCEPTION 'solo un administrador asigna integrantes de obra' USING ERRCODE = '42501';
  END IF;
  IF TG_OP = 'INSERT' THEN
    NEW.added_by := mh.current_user_id();
    PERFORM mh.audit('add_member', 'project', NEW.project_id, jsonb_build_object('user_id', NEW.user_id));
    RETURN NEW;
  END IF;
  PERFORM mh.audit('remove_member', 'project', OLD.project_id, jsonb_build_object('user_id', OLD.user_id));
  RETURN OLD;
END $$;
CREATE TRIGGER project_members_guard BEFORE INSERT OR DELETE ON mh.project_members
  FOR EACH ROW EXECUTE FUNCTION mh.project_members_guard();

-- ---------------------------------------------------------------------
-- Búsqueda híbrida: vector (coseno) + texto (ts_rank), fusión RRF.
-- SECURITY INVOKER: corre con los permisos y las políticas de quien llama,
-- así que solo ve fragmentos de su empresa, rol y obra.
-- ---------------------------------------------------------------------
CREATE FUNCTION mh.rag_search(p_query text, p_embedding vector, p_model text,
                              p_project uuid, p_limit integer)
RETURNS TABLE (chunk_id uuid, document_id uuid, title text, ordinal integer,
               content text, score numeric)
LANGUAGE sql STABLE
SET search_path = mh, extensions, pg_catalog AS $$
  WITH cand AS (
    SELECT c.id, c.document_id, c.ordinal, c.content, c.embedding, c.tsv
    FROM mh.document_chunks c
    WHERE c.embedding_model = p_model
      AND (p_project IS NULL OR c.project_id = p_project OR c.project_id IS NULL)
  ),
  sem AS (
    SELECT id, row_number() OVER (ORDER BY embedding <=> p_embedding) AS rk
    FROM cand ORDER BY embedding <=> p_embedding LIMIT 40
  ),
  q AS (SELECT websearch_to_tsquery('spanish', p_query) AS tq),
  lex AS (
    SELECT cand.id, row_number() OVER (ORDER BY ts_rank_cd(cand.tsv, q.tq) DESC) AS rk
    FROM cand, q WHERE cand.tsv @@ q.tq
    ORDER BY ts_rank_cd(cand.tsv, q.tq) DESC LIMIT 40
  ),
  fused AS (
    SELECT id, sum(1.0 / (60 + rk)) AS score
    FROM (SELECT id, rk FROM sem UNION ALL SELECT id, rk FROM lex) u
    GROUP BY id
  )
  SELECT c.id, c.document_id, d.title, c.ordinal, c.content, round(f.score, 6)
  FROM fused f
  JOIN cand c ON c.id = f.id
  JOIN mh.documents d ON d.company_id = mh.current_company_id() AND d.id = c.document_id
  WHERE d.status = 'indexed'
  ORDER BY f.score DESC, c.id
  LIMIT least(greatest(p_limit, 1), 20)
$$;

-- Versión del índice de la empresa (para invalidar la caché de respuestas).
CREATE FUNCTION mh.rag_index_version() RETURNS text
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT count(*)::text || '-' || coalesce(sum(row_version), 0)::text
  FROM mh.documents WHERE company_id = mh.current_company_id()
$$;

-- ---------------------------------------------------------------------
-- RLS: empresa (todas) + acceso por rol y obra (restrictiva, app)
-- ---------------------------------------------------------------------
ALTER TABLE mh.project_members ENABLE ROW LEVEL SECURITY;
ALTER TABLE mh.project_members FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON mh.project_members
  USING (company_id = mh.current_company_id()) WITH CHECK (company_id = mh.current_company_id());

ALTER TABLE mh.documents ENABLE ROW LEVEL SECURITY;
ALTER TABLE mh.documents FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON mh.documents
  USING (company_id = mh.current_company_id()) WITH CHECK (company_id = mh.current_company_id());
CREATE POLICY reader_access ON mh.documents AS RESTRICTIVE TO mh_app_rw
  USING (mh.can_read_document(allowed_roles, project_id))
  WITH CHECK (mh.can_read_document(allowed_roles, project_id));

ALTER TABLE mh.document_blobs ENABLE ROW LEVEL SECURITY;
ALTER TABLE mh.document_blobs FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON mh.document_blobs
  USING (company_id = mh.current_company_id()) WITH CHECK (company_id = mh.current_company_id());

ALTER TABLE mh.document_chunks ENABLE ROW LEVEL SECURITY;
ALTER TABLE mh.document_chunks FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON mh.document_chunks
  USING (company_id = mh.current_company_id()) WITH CHECK (company_id = mh.current_company_id());
CREATE POLICY reader_access ON mh.document_chunks AS RESTRICTIVE TO mh_app_rw
  USING (mh.can_read_document(allowed_roles, project_id));

ALTER TABLE mh.assistant_queries ENABLE ROW LEVEL SECURITY;
ALTER TABLE mh.assistant_queries FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON mh.assistant_queries
  USING (company_id = mh.current_company_id()) WITH CHECK (company_id = mh.current_company_id());
CREATE POLICY own_or_admin ON mh.assistant_queries AS RESTRICTIVE TO mh_app_rw
  USING (user_id = mh.current_user_id() OR mh.is_company_admin())
  WITH CHECK (user_id = mh.current_user_id());

REVOKE ALL ON mh.project_members, mh.documents, mh.document_blobs,
              mh.document_chunks, mh.assistant_queries FROM PUBLIC;

DO $$
DECLARE bad text;
BEGIN
  SELECT string_agg(c.relname, ', ') INTO bad
  FROM pg_class c
  JOIN pg_namespace n ON n.oid = c.relnamespace
  JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'company_id' AND NOT a.attisdropped
  WHERE n.nspname = 'mh' AND c.relkind = 'r'
    AND (NOT c.relrowsecurity OR NOT c.relforcerowsecurity
         OR NOT EXISTS (SELECT 1 FROM pg_policy p WHERE p.polrelid = c.oid));
  IF bad IS NOT NULL THEN
    RAISE EXCEPTION 'Tablas sin RLS forzada: %', bad;
  END IF;
END $$;

-- ---------------------------------------------------------------------
-- Permisos
-- ---------------------------------------------------------------------
REVOKE EXECUTE ON FUNCTION mh.current_roles(), mh.can_read_document(text[], uuid),
  mh.documents_guard(), mh.documents_after_archive(), mh.document_chunks_inherit(),
  mh.project_members_guard(), mh.rag_search(text, vector, text, uuid, integer),
  mh.rag_index_version()
  FROM PUBLIC;

GRANT EXECUTE ON FUNCTION mh.current_roles(), mh.can_read_document(text[], uuid),
  mh.rag_search(text, vector, text, uuid, integer), mh.rag_index_version()
  TO mh_app_rw;
GRANT SELECT, INSERT, DELETE ON mh.project_members TO mh_app_rw;
GRANT SELECT, INSERT ON mh.documents TO mh_app_rw;
GRANT UPDATE (status, status_detail, enqueued_at) ON mh.documents TO mh_app_rw;
GRANT SELECT, INSERT ON mh.document_blobs TO mh_app_rw;
GRANT SELECT ON mh.document_chunks TO mh_app_rw;
GRANT SELECT, INSERT ON mh.assistant_queries TO mh_app_rw;

-- Worker de indexación: solo lo indispensable, siempre bajo la empresa que fija.
GRANT EXECUTE ON FUNCTION mh.current_company_id(), mh.current_user_id() TO mh_worker_rw;
GRANT SELECT (company_id, id, mime, status, sha256, storage_key) ON mh.documents TO mh_worker_rw;
GRANT UPDATE (status, status_detail, chunk_count, embedding_model, indexed_at) ON mh.documents TO mh_worker_rw;
GRANT SELECT ON mh.document_blobs TO mh_worker_rw;
GRANT SELECT, INSERT, DELETE ON mh.document_chunks TO mh_worker_rw;

COMMIT;
