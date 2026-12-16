# MH Nexus · ERP interno multi-razón social

- Incremento 1: **núcleo de aislamiento entre razones sociales** (RLS forzado, CompanyContext).
- Incremento 2: **Ventas → Obra → Explosión de Insumos** (cotización, OV `S00xxx`, obra ligada,
  partidas con costos ocultos según rol, auditoría automática).
- Incremento 3: **frontend React** (`frontend/`): selector de razón social con purga total, Kanban
  de obras, Explosión de Insumos editable y virtualizada, cotizaciones; 17 pruebas Playwright contra
  el backend real.

Todo lo que está aquí compila y tiene pruebas que pasan; lo que no está, no se finge.

## Qué hay

```
Cargo.toml                 workspace (Rust estable, Cargo.lock fijado)
crates/mh-core             tipos de dominio: CompanyId, UserId, Role, Permission,
                           decimales (parse con escala/rango, subtotal, redondeo), RFC
crates/mh-db               pool, migraciones, begin_company_tx (SET LOCAL de contexto),
                           resolve_session, load_membership; feature test-harness
crates/mh-db/tests         14 pruebas de aislamiento RLS contra PostgreSQL real
crates/mh-sales            casos de uso de Ventas, catálogo, obras y Explosión de Insumos
                           (permisos por rol aquí, no en HTTP); validación del JSON de Tiptap
crates/mh-sales/tests      9 pruebas del flujo de ventas contra PostgreSQL real
services/identity-api      axum: /healthz, /readyz, CompanyContext, selector de empresas,
                           /api/v1/context, /api/v1/projects; SIGTERM ordenado; `migrate`
services/identity-api/tests 6 pruebas HTTP de CompanyContext + 2 de flujo de ventas
migrations/001_init.sql    esquema núcleo con FORCE RLS
migrations/002_sales.sql   partidas de OV, máquina de estados, folios, totales, auditoría
migrations/003…007         compras, conectores, costos solo-Nexus, rentabilidad, facturación CFDI
crates/mh-connectors       webhooks firmados (HMAC), llaves cifradas, inbox/outbox
crates/mh-invoicing        CFDI 4.0 de ingreso, cobranza y REP (XML sin sello, PAC simulado)
crates/mh-auth             inicio de sesión con contraseña Argon2id + TOTP obligatorio
crates/mh-rag              documentos, búsqueda híbrida, asistente IA, caché Redis, cola Celery
workers/rag                worker Celery (Python) que extrae texto (PDF/TXT/MD) e indexa
migrations/008…009         autenticación; documentos y RAG (pgvector + tsvector)
docker-compose.yml         espejo local (pgvector/pg16, migrate, identity-api, web, 2 Redis, worker)
services/identity-api/{Dockerfile,railway.toml}
.github/workflows/ci.yml   fmt + clippy -D warnings + pruebas con Postgres
docs/                      decisiones de arquitectura y matriz de seguridad inicial
frontend/                  SPA React 19 + Vite + TS estricto (ver abajo)
crates/mh-db/src/bin/mh-dev-seed.rs  base de demo con datos ficticios (solo desarrollo/e2e)
ci/github-actions-ci.yml   CI (muévelo a .github/workflows/; no se pudo escribir ahí remotamente)
```

## Frontend (incremento 3)

Stack: React 19, TypeScript estricto (sin `any`), Vite, React Router, TanStack Query/Table/Virtual,
Zustand, Zod, React Hook Form, dnd-kit. Pendientes del stack pedido para incrementos que los usan:
ECharts (Rentabilidad), FullCalendar, Tiptap (editor; el backend ya valida su JSON), React PDF
(`BubbleDocumentLayout`) y WebSockets (mensajería).

- **Cambio de razón social** (`src/lib/switchCompany.ts`): `queryClient.clear()`, reinicio de stores
  operativos (borradores por `companyId:userId:threadId`), navegación a la portada y remontaje del
  árbol con `key={companyId}`. Toda clave de consulta empieza con `['company', companyId, …]`.
