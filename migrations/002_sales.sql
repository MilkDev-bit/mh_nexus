-- no-transaction
-- =====================================================================
-- MH Nexus · 002_sales.sql
-- Ventas (Cotización → Cotización enviada → Orden de venta), partidas,
-- totales, folios S00xxx, vínculo de obras con OV y auditoría automática
-- de cambios de estado e importes. Todo bajo la misma RLS de 001.
--
-- Códigos SQLSTATE propios (los traduce la API):
--   MH409  transición o edición no permitida por el estado actual
--   MH422  regla de negocio incumplida
-- =====================================================================

BEGIN;
SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, pg_catalog;

-- ---------------------------------------------------------------------
-- Utilidades genéricas
-- ---------------------------------------------------------------------

-- Incrementa row_version en cada UPDATE (concurrencia optimista).
CREATE FUNCTION mh.bump_row_version() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  NEW.row_version := OLD.row_version + 1;
  RETURN NEW;
END $$;

-- company_id e id nunca cambian (además de la RLS).
CREATE FUNCTION mh.forbid_key_change() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.company_id IS DISTINCT FROM OLD.company_id OR NEW.id IS DISTINCT FROM OLD.id THEN
    RAISE EXCEPTION 'company_id e id son inmutables' USING ERRCODE = 'MH422';
  END IF;
  RETURN NEW;
END $$;

-- Escribe en la bitácora inmutable con el actor del contexto.
CREATE FUNCTION mh.audit(p_action text, p_entity text, p_entity_id uuid, p_data jsonb)
RETURNS void LANGUAGE sql AS $$
  INSERT INTO mh.audit_log (company_id, actor_id, action, entity, entity_id, data)
  VALUES (mh.current_company_id(), mh.current_user_id(), p_action, p_entity, p_entity_id, p_data)
$$;

-- ---------------------------------------------------------------------
-- Órdenes de venta: columnas nuevas
-- ---------------------------------------------------------------------
ALTER TABLE mh.sales_orders
  ALTER COLUMN folio DROP NOT NULL,   -- lo asigna el trigger; se vuelve a exigir abajo
  ADD COLUMN amount_tax    mh.money_amount NOT NULL DEFAULT 0 CHECK (amount_tax >= 0),
  ADD COLUMN amount_total  mh.money_amount NOT NULL DEFAULT 0 CHECK (amount_total >= 0),
  ADD COLUMN terms_doc     jsonb,      -- documento Tiptap (JSON), se sanea en la API
  ADD COLUMN created_by    uuid,
  ADD COLUMN sent_at       timestamptz,
  ADD COLUMN confirmed_at  timestamptz,
  ADD COLUMN cancelled_at  timestamptz;
ALTER TABLE mh.sales_orders ADD CONSTRAINT sales_orders_folio_present CHECK (folio IS NOT NULL);
ALTER TABLE mh.sales_orders ADD CONSTRAINT sales_orders_total_consistent
  CHECK (amount_total = amount_untaxed + amount_tax);

-- Folio S00001, S00002… por razón social, atómico.
CREATE FUNCTION mh.sales_orders_before_insert() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.folio IS NULL THEN
    NEW.folio := 'S' || lpad(mh.next_folio('S')::text, 5, '0');
  END IF;
  NEW.status := 'quotation';
  NEW.amount_untaxed := 0;
  NEW.amount_tax := 0;
  NEW.amount_total := 0;
  NEW.created_by := coalesce(NEW.created_by, mh.current_user_id());
  RETURN NEW;
END $$;
CREATE TRIGGER sales_orders_bi BEFORE INSERT ON mh.sales_orders
  FOR EACH ROW EXECUTE FUNCTION mh.sales_orders_before_insert();

