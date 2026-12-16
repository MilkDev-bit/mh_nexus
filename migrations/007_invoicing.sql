-- no-transaction
-- =====================================================================
-- MH Nexus · 007_invoicing.sql
-- Facturación de ingresos CFDI 4.0 (tipo I) desde la Orden de Venta,
-- cobranza y Recibo Electrónico de Pago (CFDI tipo P, Pagos 2.0).
--
-- Reglas que la base de datos garantiza aunque la API falle:
--   * Solo se factura una OV confirmada, de la misma razón social, y nunca
--     más cantidad de la vendida por partida (contando borradores y
--     timbradas; una factura sustituida deja de contar).
--   * Precio, IVA y descripción salen de la OV: el cliente HTTP no los manda.
--   * Receptor (RFC, nombre, régimen, CP, UsoCFDI) se copia y valida:
--     régimen compatible con el tipo de persona, UsoCFDI compatible con el
--     régimen, nombre sin régimen societario.
--   * PPD ⇒ FormaPago 99; PUE ⇒ forma real.
--   * Folio por serie se asigna al timbrar (sin huecos por borradores).
--   * Timbrada = inmutable. Se cancela con motivo 01–04; el 01 exige la
--     factura que la sustituye. No se cancela si tiene cobros vigentes.
--   * Un cobro se aplica solo a facturas timbradas del mismo cliente y
--     nunca por más del saldo; NumParcialidad y saldos los calcula la BD.
--
-- Timbrado: MH Nexus NO guarda certificados (CSD) ni llama a un PAC real
-- todavía. El modo 'simulado' queda marcado en cada fila (stamp_mode) y en
-- el XML; su UUID es ficticio y no tiene validez fiscal.
-- =====================================================================

BEGIN;
SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, pg_catalog;

-- ---------------------------------------------------------------------
-- Catálogos SAT mínimos (compatibilidades). Las claves de producto y
-- unidad solo se validan en formato: falta cargar c_ClaveProdServ y
-- c_ClaveUnidad completos.
-- ---------------------------------------------------------------------
CREATE FUNCTION mh.sat_regimen_ok(p_rfc text, p_regimen text) RETURNS boolean
LANGUAGE sql IMMUTABLE AS $$
  SELECT CASE length(p_rfc)
    WHEN 12 THEN p_regimen IN ('601','603','610','620','622','623','624','626','628')
    WHEN 13 THEN p_regimen IN ('605','606','607','608','610','611','612','614','615','616',
                               '621','625','626','629','630')
    ELSE false END
$$;

CREATE FUNCTION mh.sat_uso_ok(p_regimen text, p_uso text) RETURNS boolean
LANGUAGE sql IMMUTABLE AS $$
  SELECT CASE
    WHEN p_uso IN ('G01','G02','G03','I01','I02','I03','I04','I05','I06','I07','I08') THEN
      p_regimen IN ('601','603','606','612','620','621','622','623','624','625','626')
    WHEN p_uso IN ('D01','D02','D03','D04','D05','D06','D07','D08','D09','D10') THEN
      p_regimen IN ('605','606','607','608','611','612','614','615','625')
    WHEN p_uso IN ('S01','CP01') THEN
      p_regimen IN ('601','603','605','606','607','608','610','611','612','614','615','616',
                    '620','621','622','623','624','625','626')
    ELSE false END
$$;

CREATE FUNCTION mh.sat_forma_pago_ok(p text) RETURNS boolean
LANGUAGE sql IMMUTABLE AS $$
  SELECT p IN ('01','02','03','04','05','06','08','12','13','14','15','17',
               '23','24','25','26','27','28','29','30','31','99')
$$;

-- Nombre del receptor sin régimen societario (S.A. de C.V., S. de R.L., …).
CREATE FUNCTION mh.sat_nombre_ok(p text) RETURNS boolean
LANGUAGE sql IMMUTABLE AS $$
  SELECT length(btrim(p)) BETWEEN 1 AND 254
     AND p !~* '(^|[\s,])(S\.?\s?A\.?(\s?P\.?\s?I\.?)?|S\.?\s?A\.?\s?S\.?|S\.?\s?DE\s?R\.?\s?L\.?|S\.?\s?C\.?|A\.?\s?C\.?|S\.?\s?C\.?\s?P\.?)(\s+DE\s+C\.?\s?V\.?)?\.?\s*$'
$$;

