#!/bin/sh
# Genera el archivo ACL desde variables (las contraseñas no se versionan).
# ROLE=cache: usuario `api` limitado a llaves `${MH_ENV}:*` (prefijo {env}:{company_id})
#   y al canal de avisos `${MH_ENV}:chat-events` (mensajería entre instancias).
# ROLE=broker: `api` solo puede encolar (LPUSH) en `${MH_ENV}.rag_index`; `worker` opera Celery.
set -eu
ENV_NAME="${MH_ENV:-dev}"
ACL=/tmp/users.acl
{
  echo "user default off"
  if [ "$ROLE" = "cache" ]; then
    echo "user api on >${REDIS_API_PASSWORD} ~${ENV_NAME}:* resetchannels &${ENV_NAME}:* -@all +get +set +incr +expire +multi +exec +ping +hello +publish +subscribe +unsubscribe"
  else
    echo "user api on >${REDIS_API_PASSWORD} ~${ENV_NAME}.rag_index resetchannels -@all +lpush +ping +hello"
    echo "user worker on >${REDIS_WORKER_PASSWORD} ~* &* +@all -@dangerous"
  fi
} > "$ACL"
exec redis-server --aclfile "$ACL" --save '' --appendonly no --maxmemory "${REDIS_MAXMEMORY:-128mb}" \
  --maxmemory-policy "$([ "$ROLE" = cache ] && echo allkeys-lru || echo noeviction)"