-- Máquina de estados. Permitidas:
--   quotation      → quotation_sent | sale_order | cancelled
--   quotation_sent → sale_order | cancelled
--   sale_order     → cancelled
--   cancelled      → quotation
CREATE FUNCTION mh.sales_orders_before_update() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.folio IS DISTINCT FROM OLD.folio THEN
    RAISE EXCEPTION 'el folio no se puede cambiar' USING ERRCODE = 'MH422';
  END IF;
  IF NEW.status IS DISTINCT FROM OLD.status THEN
    IF NOT ((OLD.status, NEW.status) IN (
        ('quotation', 'quotation_sent'), ('quotation', 'sale_order'), ('quotation', 'cancelled'),
        ('quotation_sent', 'sale_order'), ('quotation_sent', 'cancelled'),
        ('sale_order', 'cancelled'),
        ('cancelled', 'quotation'))) THEN
      RAISE EXCEPTION 'transición % → % no permitida', OLD.status, NEW.status USING ERRCODE = 'MH409';
    END IF;
    IF NEW.status = 'sale_order' AND NEW.amount_untaxed <= 0 THEN
      RAISE EXCEPTION 'no se puede confirmar una cotización sin importe' USING ERRCODE = 'MH422';
    END IF;
    IF NEW.status = 'cancelled' AND EXISTS (
        SELECT 1 FROM mh.projects p
        WHERE p.company_id = NEW.company_id AND p.sales_order_id = NEW.id AND p.status = 'active') THEN
      RAISE EXCEPTION 'la orden tiene obras activas ligadas' USING ERRCODE = 'MH409';
    END IF;
    CASE NEW.status
      WHEN 'quotation_sent' THEN NEW.sent_at := now();
      WHEN 'sale_order'     THEN NEW.confirmed_at := now();
      WHEN 'cancelled'      THEN NEW.cancelled_at := now();
      ELSE NULL;
    END CASE;
  ELSIF OLD.status IN ('sale_order', 'cancelled')
        AND (NEW.customer_id, NEW.currency_id) IS DISTINCT FROM (OLD.customer_id, OLD.currency_id) THEN
    RAISE EXCEPTION 'orden % no editable en estado %', OLD.folio, OLD.status USING ERRCODE = 'MH409';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER sales_orders_bu BEFORE UPDATE ON mh.sales_orders
  FOR EACH ROW EXECUTE FUNCTION mh.sales_orders_before_update();
CREATE TRIGGER sales_orders_keys BEFORE UPDATE ON mh.sales_orders
  FOR EACH ROW EXECUTE FUNCTION mh.forbid_key_change();
CREATE TRIGGER sales_orders_version BEFORE UPDATE ON mh.sales_orders
  FOR EACH ROW EXECUTE FUNCTION mh.bump_row_version();

CREATE FUNCTION mh.sales_orders_after_change() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    PERFORM mh.audit('create', 'sales_order', NEW.id,
      jsonb_build_object('folio', NEW.folio, 'customer_id', NEW.customer_id));
  ELSE
    IF NEW.status IS DISTINCT FROM OLD.status THEN
      PERFORM mh.audit('status_change', 'sales_order', NEW.id,
        jsonb_build_object('folio', NEW.folio, 'from', OLD.status, 'to', NEW.status));
    END IF;
    IF NEW.amount_total IS DISTINCT FROM OLD.amount_total THEN
      PERFORM mh.audit('amount_change', 'sales_order', NEW.id,
        jsonb_build_object('folio', NEW.folio,
                           'from', OLD.amount_total::text, 'to', NEW.amount_total::text));
    END IF;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER sales_orders_audit AFTER INSERT OR UPDATE ON mh.sales_orders
  FOR EACH ROW EXECUTE FUNCTION mh.sales_orders_after_change();

-- ---------------------------------------------------------------------
-- Partidas de cotización / OV
-- ---------------------------------------------------------------------
CREATE TABLE mh.sales_order_lines (
  company_id   uuid NOT NULL REFERENCES mh.companies(id),
  id           uuid NOT NULL DEFAULT gen_random_uuid(),
  order_id     uuid NOT NULL,
  sequence     integer NOT NULL DEFAULT 10,
  product_id   uuid,
  description  text NOT NULL CHECK (length(description) BETWEEN 1 AND 2000),
  unit         text NOT NULL DEFAULT 'servicio',
  quantity     mh.qty NOT NULL CHECK (quantity > 0),
  unit_price   mh.money_amount NOT NULL CHECK (unit_price >= 0),
  -- IVA trasladado: 0, 8 % (región fronteriza) o 16 %.
  tax_rate     numeric(7,6) NOT NULL DEFAULT 0.16 CHECK (tax_rate IN (0, 0.08, 0.16)),
  subtotal     numeric(38,12) GENERATED ALWAYS AS (quantity * unit_price) STORED,
  row_version  bigint NOT NULL DEFAULT 1,
  PRIMARY KEY (company_id, id),
  FOREIGN KEY (company_id, order_id) REFERENCES mh.sales_orders(company_id, id),
  FOREIGN KEY (company_id, product_id) REFERENCES mh.products(company_id, id)
);
CREATE INDEX sol_order_idx ON mh.sales_order_lines (company_id, order_id, sequence);

