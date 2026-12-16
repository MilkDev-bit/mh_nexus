-- no-transaction
-- =====================================================================
-- MH Nexus · 004_connectors.sql
-- Conectores con los otros sistemas de MH (contrataciones-mh, checador,
-- mh_soluciones, capacitaciones-mh).
--
--   * connector_keys: una llave HMAC por (razón social, sistema). El
--     secreto se guarda CIFRADO (AES-256-GCM, llave maestra fuera de la
--     base); la base nunca ve el secreto en claro.
--   * inbox_events: todo webhook verificado se guarda una sola vez,
--     idempotente por (company_id, source_system, event_id).
--   * outbox_events: eventos que MH Nexus publica (p. ej. OC aprobada);
--     el envío queda para el worker del siguiente incremento.
--
-- La razón social de un webhook la determina la LLAVE, nunca el cuerpo.
-- =====================================================================

BEGIN;
SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, pg_catalog;

CREATE DOMAIN mh.source_system AS text
  CHECK (VALUE IN ('contrataciones-mh', 'checador', 'mh_soluciones', 'capacitaciones-mh'));

-- ---------------------------------------------------------------------
-- Llaves
-- ---------------------------------------------------------------------
CREATE TABLE mh.connector_keys (
  company_id        uuid NOT NULL REFERENCES mh.companies(id),
  id                uuid NOT NULL DEFAULT gen_random_uuid(),
  key_id            text NOT NULL CHECK (key_id ~ '^ck_[A-Za-z0-9_-]{16,64}$'),
  source_system     mh.source_system NOT NULL,
  secret_nonce      bytea NOT NULL CHECK (octet_length(secret_nonce) = 12),
  secret_ciphertext bytea NOT NULL CHECK (octet_length(secret_ciphertext) BETWEEN 32 AND 256),
  created_by        uuid,
  created_at        timestamptz NOT NULL DEFAULT now(),
  revoked_at        timestamptz,
  revoked_by        uuid,
  last_used_at      timestamptz,
  PRIMARY KEY (company_id, id),
  UNIQUE (key_id)
);
-- A lo más una llave vigente por (empresa, sistema): rotar = revocar + crear.
CREATE UNIQUE INDEX connector_keys_one_active
  ON mh.connector_keys (company_id, source_system) WHERE revoked_at IS NULL;

CREATE FUNCTION mh.connector_keys_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    NEW.created_by := mh.current_user_id();
    NEW.revoked_at := NULL;
    PERFORM mh.audit('create', 'connector_key', NEW.id,
      jsonb_build_object('key_id', NEW.key_id, 'source_system', NEW.source_system));
    RETURN NEW;
  END IF;
  -- Solo se puede revocar (una vez) o marcar uso; el secreto es inmutable.
  IF (NEW.company_id, NEW.id, NEW.key_id, NEW.source_system, NEW.secret_nonce, NEW.secret_ciphertext,
      NEW.created_by, NEW.created_at)
     IS DISTINCT FROM
     (OLD.company_id, OLD.id, OLD.key_id, OLD.source_system, OLD.secret_nonce, OLD.secret_ciphertext,
      OLD.created_by, OLD.created_at) THEN
    RAISE EXCEPTION 'la llave es inmutable' USING ERRCODE = 'MH409';
  END IF;
  IF OLD.revoked_at IS NOT NULL AND NEW.revoked_at IS DISTINCT FROM OLD.revoked_at THEN
    RAISE EXCEPTION 'la llave ya está revocada' USING ERRCODE = 'MH409';
  END IF;
  IF OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL THEN
    NEW.revoked_by := mh.current_user_id();
    PERFORM mh.audit('revoke', 'connector_key', NEW.id, jsonb_build_object('key_id', NEW.key_id));
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER ck_guard BEFORE INSERT OR UPDATE ON mh.connector_keys
  FOR EACH ROW EXECUTE FUNCTION mh.connector_keys_guard();

-- Directorio de enrutamiento: key_id público → razón social. No guarda
-- secretos ni datos de negocio. La app NO tiene permisos sobre él; solo lo
-- leen/escriben funciones SECURITY DEFINER. (La columna no se llama
-- company_id a propósito: no es una tabla de inquilino, sino el índice
-- que permite fijar el inquilino ANTES de abrir la transacción con RLS.)
CREATE TABLE mh.connector_key_directory (
  key_id     text PRIMARY KEY,
  tenant_id  uuid NOT NULL REFERENCES mh.companies(id)
);
REVOKE ALL ON mh.connector_key_directory FROM PUBLIC;

CREATE FUNCTION mh.connector_key_directory_add() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
BEGIN
  -- NEW ya pasó el WITH CHECK de RLS: solo puede ser de la empresa activa.
  INSERT INTO mh.connector_key_directory (key_id, tenant_id) VALUES (NEW.key_id, NEW.company_id);
  RETURN NULL;
END $$;
CREATE TRIGGER ck_directory AFTER INSERT ON mh.connector_keys
  FOR EACH ROW EXECUTE FUNCTION mh.connector_key_directory_add();

-- Paso 1 del webhook: ¿a qué razón social pertenece este key_id? El
-- secreto se lee después, ya con esa empresa activa y bajo RLS.
CREATE FUNCTION mh.connector_key_company(p_key_id text)
RETURNS uuid
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT tenant_id FROM mh.connector_key_directory WHERE key_id = p_key_id
$$;

