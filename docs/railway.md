# Despliegue en Railway · paso a paso

Probado localmente con Docker (mismas imágenes que construye Railway) el 16-dic-2026:
ver «Qué se probó» al final. El despliegue en Railway en sí **no** se ha probado porque requiere
tu cuenta.

## Servicios

| Servicio | Origen | Público | Archivo de configuración |
|---|---|---|---|
| `postgres` | Plantilla **con pgvector** (la «PostgreSQL» estándar no la trae) | No | — |
| `identity-api` | Este repositorio, raíz | No (solo red privada) | `services/identity-api/railway.toml` |
| `web` | Este repositorio, directorio raíz `frontend/` | Sí (dominio) | `frontend/railway.toml` |
| `redis-cache` | Plantilla Redis de Railway | No | — |
| `redis-broker` | Otra plantilla Redis (instancia distinta) | No | — |
| `rag-worker` | Este repositorio, directorio raíz `workers/rag/` | No | `workers/rag/railway.toml` |

El navegador solo habla con `web` (Caddy): sirve la SPA y reenvía `/api/*` a
`identity-api.railway.internal:8080` por la red privada. Un solo origen: sin CORS y el token nunca
sale a otro dominio. `identity-api` escucha en `::` (IPv4 e IPv6), así funciona también en entornos
de Railway anteriores a oct-2025, donde la red privada es solo IPv6.

> **Aviso de Railway**: los archivos `railway.toml` (Config as Code) están marcados como obsoletos y
> funcionan para servicios existentes hasta el **1-ene-2027**. Para pasar a Infrastructure as Code,
> Railway genera el archivo solo: `railway config migrate` (vista previa) →
> `railway config migrate --apply` → `railway config migrate cutover` → borra los `railway.toml`.
> No se escribió `.railway/railway.ts` a mano porque no se pudo validar sin la CLI y la cuenta.

## 0. La forma más simple: Root Directory vacío en los tres servicios

Los tres servicios de este repositorio se construyen desde la **raíz** (Root Directory vacío) y solo
cambia una variable por servicio (Settings → Variables), probado con Docker el 16-dic-2026:

| Servicio | Root Directory | `RAILWAY_DOCKERFILE_PATH` |
|---|---|---|
| identity-api | vacío | `services/identity-api/Dockerfile` |
| web | vacío | `Dockerfile.web` |
| rag-worker | vacío | `Dockerfile.rag-worker` |

Después de cambiar ajustes, pulsa **Deploy** en el aviso de cambios pendientes (reintentar un
despliegue viejo reutiliza la configuración vieja). El registro debe decir que usa el Dockerfile, no
Railpack. Las secciones 2 a 4 describen la alternativa con Root Directory por carpeta.

## 1. Base de datos y roles

1. Agrega PostgreSQL **con pgvector**: en «New → Template» busca *pgvector* (por ejemplo la plantilla
   oficial basada en la imagen `pgvector/pgvector`). La migración `009_rag.sql` se detiene con un
   mensaje claro si falta la extensión. Si ya creaste la PostgreSQL estándar y está vacía, bórrala y
   crea la de pgvector; si ya tiene datos, haz un respaldo (`pg_dump`) y restáuralo en la nueva.
2. Con el usuario administrador de Postgres (Railway → postgres → Data o `psql`), crea el rol de la
   aplicación **antes** de la primera migración:

   ```sql
   CREATE ROLE mh_app_rw NOLOGIN NOSUPERUSER NOBYPASSRLS;
   CREATE ROLE mh_app LOGIN PASSWORD '<contraseña larga aleatoria>'
     NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE IN ROLE mh_app_rw;
   ```

   La contraseña nunca va en el repositorio. `mh_app` no es dueño de las tablas ni puede saltarse RLS.

3. Rol del worker de indexación (otra contraseña):

   ```sql
   CREATE ROLE mh_worker_rw NOLOGIN NOSUPERUSER NOBYPASSRLS;
   CREATE ROLE mh_worker LOGIN PASSWORD '<otra contraseña larga>'
     NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE IN ROLE mh_worker_rw;
   ```

   `mh_worker` solo puede leer documentos y escribir fragmentos (lo otorga `009_rag.sql`).

## 2. Servicio `identity-api`