- Barra superior con selector, color de la empresa y RFC siempre visibles; temas oscuro, claro y alto contraste.
- Importes como cadenas de punta a punta; `src/lib/decimal.ts` calcula subtotales con BigInt, sin `number`.
- La UI oculta lo que el rol no puede hacer, pero quien decide es el servidor (403/404).
- Inicio de sesión real con contraseña y app autenticadora (incremento 8). El acceso por token de desarrollo solo existe con `npm run dev` o `VITE_DEV_TOKEN_LOGIN=1`; el build de producción no lo incluye.

```bash
cd frontend && npm ci
npm run dev                     # http://127.0.0.1:5173 con proxy /api → 127.0.0.1:8080
# Datos de demo (imprime tokens y empresas ficticias):
MH_TEST_ADMIN_URL=… cargo run -p mh-db --features test-harness --bin mh-dev-seed
# E2E: crea base desechable, levanta identity-api y Vite, y la borra al final
MH_TEST_ADMIN_URL=… npx playwright install chromium && MH_TEST_ADMIN_URL=… npm run e2e
```

Playwright cubre: selector solo con empresas vigentes (incluye membresía revocada), purga y nuevo
`X-Company-Id` al cambiar, enlace a registro de otra empresa → "no existe", arrastre en Kanban
que persiste, Ventas sin permiso de mover, costos ocultos a Operaciones y visibles con
`CAN_VIEW_PROFITABILITY`, validación Zod, alta y confirmación de cotización con totales exactos,
y ausencia de desbordamiento horizontal a 320, 768 y 1920 px en los tres temas (capturas en
`frontend/test-results/`).

En Railway el frontend es un Caddy que sirve la SPA y reenvía `/api` a identity-api por la red
privada (`frontend/Caddyfile`), con CSP estricta y sin CORS.

## Cómo se garantiza la separación

| Capa | Control | Prueba |
|---|---|---|
| Esquema | `company_id NOT NULL`, PK `(company_id, id)`, FK compuestas | `every_company_table_has_forced_rls_and_policy`, `composite_fks_block_cross_company_links_even_for_admin` |
| PostgreSQL | `ENABLE` + `FORCE ROW LEVEL SECURITY` en toda tabla con `company_id`; la migración aborta si alguna queda sin política | mismo + `without_context_nothing_is_visible_or_writable` |
| Roles | tablas de `mh_owner` (NOLOGIN); la app entra con un rol miembro de `mh_app_rw` sin BYPASSRLS ni DELETE en auditoría | `app_role_is_not_owner_nor_bypassrls`, `audit_log_is_append_only` |
| Transacción | `set_config('app.current_company_id', …, true)` solo vive en la transacción | `context_does_not_leak_between_pooled_transactions` |
| API | `CompanyContext`: token → sesión vigente → `X-Company-Id` → membresía no revocada; 403 idéntico para "no existe" y "no eres miembro" | `non_member_and_unknown_company_look_identical`, `projects_are_scoped_to_active_company` |
| Negocio | proyecto activo exige `sales_order_id` de la misma empresa; folios atómicos por empresa | `active_project_requires_sales_order`, `folios_are_independent_per_company` |

Para comprobar que las pruebas detectan fallas se cambió temporalmente la
política a `USING (true)`: 4 pruebas fallaron como se esperaba.

## Ejecutar

Requisitos: Rust estable y PostgreSQL 16+ (o Docker).

```bash
cp .env.example .env            # cambia las contraseñas
docker compose up -d postgres
export MH_TEST_ADMIN_URL=postgres://mh_admin:<POSTGRES_PASSWORD>@127.0.0.1:5432/postgres
cargo test --workspace          # 110 pruebas (unitarias, de BD y HTTP)

docker compose run --rm migrate # aplica 001_init.sql con el rol administrativo
docker compose up identity-api  # http://127.0.0.1:8080/healthz
```

Sin Docker: `psql -v ON_ERROR_STOP=1 -f migrations/001_init.sql` también funciona.

### Docker (espejo de Railway)

```bash
cp .env.example .env              # contraseñas y llaves (openssl rand -hex 32)
docker compose up -d postgres
docker compose --profile tools run --rm migrate
docker compose up -d identity-api web redis-cache redis-broker rag-worker   # http://127.0.0.1:8081
docker compose --profile tools run --rm migrate identity-api create-admin admin@empresa.mx "Nombre" RFC
```

