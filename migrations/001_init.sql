-- no-transaction
-- (sqlx: el archivo maneja su propio BEGIN/COMMIT para poder usar SET LOCAL ROLE)
-- =====================================================================
-- MH Nexus · 001_init.sql
-- Núcleo multi-razón social con aislamiento hermético por company_id.
--
-- Reglas que este archivo garantiza (y que las pruebas verifican):
--   1. Toda tabla operativa lleva company_id NOT NULL y PK compuesta
--      (company_id, id). Las relaciones usan FK compuestas, así que una
--      fila de la empresa A nunca puede apuntar a una fila de la empresa B.
--   2. Toda tabla operativa tiene ENABLE + FORCE ROW LEVEL SECURITY y una
--      política ligada a current_setting('app.current_company_id').
--      Sin contexto, el resultado es vacío y la escritura falla (falla
--      cerrada).
--   3. Las tablas pertenecen a mh_owner (NOLOGIN). La aplicación entra con
--      un rol de login miembro de mh_app_rw, que no es dueño, no es
--      superusuario y no tiene BYPASSRLS.
--   4. Excepciones documentadas (identidad global, sin company_id):
--      users y sessions. Tienen RLS por usuario y solo se resuelven a
--      través de funciones SECURITY DEFINER acotadas.
--
-- El contexto se fija por transacción desde Rust:
--   SELECT set_config('app.current_company_id', $1, true),
--          set_config('app.current_user_id',    $2, true);
-- (equivalente a SET LOCAL; desaparece al terminar la transacción).
-- =====================================================================

BEGIN;

-- ---------------------------------------------------------------------
-- Roles. Son globales al clúster, por eso se crean de forma idempotente.
-- Las contraseñas de los roles de login NUNCA viven en migraciones: el
-- despliegue crea su propio rol de login con `IN ROLE mh_app_rw`.
-- ---------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'mh_owner') THEN
    CREATE ROLE mh_owner NOLOGIN NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB;
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'mh_app_rw') THEN
    CREATE ROLE mh_app_rw NOLOGIN NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB;
  END IF;
EXCEPTION WHEN duplicate_object OR unique_violation THEN
  -- Otra migración concurrente (p. ej. pruebas en paralelo) ya lo creó.
  NULL;
END $$;

-- El usuario que corre la migración necesita poder asignar objetos a mh_owner.
GRANT mh_owner TO CURRENT_USER;

CREATE SCHEMA IF NOT EXISTS mh AUTHORIZATION mh_owner;
REVOKE ALL ON SCHEMA mh FROM PUBLIC;
GRANT USAGE ON SCHEMA mh TO mh_app_rw;

-- Todo lo que sigue se crea como mh_owner y dentro del esquema mh.
SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, pg_catalog;

-- ---------------------------------------------------------------------
-- Funciones de contexto (fallan cerradas: sin valor devuelven NULL y
-- `company_id = NULL` nunca es verdadero).
-- ---------------------------------------------------------------------
CREATE FUNCTION mh.current_company_id() RETURNS uuid
LANGUAGE sql STABLE PARALLEL SAFE AS $$
  SELECT nullif(current_setting('app.current_company_id', true), '')::uuid
$$;

CREATE FUNCTION mh.current_user_id() RETURNS uuid
LANGUAGE sql STABLE PARALLEL SAFE AS $$
  SELECT nullif(current_setting('app.current_user_id', true), '')::uuid
$$;

-- Dinero, cantidades, tasas y tipos de cambio: NUMERIC, nunca float.
CREATE DOMAIN mh.money_amount AS numeric(20,6) CHECK (VALUE > -1e14 AND VALUE < 1e14);
CREATE DOMAIN mh.qty         AS numeric(20,6) CHECK (VALUE >= 0 AND VALUE < 1e14);
CREATE DOMAIN mh.fx_rate     AS numeric(18,8) CHECK (VALUE > 0);
CREATE DOMAIN mh.rfc AS text
  CHECK (VALUE ~ '^[A-ZÑ&]{3,4}[0-9]{6}[A-Z0-9]{3}$');
CREATE DOMAIN mh.cp  AS text CHECK (VALUE ~ '^[0-9]{5}$');
CREATE DOMAIN mh.hex_color AS text CHECK (VALUE ~ '^#[0-9A-Fa-f]{6}$');
CREATE DOMAIN mh.currency AS text CHECK (VALUE IN ('MXN', 'USD'));

