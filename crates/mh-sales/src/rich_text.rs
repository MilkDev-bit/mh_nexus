//! Validación del documento Tiptap (JSON) para condiciones comerciales.
//!
//! Se guarda JSON, no HTML: el cliente lo renderiza con los mismos nodos
//! permitidos. Se rechaza cualquier nodo, marca o atributo no listado
//! (enlaces, imágenes, HTML incrustado) y documentos grandes o profundos.

use serde_json::Value;

const MAX_BYTES: usize = 64 * 1024;
const MAX_DEPTH: usize = 12;
const NODES: &[&str] = &[
    "doc",
    "paragraph",
    "text",
    "heading",
    "bulletList",
    "orderedList",
    "listItem",
    "hardBreak",
];
const MARKS: &[&str] = &["bold", "italic", "underline", "strike"];

pub fn validate(doc: &Value) -> Result<(), String> {
    if serde_json::to_vec(doc)
        .map(|v| v.len())
        .unwrap_or(usize::MAX)
        > MAX_BYTES
    {
        return Err("documento demasiado grande".into());
    }
    if doc.get("type").and_then(Value::as_str) != Some("doc") {
        return Err("la raíz debe ser type=doc".into());
    }
    node(doc, 0)
}

fn node(v: &Value, depth: usize) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("documento demasiado profundo".into());
    }
    let obj = v.as_object().ok_or("nodo no es objeto")?;
    let ty = obj
        .get("type")
        .and_then(Value::as_str)
        .ok_or("nodo sin type")?;
    if !NODES.contains(&ty) {
        return Err(format!("nodo no permitido: {ty}"));
    }
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "type" | "content" | "text" | "marks" | "attrs"
        ) {
            return Err(format!("campo no permitido: {key}"));
        }
    }
    if let Some(attrs) = obj.get("attrs") {
        let ok = ty == "heading"
            && attrs.as_object().is_some_and(|a| {
                a.len() == 1
                    && a.get("level")
                        .and_then(Value::as_u64)
                        .is_some_and(|l| (1..=3).contains(&l))
            });
        let ordered = ty == "orderedList"
            && attrs.as_object().is_some_and(|a| {
                a.keys().all(|k| k == "start") && a.get("start").is_none_or(Value::is_u64)
            });
        if !ok && !ordered {
            return Err(format!("atributos no permitidos en {ty}"));
        }
    }
    if let Some(t) = obj.get("text") {
        if ty != "text" || !t.is_string() {
            return Err("text inválido".into());
        }
    }
    if let Some(marks) = obj.get("marks") {
        for m in marks.as_array().ok_or("marks no es arreglo")? {
            let mo = m.as_object().ok_or("marca inválida")?;
            let mt = mo.get("type").and_then(Value::as_str).unwrap_or("");
            if !MARKS.contains(&mt) || mo.len() != 1 {
                return Err(format!("marca no permitida: {mt}"));
            }
        }
    }
    if let Some(content) = obj.get("content") {
        for c in content.as_array().ok_or("content no es arreglo")? {
            node(c, depth + 1)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate;
    use serde_json::json;

    #[test]
    fn accepts_basic_formatting() {
        let d = json!({"type":"doc","content":[
            {"type":"heading","attrs":{"level":2},"content":[{"type":"text","text":"Condiciones"}]},
            {"type":"paragraph","content":[{"type":"text","text":"Anticipo 50 %","marks":[{"type":"bold"}]}]}
        ]});
        assert!(validate(&d).is_ok());
    }

    #[test]
    fn rejects_links_images_and_html() {
        let link = json!({"type":"doc","content":[{"type":"paragraph","content":[
            {"type":"text","text":"x","marks":[{"type":"link","attrs":{"href":"javascript:alert(1)"}}]}]}]});
        assert!(validate(&link).is_err());
        let img = json!({"type":"doc","content":[{"type":"image","attrs":{"src":"http://x"}}]});
        assert!(validate(&img).is_err());
        let extra = json!({"type":"doc","content":[{"type":"paragraph","html":"<script>"}]});
        assert!(validate(&extra).is_err());
        assert!(validate(&json!({"type":"paragraph"})).is_err());
    }
}
