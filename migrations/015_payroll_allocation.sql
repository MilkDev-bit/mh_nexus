-- no-transaction
-- =====================================================================
-- Reparto manual de la nómina por obra (decisión del usuario, 16-dic-2026).
-- RH reparte la percepción de cada recibo entre obras. El detalle por persona
-- solo lo ve RH; la rentabilidad lee un agregado por obra y nómina, sin
-- personas, que mantiene un trigger.
-- =====================================================================
BEGIN;
SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, pg_catalog;

CREATE TABLE mh.payroll_allocations (
  company_id    uuid NOT NULL REFERENCES mh.companies(id),
  receipt_id    uuid NOT NULL,
  project_id    uuid NOT NULL,
  amount        numeric(18,2) NOT NULL CHECK (amount > 0),
  allocated_by  uuid NOT NULL,
  allocated_at  timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, receipt_id, project_id),
  FOREIGN KEY (company_id, receipt_id) REFERENCES mh.payroll_receipts(company_id, id),
  FOREIGN KEY (company_id, project_id) REFERENCES mh.projects(company_id, id)
);
CREATE INDEX payroll_allocations_project_idx ON mh.payroll_allocations (company_id, project_id);

-- Agregado sin datos personales: costo de nómina por obra y nómina.
CREATE TABLE mh.project_payroll_costs (
  company_id  uuid NOT NULL REFERENCES mh.companies(id),
  project_id  uuid NOT NULL,
  run_id      uuid NOT NULL,
  on_date     date NOT NULL,          -- fecha de pago de la nómina
  label       text NOT NULL,          -- periodo, para la referencia
  amount      numeric(18,2) NOT NULL CHECK (amount > 0),
  PRIMARY KEY (company_id, project_id, run_id),
  FOREIGN KEY (company_id, project_id) REFERENCES mh.projects(company_id, id),
  FOREIGN KEY (company_id, run_id) REFERENCES mh.payroll_runs(company_id, id)
);

CREATE FUNCTION mh.project_payroll_refresh(p_company uuid, p_run uuid, p_project uuid) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
BEGIN
  DELETE FROM mh.project_payroll_costs
   WHERE company_id = p_company AND run_id = p_run AND project_id = p_project;
  INSERT INTO mh.project_payroll_costs (company_id, project_id, run_id, on_date, label, amount)
  SELECT p_company, p_project, p_run, r.payment_date,
         'Nómina ' || to_char(r.period_start, 'YYYY-MM-DD') || ' al ' || to_char(r.period_end, 'YYYY-MM-DD'),
         s.total
    FROM mh.payroll_runs r
    JOIN LATERAL (
      SELECT sum(a.amount) AS total
        FROM mh.payroll_allocations a
        JOIN mh.payroll_receipts pr ON pr.company_id = a.company_id AND pr.id = a.receipt_id
       WHERE a.company_id = p_company AND a.project_id = p_project
         AND pr.run_id = p_run AND pr.status = 'active'
    ) s ON s.total > 0
   WHERE r.company_id = p_company AND r.id = p_run;
END $$;

-- Antes: solo recibos vigentes; quién y cuándo los pone el servidor.
CREATE FUNCTION mh.payroll_allocations_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE st text;
BEGIN
  IF TG_OP IN ('INSERT', 'UPDATE') THEN
    SELECT status INTO st FROM mh.payroll_receipts
     WHERE company_id = NEW.company_id AND id = NEW.receipt_id FOR UPDATE;
    IF st IS DISTINCT FROM 'active' THEN
      RAISE EXCEPTION 'Solo se reparten recibos vigentes' USING ERRCODE = 'MH409';
    END IF;
    IF TG_OP = 'UPDATE' AND (NEW.receipt_id, NEW.company_id) IS DISTINCT FROM (OLD.receipt_id, OLD.company_id) THEN
      RAISE EXCEPTION 'El recibo de un reparto no cambia' USING ERRCODE = 'MH409';
    END IF;
    NEW.allocated_by := mh.current_user_id();
    NEW.allocated_at := now();
    RETURN NEW;
  END IF;
  RETURN OLD;
END $$;
CREATE TRIGGER payroll_allocations_guard BEFORE INSERT OR UPDATE OR DELETE ON mh.payroll_allocations
  FOR EACH ROW EXECUTE FUNCTION mh.payroll_allocations_guard();

-- Después: tope por recibo, agregado por obra y auditoría.
CREATE FUNCTION mh.payroll_allocations_after() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
DECLARE
  rec record;
  run uuid;
  total numeric;
