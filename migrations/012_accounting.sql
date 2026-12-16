-- no-transaction
-- =====================================================================
-- MH Nexus · 012_accounting.sql
-- Contabilidad (catálogo con código agrupador SAT, periodos, pólizas en
-- partida doble) y bancos (estados de cuenta y conciliación).
-- Rol nuevo: 'accounting' (Contabilidad).
-- =====================================================================
BEGIN;
SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, pg_catalog;

-- ---------------------------------------------------------------------
-- Rol de Contabilidad
-- ---------------------------------------------------------------------
ALTER TABLE mh.user_company_roles DROP CONSTRAINT user_company_roles_role_check;
ALTER TABLE mh.user_company_roles ADD CONSTRAINT user_company_roles_role_check CHECK (role IN
  ('operations','hr','sales','billing','purchasing','payments','accounting','admin'));
ALTER TABLE mh.documents DROP CONSTRAINT documents_allowed_roles_check;
ALTER TABLE mh.documents ADD CONSTRAINT documents_allowed_roles_check CHECK (
  cardinality(allowed_roles) >= 1 AND allowed_roles <@ ARRAY[
  'operations','hr','sales','billing','purchasing','payments','accounting','admin']::text[]);

-- ¿El usuario actual es de Contabilidad o admin en la empresa activa?
CREATE FUNCTION mh.is_accounting() RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT mh.current_roles() && ARRAY['accounting','admin']::text[]
$$;

-- Importes contables: centavos, nunca negativos por renglón.
CREATE DOMAIN mh.ledger_amount AS numeric(18,2) CHECK (VALUE >= 0 AND VALUE < 1e15);

-- ---------------------------------------------------------------------
-- Catálogo de cuentas
-- ---------------------------------------------------------------------
CREATE TABLE mh.accounts (
  company_id  uuid NOT NULL REFERENCES mh.companies(id),
  id          uuid NOT NULL DEFAULT gen_random_uuid(),
  code        text NOT NULL CHECK (code ~ '^[0-9]{3}(-[0-9]{2,4}){0,3}$'),
  name        text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 150),
  -- D = deudora (activo, costos, gastos); A = acreedora (pasivo, capital, ingresos).
  nature      char(1) NOT NULL CHECK (nature IN ('D', 'A')),
  -- Código agrupador del SAT (Anexo 24), p. ej. 102.01. Obligatorio en las de detalle.
  sat_code    text CHECK (sat_code ~ '^[0-9]{3}(\.[0-9]{2})?$'),
  parent_id   uuid,
  postable    boolean NOT NULL DEFAULT true,
  active      boolean NOT NULL DEFAULT true,
  created_at  timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, code),
  FOREIGN KEY (company_id, parent_id) REFERENCES mh.accounts(company_id, id),
  CHECK (NOT postable OR sat_code IS NOT NULL)
);

-- ---------------------------------------------------------------------
-- Periodos (mensuales). Sin fila = abierto.
-- ---------------------------------------------------------------------
CREATE TABLE mh.fiscal_periods (
  company_id  uuid NOT NULL REFERENCES mh.companies(id),
  year        integer NOT NULL CHECK (year BETWEEN 2000 AND 2100),
  month       integer NOT NULL CHECK (month BETWEEN 1 AND 12),
  status      text NOT NULL CHECK (status IN ('open', 'closed')),
  changed_by  uuid,
  changed_at  timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, year, month)
);

CREATE FUNCTION mh.period_is_open(p_date date) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT coalesce((
    SELECT status = 'open' FROM mh.fiscal_periods
    WHERE company_id = mh.current_company_id()
      AND year = extract(year FROM p_date)::int AND month = extract(month FROM p_date)::int), true)
$$;

