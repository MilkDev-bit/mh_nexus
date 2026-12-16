# ADR 0002 · Monolito modular antes de separar servicios

**Estado:** aceptada (incremento 2) · **Fecha:** 2026-12-16

## Contexto
El prompt maestro lista ocho servicios (identity-api, operations, sales-purchases, finance-ledger,
invoicing-cfdi, connectors, messaging, documents-rag). Separarlos desde el día uno obliga a
resolver red privada, contratos, reintentos y trazas antes de tener funcionalidad.

## Decisión
Cada dominio vive en su propio crate de biblioteca con casos de uso, permisos y acceso a datos
(`mh-sales` es el primero). `identity-api` monta sus rutas. Un crate se convierte en servicio
desplegable cuando lo justifique carga, ciclo de despliegue o aislamiento de secretos; el
primero en separarse será `invoicing-cfdi` (bóveda CSD y PAC aislados).

## Consecuencias
- Un solo despliegue en Railway mientras tanto; menos superficie pública.
- La autorización vive en los crates de dominio, así que no cambia al separar.
- El propietario único de escritura por agregado se respeta por crate: solo `mh-sales` escribe
  `sales_orders` y `project_budget_lines`.
