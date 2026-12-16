-- no-transaction
-- =====================================================================
-- MH Nexus · 013_payroll.sql
-- Nómina: importación de los CFDI de nómina (complemento Nómina 1.2) que
-- timbra CONTPAQi Nóminas, conciliación de totales y póliza contable.
--
-- * Los recibos (por persona) solo los ven RH y admin.
-- * Los totales por nómina (sin datos por persona) los ven también
--   Contabilidad, que genera la póliza.
-- * Un recibo importado no se edita: solo se marca cancelado con motivo.
-- * Con póliza generada, la nómina queda cerrada (no entran ni se cancelan
--   recibos).
-- =====================================================================
BEGIN;
SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, pg_catalog;

CREATE FUNCTION mh.is_hr() RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT mh.current_roles() && ARRAY['hr','admin']::text[]
$$;

-- Pólizas generadas desde nómina.
ALTER TABLE mh.journal_entries DROP CONSTRAINT journal_entries_source_check;
ALTER TABLE mh.journal_entries ADD CONSTRAINT journal_entries_source_check
  CHECK (source IN ('manual', 'bank', 'payroll'));

-- ---------------------------------------------------------------------
-- Personas en nómina (solo lo que trae el CFDI)
-- ---------------------------------------------------------------------
CREATE TABLE mh.payroll_employees (
  company_id       uuid NOT NULL REFERENCES mh.companies(id),
  id               uuid NOT NULL DEFAULT gen_random_uuid(),
  rfc              text NOT NULL CHECK (rfc ~ '^[A-ZÑ&]{4}[0-9]{6}[A-Z0-9]{3}$'),
  curp             text CHECK (curp ~ '^[A-Z]{4}[0-9]{6}[HMX][A-Z]{5}[A-Z0-9][0-9]$'),
  name             text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 254),
  employee_number  text CHECK (length(employee_number) BETWEEN 1 AND 15),
  nss              text CHECK (nss ~ '^[0-9]{1,15}$'),
  department       text CHECK (length(department) <= 100),
  position         text CHECK (length(position) <= 100),
  created_at       timestamptz NOT NULL DEFAULT now(),
  updated_at       timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, rfc)
);

-- ---------------------------------------------------------------------
-- Nóminas (una por tipo + periodo + fecha de pago)
-- ---------------------------------------------------------------------
CREATE TABLE mh.payroll_runs (
  company_id      uuid NOT NULL REFERENCES mh.companies(id),
  id              uuid NOT NULL DEFAULT gen_random_uuid(),
  payroll_type    char(1) NOT NULL CHECK (payroll_type IN ('O', 'E')),  -- ordinaria / extraordinaria
  period_start    date NOT NULL,
  period_end      date NOT NULL,
  payment_date    date NOT NULL,
  receipt_count   integer NOT NULL DEFAULT 0,
  perceptions     numeric(18,2) NOT NULL DEFAULT 0,
  other_payments  numeric(18,2) NOT NULL DEFAULT 0,
  deductions      numeric(18,2) NOT NULL DEFAULT 0,
  isr_withheld    numeric(18,2) NOT NULL DEFAULT 0,
  imss_withheld   numeric(18,2) NOT NULL DEFAULT 0,
  net             numeric(18,2) NOT NULL DEFAULT 0,
  -- Neto que reporta CONTPAQi (lista de raya / resumen), capturado a mano
  -- para cuadrar contra lo importado.
  control_net     numeric(18,2) CHECK (control_net >= 0),
  entry_id        uuid,
  created_at      timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, payroll_type, period_start, period_end, payment_date),
  UNIQUE (company_id, entry_id),
  FOREIGN KEY (company_id, entry_id) REFERENCES mh.journal_entries(company_id, id),
  CHECK (period_start <= period_end)
);

