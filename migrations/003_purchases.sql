-- no-transaction
-- =====================================================================
-- MH Nexus · 003_purchases.sql
-- Compras: requisición (OC en borrador) → OC aprobada por OTRA persona →
-- recepción parcial/total; salidas y devoluciones de almacén por obra;
-- facturas XML CFDI de proveedor; ejecución real de la Explosión.
--
-- Reglas de costo:
--   * Una OC ligada a obra impacta costo al RECIBIRSE.
--   * Una OC de almacén general (project_id NULL) no impacta ninguna obra;
--     el costo llega a la obra solo con una salida de almacén hacia ella.
--   * Las devoluciones restan.
-- =====================================================================

BEGIN;
SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, pg_catalog;

-- ---------------------------------------------------------------------
-- Órdenes de compra
-- ---------------------------------------------------------------------
CREATE TABLE mh.purchase_orders (
  company_id    uuid NOT NULL REFERENCES mh.companies(id),
  id            uuid NOT NULL DEFAULT gen_random_uuid(),
  folio         text CHECK (folio ~ '^P[0-9]{5,}$'),
  supplier_id   uuid NOT NULL,
  project_id    uuid,                      -- NULL = almacén general
  status        text NOT NULL DEFAULT 'draft' CHECK (status IN
                  ('draft', 'approved', 'partially_received', 'received', 'cancelled')),
  currency_id   mh.currency NOT NULL DEFAULT 'MXN',
  notes         text,
  amount_untaxed mh.money_amount NOT NULL DEFAULT 0,
  created_by    uuid,
  approved_by   uuid,
  approved_at   timestamptz,
  cancelled_at  timestamptz,
  created_at    timestamptz NOT NULL DEFAULT now(),
  row_version   bigint NOT NULL DEFAULT 1,
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, folio),
  FOREIGN KEY (company_id, supplier_id) REFERENCES mh.parties(company_id, id),
  FOREIGN KEY (company_id, project_id) REFERENCES mh.projects(company_id, id),
  CONSTRAINT po_folio_present CHECK (folio IS NOT NULL),
  -- Segregación: quien crea no aprueba.
  CONSTRAINT po_maker_checker CHECK (approved_by IS NULL OR approved_by <> created_by),
  CONSTRAINT po_approval_complete CHECK (
    status IN ('draft', 'cancelled') OR (approved_by IS NOT NULL AND approved_at IS NOT NULL))
);
CREATE INDEX po_project_idx ON mh.purchase_orders (company_id, project_id);

CREATE TABLE mh.purchase_order_lines (
  company_id        uuid NOT NULL REFERENCES mh.companies(id),
  id                uuid NOT NULL DEFAULT gen_random_uuid(),
  order_id          uuid NOT NULL,
  sequence          integer NOT NULL DEFAULT 10,
  budget_line_id    uuid,                  -- partida de Explosión que surte
  product_id        uuid,
  description       text NOT NULL CHECK (length(description) BETWEEN 1 AND 2000),
  unit              text NOT NULL,
  quantity          mh.qty NOT NULL CHECK (quantity > 0),
  unit_cost         mh.money_amount NOT NULL CHECK (unit_cost >= 0),
  quantity_received mh.qty NOT NULL DEFAULT 0,
  subtotal          numeric(38,12) GENERATED ALWAYS AS (quantity * unit_cost) STORED,
  row_version       bigint NOT NULL DEFAULT 1,
  PRIMARY KEY (company_id, id),
  FOREIGN KEY (company_id, order_id) REFERENCES mh.purchase_orders(company_id, id),
  FOREIGN KEY (company_id, budget_line_id) REFERENCES mh.project_budget_lines(company_id, id),
  FOREIGN KEY (company_id, product_id) REFERENCES mh.products(company_id, id),
  CHECK (quantity_received <= quantity)
);
CREATE INDEX pol_order_idx ON mh.purchase_order_lines (company_id, order_id, sequence);
CREATE INDEX pol_budget_idx ON mh.purchase_order_lines (company_id, budget_line_id);