-- =====================================================================
-- IDENTIDAD GLOBAL (excepción documentada: no lleva company_id)
-- =====================================================================
CREATE TABLE mh.users (
  id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  email         text NOT NULL,
  display_name  text NOT NULL,
  mfa_enrolled  boolean NOT NULL DEFAULT false,
  active        boolean NOT NULL DEFAULT true,
  created_at    timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT users_email_lower CHECK (email = lower(email))
);
CREATE UNIQUE INDEX users_email_key ON mh.users (email);

-- Tokens opacos: solo se guarda SHA-256. Revocables y con expiración.
CREATE TABLE mh.sessions (
  token_hash  bytea PRIMARY KEY CHECK (octet_length(token_hash) = 32),
  user_id     uuid NOT NULL REFERENCES mh.users(id),
  created_at  timestamptz NOT NULL DEFAULT now(),
  expires_at  timestamptz NOT NULL,
  revoked_at  timestamptz,
  mfa_at      timestamptz,
  CHECK (expires_at > created_at)
);
CREATE INDEX sessions_user_idx ON mh.sessions (user_id);

-- RLS por usuario. NO se fuerza para el dueño, de modo que las funciones
-- SECURITY DEFINER de abajo (dueño = mh_owner) puedan resolver un token
-- antes de conocer al usuario. La app nunca ve sesiones ajenas.
ALTER TABLE mh.users    ENABLE ROW LEVEL SECURITY;
ALTER TABLE mh.sessions ENABLE ROW LEVEL SECURITY;
CREATE POLICY users_self ON mh.users
  FOR SELECT USING (id = mh.current_user_id());
CREATE POLICY sessions_self ON mh.sessions
  FOR SELECT USING (user_id = mh.current_user_id());

-- Resuelve un token (ya hasheado) a usuario activo. Devuelve NULL si el
-- token no existe, expiró, fue revocado o el usuario está inactivo.
CREATE FUNCTION mh.resolve_session(p_token_hash bytea)
RETURNS uuid
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT s.user_id
  FROM mh.sessions s JOIN mh.users u ON u.id = s.user_id
  WHERE s.token_hash = p_token_hash
    AND s.revoked_at IS NULL
    AND s.expires_at > now()
    AND u.active
$$;

CREATE FUNCTION mh.revoke_session(p_token_hash bytea)
RETURNS boolean
LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  WITH r AS (
    UPDATE mh.sessions SET revoked_at = now()
    WHERE token_hash = p_token_hash AND revoked_at IS NULL
    RETURNING 1)
  SELECT EXISTS (SELECT 1 FROM r)
$$;

-- =====================================================================
-- RAZONES SOCIALES
-- =====================================================================
CREATE TABLE mh.companies (
  id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  -- company_id = id, para que la regla "toda tabla lleva company_id"
  -- se cumpla también aquí y las políticas sean uniformes.
  company_id         uuid GENERATED ALWAYS AS (id) STORED NOT NULL,
  person_kind        text NOT NULL CHECK (person_kind IN ('moral', 'fisica')),
  legal_name         text NOT NULL,
  rfc                mh.rfc NOT NULL UNIQUE,
  tax_regime         text NOT NULL CHECK (tax_regime ~ '^[0-9]{3}$'),  -- c_RegimenFiscal
  postal_code        mh.cp NOT NULL,
  imss_employer_reg  text,
  pac_organization   text UNIQUE,
  -- Parámetros de la plantilla PDF web.external_layout_bubble
  logo_url           text,
  primary_color      mh.hex_color NOT NULL DEFAULT '#0F766E',
  secondary_color    mh.hex_color NOT NULL DEFAULT '#334155',
  badge_color        mh.hex_color NOT NULL DEFAULT '#14B8A6',
  report_header      text,
  report_footer      text,
  created_at         timestamptz NOT NULL DEFAULT now(),
  row_version        bigint NOT NULL DEFAULT 1,
  CHECK ((person_kind = 'moral'  AND length(rfc) = 12)
      OR (person_kind = 'fisica' AND length(rfc) = 13))
);

