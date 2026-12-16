//! División de texto en fragmentos con traslape. Misma regla que el worker
//! de Python (`workers/rag/mh_rag_worker/chunking.py`).

/// Tamaño objetivo y traslape, en caracteres.
pub const TARGET: usize = 1200;
pub const OVERLAP: usize = 200;

/// Divide por párrafos y, si un párrafo excede el objetivo, por ventanas.
pub fn chunk_text(text: &str) -> Vec<String> {
    let clean: String = text.replace("\r\n", "\n").replace('\0', "");
    let mut out = Vec::new();
    let mut cur = String::new();
    for para in clean.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        let plen = para.chars().count();
        if plen > TARGET {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            let chars: Vec<char> = para.chars().collect();
            let mut start = 0;
            while start < chars.len() {
                let end = (start + TARGET).min(chars.len());
                out.push(chars[start..end].iter().collect());
                if end == chars.len() {
                    break;
                }
                start = end - OVERLAP;
            }
            continue;
        }
        if cur.chars().count() + plen + 2 > TARGET && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push_str("\n\n");
        }
        cur.push_str(para);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_paragraphs_are_merged_and_long_ones_split_with_overlap() {
        let t = "uno\n\ndos\n\n".to_string() + &"x".repeat(2600);
        let c = chunk_text(&t);
        assert_eq!(c[0], "uno\n\ndos");
        assert_eq!(c[1].chars().count(), 1200);
        assert_eq!(c[2].chars().count(), 1200);
        assert_eq!(c[3].chars().count(), 2600 - 2 * (1200 - 200));
    }
}