-- Recepciones físicas: solo se agregan (no se editan ni borran).
CREATE TABLE mh.purchase_receipts (
  company_id   uuid NOT NULL REFERENCES mh.companies(id),
  id           uuid NOT NULL DEFAULT gen_random_uuid(),
  order_line_id uuid NOT NULL,
  quantity     mh.qty NOT NULL CHECK (quantity > 0),
  received_by  uuid,
  received_at  timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, id),
  FOREIGN KEY (company_id, order_line_id) REFERENCES mh.purchase_order_lines(company_id, id)
);
CREATE INDEX pr_line_idx ON mh.purchase_receipts (company_id, order_line_id);

-- Salidas y devoluciones de almacén/EPP hacia una obra (contrataciones-mh).
CREATE TABLE mh.stock_movements (
  company_id     uuid NOT NULL REFERENCES mh.companies(id),
  id             uuid NOT NULL DEFAULT gen_random_uuid(),
  kind           text NOT NULL CHECK (kind IN ('issue', 'return')),
  project_id     uuid NOT NULL,
  budget_line_id uuid,
  product_id     uuid,
  description    text NOT NULL,
  unit           text NOT NULL,
  quantity       mh.qty NOT NULL CHECK (quantity > 0),
  unit_cost      mh.money_amount NOT NULL CHECK (unit_cost >= 0),  -- valorizado
  amount         numeric(38,12) GENERATED ALWAYS AS (quantity * unit_cost) STORED,
  employee_ref   text,
  source_system  text NOT NULL DEFAULT 'manual' CHECK (source_system IN ('manual', 'contrataciones-mh')),
  external_ref   text,
  created_by     uuid,
  occurred_at    timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, source_system, external_ref),
  FOREIGN KEY (company_id, project_id) REFERENCES mh.projects(company_id, id),
  FOREIGN KEY (company_id, budget_line_id) REFERENCES mh.project_budget_lines(company_id, id),
  FOREIGN KEY (company_id, product_id) REFERENCES mh.products(company_id, id)
);
CREATE INDEX sm_project_idx ON mh.stock_movements (company_id, project_id);

-- Facturas CFDI de proveedor ligadas a una OC.
CREATE TABLE mh.supplier_invoices (
  company_id     uuid NOT NULL REFERENCES mh.companies(id),
  id             uuid NOT NULL DEFAULT gen_random_uuid(),
  order_id       uuid NOT NULL,
  sat_uuid       uuid NOT NULL,
  issuer_rfc     mh.rfc NOT NULL,
  receiver_rfc   mh.rfc NOT NULL,
  currency_id    text NOT NULL,
  subtotal       mh.money_amount NOT NULL,
  total          mh.money_amount NOT NULL,
  xml_sha256     bytea NOT NULL CHECK (octet_length(xml_sha256) = 32),
  xml_key        text,                       -- llave R2 (pendiente)
  match_status   text NOT NULL CHECK (match_status IN ('matched', 'mismatch')),
  match_detail   jsonb NOT NULL DEFAULT '{}',
  sat_status     text NOT NULL DEFAULT 'pending' CHECK (sat_status IN ('pending', 'vigente', 'cancelado')),
  uploaded_by    uuid,
  uploaded_at    timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, sat_uuid),
  FOREIGN KEY (company_id, order_id) REFERENCES mh.purchase_orders(company_id, id)
);

-- ---------------------------------------------------------------------
-- Triggers de OC
-- ---------------------------------------------------------------------
CREATE FUNCTION mh.purchase_orders_before_insert() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.folio IS NULL THEN
    NEW.folio := 'P' || lpad(mh.next_folio('P')::text, 5, '0');
  END IF;
  NEW.status := 'draft';
  NEW.approved_by := NULL;
  NEW.approved_at := NULL;
  NEW.amount_untaxed := 0;
  NEW.created_by := coalesce(NEW.created_by, mh.current_user_id());
  IF NOT EXISTS (SELECT 1 FROM mh.parties p
                 WHERE p.company_id = NEW.company_id AND p.id = NEW.supplier_id AND p.is_supplier) THEN
    RAISE EXCEPTION 'el tercero no es proveedor' USING ERRCODE = 'MH422';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER po_bi BEFORE INSERT ON mh.purchase_orders
  FOR EACH ROW EXECUTE FUNCTION mh.purchase_orders_before_insert();