-- Solo se editan partidas en cotización (enviada o no).
CREATE FUNCTION mh.sales_order_lines_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE st text; r record;
BEGIN
  r := CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END;
  SELECT status INTO st FROM mh.sales_orders
   WHERE company_id = r.company_id AND id = r.order_id FOR UPDATE;
  IF st NOT IN ('quotation', 'quotation_sent') THEN
    RAISE EXCEPTION 'las partidas solo se editan en cotización (estado: %)', st USING ERRCODE = 'MH409';
  END IF;
  IF TG_OP = 'UPDATE' AND (NEW.order_id IS DISTINCT FROM OLD.order_id) THEN
    RAISE EXCEPTION 'una partida no cambia de orden' USING ERRCODE = 'MH422';
  END IF;
  RETURN CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END;
END $$;
CREATE TRIGGER sol_guard BEFORE INSERT OR UPDATE OR DELETE ON mh.sales_order_lines
  FOR EACH ROW EXECUTE FUNCTION mh.sales_order_lines_guard();
CREATE TRIGGER sol_keys BEFORE UPDATE ON mh.sales_order_lines
  FOR EACH ROW EXECUTE FUNCTION mh.forbid_key_change();
CREATE TRIGGER sol_version BEFORE UPDATE ON mh.sales_order_lines
  FOR EACH ROW EXECUTE FUNCTION mh.bump_row_version();

-- Recalcula totales de la orden. Redondeo provisional a 2 decimales por
-- partida para el impuesto (mitad hacia arriba); la regla fiscal final se
-- revisa en el incremento CFDI.
CREATE FUNCTION mh.sales_order_recompute(p_company uuid, p_order uuid) RETURNS void
LANGUAGE sql AS $$
  UPDATE mh.sales_orders o SET
    amount_untaxed = t.untaxed,
    amount_tax     = t.tax,
    amount_total   = t.untaxed + t.tax
  FROM (
    SELECT round(coalesce(sum(subtotal), 0), 2) AS untaxed,
           coalesce(sum(round(subtotal * tax_rate, 2)), 0) AS tax
    FROM mh.sales_order_lines WHERE company_id = p_company AND order_id = p_order
  ) t
  WHERE o.company_id = p_company AND o.id = p_order
    AND (o.amount_untaxed, o.amount_tax) IS DISTINCT FROM (t.untaxed, t.tax)
$$;

CREATE FUNCTION mh.sales_order_lines_after() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'DELETE' THEN
    PERFORM mh.sales_order_recompute(OLD.company_id, OLD.order_id);
  ELSE
    PERFORM mh.sales_order_recompute(NEW.company_id, NEW.order_id);
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER sol_after AFTER INSERT OR UPDATE OR DELETE ON mh.sales_order_lines
  FOR EACH ROW EXECUTE FUNCTION mh.sales_order_lines_after();

-- ---------------------------------------------------------------------
-- Proyectos: vínculo con OV válido + auditoría de etapa
-- ---------------------------------------------------------------------
CREATE FUNCTION mh.projects_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.status = 'active' AND EXISTS (
      SELECT 1 FROM mh.sales_orders s
      WHERE s.company_id = NEW.company_id AND s.id = NEW.sales_order_id AND s.status = 'cancelled') THEN
    RAISE EXCEPTION 'una obra activa no puede ligarse a una orden cancelada' USING ERRCODE = 'MH422';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER projects_guard BEFORE INSERT OR UPDATE ON mh.projects
  FOR EACH ROW EXECUTE FUNCTION mh.projects_guard();