-- ---------------------------------------------------------------------
-- Pólizas
-- ---------------------------------------------------------------------
CREATE TABLE mh.journal_entries (
  company_id   uuid NOT NULL REFERENCES mh.companies(id),
  id           uuid NOT NULL DEFAULT gen_random_uuid(),
  kind         text NOT NULL CHECK (kind IN ('ingreso', 'egreso', 'diario')),
  folio        bigint,           -- se asigna al contabilizar, por tipo
  entry_date   date NOT NULL,
  concept      text NOT NULL CHECK (length(btrim(concept)) BETWEEN 1 AND 300),
  status       text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'posted')),
  source       text NOT NULL DEFAULT 'manual' CHECK (source IN ('manual', 'bank')),
  reversal_of  uuid,
  reversed_by  uuid,
  created_by   uuid NOT NULL,
  created_at   timestamptz NOT NULL DEFAULT now(),
  posted_by    uuid,
  posted_at    timestamptz,
  row_version  bigint NOT NULL DEFAULT 1,
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, kind, folio),
  UNIQUE (company_id, reversal_of),
  FOREIGN KEY (company_id, reversal_of) REFERENCES mh.journal_entries(company_id, id),
  FOREIGN KEY (company_id, reversed_by) REFERENCES mh.journal_entries(company_id, id),
  CHECK ((status = 'posted') = (folio IS NOT NULL AND posted_at IS NOT NULL))
);
CREATE INDEX journal_entries_date_idx ON mh.journal_entries (company_id, entry_date);

CREATE TABLE mh.journal_lines (
  company_id  uuid NOT NULL REFERENCES mh.companies(id),
  entry_id    uuid NOT NULL,
  line_no     integer NOT NULL CHECK (line_no BETWEEN 1 AND 500),
  account_id  uuid NOT NULL,
  debit       mh.ledger_amount NOT NULL DEFAULT 0,
  credit      mh.ledger_amount NOT NULL DEFAULT 0,
  description text CHECK (length(description) <= 300),
  project_id  uuid,
  PRIMARY KEY (company_id, entry_id, line_no),
  FOREIGN KEY (company_id, entry_id) REFERENCES mh.journal_entries(company_id, id) ON DELETE CASCADE,
  FOREIGN KEY (company_id, account_id) REFERENCES mh.accounts(company_id, id),
  FOREIGN KEY (company_id, project_id) REFERENCES mh.projects(company_id, id),
  CHECK ((debit = 0) <> (credit = 0))
);
CREATE INDEX journal_lines_account_idx ON mh.journal_lines (company_id, account_id);

-- Renglones: solo en borradores; cuenta de detalle y activa.
CREATE FUNCTION mh.journal_lines_guard() RETURNS trigger
LANGUAGE plpgsql SET search_path = mh, pg_catalog AS $$
DECLARE st text; r record;
BEGIN
  SELECT status INTO st FROM mh.journal_entries
   WHERE company_id = coalesce(NEW.company_id, OLD.company_id)
     AND id = coalesce(NEW.entry_id, OLD.entry_id);
  -- El borrado en cascada de un borrador también pasa por aquí.
  IF st IS DISTINCT FROM 'draft' AND st IS NOT NULL THEN
    RAISE EXCEPTION 'la póliza ya está contabilizada: no se modifica' USING ERRCODE = 'MH409';
  END IF;
  IF TG_OP = 'DELETE' THEN
    RETURN OLD;
  END IF;
  SELECT postable, active INTO r FROM mh.accounts
   WHERE company_id = NEW.company_id AND id = NEW.account_id;
  IF NOT r.postable OR NOT r.active THEN
    RAISE EXCEPTION 'la cuenta no es de detalle o está inactiva' USING ERRCODE = 'MH422';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER journal_lines_guard BEFORE INSERT OR UPDATE OR DELETE ON mh.journal_lines
  FOR EACH ROW EXECUTE FUNCTION mh.journal_lines_guard();

