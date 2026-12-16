"""División en fragmentos. Misma regla que crates/mh-rag/src/chunk.rs."""

TARGET = 1200
OVERLAP = 200


def chunk_text(text: str) -> list[str]:
    clean = text.replace("\r\n", "\n").replace("\0", "")
    out: list[str] = []
    cur = ""
    for para in (p.strip() for p in clean.split("\n\n")):
        if not para:
            continue
        if len(para) > TARGET:
            if cur:
                out.append(cur)
                cur = ""
            start = 0
            while start < len(para):
                end = min(start + TARGET, len(para))
                out.append(para[start:end])
                if end == len(para):
                    break
                start = end - OVERLAP
            continue
        if cur and len(cur) + len(para) + 2 > TARGET:
            out.append(cur)
            cur = ""
        cur = f"{cur}\n\n{para}" if cur else para
    if cur:
        out.append(cur)
    return out
