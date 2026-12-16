"""Embeddings. `sim-hash-v1` replica crates/mh-rag/src/embed.rs (no es
semántico; se marca como simulación). `voyage-3.5` usa VOYAGE_API_KEY."""

from __future__ import annotations

import hashlib
import math
import os
import unicodedata

import httpx

DIM = 1024
SIMULATED_MODEL = "sim-hash-v1"
VOYAGE_MODEL = "voyage-3.5"


def tokens(text: str) -> list[str]:
    folded = "".join(
        c for c in unicodedata.normalize("NFKD", text) if not unicodedata.category(c).startswith("M")
    ).lower()
    out, cur = [], []
    for ch in folded:
        if ch.isalnum():
            cur.append(ch)
        else:
            if len(cur) >= 2:
                out.append("".join(cur))
            cur = []
    if len(cur) >= 2:
        out.append("".join(cur))
    return out


def simulated(text: str) -> list[float]:
    v = [0.0] * DIM
    for t in tokens(text):
        h = hashlib.sha256(t.encode("utf-8")).digest()
        idx = int.from_bytes(h[0:4], "big") % DIM
        v[idx] += -1.0 if h[4] & 1 else 1.0
    norm = math.sqrt(sum(x * x for x in v))
    if norm == 0:
        v[0] = 1.0
        return v
    return [x / norm for x in v]


class Embedder:
    def __init__(self) -> None:
        self.key = os.environ.get("VOYAGE_API_KEY", "").strip()
        self.model = VOYAGE_MODEL if self.key else SIMULATED_MODEL

    def embed_documents(self, texts: list[str]) -> list[list[float]]:
        if not self.key:
            return [simulated(t) for t in texts]
        out: list[list[float]] = []
        with httpx.Client(timeout=60) as client:
            for i in range(0, len(texts), 64):
                r = client.post(
                    "https://api.voyageai.com/v1/embeddings",
                    headers={"Authorization": f"Bearer {self.key}"},
                    json={"input": texts[i : i + 64], "model": VOYAGE_MODEL,
                          "input_type": "document", "output_dimension": DIM},
                )
                r.raise_for_status()
                data = sorted(r.json()["data"], key=lambda d: d["index"])
                out.extend(d["embedding"] for d in data)
        if any(len(e) != DIM for e in out):
            raise ValueError("dimensión inesperada de Voyage")
        return out


def to_pg(v: list[float]) -> str:
    return "[" + ",".join(repr(float(x)) for x in v) + "]"
