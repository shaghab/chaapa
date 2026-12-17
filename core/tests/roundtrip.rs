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

fn has_mark(v: &Value, ty: &str) -> bool {
    v["marks"].as_array().is_some_and(|ms| ms.iter().any(|m| m["type"] == ty))
        || v["content"].as_array().is_some_and(|c| c.iter().any(|c| has_mark(c, ty)))
}

#[test]
fn imports_and_keeps_notes_comments_changes_headers_and_drawings() {
    let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/features.docx")).unwrap();
    let r = chaapa_core::docx_to_json(&bytes).unwrap();
    let doc = &r["doc"];
    let a = &doc["attrs"];
    assert_eq!(a["titlePage"], true);
    assert_eq!(find(&a["headers"]["default"], "field")[0]["attrs"]["kind"], "page");
    assert_eq!(find(&a["footers"]["default"], "field").len(), 2);
    let mut first = Vec::new();
    texts(&a["headers"]["first"], &mut first);
    assert_eq!(first.concat(), "First page header");
    assert_eq!(a["comments"]["0"]["author"], "Carol");
    assert_eq!(a["comments"]["0"]["text"], "Please double-check this.");

    let notes = find(doc, "footnote");
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0]["attrs"]["kind"], "footnote");
    assert_eq!(notes[1]["attrs"]["kind"], "endnote");
    let mut t = Vec::new();
    texts(&json!({"content": notes[0]["attrs"]["content"]}), &mut t);
    assert_eq!(t.concat(), "The footnote text.");
    for m in ["comment", "insertion", "deletion"] {
        assert!(has_mark(doc, m), "missing {m} mark");
    }
    let mut all = Vec::new();
    texts(doc, &mut all);
    let all = all.concat();
    assert!(all.contains("deleted words") && all.contains("inserted words"));
    assert_eq!(find(doc, "textBox").len(), 1);
    let images = find(doc, "image");
    assert!(images.iter().any(|i| i["attrs"]["wrap"] == "square" && i["attrs"]["align"] == "right"));
    let emf = images.iter().find(|i| i["attrs"]["originalType"] == "emf").expect("emf image");
    assert!(emf["attrs"]["src"].as_str().unwrap().starts_with("data:image/svg+xml"));

    // Save and reopen: nothing is lost, and a second save changes nothing.
    let out = chaapa_core::json_to_docx(&r).unwrap();
    let r2 = chaapa_core::docx_to_json(&out).unwrap();
    assert_eq!(r2["doc"], r["doc"]);
    let out2 = chaapa_core::json_to_docx(&r2).unwrap();
    assert_eq!(chaapa_core::docx_to_json(&out2).unwrap()["doc"], r["doc"]);
}

#[test]
fn writes_new_comments_and_changes_spanning_paragraphs() {
    let doc = json!({"doc": {"type": "doc", "attrs": {
        "comments": {"c1": {"author": "Me", "text": "two\nlines"}, "unused": {"author": "X", "text": "gone"}},
        "headers": {"even": {"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Even"}]}]}},
        "evenOdd": true},
      "content": [
        {"type": "paragraph", "content": [{"type": "text", "text": "start", "marks": [{"type": "comment", "attrs": {"id": "c1"}}]}]},
        {"type": "paragraph", "content": [
            {"type": "text", "text": "end", "marks": [{"type": "comment", "attrs": {"id": "c1"}}, {"type": "insertion", "attrs": {"author": "Me"}}]},
            {"type": "footnote", "attrs": {"kind": "footnote", "content": []}}]}]},
      "page": {}});
    let out = chaapa_core::json_to_docx(&doc).unwrap();
    let r = chaapa_core::docx_to_json(&out).unwrap();
    let a = &r["doc"]["attrs"];
    assert_eq!(a["evenOdd"], true);
    let comments = a["comments"].as_object().unwrap();
    assert_eq!(comments.len(), 1);
    let (id, c) = comments.iter().next().unwrap();
    assert_eq!(c["text"], "two\nlines");
    let marked: Vec<&Value> = find(&r["doc"], "text").into_iter().filter(|t| has_mark(t, "comment")).collect();
    assert_eq!(marked.len(), 2);
    assert!(marked.iter().all(|t| t["marks"].as_array().unwrap().iter().any(|m| m["attrs"]["id"] == *id)));
    assert!(has_mark(&r["doc"], "insertion"));
    assert_eq!(find(&r["doc"], "footnote").len(), 1);
    let mut even = Vec::new();
    texts(&a["headers"]["even"], &mut even);
    assert_eq!(even.concat(), "Even");
}