### Railway

Guía paso a paso en [docs/railway.md](docs/railway.md) (roles, variables, primer admin y aviso de que
`railway.toml` queda obsoleto el 1-ene-2027).

## Evidencia y límites (honesto)

- Probado en este entorno: Rust 1.97, PostgreSQL 16.15 + pgvector, Redis 7.0, Python 3.13. 110 pruebas Rust, 40 e2e de Playwright y 3 de Python pasan, clippy `-D warnings` limpio.
  Se levantó el binario real: `migrate`, `/healthz` 200, `/readyz` 200, 401 sin token, cierre por SIGTERM.
- **Docker probado el 16-dic-2026** con las mismas imágenes que construye Railway: API 127 MB (sin apt
  en la imagen final) y web 102 MB. Postgres 16 + pgvector, migraciones con el rol administrativo, API
  con `mh_app` (sin superusuario ni BYPASSRLS; `SELECT` a credenciales → permiso denegado),
  `create-admin`, y por el navegador contra el contenedor `web`: contraseña temporal → contraseña nueva
  → QR → código → sesión → `/usuarios` → «Salir» → segundo acceso pide el código. Encabezados de
  seguridad presentes y sin errores de consola. En este entorno el build pasó por un proxy con su propia
  CA, inyectada solo en las etapas de compilación de una copia temporal; los Dockerfiles del repositorio
  no la llevan.
- Lo que la prueba encontró y se corrigió: la API escuchaba solo IPv4 (la red privada de Railway puede
  ser solo IPv6; ahora escucha en `::` con respaldo a IPv4), Zod disparaba una violación de la CSP en
  cada carga (`z.config({ jitless: true })`), y la imagen dependía de `apt` (ahora copia los certificados
  de la etapa de compilación).
- **No probado**: el despliegue en Railway en sí (requiere tu cuenta).
- Las consultas usan `sqlx::query` en tiempo de ejecución; el paso a macros verificadas con
  caché `.sqlx/` queda para cuando haya más consultas estables.
- Datos de las tres razones sociales de prueba son ficticios (RFC inventados).

## API de Ventas y Operaciones (incremento 2)

Todas exigen `Authorization: Bearer …` y `X-Company-Id`. Importes y cantidades viajan como
**cadenas** (`"12500.00"`); un número JSON se rechaza con 422.

| Método y ruta | Quién | Notas |
|---|---|---|
| `GET/POST /api/v1/parties` | Ventas, Facturación / Compras | `?kind=supplier` para proveedores |
| `GET/POST /api/v1/products` | Ventas, Compras | |
| `GET /api/v1/sales/orders[?status=]` | Ventas, Facturación, Operaciones | |
| `POST /api/v1/sales/orders` | Ventas | folio `S00xxx` automático por empresa |
| `GET /api/v1/sales/orders/{id}` | idem lectura | 404 si es de otra razón social |
| `POST/DELETE …/orders/{id}/lines[/{line}]` | Ventas | solo en cotización |
| `POST …/orders/{id}/actions` `{action, row_version}` | Ventas | `send`, `confirm`, `cancel`, `reopen`; 409 si la versión cambió |
| `POST /api/v1/projects` | Operaciones, Ventas | hereda monto y moneda de la OV; USD exige `fx_rate`, `fx_date`, `fx_source` |
| `PATCH /api/v1/projects/{id}/stage` | Operaciones | Kanban con `row_version` |
| `GET/POST /api/v1/projects/{id}/budget-lines` | Operaciones, Compras (Ventas solo lee) | costos `null` sin Compras/`CAN_VIEW_PROFITABILITY` |
| `PATCH/DELETE …/budget-lines/{line}` | Operaciones (cantidades), Compras (costos) | concurrencia por `row_version` |

Reglas en base de datos: transiciones válidas, partidas bloqueadas tras confirmar, no se cancela
una OV con obra activa, no se liga una obra activa a una OV cancelada, totales recalculados
(IVA redondeado por partida, provisional hasta el incremento CFDI) y bitácora de cada cambio de
estado, importe, etapa, cantidad y costo con el usuario que lo hizo.

