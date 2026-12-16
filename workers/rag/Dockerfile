# Worker de indexación RAG (Celery). Contexto: workers/rag
FROM python:3.13-slim
ENV PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1 PIP_NO_CACHE_DIR=1
WORKDIR /app
# OCR de PDF escaneados (Tesseract con español).
RUN apt-get update \
 && apt-get install -y --no-install-recommends tesseract-ocr tesseract-ocr-spa \
 && apt-get clean && rm -rf /var/lib/apt/lists/*
COPY requirements.txt .
RUN pip install -r requirements.txt
COPY mh_rag_worker ./mh_rag_worker
RUN useradd --system --uid 10001 --no-create-home mh
USER mh
# Una tarea a la vez; la cola sale de MH_ENV ({env}.rag_index).
CMD ["sh", "-c", "exec celery -A mh_rag_worker.celery_app worker -Q \"${MH_ENV:-dev}.rag_index\" --pool solo --without-mingle --without-gossip --loglevel INFO"]