-- ---------------------------------------------------------------------
-- Facturas (CFDI de ingreso)
-- ---------------------------------------------------------------------
CREATE TABLE mh.invoices (
  company_id        uuid NOT NULL REFERENCES mh.companies(id),
  id                uuid NOT NULL DEFAULT gen_random_uuid(),
  serie             text NOT NULL DEFAULT 'F' CHECK (serie ~ '^[A-Z]{1,9}$'),
  folio             bigint CHECK (folio > 0),
  status            text NOT NULL DEFAULT 'draft' CHECK (status IN
                      ('draft', 'stamped', 'cancel_pending', 'cancelled', 'discarded')),
  sales_order_id    uuid NOT NULL,
  project_id        uuid,
  customer_id       uuid NOT NULL,
  receptor_rfc      mh.rfc NOT NULL,
  receptor_nombre   text NOT NULL CHECK (mh.sat_nombre_ok(receptor_nombre)),
  receptor_regimen  text NOT NULL CHECK (receptor_regimen ~ '^[0-9]{3}$'),
  receptor_cp       mh.cp NOT NULL,
  uso_cfdi          text NOT NULL,
  metodo_pago       text NOT NULL CHECK (metodo_pago IN ('PUE', 'PPD')),
  forma_pago        text NOT NULL CHECK (mh.sat_forma_pago_ok(forma_pago)),
  condiciones_pago  text CHECK (length(condiciones_pago) <= 1000),
  currency_id       mh.currency NOT NULL DEFAULT 'MXN',
  tipo_cambio       mh.fx_rate NOT NULL DEFAULT 1,
  exportacion       text NOT NULL DEFAULT '01' CHECK (exportacion = '01'),
  replaces_invoice_id uuid,            -- CfdiRelacionados TipoRelacion 04
  subtotal          mh.money_amount NOT NULL DEFAULT 0 CHECK (subtotal >= 0),
  iva_trasladado    mh.money_amount NOT NULL DEFAULT 0 CHECK (iva_trasladado >= 0),
  iva_retenido      mh.money_amount NOT NULL DEFAULT 0 CHECK (iva_retenido >= 0),
  total             mh.money_amount NOT NULL DEFAULT 0 CHECK (total >= 0),
  issued_at         timestamptz,       -- Fecha del comprobante
  cfdi_uuid         uuid,
  stamp_mode        text CHECK (stamp_mode IN ('simulado', 'pac')),
  stamped_at        timestamptz,
  xml               text,
  cancel_motivo     text CHECK (cancel_motivo IN ('01', '02', '03', '04')),
  cancel_replacement_uuid uuid,
  cancel_requested_at timestamptz,
  cancelled_at      timestamptz,
  created_by        uuid,
  created_at        timestamptz NOT NULL DEFAULT now(),
  row_version       bigint NOT NULL DEFAULT 1,
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, serie, folio),
  UNIQUE (company_id, cfdi_uuid),
  FOREIGN KEY (company_id, sales_order_id) REFERENCES mh.sales_orders(company_id, id),
  FOREIGN KEY (company_id, project_id) REFERENCES mh.projects(company_id, id),
  FOREIGN KEY (company_id, customer_id) REFERENCES mh.parties(company_id, id),
  FOREIGN KEY (company_id, replaces_invoice_id) REFERENCES mh.invoices(company_id, id),
  CHECK (mh.sat_regimen_ok(receptor_rfc, receptor_regimen)),
  CHECK (mh.sat_uso_ok(receptor_regimen, uso_cfdi)),
  CHECK ((metodo_pago = 'PPD') = (forma_pago = '99')),
  CHECK (currency_id <> 'MXN' OR tipo_cambio = 1),
  CHECK (total = subtotal + iva_trasladado - iva_retenido),
  CHECK ((status IN ('stamped', 'cancel_pending', 'cancelled'))
         = (cfdi_uuid IS NOT NULL AND stamp_mode IS NOT NULL AND xml IS NOT NULL
            AND folio IS NOT NULL AND issued_at IS NOT NULL)),
  CHECK ((status IN ('cancel_pending', 'cancelled')) = (cancel_motivo IS NOT NULL)),
  CHECK ((cancel_motivo = '01') = (cancel_replacement_uuid IS NOT NULL))
);
CREATE INDEX invoices_so_idx ON mh.invoices (company_id, sales_order_id);
CREATE INDEX invoices_customer_idx ON mh.invoices (company_id, customer_id, status);
CREATE INDEX invoices_project_idx ON mh.invoices (company_id, project_id);

-- Factura que sigue vigente (cuenta para cantidades y saldos).
CREATE FUNCTION mh.invoice_is_live(p_status text) RETURNS boolean
LANGUAGE sql IMMUTABLE AS $$ SELECT p_status IN ('draft', 'stamped', 'cancel_pending') $$;

