-- no-transaction
-- =====================================================================
-- MH Nexus · 005_nexus_only_costs.sql
-- Regla de MH: la Explosión de Insumos y la rentabilidad cuentan SOLO
-- compras y gastos registrados en Nexus. Los movimientos de almacén no
-- pueden venir de otros sistemas (los eventos de contrataciones-mh quedan
-- únicamente en la bandeja de conectores como registro).
-- =====================================================================

BEGIN;
SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, pg_catalog;

ALTER TABLE mh.stock_movements DROP CONSTRAINT stock_movements_external_ref_required;
ALTER TABLE mh.stock_movements DROP CONSTRAINT stock_movements_source_system_check;
ALTER TABLE mh.stock_movements ADD CONSTRAINT stock_movements_source_system_check
  CHECK (source_system = 'manual');

COMMIT;