BEGIN
  IF TG_OP IN ('INSERT', 'UPDATE') THEN
    SELECT r.run_id, r.perceptions INTO rec FROM mh.payroll_receipts r
     WHERE r.company_id = NEW.company_id AND r.id = NEW.receipt_id;
    SELECT coalesce(sum(amount), 0) INTO total FROM mh.payroll_allocations
     WHERE company_id = NEW.company_id AND receipt_id = NEW.receipt_id;
    IF total > rec.perceptions THEN
      RAISE EXCEPTION 'El reparto (%) pasa de las percepciones del recibo (%)', total, rec.perceptions
        USING ERRCODE = 'MH422';
    END IF;
    PERFORM mh.project_payroll_refresh(NEW.company_id, rec.run_id, NEW.project_id);
    PERFORM mh.audit('payroll.allocated', 'payroll_receipt', NEW.receipt_id,
      jsonb_build_object('project_id', NEW.project_id, 'amount', NEW.amount::text));
  END IF;
  IF TG_OP IN ('UPDATE', 'DELETE') THEN
    SELECT r.run_id INTO run FROM mh.payroll_receipts r
     WHERE r.company_id = OLD.company_id AND r.id = OLD.receipt_id;
    IF TG_OP = 'DELETE' OR OLD.project_id <> NEW.project_id THEN
      PERFORM mh.project_payroll_refresh(OLD.company_id, run, OLD.project_id);
    END IF;
    IF TG_OP = 'DELETE' THEN
      PERFORM mh.audit('payroll.unallocated', 'payroll_receipt', OLD.receipt_id,
        jsonb_build_object('project_id', OLD.project_id, 'amount', OLD.amount::text));
    END IF;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER payroll_allocations_after AFTER INSERT OR UPDATE OR DELETE ON mh.payroll_allocations
  FOR EACH ROW EXECUTE FUNCTION mh.payroll_allocations_after();

-- Un recibo cancelado sale del costo de las obras.
CREATE FUNCTION mh.payroll_receipt_cancel_allocations() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
DECLARE p uuid;
BEGIN
  IF NEW.status = 'cancelled' AND OLD.status = 'active' THEN
    FOR p IN SELECT project_id FROM mh.payroll_allocations
              WHERE company_id = NEW.company_id AND receipt_id = NEW.id LOOP
      PERFORM mh.project_payroll_refresh(NEW.company_id, NEW.run_id, p);
    END LOOP;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER payroll_receipt_cancel_allocations AFTER UPDATE OF status ON mh.payroll_receipts
  FOR EACH ROW EXECUTE FUNCTION mh.payroll_receipt_cancel_allocations();

-- La rentabilidad suma la nómina repartida como concepto 'nomina'.
CREATE OR REPLACE VIEW mh.project_cost_events WITH (security_invoker = true) AS
SELECT o.company_id, o.project_id, 'compras'::text AS bucket, r.received_at::date AS on_date,
       r.quantity * l.unit_cost AS amount, o.folio AS ref
FROM mh.purchase_receipts r
JOIN mh.purchase_order_lines l ON l.company_id = r.company_id AND l.id = r.order_line_id
JOIN mh.purchase_orders o ON o.company_id = l.company_id AND o.id = l.order_id
WHERE o.project_id IS NOT NULL AND o.status <> 'cancelled' AND o.currency_id = 'MXN'
UNION ALL
SELECT company_id, project_id, 'almacen', occurred_at::date,
       CASE kind WHEN 'issue' THEN amount ELSE -amount END, NULL
FROM mh.stock_movements
UNION ALL
SELECT company_id, project_id, category, expense_date, amount, reference
FROM mh.project_expenses WHERE cancelled_at IS NULL
UNION ALL
SELECT company_id, project_id, 'nomina', on_date, amount, label
FROM mh.project_payroll_costs;

-- ---------------------------------------------------------------------
-- RLS
-- ---------------------------------------------------------------------
DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['payroll_allocations', 'project_payroll_costs'] LOOP
    EXECUTE format('ALTER TABLE mh.%I ENABLE ROW LEVEL SECURITY', t);
    EXECUTE format('ALTER TABLE mh.%I FORCE ROW LEVEL SECURITY', t);
    EXECUTE format('CREATE POLICY tenant_isolation ON mh.%I USING (company_id = mh.current_company_id()) '
                   'WITH CHECK (company_id = mh.current_company_id())', t);
    EXECUTE format('REVOKE ALL ON mh.%I FROM PUBLIC', t);
  END LOOP;
END $$;
-- El reparto por recibo (persona) solo RH/admin.
CREATE POLICY hr_only ON mh.payroll_allocations AS RESTRICTIVE TO mh_app_rw
  USING (mh.is_hr()) WITH CHECK (mh.is_hr());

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
REVOKE EXECUTE ON FUNCTION mh.project_payroll_refresh(uuid, uuid, uuid), mh.payroll_allocations_guard(),
  mh.payroll_allocations_after(), mh.payroll_receipt_cancel_allocations()
  FROM PUBLIC;

GRANT SELECT, INSERT, DELETE ON mh.payroll_allocations TO mh_app_rw;
GRANT UPDATE (amount) ON mh.payroll_allocations TO mh_app_rw;
-- Solo lectura: lo escribe el trigger.
GRANT SELECT ON mh.project_payroll_costs TO mh_app_rw;
GRANT SELECT ON mh.project_cost_events TO mh_app_rw;

COMMIT;
