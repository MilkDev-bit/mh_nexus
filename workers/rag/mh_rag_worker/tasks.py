"""Lista cerrada de tareas del worker."""

from __future__ import annotations

import logging

from .celery_app import app
from .indexer import index_document as _index

log = logging.getLogger(__name__)

ALLOWED_TASKS = frozenset({"mh.rag.index_document"})


@app.task(name="mh.rag.index_document", bind=True, max_retries=3, default_retry_delay=30)
def index_document(self, company_id: str, document_id: str) -> None:
    try:
        n = _index(company_id, document_id)
        log.info("documento indexado", extra={"document_id": document_id, "fragmentos": n})
    except ValueError:
        # Error del contenido (tipo, PDF cifrado, sin texto): no se reintenta.
        log.warning("documento no indexable", extra={"document_id": document_id})
    except Exception as e:  # red/BD: reintento con espera
        raise self.retry(exc=e)


registered = {n for n in app.tasks if not n.startswith("celery.")}
assert registered == ALLOWED_TASKS, f"tareas no permitidas registradas: {registered - ALLOWED_TASKS}"
