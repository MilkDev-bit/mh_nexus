-- no-transaction
-- =====================================================================
-- MH Nexus · 006_profitability.sql
-- Rentabilidad por Obra.
--
-- Regla de MH: el costo de una obra se forma SOLO con lo registrado en
-- Nexus:
--   * compras ligadas a la obra, al RECIBIRSE (costo real);
--   * salidas netas de almacén general hacia la obra (salidas − devoluciones);
--   * gastos de obra capturados en Nexus (mano de obra, subcontratos,
--     renta de equipo, fletes, viáticos, otros).
-- Lo comprometido (OC aprobadas aún no recibidas) se muestra aparte como
-- costo proyectado; no es costo real.
--
-- Moneda: el contrato se convierte a MXN con el tipo de cambio de la obra.
-- Por ahora solo se suman costos en MXN; una OC en otra moneda se EXCLUYE
-- y se reporta (no se inventa un tipo de cambio).
-- =====================================================================

BEGIN;
SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, pg_catalog;

-- ---------------------------------------------------------------------
-- Gastos de obra
-- ---------------------------------------------------------------------
CREATE TABLE mh.project_expenses (
  company_id    uuid NOT NULL REFERENCES mh.companies(id),
  id            uuid NOT NULL DEFAULT gen_random_uuid(),
  project_id    uuid NOT NULL,
  category      text NOT NULL CHECK (category IN
                  ('mano_de_obra', 'subcontrato', 'renta_equipo', 'fletes', 'viaticos', 'otros')),
  description   text NOT NULL CHECK (length(btrim(description)) BETWEEN 1 AND 500),
  supplier_id   uuid,
  reference     text CHECK (length(reference) <= 100),   -- folio de factura, recibo, etc.
  expense_date  date NOT NULL,
  amount        mh.money_amount NOT NULL CHECK (amount > 0),
  currency_id   mh.currency NOT NULL DEFAULT 'MXN' CHECK (currency_id = 'MXN'),
  created_by    uuid,
  created_at    timestamptz NOT NULL DEFAULT now(),
  cancelled_at  timestamptz,
  cancelled_by  uuid,
  cancel_reason text,
  row_version   bigint NOT NULL DEFAULT 1,
  PRIMARY KEY (company_id, id),
  FOREIGN KEY (company_id, project_id) REFERENCES mh.projects(company_id, id),
  FOREIGN KEY (company_id, supplier_id) REFERENCES mh.parties(company_id, id),
  CHECK (expense_date BETWEEN DATE '2000-01-01' AND DATE '2100-01-01'),
  CHECK ((cancelled_at IS NULL) = (cancel_reason IS NULL))
);
CREATE INDEX pe_project_idx ON mh.project_expenses (company_id, project_id);

-- Un gasto no se edita: se cancela con motivo (y se captura de nuevo).
CREATE FUNCTION mh.project_expenses_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    NEW.created_by := mh.current_user_id();
    NEW.cancelled_at := NULL; NEW.cancelled_by := NULL; NEW.cancel_reason := NULL;
    PERFORM mh.audit('create', 'project_expense', NEW.id, jsonb_build_object(
      'project_id', NEW.project_id, 'category', NEW.category, 'amount', NEW.amount::text,
      'expense_date', NEW.expense_date));
    RETURN NEW;
  END IF;
  IF OLD.cancelled_at IS NOT NULL THEN
    RAISE EXCEPTION 'el gasto ya está cancelado' USING ERRCODE = 'MH409';
  END IF;
  IF (NEW.company_id, NEW.id, NEW.project_id, NEW.category, NEW.description, NEW.supplier_id,
      NEW.reference, NEW.expense_date, NEW.amount, NEW.currency_id, NEW.created_by, NEW.created_at)
     IS DISTINCT FROM
     (OLD.company_id, OLD.id, OLD.project_id, OLD.category, OLD.description, OLD.supplier_id,
      OLD.reference, OLD.expense_date, OLD.amount, OLD.currency_id, OLD.created_by, OLD.created_at) THEN
    RAISE EXCEPTION 'un gasto no se edita: cancélalo y captúralo de nuevo' USING ERRCODE = 'MH409';
  END IF;
  IF NEW.cancelled_at IS NOT NULL THEN
    NEW.cancelled_by := mh.current_user_id();
    NEW.row_version := OLD.row_version + 1;
    PERFORM mh.audit('cancel', 'project_expense', NEW.id, jsonb_build_object(
      'amount', OLD.amount::text, 'reason', NEW.cancel_reason));
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER pe_guard BEFORE INSERT OR UPDATE ON mh.project_expenses
  FOR EACH ROW EXECUTE FUNCTION mh.project_expenses_guard();

