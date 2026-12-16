# Despliegue en Railway · paso a paso

Probado localmente con Docker (mismas imágenes que construye Railway) el 16-dic-2026:
ver «Qué se probó» al final. El despliegue en Railway en sí **no** se ha probado porque requiere
tu cuenta.

## Servicios

| Servicio | Origen | Público | Archivo de configuración |
|---|---|---|---|
| `postgres` | Plantilla PostgreSQL de Railway (pgvector cuando llegue RAG) | No | — |
| `identity-api` | Este repositorio, raíz | No (solo red privada) | `services/identity-api/railway.toml` |
| `web` | Este repositorio, directorio raíz `frontend/` | Sí (dominio) | `frontend/railway.toml` |

El navegador solo habla con `web` (Caddy): sirve la SPA y reenvía `/api/*` a
`identity-api.railway.internal:8080` por la red privada. Un solo origen: sin CORS y el token nunca
sale a otro dominio. `identity-api` escucha en `::` (IPv4 e IPv6), así funciona también en entornos
de Railway anteriores a oct-2025, donde la red privada es solo IPv6.

> **Aviso de Railway**: los archivos `railway.toml` (Config as Code) están marcados como obsoletos y
> funcionan para servicios existentes hasta el **1-ene-2027**. Para pasar a Infrastructure as Code,
> Railway genera el archivo solo: `railway config migrate` (vista previa) →
> `railway config migrate --apply` → `railway config migrate cutover` → borra los `railway.toml`.
> No se escribió `.railway/railway.ts` a mano porque no se pudo validar sin la CLI y la cuenta.

## 1. Base de datos y roles

1. Agrega PostgreSQL al proyecto.
2. Con el usuario administrador de Postgres (Railway → postgres → Data o `psql`), crea el rol de la
   aplicación **antes** de la primera migración:

   ```sql
   CREATE ROLE mh_app_rw NOLOGIN NOSUPERUSER NOBYPASSRLS;
   CREATE ROLE mh_app LOGIN PASSWORD '<contraseña larga aleatoria>'
     NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE IN ROLE mh_app_rw;
   ```

   La contraseña nunca va en el repositorio. `mh_app` no es dueño de las tablas ni puede saltarse RLS.

## 2. Servicio `identity-api`

- Config file path: `services/identity-api/railway.toml` (Dockerfile en `services/identity-api/Dockerfile`).
- Sin dominio público.
- Variables (todas como **sealed** / secretas):

| Variable | Valor |
|---|---|
| `DATABASE_URL` | `postgres://mh_app:<contraseña>@postgres.railway.internal:5432/railway` (rol SIN privilegios) |
| `MIGRATION_DATABASE_URL` | la URL del usuario administrador de Postgres (`${{postgres.DATABASE_URL}}`). Solo la usa el pre-deploy |
| `MH_AUTH_MASTER_KEY` | `openssl rand -hex 32`. Si se pierde, nadie puede validar su segundo factor: respáldala |
| `MH_CONNECTOR_MASTER_KEY` | `openssl rand -hex 32` (distinta). Vacía = conectores apagados |
| `MH_PAC_MODE` | vacío (timbrado apagado) o `simulado` (sin validez fiscal). No hay PAC real todavía |
| `RUST_LOG` | `info` |

`preDeployCommand = identity-api migrate` aplica las migraciones con el rol administrativo antes de
cada despliegue; si falla, Railway no publica la versión nueva. Healthcheck: `/readyz` (consulta la base).

## 3. Servicio `web`

- Root directory: `frontend/` (usa `frontend/railway.toml` y `frontend/Dockerfile`).
- Genera un dominio público (Settings → Networking).
- Variable opcional `API_INTERNAL_URL` (por defecto `http://identity-api.railway.internal:8080`;
  cámbiala si nombras distinto el servicio).
- No definas `VITE_DEV_TOKEN_LOGIN`: el build de producción no trae el acceso por token.

## 4. Primer administrador (una vez por razón social)

1. Da de alta las razones sociales en `mh.companies` (hoy por SQL con el rol administrativo; la
   pantalla de alta de empresas es un pendiente).
2. En Railway → identity-api → ⋯ → Shell (o `railway ssh`), con `MIGRATION_DATABASE_URL` disponible:

   ```bash
   identity-api create-admin admin@tuempresa.mx "Nombre Apellido" RFC_DE_LA_EMPRESA
   ```

   Imprime una contraseña temporal **una sola vez**. Entrégala en persona. Al entrar, la persona la
   cambia y activa su app autenticadora; desde `/usuarios` da de alta al resto.

## 5. Comprobar

- `https://<dominio>/` muestra «Iniciar sesión».
- `https://<dominio>/api/v1/me` sin token responde 401 `no_autenticado`.
- Los encabezados incluyen `Content-Security-Policy`, `Strict-Transport-Security` y `X-Content-Type-Options`.

## Qué se probó (Docker local, 16-dic-2026)

Ver la sección correspondiente del README: imágenes construidas desde estos Dockerfiles, Postgres 16
con pgvector, migraciones con el rol administrativo, API con `mh_app`, `create-admin`, y el inicio de
sesión completo con MFA por el navegador contra el contenedor `web`.

Fuentes: [Railway private networking](https://docs.railway.com/networking/private-networking/how-it-works),
[pre-deploy command](https://docs.railway.com/guides/pre-deploy-command),
[Config as Code](https://docs.railway.com/reference/config-as-code),
[Infrastructure as Code](https://docs.railway.com/infrastructure-as-code).
