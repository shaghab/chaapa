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

fn part(bytes: &[u8], name: &str) -> String {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

#[test]
fn each_section_keeps_its_headers_footers_and_numbering() {
    let page = json!({"width": 8.5, "height": 11.0, "marginTop": 1.0, "marginRight": 1.0, "marginBottom": 1.0, "marginLeft": 1.0});
    let p = |t: &str| json!({"type": "paragraph", "content": [{"type": "text", "text": t}]});
    let hf = |t: &str| json!({"type": "doc", "content": [p(t)]});
    let num = json!({"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "field", "attrs": {"kind": "page"}}]}]});
    let mut front = page.clone();
    front["start"] = json!("nextPage");
    front["headers"] = json!({"default": hf("Front matter")});
    front["footers"] = json!({"default": num.clone()});
    front["titlePage"] = json!(true);
    front["pageStart"] = json!(1);
    front["pageFormat"] = json!("lowerRoman");
    let mut middle = page.clone();
    middle["start"] = json!("nextPage");
    // Linked: no headers or footers of its own; numbering goes on.
    let doc = json!({"type": "doc", "attrs": {"headers": {"default": hf("Chapter"), "first": hf("")}, "pageStart": 1}, "content": [
        p("Title"),
        {"type": "columns", "attrs": {"count": 2, "space": 0.5}, "content": [p("two"), p("columns")]},
        {"type": "sectionBreak", "attrs": front},
        p("Middle"),
        {"type": "sectionBreak", "attrs": middle},
        p("Body"),
    ]});
    let bytes = chaapa_core::json_to_docx(&json!({"doc": doc, "page": page})).unwrap();

    let xml = part(&bytes, "word/document.xml");
    let sects: Vec<&str> = xml.split("<w:sectPr>").skip(1).map(|s| s.split("</w:sectPr>").next().unwrap()).collect();
    // Front matter: before the columns, the columns block, then the middle and last sections.
    assert_eq!(sects.len(), 4, "{xml}");
    assert!(sects[0].contains("headerReference") && sects[0].contains("footerReference") && sects[0].contains("<w:titlePg/>"));
    assert!(sects[0].contains(r#"<w:pgNumType w:fmt="lowerRoman" w:start="1"/>"#), "{}", sects[0]);
    // The columns block is a Word section of its own, linked to the one before, in the same format.
    assert!(!sects[1].contains("Reference") && !sects[1].contains("titlePg") && !sects[1].contains("w:start"), "{}", sects[1]);
    assert!(sects[1].contains(r#"w:fmt="lowerRoman""#), "{}", sects[1]);
    assert!(!sects[2].contains("Reference") && !sects[2].contains("pgNumType"), "{}", sects[2]);
    assert_eq!(sects[3].matches("headerReference").count(), 2, "{}", sects[3]);
    assert!(!sects[3].contains("footerReference") && sects[3].contains(r#"<w:pgNumType w:start="1"/>"#), "{}", sects[3]);

    let back = chaapa_core::docx_to_json(&bytes).unwrap();
    let d = &back["doc"];
    assert_eq!(block_types(d), ["paragraph", "columns", "sectionBreak", "paragraph", "sectionBreak", "paragraph"]);
    let a = &d["content"][2]["attrs"];
    let mut t = Vec::new();
    texts(&a["headers"]["default"], &mut t);
    assert_eq!(t, ["Front matter"]);
    assert_eq!(find(&a["footers"]["default"], "field").len(), 1);
    assert_eq!(a["titlePage"], true);
    assert_eq!(a["pageStart"], 1);
    assert_eq!(a["pageFormat"], "lowerRoman");
    let m = &d["content"][4]["attrs"];
    assert!(m["headers"].is_null() && m["footers"].is_null() && m["pageStart"].is_null() && m["pageFormat"].is_null(), "{m}");
    let mut t = Vec::new();
    texts(&d["attrs"]["headers"]["default"], &mut t);
    assert_eq!(t, ["Chapter"]);
    // An emptied header of its own stays: it hides the previous section's.
    assert!(d["attrs"]["headers"]["first"].is_object());
    assert_eq!(d["attrs"]["pageStart"], 1);
    assert!(d["attrs"]["footers"].is_null() && d["attrs"]["titlePage"].is_null());

    // And again, unchanged.
    let again = chaapa_core::docx_to_json(&chaapa_core::json_to_docx(&back).unwrap()).unwrap();
    assert_eq!(again["doc"], back["doc"]);
}

#[test]
fn a_word_section_without_references_is_linked() {
    // Word: section 2 has no header of its own, so it shows section 1's.
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let body = format!(
        r#"{}<w:p><w:pPr><w:sectPr><w:headerReference w:type="default" r:id="rH1"/><w:pgNumType w:start="3" w:fmt="upperLetter"/></w:sectPr></w:pPr></w:p>{}<w:sectPr/>"#,
        para("One"),
        para("Two")
    );
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opt = zip::write::SimpleFileOptions::default();
    let mut put = |name: &str, s: String| {
        zip.start_file(name, opt).unwrap();
        zip.write_all(s.as_bytes()).unwrap();
    };
    put("[Content_Types].xml", r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#.into());
    put("_rels/.rels", r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.into());
    put("word/_rels/document.xml.rels", r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rH1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/></Relationships>"#.into());
    put("word/header1.xml", format!(r#"<?xml version="1.0"?><w:hdr xmlns:w="{w}"><w:p><w:r><w:t>Shared</w:t></w:r></w:p></w:hdr>"#));
    put("word/document.xml", format!(r#"<?xml version="1.0"?><w:document xmlns:w="{w}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>{body}</w:body></w:document>"#));
    let bytes = zip.finish().unwrap().into_inner();
    let r = chaapa_core::docx_to_json(&bytes).unwrap();
    let d = &r["doc"];
    assert_eq!(block_types(d), ["paragraph", "sectionBreak", "paragraph"]);
    let a = &d["content"][1]["attrs"];
    let mut t = Vec::new();
    texts(&a["headers"]["default"], &mut t);
    assert_eq!(t, ["Shared"]);
    assert_eq!(a["pageStart"], 3);
    assert_eq!(a["pageFormat"], "upperLetter");
    // The last section has none of its own: linked, and numbered on.
    assert!(d["attrs"]["headers"].is_null() && d["attrs"]["pageStart"].is_null(), "{}", d["attrs"]);
}

#[test]
fn floating_pictures_and_text_boxes_keep_their_place() {
    let page = json!({"width": 8.5, "height": 11.0, "marginTop": 1.0, "marginRight": 1.0, "marginBottom": 1.0, "marginLeft": 1.0});
    // A 1x1 PNG.
    let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let p = |t: &str| json!({"type": "paragraph", "content": [{"type": "text", "text": t}]});
    let doc = json!({"type": "doc", "content": [
        {"type": "paragraph", "content": [
            {"type": "text", "text": "Logo"},
            {"type": "image", "attrs": {"src": png, "width": 100, "height": 50, "wrap": "behind", "align": "left", "relX": "page", "posX": 300.5, "relY": "page", "posY": 200.0}},
            {"type": "image", "attrs": {"src": png, "width": 80, "height": 40, "wrap": "square", "align": "right", "relX": "margin", "alignX": "right", "relY": "paragraph", "posY": 12.0}},
        ]},
        {"type": "textBox", "attrs": {"width": 150, "wrap": "front", "align": "left", "relX": "column", "posX": 50.0, "relY": "margin", "alignY": "bottom"}, "content": [p("Boxed")]},
        {"type": "textBox", "attrs": {"width": 120}, "content": [p("In line")]},
        p("End"),
    ]});
    let bytes = chaapa_core::json_to_docx(&json!({"doc": doc, "page": page})).unwrap();
    let xml = part(&bytes, "word/document.xml");
    assert!(xml.contains(r#"<wp:positionH relativeFrom="page"><wp:posOffset>2862263</wp:posOffset>"#), "{xml}");
    assert!(xml.contains(r#"behindDoc="1""#) && xml.contains(r#"<wp:positionH relativeFrom="margin"><wp:align>right</wp:align>"#));
    assert!(xml.contains(r#"<wp:positionV relativeFrom="margin"><wp:align>bottom</wp:align>"#));
    assert_eq!(xml.matches("<wp:anchor ").count(), 3, "{xml}");
    assert_eq!(xml.matches("<wp:inline ").count(), 1);

    let back = chaapa_core::docx_to_json(&bytes).unwrap();
    let d = &back["doc"];
    let imgs = find(d, "image");
    assert_eq!(imgs.len(), 2);
    let a = &imgs[0]["attrs"];
    assert_eq!((a["wrap"].as_str(), a["relX"].as_str(), a["relY"].as_str()), (Some("behind"), Some("page"), Some("page")));
    assert_eq!((a["posX"].as_f64(), a["posY"].as_f64()), (Some(300.5), Some(200.0)));
    let b = &imgs[1]["attrs"];
    assert_eq!((b["wrap"].as_str(), b["align"].as_str(), b["alignX"].as_str(), b["posY"].as_f64()), (Some("square"), Some("right"), Some("right"), Some(12.0)));
    let boxes = find(d, "textBox");
    assert_eq!(boxes.len(), 2);
    let t = &boxes[0]["attrs"];
    assert_eq!((t["wrap"].as_str(), t["relX"].as_str(), t["posX"].as_f64(), t["relY"].as_str(), t["alignY"].as_str()), (Some("front"), Some("column"), Some(50.0), Some("margin"), Some("bottom")));
    assert!(boxes[1]["attrs"]["wrap"].is_null(), "{}", boxes[1]["attrs"]);
    // And again, unchanged.
    let again = chaapa_core::docx_to_json(&chaapa_core::json_to_docx(&back).unwrap()).unwrap();
    assert_eq!(find(&again["doc"], "image"), imgs);
    assert_eq!(find(&again["doc"], "textBox"), boxes);
}

#[test]
fn a_vml_text_box_keeps_its_place() {
    let body = r#"<w:p><w:r><w:pict><v:shape xmlns:v="urn:schemas-microsoft-com:vml" style="position:absolute;margin-left:36pt;margin-top:1in;width:150pt;height:50pt;z-index:-1;mso-position-horizontal-relative:page;mso-position-vertical-relative:margin"><v:textbox><w:txbxContent><w:p><w:r><w:t>Old box</w:t></w:r></w:p></w:txbxContent></v:textbox><w10:wrap xmlns:w10="urn:schemas-microsoft-com:office:word" type="none"/></v:shape></w:pict></w:r></w:p>"#;
    let r = chaapa_core::docx_to_json(&docx(body, None)).unwrap();
    let boxes = find(&r["doc"], "textBox");
    assert_eq!(boxes.len(), 1);
    let a = &boxes[0]["attrs"];
    assert_eq!((a["wrap"].as_str(), a["relX"].as_str(), a["relY"].as_str()), (Some("behind"), Some("page"), Some("margin")));
    assert_eq!((a["posX"].as_f64(), a["posY"].as_f64(), a["width"].as_i64()), (Some(48.0), Some(96.0), Some(200)));
}

#[test]
fn a_vml_box_placed_from_a_margin_area_keeps_its_reference() {
    let body = r#"<w:p><w:r><w:pict><v:shape xmlns:v="urn:schemas-microsoft-com:vml" style="position:absolute;margin-left:0;margin-top:0;width:50pt;height:50pt;z-index:2;mso-position-horizontal-relative:right-margin-area;mso-position-vertical-relative:bottom-margin-area"><v:textbox><w:txbxContent><w:p><w:r><w:t>Note</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict></w:r></w:p>"#;
    let r = chaapa_core::docx_to_json(&docx(body, None)).unwrap();
    let a = &find(&r["doc"], "textBox")[0]["attrs"];
    assert_eq!((a["relX"].as_str(), a["relY"].as_str()), (Some("rightMargin"), Some("bottomMargin")), "{a}");
}

#[test]
fn a_floating_text_box_stays_in_its_paragraph() {
    let page = json!({"width": 8.5, "height": 11.0, "marginTop": 1.0, "marginRight": 1.0, "marginBottom": 1.0, "marginLeft": 1.0});
    let p = |t: &str| json!({"type": "paragraph", "content": [{"type": "text", "text": t}]});
    let fl = |t: &str| json!({"type": "textBox", "attrs": {"width": 150, "wrap": "square", "align": "left", "relX": "column", "posX": 0.0, "relY": "paragraph", "posY": 0.0}, "content": [p(t)]});
    let doc = json!({"type": "doc", "content": [
        p("Anchor"), fl("First"), fl("Second"),
        {"type": "textBox", "attrs": {"width": 120}, "content": [p("In line")]},
        p("End"),
    ]});
    let bytes = chaapa_core::json_to_docx(&json!({"doc": doc, "page": page})).unwrap();
    let xml = part(&bytes, "word/document.xml");
    // Both floating boxes are drawn in the paragraph they are measured from.
    // (No paragraph starts between "Anchor" and each box, the box's own text aside.)
    let after = &xml[xml.find(">Anchor<").unwrap()..];
    let first = after.find("<wp:anchor ").unwrap();
    assert!(!after[..first].contains("<w:p>") && !after[..first].contains("<w:p "), "{xml}");
    let rest = &after[after.find("</mc:AlternateContent>").unwrap()..];
    let second = rest.find("<wp:anchor ").unwrap();
    assert!(!rest[..second].contains("<w:p>") && !rest[..second].contains("<w:p "), "{xml}");
    // The box in line keeps a paragraph of its own.
    let third = &rest[rest.find("</mc:AlternateContent>").unwrap()..];
    assert!(third[..third.find("<wp:inline ").unwrap()].contains("<w:p>"));
    let back = chaapa_core::docx_to_json(&bytes).unwrap();
    assert_eq!(block_types(&back["doc"]), ["paragraph", "textBox", "textBox", "textBox", "paragraph"]);
    let mut t = Vec::new();
    texts(&back["doc"]["content"][0], &mut t);
    assert_eq!(t, ["Anchor"]);
}

#[test]
fn a_floating_text_box_that_starts_a_section_stays_in_it() {
    let page = json!({"width": 8.5, "height": 11.0, "marginTop": 1.0, "marginRight": 1.0, "marginBottom": 1.0, "marginLeft": 1.0});
    let mut next = page.clone();
    next["start"] = json!("nextPage");
    let p = |t: &str| json!({"type": "paragraph", "content": [{"type": "text", "text": t}]});
    let fl = json!({"type": "textBox", "attrs": {"width": 150, "wrap": "square", "align": "left", "relX": "column", "posX": 0.0, "relY": "paragraph", "posY": 0.0}, "content": [p("Box")]});
    let doc = json!({"type": "doc", "content": [
        p("Before"), {"type": "sectionBreak", "attrs": next}, fl, p("After"),
    ]});
    let bytes = chaapa_core::json_to_docx(&json!({"doc": doc, "page": page})).unwrap();
    let xml = part(&bytes, "word/document.xml");
    // The box is drawn after the paragraph that ends the first section.
    assert!(xml.find("<wp:anchor ").unwrap() > xml.find("</w:sectPr>").unwrap(), "{xml}");
    let back = chaapa_core::docx_to_json(&bytes).unwrap();
    assert_eq!(block_types(&back["doc"]), ["paragraph", "sectionBreak", "textBox", "paragraph"]);
}

#[test]
fn a_text_box_in_line_keeps_its_place_around_a_floating_picture() {
    let page = json!({"width": 8.5, "height": 11.0, "marginTop": 1.0, "marginRight": 1.0, "marginBottom": 1.0, "marginLeft": 1.0});
    let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let doc = json!({"type": "doc", "content": [
        {"type": "paragraph", "content": [{"type": "text", "text": "Before"}]},
        {"type": "textBox", "attrs": {"width": 200}, "content": [{"type": "paragraph", "content": [
            {"type": "text", "text": "Inside"},
            {"type": "image", "attrs": {"src": png, "width": 40, "height": 20, "wrap": "behind", "align": "left", "relX": "page", "posX": 300.0, "relY": "page", "posY": 200.0}},
        ]}]},
    ]});
    let bytes = chaapa_core::json_to_docx(&json!({"doc": doc, "page": page})).unwrap();
    let back = chaapa_core::docx_to_json(&bytes).unwrap();
    let boxes = find(&back["doc"], "textBox");
    assert_eq!(boxes.len(), 1);
    // The box stays in line: the picture's position is the picture's alone.
    let a = &boxes[0]["attrs"];
    assert!(a.get("wrap").is_none_or(|w| w.is_null()) && a.get("posX").is_none_or(|v| v.is_null()), "{a}");
    let imgs = find(&back["doc"], "image");
    assert_eq!(imgs.len(), 1);
    assert_eq!(imgs[0]["attrs"]["wrap"], "behind");
}

#[test]
fn a_drawing_placed_from_a_margin_area_keeps_its_reference() {
    let page = json!({"width": 8.5, "height": 11.0, "marginTop": 1.0, "marginRight": 1.0, "marginBottom": 1.0, "marginLeft": 1.0});
    let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let doc = json!({"type": "doc", "content": [{"type": "paragraph", "content": [
        {"type": "text", "text": "Text"},
        {"type": "image", "attrs": {"src": png, "width": 40, "height": 20, "wrap": "front", "align": "left", "relX": "rightMargin", "posX": 0.0, "relY": "bottomMargin", "alignY": "center"}},
    ]}]});
    let bytes = chaapa_core::json_to_docx(&json!({"doc": doc, "page": page})).unwrap();
    let xml = part(&bytes, "word/document.xml");
    assert!(xml.contains(r#"<wp:positionH relativeFrom="rightMargin"><wp:posOffset>0</wp:posOffset>"#), "{xml}");
    assert!(xml.contains(r#"<wp:positionV relativeFrom="bottomMargin"><wp:align>center</wp:align>"#), "{xml}");
    let back = chaapa_core::docx_to_json(&bytes).unwrap();
    let a = &find(&back["doc"], "image")[0]["attrs"];
    assert_eq!((a["relX"].as_str(), a["posX"].as_f64(), a["relY"].as_str(), a["alignY"].as_str()), (Some("rightMargin"), Some(0.0), Some("bottomMargin"), Some("center")), "{a}");
}

#[test]
fn a_floating_text_box_after_a_non_paragraph_gets_its_own() {
    let page = json!({"width": 8.5, "height": 11.0, "marginTop": 1.0, "marginRight": 1.0, "marginBottom": 1.0, "marginLeft": 1.0});
    let p = |t: &str| json!({"type": "paragraph", "content": [{"type": "text", "text": t}]});
    let fl = |t: &str| json!({"type": "textBox", "attrs": {"width": 150, "wrap": "behind", "align": "left", "relX": "column", "posX": 0.0, "relY": "paragraph", "posY": 10.0}, "content": [p(t)]});
    for before in [
        json!({"type": "codeBlock", "content": [{"type": "text", "text": "code"}]}),
        json!({"type": "horizontalRule"}),
        json!({"type": "pageBreak"}),
    ] {
        let doc = json!({"type": "doc", "content": [p("Top"), before.clone(), fl("Box"), p("End")]});
        let bytes = chaapa_core::json_to_docx(&json!({"doc": doc, "page": page})).unwrap();
        let xml = part(&bytes, "word/document.xml");
        // The box opens a paragraph of its own: one starts right before its drawing.
        let at = xml.find("<wp:anchor ").unwrap();
        let start = xml[..at].rfind("<w:p>").unwrap();
        assert!(!xml[start..at].contains("</w:p>"), "{before}: {xml}");
        assert!(xml[start..at].starts_with("<w:p><w:r>"), "{before}: {}", &xml[start..at]);
    }
    // After a list, it still goes into the list's last paragraph, as the editor measures it.
    let list = json!({"type": "bulletList", "content": [{"type": "listItem", "content": [p("Item")]}]});
    let doc = json!({"type": "doc", "content": [list, fl("Box"), p("End")]});
    let xml = part(&chaapa_core::json_to_docx(&json!({"doc": doc, "page": page})).unwrap(), "word/document.xml");
    let after = &xml[xml.find(">Item<").unwrap()..];
    assert!(!after[..after.find("<wp:anchor ").unwrap()].contains("<w:p>"), "{xml}");
}

#[test]
fn the_pageless_view_is_kept_as_web_layout() {
    let doc = json!({"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Hi"}]}]});
    let page = json!({"width": 8.5, "height": 11.0, "marginTop": 1.0, "marginRight": 1.0, "marginBottom": 1.0, "marginLeft": 1.0});
    let web = chaapa_core::json_to_docx(&json!({"doc": doc, "page": page, "view": "pageless"})).unwrap();
    assert_eq!(chaapa_core::docx_to_json(&web).unwrap()["view"], "pageless");
    let print = chaapa_core::json_to_docx(&json!({"doc": doc, "page": page})).unwrap();
    assert_eq!(chaapa_core::docx_to_json(&print).unwrap()["view"], "print");
}

#[test]
fn code_quotes_and_checklists_come_back_from_docx() {
    let t = |s: &str| json!({"type": "text", "text": s});
    let p = |s: &str| json!({"type": "paragraph", "content": [t(s)]});
    let doc = json!({"type": "doc", "content": [
        {"type": "paragraph", "content": [t("Run "), {"type": "text", "text": "cargo test", "marks": [{"type": "code"}]}, t(" now.")]},
        {"type": "codeBlock", "attrs": {"language": "rust"}, "content": [t("fn main() {\n    println!(\"hi\");\n}")]},
        {"type": "blockquote", "content": [p("Quoted one."), p("Quoted two.")]},
        p("Between."),
        {"type": "taskList", "content": [
            {"type": "taskItem", "attrs": {"checked": true}, "content": [p("Done")]},
            {"type": "taskItem", "attrs": {"checked": false}, "content": [p("To do")]},
        ]},
        {"type": "codeBlock", "content": [t("second")]},
    ]});
    let page = json!({"width": 8.5, "height": 11.0, "marginTop": 1.0, "marginRight": 1.0, "marginBottom": 1.0, "marginLeft": 1.0});
    let bytes = chaapa_core::json_to_docx(&json!({"doc": doc, "page": page})).unwrap();
    let back = chaapa_core::docx_to_json(&bytes).unwrap()["doc"].clone();
    let blocks = back["content"].as_array().unwrap();
    let types: Vec<&str> = blocks.iter().map(|b| b["type"].as_str().unwrap()).collect();
    assert_eq!(types, ["paragraph", "codeBlock", "blockquote", "paragraph", "taskList", "codeBlock"]);
    let code = &blocks[0]["content"][1];
    assert_eq!(code["text"], "cargo test");
    assert_eq!(code["marks"], json!([{"type": "code"}]));
    assert_eq!(blocks[1]["content"][0]["text"], "fn main() {\n    println!(\"hi\");\n}");
    assert_eq!(blocks[2]["content"].as_array().unwrap().len(), 2);
    assert_eq!(blocks[2]["content"][1]["content"][0]["text"], "Quoted two.");
    let items = blocks[4]["content"].as_array().unwrap();
    assert_eq!(items[0]["attrs"]["checked"], true);
    assert_eq!(items[0]["content"][0]["content"][0]["text"], "Done");
    assert_eq!(items[1]["attrs"]["checked"], false);
    assert_eq!(blocks[5]["content"][0]["text"], "second");
}
