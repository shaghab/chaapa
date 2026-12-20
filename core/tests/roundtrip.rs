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

const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

/// A minimal .docx with the given body XML and numbering XML.
fn docx(body: &str, numbering: Option<&str>) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opt = zip::write::SimpleFileOptions::default();
    let num_ct = if numbering.is_some() {
        r#"<Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/>"#
    } else {
        ""
    };
    let num_rel = if numbering.is_some() {
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/>"#
    } else {
        ""
    };
    let mut put = |name: &str, s: String| {
        zip.start_file(name, opt).unwrap();
        zip.write_all(s.as_bytes()).unwrap();
    };
    put("[Content_Types].xml", format!(r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>{num_ct}</Types>"#));
    put("_rels/.rels", r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.into());
    put("word/_rels/document.xml.rels", format!(r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{num_rel}</Relationships>"#));
    put("word/document.xml", format!(r#"<?xml version="1.0"?><w:document xmlns:w="{W_NS}"><w:body>{body}</w:body></w:document>"#));
    if let Some(n) = numbering {
        put("word/numbering.xml", format!(r#"<?xml version="1.0"?><w:numbering xmlns:w="{W_NS}">{n}</w:numbering>"#));
    }
    zip.finish().unwrap().into_inner()
}

fn para(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

fn block_types(doc: &Value) -> Vec<String> {
    doc["content"].as_array().unwrap().iter().map(|b| b["type"].as_str().unwrap().to_string()).collect()
}

#[test]
fn fully_merged_table_rows_keep_a_consistent_shape() {
    // Column 1 is merged over rows 1-3; row 2 only holds continuations.
    let cell = |t: &str, m: &str| format!("<w:tc><w:tcPr>{m}</w:tcPr>{}</w:tc>", para(t));
    let body = format!(
        "<w:tbl><w:tblGrid><w:gridCol w:w=\"2000\"/><w:gridCol w:w=\"2000\"/></w:tblGrid>\
         <w:tr>{}{}</w:tr><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>",
        cell("A", "<w:vMerge w:val=\"restart\"/>"), cell("B", "<w:vMerge w:val=\"restart\"/>"),
        cell("", "<w:vMerge/>"), cell("", "<w:vMerge/>"),
        cell("", "<w:vMerge/>"), cell("C", ""),
    );
    let r = chaapa_core::docx_to_json(&docx(&body, None)).unwrap();
    let rows = find(&r["doc"], "tableRow");
    assert_eq!(rows.len(), 2, "the all-continuation row is dropped");
    let cells = find(&r["doc"], "tableCell");
    assert_eq!(cells[0]["attrs"]["rowspan"], 2, "A spans the two remaining rows");
    assert_eq!(cells[1]["attrs"]["rowspan"], 1, "B only covered the dropped row");
    // Every row then has the same width once spans are counted.
    let again = chaapa_core::docx_to_json(&chaapa_core::json_to_docx(&r).unwrap()).unwrap();
    assert_eq!(find(&again["doc"], "table"), find(&r["doc"], "table"));
}

#[test]
fn page_breaks_inside_a_paragraph_split_it() {
    let br = r#"<w:r><w:br w:type="page"/></w:r>"#;
    let body = format!(
        "<w:p><w:r><w:t>one</w:t></w:r>{br}<w:r><w:t>two</w:t></w:r>{br}{br}<w:r><w:t>three</w:t></w:r></w:p>{}<w:p>{br}<w:r><w:t>five</w:t></w:r></w:p>",
        para("four")
    );
    let r = chaapa_core::docx_to_json(&docx(&body, None)).unwrap();
    assert_eq!(
        block_types(&r["doc"]),
        ["paragraph", "pageBreak", "paragraph", "pageBreak", "pageBreak", "paragraph", "paragraph", "pageBreak", "paragraph"]
    );
    let mut t = vec![];
    texts(&r["doc"], &mut t);
    assert_eq!(t, ["one", "two", "three", "four", "five"]);
}

#[test]
fn adjacent_numbered_lists_that_restart_stay_separate() {
    let lvl = r#"<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/></w:lvl>"#;
    let numbering = format!(
        "<w:abstractNum w:abstractNumId=\"0\">{lvl}</w:abstractNum><w:abstractNum w:abstractNumId=\"1\">{lvl}</w:abstractNum>\
         <w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num>\
         <w:num w:numId=\"2\"><w:abstractNumId w:val=\"1\"/></w:num>\
         <w:num w:numId=\"3\"><w:abstractNumId w:val=\"1\"/></w:num>\
         <w:num w:numId=\"4\"><w:abstractNumId w:val=\"1\"/><w:lvlOverride w:ilvl=\"0\"><w:startOverride w:val=\"1\"/></w:lvlOverride></w:num>"
    );
    let item = |id: u32, t: &str| format!("<w:p><w:pPr><w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"{id}\"/></w:numPr></w:pPr><w:r><w:t>{t}</w:t></w:r></w:p>");
    // 1: a,b   2: c  then 3 continues 2's abstract list (d)   4 restarts it (e)
    let body = [item(1, "a"), item(1, "b"), item(2, "c"), item(3, "d"), item(4, "e")].concat();
    let r = chaapa_core::docx_to_json(&docx(&body, Some(&numbering))).unwrap();
    let lists = find(&r["doc"], "orderedList");
    let sizes: Vec<usize> = lists.iter().map(|l| l["content"].as_array().unwrap().len()).collect();
    assert_eq!(sizes, [2, 2, 1]);
    // And they survive a save.
    let again = chaapa_core::docx_to_json(&chaapa_core::json_to_docx(&r).unwrap()).unwrap();
    assert_eq!(find(&again["doc"], "orderedList").len(), 3);
}

#[test]
fn table_header_rows_survive_a_round_trip() {
    let doc = json!({"doc": {"type": "doc", "content": [{"type": "table", "content": [
        {"type": "tableRow", "content": [{"type": "tableHeader", "attrs": {"colspan": 1, "rowspan": 1}, "content": [{"type": "paragraph", "content": [{"type": "text", "text": "H"}]}]}]},
        {"type": "tableRow", "content": [{"type": "tableCell", "attrs": {"colspan": 1, "rowspan": 1}, "content": [{"type": "paragraph", "content": [{"type": "text", "text": "x"}]}]}]}
    ]}]}});
    let r = chaapa_core::docx_to_json(&chaapa_core::json_to_docx(&doc).unwrap()).unwrap();
    assert_eq!(find(&r["doc"], "tableHeader").len(), 1);
    assert_eq!(find(&r["doc"], "tableCell").len(), 1);
}

#[test]
fn nested_numbered_list_keeps_its_start() {
    let p = |t: &str| json!({"type": "paragraph", "content": [{"type": "text", "text": t}]});
    let doc = json!({"doc": {"type": "doc", "content": [{"type": "orderedList", "attrs": {"start": 1}, "content": [
        {"type": "listItem", "content": [p("top"), {"type": "orderedList", "attrs": {"start": 5}, "content": [
            {"type": "listItem", "content": [p("five")]}, {"type": "listItem", "content": [p("six")]}
        ]}]}
    ]}]}});
    let r = chaapa_core::docx_to_json(&chaapa_core::json_to_docx(&doc).unwrap()).unwrap();
    let starts: Vec<i64> = find(&r["doc"], "orderedList").iter().map(|l| l["attrs"]["start"].as_i64().unwrap()).collect();
    assert_eq!(starts, [1, 5]);
}

#[test]
fn deleting_another_authors_insertion_keeps_both_changes() {
    let body = r#"<w:p><w:ins w:id="1" w:author="Ann"><w:del w:id="2" w:author="Bob"><w:r><w:delText>gone</w:delText></w:r></w:del><w:r><w:t>kept</w:t></w:r></w:ins></w:p>"#;
    let r = chaapa_core::docx_to_json(&docx(body, None)).unwrap();
    let check = |doc: &Value| {
        let nodes = doc["content"][0]["content"].as_array().unwrap();
        assert_eq!(nodes[0]["text"], "gone");
        assert!(has_mark(&nodes[0], "insertion") && has_mark(&nodes[0], "deletion"));
        assert_eq!(nodes[1]["text"], "kept");
        assert!(has_mark(&nodes[1], "insertion") && !has_mark(&nodes[1], "deletion"));
    };
    check(&r["doc"]);
    check(&chaapa_core::docx_to_json(&chaapa_core::json_to_docx(&r).unwrap()).unwrap()["doc"]);
}

#[test]
fn rows_kept_together_survive_a_round_trip() {
    let cell = |t: &str| format!("<w:tc>{}</w:tc>", para(t));
    let body = format!(
        "<w:tbl><w:tblGrid><w:gridCol w:w=\"2000\"/></w:tblGrid><w:tr><w:trPr><w:cantSplit/></w:trPr>{}</w:tr><w:tr>{}</w:tr></w:tbl>",
        cell("kept"),
        cell("free")
    );
    let r = chaapa_core::docx_to_json(&docx(&body, None)).unwrap();
    let rows = |doc: &Value| find(doc, "tableRow").iter().map(|r| r["attrs"]["cantSplit"] == true).collect::<Vec<_>>();
    assert_eq!(rows(&r["doc"]), [true, false]);
    let again = chaapa_core::docx_to_json(&chaapa_core::json_to_docx(&r).unwrap()).unwrap();
    assert_eq!(rows(&again["doc"]), [true, false]);
}

#[test]
fn sections_and_columns_round_trip() {
    let sect = |inner: &str| format!("<w:p><w:pPr><w:sectPr>{inner}</w:sectPr></w:pPr></w:p>");
    let portrait = r#"<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>"#;
    let landscape = r#"<w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/>"#;
    let tail = format!("<w:p><w:pPr><w:sectPr><w:type w:val=\"continuous\"/>{portrait}</w:sectPr></w:pPr><w:r><w:t>Tail</w:t></w:r></w:p>");
    let body = format!(
        "{}{}{}{}{}{}{}<w:sectPr>{landscape}<w:type w:val=\"nextPage\"/></w:sectPr>",
        para("Intro"),
        // Section 1 ends here: portrait, one column.
        sect(portrait),
        para("Left"),
        para("Right"),
        // Section 2: continuous, two columns, same page.
        sect(&format!(r#"<w:type w:val="continuous"/>{portrait}<w:cols w:num="2" w:space="360"/>"#)),
        para("After columns"),
        // Section 3 ends with text in the same paragraph; then a landscape section.
        tail,
    );
    let r = chaapa_core::docx_to_json(&docx(&body, None)).unwrap();
    let doc = &r["doc"];
    assert_eq!(block_types(doc), ["paragraph", "columns", "paragraph", "paragraph", "sectionBreak"]);
    let cols = &doc["content"][1];
    assert_eq!(cols["attrs"]["count"], 2);
    assert_eq!(cols["attrs"]["space"], 0.25);
    assert_eq!(cols["content"].as_array().unwrap().len(), 2);
    let brk = &doc["content"][4];
    assert_eq!(brk["attrs"]["width"], 8.5);
    assert_eq!(brk["attrs"]["marginLeft"], 1.0);
    assert_eq!(brk["attrs"]["start"], "nextPage");
    assert_eq!(r["page"]["width"], 11.0);
    assert_eq!(r["page"]["marginTop"], 0.5);

    let bytes = chaapa_core::json_to_docx(&r).unwrap();
    let back = chaapa_core::docx_to_json(&bytes).unwrap();
    assert_eq!(back["doc"], r["doc"]);
    assert_eq!(back["page"], r["page"]);
}

#[test]
fn section_breaks_written_from_the_editor() {
    let page = json!({"width": 8.5, "height": 11.0, "marginTop": 1.0, "marginRight": 1.0, "marginBottom": 1.0, "marginLeft": 1.0});
    let wide = json!({"width": 11.0, "height": 8.5, "marginTop": 1.0, "marginRight": 1.0, "marginBottom": 1.0, "marginLeft": 1.0, "start": "nextPage"});
    let mut cont = page.clone();
    cont["start"] = json!("continuous");
    let p = |t: &str| json!({"type": "paragraph", "content": [{"type": "text", "text": t}]});
    let doc = json!({"type": "doc", "content": [
        {"type": "columns", "attrs": {"count": 3, "space": 0.5}, "content": [p("a"), {"type": "table", "content": [{"type": "tableRow", "content": [
            {"type": "tableCell", "attrs": {"colspan": 1, "rowspan": 1}, "content": [p("cell")]}]}]}]},
        {"type": "sectionBreak", "attrs": wide},
        {"type": "paragraph"},
        {"type": "sectionBreak", "attrs": cont},
        {"type": "sectionBreak", "attrs": page},
        p("end"),
    ]});
    let payload = json!({"doc": doc, "page": page});
    let bytes = chaapa_core::json_to_docx(&payload).unwrap();
    let back = chaapa_core::docx_to_json(&bytes).unwrap();
    let doc = &back["doc"];
    assert_eq!(block_types(doc), ["columns", "sectionBreak", "paragraph", "sectionBreak", "sectionBreak", "paragraph"]);
    assert_eq!(doc["content"][0]["attrs"]["count"], 3);
    assert_eq!(block_types(&doc["content"][0]), ["paragraph", "table"]);
    assert_eq!(doc["content"][1]["attrs"]["width"], 11.0);
    assert_eq!(doc["content"][3]["attrs"]["start"], "continuous");
    assert_eq!(doc["content"][4]["attrs"]["start"], "nextPage");
    let again = chaapa_core::docx_to_json(&chaapa_core::json_to_docx(&back).unwrap()).unwrap();
    assert_eq!(again, back);
}

#[test]
fn columns_in_a_header_keep_their_text() {
    let p = |t: &str| json!({"type": "paragraph", "content": [{"type": "text", "text": t}]});
    let header = json!({"type": "doc", "content": [{"type": "columns", "attrs": {"count": 2, "space": 0.5}, "content": [p("in header")]}, {"type": "sectionBreak", "attrs": {}}]});
    let doc = json!({"type": "doc", "attrs": {"headers": {"default": header}}, "content": [p("body")]});
    let bytes = chaapa_core::json_to_docx(&json!({"doc": doc})).unwrap();
    let back = chaapa_core::docx_to_json(&bytes).unwrap();
    let h = &back["doc"]["attrs"]["headers"]["default"];
    let mut t = vec![];
    texts(h, &mut t);
    assert_eq!(t, ["in header"]);
    assert_eq!(block_types(&back["doc"]), ["paragraph"]);
}

#[test]
fn tables_in_columns_get_one_columns_width() {
    let cell = json!({"type": "tableCell", "attrs": {"colspan": 1, "rowspan": 1}, "content": [{"type": "paragraph"}]});
    let table = json!({"type": "table", "content": [{"type": "tableRow", "content": [cell.clone(), cell]}]});
    let doc = json!({"type": "doc", "content": [{"type": "columns", "attrs": {"count": 2, "space": 0.5}, "content": [table]}]});
    let page = json!({"width": 8.5, "height": 11.0, "marginTop": 1.0, "marginRight": 1.0, "marginBottom": 1.0, "marginLeft": 1.0});
    let bytes = chaapa_core::json_to_docx(&json!({"doc": doc, "page": page})).unwrap();
    let back = chaapa_core::docx_to_json(&bytes).unwrap();
    let total: f64 = find(&back["doc"], "tableCell").iter().filter_map(|c| c["attrs"]["colwidth"][0].as_f64()).sum();
    // One column of 6.5" text with a 0.5" gap is 3" (288 px).
    assert!(total > 0.0 && total <= 289.0, "table is {total}px wide");
}