CREATE FUNCTION mh.invoices_before_insert() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE so record; c record; n int; rep record;
BEGIN
  SELECT * INTO so FROM mh.sales_orders
   WHERE company_id = NEW.company_id AND id = NEW.sales_order_id FOR SHARE;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'orden de venta inexistente' USING ERRCODE = 'MH422';
  END IF;
  IF so.status <> 'sale_order' THEN
    RAISE EXCEPTION 'solo se factura una orden de venta confirmada (% está en %)', so.folio, so.status
      USING ERRCODE = 'MH409';
  END IF;
  NEW.customer_id := so.customer_id;
  NEW.currency_id := so.currency_id;

  IF NEW.project_id IS NULL THEN
    SELECT count(*), min(id::text)::uuid INTO n, NEW.project_id FROM mh.projects
     WHERE company_id = NEW.company_id AND sales_order_id = so.id AND status <> 'cancelled';
    IF n <> 1 THEN NEW.project_id := NULL; END IF;
  ELSIF NOT EXISTS (SELECT 1 FROM mh.projects WHERE company_id = NEW.company_id
                      AND id = NEW.project_id AND sales_order_id = so.id) THEN
    RAISE EXCEPTION 'la obra no pertenece a la orden %', so.folio USING ERRCODE = 'MH422';
  END IF;

  SELECT legal_name, rfc, tax_regime, postal_code INTO c FROM mh.parties
   WHERE company_id = NEW.company_id AND id = so.customer_id;
  IF c.rfc IS NULL OR c.tax_regime IS NULL OR c.postal_code IS NULL THEN
    RAISE EXCEPTION 'el cliente no tiene RFC, régimen fiscal y código postal' USING ERRCODE = 'MH422';
  END IF;
  IF c.rfc IN ('XAXX010101000', 'XEXX010101000') THEN
    RAISE EXCEPTION 'factura a público en general o extranjero aún no implementada' USING ERRCODE = 'MH422';
  END IF;
  NEW.receptor_rfc := c.rfc;
  NEW.receptor_regimen := c.tax_regime;
  NEW.receptor_cp := c.postal_code;
  NEW.receptor_nombre := upper(btrim(coalesce(NEW.receptor_nombre, c.legal_name)));
  IF NOT mh.sat_nombre_ok(NEW.receptor_nombre) THEN
    RAISE EXCEPTION 'el nombre del receptor va sin régimen societario (sin "S.A. de C.V.")'
      USING ERRCODE = 'MH422';
  END IF;
  IF NOT mh.sat_regimen_ok(NEW.receptor_rfc, NEW.receptor_regimen) THEN
    RAISE EXCEPTION 'el régimen % no corresponde al tipo de persona del RFC', NEW.receptor_regimen
      USING ERRCODE = 'MH422';
  END IF;
  IF NOT mh.sat_uso_ok(NEW.receptor_regimen, NEW.uso_cfdi) THEN
    RAISE EXCEPTION 'el UsoCFDI % no aplica al régimen %', NEW.uso_cfdi, NEW.receptor_regimen
      USING ERRCODE = 'MH422';
  END IF;
  IF NEW.metodo_pago = 'PPD' AND NEW.forma_pago <> '99' THEN
    RAISE EXCEPTION 'PPD exige FormaPago 99 (por definir)' USING ERRCODE = 'MH422';
  END IF;
  IF NEW.metodo_pago = 'PUE' AND NEW.forma_pago = '99' THEN
    RAISE EXCEPTION 'PUE exige la forma de pago real (no 99)' USING ERRCODE = 'MH422';
  END IF;
  IF NEW.currency_id = 'MXN' THEN
    NEW.tipo_cambio := 1;
  ELSIF NEW.tipo_cambio IS NULL OR NEW.tipo_cambio = 1 THEN
    RAISE EXCEPTION 'factura en % requiere tipo de cambio', NEW.currency_id USING ERRCODE = 'MH422';
  END IF;

  IF NEW.replaces_invoice_id IS NOT NULL THEN
    SELECT status, customer_id INTO rep FROM mh.invoices
     WHERE company_id = NEW.company_id AND id = NEW.replaces_invoice_id FOR UPDATE;
    IF NOT FOUND OR rep.status <> 'stamped' OR rep.customer_id <> NEW.customer_id THEN
      RAISE EXCEPTION 'solo se sustituye una factura timbrada del mismo cliente' USING ERRCODE = 'MH422';
    END IF;
    IF EXISTS (SELECT 1 FROM mh.invoices WHERE company_id = NEW.company_id
                 AND replaces_invoice_id = NEW.replaces_invoice_id AND mh.invoice_is_live(status)) THEN
      RAISE EXCEPTION 'esa factura ya tiene una sustituta vigente' USING ERRCODE = 'MH409';
    END IF;
  END IF;

  NEW.status := 'draft';
  NEW.folio := NULL; NEW.cfdi_uuid := NULL; NEW.stamp_mode := NULL; NEW.stamped_at := NULL;
  NEW.xml := NULL; NEW.issued_at := NULL;
  NEW.cancel_motivo := NULL; NEW.cancel_replacement_uuid := NULL;
  NEW.cancel_requested_at := NULL; NEW.cancelled_at := NULL;
  NEW.subtotal := 0; NEW.iva_trasladado := 0; NEW.iva_retenido := 0; NEW.total := 0;
  NEW.created_by := mh.current_user_id();
  PERFORM mh.audit('create', 'invoice', NEW.id, jsonb_build_object(
    'sales_order', so.folio, 'serie', NEW.serie, 'metodo_pago', NEW.metodo_pago));
  RETURN NEW;
END $$;
CREATE TRIGGER invoices_bi BEFORE INSERT ON mh.invoices
  FOR EACH ROW EXECUTE FUNCTION mh.invoices_before_insert();

