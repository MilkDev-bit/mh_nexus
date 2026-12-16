-- no-transaction
-- =====================================================================
-- MH Nexus · 014_odoo.sql
-- Migrador histórico de Odoo (paquete "mh-odoo-v1").
--
-- Flujo: subir paquete → área de preparación (odoo_batches/odoo_records)
-- con enlaces a obra propuestos → el admin revisa y corrige → confirmar.
-- Al confirmar se crean clientes/proveedores, órdenes de venta, obras y su
-- Explosión de Insumos en las tablas vivas, y las facturas y gastos
-- históricos en tablas de archivo (sin volver a timbrar, conservando el
-- UUID del SAT). Idempotente por `odoo_ref`.
--
-- Facturas y gastos históricos NO alimentan la rentabilidad: la regla del
-- negocio es que ahí solo cuenta lo capturado en Nexus.
-- =====================================================================
BEGIN;
SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, pg_catalog;

-- Referencias de origen en tablas vivas.
ALTER TABLE mh.sales_orders ADD COLUMN odoo_ref text CHECK (length(odoo_ref) <= 64);
ALTER TABLE mh.sales_orders ADD CONSTRAINT sales_orders_odoo_ref_key UNIQUE (company_id, odoo_ref);
ALTER TABLE mh.projects ADD COLUMN odoo_ref text CHECK (length(odoo_ref) <= 64);
ALTER TABLE mh.projects ADD CONSTRAINT projects_odoo_ref_key UNIQUE (company_id, odoo_ref);

-- ---------------------------------------------------------------------
-- Área de preparación (solo admin)
-- ---------------------------------------------------------------------
CREATE TABLE mh.odoo_batches (
  company_id     uuid NOT NULL REFERENCES mh.companies(id),
  id             uuid NOT NULL DEFAULT gen_random_uuid(),
  status         text NOT NULL DEFAULT 'staged' CHECK (status IN ('staged', 'committed', 'discarded')),
  package_sha256 bytea NOT NULL CHECK (octet_length(package_sha256) = 32),
  exported_at    timestamptz,
  counts         jsonb NOT NULL DEFAULT '{}',
  result         jsonb,
  created_by     uuid NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  committed_by   uuid,
  committed_at   timestamptz,
  PRIMARY KEY (company_id, id),
  CHECK ((status = 'committed') = (committed_at IS NOT NULL))
);
-- El mismo paquete no se prepara dos veces mientras esté vigente.
CREATE UNIQUE INDEX odoo_batches_package_idx ON mh.odoo_batches (company_id, package_sha256)
  WHERE status <> 'discarded';

CREATE TABLE mh.odoo_records (
  company_id          uuid NOT NULL REFERENCES mh.companies(id),
  batch_id            uuid NOT NULL,
  model               text NOT NULL CHECK (model IN
                        ('partner', 'project', 'sale_order', 'invoice', 'expense')),
  odoo_id             bigint NOT NULL CHECK (odoo_id > 0),
  label               text NOT NULL CHECK (length(label) <= 300),
  payload             jsonb NOT NULL,
  problems            text[] NOT NULL DEFAULT '{}',
  -- Enlace a obra: a una obra del mismo paquete (por su id de Odoo) o a
  -- una obra que ya existe en Nexus. Nunca ambas.
  link_project_odoo_id bigint,
  link_project_id     uuid,
  link_method         text CHECK (link_method IN
                        ('campo_proyecto', 'folio_orden', 'nombre_exacto', 'nombre_parecido', 'manual')),
  link_confidence     text CHECK (link_confidence IN ('alta', 'media', 'baja')),
  outcome             text CHECK (outcome IN ('created', 'existing', 'skipped')),
  target_id           uuid,
  PRIMARY KEY (company_id, batch_id, model, odoo_id),
  FOREIGN KEY (company_id, batch_id) REFERENCES mh.odoo_batches(company_id, id),
  FOREIGN KEY (company_id, link_project_id) REFERENCES mh.projects(company_id, id),
  CHECK (link_project_odoo_id IS NULL OR link_project_id IS NULL),
  CHECK ((link_project_odoo_id IS NULL AND link_project_id IS NULL) = (link_method IS NULL))
);

