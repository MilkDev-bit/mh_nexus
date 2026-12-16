# ADR 0001 · Aislamiento entre razones sociales con RLS forzado

**Estado:** aceptada (incremento 1) · **Fecha:** 2026-12-16

## Contexto
El ERP opera N razones sociales (MH Soluciones Empresariales, María José González
Velázquez, …). Mezclar datos entre ellas es un riesgo fiscal y legal; un `WHERE`
olvidado en código no puede bastar.

## Decisión
1. Una sola base con esquema `mh`. Toda tabla operativa lleva `company_id NOT NULL`,
   PK `(company_id, id)` y FK compuestas.
2. `ENABLE` + `FORCE ROW LEVEL SECURITY` con política `company_id = mh.current_company_id()`
   en USING y WITH CHECK. La función devuelve NULL sin contexto → falla cerrada.
3. Dueño de objetos `mh_owner` (NOLOGIN). La app usa un rol de login miembro de
   `mh_app_rw`: sin BYPASSRLS, sin DDL, sin DELETE/UPDATE en auditoría.
4. El contexto se fija por transacción con `set_config(…, true)` desde `mh_db::begin_company_tx`.
5. Excepciones: `users` y `sessions` son identidad global (sin `company_id`), con RLS
   por usuario y resolución mediante funciones `SECURITY DEFINER` acotadas.
   `companies` y `user_company_roles` permiten además leer **solo las filas propias del
   usuario** para el selector de empresa; la escritura sigue limitada a la empresa activa.

## Consecuencias
- Las variables de sesión presuponen que la app es de confianza (no ejecuta SQL arbitrario
  de clientes). Un atacante con SQL arbitrario en el rol de app podría cambiar el contexto;
  por eso no se expone SQL ni se usa el rol en herramientas de terceros.
- Reportes consolidados de grupo (`CAN_VIEW_GROUP_CONSOLIDATION`) se harán como una
  transacción por empresa y una suma en Rust, nunca con una política más laxa.