-- Estados:
--   draft          → stamped | discarded
--   stamped        → cancel_pending | cancelled
--   cancel_pending → cancelled | stamped   (el receptor rechazó)
CREATE FUNCTION mh.invoices_before_update() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE r record;
BEGIN
  IF (NEW.company_id, NEW.id, NEW.serie, NEW.sales_order_id, NEW.project_id, NEW.customer_id,
      NEW.receptor_rfc, NEW.receptor_nombre, NEW.receptor_regimen, NEW.receptor_cp, NEW.uso_cfdi,
      NEW.metodo_pago, NEW.forma_pago, NEW.condiciones_pago, NEW.currency_id, NEW.tipo_cambio,
      NEW.exportacion, NEW.replaces_invoice_id, NEW.created_by, NEW.created_at)
     IS DISTINCT FROM
     (OLD.company_id, OLD.id, OLD.serie, OLD.sales_order_id, OLD.project_id, OLD.customer_id,
      OLD.receptor_rfc, OLD.receptor_nombre, OLD.receptor_regimen, OLD.receptor_cp, OLD.uso_cfdi,
      OLD.metodo_pago, OLD.forma_pago, OLD.condiciones_pago, OLD.currency_id, OLD.tipo_cambio,
      OLD.exportacion, OLD.replaces_invoice_id, OLD.created_by, OLD.created_at) THEN
    RAISE EXCEPTION 'los datos de la factura no se editan: descarta el borrador y crea otro'
      USING ERRCODE = 'MH409';
  END IF;
  IF OLD.status <> 'draft' AND (NEW.subtotal, NEW.iva_trasladado, NEW.iva_retenido, NEW.total)
       IS DISTINCT FROM (OLD.subtotal, OLD.iva_trasladado, OLD.iva_retenido, OLD.total) THEN
    RAISE EXCEPTION 'importes de una factura timbrada son inmutables' USING ERRCODE = 'MH409';
  END IF;

  -- El folio lo asigna la BD (una vez, en borrador); cualquier valor enviado se sustituye.
  IF NEW.folio IS DISTINCT FROM OLD.folio THEN
    IF OLD.folio IS NOT NULL OR OLD.status <> 'draft' THEN
      RAISE EXCEPTION 'el folio no se puede cambiar' USING ERRCODE = 'MH409';
    END IF;
    -- Secuencia propia por serie: 'I' + serie (no choca con S… de OV ni P… de OC).
    NEW.folio := mh.next_folio('I' || OLD.serie);
  END IF;

  IF NEW.status IS DISTINCT FROM OLD.status THEN
    IF NOT ((OLD.status, NEW.status) IN (
        ('draft', 'stamped'), ('draft', 'discarded'),
        ('stamped', 'cancel_pending'), ('stamped', 'cancelled'),
        ('cancel_pending', 'cancelled'), ('cancel_pending', 'stamped'))) THEN
      RAISE EXCEPTION 'transición % → % no permitida', OLD.status, NEW.status USING ERRCODE = 'MH409';
    END IF;
    IF NEW.status = 'stamped' AND OLD.status = 'draft' THEN
      IF NEW.total <= 0 OR NOT EXISTS (SELECT 1 FROM mh.invoice_lines
                                        WHERE company_id = NEW.company_id AND invoice_id = NEW.id) THEN
        RAISE EXCEPTION 'la factura no tiene partidas' USING ERRCODE = 'MH422';
      END IF;
      NEW.stamped_at := now();
    ELSIF NEW.status = 'stamped' THEN       -- rechazo de la cancelación
      NEW.cancel_motivo := NULL; NEW.cancel_replacement_uuid := NULL; NEW.cancel_requested_at := NULL;
    END IF;
    IF NEW.status IN ('cancel_pending', 'cancelled') AND OLD.status = 'stamped' THEN
      IF EXISTS (SELECT 1 FROM mh.payment_allocations a
                   JOIN mh.customer_payments p ON p.company_id = a.company_id AND p.id = a.payment_id
                  WHERE a.company_id = NEW.company_id AND a.invoice_id = NEW.id AND p.status = 'active') THEN
        RAISE EXCEPTION 'la factura tiene cobros vigentes: cancela primero el cobro y su REP'
          USING ERRCODE = 'MH409';
      END IF;
      IF NEW.cancel_motivo = '01' THEN
        SELECT * INTO r FROM mh.invoices
         WHERE company_id = NEW.company_id AND cfdi_uuid = NEW.cancel_replacement_uuid;
        IF NOT FOUND OR r.status <> 'stamped' OR r.replaces_invoice_id IS DISTINCT FROM NEW.id THEN
          RAISE EXCEPTION 'motivo 01 exige una factura timbrada que sustituya a esta'
            USING ERRCODE = 'MH422';
        END IF;
      ELSIF EXISTS (SELECT 1 FROM mh.invoices WHERE company_id = NEW.company_id
                      AND replaces_invoice_id = NEW.id AND status = 'stamped') THEN
        RAISE EXCEPTION 'esta factura ya tiene sustituta timbrada: cancela con motivo 01'
          USING ERRCODE = 'MH422';
      END IF;
      NEW.cancel_requested_at := now();
    END IF;
    IF NEW.status = 'cancelled' THEN
      NEW.cancelled_at := now();
    END IF;
    PERFORM mh.audit('status_change', 'invoice', NEW.id, jsonb_build_object(
      'serie', NEW.serie, 'folio', NEW.folio, 'from', OLD.status, 'to', NEW.status,
      'uuid', NEW.cfdi_uuid, 'stamp_mode', NEW.stamp_mode, 'motivo', NEW.cancel_motivo,
      'total', NEW.total::text));
  ELSIF (NEW.cfdi_uuid, NEW.stamp_mode, NEW.xml, NEW.issued_at, NEW.cancel_motivo,
         NEW.cancel_replacement_uuid)
        IS DISTINCT FROM (OLD.cfdi_uuid, OLD.stamp_mode, OLD.xml, OLD.issued_at, OLD.cancel_motivo,
         OLD.cancel_replacement_uuid) THEN
    RAISE EXCEPTION 'timbre y cancelación solo cambian con el estado' USING ERRCODE = 'MH409';
  END IF;
  NEW.row_version := OLD.row_version + 1;
  RETURN NEW;
END $$;
CREATE TRIGGER invoices_bu BEFORE UPDATE ON mh.invoices
  FOR EACH ROW EXECUTE FUNCTION mh.invoices_before_update();