-- Transiciones:
--   draft → approved | cancelled
--   approved → partially_received | received | cancelled (solo sin recepciones)
--   partially_received → received
-- partially_received/received las fija el trigger de recepciones.
CREATE FUNCTION mh.purchase_orders_before_update() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.folio IS DISTINCT FROM OLD.folio OR NEW.created_by IS DISTINCT FROM OLD.created_by THEN
    RAISE EXCEPTION 'folio y autor son inmutables' USING ERRCODE = 'MH422';
  END IF;
  IF NEW.status IS DISTINCT FROM OLD.status THEN
    IF NOT ((OLD.status, NEW.status) IN (
        ('draft', 'approved'), ('draft', 'cancelled'),
        ('approved', 'partially_received'), ('approved', 'received'), ('approved', 'cancelled'),
        ('partially_received', 'received'))) THEN
      RAISE EXCEPTION 'transición % → % no permitida', OLD.status, NEW.status USING ERRCODE = 'MH409';
    END IF;
    IF NEW.status = 'approved' THEN
      IF NEW.amount_untaxed <= 0 THEN
        RAISE EXCEPTION 'no se aprueba una OC sin importe' USING ERRCODE = 'MH422';
      END IF;
      NEW.approved_by := mh.current_user_id();
      NEW.approved_at := now();
      IF NEW.approved_by IS NOT DISTINCT FROM NEW.created_by THEN
        RAISE EXCEPTION 'quien crea la OC no puede aprobarla' USING ERRCODE = 'MH409';
      END IF;
    END IF;
    IF NEW.status = 'cancelled' THEN
      IF EXISTS (SELECT 1 FROM mh.purchase_order_lines l
                 WHERE l.company_id = NEW.company_id AND l.order_id = NEW.id AND l.quantity_received > 0) THEN
        RAISE EXCEPTION 'la OC ya tiene recepciones' USING ERRCODE = 'MH409';
      END IF;
      NEW.cancelled_at := now();
    END IF;
  ELSIF OLD.status <> 'draft'
        AND (NEW.supplier_id, NEW.project_id, NEW.currency_id) IS DISTINCT FROM
            (OLD.supplier_id, OLD.project_id, OLD.currency_id) THEN
    RAISE EXCEPTION 'la OC % ya no es editable', OLD.folio USING ERRCODE = 'MH409';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER po_bu BEFORE UPDATE ON mh.purchase_orders
  FOR EACH ROW EXECUTE FUNCTION mh.purchase_orders_before_update();
CREATE TRIGGER po_keys BEFORE UPDATE ON mh.purchase_orders
  FOR EACH ROW EXECUTE FUNCTION mh.forbid_key_change();
CREATE TRIGGER po_version BEFORE UPDATE ON mh.purchase_orders
  FOR EACH ROW EXECUTE FUNCTION mh.bump_row_version();

CREATE FUNCTION mh.purchase_orders_audit() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    PERFORM mh.audit('create', 'purchase_order', NEW.id,
      jsonb_build_object('folio', NEW.folio, 'supplier_id', NEW.supplier_id, 'project_id', NEW.project_id));
  ELSIF NEW.status IS DISTINCT FROM OLD.status THEN
    PERFORM mh.audit('status_change', 'purchase_order', NEW.id,
      jsonb_build_object('folio', NEW.folio, 'from', OLD.status, 'to', NEW.status));
  ELSIF NEW.amount_untaxed IS DISTINCT FROM OLD.amount_untaxed THEN
    PERFORM mh.audit('amount_change', 'purchase_order', NEW.id,
      jsonb_build_object('folio', NEW.folio, 'from', OLD.amount_untaxed::text, 'to', NEW.amount_untaxed::text));
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER po_audit AFTER INSERT OR UPDATE ON mh.purchase_orders
  FOR EACH ROW EXECUTE FUNCTION mh.purchase_orders_audit();

