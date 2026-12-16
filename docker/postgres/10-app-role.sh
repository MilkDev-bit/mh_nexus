#!/bin/sh
# Crea el rol de login de la aplicación en el primer arranque del contenedor.
# mh_app_rw lo crea 001_init.sql; aquí se crea antes para poder otorgarlo.
set -eu
psql -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname "$POSTGRES_DB" \
  -v app_pw="$APP_DB_PASSWORD" -v worker_pw="$WORKER_DB_PASSWORD" <<'SQL'
DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'mh_app_rw') THEN
    CREATE ROLE mh_app_rw NOLOGIN NOSUPERUSER NOBYPASSRLS;
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'mh_worker_rw') THEN
    CREATE ROLE mh_worker_rw NOLOGIN NOSUPERUSER NOBYPASSRLS;
  END IF;
END $$;
SELECT format('CREATE ROLE mh_app LOGIN PASSWORD %L NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE IN ROLE mh_app_rw', :'app_pw')
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'mh_app') \gexec
-- Worker de indexación RAG: solo tablas de documentos/fragmentos (009_rag.sql).
SELECT format('CREATE ROLE mh_worker LOGIN PASSWORD %L NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE IN ROLE mh_worker_rw', :'worker_pw')
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'mh_worker') \gexec
SQL