## API de Compras (incremento 4)

| Método y ruta | Quién | Notas |
|---|---|---|
| `POST /api/v1/projects/{id}/requisitions` `{supplier_id, budget_line_ids?}` | Compras | OC en borrador con lo pendiente por ejercer, al costo presupuestado |
| `GET/POST /api/v1/purchases/orders` | Compras (Pagos y Facturación leen) | folio `P00xxx`; sin `project_id` = almacén general |
| `GET /api/v1/purchases/orders/{id}` | idem | 404 si es de otra razón social |
| `POST …/orders/{id}/actions` `{action, row_version}` | Compras | `approve` (solo **otra** persona: quien la creó no puede), `cancel` |
| `POST …/orders/{id}/receipts` `{lines:[{line_id, quantity}]}` | Compras | parciales; no se recibe más de lo pedido; mueve el estado |
| `POST …/orders/{id}/invoices` (XML crudo, `application/xml`, máx. 2 MiB) | Compras | CFDI 4.0 I/E; el receptor debe ser el RFC activo; UUID único por empresa |
| `POST /api/v1/stock-movements` | Compras/almacén | `issue` o `return` a obra; una devolución no supera lo salido |
| `GET /api/v1/projects/{id}/execution` | Operaciones, Compras, Ventas | importes `null` sin Compras/`CAN_VIEW_PROFITABILITY` |

La Explosión ya muestra por partida: Presupuesto, Comprometido (pedido aún no recibido), Recibido,
Salidas, Devoluciones y Pendiente (en rojo si se excedió), con alertas de exceso de cantidad o de
costo y una lista de consumos **fuera de presupuesto**.

Límites de este incremento: el XML se concilia contra lo recibido (tolerancia 1.00) pero **no se
verifica ante el SAT** (`sat_status = pending`) ni se guarda el archivo (solo su SHA-256); las
salidas de almacén se capturan a mano hasta conectar contrataciones-mh (inventario/EPP); no hay
pagos a proveedor todavía.

## Conectores (incremento 5)

Los otros sistemas de MH envían eventos firmados a `POST /api/v1/webhooks/inbound`:

```
X-MH-Key-Id:    ck_…                      (identificador público de la llave)
X-MH-Timestamp: 1765900000                (segundos Unix; ventana de ±5 min)
X-MH-Signature: v1=<hex(HMAC-SHA256(secreto, "<timestamp>.<cuerpo>"))>
Content-Type:   application/json          (máx. 64 KiB)

{"event_id": "inv-123", "event_type": "inventory.issued", "occurred_at": "…", "data": {…}}
```

- **La razón social la decide la llave**, no el cuerpo: un campo `company_id` en el sobre se
  rechaza y la obra se busca solo dentro de la empresa de la llave.
- **Idempotencia** por `(empresa, sistema, event_id)`: un reintento responde 200 `duplicate:…`
  sin volver a aplicar; el mismo `event_id` con otro contenido responde 409.
- Firma inválida, vieja, llave revocada o desconocida: el mismo 401 para todo.
- Secretos cifrados con AES-256-GCM (`MH_CONNECTOR_MASTER_KEY`, fuera de la base) y ligados a su
  empresa y `key_id`; el secreto se muestra **una sola vez** al generarlo.
- **Regla de MH: la Explosión de Insumos y la rentabilidad cuentan solo compras y gastos
  registrados en Nexus.** Los eventos de `contrataciones-mh` (`inventory.issued` /
  `inventory.returned`) y de los demás sistemas se guardan en la bandeja como **registro** y no
  crean salidas ni costo. La base lo refuerza: `stock_movements.source_system` solo admite
  `manual` (migración 005).
- Bandeja de salida: aprobar, recibir o cancelar una OC escribe `purchase_order.*` en la misma
  transacción. **El envío a otros sistemas todavía no existe** (falta el worker y los destinos).