- **Root Directory: vacío** (raíz del repositorio; el Dockerfile necesita `crates/` y `migrations/`).
- **Config file path: `/services/identity-api/railway.toml`**. Sin esto Railway no lee el archivo,
  usa Railpack y falla con «No start command detected» (visto el 16-dic-2026).
- Si aún así usa Railpack: variable `RAILWAY_DOCKERFILE_PATH=services/identity-api/Dockerfile`.
- Dominio público solo cuando se activen los webhooks de los otros sistemas; el navegador entra por `web`.
- Variables (todas como **sealed** / secretas):

| Variable | Valor |
|---|---|
| `DATABASE_URL` | `postgres://mh_app:<contraseña>@postgres.railway.internal:5432/railway` (rol SIN privilegios) |
| `MIGRATION_DATABASE_URL` | la URL del usuario administrador de Postgres (`${{postgres.DATABASE_URL}}`). Solo la usa el pre-deploy |
| `MH_AUTH_MASTER_KEY` | `openssl rand -hex 32`. Si se pierde, nadie puede validar su segundo factor: respáldala |
| `MH_CONNECTOR_MASTER_KEY` | `openssl rand -hex 32` (distinta). Vacía = conectores apagados |
| `MH_PAC_MODE` | vacío (timbrado apagado) o `simulado` (sin validez fiscal). No hay PAC real todavía |
| `RUST_LOG` | `info` |
| `MH_ENV` | `prod` (prefijo de llaves Redis y de la cola) |
| `REDIS_CACHE_URL` | `${{redis-cache.REDIS_URL}}` (o el usuario `api` si configuras ACL, ver §6) |
| `REDIS_BROKER_URL` | `${{redis-broker.REDIS_URL}}` (o el usuario `api` con ACL). **Debe ser otra instancia**: si coincide con la caché, la API no arranca |
| `ANTHROPIC_API_KEY` | opcional. Vacía = asistente simulado (anunciado). Nunca en `web` |
| `MH_ASSISTANT_MODEL` | opcional, por defecto `claude-opus-5-5` |
| `VOYAGE_API_KEY` | opcional. Vacía = embeddings simulados. Debe ser la **misma** en `rag-worker` |

`preDeployCommand = identity-api migrate` aplica las migraciones con el rol administrativo antes de
cada despliegue; si falla, Railway no publica la versión nueva. Healthcheck: `/readyz` (consulta la base).

## 3. Servicio `web`

- **Root Directory: `/frontend`** (la carpeta, no `frontend/Dockerfile`: con el archivo Railway falla
  con «railpack.json: not a directory»). Railway detecta `frontend/Dockerfile` solo.
- **Config file path: `/frontend/railway.toml`**.
- Genera un dominio público (Settings → Networking).
- Variable opcional `API_INTERNAL_URL` (por defecto `http://identity-api.railway.internal:8080`;
  cámbiala si nombras distinto el servicio).
- No definas `VITE_DEV_TOKEN_LOGIN`: el build de producción no trae el acceso por token.

## 4. Redis y worker de indexación

1. Agrega dos Redis (plantilla Redis de Railway) y nómbralos `redis-cache` y `redis-broker`. No les
   generes dominio público. La red privada de Railway ya va cifrada (WireGuard), por eso la URL es
   `redis://`; si algún día usas un Redis externo, usa `rediss://` (TLS, soportado).
2. Servicio `rag-worker` desde este repositorio:
   - **Root Directory: `/workers/rag`**, **Config file path: `/workers/rag/railway.toml`**.
   - Variables (secretas):

| Variable | Valor |
|---|---|
| `WORKER_DATABASE_URL` | `postgres://mh_worker:<contraseña>@postgres.railway.internal:5432/railway` |
| `REDIS_BROKER_URL` | `${{redis-broker.REDIS_URL}}` (o el usuario `worker` con ACL) |
| `MH_ENV` | `prod` (el mismo de `identity-api`) |
| `VOYAGE_API_KEY` | igual que en `identity-api`, o vacía en ambos |

   El worker no necesita `ANTHROPIC_API_KEY` ni ninguna otra llave del ERP.
3. Comprueba: sube un `.txt` en `/asistente`; en segundos debe pasar a «Listo». Si queda «Pendiente»,
   revisa los logs de `rag-worker`.

### Originales en Cloudflare R2 (opcional, recomendado en producción)