-- ---------------------------------------------------------------------
-- Movimientos de costo de la obra (una fila por hecho que genera costo)
-- ---------------------------------------------------------------------
CREATE VIEW mh.project_cost_events WITH (security_invoker = true) AS
-- Compras recibidas (por recepción, con su fecha real).
SELECT o.company_id, o.project_id, 'compras'::text AS bucket, r.received_at::date AS on_date,
       r.quantity * l.unit_cost AS amount, o.folio AS ref
FROM mh.purchase_receipts r
JOIN mh.purchase_order_lines l ON l.company_id = r.company_id AND l.id = r.order_line_id
JOIN mh.purchase_orders o ON o.company_id = l.company_id AND o.id = l.order_id
WHERE o.project_id IS NOT NULL AND o.status <> 'cancelled' AND o.currency_id = 'MXN'
UNION ALL
-- Salidas netas de almacén (capturadas en Nexus).
SELECT company_id, project_id, 'almacen', occurred_at::date,
       CASE kind WHEN 'issue' THEN amount ELSE -amount END, NULL
FROM mh.stock_movements
UNION ALL
-- Gastos de obra vigentes, por categoría.
SELECT company_id, project_id, category, expense_date, amount, reference
FROM mh.project_expenses WHERE cancelled_at IS NULL;

CREATE VIEW mh.project_profitability WITH (security_invoker = true) AS
WITH cost AS (
  SELECT company_id, project_id,
         sum(amount) FILTER (WHERE bucket = 'compras') AS compras,
         sum(amount) FILTER (WHERE bucket = 'almacen') AS almacen,
         sum(amount) FILTER (WHERE bucket NOT IN ('compras', 'almacen')) AS gastos
  FROM mh.project_cost_events GROUP BY 1, 2
), committed AS (
  SELECT o.company_id, o.project_id,
         sum((l.quantity - l.quantity_received) * l.unit_cost) AS comprometido
  FROM mh.purchase_order_lines l
  JOIN mh.purchase_orders o ON o.company_id = l.company_id AND o.id = l.order_id
  WHERE o.project_id IS NOT NULL AND o.status IN ('approved', 'partially_received') AND o.currency_id = 'MXN'
  GROUP BY 1, 2
), excluded AS (
  SELECT company_id, project_id, count(*) AS oc_otra_moneda
  FROM mh.purchase_orders
  WHERE project_id IS NOT NULL AND status <> 'cancelled' AND currency_id <> 'MXN'
  GROUP BY 1, 2
), budget AS (
  SELECT company_id, project_id, sum(subtotal) AS presupuesto
  FROM mh.project_budget_lines GROUP BY 1, 2
)
SELECT p.company_id, p.id AS project_id, p.name, p.stage, p.status, p.external_obra_id,
       p.currency_id, p.fx_rate,
       so.folio AS sales_order_folio,
       round(p.contract_amount * p.fx_rate, 2)                 AS contrato_mxn,
       round(coalesce(b.presupuesto, 0), 2)                    AS presupuesto,
       round(coalesce(c.compras, 0), 2)                        AS compras,
       round(coalesce(c.almacen, 0), 2)                        AS almacen,
       round(coalesce(c.gastos, 0), 2)                         AS gastos,
       round(coalesce(c.compras, 0) + coalesce(c.almacen, 0) + coalesce(c.gastos, 0), 2) AS costo_real,
       round(coalesce(cm.comprometido, 0), 2)                  AS comprometido,
       coalesce(x.oc_otra_moneda, 0)                           AS oc_otra_moneda
FROM mh.projects p
LEFT JOIN mh.sales_orders so ON so.company_id = p.company_id AND so.id = p.sales_order_id
LEFT JOIN cost c       ON c.company_id = p.company_id AND c.project_id = p.id
LEFT JOIN committed cm ON cm.company_id = p.company_id AND cm.project_id = p.id
LEFT JOIN excluded x   ON x.company_id = p.company_id AND x.project_id = p.id
LEFT JOIN budget b     ON b.company_id = p.company_id AND b.project_id = p.id;

-- ---------------------------------------------------------------------
-- RLS
-- ---------------------------------------------------------------------
ALTER TABLE mh.project_expenses ENABLE ROW LEVEL SECURITY;
ALTER TABLE mh.project_expenses FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON mh.project_expenses
  USING (company_id = mh.current_company_id())
  WITH CHECK (company_id = mh.current_company_id());
REVOKE ALL ON mh.project_expenses FROM PUBLIC;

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

GRANT SELECT, INSERT ON mh.project_expenses TO mh_app_rw;
GRANT UPDATE (cancelled_at, cancel_reason) ON mh.project_expenses TO mh_app_rw;
GRANT SELECT ON mh.project_cost_events, mh.project_profitability TO mh_app_rw;

COMMIT;