-- Pólizas: contabilizar exige cuadre y periodo abierto; contabilizada = inmutable
-- (solo se anota quién la revirtió).
CREATE FUNCTION mh.journal_entries_guard() RETURNS trigger
LANGUAGE plpgsql SET search_path = mh, pg_catalog AS $$
DECLARE d numeric; c numeric; n int;
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NEW.status <> 'draft' THEN
      RAISE EXCEPTION 'una póliza nace en borrador' USING ERRCODE = 'MH422';
    END IF;
    IF NOT mh.period_is_open(NEW.entry_date) THEN
      RAISE EXCEPTION 'el periodo % está cerrado', to_char(NEW.entry_date, 'YYYY-MM') USING ERRCODE = 'MH409';
    END IF;
    NEW.created_by := mh.current_user_id();
    NEW.created_at := now();
    NEW.folio := NULL; NEW.posted_by := NULL; NEW.posted_at := NULL; NEW.reversed_by := NULL;
    RETURN NEW;
  END IF;
  IF TG_OP = 'DELETE' THEN
    IF OLD.status <> 'draft' THEN
      RAISE EXCEPTION 'una póliza contabilizada no se borra: se revierte' USING ERRCODE = 'MH409';
    END IF;
    RETURN OLD;
  END IF;
  -- UPDATE
  IF OLD.status = 'posted' THEN
    IF OLD.reversed_by IS NULL AND NEW.reversed_by IS NOT NULL
       AND (NEW.company_id, NEW.id, NEW.kind, NEW.folio, NEW.entry_date, NEW.concept, NEW.status,
            NEW.source, NEW.reversal_of, NEW.created_by, NEW.created_at, NEW.posted_by, NEW.posted_at)
           IS NOT DISTINCT FROM
           (OLD.company_id, OLD.id, OLD.kind, OLD.folio, OLD.entry_date, OLD.concept, OLD.status,
            OLD.source, OLD.reversal_of, OLD.created_by, OLD.created_at, OLD.posted_by, OLD.posted_at)
       AND EXISTS (SELECT 1 FROM mh.journal_entries r
                   WHERE r.company_id = OLD.company_id AND r.id = NEW.reversed_by
                     AND r.reversal_of = OLD.id AND r.status = 'posted') THEN
      PERFORM mh.audit('journal_entry.reversed', 'journal_entry', OLD.id,
                       jsonb_build_object('reversal', NEW.reversed_by));
      NEW.row_version := OLD.row_version + 1;
      RETURN NEW;
    END IF;
    RAISE EXCEPTION 'la póliza ya está contabilizada: no se modifica' USING ERRCODE = 'MH409';
  END IF;
  IF NEW.created_by <> OLD.created_by OR NEW.reversed_by IS NOT NULL OR NEW.source <> OLD.source
     OR NEW.reversal_of IS DISTINCT FROM OLD.reversal_of THEN
    RAISE EXCEPTION 'campo no modificable' USING ERRCODE = '42501';
  END IF;
  IF NOT mh.period_is_open(NEW.entry_date) THEN
    RAISE EXCEPTION 'el periodo % está cerrado', to_char(NEW.entry_date, 'YYYY-MM') USING ERRCODE = 'MH409';
  END IF;
  IF NEW.status = 'posted' THEN
    SELECT coalesce(sum(debit), 0), coalesce(sum(credit), 0), count(*) INTO d, c, n
      FROM mh.journal_lines WHERE company_id = NEW.company_id AND entry_id = NEW.id;
    IF n < 2 THEN
      RAISE EXCEPTION 'la póliza necesita al menos dos renglones' USING ERRCODE = 'MH422';
    END IF;
    IF d <> c OR d = 0 THEN
      RAISE EXCEPTION 'la póliza no cuadra: cargos % y abonos %', d, c USING ERRCODE = 'MH422';
    END IF;
    NEW.folio := mh.next_folio('POL' || upper(left(NEW.kind, 1)));  -- POLI, POLE, POLD
    NEW.posted_by := mh.current_user_id();
    NEW.posted_at := now();
    PERFORM mh.audit('journal_entry.posted', 'journal_entry', NEW.id,
                     jsonb_build_object('kind', NEW.kind, 'folio', NEW.folio, 'total', d));
  ELSE
    NEW.folio := NULL; NEW.posted_by := NULL; NEW.posted_at := NULL;
  END IF;
  NEW.row_version := OLD.row_version + 1;
  RETURN NEW;
END $$;
CREATE TRIGGER journal_entries_guard BEFORE INSERT OR UPDATE OR DELETE ON mh.journal_entries
  FOR EACH ROW EXECUTE FUNCTION mh.journal_entries_guard();