-- ---------------------------------------------------------------------
-- Recibos (un CFDI de nómina = un recibo)
-- ---------------------------------------------------------------------
CREATE TABLE mh.payroll_receipts (
  company_id      uuid NOT NULL REFERENCES mh.companies(id),
  id              uuid NOT NULL DEFAULT gen_random_uuid(),
  run_id          uuid NOT NULL,
  employee_id     uuid NOT NULL,
  sat_uuid        uuid NOT NULL,
  xml_sha256      bytea NOT NULL CHECK (octet_length(xml_sha256) = 32),
  days_paid       numeric(7,3) NOT NULL CHECK (days_paid >= 0),
  perceptions     numeric(18,2) NOT NULL CHECK (perceptions >= 0),
  other_payments  numeric(18,2) NOT NULL CHECK (other_payments >= 0),
  deductions      numeric(18,2) NOT NULL CHECK (deductions >= 0),
  isr_withheld    numeric(18,2) NOT NULL CHECK (isr_withheld >= 0),
  imss_withheld   numeric(18,2) NOT NULL CHECK (imss_withheld >= 0),
  net             numeric(18,2) NOT NULL CHECK (net >= 0),
  daily_salary    numeric(18,2),           -- SalarioDiarioIntegrado
  -- Diferencias encontradas al importar (sumas internas del XML).
  issues          text[] NOT NULL DEFAULT '{}',
  status          text NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'cancelled')),
  cancel_reason   text CHECK (length(btrim(cancel_reason)) BETWEEN 3 AND 300),
  imported_by     uuid NOT NULL,
  imported_at     timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, sat_uuid),
  FOREIGN KEY (company_id, run_id) REFERENCES mh.payroll_runs(company_id, id),
  FOREIGN KEY (company_id, employee_id) REFERENCES mh.payroll_employees(company_id, id),
  CHECK ((status = 'cancelled') = (cancel_reason IS NOT NULL)),
  CHECK (isr_withheld + imss_withheld <= deductions)
);
CREATE INDEX payroll_receipts_run_idx ON mh.payroll_receipts (company_id, run_id);

CREATE TABLE mh.payroll_receipt_lines (
  company_id  uuid NOT NULL REFERENCES mh.companies(id),
  receipt_id  uuid NOT NULL,
  line_no     integer NOT NULL CHECK (line_no BETWEEN 1 AND 300),
  kind        char(1) NOT NULL CHECK (kind IN ('P', 'D', 'O')),  -- percepción / deducción / otro pago
  sat_type    text NOT NULL CHECK (sat_type ~ '^[0-9]{3}$'),
  code        text NOT NULL CHECK (length(code) BETWEEN 1 AND 15),
  concept     text NOT NULL CHECK (length(concept) BETWEEN 1 AND 100),
  taxed       numeric(18,2) NOT NULL DEFAULT 0 CHECK (taxed >= 0),
  exempt      numeric(18,2) NOT NULL DEFAULT 0 CHECK (exempt >= 0),
  amount      numeric(18,2) NOT NULL CHECK (amount >= 0),
  PRIMARY KEY (company_id, receipt_id, line_no),
  FOREIGN KEY (company_id, receipt_id) REFERENCES mh.payroll_receipts(company_id, id),
  CHECK (kind <> 'P' OR amount = taxed + exempt)
);

-- ---------------------------------------------------------------------
-- Reglas
-- ---------------------------------------------------------------------
-- Totales de la nómina = suma de recibos vigentes.
-- SECURITY DEFINER: la app no tiene permiso de escribir los totales.
CREATE FUNCTION mh.payroll_run_refresh(p_company uuid, p_run uuid) RETURNS void
LANGUAGE sql SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  UPDATE mh.payroll_runs r SET
    receipt_count  = s.n,
    perceptions    = s.p,
    other_payments = s.o,
    deductions     = s.d,
    isr_withheld   = s.isr,
    imss_withheld  = s.imss,
    net            = s.net
  FROM (SELECT count(*)::int AS n,
               coalesce(sum(perceptions), 0) AS p, coalesce(sum(other_payments), 0) AS o,
               coalesce(sum(deductions), 0) AS d, coalesce(sum(isr_withheld), 0) AS isr,
               coalesce(sum(imss_withheld), 0) AS imss, coalesce(sum(net), 0) AS net
        FROM mh.payroll_receipts
        WHERE company_id = p_company AND run_id = p_run AND status = 'active') s
  WHERE r.company_id = p_company AND r.id = p_run
$$;