-- Partidas: solo editables en borrador; la partida de Explosión debe ser de
-- la misma obra que la OC (no se surte una obra con la OC de otra).
CREATE FUNCTION mh.purchase_order_lines_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE po record; r record;
BEGIN
  r := CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END;
  SELECT status, project_id INTO po FROM mh.purchase_orders
   WHERE company_id = r.company_id AND id = r.order_id FOR UPDATE;
  -- La recepción solo cambia quantity_received; lo demás exige borrador.
  IF TG_OP = 'UPDATE'
     AND (NEW.quantity, NEW.unit_cost, NEW.budget_line_id, NEW.product_id, NEW.description, NEW.unit, NEW.order_id)
         IS NOT DISTINCT FROM
         (OLD.quantity, OLD.unit_cost, OLD.budget_line_id, OLD.product_id, OLD.description, OLD.unit, OLD.order_id) THEN
    RETURN NEW;
  END IF;
  IF po.status <> 'draft' THEN
    RAISE EXCEPTION 'las partidas solo se editan en requisición (estado: %)', po.status USING ERRCODE = 'MH409';
  END IF;
  IF TG_OP <> 'DELETE' AND NEW.budget_line_id IS NOT NULL AND NOT EXISTS (
      SELECT 1 FROM mh.project_budget_lines b
      WHERE b.company_id = NEW.company_id AND b.id = NEW.budget_line_id
        AND b.project_id IS NOT DISTINCT FROM po.project_id) THEN
    RAISE EXCEPTION 'la partida de explosión no pertenece a la obra de la OC' USING ERRCODE = 'MH422';
  END IF;
  RETURN r;
END $$;
CREATE TRIGGER pol_guard BEFORE INSERT OR UPDATE OR DELETE ON mh.purchase_order_lines
  FOR EACH ROW EXECUTE FUNCTION mh.purchase_order_lines_guard();
CREATE TRIGGER pol_keys BEFORE UPDATE ON mh.purchase_order_lines
  FOR EACH ROW EXECUTE FUNCTION mh.forbid_key_change();
CREATE TRIGGER pol_version BEFORE UPDATE ON mh.purchase_order_lines
  FOR EACH ROW EXECUTE FUNCTION mh.bump_row_version();

CREATE FUNCTION mh.purchase_order_recompute() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE r record;
BEGIN
  r := CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END;
  UPDATE mh.purchase_orders o SET amount_untaxed = t.untaxed
  FROM (SELECT round(coalesce(sum(subtotal), 0), 2) AS untaxed
        FROM mh.purchase_order_lines WHERE company_id = r.company_id AND order_id = r.order_id) t
  WHERE o.company_id = r.company_id AND o.id = r.order_id AND o.amount_untaxed IS DISTINCT FROM t.untaxed;
  RETURN NULL;
END $$;
CREATE TRIGGER pol_after AFTER INSERT OR UPDATE OF quantity, unit_cost OR DELETE ON mh.purchase_order_lines
  FOR EACH ROW EXECUTE FUNCTION mh.purchase_order_recompute();

-- Recepción: valida estado y exceso, acumula y actualiza el estado de la OC.
CREATE FUNCTION mh.purchase_receipts_before_insert() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE l record; po_status text; pending numeric;
BEGIN
  SELECT * INTO l FROM mh.purchase_order_lines
   WHERE company_id = NEW.company_id AND id = NEW.order_line_id FOR UPDATE;
  SELECT status INTO po_status FROM mh.purchase_orders
   WHERE company_id = NEW.company_id AND id = l.order_id FOR UPDATE;
  IF po_status NOT IN ('approved', 'partially_received') THEN
    RAISE EXCEPTION 'solo se recibe una OC aprobada (estado: %)', po_status USING ERRCODE = 'MH409';
  END IF;
  IF NEW.quantity > l.quantity - l.quantity_received THEN
    RAISE EXCEPTION 'se intenta recibir % y solo faltan %', NEW.quantity, l.quantity - l.quantity_received
      USING ERRCODE = 'MH422';
  END IF;
  NEW.received_by := coalesce(NEW.received_by, mh.current_user_id());
  RETURN NEW;