-- Cuentas: código, naturaleza y código agrupador no cambian si ya hay movimientos.
CREATE FUNCTION mh.accounts_guard() RETURNS trigger
LANGUAGE plpgsql SET search_path = mh, pg_catalog AS $$
BEGIN
  IF (NEW.code, NEW.nature, NEW.sat_code, NEW.postable) IS DISTINCT FROM
     (OLD.code, OLD.nature, OLD.sat_code, OLD.postable)
     AND EXISTS (SELECT 1 FROM mh.journal_lines l
                 WHERE l.company_id = OLD.company_id AND l.account_id = OLD.id) THEN
    RAISE EXCEPTION 'la cuenta ya tiene movimientos: solo se cambia el nombre o se desactiva'
      USING ERRCODE = 'MH409';
  END IF;
  IF NEW.company_id <> OLD.company_id OR NEW.id <> OLD.id THEN
    RAISE EXCEPTION 'campo no modificable' USING ERRCODE = '42501';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER accounts_guard BEFORE UPDATE ON mh.accounts
  FOR EACH ROW EXECUTE FUNCTION mh.accounts_guard();

CREATE FUNCTION mh.fiscal_periods_audit() RETURNS trigger
LANGUAGE plpgsql SET search_path = mh, pg_catalog AS $$
BEGIN
  -- Reabrir un periodo cerrado: solo admin.
  IF TG_OP = 'UPDATE' AND OLD.status = 'closed' AND NEW.status = 'open' AND NOT mh.is_company_admin() THEN
    RAISE EXCEPTION 'solo un admin reabre un periodo' USING ERRCODE = '42501';
  END IF;
  NEW.changed_by := mh.current_user_id();
  NEW.changed_at := now();
  PERFORM mh.audit('fiscal_period.' || NEW.status, 'fiscal_period', NULL,
                   jsonb_build_object('year', NEW.year, 'month', NEW.month));
  RETURN NEW;
END $$;
CREATE TRIGGER fiscal_periods_audit BEFORE INSERT OR UPDATE ON mh.fiscal_periods
  FOR EACH ROW EXECUTE FUNCTION mh.fiscal_periods_audit();

-- ---------------------------------------------------------------------
-- Bancos
-- ---------------------------------------------------------------------
CREATE TABLE mh.bank_accounts (
  company_id        uuid NOT NULL REFERENCES mh.companies(id),
  id                uuid NOT NULL DEFAULT gen_random_uuid(),
  name              text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 100),
  bank_name         text NOT NULL CHECK (length(btrim(bank_name)) BETWEEN 1 AND 100),
  -- Solo los últimos 4 dígitos: la cuenta completa no se guarda.
  account_last4     text NOT NULL CHECK (account_last4 ~ '^[0-9]{4}$'),
  currency_id       mh.currency NOT NULL DEFAULT 'MXN' CHECK (currency_id = 'MXN'),
  ledger_account_id uuid NOT NULL,
  active            boolean NOT NULL DEFAULT true,
  created_at        timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, ledger_account_id),
  FOREIGN KEY (company_id, ledger_account_id) REFERENCES mh.accounts(company_id, id)
);

CREATE TABLE mh.bank_statement_lines (
  company_id      uuid NOT NULL REFERENCES mh.companies(id),
  id              uuid NOT NULL DEFAULT gen_random_uuid(),
  bank_account_id uuid NOT NULL,
  line_date       date NOT NULL,
  description     text NOT NULL CHECK (length(description) <= 300),
  reference       text CHECK (length(reference) <= 100),
  -- + depósito/abono al banco; − retiro/cargo.
  amount          numeric(18,2) NOT NULL CHECK (amount <> 0 AND abs(amount) < 1e15),
  balance         numeric(18,2),
  import_id       uuid NOT NULL,
  -- Huella (fecha, importe, referencia, descripción, ocurrencia): reimportar no duplica.
  fingerprint     bytea NOT NULL CHECK (length(fingerprint) = 32),
  status          text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'matched', 'ignored')),
  matched_entry_id uuid,
  matched_line_no integer,
  ignore_reason   text CHECK (length(ignore_reason) <= 200),
  resolved_by     uuid,
  resolved_at     timestamptz,
  imported_by     uuid NOT NULL,
  imported_at     timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, bank_account_id, fingerprint),
  FOREIGN KEY (company_id, bank_account_id) REFERENCES mh.bank_accounts(company_id, id),
  FOREIGN KEY (company_id, matched_entry_id, matched_line_no)
    REFERENCES mh.journal_lines(company_id, entry_id, line_no),
  CHECK ((status = 'matched') = (matched_entry_id IS NOT NULL AND matched_line_no IS NOT NULL)),
  CHECK ((status = 'ignored') = (ignore_reason IS NOT NULL))
);
-- Un renglón contable se concilia con un solo movimiento del banco.
CREATE UNIQUE INDEX bank_lines_one_match
  ON mh.bank_statement_lines (company_id, matched_entry_id, matched_line_no)
  WHERE matched_entry_id IS NOT NULL;