-- ---------------------------------------------------------------------
-- Archivo histórico (solo lectura una vez importado)
-- ---------------------------------------------------------------------
CREATE TABLE mh.historical_invoices (
  company_id      uuid NOT NULL REFERENCES mh.companies(id),
  id              uuid NOT NULL DEFAULT gen_random_uuid(),
  odoo_ref        text NOT NULL CHECK (length(odoo_ref) <= 64),
  direction       text NOT NULL CHECK (direction IN ('issued', 'received')),
  move_type       text NOT NULL CHECK (move_type IN ('out_invoice', 'out_refund', 'in_invoice', 'in_refund')),
  name            text NOT NULL CHECK (length(name) BETWEEN 1 AND 100),
  state           text NOT NULL CHECK (state IN ('posted', 'cancel')),
  cfdi_uuid       uuid,
  cfdi_usage      text CHECK (cfdi_usage ~ '^[A-Z][0-9]{2}$|^CP01$|^CN01$|^S01$'),
  partner_id      uuid NOT NULL,
  sales_order_id  uuid,
  project_id      uuid,
  invoice_date    date NOT NULL,
  currency_id     mh.currency NOT NULL,
  amount_untaxed  numeric(18,2) NOT NULL CHECK (amount_untaxed >= 0),
  amount_tax      numeric(18,2) NOT NULL CHECK (amount_tax >= 0),
  amount_total    numeric(18,2) NOT NULL CHECK (amount_total >= 0),
  amount_residual numeric(18,2) NOT NULL CHECK (amount_residual >= 0 AND amount_residual <= amount_total),
  payment_state   text NOT NULL CHECK (payment_state IN
                    ('not_paid', 'in_payment', 'paid', 'partial', 'reversed', 'invoicing_legacy')),
  batch_id        uuid NOT NULL,
  imported_at     timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, odoo_ref),
  UNIQUE (company_id, direction, cfdi_uuid),
  FOREIGN KEY (company_id, partner_id) REFERENCES mh.parties(company_id, id),
  FOREIGN KEY (company_id, sales_order_id) REFERENCES mh.sales_orders(company_id, id),
  FOREIGN KEY (company_id, project_id) REFERENCES mh.projects(company_id, id),
  FOREIGN KEY (company_id, batch_id) REFERENCES mh.odoo_batches(company_id, id),
  CHECK ((direction = 'issued') = (move_type IN ('out_invoice', 'out_refund')))
);

CREATE TABLE mh.historical_expenses (
  company_id    uuid NOT NULL REFERENCES mh.companies(id),
  id            uuid NOT NULL DEFAULT gen_random_uuid(),
  odoo_ref      text NOT NULL CHECK (length(odoo_ref) <= 64),
  description   text NOT NULL CHECK (length(description) BETWEEN 1 AND 500),
  employee_name text CHECK (length(employee_name) <= 200),
  expense_date  date NOT NULL,
  currency_id   mh.currency NOT NULL,
  amount_total  numeric(18,2) NOT NULL CHECK (amount_total >= 0),
  state         text NOT NULL CHECK (length(state) <= 30),
  project_id    uuid,
  batch_id      uuid NOT NULL,
  imported_at   timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, odoo_ref),
  FOREIGN KEY (company_id, project_id) REFERENCES mh.projects(company_id, id),
  FOREIGN KEY (company_id, batch_id) REFERENCES mh.odoo_batches(company_id, id)
);

-- Lo histórico no se edita; solo se corrige el enlace a obra (auditado).
CREATE FUNCTION mh.historical_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF (to_jsonb(NEW) - 'project_id') IS DISTINCT FROM (to_jsonb(OLD) - 'project_id') THEN
    RAISE EXCEPTION 'Un registro histórico de Odoo no se edita' USING ERRCODE = 'MH409';
  END IF;
  IF NEW.project_id IS DISTINCT FROM OLD.project_id THEN
    PERFORM mh.audit('odoo.relink', TG_TABLE_NAME, NEW.id,
      jsonb_build_object('from', OLD.project_id, 'to', NEW.project_id));
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER historical_invoices_guard BEFORE UPDATE ON mh.historical_invoices
  FOR EACH ROW EXECUTE FUNCTION mh.historical_guard();
CREATE TRIGGER historical_expenses_guard BEFORE UPDATE ON mh.historical_expenses
  FOR EACH ROW EXECUTE FUNCTION mh.historical_guard();