END $$;
CREATE TRIGGER pr_bi BEFORE INSERT ON mh.purchase_receipts
  FOR EACH ROW EXECUTE FUNCTION mh.purchase_receipts_before_insert();

CREATE FUNCTION mh.purchase_receipts_after_insert() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE oid uuid; pending numeric;
BEGIN
  UPDATE mh.purchase_order_lines SET quantity_received = quantity_received + NEW.quantity
   WHERE company_id = NEW.company_id AND id = NEW.order_line_id
  RETURNING order_id INTO oid;
  SELECT coalesce(sum(quantity - quantity_received), 0) INTO pending
    FROM mh.purchase_order_lines WHERE company_id = NEW.company_id AND order_id = oid;
  UPDATE mh.purchase_orders
     SET status = CASE WHEN pending = 0 THEN 'received' ELSE 'partially_received' END
   WHERE company_id = NEW.company_id AND id = oid
     AND status <> CASE WHEN pending = 0 THEN 'received' ELSE 'partially_received' END;
  PERFORM mh.audit('receive', 'purchase_order_line', NEW.order_line_id,
    jsonb_build_object('quantity', NEW.quantity::text, 'receipt_id', NEW.id));
  RETURN NULL;
END $$;
CREATE TRIGGER pr_ai AFTER INSERT ON mh.purchase_receipts
  FOR EACH ROW EXECUTE FUNCTION mh.purchase_receipts_after_insert();

-- Movimientos de almacén: la partida (si viene) debe ser de esa obra;
-- una devolución no puede exceder lo salido de ese producto/partida.
CREATE FUNCTION mh.stock_movements_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE issued numeric;
BEGIN
  IF NEW.budget_line_id IS NOT NULL AND NOT EXISTS (
      SELECT 1 FROM mh.project_budget_lines b
      WHERE b.company_id = NEW.company_id AND b.id = NEW.budget_line_id AND b.project_id = NEW.project_id) THEN
    RAISE EXCEPTION 'la partida de explosión no pertenece a la obra' USING ERRCODE = 'MH422';
  END IF;
  IF NEW.kind = 'return' THEN
    SELECT coalesce(sum(CASE kind WHEN 'issue' THEN quantity ELSE -quantity END), 0) INTO issued
      FROM mh.stock_movements
     WHERE company_id = NEW.company_id AND project_id = NEW.project_id
       AND budget_line_id IS NOT DISTINCT FROM NEW.budget_line_id
       AND product_id IS NOT DISTINCT FROM NEW.product_id;
    IF NEW.quantity > issued THEN
      RAISE EXCEPTION 'devolución mayor a lo entregado (%)', issued USING ERRCODE = 'MH422';
    END IF;
  END IF;
  NEW.created_by := coalesce(NEW.created_by, mh.current_user_id());
  PERFORM mh.audit(NEW.kind, 'stock_movement', NEW.id, jsonb_build_object(
    'project_id', NEW.project_id, 'quantity', NEW.quantity::text, 'unit_cost', NEW.unit_cost::text));
  RETURN NEW;
END $$;
CREATE TRIGGER sm_guard BEFORE INSERT ON mh.stock_movements
  FOR EACH ROW EXECUTE FUNCTION mh.stock_movements_guard();