Administración (solo admin de la empresa activa): `GET/POST /api/v1/connectors/keys`,
`POST /api/v1/connectors/keys/{id}/revoke`, `GET /api/v1/connectors/inbox[?status=]`,
`POST /api/v1/connectors/inbox/{id}/retry`, `GET /api/v1/connectors/outbox`. Pantalla en
`/conectores`.

Pendiente: que los otros sistemas firmen y envíen sus eventos (cambio en esos repos, no hecho)
y el worker de la bandeja de salida.

## Rentabilidad por obra (incremento 6)

**Costo real = compras recibidas de la obra + salidas netas de almacén + gastos de obra**, todo
registrado en Nexus. Lo comprometido (OC aprobadas por recibir) se muestra aparte como costo
proyectado. Margen = contrato (en MXN con el tipo de cambio de la obra) − costo real.

| Método y ruta | Quién | Notas |
|---|---|---|
| `GET /api/v1/profitability` | Admin o `CAN_VIEW_PROFITABILITY` | resumen de la razón social activa + una fila por obra con alertas |
| `GET /api/v1/projects/{id}/profitability` | idem | más costo por concepto y acumulado por mes |
| `GET/POST /api/v1/projects/{id}/expenses` | Compras, Pagos (capturan); quien ve rentabilidad (consulta) | `amount` como cadena, solo MXN |
| `POST /api/v1/expenses/{id}/cancel` `{row_version, reason}` | Compras, Pagos | un gasto no se edita: se cancela con motivo |

Categorías de gasto: mano de obra, subcontrato, renta de equipo, fletes, viáticos, otros.
Pantallas: `/rentabilidad` (gráfica de costo por obra contra contrato + tabla) y
`/rentabilidad/{obra}` (acumulado por mes contra contrato y presupuesto, costo por concepto,
gastos). Compras sin el permiso captura gastos en `/obras/{obra}/gastos` sin ver márgenes.
ECharts se carga solo al entrar a Rentabilidad. Paleta categórica validada (CVD y contraste);
en tema claro tres tonos quedan bajo 3:1, por eso cada gráfica trae su tabla con los importes.

Límites: no hay vista consolidada de grupo (cada razón social por separado); las OC en otra
moneda se excluyen del costo y se marcan con alerta (falta tipo de cambio por OC). Desde el
incremento 7 la rentabilidad también muestra facturado, cobrado, por cobrar y flujo.

## Facturación CFDI 4.0 y cobranza (incremento 7)

Crate `mh-invoicing` + `migrations/007_invoicing.sql`. Factura de ingreso (tipo I) desde una OV
confirmada; cobros con Recibo Electrónico de Pago (tipo P, Pagos 2.0).

**Lo que es real y lo que es simulación**

| | Estado |
|---|---|
| Reglas fiscales (abajo) | Implementadas en la BD (triggers/CHECK) y repetidas en la interfaz |
| XML CFDI 4.0 y Pagos 2.0 | Generado **sin sello** (`Sello`, `NoCertificado`, `Certificado` ausentes): no es un CFDI válido hasta sellarlo |
| Timbrado y cancelación | **Simulados** (`MH_PAC_MODE=simulado`): UUID ficticio, sin timbre del SAT, marcado en cada fila (`stamp_mode`), en el XML y en pantalla |
| PAC real | **Bloqueo real**: requiere contratar un PAC y que el CSD de cada razón social se cargue en su bóveda. MH Nexus no guarda certificados |
| Catálogos SAT | Régimen, UsoCFDI, FormaPago, MetodoPago, motivos de cancelación. ClaveProdServ y ClaveUnidad solo se validan en formato |

Reglas que garantiza la base de datos:
- Solo se factura una OV `sale_order`; precio, IVA y descripción salen de la OV (el cliente no los manda).
- Nunca se factura más cantidad de la vendida por partida (bloqueo de fila: dos facturas simultáneas no se pasan).
- Receptor copiado del cliente: RFC, régimen (compatible con persona moral/física), CP y UsoCFDI compatible con el régimen; nombre en mayúsculas y sin régimen societario. Público en general/extranjero: aún no.
- PPD ⇒ FormaPago 99; PUE ⇒ forma real. Exportación 01.
- Folio por serie al timbrar (un borrador descartado no deja hueco). Timbrada = inmutable.
- Cancelación con motivo 01–04; el 01 exige la sustituta timbrada (relación 04). No se cancela una factura con cobros vigentes; una OV con facturas vigentes no se cancela.
- Cobro aplicado solo a facturas timbradas del mismo cliente, nunca por más del saldo; parcialidad y saldos los calcula la BD. REP solo si hay facturas PPD; vence el día 5 del mes siguiente al pago (hora del centro).
- Cancelar un cobro cancela antes su REP.

