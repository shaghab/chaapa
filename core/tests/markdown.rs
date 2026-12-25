use serde_json::{json, Value};
use std::path::Path;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

fn sample() -> String {
    std::fs::read_to_string(format!("{FIXTURES}/sample.md")).unwrap()
}

fn open(text: &str) -> Value {
    chaapa_core::md_to_json(text, Some(Path::new(FIXTURES)))
}

fn save(r: &Value) -> String {
    chaapa_core::json_to_md(&json!({"doc": r["doc"], "md": r["md"]}), Some(Path::new(FIXTURES))).text
}

fn find<'a>(v: &'a Value, ty: &str) -> Vec<&'a Value> {
    let mut out = Vec::new();
    if v["type"] == ty {
        out.push(v);
    }
    for c in v["content"].as_array().into_iter().flatten() {
        out.extend(find(c, ty));
    }
    for c in v["attrs"]["content"].as_array().into_iter().flatten() {
        out.extend(find(c, ty));
    }
    out
}

fn text(v: &Value) -> String {
    match v["text"].as_str() {
        Some(t) => t.to_string(),
        None => v["content"].as_array().into_iter().flatten().map(text).collect(),
    }
}

/// Opens and saves with no edits: the file comes back byte for byte.
fn unchanged(src: &str) {
    let r = open(src);
    assert_eq!(save(&r), src, "unchanged save differs for:\n{src}");
}

/// Saved afresh (as a new file would be), then opened again: the same document.
fn fresh(doc: &Value) -> (String, Value) {
    let md = chaapa_core::json_to_md(&json!({"doc": doc}), None).text;
    let back = open(&md)["doc"].clone();
    (md, back)
}

#[test]
fn reads_the_parts_of_a_markdown_file() {
    let r = open(&sample());
    let doc = &r["doc"];
    assert_eq!(r["view"], "pageless");
    let types: Vec<&str> = doc["content"].as_array().unwrap().iter().map(|b| b["type"].as_str().unwrap()).collect();
    assert_eq!(
        types,
        ["heading", "paragraph", "bulletList", "orderedList", "taskList", "blockquote", "codeBlock", "codeBlock", "table", "htmlBlock", "paragraph", "htmlBlock", "paragraph", "horizontalRule"],
        "{doc}"
    );
    let first = &doc["content"][1];
    let marks = |t: &str| {
        first["content"].as_array().unwrap().iter().find(|n| n["text"] == t).map(|n| n["marks"].clone()).unwrap_or(Value::Null)
    };
    assert_eq!(marks("emphasis"), json!([{"type": "italic"}]));
    assert_eq!(marks("strong"), json!([{"type": "bold"}]));
    assert_eq!(marks("gone"), json!([{"type": "strike"}]));
    assert_eq!(marks("code"), json!([{"type": "code"}]));
    assert_eq!(marks("link")[0]["attrs"]["href"], "https://example.com/docs");
    assert!(find(first, "hardBreak").len() == 1);
    assert!(text(first).contains("[link][docs]") || text(first).contains("link. A soft"), "a soft break is a space: {}", text(first));

    let list = &doc["content"][2];
    let item2 = &list["content"][1]["content"][0]["content"];
    let u = item2.as_array().unwrap().iter().find(|n| n["text"] == "underline").unwrap();
    assert_eq!(u["marks"], json!([{"type": "underline"}]));
    assert!(item2.as_array().unwrap().iter().any(|n| n["text"] == "2" && n["marks"] == json!([{"type": "subscript"}])));
    assert_eq!(find(list, "bulletList").len(), 2, "nested list");
    let ordered = &doc["content"][3];
    assert_eq!(ordered["attrs"]["start"], 1);
    assert_eq!(ordered["content"][0]["content"][0]["attrs"]["spaceAfter"], 8, "a loose list's items have room");
    let tasks = &doc["content"][4];
    assert_eq!(tasks["content"][0]["attrs"]["checked"], true);
    assert_eq!(tasks["content"][1]["attrs"]["checked"], false);
    assert_eq!(find(&doc["content"][5], "blockquote").len(), 2, "nested quote");
    assert_eq!(doc["content"][6]["attrs"]["language"], "rust");
    assert_eq!(text(&doc["content"][6]), "fn main() {\n    println!(\"hi\");\n}");
    let table = &doc["content"][8];
    assert_eq!(table["content"][0]["content"][0]["type"], "tableHeader");
    assert_eq!(table["content"][0]["content"][1]["content"][0]["attrs"]["textAlign"], "center");
    assert_eq!(text(&table["content"][1]["content"][2]), "c | d");
    let notes = find(doc, "footnote");
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0]["attrs"]["label"], "n1");
    assert_eq!(text(&notes[0]["attrs"]["content"][0]), "The first note.");
    assert_eq!(text(&notes[1]["attrs"]["content"][0]), "Second note, on two lines.");
    let img = find(doc, "image")[0];
    assert!(img["attrs"]["src"].as_str().unwrap().starts_with("data:image/png;base64,"), "a picture next to the file is loaded");
    assert_eq!(img["attrs"]["file"], "pic.png");
    assert_eq!(img["attrs"]["alt"], "Logo");
    assert_eq!(img["attrs"]["title"], "The logo");
    let auto = doc["content"][12]["content"].as_array().unwrap().iter().find(|n| n["text"] == "https://example.com/x").unwrap();
    assert_eq!(auto["marks"][0]["attrs"]["href"], "https://example.com/x");
}

