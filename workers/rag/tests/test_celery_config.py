from mh_rag_worker import tasks  # noqa: F401  (registra y valida la lista)
from mh_rag_worker.celery_app import app


def test_only_json_and_only_allowlisted_tasks():
    assert app.conf.accept_content == ["json"]
    assert app.conf.task_serializer == "json"
    assert app.conf.result_backend is None
    assert {n for n in app.tasks if not n.startswith("celery.")} == {"mh.rag.index_document"}