-- ---------------------------------------------------------------------
-- Partidas de factura (Conceptos)
-- ---------------------------------------------------------------------
CREATE TABLE mh.invoice_lines (
  company_id      uuid NOT NULL REFERENCES mh.companies(id),
  id              uuid NOT NULL DEFAULT gen_random_uuid(),
  invoice_id      uuid NOT NULL,
  sales_order_line_id uuid NOT NULL,
  sequence        integer NOT NULL DEFAULT 10,
  clave_prod_serv text NOT NULL CHECK (clave_prod_serv ~ '^[0-9]{8}$'),
  clave_unidad    text NOT NULL CHECK (clave_unidad ~ '^[A-Z0-9]{2,3}$'),
  no_identificacion text CHECK (length(no_identificacion) <= 100),
  description     text NOT NULL CHECK (length(description) BETWEEN 1 AND 1000),
  unit            text NOT NULL,
  quantity        mh.qty NOT NULL CHECK (quantity > 0),
  unit_price      mh.money_amount NOT NULL CHECK (unit_price >= 0),
  objeto_imp      text NOT NULL DEFAULT '02' CHECK (objeto_imp IN ('01', '02')),
  tax_rate        numeric(7,6) NOT NULL CHECK (tax_rate IN (0, 0.08, 0.16)),
  -- Retención de IVA: 0, 6 % (art. 1-A fr. IV LIVA) o 2/3 partes (10.6667 %).
  iva_retention_rate numeric(7,6) NOT NULL DEFAULT 0 CHECK (iva_retention_rate IN (0, 0.06, 0.106667)),
  importe         numeric(20,2) GENERATED ALWAYS AS (round(quantity * unit_price, 2)) STORED,
  iva             numeric(20,2) GENERATED ALWAYS AS (round(round(quantity * unit_price, 2) * tax_rate, 2)) STORED,
  iva_retenido    numeric(20,2) GENERATED ALWAYS AS
                    (round(round(quantity * unit_price, 2) * iva_retention_rate, 2)) STORED,
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, invoice_id, sales_order_line_id),
  FOREIGN KEY (company_id, invoice_id) REFERENCES mh.invoices(company_id, id),
  FOREIGN KEY (company_id, sales_order_line_id) REFERENCES mh.sales_order_lines(company_id, id),
  CHECK (objeto_imp = '02' OR (tax_rate = 0 AND iva_retention_rate = 0)),
  CHECK (iva_retention_rate <= tax_rate)
);
CREATE INDEX il_invoice_idx ON mh.invoice_lines (company_id, invoice_id, sequence);
CREATE INDEX il_sol_idx ON mh.invoice_lines (company_id, sales_order_line_id);

CREATE FUNCTION mh.invoice_lines_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE inv record; sol record; prod text; ya numeric;
BEGIN
  IF TG_OP <> 'INSERT' THEN
    RAISE EXCEPTION 'las partidas de factura no se editan ni se borran' USING ERRCODE = 'MH409';
  END IF;
  SELECT * INTO inv FROM mh.invoices
   WHERE company_id = NEW.company_id AND id = NEW.invoice_id FOR UPDATE;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'factura inexistente' USING ERRCODE = 'MH422';
  END IF;
  IF inv.status <> 'draft' THEN
    RAISE EXCEPTION 'solo se agregan partidas a un borrador' USING ERRCODE = 'MH409';
  END IF;
  -- Bloquea la partida de la OV: dos facturas simultáneas no exceden lo vendido.
  SELECT * INTO sol FROM mh.sales_order_lines
   WHERE company_id = NEW.company_id AND id = NEW.sales_order_line_id FOR UPDATE;
  IF NOT FOUND OR sol.order_id <> inv.sales_order_id THEN
    RAISE EXCEPTION 'la partida no es de la orden facturada' USING ERRCODE = 'MH422';
  END IF;
  NEW.description := sol.description;
  NEW.unit := sol.unit;
  NEW.unit_price := sol.unit_price;
  NEW.tax_rate := CASE WHEN NEW.objeto_imp = '01' THEN 0 ELSE sol.tax_rate END;
  IF NEW.objeto_imp = '01' AND sol.tax_rate <> 0 THEN
    RAISE EXCEPTION 'la partida lleva IVA en la OV: ObjetoImp debe ser 02' USING ERRCODE = 'MH422';
  END IF;
  IF NEW.clave_prod_serv IS NULL AND sol.product_id IS NOT NULL THEN
    SELECT sat_product_key INTO prod FROM mh.products
     WHERE company_id = NEW.company_id AND id = sol.product_id;
    NEW.clave_prod_serv := prod;
  END IF;
  IF NEW.clave_prod_serv IS NULL THEN
    RAISE EXCEPTION 'falta la ClaveProdServ de la partida %', sol.sequence USING ERRCODE = 'MH422';
  END IF;
  NEW.sequence := sol.sequence;

  SELECT coalesce(sum(l.quantity), 0) INTO ya
    FROM mh.invoice_lines l
    JOIN mh.invoices i ON i.company_id = l.company_id AND i.id = l.invoice_id
   WHERE l.company_id = NEW.company_id AND l.sales_order_line_id = NEW.sales_order_line_id
     AND mh.invoice_is_live(i.status)
     AND NOT EXISTS (SELECT 1 FROM mh.invoices s WHERE s.company_id = i.company_id
                       AND s.replaces_invoice_id = i.id AND mh.invoice_is_live(s.status));
  IF ya + NEW.quantity > sol.quantity THEN
    RAISE EXCEPTION 'partida %: se facturarían % de % vendidos', sol.sequence, ya + NEW.quantity, sol.quantity
      USING ERRCODE = 'MH422';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER invoice_lines_guard BEFORE INSERT OR UPDATE OR DELETE ON mh.invoice_lines
  FOR EACH ROW EXECUTE FUNCTION mh.invoice_lines_guard();

-- SECURITY DEFINER: la app no tiene UPDATE sobre los importes de la factura;
-- solo este trigger los recalcula (la RLS sigue aplicando por el contexto).
CREATE FUNCTION mh.invoice_lines_totals() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = mh, pg_catalog AS $$
BEGIN
  UPDATE mh.invoices i SET
    subtotal = t.importe, iva_trasladado = t.iva, iva_retenido = t.ret,
    total = t.importe + t.iva - t.ret
  FROM (SELECT coalesce(sum(importe), 0) AS importe, coalesce(sum(iva), 0) AS iva,
               coalesce(sum(iva_retenido), 0) AS ret
          FROM mh.invoice_lines WHERE company_id = NEW.company_id AND invoice_id = NEW.invoice_id) t
  WHERE i.company_id = NEW.company_id AND i.id = NEW.invoice_id;
  RETURN NULL;
END $$;
CREATE TRIGGER invoice_lines_totals AFTER INSERT ON mh.invoice_lines
  FOR EACH ROW EXECUTE FUNCTION mh.invoice_lines_totals();