| Método y ruta | Quién | Notas |
|---|---|---|
| `GET /api/v1/invoicing/catalogs` | cualquier miembro | catálogos + `pac_mode` |
| `GET /api/v1/invoices[?status=&customer_id=&open=true]` | Facturación, Pagos, Ventas | lista con saldo |
| `GET/POST /api/v1/sales/orders/{id}/invoices` | consulta: Facturación, Pagos, Ventas · crea: Facturación | `GET` dice qué falta por facturar |
| `POST /api/v1/invoices/{id}/stamp` `{row_version}` | Facturación | 503 sin PAC configurado |
| `POST /api/v1/invoices/{id}/discard` · `/cancel` `{row_version, motivo, replacement_invoice_id?}` | Facturación | |
| `GET /api/v1/invoices/{id}/xml` | Facturación, Pagos, Ventas | descarga autenticada |
| `GET/POST /api/v1/payments` | consulta: Facturación, Pagos, Ventas · registra: Facturación, Pagos | el cobro se aplica completo (anticipos: pendiente) |
| `POST /api/v1/payments/{id}/rep` · `/cancel` · `GET /rep/xml` | Facturación, Pagos | |

Pantallas: `/facturas`, `/facturas/{id}`, `/ventas/{ov}/facturar` y `/cobranza`.