CREATE INDEX bank_lines_pending_idx ON mh.bank_statement_lines (company_id, bank_account_id, status, line_date);

-- Conciliar: el renglón debe estar en una póliza contabilizada, en la cuenta
-- contable del banco y por el mismo importe con el signo correcto.
CREATE FUNCTION mh.bank_lines_guard() RETURNS trigger
LANGUAGE plpgsql SET search_path = mh, pg_catalog AS $$
DECLARE l record; ledger uuid;
BEGIN
  IF TG_OP = 'INSERT' THEN
    NEW.status := 'pending'; NEW.matched_entry_id := NULL; NEW.matched_line_no := NULL;
    NEW.ignore_reason := NULL; NEW.resolved_by := NULL; NEW.resolved_at := NULL;
    NEW.imported_by := mh.current_user_id(); NEW.imported_at := now();
    RETURN NEW;
  END IF;
  IF (NEW.company_id, NEW.id, NEW.bank_account_id, NEW.line_date, NEW.description, NEW.reference,
      NEW.amount, NEW.balance, NEW.import_id, NEW.fingerprint, NEW.imported_by, NEW.imported_at)
     IS DISTINCT FROM
     (OLD.company_id, OLD.id, OLD.bank_account_id, OLD.line_date, OLD.description, OLD.reference,
      OLD.amount, OLD.balance, OLD.import_id, OLD.fingerprint, OLD.imported_by, OLD.imported_at) THEN
    RAISE EXCEPTION 'el movimiento del banco no se modifica' USING ERRCODE = '42501';
  END IF;
  IF NEW.status = 'matched' AND OLD.status <> 'matched' THEN
    SELECT ledger_account_id INTO ledger FROM mh.bank_accounts
     WHERE company_id = NEW.company_id AND id = NEW.bank_account_id;
    SELECT jl.account_id, jl.debit - jl.credit AS signed, je.status INTO l
      FROM mh.journal_lines jl
      JOIN mh.journal_entries je ON je.company_id = jl.company_id AND je.id = jl.entry_id
     WHERE jl.company_id = NEW.company_id AND jl.entry_id = NEW.matched_entry_id
       AND jl.line_no = NEW.matched_line_no;
    IF l.status IS DISTINCT FROM 'posted' THEN
      RAISE EXCEPTION 'solo se concilia contra pólizas contabilizadas' USING ERRCODE = 'MH422';
    END IF;
    IF l.account_id <> ledger THEN
      RAISE EXCEPTION 'el renglón no es de la cuenta contable de este banco' USING ERRCODE = 'MH422';
    END IF;
    IF l.signed <> NEW.amount THEN
      RAISE EXCEPTION 'el importe no coincide (banco %, póliza %)', NEW.amount, l.signed USING ERRCODE = 'MH422';
    END IF;
  END IF;
  IF NEW.status <> OLD.status THEN
    NEW.resolved_by := CASE WHEN NEW.status = 'pending' THEN NULL ELSE mh.current_user_id() END;
    NEW.resolved_at := CASE WHEN NEW.status = 'pending' THEN NULL ELSE now() END;
    PERFORM mh.audit('bank_line.' || NEW.status, 'bank_statement_line', NEW.id,
      jsonb_build_object('entry_id', NEW.matched_entry_id, 'line_no', NEW.matched_line_no,
                         'previous', OLD.status));
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER bank_lines_guard BEFORE INSERT OR UPDATE ON mh.bank_statement_lines
  FOR EACH ROW EXECUTE FUNCTION mh.bank_lines_guard();

-- ---------------------------------------------------------------------
-- Reportes
-- ---------------------------------------------------------------------
-- Balanza de comprobación del mes (solo pólizas contabilizadas). Los saldos
-- se expresan según la naturaleza de la cuenta.
CREATE FUNCTION mh.trial_balance(p_year int, p_month int)
RETURNS TABLE (account_id uuid, code text, name text, nature char(1), sat_code text,
               opening numeric, debits numeric, credits numeric, closing numeric)