CREATE FUNCTION mh.payroll_receipts_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE closed boolean;
BEGIN
  SELECT entry_id IS NOT NULL INTO closed FROM mh.payroll_runs
   WHERE company_id = NEW.company_id AND id = NEW.run_id FOR UPDATE;
  IF closed THEN
    RAISE EXCEPTION 'La nómina ya tiene póliza: no admite cambios' USING ERRCODE = 'MH409';
  END IF;
  IF TG_OP = 'INSERT' THEN
    IF NEW.status <> 'active' THEN
      RAISE EXCEPTION 'Un recibo entra vigente' USING ERRCODE = 'MH422';
    END IF;
    NEW.imported_by := mh.current_user_id();
    NEW.imported_at := now();
    PERFORM mh.audit('payroll.receipt_imported', 'payroll_receipt', NEW.id,
      jsonb_build_object('run_id', NEW.run_id, 'sat_uuid', NEW.sat_uuid));
    RETURN NEW;
  END IF;
  -- UPDATE: solo vigente → cancelado, con motivo. Nada más cambia.
  IF OLD.status <> 'active' OR NEW.status <> 'cancelled'
     OR (NEW.company_id, NEW.id, NEW.run_id, NEW.employee_id, NEW.sat_uuid, NEW.xml_sha256,
         NEW.days_paid, NEW.perceptions, NEW.other_payments, NEW.deductions, NEW.isr_withheld,
         NEW.imss_withheld, NEW.net, NEW.daily_salary, NEW.issues, NEW.imported_by, NEW.imported_at)
        IS DISTINCT FROM
        (OLD.company_id, OLD.id, OLD.run_id, OLD.employee_id, OLD.sat_uuid, OLD.xml_sha256,
         OLD.days_paid, OLD.perceptions, OLD.other_payments, OLD.deductions, OLD.isr_withheld,
         OLD.imss_withheld, OLD.net, OLD.daily_salary, OLD.issues, OLD.imported_by, OLD.imported_at)
  THEN
    RAISE EXCEPTION 'Un recibo importado no se edita; solo se cancela con motivo' USING ERRCODE = 'MH409';
  END IF;
  PERFORM mh.audit('payroll.receipt_cancelled', 'payroll_receipt', NEW.id,
    jsonb_build_object('reason', NEW.cancel_reason));
  RETURN NEW;
END $$;
CREATE TRIGGER payroll_receipts_guard BEFORE INSERT OR UPDATE ON mh.payroll_receipts
  FOR EACH ROW EXECUTE FUNCTION mh.payroll_receipts_guard();

CREATE FUNCTION mh.payroll_receipts_totals() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
BEGIN
  PERFORM mh.payroll_run_refresh(NEW.company_id, NEW.run_id);
  RETURN NULL;
END $$;
CREATE TRIGGER payroll_receipts_totals AFTER INSERT OR UPDATE ON mh.payroll_receipts
  FOR EACH ROW EXECUTE FUNCTION mh.payroll_receipts_totals();

CREATE FUNCTION mh.payroll_lines_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP <> 'INSERT' THEN
    RAISE EXCEPTION 'Los conceptos de un recibo no se editan' USING ERRCODE = 'MH409';
  END IF;
  IF EXISTS (SELECT 1 FROM mh.payroll_receipts
             WHERE company_id = NEW.company_id AND id = NEW.receipt_id
               AND imported_at < now()) THEN
    -- Solo en la misma transacción de la importación (now() es la hora de
    -- inicio de la transacción).
    RAISE EXCEPTION 'Los conceptos solo se cargan al importar' USING ERRCODE = 'MH409';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER payroll_lines_guard BEFORE INSERT OR UPDATE OR DELETE ON mh.payroll_receipt_lines
  FOR EACH ROW EXECUTE FUNCTION mh.payroll_lines_guard();

