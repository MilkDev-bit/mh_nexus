"""Paridad con Rust: mismo troceo y mismo embedding simulado."""

import json
import math
import pathlib

from mh_rag_worker.chunking import chunk_text
from mh_rag_worker.embeddings import simulated, tokens

FIX = pathlib.Path(__file__).resolve().parents[3] / "crates/mh-rag/tests/fixtures/parity.json"


def test_tokens_and_embeddings_match_rust_fixture():
    data = json.loads(FIX.read_text(encoding="utf-8"))
    for case in data["embeddings"]:
        assert tokens(case["text"]) == case["tokens"]
        py = simulated(case["text"])
        assert len(py) == 1024
        assert max(abs(a - b) for a, b in zip(py, case["vector"])) < 1e-6
    for case in data["chunks"]:
        assert chunk_text(case["text"]) == case["chunks"]


def test_empty_text_gives_unit_vector():
    v = simulated("")
    assert v[0] == 1.0 and math.isclose(sum(x * x for x in v), 1.0)