-- Una OV con facturas vigentes no se cancela.
CREATE FUNCTION mh.sales_orders_invoice_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.status = 'cancelled' AND OLD.status <> 'cancelled' AND EXISTS (
      SELECT 1 FROM mh.invoices WHERE company_id = NEW.company_id
         AND sales_order_id = NEW.id AND mh.invoice_is_live(status)) THEN
    RAISE EXCEPTION 'la orden tiene facturas vigentes' USING ERRCODE = 'MH409';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER sales_orders_invoice_guard BEFORE UPDATE OF status ON mh.sales_orders
  FOR EACH ROW EXECUTE FUNCTION mh.sales_orders_invoice_guard();

-- ---------------------------------------------------------------------
-- Cobros y Recibo Electrónico de Pago (REP, Pagos 2.0)
-- ---------------------------------------------------------------------
CREATE TABLE mh.customer_payments (
  company_id     uuid NOT NULL REFERENCES mh.companies(id),
  id             uuid NOT NULL DEFAULT gen_random_uuid(),
  customer_id    uuid NOT NULL,
  paid_at        timestamptz NOT NULL,       -- FechaPago
  forma_pago     text NOT NULL CHECK (mh.sat_forma_pago_ok(forma_pago) AND forma_pago <> '99'),
  currency_id    mh.currency NOT NULL DEFAULT 'MXN' CHECK (currency_id = 'MXN'),
  amount         mh.money_amount NOT NULL CHECK (amount > 0),
  reference      text CHECK (length(reference) <= 100),   -- NumOperacion
  status         text NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'cancelled')),
  rep_serie      text NOT NULL DEFAULT 'CP' CHECK (rep_serie ~ '^[A-Z]{1,9}$'),
  rep_folio      bigint,
  rep_uuid       uuid,
  rep_stamp_mode text CHECK (rep_stamp_mode IN ('simulado', 'pac')),
  rep_issued_at  timestamptz,
  rep_xml        text,
  rep_cancelled_at timestamptz,
  created_by     uuid,
  created_at     timestamptz NOT NULL DEFAULT now(),
  cancelled_at   timestamptz,
  cancel_reason  text,
  row_version    bigint NOT NULL DEFAULT 1,
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, rep_serie, rep_folio),
  UNIQUE (company_id, rep_uuid),
  FOREIGN KEY (company_id, customer_id) REFERENCES mh.parties(company_id, id),
  CHECK (paid_at > TIMESTAMPTZ '2000-01-01'),
  CHECK ((rep_uuid IS NULL) = (rep_stamp_mode IS NULL)
     AND (rep_uuid IS NULL) = (rep_xml IS NULL)
     AND (rep_uuid IS NULL) = (rep_issued_at IS NULL)),
  CHECK (rep_uuid IS NULL OR rep_folio IS NOT NULL),   -- el folio se reserva justo antes de timbrar
  CHECK (rep_cancelled_at IS NULL OR rep_uuid IS NOT NULL),
  CHECK ((status = 'cancelled') = (cancelled_at IS NOT NULL AND cancel_reason IS NOT NULL)),
  CHECK (status = 'active' OR rep_uuid IS NULL OR rep_cancelled_at IS NOT NULL)
);
CREATE INDEX cp_customer_idx ON mh.customer_payments (company_id, customer_id, paid_at);

CREATE FUNCTION mh.customer_payments_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NEW.paid_at > now() + interval '1 day' THEN
      RAISE EXCEPTION 'la fecha de pago no puede ser futura' USING ERRCODE = 'MH422';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM mh.parties WHERE company_id = NEW.company_id
                     AND id = NEW.customer_id AND is_customer) THEN
      RAISE EXCEPTION 'el cobro debe ser de un cliente' USING ERRCODE = 'MH422';
    END IF;
    NEW.status := 'active';
    NEW.rep_folio := NULL; NEW.rep_uuid := NULL; NEW.rep_stamp_mode := NULL; NEW.rep_xml := NULL;
    NEW.rep_issued_at := NULL; NEW.rep_cancelled_at := NULL;
    NEW.cancelled_at := NULL; NEW.cancel_reason := NULL;
    NEW.created_by := mh.current_user_id();
    PERFORM mh.audit('create', 'customer_payment', NEW.id, jsonb_build_object(
      'amount', NEW.amount::text, 'forma_pago', NEW.forma_pago, 'paid_at', NEW.paid_at));
    RETURN NEW;
  END IF;
  IF (NEW.company_id, NEW.id, NEW.customer_id, NEW.paid_at, NEW.forma_pago, NEW.currency_id,
      NEW.amount, NEW.reference, NEW.rep_serie, NEW.created_by, NEW.created_at)
     IS DISTINCT FROM
     (OLD.company_id, OLD.id, OLD.customer_id, OLD.paid_at, OLD.forma_pago, OLD.currency_id,
      OLD.amount, OLD.reference, OLD.rep_serie, OLD.created_by, OLD.created_at) THEN
    RAISE EXCEPTION 'un cobro no se edita: cancélalo y regístralo de nuevo' USING ERRCODE = 'MH409';
  END IF;
  IF OLD.status = 'cancelled' THEN
    RAISE EXCEPTION 'el cobro ya está cancelado' USING ERRCODE = 'MH409';
  END IF;
  IF NEW.rep_folio IS DISTINCT FROM OLD.rep_folio THEN
    IF OLD.rep_folio IS NOT NULL THEN
      RAISE EXCEPTION 'el folio del REP no se puede cambiar' USING ERRCODE = 'MH409';
    END IF;
    NEW.rep_folio := mh.next_folio('P' || OLD.rep_serie);
  END IF;
  IF OLD.rep_uuid IS NOT NULL AND (NEW.rep_uuid, NEW.rep_xml, NEW.rep_stamp_mode, NEW.rep_issued_at)
       IS DISTINCT FROM (OLD.rep_uuid, OLD.rep_xml, OLD.rep_stamp_mode, OLD.rep_issued_at) THEN
    RAISE EXCEPTION 'el REP timbrado es inmutable' USING ERRCODE = 'MH409';
  END IF;
  IF OLD.rep_uuid IS NULL AND NEW.rep_uuid IS NOT NULL THEN
    IF NOT EXISTS (SELECT 1 FROM mh.payment_allocations a
                     JOIN mh.invoices i ON i.company_id = a.company_id AND i.id = a.invoice_id
                    WHERE a.company_id = NEW.company_id AND a.payment_id = NEW.id
                      AND i.metodo_pago = 'PPD') THEN
      RAISE EXCEPTION 'el REP solo aplica a cobros de facturas PPD' USING ERRCODE = 'MH422';
    END IF;
    PERFORM mh.audit('rep_stamp', 'customer_payment', NEW.id, jsonb_build_object(
      'uuid', NEW.rep_uuid, 'stamp_mode', NEW.rep_stamp_mode, 'folio', NEW.rep_folio));
  END IF;
  IF OLD.rep_cancelled_at IS NULL AND NEW.rep_cancelled_at IS NOT NULL THEN
    PERFORM mh.audit('rep_cancel', 'customer_payment', NEW.id, jsonb_build_object('uuid', OLD.rep_uuid));
  ELSIF NEW.rep_cancelled_at IS DISTINCT FROM OLD.rep_cancelled_at THEN
    RAISE EXCEPTION 'la cancelación del REP no se revierte' USING ERRCODE = 'MH409';
  END IF;
  IF NEW.status = 'cancelled' THEN
    PERFORM mh.audit('cancel', 'customer_payment', NEW.id, jsonb_build_object(
      'amount', OLD.amount::text, 'reason', NEW.cancel_reason));
  END IF;
  NEW.row_version := OLD.row_version + 1;
  RETURN NEW;