-- ---------------------------------------------------------------------
-- Ejecución de la Explosión de Insumos (por partida)
-- ---------------------------------------------------------------------
CREATE VIEW mh.budget_execution WITH (security_invoker = true) AS
WITH po AS (
  SELECT l.company_id, l.budget_line_id,
         sum(CASE WHEN o.status IN ('approved', 'partially_received')
                  THEN l.quantity - l.quantity_received ELSE 0 END) AS committed_qty,
         sum(CASE WHEN o.status IN ('approved', 'partially_received')
                  THEN (l.quantity - l.quantity_received) * l.unit_cost ELSE 0 END) AS committed_amt,
         sum(l.quantity_received) AS received_qty,
         sum(l.quantity_received * l.unit_cost) AS received_amt,
         max(l.unit_cost) FILTER (WHERE o.status <> 'cancelled') AS max_po_cost
  FROM mh.purchase_order_lines l
  JOIN mh.purchase_orders o ON o.company_id = l.company_id AND o.id = l.order_id
  WHERE l.budget_line_id IS NOT NULL AND o.status <> 'cancelled' AND o.project_id IS NOT NULL
  GROUP BY 1, 2
), sm AS (
  SELECT company_id, budget_line_id,
         sum(quantity) FILTER (WHERE kind = 'issue')  AS issued_qty,
         sum(amount)   FILTER (WHERE kind = 'issue')  AS issued_amt,
         sum(quantity) FILTER (WHERE kind = 'return') AS returned_qty,
         sum(amount)   FILTER (WHERE kind = 'return') AS returned_amt,
         max(unit_cost) FILTER (WHERE kind = 'issue') AS max_issue_cost
  FROM mh.stock_movements WHERE budget_line_id IS NOT NULL
  GROUP BY 1, 2
)
SELECT b.company_id, b.project_id, b.id AS budget_line_id, b.sequence, b.description, b.unit,
       b.quantity AS budget_qty, b.unit_cost AS budget_unit_cost, b.subtotal AS budget_amt,
       coalesce(po.committed_qty, 0) AS committed_qty, coalesce(po.committed_amt, 0) AS committed_amt,
       coalesce(po.received_qty, 0) AS received_qty, coalesce(po.received_amt, 0) AS received_amt,
       coalesce(sm.issued_qty, 0) AS issued_qty, coalesce(sm.issued_amt, 0) AS issued_amt,
       coalesce(sm.returned_qty, 0) AS returned_qty, coalesce(sm.returned_amt, 0) AS returned_amt,
       b.quantity - coalesce(po.committed_qty, 0) - coalesce(po.received_qty, 0)
         - coalesce(sm.issued_qty, 0) + coalesce(sm.returned_qty, 0) AS pending_qty,
       b.subtotal - coalesce(po.committed_amt, 0) - coalesce(po.received_amt, 0)
         - coalesce(sm.issued_amt, 0) + coalesce(sm.returned_amt, 0) AS pending_amt,
       (greatest(coalesce(po.max_po_cost, 0), coalesce(sm.max_issue_cost, 0)) > b.unit_cost) AS over_cost
FROM mh.project_budget_lines b
LEFT JOIN po ON po.company_id = b.company_id AND po.budget_line_id = b.id
LEFT JOIN sm ON sm.company_id = b.company_id AND sm.budget_line_id = b.id;

-- Consumos fuera de presupuesto (sin partida) por obra.
CREATE VIEW mh.unbudgeted_consumption WITH (security_invoker = true) AS
SELECT o.company_id, o.project_id, 'purchase'::text AS source, l.id AS ref_id, o.folio AS ref_folio,
       l.description, l.unit, l.quantity_received AS quantity,
       l.quantity_received * l.unit_cost AS amount
FROM mh.purchase_order_lines l
JOIN mh.purchase_orders o ON o.company_id = l.company_id AND o.id = l.order_id
WHERE l.budget_line_id IS NULL AND o.project_id IS NOT NULL AND o.status <> 'cancelled'
UNION ALL
SELECT company_id, project_id, kind, id, external_ref, description, unit,
       CASE kind WHEN 'issue' THEN quantity ELSE -quantity END,
       CASE kind WHEN 'issue' THEN amount ELSE -amount END
FROM mh.stock_movements WHERE budget_line_id IS NULL;

-- ---------------------------------------------------------------------
-- RLS, invariante y permisos
-- ---------------------------------------------------------------------
DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['purchase_orders', 'purchase_order_lines', 'purchase_receipts',
                           'stock_movements', 'supplier_invoices'] LOOP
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

GRANT SELECT, INSERT, UPDATE        ON mh.purchase_orders TO mh_app_rw;
GRANT SELECT, INSERT, UPDATE, DELETE ON mh.purchase_order_lines TO mh_app_rw;
GRANT SELECT, INSERT                ON mh.purchase_receipts, mh.stock_movements, mh.supplier_invoices TO mh_app_rw;
GRANT SELECT ON mh.budget_execution, mh.unbudgeted_consumption TO mh_app_rw;

COMMIT;