#[test]
fn an_unchanged_file_is_saved_byte_for_byte() {
    unchanged(&sample());
    unchanged(&sample().replace('\n', "\r\n"));
    unchanged(&format!("\u{feff}{}", sample()));
    unchanged("");
    unchanged("Just text without a final line ending");
    unchanged("# Title\n\n\n\nFar apart.\n\n\n");
    unchanged("* a\n* b\n\n<!-- -->\n\n* c\n");
    unchanged("  Indented start\n");
    unchanged(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../README.md")).unwrap());
    unchanged("- [ ] \n-\n\n1.\n\n> - a\n>   b\n\n\tTabbed code\n\nSetext\n---\n\n[^missing] ref\n");
}

#[test]
fn an_edit_rewrites_only_the_block_that_changed() {
    let src = sample();
    let mut r = open(&src);
    // Change the paragraph with the notes; everything else must keep its text.
    let content = r["doc"]["content"].as_array_mut().unwrap();
    let p = content.iter_mut().find(|b| text(b).starts_with("Text with a note")).unwrap();
    p["content"][0]["text"] = json!("Changed text with a note");
    let out = save(&r);
    assert!(out.contains("Changed text with a note[^n1] and another[^2]."), "{out}");
    for kept in [
        "---\ntitle: Sample\ntags: [a, b]\n---\n\nProject Title\n=============\n\n",
        "Some *emphasis*, __strong__, ~~gone~~, `code`, and a [link][docs].\nA soft line break joins lines,  \nbut this one is hard.",
        "+ plus bullet\n+ another, with <u>underline</u> and H<sub>2</sub>O\n    + nested **bold _both_**",
        "1) first\n2) second\n\n3) loose third",
        "> A quote\n> over two lines.\n>\n> > Nested quote.",
        "~~~\ntilde fence\n~~~",
        "| c    | b      | c \\| d |".trim_start_matches("| c    | b      "),
        "<details>\n<summary>More</summary>",
        "[^n1]: The first note.",
        "[^2]: Second note,\n    on two lines.",
        "[docs]: https://example.com/docs \"Docs\"",
    ] {
        assert!(out.contains(kept), "lost {kept:?} in:\n{out}");
    }
    // And it reads back as the edited document.
    let back = open(&out);
    assert_eq!(text(&back["doc"]), text(&r["doc"]));
}

#[test]
fn a_new_document_is_written_in_plain_markdown() {
    let t = |s: &str| json!({"type": "text", "text": s});
    let m = |s: &str, marks: Value| json!({"type": "text", "text": s, "marks": marks});
    let p = |c: Value| json!({"type": "paragraph", "content": c});
    let doc = json!({"type": "doc", "content": [
        {"type": "heading", "attrs": {"level": 2}, "content": [t("Heading")]},
        p(json!([t("Plain "), m("bold", json!([{"type": "bold"}])), t(" "), m("bold italic ", json!([{"type": "bold"}, {"type": "italic"}])), t("and "), m("code", json!([{"type": "code"}])), t(" "), m("site", json!([{"type": "link", "attrs": {"href": "https://a.b/c d"}}]))])),
        p(json!([t("Stars * and _under_scores_ and [brackets] and <tags> and back\\slash and 1. and &amp; and ~tilde")])),
        p(json!([t("# not a heading")])),
        p(json!([t("- not a list")])),
        p(json!([t("12. not numbered")])),
        p(json!([m("under", json!([{"type": "underline"}])), t(" H"), m("2", json!([{"type": "subscript"}])), t("O x"), m("2", json!([{"type": "superscript"}]))])),
        {"type": "bulletList", "content": [
            {"type": "listItem", "content": [p(json!([t("one")])), {"type": "orderedList", "attrs": {"start": 3}, "content": [
                {"type": "listItem", "content": [p(json!([t("three")]))]},
                {"type": "listItem", "content": [p(json!([t("four")]))]},
            ]}]},
            {"type": "listItem", "content": [p(json!([t("two")]))]},
        ]},
        {"type": "taskList", "content": [
            {"type": "taskItem", "attrs": {"checked": true}, "content": [p(json!([t("done")]))]},
            {"type": "taskItem", "attrs": {"checked": false}, "content": [p(json!([t("todo")]))]},
        ]},
        {"type": "blockquote", "content": [p(json!([t("quoted")])), p(json!([t("again")]))]},
        {"type": "codeBlock", "attrs": {"language": "js"}, "content": [t("let a = `x`;\n```\nnested fence")]},
        {"type": "table", "content": [
            {"type": "tableRow", "content": [
                {"type": "tableHeader", "content": [p(json!([t("H1")]))]},
                {"type": "tableHeader", "content": [{"type": "paragraph", "attrs": {"textAlign": "right"}, "content": [t("H2")]}]},
            ]},
            {"type": "tableRow", "content": [
                {"type": "tableCell", "content": [p(json!([t("a|b")]))]},
                {"type": "tableCell", "content": [p(json!([t("line"), {"type": "hardBreak"}, t("two")]))]},
            ]},
        ]},
        {"type": "horizontalRule"},
        p(json!([t("Note here"), {"type": "footnote", "attrs": {"kind": "footnote", "content": [p(json!([t("The note.")]))]}}, t(".")])),
        {"type": "pageBreak"},
        p(json!([t("End"), {"type": "hardBreak"}, t("next line")])),
    ]});
    let (md, back) = fresh(&doc);
    // Same text and structure.
    assert_eq!(text(&back), text(&doc), "{md}");
    let types = |d: &Value| d["content"].as_array().unwrap().iter().map(|b| b["type"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let mut want = types(&doc);
    want.retain(|t| t != "pageBreak");
    assert_eq!(types(&back), want, "{md}");
    // Formatting comes back.
    let p1 = &back["content"][1]["content"];
    let find_t = |arr: &Value, s: &str| arr.as_array().unwrap().iter().find(|n| n["text"] == s).cloned().unwrap_or(Value::Null);
    assert_eq!(find_t(p1, "bold")["marks"], json!([{"type": "bold"}]), "{md}");
    let mut bi: Vec<String> = find_t(p1, "bold italic")["marks"].as_array().unwrap().iter().map(|m| m["type"].as_str().unwrap().to_string()).collect();
    bi.sort();
    assert_eq!(bi, ["bold", "italic"], "{md}");
    assert_eq!(find_t(p1, "code")["marks"], json!([{"type": "code"}]), "{md}");
    assert_eq!(find_t(p1, "site")["marks"][0]["attrs"]["href"], "https://a.b/c d", "{md}");
    let p7 = &back["content"][6]["content"];
    assert_eq!(find_t(p7, "under")["marks"], json!([{"type": "underline"}]), "{md}");
    assert!(md.contains("## Heading\n"), "{md}");
    // A list starting at 3 can't break into a line of text: a blank line comes first.
    assert!(md.contains("- one\n\n  3. three\n  4. four\n- two"), "{md}");
    // Right after another bullet list, a checklist takes the other bullet, or the two would be one list.
    assert!(md.contains("* [x] done\n* [ ] todo"), "{md}");
    assert!(md.contains("> quoted\n>\n> again"), "{md}");
    assert!(md.contains("````js\nlet a = `x`;\n```\nnested fence\n````"), "{md}");
    assert!(md.contains("| H1 | H2 |\n| --- | ---: |\n| a\\|b | line<br>two |"), "{md}");
    assert!(md.contains("Note here[^1].") && md.contains("[^1]: The note."), "{md}");
    assert!(md.contains("End\\\nnext line"), "{md}");
    assert_eq!(back["content"][14]["content"].as_array().unwrap().iter().filter(|n| n["type"] == "hardBreak").count(), 1);
    // Written afresh, it is stable: saving what was read gives the same text.
    assert_eq!(save(&open(&md)), md);
}

#[test]
fn pictures_keep_their_path_and_new_ones_go_in_assets() {
    let r = open("![Logo](pic.png)\n\n![web](https://example.com/a.png)\n");
    let imgs = find(&r["doc"], "image");
    assert!(imgs[0]["attrs"]["src"].as_str().unwrap().starts_with("data:image/png"));
    assert_eq!(imgs[1]["attrs"]["src"], "https://example.com/a.png");
    let mut doc = r["doc"].clone();
    // A pasted picture: a data URL with no file.
    let png = imgs[0]["attrs"]["src"].clone();
    doc["content"].as_array_mut().unwrap().push(json!({"type": "paragraph", "content": [{"type": "image", "attrs": {"src": png, "alt": "pasted"}}]}));
    let w = chaapa_core::json_to_md(&json!({"doc": doc, "md": r["md"]}), Some(Path::new(FIXTURES)));
    assert!(w.text.starts_with("![Logo](pic.png)\n\n![web](https://example.com/a.png)\n\n![pasted](assets/image-"), "{}", w.text);
    assert_eq!(w.assets.len(), 1);
    assert!(w.text.contains(&w.assets[0].0));
    assert_eq!(&w.assets[0].1[..4], b"\x89PNG");
}

#[test]
fn a_pipe_in_code_in_a_table_stays_in_its_cell() {
    let src = "| A | B |\n|---|---|\n| `a\\|b` | <kbd>x\\|y</kbd> |\n";
    let mut r = open(src);
    let cells = find(&r["doc"], "tableCell");
    assert_eq!(text(cells[0]), "a|b");
    // Change the table so that it is written afresh.
    r["doc"]["content"][0]["content"][0]["content"][0]["content"][0]["content"][0]["text"] = json!("C");
    let out = save(&r);
    assert!(out.starts_with("| C |") && out.contains("`a\\|b`") && out.contains("<kbd>x\\|y</kbd>"), "{out}");
    let again = open(&out);
    let cells = find(&again["doc"], "tableCell");
    assert_eq!(cells.len(), 2, "{out}");
    assert_eq!(text(cells[0]), "a|b");
}

#[test]
fn saved_in_another_folder_its_pictures_go_with_it() {
    let src = "![Logo](pic.png)\n\n![Up](../fixtures/pic.png)\n\n![web](https://example.com/a.png)\n";
    let r = open(src);
    let elsewhere = Path::new(FIXTURES).join("elsewhere");
    let w = chaapa_core::json_to_md(&json!({"doc": r["doc"], "md": r["md"]}), Some(&elsewhere));
    // The picture beside the file is saved beside it in its new folder, under the same name.
    assert_eq!(w.assets[0].0, "pic.png");
    assert_eq!(&w.assets[0].1[..4], b"\x89PNG");
    // One from outside the folder can't be: it goes into assets.
    assert_eq!(w.assets.len(), 2);
    assert!(w.assets[1].0.starts_with("assets/image-"));
    assert!(w.text.starts_with("![Logo](pic.png)\n\n![Up](assets/image-"), "{}", w.text);
    assert!(w.text.ends_with("![web](https://example.com/a.png)\n"), "{}", w.text);
    // Saved in its own folder, nothing moves.
    let w = chaapa_core::json_to_md(&json!({"doc": r["doc"], "md": r["md"]}), Some(Path::new(FIXTURES)));
    assert!(w.assets.is_empty() && w.text == src);
}

#[test]
fn a_picture_copied_over_a_different_one_takes_a_free_name() {
    let dir = std::env::temp_dir().join(format!("chaapa-md-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("pic.png"), b"another picture").unwrap();
    let r = open("![Logo](pic.png)\n");
    let w = chaapa_core::json_to_md(&json!({"doc": r["doc"], "md": r["md"]}), Some(&dir));
    assert_eq!(w.text, "![Logo](pic-2.png)\n");
    assert_eq!(w.assets.len(), 1);
    assert_eq!(w.assets[0].0, "pic-2.png");
    assert_eq!(w.renamed, vec![("pic.png".to_string(), "pic-2.png".to_string())]);
    // The open document follows the new name (as the app does); saved again there, it keeps it.
    let mut doc = r["doc"].clone();
    doc["content"][0]["content"][0]["attrs"]["file"] = json!("pic-2.png");
    std::fs::write(dir.join("pic-2.png"), &w.assets[0].1).unwrap();
    let again = chaapa_core::md_to_json(&w.text, Some(&dir));
    let w2 = chaapa_core::json_to_md(&json!({"doc": doc, "md": again["md"]}), Some(&dir));
    assert_eq!(w2.text, "![Logo](pic-2.png)\n");
    assert!(w2.renamed.is_empty());
    // The same picture already there: it is used as it is.
    std::fs::copy(Path::new(FIXTURES).join("pic.png"), dir.join("pic.png")).unwrap();
    let w = chaapa_core::json_to_md(&json!({"doc": r["doc"], "md": r["md"]}), Some(&dir));
    assert_eq!(w.text, "![Logo](pic.png)\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_edit_to_any_copy_of_a_repeated_note_is_saved() {
    let src = "One[^a] and two[^a].\n\n[^a]: The note.\n";
    let mut r = open(src);
    let notes = find(&r["doc"], "footnote");
    assert_eq!(notes.len(), 2);
    // Edit the second reference's copy only.
    r["doc"]["content"][0]["content"][3]["attrs"]["content"][0]["content"][0]["text"] = json!("Edited note.");
    assert_eq!(r["doc"]["content"][0]["content"][3]["type"], "footnote");
    let out = save(&r);
    assert_eq!(out, "One[^a] and two[^a].\n\n[^a]: Edited note.\n");
}

#[test]
fn lists_and_quotes_in_a_table_cell_keep_their_text() {
    let cell = |content: Value| json!({"type": "tableCell", "content": content});
    let p = |t: &str| json!({"type": "paragraph", "content": [{"type": "text", "text": t}]});
    let doc = json!({"type": "doc", "content": [{"type": "table", "content": [
        {"type": "tableRow", "content": [cell(json!([p("A")])), cell(json!([p("B")]))]},
        {"type": "tableRow", "content": [
            cell(json!([p("Intro"), {"type": "bulletList", "content": [
                {"type": "listItem", "content": [p("one")]},
                {"type": "listItem", "content": [p("two"), {"type": "orderedList", "attrs": {"start": 3}, "content": [{"type": "listItem", "content": [p("three")]}]}]},
            ]}])),
            cell(json!([{"type": "blockquote", "content": [p("quoted")]}, {"type": "taskList", "content": [{"type": "taskItem", "attrs": {"checked": true}, "content": [p("done")]}]}])),
        ]},
    ]}]});
    let (md, _) = fresh(&doc);
    assert_eq!(md, "| A | B |\n| --- | --- |\n| Intro<br>• one<br>• two<br>3. three | quoted<br>☒ done |\n", "{md}");
}

#[test]
fn pipes_in_links_and_pictures_in_a_table_are_escaped() {
    let src = "| A |\n|---|\n| ![A\\|B](pic.png \"t\\|u\") [x](https://e.com/?a\\|b) |\n";
    let mut r = open(src);
    let img = &find(&r["doc"], "image")[0]["attrs"];
    assert_eq!(img["alt"], "A|B");
    r["doc"]["content"][0]["content"][0]["content"][0]["content"][0]["content"][0]["text"] = json!("C");
    let out = save(&r);
    assert!(out.starts_with("| C |"), "{out}");
    let again = open(&out);
    let cells = find(&again["doc"], "tableCell");
    assert_eq!(cells.len(), 1, "{out}");
    let img = &find(&again["doc"], "image")[0]["attrs"];
    assert_eq!((img["alt"].as_str(), img["title"].as_str()), (Some("A|B"), Some("t|u")), "{out}");
    let link = text(cells[0]);
    assert!(link.contains('x'), "{out}");
}

#[test]
fn emphasis_inside_a_word_uses_asterisks() {
    let r = open("Some _style_ here.\n");
    let mut doc = r["doc"].clone();
    doc["content"].as_array_mut().unwrap().push(json!({"type": "paragraph", "content": [
        {"type": "text", "text": "foo"},
        {"type": "text", "text": "bar", "marks": [{"type": "italic"}]},
        {"type": "text", "text": " and "},
        {"type": "text", "text": "big", "marks": [{"type": "bold"}]},
        {"type": "text", "text": "ger"},
    ]}));
    let out = chaapa_core::json_to_md(&json!({"doc": doc, "md": r["md"]}), None).text;
    assert_eq!(out, "Some _style_ here.\n\nfoo*bar* and **big**ger\n");
    // Read back: still italic and bold.
    let back = open(&out);
    let p = &back["doc"]["content"][1]["content"];
    assert_eq!(p[1]["marks"][0]["type"], "italic", "{out}");
    assert_eq!(p[3]["marks"][0]["type"], "bold", "{out}");
}

#[test]
fn an_encoded_picture_address_is_copied_under_its_real_name() {
    let src_dir = std::env::temp_dir().join(format!("chaapa-enc-a-{}", std::process::id()));
    let dst_dir = std::env::temp_dir().join(format!("chaapa-enc-b-{}", std::process::id()));
    std::fs::create_dir_all(&src_dir).unwrap();
    std::fs::create_dir_all(&dst_dir).unwrap();
    std::fs::copy(Path::new(FIXTURES).join("pic.png"), src_dir.join("my picture.png")).unwrap();
    let r = chaapa_core::md_to_json("![P](my%20picture.png)\n", Some(&src_dir));
    let w = chaapa_core::json_to_md(&json!({"doc": r["doc"], "md": r["md"]}), Some(&dst_dir));
    assert_eq!(w.text, "![P](my%20picture.png)\n");
    assert_eq!(w.assets[0].0, "my picture.png");
    // Taken by another picture: a free name, and the address follows it, encoded.
    std::fs::write(dst_dir.join("my picture.png"), b"other").unwrap();
    let w = chaapa_core::json_to_md(&json!({"doc": r["doc"], "md": r["md"]}), Some(&dst_dir));
    assert_eq!(w.text, "![P](my%20picture-2.png)\n");
    assert_eq!(w.assets[0].0, "my picture-2.png");
    std::fs::remove_dir_all(&src_dir).unwrap();
    std::fs::remove_dir_all(&dst_dir).unwrap();
}

#[test]
fn a_heading_ending_in_hashes_keeps_them() {
    let h = |t: &str| json!({"type": "heading", "attrs": {"level": 2}, "content": [{"type": "text", "text": t}]});
    let doc = json!({"type": "doc", "content": [h("Issue #"), h("##"), h("C#"), h("Tag ##x")]});
    let (md, back) = fresh(&doc);
    assert_eq!(md, "## Issue \\#\n\n## \\##\n\n## C#\n\n## Tag ##x\n", "{md}");
    let texts: Vec<String> = back["content"].as_array().unwrap().iter().map(text).collect();
    assert_eq!(texts, ["Issue #", "##", "C#", "Tag ##x"]);
}

#[test]
fn back_to_markdown_after_word_its_pictures_still_go_with_it() {
    // Opened as Markdown, saved as Word (the app keeps only where it came from), then as Markdown
    // in another folder: the picture beside the original file is copied there.
    let r = open("![Logo](pic.png)\n");
    let elsewhere = Path::new(FIXTURES).join("elsewhere");
    let md = json!({"base": r["md"]["base"]});
    let w = chaapa_core::json_to_md(&json!({"doc": r["doc"], "md": md}), Some(&elsewhere));
    assert_eq!(w.text, "![Logo](pic.png)\n");
    assert_eq!(w.assets.len(), 1);
    assert_eq!(w.assets[0].0, "pic.png");
    // In its own folder, nothing to copy.
    let w = chaapa_core::json_to_md(&json!({"doc": r["doc"], "md": md}), Some(Path::new(FIXTURES)));
    assert!(w.assets.is_empty());
}

#[test]
fn emphasis_that_delimiters_cannot_hold_uses_tags() {
    let t = |text: &str, marks: Value| json!({"type": "text", "text": text, "marks": marks});
    let plain = |text: &str| json!({"type": "text", "text": text});
    let p = |c: Vec<Value>| json!({"type": "paragraph", "content": c});
    let doc = json!({"type": "doc", "content": [
        p(vec![plain("Hello"), t("!", json!([{"type": "bold"}])), plain("world")]),
        p(vec![plain("a "), t("(note)", json!([{"type": "italic"}])), plain(" b")]),
        p(vec![plain("x"), t("y.", json!([{"type": "italic"}])), plain("z")]),
        p(vec![t("bold", json!([{"type": "bold"}])), plain(" and "), t("both", json!([{"type": "bold"}, {"type": "italic"}]))]),
    ]});
    let (md, back) = fresh(&doc);
    assert_eq!(md, "Hello<strong>!</strong>world\n\na *(note)* b\n\nx<em>y.</em>z\n\n**bold** and ***both***\n", "{md}");
    let marks = |i: usize, k: usize| -> Vec<String> {
        back["content"][i]["content"][k]["marks"].as_array().into_iter().flatten().map(|m| m["type"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(text(&back["content"][0]), "Hello!world");
    assert_eq!(marks(0, 1), ["bold"]);
    assert_eq!(text(&back["content"][2]), "xy.z");
    assert_eq!(marks(2, 1), ["italic"]);
}

#[test]
fn emphasis_reads_back_whatever_is_around_it() {
    let sides = ["", "a", "!", "a ", "a!", "("];
    let insides = ["b", "!", "b!", "!b", "(b)", "b c"];
    for style in ["*x*", "_x_"] {
        // The file's own style is learned from its emphasis.
        let r = open(&format!("{style} and {}\n", style.replace('x', "y").replace('*', "**").replace('_', "__")));
        for mark in ["italic", "bold"] {
            for before in sides {
                for inside in insides {
                    for after in sides.iter().map(|s| s.chars().rev().collect::<String>()) {
                        let mut c = vec![];
                        if !before.is_empty() { c.push(json!({"type": "text", "text": before})); }
                        c.push(json!({"type": "text", "text": inside, "marks": [{"type": mark}]}));
                        if !after.is_empty() { c.push(json!({"type": "text", "text": after})); }
                        let doc = json!({"type": "doc", "content": [{"type": "paragraph", "content": c}]});
                        let out = chaapa_core::json_to_md(&json!({"doc": doc, "md": r["md"]}), None).text;
                        let back = open(&out);
                        let p = &back["doc"]["content"][0];
                        let marked: String = p["content"].as_array().unwrap().iter()
                            .filter(|n| n["marks"].as_array().is_some_and(|m| m.iter().any(|m| m["type"] == mark)))
                            .filter_map(|n| n["text"].as_str()).collect();
                        assert_eq!(text(p), format!("{before}{inside}{after}"), "{out}");
                        assert_eq!(marked, inside, "{style} {mark}: {out}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_note_definition_nothing_refers_to_is_kept() {
    let src = "Text.\n\n[^draft]: Keep this note.\n\nMore[^a].\n\n[^a]: Used.\n";
    let mut r = open(src);
    r["doc"]["content"][0]["content"][0]["text"] = json!("Edited.");
    assert_eq!(save(&r), src.replace("Text.", "Edited."));
    // A note the text referred to goes when its reference is deleted.
    let mut r = open(src);
    let p = r["doc"]["content"][1]["content"].as_array_mut().unwrap();
    p.retain(|n| n["type"] != "footnote");
    let out = save(&r);
    assert!(out.contains("[^draft]: Keep this note.") && !out.contains("Used."), "{out}");
}

#[test]
fn a_new_note_does_not_take_the_number_of_a_kept_definition() {
    let src = "Text.\n\n[^1]: Keep this draft.\n";
    let mut r = open(src);
    let p = r["doc"]["content"][0]["content"].as_array_mut().unwrap();
    p.push(json!({"type": "footnote", "attrs": {"kind": "footnote", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "New."}]}]}}));
    let out = save(&r);
    assert_eq!(out, "Text.[^2]\n\n[^1]: Keep this draft.\n\n[^2]: New.\n", "{out}");
}

#[test]
fn web_addresses_read_back_as_the_same_link() {
    let link = |u: &str| json!({"type": "text", "text": u, "marks": [{"type": "link", "attrs": {"href": u}}]});
    let plain = |t: &str| json!({"type": "text", "text": t});
    let p = |c: Vec<Value>| json!({"type": "paragraph", "content": c});
    let doc = json!({"type": "doc", "content": [
        p(vec![plain("See "), link("https://example.com"), plain("suffix")]),
        p(vec![plain("Go "), link("https://example.com/x"), plain(".")]),
        p(vec![plain("Go "), link("https://example.com/a."), plain(" b")]),
        p(vec![plain("x"), link("https://e.com")]),
        p(vec![link("https://e.com/q?a=1"), plain(".x")]),
    ]});
    let (md, back) = fresh(&doc);
    assert_eq!(md, "See <https://example.com>suffix\n\nGo https://example.com/x.\n\nGo <https://example.com/a.> b\n\nx<https://e.com>\n\n<https://e.com/q?a=1>.x\n", "{md}");
    for (k, href) in ["https://example.com", "https://example.com/x", "https://example.com/a.", "https://e.com", "https://e.com/q?a=1"].iter().enumerate() {
        let links: Vec<&Value> = back["content"][k]["content"].as_array().unwrap().iter().filter(|n| link_of_test(n).is_some()).collect();
        assert_eq!(links.len(), 1, "{md}");
        assert_eq!(link_of_test(links[0]), Some(*href), "{md}");
        assert_eq!(links[0]["text"], *href, "{md}");
    }
}

fn link_of_test(n: &Value) -> Option<&str> {
    n["marks"].as_array()?.iter().find(|m| m["type"] == "link")?["attrs"]["href"].as_str()
}

#[test]
fn link_addresses_with_entities_and_backslashes_read_back_the_same() {
    let link = |t: &str, u: &str| json!({"type": "text", "text": t, "marks": [{"type": "link", "attrs": {"href": u}}]});
    let hrefs = ["https://example.com/?q=&copy;", "https://e.com/a&amp;b&#65;&#x41;", "https://e.com/a\\*b", "https://e.com/?a=1&b=2", "a b&copy;.html"];
    let doc = json!({"type": "doc", "content": hrefs.iter().map(|h| json!({"type": "paragraph", "content": [link("label", h)]})).collect::<Vec<_>>()});
    let (md, back) = fresh(&doc);
    assert!(md.contains("?a=1&b=2"), "{md}");
    for (k, h) in hrefs.iter().enumerate() {
        assert_eq!(link_of_test(&back["content"][k]["content"][0]), Some(*h), "{md}");
    }
    // A link whose text is its address, too.
    let hrefs = ["https://e.com/?q=&copy;", "https://e.com/?q=&copy;x", "https://e.com/a\\*b"];
    let doc = json!({"type": "doc", "content": hrefs.iter().map(|h| json!({"type": "paragraph", "content": [link(h, h), {"type": "text", "text": " end"}]})).collect::<Vec<_>>()});
    let (md, back) = fresh(&doc);
    for (k, h) in hrefs.iter().enumerate() {
        let n = &back["content"][k]["content"][0];
        assert_eq!((link_of_test(n), n["text"].as_str()), (Some(*h), Some(*h)), "{md}");
    }
    // Pictures use the same addresses.
    let doc = json!({"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "image", "attrs": {"src": "pic&copy;.png", "alt": "p"}}]}]});
    let (md, back) = fresh(&doc);
    assert_eq!(back["content"][0]["content"][0]["attrs"]["src"], "pic&copy;.png", "{md}");
}

#[test]
fn picture_descriptions_and_titles_read_back_the_same() {
    let alts = ["Figure [1]", "a *b* _c_ `d`", "x\\y \\* <b> ~s~ ![n]", "&copy; & AT&T", "end\\", "]"];
    let titles = ["say \"hi\"", "back\\slash \\\"", "&amp; and &"];
    let mut content = Vec::new();
    for (k, alt) in alts.iter().enumerate() {
        let t = titles[k % titles.len()];
        content.push(json!({"type": "paragraph", "content": [{"type": "image", "attrs": {"src": "pic.png", "alt": alt, "title": t}}, {"type": "text", "text": " and ", "marks": [{"type": "link", "attrs": {"href": "https://e.com", "title": t}}]}]}));
    }
    let (md, back) = fresh(&json!({"type": "doc", "content": content}));
    for (k, alt) in alts.iter().enumerate() {
        let t = titles[k % titles.len()];
        let img = &back["content"][k]["content"][0]["attrs"];
        assert_eq!((img["alt"].as_str(), img["title"].as_str()), (Some(*alt), Some(t)), "{md}");
        let l = back["content"][k]["content"][1]["marks"].as_array().unwrap().iter().find(|m| m["type"] == "link").unwrap();
        assert_eq!(l["attrs"]["title"].as_str(), Some(t), "{md}");
    }
}

#[test]
fn text_that_looks_like_an_entity_stays_text() {
    let texts = ["&NotEqualTilde; and &CounterClockwiseContourIntegral;", "&copy; &#169; &#xA9; &#1234567; &#x10FFFF;", "AT&T & a&b; &; &#; &#x;"];
    let doc = json!({"type": "doc", "content": texts.iter().map(|t| json!({"type": "paragraph", "content": [{"type": "text", "text": t}]})).collect::<Vec<_>>()});
    let (md, back) = fresh(&doc);
    for (k, t) in texts.iter().enumerate() {
        assert_eq!(back["content"][k]["content"][0]["text"].as_str(), Some(*t), "{md}");
    }
}

#[test]
fn embedded_pictures_stay_in_the_text_when_asked() {
    let png = open("![Logo](pic.png)\n")["doc"]["content"][0]["content"][0]["attrs"]["src"].clone();
    let doc = json!({"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "image", "attrs": {"src": png, "alt": "p"}}]}]});
    let w = chaapa_core::json_to_md(&json!({"doc": doc, "embed": true}), None);
    assert!(w.assets.is_empty());
    assert!(w.text.starts_with("![p](data:image/png;base64,"), "{}", w.text);
    // Read back, it is the same picture.
    let back = open(&w.text);
    assert_eq!(back["doc"]["content"][0]["content"][0]["attrs"]["src"], png);
}

#[test]
fn notes_keep_their_labels_and_new_ones_are_numbered() {
    let src = "A[^x] and B[^1].\n\n[^x]: Ex.\n[^1]: One.\n";
    let r = open(src);
    let mut doc = r["doc"].clone();
    // Add a new note and change the text of x.
    let para = &mut doc["content"][0]["content"];
    para.as_array_mut().unwrap().push(json!({"type": "footnote", "attrs": {"kind": "footnote", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "New."}]}]}}));
    para[1]["attrs"]["content"][0]["content"][0]["text"] = json!("Ex changed.");
    let out = chaapa_core::json_to_md(&json!({"doc": doc, "md": r["md"]}), Some(Path::new(FIXTURES))).text;
    assert!(out.starts_with("A[^x] and B[^1].[^2]\n"), "{out}");
    assert!(out.contains("[^x]: Ex changed.") && out.contains("[^1]: One.") && out.contains("[^2]: New."), "{out}");
}

#[test]
fn unknown_html_and_link_definitions_are_kept() {
    unchanged("Press <kbd>Ctrl</kbd>.\n\n<div align=\"center\">\n  <img src=\"x.png\">\n</div>\n\nSee [the docs].\n\n[the docs]: https://x.y\n");
    let r = open("Press <kbd>Ctrl</kbd>.\n\nSee [the docs].\n\n[the docs]: https://x.y\n");
    let kbd = r["doc"]["content"][0]["content"].as_array().unwrap().iter().find(|n| n["text"] == "<kbd>").unwrap().clone();
    assert_eq!(kbd["marks"], json!([{"type": "rawHtml"}]));
    // Edit the first paragraph: the reference link and its definition keep working.
    let mut doc = r["doc"].clone();
    doc["content"][0]["content"][0]["text"] = json!("Hit ");
    let out = chaapa_core::json_to_md(&json!({"doc": doc, "md": r["md"]}), Some(Path::new(FIXTURES))).text;
    assert_eq!(out, "Hit <kbd>Ctrl</kbd>.\n\nSee [the docs].\n\n[the docs]: https://x.y\n");
}

#[test]
fn what_markdown_cannot_keep_is_named() {
    let doc = json!({"type": "doc", "attrs": {"headers": {"default": {"type": "doc"}}}, "content": [
        {"type": "paragraph", "attrs": {"textAlign": "center"}, "content": [{"type": "text", "text": "x", "marks": [{"type": "textStyle", "attrs": {"color": "#ff0000", "fontFamily": "Arial"}}]}]},
        {"type": "pageBreak"},
    ]});
    let l = chaapa_core::md_losses(&doc);
    for w in ["alignment", "font colours", "fonts", "headers and footers", "page and section breaks"] {
        assert!(l.contains(&w), "{l:?}");
    }
    assert!(chaapa_core::md_losses(&open(&sample())["doc"]).is_empty());
}

/// Deleting any one block and saving gives a file that reads back as the rest of the
/// document: the kept blocks' text and the space between them stay sound.
fn delete_each_block(src: &str) {
    let r = open(src);
    let blocks = r["doc"]["content"].as_array().unwrap().clone();
    for k in 0..blocks.len() {
        let mut doc = r["doc"].clone();
        doc["content"].as_array_mut().unwrap().remove(k);
        let out = chaapa_core::json_to_md(&json!({"doc": doc, "md": r["md"]}), Some(Path::new(FIXTURES))).text;
        let back = open(&out)["doc"].clone();
        let mut want: Vec<String> = doc["content"].as_array().unwrap().iter().map(text).collect();
        let mut got: Vec<String> = back["content"].as_array().unwrap().iter().map(text).collect();
        want.retain(|t| !t.is_empty());
        got.retain(|t| !t.is_empty());
        assert_eq!(got, want, "after deleting block {k}:\n{out}");
    }
}

#[test]
fn deleting_any_block_keeps_the_others() {
    delete_each_block(&sample());
    delete_each_block(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../README.md")).unwrap());
}

#[test]
fn notes_and_link_definitions_keep_their_order_after_an_edit() {
    let src = "Text[^a] and [a link][l].\n\nMore[^b].\n\n[^a]: A note.\n\n[l]: https://example.com\n\n[^b]: Another.\n";
    let mut r = open(src);
    let t = &mut r["doc"]["content"][1]["content"][0]["text"];
    *t = json!("Edited");
    let out = save(&r);
    assert_eq!(out, src.replacen("More[^b]", "Edited[^b]", 1), "{out}");
}