END $$;
CREATE TRIGGER customer_payments_guard BEFORE INSERT OR UPDATE ON mh.customer_payments
  FOR EACH ROW EXECUTE FUNCTION mh.customer_payments_guard();

CREATE TABLE mh.payment_allocations (
  company_id      uuid NOT NULL REFERENCES mh.companies(id),
  id              uuid NOT NULL DEFAULT gen_random_uuid(),
  payment_id      uuid NOT NULL,
  invoice_id      uuid NOT NULL,
  amount          mh.money_amount NOT NULL CHECK (amount > 0),     -- ImpPagado
  num_parcialidad integer NOT NULL CHECK (num_parcialidad > 0),
  saldo_anterior  mh.money_amount NOT NULL,
  saldo_insoluto  mh.money_amount NOT NULL CHECK (saldo_insoluto >= 0),
  created_at      timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (company_id, id),
  UNIQUE (company_id, payment_id, invoice_id),
  FOREIGN KEY (company_id, payment_id) REFERENCES mh.customer_payments(company_id, id),
  FOREIGN KEY (company_id, invoice_id) REFERENCES mh.invoices(company_id, id),
  CHECK (saldo_insoluto = saldo_anterior - amount)
);
CREATE INDEX pa_invoice_idx ON mh.payment_allocations (company_id, invoice_id);

CREATE FUNCTION mh.payment_allocations_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE p record; inv record; pagado numeric; n int; usado numeric;
BEGIN
  IF TG_OP <> 'INSERT' THEN
    RAISE EXCEPTION 'una aplicación de cobro no se edita: cancela el cobro' USING ERRCODE = 'MH409';
  END IF;
  SELECT * INTO p FROM mh.customer_payments
   WHERE company_id = NEW.company_id AND id = NEW.payment_id FOR UPDATE;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'cobro inexistente' USING ERRCODE = 'MH422';
  END IF;
  IF p.status <> 'active' OR p.rep_uuid IS NOT NULL THEN
    RAISE EXCEPTION 'el cobro ya no admite aplicaciones' USING ERRCODE = 'MH409';
  END IF;
  SELECT * INTO inv FROM mh.invoices
   WHERE company_id = NEW.company_id AND id = NEW.invoice_id FOR UPDATE;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'factura inexistente' USING ERRCODE = 'MH422';
  END IF;
  IF inv.status <> 'stamped' THEN
    RAISE EXCEPTION 'solo se cobran facturas timbradas vigentes' USING ERRCODE = 'MH409';
  END IF;
  IF inv.customer_id <> p.customer_id THEN
    RAISE EXCEPTION 'la factura es de otro cliente' USING ERRCODE = 'MH422';
  END IF;
  IF inv.currency_id <> p.currency_id THEN
    RAISE EXCEPTION 'cobro en % a factura en %: aún no soportado', p.currency_id, inv.currency_id
      USING ERRCODE = 'MH422';
  END IF;
  SELECT coalesce(sum(a.amount), 0), count(*) INTO pagado, n
    FROM mh.payment_allocations a
    JOIN mh.customer_payments cp ON cp.company_id = a.company_id AND cp.id = a.payment_id
   WHERE a.company_id = NEW.company_id AND a.invoice_id = NEW.invoice_id AND cp.status = 'active';
  NEW.saldo_anterior := inv.total - pagado;
  NEW.num_parcialidad := n + 1;
  IF NEW.amount > NEW.saldo_anterior THEN
    RAISE EXCEPTION 'el importe % excede el saldo % de %', NEW.amount, NEW.saldo_anterior,
      inv.serie || coalesce(inv.folio::text, '') USING ERRCODE = 'MH422';
  END IF;
  NEW.saldo_insoluto := NEW.saldo_anterior - NEW.amount;
  SELECT coalesce(sum(amount), 0) INTO usado FROM mh.payment_allocations
   WHERE company_id = NEW.company_id AND payment_id = NEW.payment_id;
  IF usado + NEW.amount > p.amount THEN
    RAISE EXCEPTION 'las aplicaciones exceden el monto del cobro' USING ERRCODE = 'MH422';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER payment_allocations_guard BEFORE INSERT OR UPDATE OR DELETE ON mh.payment_allocations
  FOR EACH ROW EXECUTE FUNCTION mh.payment_allocations_guard();

