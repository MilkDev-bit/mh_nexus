"""Aplicación Celery. Reglas:
* solo JSON (sin pickle), sin backend de resultados;
* lista cerrada de tareas: solo `mh.rag.index_document`;
* el mensaje trae solo company_id y document_id (nunca secretos ni archivos);
* broker Redis propio (REDIS_BROKER_URL), distinto de la caché.
"""

from __future__ import annotations

import os
import re
import ssl

from celery import Celery

ENV = os.environ.get("MH_ENV", "dev")
if not re.fullmatch(r"[a-z]{1,16}", ENV):
    raise RuntimeError("MH_ENV debe ser minúsculas sin símbolos")
QUEUE = f"{ENV}.rag_index"
BROKER = os.environ.get("REDIS_BROKER_URL", "redis://127.0.0.1:6379/0")

app = Celery("mh_rag_worker", broker=BROKER, include=["mh_rag_worker.tasks"])
app.conf.update(
    task_serializer="json",
    accept_content=["json"],
    result_serializer="json",
    result_backend=None,
    task_ignore_result=True,
    task_default_queue=QUEUE,
    task_acks_late=True,
    task_reject_on_worker_lost=True,
    worker_prefetch_multiplier=1,
    worker_hijack_root_logger=False,
    broker_connection_retry_on_startup=True,
    task_time_limit=600,
    task_soft_time_limit=540,
    worker_send_task_events=False,
)
if BROKER.startswith("rediss://"):
    app.conf.broker_use_ssl = {"ssl_cert_reqs": ssl.CERT_REQUIRED}