-- Totales: solo los calcula el trigger. Póliza: se asigna una vez y debe
-- ser de nómina, de la misma empresa.
CREATE FUNCTION mh.payroll_runs_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NEW.receipt_count <> 0 OR NEW.net <> 0 OR NEW.perceptions <> 0 OR NEW.entry_id IS NOT NULL THEN
      RAISE EXCEPTION 'Una nómina nace vacía' USING ERRCODE = 'MH422';
    END IF;
    RETURN NEW;
  END IF;
  IF (NEW.company_id, NEW.id, NEW.payroll_type, NEW.period_start, NEW.period_end, NEW.payment_date)
     IS DISTINCT FROM
     (OLD.company_id, OLD.id, OLD.payroll_type, OLD.period_start, OLD.period_end, OLD.payment_date) THEN
    RAISE EXCEPTION 'El periodo de una nómina no cambia' USING ERRCODE = 'MH409';
  END IF;
  IF OLD.entry_id IS NOT NULL AND (NEW.entry_id IS DISTINCT FROM OLD.entry_id
                                   OR NEW.control_net IS DISTINCT FROM OLD.control_net) THEN
    RAISE EXCEPTION 'La nómina ya tiene póliza' USING ERRCODE = 'MH409';
  END IF;
  IF OLD.entry_id IS NULL AND NEW.entry_id IS NOT NULL THEN
    IF NOT mh.is_accounting() THEN
      RAISE EXCEPTION 'Solo Contabilidad genera la póliza de nómina' USING ERRCODE = '42501';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM mh.journal_entries e
                   WHERE e.company_id = NEW.company_id AND e.id = NEW.entry_id AND e.source = 'payroll') THEN
      RAISE EXCEPTION 'La póliza no es de nómina' USING ERRCODE = 'MH422';
    END IF;
    PERFORM mh.audit('payroll.entry_generated', 'payroll_run', NEW.id,
      jsonb_build_object('entry_id', NEW.entry_id, 'net', NEW.net));
  END IF;
  IF NEW.control_net IS DISTINCT FROM OLD.control_net AND NOT mh.is_hr() THEN
    RAISE EXCEPTION 'Solo RH captura el neto de control' USING ERRCODE = '42501';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER payroll_runs_guard BEFORE INSERT OR UPDATE ON mh.payroll_runs
  FOR EACH ROW EXECUTE FUNCTION mh.payroll_runs_guard();

-- ---------------------------------------------------------------------
-- RLS
-- ---------------------------------------------------------------------
DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['payroll_employees','payroll_runs','payroll_receipts','payroll_receipt_lines'] LOOP
    EXECUTE format('ALTER TABLE mh.%I ENABLE ROW LEVEL SECURITY', t);
    EXECUTE format('ALTER TABLE mh.%I FORCE ROW LEVEL SECURITY', t);
    EXECUTE format('CREATE POLICY tenant_isolation ON mh.%I USING (company_id = mh.current_company_id()) '
                   'WITH CHECK (company_id = mh.current_company_id())', t);
    EXECUTE format('REVOKE ALL ON mh.%I FROM PUBLIC', t);
  END LOOP;
  -- Datos por persona: solo RH/admin.
  FOREACH t IN ARRAY ARRAY['payroll_employees','payroll_receipts','payroll_receipt_lines'] LOOP
    EXECUTE format('CREATE POLICY hr_only ON mh.%I AS RESTRICTIVE TO mh_app_rw '
                   'USING (mh.is_hr()) WITH CHECK (mh.is_hr())', t);
  END LOOP;
END $$;
-- Totales por nómina: RH y Contabilidad leen y actualizan (el trigger
-- decide qué columna puede tocar cada quien); solo RH crea.
CREATE POLICY payroll_runs_read ON mh.payroll_runs AS RESTRICTIVE FOR SELECT TO mh_app_rw
  USING (mh.is_hr() OR mh.is_accounting());
CREATE POLICY payroll_runs_insert ON mh.payroll_runs AS RESTRICTIVE FOR INSERT TO mh_app_rw
  WITH CHECK (mh.is_hr());
CREATE POLICY payroll_runs_update ON mh.payroll_runs AS RESTRICTIVE FOR UPDATE TO mh_app_rw
  USING (mh.is_hr() OR mh.is_accounting()) WITH CHECK (mh.is_hr() OR mh.is_accounting());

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
REVOKE EXECUTE ON FUNCTION mh.is_hr(), mh.payroll_run_refresh(uuid, uuid), mh.payroll_receipts_guard(),
  mh.payroll_receipts_totals(), mh.payroll_lines_guard(), mh.payroll_runs_guard()
  FROM PUBLIC;
GRANT EXECUTE ON FUNCTION mh.is_hr() TO mh_app_rw;

GRANT SELECT, INSERT ON mh.payroll_employees TO mh_app_rw;
GRANT UPDATE (curp, name, employee_number, nss, department, position, updated_at) ON mh.payroll_employees TO mh_app_rw;
GRANT SELECT, INSERT ON mh.payroll_runs TO mh_app_rw;
GRANT UPDATE (control_net, entry_id) ON mh.payroll_runs TO mh_app_rw;
GRANT SELECT, INSERT ON mh.payroll_receipts TO mh_app_rw;
GRANT UPDATE (status, cancel_reason) ON mh.payroll_receipts TO mh_app_rw;
GRANT SELECT, INSERT ON mh.payroll_receipt_lines TO mh_app_rw;

COMMIT;