-- ---------------------------------------------------------------------
-- Vistas
-- ---------------------------------------------------------------------
-- Saldo de cada factura (cobros vigentes).
CREATE VIEW mh.invoice_balances WITH (security_invoker = true) AS
SELECT i.company_id, i.id AS invoice_id,
       coalesce(sum(a.amount) FILTER (WHERE p.status = 'active'), 0) AS pagado,
       i.total - coalesce(sum(a.amount) FILTER (WHERE p.status = 'active'), 0) AS saldo
FROM mh.invoices i
LEFT JOIN mh.payment_allocations a ON a.company_id = i.company_id AND a.invoice_id = i.id
LEFT JOIN mh.customer_payments p ON p.company_id = a.company_id AND p.id = a.payment_id
GROUP BY i.company_id, i.id, i.total;

-- REP pendientes: cobros vigentes con facturas PPD y sin REP timbrado.
-- Plazo: a más tardar el día 5 del mes siguiente al pago (RMF 2.7.1.32).
-- Mes del pago en hora del centro de México (UTC-6, sin horario de verano).
CREATE VIEW mh.payment_rep_status WITH (security_invoker = true) AS
SELECT p.company_id, p.id AS payment_id,
       bool_or(i.metodo_pago = 'PPD') AS rep_required,
       (date_trunc('month', (p.paid_at AT TIME ZONE 'UTC') - interval '6 hours')
          + interval '1 month' + interval '4 days')::date AS rep_due_on
FROM mh.customer_payments p
LEFT JOIN mh.payment_allocations a ON a.company_id = p.company_id AND a.payment_id = p.id
LEFT JOIN mh.invoices i ON i.company_id = a.company_id AND i.id = a.invoice_id
GROUP BY p.company_id, p.id, p.paid_at;

-- Rentabilidad: se agregan facturado y cobrado (sin IVA, en MXN) y el saldo
-- por cobrar (con IVA). CREATE OR REPLACE solo agrega columnas al final.
CREATE OR REPLACE VIEW mh.project_profitability WITH (security_invoker = true) AS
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
), billed AS (
  SELECT i.company_id, i.project_id,
         sum(i.subtotal * i.tipo_cambio) AS facturado,
         sum(b.pagado * i.subtotal / nullif(i.total, 0) * i.tipo_cambio) AS cobrado,
         sum(b.saldo * i.tipo_cambio) AS por_cobrar
  FROM mh.invoices i
  JOIN mh.invoice_balances b ON b.company_id = i.company_id AND b.invoice_id = i.id
  WHERE i.project_id IS NOT NULL AND i.status IN ('stamped', 'cancel_pending')
  GROUP BY 1, 2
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
       coalesce(x.oc_otra_moneda, 0)                           AS oc_otra_moneda,
       round(coalesce(bi.facturado, 0), 2)                     AS facturado,
       round(coalesce(bi.cobrado, 0), 2)                       AS cobrado,
       round(coalesce(bi.por_cobrar, 0), 2)                    AS por_cobrar
FROM mh.projects p
LEFT JOIN mh.sales_orders so ON so.company_id = p.company_id AND so.id = p.sales_order_id
LEFT JOIN cost c       ON c.company_id = p.company_id AND c.project_id = p.id
LEFT JOIN committed cm ON cm.company_id = p.company_id AND cm.project_id = p.id
LEFT JOIN excluded x   ON x.company_id = p.company_id AND x.project_id = p.id
LEFT JOIN budget b     ON b.company_id = p.company_id AND b.project_id = p.id
LEFT JOIN billed bi    ON bi.company_id = p.company_id AND bi.project_id = p.id;

-- ---------------------------------------------------------------------
-- RLS
-- ---------------------------------------------------------------------
DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['invoices', 'invoice_lines', 'customer_payments', 'payment_allocations'] LOOP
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

GRANT SELECT, INSERT ON mh.invoices, mh.invoice_lines, mh.customer_payments, mh.payment_allocations
  TO mh_app_rw;
GRANT UPDATE (folio, status, issued_at, cfdi_uuid, stamp_mode, xml, cancel_motivo, cancel_replacement_uuid)
  ON mh.invoices TO mh_app_rw;
GRANT UPDATE (status, rep_folio, rep_uuid, rep_stamp_mode, rep_issued_at, rep_xml, rep_cancelled_at,
              cancelled_at, cancel_reason)
  ON mh.customer_payments TO mh_app_rw;
GRANT SELECT ON mh.invoice_balances, mh.payment_rep_status, mh.project_profitability TO mh_app_rw;
GRANT EXECUTE ON FUNCTION mh.sat_regimen_ok(text, text), mh.sat_uso_ok(text, text),
  mh.sat_forma_pago_ok(text), mh.sat_nombre_ok(text), mh.invoice_is_live(text) TO mh_app_rw;

COMMIT;