CREATE TRIGGER projects_keys BEFORE UPDATE ON mh.projects
  FOR EACH ROW EXECUTE FUNCTION mh.forbid_key_change();
CREATE TRIGGER projects_version BEFORE UPDATE ON mh.projects
  FOR EACH ROW EXECUTE FUNCTION mh.bump_row_version();

CREATE FUNCTION mh.projects_audit() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    PERFORM mh.audit('create', 'project', NEW.id,
      jsonb_build_object('name', NEW.name, 'sales_order_id', NEW.sales_order_id));
  ELSIF (NEW.stage, NEW.status, NEW.sales_order_id, NEW.contract_amount)
        IS DISTINCT FROM (OLD.stage, OLD.status, OLD.sales_order_id, OLD.contract_amount) THEN
    PERFORM mh.audit('update', 'project', NEW.id, jsonb_build_object(
      'stage', jsonb_build_array(OLD.stage, NEW.stage),
      'status', jsonb_build_array(OLD.status, NEW.status),
      'sales_order_id', jsonb_build_array(OLD.sales_order_id, NEW.sales_order_id),
      'contract_amount', jsonb_build_array(OLD.contract_amount::text, NEW.contract_amount::text)));
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER projects_audit AFTER INSERT OR UPDATE ON mh.projects
  FOR EACH ROW EXECUTE FUNCTION mh.projects_audit();

-- ---------------------------------------------------------------------
-- Explosión de insumos: versión y auditoría de cantidades/costos
-- ---------------------------------------------------------------------
CREATE TRIGGER pbl_keys BEFORE UPDATE ON mh.project_budget_lines
  FOR EACH ROW EXECUTE FUNCTION mh.forbid_key_change();
CREATE TRIGGER pbl_version BEFORE UPDATE ON mh.project_budget_lines
  FOR EACH ROW EXECUTE FUNCTION mh.bump_row_version();

CREATE FUNCTION mh.pbl_audit() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE r record;
BEGIN
  r := CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END;
  PERFORM mh.audit(lower(TG_OP), 'project_budget_line', r.id, jsonb_build_object(
    'project_id', r.project_id,
    'quantity', jsonb_build_array(
        CASE WHEN TG_OP = 'INSERT' THEN NULL ELSE OLD.quantity::text END,
        CASE WHEN TG_OP = 'DELETE' THEN NULL ELSE NEW.quantity::text END),
    'unit_cost', jsonb_build_array(
        CASE WHEN TG_OP = 'INSERT' THEN NULL ELSE OLD.unit_cost::text END,
        CASE WHEN TG_OP = 'DELETE' THEN NULL ELSE NEW.unit_cost::text END)));
  RETURN NULL;
END $$;
CREATE TRIGGER pbl_audit AFTER INSERT OR UPDATE OR DELETE ON mh.project_budget_lines
  FOR EACH ROW EXECUTE FUNCTION mh.pbl_audit();

-- ---------------------------------------------------------------------
-- RLS para la tabla nueva + invariante global
-- ---------------------------------------------------------------------
ALTER TABLE mh.sales_order_lines ENABLE ROW LEVEL SECURITY;
ALTER TABLE mh.sales_order_lines FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON mh.sales_order_lines
  USING (company_id = mh.current_company_id())
  WITH CHECK (company_id = mh.current_company_id());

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
REVOKE ALL ON mh.sales_order_lines FROM PUBLIC;
REVOKE ALL ON FUNCTION mh.bump_row_version(), mh.forbid_key_change(),
  mh.audit(text, text, uuid, jsonb), mh.sales_order_recompute(uuid, uuid) FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE, DELETE ON mh.sales_order_lines TO mh_app_rw;
-- Los triggers corren como invocador: la app necesita ejecutar estas funciones.
GRANT EXECUTE ON FUNCTION mh.audit(text, text, uuid, jsonb),
                          mh.sales_order_recompute(uuid, uuid) TO mh_app_rw;

COMMIT;