-- =====================================================================
-- MEMBRESÍAS Y PERMISOS POR EMPRESA
-- =====================================================================
CREATE TABLE mh.user_company_roles (
  company_id   uuid NOT NULL REFERENCES mh.companies(id),
  id           uuid NOT NULL DEFAULT gen_random_uuid(),
  user_id      uuid NOT NULL REFERENCES mh.users(id),
  role         text NOT NULL CHECK (role IN
                 ('operations','hr','sales','billing','purchasing','payments','admin')),
  permissions  text[] NOT NULL DEFAULT '{}' CHECK (permissions <@ ARRAY[
                 'CAN_VIEW_PROFITABILITY','CAN_VIEW_GROUP_CONSOLIDATION',
                 'CAN_MANAGE_CSD','CAN_AUTHORIZE_PAYMENTS']::text[]),
  granted_at   timestamptz NOT NULL DEFAULT now(),
  revoked_at   timestamptz,
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, user_id, role)
);
CREATE INDEX ucr_user_idx ON mh.user_company_roles (user_id) WHERE revoked_at IS NULL;

-- =====================================================================
-- SERIES Y FOLIOS ATÓMICOS POR EMPRESA
-- =====================================================================
CREATE TABLE mh.company_sequences (
  company_id  uuid NOT NULL REFERENCES mh.companies(id),
  series      text NOT NULL CHECK (series ~ '^[A-Z0-9]{1,10}$'),
  next_value  bigint NOT NULL DEFAULT 1 CHECK (next_value > 0),
  PRIMARY KEY (company_id, series)
);

-- Toma el siguiente folio de la empresa ACTIVA. Al ser SECURITY INVOKER,
-- la RLS impide pedir folios de otra empresa.
CREATE FUNCTION mh.next_folio(p_series text) RETURNS bigint
LANGUAGE plpgsql VOLATILE AS $$
DECLARE v bigint;
BEGIN
  IF mh.current_company_id() IS NULL THEN
    RAISE EXCEPTION 'sin razón social activa' USING ERRCODE = '42501';
  END IF;
  INSERT INTO mh.company_sequences (company_id, series)
  VALUES (mh.current_company_id(), p_series)
  ON CONFLICT (company_id, series) DO NOTHING;
  UPDATE mh.company_sequences
     SET next_value = next_value + 1
   WHERE company_id = mh.current_company_id() AND series = p_series
  RETURNING next_value - 1 INTO v;
  RETURN v;
END $$;

-- =====================================================================
-- BITÁCORA DE AUDITORÍA INMUTABLE
-- =====================================================================
CREATE TABLE mh.audit_log (
  company_id  uuid NOT NULL REFERENCES mh.companies(id),
  id          bigint GENERATED ALWAYS AS IDENTITY,
  at          timestamptz NOT NULL DEFAULT clock_timestamp(),
  actor_id    uuid,
  action      text NOT NULL,
  entity      text NOT NULL,
  entity_id   uuid,
  data        jsonb NOT NULL DEFAULT '{}',
  PRIMARY KEY (company_id, id)
);

CREATE FUNCTION mh.audit_log_immutable() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  RAISE EXCEPTION 'audit_log es inmutable' USING ERRCODE = '42501';
END $$;
CREATE TRIGGER audit_log_no_update BEFORE UPDATE OR DELETE ON mh.audit_log
  FOR EACH ROW EXECUTE FUNCTION mh.audit_log_immutable();
CREATE TRIGGER audit_log_no_truncate BEFORE TRUNCATE ON mh.audit_log
  FOR EACH STATEMENT EXECUTE FUNCTION mh.audit_log_immutable();

-- =====================================================================
-- CLIENTES / PROVEEDORES Y CATÁLOGO
-- =====================================================================
CREATE TABLE mh.parties (
  company_id   uuid NOT NULL REFERENCES mh.companies(id),
  id           uuid NOT NULL DEFAULT gen_random_uuid(),
  is_customer  boolean NOT NULL DEFAULT false,
  is_supplier  boolean NOT NULL DEFAULT false,
  legal_name   text NOT NULL,
  rfc          mh.rfc,
  tax_regime   text CHECK (tax_regime ~ '^[0-9]{3}$'),
  postal_code  mh.cp,
  odoo_ref     text,
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, odoo_ref),
  CHECK (is_customer OR is_supplier)
);

