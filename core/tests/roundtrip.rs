use serde_json::{json, Value};

fn fixture() -> Vec<u8> {
    std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/sample.docx")).unwrap()
}

fn texts(v: &Value, out: &mut Vec<String>) {
    if let Some(t) = v["text"].as_str() {
        out.push(t.to_string());
    }
    if let Some(c) = v["content"].as_array() {
        c.iter().for_each(|c| texts(c, out));
    }
}

fn find<'a>(v: &'a Value, ty: &str) -> Vec<&'a Value> {
    let mut out = Vec::new();
    if v["type"] == ty {
        out.push(v);
    }
    if let Some(c) = v["content"].as_array() {
        for c in c {
            out.extend(find(c, ty));
        }
    }
    out
}

#[test]
fn imports_structure_and_formatting() {
    let r = chaapa_core::docx_to_json(&fixture()).unwrap();
    let doc = &r["doc"];
    assert_eq!(find(doc, "heading").len(), 4);
    assert_eq!(find(doc, "bulletList").len(), 1);
    assert_eq!(find(doc, "orderedList").len(), 1);
    assert_eq!(find(doc, "pageBreak").len(), 1);
    assert_eq!(find(doc, "image").len(), 1);
    let cells = find(doc, "tableCell");
    assert!(cells.iter().any(|c| c["attrs"]["colspan"] == 2));
    assert!(cells.iter().any(|c| c["attrs"]["rowspan"] == 2));

    let s = doc.to_string();
    for mark in ["bold", "italic", "underline", "highlight", "subscript", "superscript", "link"] {
        assert!(s.contains(&format!(r#""type":"{mark}""#)), "missing {mark}");
    }
    assert!(s.contains(r##""color":"#c00000""##));
    assert!(s.contains(r#""fontFamily":"Georgia""#));
    assert!(s.contains(r#""fontSize":"14pt""#));
    assert!(s.contains(r#""textAlign":"center""#));
    assert!(s.contains(r#""lineHeight":"2""#));
    assert_eq!(r["page"]["width"], 8.5);
}

#[test]
fn export_then_import_keeps_content() {
    let a = chaapa_core::docx_to_json(&fixture()).unwrap();
    let bytes = chaapa_core::json_to_docx(&a).unwrap();
    let b = chaapa_core::docx_to_json(&bytes).unwrap();
    let (mut ta, mut tb) = (vec![], vec![]);
    texts(&a["doc"], &mut ta);
    texts(&b["doc"], &mut tb);
    assert_eq!(ta, tb);
    // Second round trip is lossless.
    let c = chaapa_core::docx_to_json(&chaapa_core::json_to_docx(&b).unwrap()).unwrap();
    assert_eq!(b, c);
}

#[test]
fn writes_minimal_and_awkward_documents() {
    let doc = json!({"doc": {"type": "doc", "content": [
        {"type": "paragraph", "content": [{"type": "text", "text": "a < b & \"c\" \u{1}"}]},
        {"type": "table", "content": [{"type": "tableRow", "content": [
            {"type": "tableCell", "attrs": {"colspan": 1, "rowspan": 1}, "content": [{"type": "paragraph"}]}]}]}
    ]}, "page": {"width": 11.0, "height": 8.5, "marginTop": 0.5, "marginRight": 0.5, "marginBottom": 0.5, "marginLeft": 0.5}});
    let bytes = chaapa_core::json_to_docx(&doc).unwrap();
    let back = chaapa_core::docx_to_json(&bytes).unwrap();
    assert_eq!(back["doc"]["content"][0]["content"][0]["text"], "a < b & \"c\" ");
    assert_eq!(back["page"]["width"], 11.0);
    assert_eq!(back["page"]["marginLeft"], 0.5);
}

#[test]
fn rejects_non_docx() {
    assert!(chaapa_core::docx_to_json(b"hello").is_err());
}