-- ---------------------------------------------------------------------
-- Bandeja de entrada
-- ---------------------------------------------------------------------
CREATE TABLE mh.inbox_events (
  company_id     uuid NOT NULL REFERENCES mh.companies(id),
  id             uuid NOT NULL DEFAULT gen_random_uuid(),
  key_id         uuid NOT NULL,
  source_system  mh.source_system NOT NULL,
  event_id       text NOT NULL CHECK (length(event_id) BETWEEN 1 AND 200),
  event_type     text NOT NULL CHECK (event_type ~ '^[a-z][a-z0-9_.]{2,80}$'),
  occurred_at    timestamptz,
  payload        jsonb NOT NULL,
  payload_sha256 bytea NOT NULL CHECK (octet_length(payload_sha256) = 32),
  received_at    timestamptz NOT NULL DEFAULT now(),
  status         text NOT NULL DEFAULT 'pending'
                   CHECK (status IN ('pending', 'processed', 'failed', 'ignored')),
  attempts       integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  last_error     text,
  result_ref     uuid,
  processed_at   timestamptz,
  PRIMARY KEY (company_id, id),
  -- Idempotencia: el mismo evento del mismo sistema entra una sola vez.
  UNIQUE (company_id, source_system, event_id),
  FOREIGN KEY (company_id, key_id) REFERENCES mh.connector_keys(company_id, id)
);
CREATE INDEX inbox_status_idx ON mh.inbox_events (company_id, status, received_at DESC);

CREATE FUNCTION mh.inbox_events_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  -- Lo recibido es evidencia: no cambia; solo avanza su procesamiento.
  IF (NEW.company_id, NEW.id, NEW.key_id, NEW.source_system, NEW.event_id, NEW.event_type,
      NEW.occurred_at, NEW.payload, NEW.payload_sha256, NEW.received_at)
     IS DISTINCT FROM
     (OLD.company_id, OLD.id, OLD.key_id, OLD.source_system, OLD.event_id, OLD.event_type,
      OLD.occurred_at, OLD.payload, OLD.payload_sha256, OLD.received_at) THEN
    RAISE EXCEPTION 'el evento recibido es inmutable' USING ERRCODE = 'MH409';
  END IF;
  IF OLD.status = 'processed' AND NEW.status <> 'processed' THEN
    RAISE EXCEPTION 'un evento procesado no se reprocesa' USING ERRCODE = 'MH409';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER inbox_guard BEFORE UPDATE ON mh.inbox_events
  FOR EACH ROW EXECUTE FUNCTION mh.inbox_events_guard();

-- Los movimientos que llegan por conector apuntan a su evento.
ALTER TABLE mh.stock_movements ADD CONSTRAINT stock_movements_external_ref_required
  CHECK (source_system = 'manual' OR external_ref IS NOT NULL);

-- ---------------------------------------------------------------------
-- Bandeja de salida
-- ---------------------------------------------------------------------
CREATE TABLE mh.outbox_events (
  company_id      uuid NOT NULL REFERENCES mh.companies(id),
  id              uuid NOT NULL DEFAULT gen_random_uuid(),
  topic           text NOT NULL CHECK (topic ~ '^[a-z][a-z0-9_.]{2,80}$'),
  aggregate_id    uuid NOT NULL,
  payload         jsonb NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT clock_timestamp(),
  status          text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'delivered', 'dead')),
  attempts        integer NOT NULL DEFAULT 0,
  next_attempt_at timestamptz NOT NULL DEFAULT now(),
  delivered_at    timestamptz,
  PRIMARY KEY (company_id, id)
);
CREATE INDEX outbox_pending_idx ON mh.outbox_events (next_attempt_at) WHERE status = 'pending';

-- La OC aprobada y la recepción se publican en la MISMA transacción que
-- el cambio (patrón outbox): no hay evento sin cambio ni cambio sin evento.
CREATE FUNCTION mh.purchase_orders_outbox() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.status IS DISTINCT FROM OLD.status
     AND NEW.status IN ('approved', 'partially_received', 'received', 'cancelled') THEN
    INSERT INTO mh.outbox_events (company_id, topic, aggregate_id, payload)
    VALUES (NEW.company_id, 'purchase_order.' || NEW.status, NEW.id, jsonb_build_object(
      'folio', NEW.folio, 'project_id', NEW.project_id, 'supplier_id', NEW.supplier_id,
      'amount_untaxed', NEW.amount_untaxed::text, 'currency', NEW.currency_id::text));
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER po_outbox AFTER UPDATE OF status ON mh.purchase_orders
  FOR EACH ROW EXECUTE FUNCTION mh.purchase_orders_outbox();

-- ---------------------------------------------------------------------
-- RLS
-- ---------------------------------------------------------------------
DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['connector_keys', 'inbox_events', 'outbox_events'] LOOP
    EXECUTE format('ALTER TABLE mh.%I ENABLE ROW LEVEL SECURITY', t);
    EXECUTE format('ALTER TABLE mh.%I FORCE ROW LEVEL SECURITY', t);
    EXECUTE format('CREATE POLICY tenant_isolation ON mh.%I
                      USING (company_id = mh.current_company_id())
                      WITH CHECK (company_id = mh.current_company_id())', t);
    EXECUTE format('REVOKE ALL ON mh.%I FROM PUBLIC', t);
  END LOOP;
END $$;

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

REVOKE ALL ON FUNCTION mh.connector_key_company(text), mh.connector_key_directory_add() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION mh.connector_key_company(text) TO mh_app_rw;
GRANT SELECT, INSERT ON mh.connector_keys TO mh_app_rw;
GRANT UPDATE (revoked_at, last_used_at) ON mh.connector_keys TO mh_app_rw;
GRANT SELECT, INSERT ON mh.inbox_events TO mh_app_rw;
GRANT UPDATE (status, attempts, last_error, result_ref, processed_at) ON mh.inbox_events TO mh_app_rw;
GRANT SELECT, INSERT ON mh.outbox_events TO mh_app_rw;

COMMIT;