CREATE TABLE mh.products (
  company_id  uuid NOT NULL REFERENCES mh.companies(id),
  id          uuid NOT NULL DEFAULT gen_random_uuid(),
  sku         text,
  name        text NOT NULL,
  unit        text NOT NULL,
  sat_product_key text CHECK (sat_product_key ~ '^[0-9]{8}$'),
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, sku)
);

-- =====================================================================
-- COTIZACIONES / ÓRDENES DE VENTA
-- =====================================================================
CREATE TABLE mh.sales_orders (
  company_id            uuid NOT NULL REFERENCES mh.companies(id),
  id                    uuid NOT NULL DEFAULT gen_random_uuid(),
  folio                 text NOT NULL CHECK (folio ~ '^S[0-9]{5,}$'),  -- S00xxx
  customer_id           uuid NOT NULL,
  status                text NOT NULL DEFAULT 'quotation' CHECK (status IN
                          ('quotation','quotation_sent','sale_order','cancelled')),
  nombre_proyecto_obra  text NOT NULL,
  folio_oc_cliente      text,
  oc_cliente_file_key   text,   -- llave R2 relativa a /{company_id}/
  currency_id           mh.currency NOT NULL DEFAULT 'MXN',
  amount_untaxed        mh.money_amount NOT NULL DEFAULT 0 CHECK (amount_untaxed >= 0),
  created_at            timestamptz NOT NULL DEFAULT now(),
  row_version           bigint NOT NULL DEFAULT 1,
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, folio),
  FOREIGN KEY (company_id, customer_id) REFERENCES mh.parties(company_id, id),
  CHECK (oc_cliente_file_key IS NULL OR oc_cliente_file_key !~ '(^/|\.\.)')
);

-- =====================================================================
-- PROYECTOS / OBRAS (sincronizados con Matrix · mh_soluciones)
-- =====================================================================
CREATE TABLE mh.projects (
  company_id        uuid NOT NULL REFERENCES mh.companies(id),
  id                uuid NOT NULL DEFAULT gen_random_uuid(),
  external_obra_id  text,             -- id de la obra en mh_soluciones
  external_revision bigint NOT NULL DEFAULT 0 CHECK (external_revision >= 0),
  name              text NOT NULL,
  stage             text NOT NULL DEFAULT 'mh' CHECK (stage IN
                      ('mh','wm_activas','terminadas_mh','terminadas_walmart','cancelados')),
  status            text NOT NULL DEFAULT 'active' CHECK (status IN ('draft','active','closed','cancelled')),
  sales_order_id    uuid,
  contract_amount   mh.money_amount NOT NULL DEFAULT 0 CHECK (contract_amount >= 0),
  currency_id       mh.currency NOT NULL DEFAULT 'MXN',
  fx_rate           mh.fx_rate NOT NULL DEFAULT 1,
  fx_date           date,
  fx_source         text,
  created_at        timestamptz NOT NULL DEFAULT now(),
  row_version       bigint NOT NULL DEFAULT 1,
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, external_obra_id),
  -- La OV/cotización debe ser de la MISMA razón social.
  FOREIGN KEY (company_id, sales_order_id) REFERENCES mh.sales_orders(company_id, id),
  -- Regla: todo proyecto activo está ligado a una Cotización/OV.
  CHECK (status <> 'active' OR sales_order_id IS NOT NULL),
  -- Tipo de cambio: MXN siempre 1; USD requiere fecha y fuente.
  CHECK ((currency_id = 'MXN' AND fx_rate = 1)
      OR (currency_id = 'USD' AND fx_date IS NOT NULL AND fx_source IS NOT NULL))
);
CREATE INDEX projects_so_idx ON mh.projects (company_id, sales_order_id);