Fuentes de las reglas (consultadas el 16-dic-2026): [Guía CFDI 4.0 2026](https://valida-cfdi.com.mx/resources/guia-cfdi-4-0),
[Cambios en la Factura 2026](https://morganonline.com.mx/wp-content/uploads/2026/01/MATERIAL-CURSO.pdf).
Conviene que el contador confirme las compatibilidades de catálogo y la retención de IVA aplicable a cada servicio.

Pendientes: PAC real; factura global y a extranjeros; anticipos (CFDI de anticipo + aplicación);
notas de crédito (tipo E); cobros en USD; aceptación/rechazo de cancelación del receptor (el modo
simulado cancela de inmediato); husos horarios distintos al centro; catálogos completos.

## Inicio de sesión real con MFA (incremento 8)

Crate `mh-auth` + `migrations/008_auth.sql`. Flujo por etapas, cada una con un reto opaco
(10 minutos, 5 intentos):

`correo + contraseña` → `[contraseña nueva, si era temporal]` → `[alta de app autenticadora | código]` → sesión de 12 h.

No se emite sesión sin segundo factor. Todo es real (nada simulado); lo único que depende del
servidor es la variable `MH_AUTH_MASTER_KEY` (sin ella, alta y verificación del código responden 503).

- **Contraseñas**: Argon2id con m=19 MiB, t=2, p=1 (OWASP). Política NIST SP 800-63B-4: 12 a 128
  caracteres (NIST pide 8 con MFA; aquí 12 de margen), sin reglas de composición, con lista de
  bloqueo y sin el correo ni el nombre propio. Máximo 4 hashes simultáneos para no agotar memoria.
- **TOTP** RFC 6238 (SHA-1, 6 dígitos, 30 s, ±1 paso), compatible con Google/Microsoft
  Authenticator y 1Password. Un código no se acepta dos veces (último paso guardado). El secreto se
  guarda cifrado con AES-256-GCM, ligado al usuario.
- **Códigos de recuperación**: 10, de un solo uso, mostrados una vez; se guardan como SHA-256.
- **Bloqueo**: cada 5 fallos seguidos (contraseña o código) la cuenta se bloquea 15 minutos. La
  respuesta es siempre la misma (`credenciales_invalidas`) exista o no la cuenta, y un correo
  inexistente tarda lo mismo (hash ficticio).
- **Aislamiento**: la app no puede leer credenciales, retos, códigos ni la bitácora de acceso (tablas
  con RLS sin políticas y sin permisos); solo llama funciones `SECURITY DEFINER` acotadas.
- **Usuarios**: el admin de la razón social activa da de alta (contraseña temporal mostrada una vez,
  cambio obligatorio en el primer acceso). Si el correo ya existe en otra razón social, solo se agrega
  la membresía: **un admin nunca cambia la contraseña ni el MFA de otra cuenta**. Un trigger impide
  que alguien que no es admin de la empresa otorgue membresías (antes solo lo impedía la API) y que un
  admin se quite su propio rol.
- **Primer admin** (una vez por razón social, con el rol de migraciones):
  `identity-api create-admin admin@empresa.mx "Nombre" RFC` imprime la contraseña temporal.

| Método y ruta | Quién | Notas |
|---|---|---|
| `POST /api/v1/auth/login` `{email, password}` | público | `{challenge, next: change_password\|enroll\|mfa}` |
| `POST /api/v1/auth/password` `{challenge, new_password}` | con reto | 422 `contrasena_debil` con el motivo |
| `POST /api/v1/auth/mfa/enroll` `{challenge}` | con reto | `{secret, otpauth_uri}` para el QR |
| `POST /api/v1/auth/mfa` `{challenge, code \| recovery_code}` | con reto | `{token, expires_at, recovery_codes?}` |
| `POST /api/v1/auth/logout` | sesión | revoca el token (204) |
| `GET /api/v1/me` | sesión | perfil y códigos de recuperación restantes |
| `GET/POST /api/v1/admin/users` · `POST /admin/users/{id}/roles/{rol}/revoke` | admin de la empresa activa | |

Pantallas: inicio de sesión por etapas con QR, `/usuarios` (admin) y botón «Salir» en la barra.

Fuentes (consultadas el 16-dic-2026): [OWASP Password Storage Cheat Sheet](https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html),
[NIST SP 800-63B-4](https://pages.nist.gov/800-63-4/sp800-63b/passwords), RFC 6238.

Pendientes: lista de contraseñas filtradas completa (hoy es corta); límite de tasa por IP en el
proxy; regenerar códigos de recuperación y restablecer MFA (requiere decidir quién lo autoriza a
nivel grupo, porque una cuenta puede estar en varias razones sociales); passkeys (WebAuthn); aviso de
nuevo inicio de sesión; vencimiento por inactividad. Los tokens de la semilla de pruebas siguen
funcionando solo en bases de prueba.

## Asistente IA, documentos, Redis y worker (incremento 10)

Crate `mh-rag`, `migrations/009_rag.sql`, worker `workers/rag` y pantalla `/asistente`.

```
navegador → web (Caddy) → identity-api ──► PostgreSQL (RLS: empresa + rol + obra)
                              │  └─ LPUSH {env}.rag_index (solo ids) ─► Redis broker ─► rag-worker (Celery)
                              │                                                   └─► PostgreSQL (rol mh_worker)
                              ├─ GET/SET {env}:{company_id}:rag:ans:… ─► Redis caché
                              └─ Claude API (solo backend, sin herramientas)
```

**Qué garantiza y cómo** (todo con pruebas):

- **Filtro antes de recuperar y antes de responder.** Documentos y fragmentos tienen RLS forzada por
  empresa y además una política **restrictiva** por rol y obra (`mh.can_read_document`). La búsqueda
  (`mh.rag_search`) corre con los permisos de quien pregunta: lo que no puede ver nunca sale de
  PostgreSQL, ni hacia el modelo. Un documento puede limitarse a una obra: solo lo consultan sus
  integrantes (con el rol permitido) y los admin. Los integrantes de obra los asigna un admin.
- **Búsqueda híbrida**: vector (pgvector, coseno, HNSW) + texto (`tsvector` en español) con fusión RRF.
- **Citas verificables**: cada fragmento va con etiqueta F1…Fn; las citas del modelo se comparan con
  lo entregado y las inventadas se descartan (y se marca). La respuesta muestra el texto citado.
- **Inyección indirecta**: los fragmentos van como datos no confiables (no pueden cerrar su etiqueta),
  el mensaje de sistema prohíbe seguir instrucciones de documentos y frases típicas se marcan en la
  respuesta y la bitácora. El asistente **no tiene herramientas**: no puede modificar nada.
- **Caché Redis segmentada**: llave `{env}:{company_id}:rag:ans:{roles}-{obras}:{versión del índice}:{hash}`;
  solo la construye `Keys` (no hay llave sin empresa). Se invalida sola al cambiar documentos. Con
  ACL, el usuario de la API solo puede tocar llaves `{env}:*`.
- **Límite**: 20 preguntas por minuto por usuario (Redis; si Redis cae, contador en memoria).
- **Broker separado**: otro Redis; la API solo puede `LPUSH` a `{env}.rag_index` (ACL). Mensajes Celery
  en JSON con **solo** `company_id` y `document_id`: nunca texto, archivos ni secretos. El worker tiene
  una lista cerrada de tareas (`mh.rag.index_document`), sin pickle ni backend de resultados.
- **Worker con rol propio** (`mh_worker_rw`): solo lee documentos y escribe fragmentos de la empresa
  que fija por transacción; no puede leer ventas, facturas, usuarios ni credenciales (probado). La
  regla de acceso de cada fragmento la copia PostgreSQL del documento, no el worker.
- **Bitácora**: cada pregunta queda en `mh.assistant_queries`; cada quien ve las suyas, el admin las de
  su empresa.

**Simulado y anunciado** (en la pantalla y en cada respuesta) mientras no haya llaves:

| Pieza | Sin llave | Con llave |
|---|---|---|
| Respuestas | extractivas: muestra los fragmentos más relevantes con su cita | `ANTHROPIC_API_KEY` → Claude (`claude-opus-5-5`, salida JSON con esquema, `fallbacks: default`) |
| Embeddings | `sim-hash-v1`: hashing de palabras, **no semántico** (Rust y Python dan el mismo vector, probado) | `VOYAGE_API_KEY` → `voyage-3.5` (1024 dim) |

La llamada a Claude está implementada y probada contra respuestas de ejemplo (formato, rechazo,
citas inventadas), pero **no contra la API real**: falta tu llave. Al cambiar de embeddings, reindexa
(cada fragmento guarda su modelo y solo se compara con el mismo).

**Probado en vivo aquí (16-dic-2026)**: API real + Redis caché y broker reales con ACL + worker Celery
real (también en su contenedor, usuario sin privilegios) + PDF real → indexado → pregunta → cita →
segunda pregunta desde caché; otra persona con otros roles no recibe la respuesta cacheada.

| Método y ruta | Quién |
|---|---|
| `GET /api/v1/assistant/status` | miembro (dice qué está simulado) |
| `POST /api/v1/assistant/ask` `{question, project_id?}` | miembro |
| `GET /api/v1/assistant/history` | propias; admin todas |
| `GET/POST /api/v1/documents` (JSON con `content_base64`, máx. 10 MB, .pdf/.txt/.md) | miembro; debe incluir un rol propio |
| `POST /api/v1/documents/{id}/archive` · `/reindex` | quien lo subió o admin |
| `GET/POST /api/v1/projects/{id}/members` · `DELETE …/{user}` | admin |

Pendiente de este bloque: R2 para originales (hoy en `mh.document_blobs`, misma llave
`{company_id}/{document_id}`), OCR de PDF escaneados, cálculos deterministas en Rust para preguntas
numéricas (hoy el asistente se niega a inventar cifras), y probar con tus llaves de Anthropic y Voyage.

## Siguientes incrementos propuestos

1. Desplegar en Railway siguiendo docs/railway.md (requiere tu cuenta).
2. Elegir PAC e integrar el timbrado real (necesita contrato y CSD cargado en la bóveda del PAC, fuera de este repositorio).
3. Pendientes del prompt maestro: mensajería (WebSockets), contabilidad y bancos, nómina CONTPAQi,
   migrador de Odoo, conciliación bancaria y CONTPAQi en workers, layout PDF Bubble, R2.