1. En Cloudflare crea un bucket privado (sin acceso público), por ejemplo `mh-nexus-docs`.
2. Crea dos tokens de API de R2 limitados a ese bucket:
   - **Object Read & Write** → variables de `identity-api`;
   - **Object Read only** → variables de `rag-worker`.
3. En ambos servicios: `R2_ENDPOINT=https://<id-de-cuenta>.r2.cloudflarestorage.com`, `R2_BUCKET`,
   `R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY` (cada uno con su token).
4. Sin estas variables los originales se guardan en Postgres. Pon las cuatro o ninguna: si faltan
   algunas, la API no arranca. Los documentos ya subidos siguen leyéndose de donde se guardaron.

La imagen del worker instala Tesseract para el OCR; no requiere configuración.

## 5. Primer administrador (una vez por razón social)

1. Da de alta las razones sociales en `mh.companies` (hoy por SQL con el rol administrativo; la
   pantalla de alta de empresas es un pendiente).
2. En Railway → identity-api → ⋯ → Shell (o `railway ssh`), con `MIGRATION_DATABASE_URL` disponible:

   ```bash
   identity-api create-admin admin@tuempresa.mx "Nombre Apellido" RFC_DE_LA_EMPRESA
   ```

   Imprime una contraseña temporal **una sola vez**. Entrégala en persona. Al entrar, la persona la
   cambia y activa su app autenticadora; desde `/usuarios` da de alta al resto.

### Mensajería en tiempo real

No requiere servicio nuevo. El navegador se conecta a `wss://<tu-dominio>/api/v1/ws` a través del
servicio `web` (Caddy ya pasa WebSockets). Si `identity-api` tiene `REDIS_CACHE_URL`, los avisos se
reparten entre réplicas por el canal `{MH_ENV}:chat-events`; sin Redis solo funciona bien con una
réplica. Si el frontend se sirve desde otro dominio, agrega ese origen a `MH_ALLOWED_ORIGINS`
(separados por coma).

## 6. (Recomendado) ACL de Redis

La plantilla de Railway trae un solo usuario con contraseña. Para que la API solo pueda tocar sus
prefijos, entra a cada Redis (Railway → servicio → Data / `redis-cli`) y crea usuarios:

```
# redis-cache
ACL SETUSER api on >CONTRASEÑA_LARGA ~prod:* resetchannels &prod:* -@all +get +set +incr +expire +multi +exec +ping +hello +publish +subscribe +unsubscribe
# redis-broker
ACL SETUSER api on >OTRA_CONTRASEÑA ~prod.rag_index resetchannels -@all +lpush +ping +hello
ACL SETUSER worker on >TERCERA_CONTRASEÑA ~* &* +@all -@dangerous
```

Luego usa `redis://api:CONTRASEÑA@redis-cache.railway.internal:6379` (y equivalentes). Ojo: sin un
archivo ACL persistente, estos usuarios se pierden si Redis se reinicia; en ese caso las URLs fallan
y la API no arranca (falla cerrado). Si prefieres no administrarlo, la separación en dos instancias y
el prefijo en código siguen activos. Así se probó localmente: `docker/redis/entrypoint.sh`.

## 7. Comprobar

- `https://<dominio>/` muestra «Iniciar sesión».
- `https://<dominio>/api/v1/me` sin token responde 401 `no_autenticado`.
- Los encabezados incluyen `Content-Security-Policy`, `Strict-Transport-Security` y `X-Content-Type-Options`.

## Qué se probó (Docker local, 16-dic-2026)

Ver la sección correspondiente del README: imágenes construidas desde estos Dockerfiles, Postgres 16
con pgvector, migraciones con el rol administrativo, API con `mh_app`, `create-admin`, y el inicio de
sesión completo con MFA por el navegador contra el contenedor `web`. Además (incremento 10): Redis
caché y broker con ACL, worker Celery en su contenedor (usuario sin privilegios) indexando un PDF y
el asistente respondiendo con cita y desde caché.

Fuentes: [pgvector en Railway (la plantilla estándar no la incluye)](https://station.railway.com/questions/pgvector-extension-missing-in-official-r-4366f818),
[Railway private networking](https://docs.railway.com/networking/private-networking/how-it-works),
[pre-deploy command](https://docs.railway.com/guides/pre-deploy-command),
[Config as Code](https://docs.railway.com/reference/config-as-code),
[Infrastructure as Code](https://docs.railway.com/infrastructure-as-code).