LANGUAGE sql STABLE SECURITY INVOKER
SET search_path = mh, pg_catalog AS $$
  WITH bounds AS (
    SELECT make_date(p_year, p_month, 1) AS d0,
           (make_date(p_year, p_month, 1) + interval '1 month')::date AS d1
  ), mv AS (
    SELECT jl.account_id,
           sum(CASE WHEN je.entry_date < b.d0 THEN jl.debit - jl.credit ELSE 0 END) AS before_net,
           sum(CASE WHEN je.entry_date >= b.d0 THEN jl.debit ELSE 0 END) AS debits,
           sum(CASE WHEN je.entry_date >= b.d0 THEN jl.credit ELSE 0 END) AS credits
    FROM mh.journal_lines jl
    JOIN mh.journal_entries je ON je.company_id = jl.company_id AND je.id = jl.entry_id
    CROSS JOIN bounds b
    WHERE je.status = 'posted' AND je.entry_date < b.d1
    GROUP BY jl.account_id
  )
  SELECT a.id, a.code, a.name, a.nature, a.sat_code,
         CASE a.nature WHEN 'D' THEN mv.before_net ELSE -mv.before_net END,
         mv.debits, mv.credits,
         CASE a.nature WHEN 'D' THEN mv.before_net + mv.debits - mv.credits
                       ELSE -mv.before_net - mv.debits + mv.credits END
  FROM mv JOIN mh.accounts a ON a.company_id = mh.current_company_id() AND a.id = mv.account_id
  ORDER BY a.code
$$;

-- ---------------------------------------------------------------------
-- RLS: empresa + solo Contabilidad/admin
-- ---------------------------------------------------------------------
DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['accounts','fiscal_periods','journal_entries','journal_lines',
                           'bank_accounts','bank_statement_lines'] LOOP
    EXECUTE format('ALTER TABLE mh.%I ENABLE ROW LEVEL SECURITY', t);
    EXECUTE format('ALTER TABLE mh.%I FORCE ROW LEVEL SECURITY', t);
    EXECUTE format('CREATE POLICY tenant_isolation ON mh.%I USING (company_id = mh.current_company_id()) '
                   'WITH CHECK (company_id = mh.current_company_id())', t);
    EXECUTE format('CREATE POLICY accounting_only ON mh.%I AS RESTRICTIVE TO mh_app_rw '
                   'USING (mh.is_accounting()) WITH CHECK (mh.is_accounting())', t);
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

-- ---------------------------------------------------------------------
-- Permisos
-- ---------------------------------------------------------------------
REVOKE EXECUTE ON FUNCTION mh.is_accounting(), mh.period_is_open(date), mh.journal_lines_guard(),
  mh.journal_entries_guard(), mh.accounts_guard(), mh.fiscal_periods_audit(), mh.bank_lines_guard(),
  mh.trial_balance(int, int)
  FROM PUBLIC;
GRANT EXECUTE ON FUNCTION mh.is_accounting(), mh.period_is_open(date), mh.trial_balance(int, int)
  TO mh_app_rw;
GRANT USAGE ON DOMAIN mh.ledger_amount TO mh_app_rw;

GRANT SELECT, INSERT ON mh.accounts TO mh_app_rw;
GRANT UPDATE (name, active, sat_code, postable, code, nature, parent_id) ON mh.accounts TO mh_app_rw;
GRANT SELECT, INSERT ON mh.fiscal_periods TO mh_app_rw;
GRANT UPDATE (status) ON mh.fiscal_periods TO mh_app_rw;
GRANT SELECT, INSERT, DELETE ON mh.journal_entries TO mh_app_rw;
GRANT UPDATE (kind, entry_date, concept, status, reversed_by) ON mh.journal_entries TO mh_app_rw;
GRANT SELECT, INSERT, DELETE ON mh.journal_lines TO mh_app_rw;
GRANT SELECT, INSERT ON mh.bank_accounts TO mh_app_rw;
GRANT UPDATE (name, active) ON mh.bank_accounts TO mh_app_rw;
GRANT SELECT, INSERT ON mh.bank_statement_lines TO mh_app_rw;
GRANT UPDATE (status, matched_entry_id, matched_line_no, ignore_reason) ON mh.bank_statement_lines TO mh_app_rw;

COMMIT;