-- Un lote confirmado ya no cambia (ni sus enlaces).
CREATE FUNCTION mh.odoo_records_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE st text;
BEGIN
  SELECT status INTO st FROM mh.odoo_batches WHERE company_id = NEW.company_id AND id = NEW.batch_id;
  IF st <> 'staged' AND TG_OP = 'INSERT' THEN
    RAISE EXCEPTION 'El lote ya no admite cambios' USING ERRCODE = 'MH409';
  END IF;
  IF TG_OP = 'UPDATE' THEN
    IF (NEW.payload, NEW.model, NEW.odoo_id, NEW.batch_id) IS DISTINCT FROM
       (OLD.payload, OLD.model, OLD.odoo_id, OLD.batch_id) THEN
      RAISE EXCEPTION 'El contenido del paquete no se edita' USING ERRCODE = 'MH409';
    END IF;
    IF st <> 'staged' AND (NEW.link_project_odoo_id, NEW.link_project_id)
                          IS DISTINCT FROM (OLD.link_project_odoo_id, OLD.link_project_id) THEN
      RAISE EXCEPTION 'El lote ya se confirmó: corrige el enlace en el registro histórico' USING ERRCODE = 'MH409';
    END IF;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER odoo_records_guard BEFORE INSERT OR UPDATE ON mh.odoo_records
  FOR EACH ROW EXECUTE FUNCTION mh.odoo_records_guard();

CREATE FUNCTION mh.odoo_batches_audit() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    PERFORM mh.audit('odoo.batch_staged', 'odoo_batch', NEW.id, NEW.counts);
  ELSIF NEW.status IS DISTINCT FROM OLD.status THEN
    IF OLD.status <> 'staged' THEN
      RAISE EXCEPTION 'El lote ya está %', OLD.status USING ERRCODE = 'MH409';
    END IF;
    PERFORM mh.audit('odoo.batch_' || NEW.status, 'odoo_batch', NEW.id, coalesce(NEW.result, '{}'));
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER odoo_batches_audit BEFORE INSERT OR UPDATE ON mh.odoo_batches
  FOR EACH ROW EXECUTE FUNCTION mh.odoo_batches_audit();

-- ---------------------------------------------------------------------
-- RLS
-- ---------------------------------------------------------------------
DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['odoo_batches','odoo_records','historical_invoices','historical_expenses'] LOOP
    EXECUTE format('ALTER TABLE mh.%I ENABLE ROW LEVEL SECURITY', t);
    EXECUTE format('ALTER TABLE mh.%I FORCE ROW LEVEL SECURITY', t);
    EXECUTE format('CREATE POLICY tenant_isolation ON mh.%I USING (company_id = mh.current_company_id()) '
                   'WITH CHECK (company_id = mh.current_company_id())', t);
    EXECUTE format('REVOKE ALL ON mh.%I FROM PUBLIC', t);
  END LOOP;
  FOREACH t IN ARRAY ARRAY['odoo_batches','odoo_records'] LOOP
    EXECUTE format('CREATE POLICY admin_only ON mh.%I AS RESTRICTIVE TO mh_app_rw '
                   'USING (mh.is_company_admin()) WITH CHECK (mh.is_company_admin())', t);
  END LOOP;
  -- Histórico: lo consultan admin, Contabilidad y Facturación; solo admin escribe.
  FOREACH t IN ARRAY ARRAY['historical_invoices','historical_expenses'] LOOP
    EXECUTE format('CREATE POLICY history_read ON mh.%I AS RESTRICTIVE FOR SELECT TO mh_app_rw '
                   'USING (mh.current_roles() && ARRAY[''admin'',''accounting'',''billing'']::text[])', t);
    EXECUTE format('CREATE POLICY history_insert ON mh.%I AS RESTRICTIVE FOR INSERT TO mh_app_rw '
                   'WITH CHECK (mh.is_company_admin())', t);
    EXECUTE format('CREATE POLICY history_update ON mh.%I AS RESTRICTIVE FOR UPDATE TO mh_app_rw '
                   'USING (mh.is_company_admin()) WITH CHECK (mh.is_company_admin())', t);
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

-- ---------------------------------------------------------------------
-- Permisos
-- ---------------------------------------------------------------------
REVOKE EXECUTE ON FUNCTION mh.historical_guard(), mh.odoo_records_guard(), mh.odoo_batches_audit()
  FROM PUBLIC;

GRANT SELECT, INSERT ON mh.odoo_batches TO mh_app_rw;
GRANT UPDATE (status, result, committed_by, committed_at) ON mh.odoo_batches TO mh_app_rw;
GRANT SELECT, INSERT ON mh.odoo_records TO mh_app_rw;
GRANT UPDATE (problems, link_project_odoo_id, link_project_id, link_method, link_confidence, outcome, target_id)
  ON mh.odoo_records TO mh_app_rw;
GRANT SELECT, INSERT ON mh.historical_invoices, mh.historical_expenses TO mh_app_rw;
GRANT UPDATE (project_id) ON mh.historical_invoices, mh.historical_expenses TO mh_app_rw;

COMMIT;