-- =====================================================================
-- EXPLOSIÓN DE INSUMOS (esquema Odoo Studio conservado)
-- =====================================================================
CREATE TABLE mh.project_budget_lines (
  company_id   uuid NOT NULL REFERENCES mh.companies(id),
  id           uuid NOT NULL DEFAULT gen_random_uuid(),
  project_id   uuid NOT NULL,
  sequence     integer NOT NULL DEFAULT 10,
  product_id   uuid,
  description  text NOT NULL,
  unit         text NOT NULL,
  quantity     mh.qty NOT NULL,
  unit_cost    mh.money_amount NOT NULL CHECK (unit_cost >= 0),
  subtotal     numeric(38,12) GENERATED ALWAYS AS (quantity * unit_cost) STORED,
  row_version  bigint NOT NULL DEFAULT 1,
  PRIMARY KEY (company_id, id),
  FOREIGN KEY (company_id, project_id) REFERENCES mh.projects(company_id, id),
  FOREIGN KEY (company_id, product_id) REFERENCES mh.products(company_id, id)
);
CREATE INDEX pbl_project_idx ON mh.project_budget_lines (company_id, project_id, sequence);

-- =====================================================================
-- RLS: se aplica a TODA tabla de mh que tenga company_id. El bloque
-- recorre el catálogo para que ninguna tabla nueva quede sin política.
-- =====================================================================
DO $$
DECLARE t record;
BEGIN
  FOR t IN
    SELECT c.relname
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'company_id' AND NOT a.attisdropped
    WHERE n.nspname = 'mh' AND c.relkind = 'r'
  LOOP
    EXECUTE format('ALTER TABLE mh.%I ENABLE ROW LEVEL SECURITY', t.relname);
    EXECUTE format('ALTER TABLE mh.%I FORCE ROW LEVEL SECURITY', t.relname);
    IF t.relname NOT IN ('companies', 'user_company_roles') THEN
      EXECUTE format(
        'CREATE POLICY tenant_isolation ON mh.%I
           USING (company_id = mh.current_company_id())
           WITH CHECK (company_id = mh.current_company_id())', t.relname);
    END IF;
  END LOOP;
END $$;

-- companies: se ve la activa y aquellas donde el usuario tiene membresía
-- vigente (para el selector). Solo se escribe la activa.
CREATE POLICY company_read ON mh.companies FOR SELECT
  USING (company_id = mh.current_company_id()
      OR company_id IN (SELECT r.company_id FROM mh.user_company_roles r
                        WHERE r.user_id = mh.current_user_id() AND r.revoked_at IS NULL));
CREATE POLICY company_write ON mh.companies FOR UPDATE
  USING (company_id = mh.current_company_id())
  WITH CHECK (company_id = mh.current_company_id());

-- user_company_roles: la empresa activa ve sus membresías; además cada
-- usuario ve SUS propias membresías (necesario para CompanyContext y el
-- selector). Nunca ve las de otros usuarios en otras empresas.
CREATE POLICY ucr_read ON mh.user_company_roles FOR SELECT
  USING (company_id = mh.current_company_id() OR user_id = mh.current_user_id());
CREATE POLICY ucr_insert ON mh.user_company_roles FOR INSERT
  WITH CHECK (company_id = mh.current_company_id());
CREATE POLICY ucr_update ON mh.user_company_roles FOR UPDATE
  USING (company_id = mh.current_company_id())
  WITH CHECK (company_id = mh.current_company_id());

-- Invariante verificada al migrar: ninguna tabla de mh con company_id
-- queda sin RLS forzada o sin política.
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

-- =====================================================================
-- PERMISOS DEL ROL DE APLICACIÓN (mínimo privilegio)
-- =====================================================================
REVOKE ALL ON ALL TABLES    IN SCHEMA mh FROM PUBLIC;
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA mh FROM PUBLIC;

GRANT EXECUTE ON FUNCTION mh.current_company_id(), mh.current_user_id(),
                          mh.resolve_session(bytea), mh.revoke_session(bytea),
                          mh.next_folio(text)
  TO mh_app_rw;

GRANT SELECT                 ON mh.users, mh.sessions TO mh_app_rw;
GRANT SELECT, UPDATE         ON mh.companies TO mh_app_rw;
GRANT SELECT, INSERT, UPDATE ON mh.user_company_roles, mh.company_sequences,
                                mh.parties, mh.products, mh.sales_orders,
                                mh.projects, mh.project_budget_lines TO mh_app_rw;
GRANT DELETE                 ON mh.project_budget_lines TO mh_app_rw;
GRANT SELECT, INSERT         ON mh.audit_log TO mh_app_rw;
-- Sin TRUNCATE, sin DELETE en registros contables/fiscales, sin DDL.

COMMIT;
