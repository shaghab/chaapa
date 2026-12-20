//! Document model (TipTap JSON) -> DOCX.

use base64::Engine;
use serde_json::Value;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;

use crate::PageSetup;

const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" mc:Ignorable="w14""#;
const REL_HEADER: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/header";
const REL_FOOTER: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer";
const REL_FOOTNOTES: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes";
const REL_ENDNOTES: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/endnotes";
const REL_COMMENTS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";
const CT_MAIN: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.";
const REL_HYPERLINK: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";
const REL_IMAGE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            // Characters that are illegal in XML 1.0.
            c if (c as u32) < 0x20 && c != '\t' && c != '\n' && c != '\r' => {}
            c => o.push(c),
        }
    }
    o
}

fn hex(c: &str) -> Option<String> {
    let c = c.trim().trim_start_matches('#');
    let c = if c.len() == 3 { c.chars().flat_map(|ch| [ch, ch]).collect() } else { c.to_string() };
    if c.len() == 6 && c.chars().all(|ch| ch.is_ascii_hexdigit()) {
        Some(c.to_ascii_uppercase())
    } else if let Some(rgb) = c.strip_prefix("rgb(").or_else(|| c.strip_prefix("rgba(")) {
        let p: Vec<u8> = rgb.trim_end_matches(')').split(',').take(3).filter_map(|x| x.trim().parse().ok()).collect();
        (p.len() == 3).then(|| format!("{:02X}{:02X}{:02X}", p[0], p[1], p[2]))
    } else {
        None
    }
}

fn pt(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().trim_end_matches("pt").trim().parse().ok(),
        _ => None,
    }
}

fn arr(v: &Value) -> &[Value] {
    v.get("content").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

struct Rel {
    id: String,
    kind: &'static str,
    target: String,
    external: bool,
}

struct Writer {
    body: String,
    rels: Vec<Rel>,
    media: Vec<(String, Vec<u8>)>,
    /// (numId, abstractNumId, level, start) for every list instance.
    nums: Vec<(u32, u32, u32, i64)>,
    drawing_id: u32,
    text_width: f64,
    /// Bodies of footnotes and endnotes (ids start at 1) and their parts' rels.
    footnotes: Vec<String>,
    endnotes: Vec<String>,
    note_rels: Vec<Rel>,
    /// Run put at the start of the next paragraph (a note's own number).
    para_prefix: Option<String>,
    /// A w:sectPr for the next paragraph written (the last of its section).
    sect_ppr: Option<String>,
    /// Where the current section's text starts in `body`: a floating box is put back
    /// only into a paragraph of its own section.
    region_start: usize,
    /// Where `body` ended after the last paragraph written: a floating box goes back only
    /// into a paragraph (not a code line, rule or page break written as one).
    para_end: usize,
    /// Comment id -> (number, first node, last node) by node address.
    comment_ids: HashMap<String, (u32, usize, usize)>,
    change_id: u32,
    /// Extra parts: (file name, content-type suffix, xml, rels).
    parts: Vec<(String, &'static str, String, Vec<Rel>)>,
}

#[derive(Clone, Copy, Default)]
struct ParaCtx {
    num: Option<(u32, u32)>,
    extra_indent: u32,
    /// Inside a quote: paragraphs take the Quote style.
    quote: bool,
}

pub fn write_docx(doc: &Value, page: &PageSetup, pageless: bool) -> Result<Vec<u8>, String> {
    let mut w = Writer {
        body: String::new(),
        rels: Vec::new(),
        media: Vec::new(),
        nums: Vec::new(),
        drawing_id: 0,
        text_width: ((page.width - page.margin_left - page.margin_right) * 1440.0).max(1440.0),
        footnotes: Vec::new(),
        endnotes: Vec::new(),
        note_rels: Vec::new(),
        para_prefix: None,
        sect_ppr: None,
        region_start: 0,
        para_end: 0,
        comment_ids: HashMap::new(),
        change_id: 0,
        parts: Vec::new(),
    };
    let attrs = &doc["attrs"];
    // Comments: number them and find where each one's range starts and ends.
    if let Some(cs) = attrs["comments"].as_object() {
        let mut spans: HashMap<String, (usize, usize)> = HashMap::new();
        find_comment_spans(doc, &mut spans);
        let mut n = 0;
        for id in cs.keys() {
            if let Some(&(first, last)) = spans.get(id) {
                w.comment_ids.insert(id.clone(), (n, first, last));
                n += 1;
            }
        }
    }

    let regions = regions(arr(doc), page, attrs);
    // Headers and footers go first so their parts get low numbers. Each section
    // writes its own; one without a kind is linked to the previous section's.
    // They go on the first Word section of an editor section (a columns block
    // in it is a Word section of its own, linked to the one before).
    let mut refs: Vec<String> = Vec::new();
    for r in &regions {
        let mut out = String::new();
        if r.first {
            for (key, tag, rel, ct) in [("headers", "header", REL_HEADER, "header+xml"), ("footers", "footer", REL_FOOTER, "footer+xml")] {
                for kind in ["default", "first", "even"] {
                    let Some(part) = r.props[key].get(kind).filter(|p| p.is_object()) else { continue };
                    let text = r.page.width - r.page.margin_left - r.page.margin_right;
                    w.text_width = (text * 1440.0).max(1440.0);
                    let (xml, rels) = w.capture(Vec::new(), |w| {
                        w.blocks(arr(part), ParaCtx::default(), 0);
                        if !w.body.ends_with("</w:p>") {
                            w.body.push_str("<w:p/>");
                        }
                    });
                    let root = if tag == "header" { "hdr" } else { "ftr" };
                    let file = format!("{tag}{}.xml", w.parts.len() + 1);
                    let xml = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:{root} {NS}>{xml}</w:{root}>"#);
                    let rid = w.rel(rel, file.clone(), false);
                    let _ = write!(out, r#"<w:{tag}Reference w:type="{kind}" r:id="{rid}"/>"#);
                    w.parts.push((file, ct, xml, rels));
                }
            }
        }
        refs.push(out);
    }

    let n = regions.len();
    for (i, r) in regions.iter().enumerate() {
        // In columns, a table or picture has one column's width.
        let text = r.page.width - r.page.margin_left - r.page.margin_right;
        let cols = f64::from(r.cols.max(1));
        w.text_width = (((text - r.space * (cols - 1.0)) / cols) * 1440.0).max(1440.0);
        let sect = sect_pr(r, &refs[i]);
        let last = i + 1 == n;
        w.region_start = w.body.len();
        for (k, b) in r.blocks.iter().enumerate() {
            // The section's properties ride on its last paragraph when there is one.
            // (Not on an empty one: reading drops a paragraph that only ends a section.)
            if !last && k + 1 == r.blocks.len() && carries_sect(b) {
                w.sect_ppr = Some(sect.clone());
            }
            w.block(b, ParaCtx::default(), 0);
        }
        if last {
            // A document must end in a paragraph (and so must a table's neighbour).
            if !w.body.ends_with("</w:p>") {
                w.body.push_str("<w:p/>");
            }
            w.body.push_str(&sect);
        } else if let Some(sect) = w.sect_ppr.take().or_else(|| (!r.blocks.last().is_some_and(|b| carries_sect(b))).then_some(sect)) {
            let _ = write!(w.body, "<w:p><w:pPr>{sect}</w:pPr></w:p>");
        }
    }

    // Notes and comments parts.
    let has_notes = !w.footnotes.is_empty() || !w.endnotes.is_empty();
    if has_notes {
        let rels = std::mem::take(&mut w.note_rels);
        for (tag, list, rel) in [("footnote", std::mem::take(&mut w.footnotes), REL_FOOTNOTES), ("endnote", std::mem::take(&mut w.endnotes), REL_ENDNOTES)] {
            let mut x = format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:{tag}s {NS}><w:{tag} w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:separator/></w:r></w:p></w:{tag}><w:{tag} w:type="continuationSeparator" w:id="0"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:{tag}>"#
            );
            for (i, body) in list.iter().enumerate() {
                let _ = write!(x, r#"<w:{tag} w:id="{}">{body}</w:{tag}>"#, i + 1);
            }
            let _ = write!(x, "</w:{tag}s>");
            let file = format!("{tag}s.xml");
            w.rel(rel, file.clone(), false);
            // Both parts may point at the same images: give each the full list.
            let rels = rels.iter().map(|r| Rel { id: r.id.clone(), kind: r.kind, target: r.target.clone(), external: r.external }).collect();
            w.parts.push((file, if tag == "footnote" { "footnotes+xml" } else { "endnotes+xml" }, x, rels));
        }
    }
    if let Some(cs) = attrs["comments"].as_object() {
        let mut list: Vec<(u32, &Value)> = cs.iter().filter_map(|(id, c)| w.comment_ids.get(id).map(|&(n, _, _)| (n, c))).collect();
        if !list.is_empty() {
            list.sort_by_key(|(n, _)| *n);
            let mut x = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:comments {NS}>"#);
            for (n, c) in list {
                let _ = write!(x, r#"<w:comment w:id="{n}" w:author="{}""#, esc(c["author"].as_str().unwrap_or("Author")));
                if let Some(d) = c["date"].as_str() {
                    let _ = write!(x, r#" w:date="{}""#, esc(d));
                }
                if let Some(i) = c["initials"].as_str() {
                    let _ = write!(x, r#" w:initials="{}""#, esc(i));
                }
                x.push('>');
                for (k, line) in c["text"].as_str().unwrap_or("").split('\n').enumerate() {
                    x.push_str("<w:p>");
                    if k == 0 {
                        x.push_str(r#"<w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:annotationRef/></w:r>"#);
                    }
                    let _ = write!(x, r#"<w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#, esc(line));
                }
                x.push_str("</w:comment>");
            }
            x.push_str("</w:comments>");
            w.rel(REL_COMMENTS, "comments.xml".into(), false);
            w.parts.push(("comments.xml".into(), "comments+xml", x, Vec::new()));
        }
    }
    let even_odd = attrs["evenOdd"].as_bool() == Some(true);
    w.package(even_odd, has_notes, pageless)
}

/// A run of top-level blocks that Word keeps as one section.
struct Region<'a> {
    blocks: Vec<&'a Value>,
    page: PageSetup,
    cols: u32,
    space: f64,
    continuous: bool,
    /// The editor section's headers, footers and numbering (a section break's
    /// attributes, or the document's for the last section)...
    props: &'a Value,
    /// ...which go on its first Word section only.
    first: bool,
}

/// Splits the body into Word sections. Section breaks end one (and carry its
/// page setup); a columns block is a section of its own, with continuous
/// breaks around it. The last section takes the document's page setup.
fn regions<'a>(blocks: &'a [Value], last_page: &PageSetup, last_props: &'a Value) -> Vec<Region<'a>> {
    // Groups between explicit section breaks: (blocks, page, starts continuous, props).
    let mut groups: Vec<(Vec<&Value>, PageSetup, bool, &Value)> = vec![(Vec::new(), last_page.clone(), false, last_props)];
    for b in blocks {
        if b["type"] == "sectionBreak" {
            let g = groups.last_mut().unwrap();
            g.1 = PageSetup::from_json(&b["attrs"]);
            g.3 = &b["attrs"];
            groups.push((Vec::new(), last_page.clone(), b["attrs"]["start"] == "continuous", last_props));
        } else {
            groups.last_mut().unwrap().0.push(b);
        }
    }
    let mut out = Vec::new();
    for (blocks, page, continuous, props) in groups {
        let first = out.len();
        let mut plain: Vec<&Value> = Vec::new();
        let flush = |plain: &mut Vec<&'a Value>, out: &mut Vec<Region<'a>>| {
            if !plain.is_empty() {
                out.push(Region { blocks: std::mem::take(plain), page: page.clone(), cols: 1, space: 0.5, continuous: true, props, first: false });
            }
        };
        for b in blocks {
            if b["type"] == "columns" {
                flush(&mut plain, &mut out);
                let a = &b["attrs"];
                out.push(Region {
                    blocks: arr(b).iter().collect(),
                    page: page.clone(),
                    cols: a["count"].as_u64().unwrap_or(2).clamp(1, 6) as u32,
                    space: a["space"].as_f64().filter(|s| *s >= 0.0).unwrap_or(0.5),
                    continuous: true,
                    props,
                    first: false,
                });
            } else {
                plain.push(b);
            }
        }
        flush(&mut plain, &mut out);
        if out.len() == first {
            out.push(Region { blocks: Vec::new(), page: page.clone(), cols: 1, space: 0.5, continuous: true, props, first: false });
        }
        out[first].continuous = continuous;
        out[first].first = true;
    }
    out
}

/// The opening of a floating drawing, up to its extent: where it sits (an
/// offset or an alignment, from the page, margin, column or paragraph) and
/// whether it is behind the text.
fn anchor_open(a: &Value, idx: u32, cx: i64, cy: i64) -> String {
    let axis = |pos: &str, rel: &str, align: &str, rels: &[&str], default_rel: &str, aligns: &[&str], fallback: &str| {
        let rel = a[rel].as_str().filter(|r| rels.contains(r)).unwrap_or(default_rel);
        let inner = match (a[pos].as_f64(), a[align].as_str().filter(|x| aligns.contains(x))) {
            (Some(off), _) => format!("<wp:posOffset>{}</wp:posOffset>", (off * 9525.0).round() as i64),
            (None, Some(al)) => format!("<wp:align>{al}</wp:align>"),
            (None, None) => fallback.to_string(),
        };
        (rel.to_string(), inner)
    };
    let side = a["align"].as_str().filter(|al| matches!(*al, "right" | "center")).unwrap_or("left");
    let (rx, hx) = axis("posX", "relX", "alignX", &["page", "margin", "column", "leftMargin", "rightMargin", "insideMargin", "outsideMargin"], "column", &["left", "center", "right"], &format!("<wp:align>{side}</wp:align>"));
    let (ry, vy) = axis("posY", "relY", "alignY", &["page", "margin", "paragraph", "topMargin", "bottomMargin", "insideMargin", "outsideMargin"], "paragraph", &["top", "center", "bottom"], "<wp:posOffset>0</wp:posOffset>");
    let behind = a["wrap"] == "behind";
    format!(
        r#"<wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="{}" behindDoc="{}" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="{rx}">{hx}</wp:positionH><wp:positionV relativeFrom="{ry}">{vy}</wp:positionV><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/>"#,
        251658240 + idx,
        behind as u8
    )
}

fn carries_sect(b: &Value) -> bool {
    matches!(b["type"].as_str(), Some("paragraph" | "heading")) && !arr(b).is_empty()
}

fn sect_pr(r: &Region, refs: &str) -> String {
    let p = &r.page;
    let tw = |inch: f64| (inch * 1440.0).round() as i64;
    let cols = if r.cols > 1 { format!(r#"<w:cols w:num="{}" w:space="{}"/>"#, r.cols, tw(r.space)) } else { r#"<w:cols w:space="720"/>"#.to_string() };
    // Different First Page and a numbering restart belong to the section's first page.
    let title_pg = r.first && r.props["titlePage"].as_bool() == Some(true);
    // The number format is not passed on to the next Word section, so each one states it.
    let mut pg = String::new();
    {
        let start = r.props["pageStart"].as_i64().filter(|n| r.first && (0..=99999).contains(n));
        let fmt = r.props["pageFormat"].as_str().filter(|f| matches!(*f, "lowerRoman" | "upperRoman" | "lowerLetter" | "upperLetter"));
        if start.is_some() || fmt.is_some() {
            pg.push_str("<w:pgNumType");
            if let Some(f) = fmt {
                let _ = write!(pg, r#" w:fmt="{f}""#);
            }
            if let Some(n) = start {
                let _ = write!(pg, r#" w:start="{n}""#);
            }
            pg.push_str("/>");
        }
    }
    format!(
        r#"<w:sectPr>{refs}{}<w:pgSz w:w="{}" w:h="{}"{}/><w:pgMar w:top="{}" w:right="{}" w:bottom="{}" w:left="{}" w:header="720" w:footer="720" w:gutter="0"/>{pg}{cols}{}</w:sectPr>"#,
        if r.continuous { r#"<w:type w:val="continuous"/>"# } else { "" },
        tw(p.width),
        tw(p.height),
        if p.width > p.height { r#" w:orient="landscape""# } else { "" },
        tw(p.margin_top),
        tw(p.margin_right),
        tw(p.margin_bottom),
        tw(p.margin_left),
        if title_pg { "<w:titlePg/>" } else { "" }
    )
}

/// Records, for each comment id, the addresses of the first and last nodes it marks.
fn find_comment_spans(v: &Value, out: &mut HashMap<String, (usize, usize)>) {
    if let Some(ms) = v["marks"].as_array() {
        let addr = v as *const Value as usize;
        for m in ms.iter().filter(|m| m["type"] == "comment") {
            if let Some(id) = m["attrs"]["id"].as_str() {
                out.entry(id.to_string()).and_modify(|e| e.1 = addr).or_insert((addr, addr));
            }
        }
    }
    for c in arr(v) {
        find_comment_spans(c, out);
    }
}

impl Writer {
    /// Runs `f` with an empty body and the given rels; returns what it wrote.
    fn capture(&mut self, rels: Vec<Rel>, f: impl FnOnce(&mut Self)) -> (String, Vec<Rel>) {
        let body = std::mem::take(&mut self.body);
        let start = std::mem::replace(&mut self.region_start, 0);
        let para_end = std::mem::replace(&mut self.para_end, 0);
        let saved = std::mem::replace(&mut self.rels, rels);
        f(self);
        let rels = std::mem::replace(&mut self.rels, saved);
        self.region_start = start;
        self.para_end = para_end;
        (std::mem::replace(&mut self.body, body), rels)
    }

    fn rel(&mut self, kind: &'static str, target: String, external: bool) -> String {
        if let Some(r) = self.rels.iter().find(|r| r.kind == kind && r.target == target) {
            return r.id.clone();
        }
        let id = format!("rId{}", self.rels.len() + 10);
        self.rels.push(Rel { id: id.clone(), kind, target, external });
        id
    }

    fn blocks(&mut self, blocks: &[Value], ctx: ParaCtx, list_level: u32) {
        for b in blocks {
            self.block(b, ctx, list_level);
        }
    }

    fn block(&mut self, b: &Value, ctx: ParaCtx, list_level: u32) {
        match b["type"].as_str().unwrap_or("") {
            "paragraph" => self.paragraph(b, None, ctx),
            "heading" => {
                let lvl = b["attrs"]["level"].as_u64().unwrap_or(1).clamp(1, 6);
                self.paragraph(b, Some(format!("Heading{lvl}")), ctx)
            }
            "bulletList" | "orderedList" | "taskList" => self.list(b, list_level, ctx),
            "table" => self.table(b),
            "pageBreak" => self.body.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#),
            "horizontalRule" => self.body.push_str(
                r#"<w:p><w:pPr><w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="auto"/></w:pBdr></w:pPr></w:p>"#,
            ),
            // The Quote style indents a quote; one inside another is indented further.
            "blockquote" => self.blocks(arr(b), ParaCtx { extra_indent: ctx.extra_indent + u32::from(ctx.quote), quote: true, ..ctx }, list_level),
            // Only the body's top level makes sections of these (see `regions`); elsewhere,
            // such as in a header, columns keep their text and a section break is dropped.
            "columns" => self.blocks(arr(b), ctx, list_level),
            "sectionBreak" => {}
            // A code block is one Source Code paragraph per line, as Pandoc writes it.
            "codeBlock" | "htmlBlock" => {
                let text = if b["type"] == "htmlBlock" {
                    b["attrs"]["html"].as_str().unwrap_or("").trim_end_matches('\n').to_string()
                } else {
                    arr(b).iter().filter_map(|t| t["text"].as_str()).collect::<String>()
                };
                let ind = ctx.extra_indent + u32::from(ctx.quote);
                for line in text.split('\n') {
                    self.body.push_str(r#"<w:p><w:pPr><w:pStyle w:val="SourceCode"/>"#);
                    if ind > 0 {
                        let _ = write!(self.body, r#"<w:ind w:left="{}"/>"#, ind * 720);
                    }
                    self.body.push_str(r#"</w:pPr><w:r><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:cs="Consolas"/></w:rPr>"#);
                    self.text_runs(line, false);
                    self.body.push_str("</w:r></w:p>");
                }
            }
            "image" => {
                self.body.push_str("<w:p>");
                self.image(b);
                self.body.push_str("</w:p>");
            }
            "textBox" => {
                // A floating box goes back into the paragraph before it: reading took it out
                // of that paragraph, and its offset is measured from the paragraph it is in.
                let floating = matches!(b["attrs"]["wrap"].as_str(), Some("square" | "topBottom" | "behind" | "front"));
                let reuse = floating && self.body.len() > self.region_start && self.body.len() == self.para_end;
                if reuse {
                    self.body.truncate(self.body.len() - "</w:p>".len());
                } else {
                    self.body.push_str("<w:p>");
                }
                self.text_box(b);
                self.body.push_str("</w:p>");
                // The next floating box joins the same paragraph, as the editor measures it.
                if floating {
                    self.para_end = self.body.len();
                }
            }
            _ => {
                // Unknown block: keep any inline text it has.
                if !arr(b).is_empty() {
                    self.paragraph(b, None, ctx)
                }
            }
        }
    }

    fn list(&mut self, list: &Value, level: u32, ctx: ParaCtx) {
        let ordered = list["type"] == "orderedList";
        let num_id = if ordered {
            let start = list["attrs"]["start"].as_i64().unwrap_or(1);
            let id = self.nums.len() as u32 + 2;
            self.nums.push((id, 1, level.min(8), start));
            id
        } else {
            1
        };
        for li in arr(list) {
            let mut first = true;
            for c in arr(li) {
                match c["type"].as_str() {
                    Some("paragraph") | Some("heading") if first => {
                        // A checklist item is a bullet whose text starts with a box, ticked or not.
                        if li["type"] == "taskItem" {
                            let bx = if li["attrs"]["checked"] == true { "\u{2612}" } else { "\u{2610}" };
                            self.para_prefix = Some(format!(r#"<w:r><w:t xml:space="preserve">{bx} </w:t></w:r>"#));
                        }
                        self.paragraph(c, None, ParaCtx { num: Some((num_id, level.min(8))), ..ctx });
                    }
                    Some("bulletList") | Some("orderedList") | Some("taskList") => self.list(c, level + 1, ctx),
                    _ => self.block(c, ParaCtx { num: None, extra_indent: ctx.extra_indent + level + 1, ..ctx }, level),
                }
                first = false;
            }
        }
    }

    fn paragraph(&mut self, p: &Value, style: Option<String>, ctx: ParaCtx) {
        let a = &p["attrs"];
        let mut ppr = String::new();
        if let Some(s) = &style {
            let _ = write!(ppr, r#"<w:pStyle w:val="{s}"/>"#);
        } else if ctx.num.is_some() {
            ppr.push_str(r#"<w:pStyle w:val="ListParagraph"/>"#);
        } else if ctx.quote {
            ppr.push_str(r#"<w:pStyle w:val="Quote"/>"#);
        }
        if let Some((id, lvl)) = ctx.num {
            let _ = write!(ppr, r#"<w:numPr><w:ilvl w:val="{lvl}"/><w:numId w:val="{id}"/></w:numPr>"#);
        }
        let mut spacing = String::new();
        if let Some(v) = pt(&a["spaceBefore"]) {
            let _ = write!(spacing, r#" w:before="{}""#, (v * 20.0).round() as i64);
        }
        if let Some(v) = pt(&a["spaceAfter"]) {
            let _ = write!(spacing, r#" w:after="{}""#, (v * 20.0).round() as i64);
        }
        if let Some(lh) = a["lineHeight"].as_str().or(None).map(str::to_string).or_else(|| a["lineHeight"].as_f64().map(|f| f.to_string())) {
            if let Some(exact) = lh.strip_suffix("pt") {
                if let Ok(v) = exact.trim().parse::<f64>() {
                    let _ = write!(spacing, r#" w:line="{}" w:lineRule="exact""#, (v * 20.0).round() as i64);
                }
            } else if let Ok(v) = lh.trim().parse::<f64>() {
                let _ = write!(spacing, r#" w:line="{}" w:lineRule="auto""#, (v * 240.0).round() as i64);
            }
        }
        if !spacing.is_empty() {
            let _ = write!(ppr, "<w:spacing{spacing}/>");
        }
        let indent = a["indent"].as_u64().unwrap_or(0) as u32 + ctx.extra_indent;
        if indent > 0 && ctx.num.is_none() {
            let _ = write!(ppr, r#"<w:ind w:left="{}"/>"#, indent * 720);
        }
        match a["textAlign"].as_str() {
            Some("center") => ppr.push_str(r#"<w:jc w:val="center"/>"#),
            Some("right") => ppr.push_str(r#"<w:jc w:val="right"/>"#),
            Some("justify") => ppr.push_str(r#"<w:jc w:val="both"/>"#),
            _ => {}
        }
        if let Some(sect) = self.sect_ppr.take() {
            ppr.push_str(&sect);
        }
        self.body.push_str("<w:p>");
        if !ppr.is_empty() {
            let _ = write!(self.body, "<w:pPr>{ppr}</w:pPr>");
        }
        if let Some(prefix) = self.para_prefix.take() {
            self.body.push_str(&prefix);
        }
        self.inlines(arr(p));
        self.body.push_str("</w:p>");
        self.para_end = self.body.len();
    }

    fn inlines(&mut self, nodes: &[Value]) {
        let mut i = 0;
        while i < nodes.len() {
            let n = &nodes[i];
            let href = n["marks"].as_array().and_then(|ms| ms.iter().find(|m| m["type"] == "link")).and_then(|m| m["attrs"]["href"].as_str());
            if let Some(href) = href {
                // Group consecutive nodes that share the same link.
                let mut j = i;
                let rid = self.rel(REL_HYPERLINK, href.to_string(), true);
                let _ = write!(self.body, r#"<w:hyperlink r:id="{rid}" w:history="1">"#);
                while j < nodes.len()
                    && nodes[j]["marks"].as_array().and_then(|ms| ms.iter().find(|m| m["type"] == "link")).and_then(|m| m["attrs"]["href"].as_str()) == Some(href)
                {
                    self.inline(&nodes[j], true);
                    j += 1;
                }
                self.body.push_str("</w:hyperlink>");
                i = j;
            } else {
                self.inline(n, false);
                i += 1;
            }
        }
    }

    fn inline(&mut self, n: &Value, link: bool) {
        let marks = n["marks"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let addr = n as *const Value as usize;
        let mut comments: Vec<(u32, bool, bool)> = marks
            .iter()
            .filter(|m| m["type"] == "comment")
            .filter_map(|m| self.comment_ids.get(m["attrs"]["id"].as_str()?))
            .map(|&(num, first, last)| (num, first == addr, last == addr))
            .collect();
        comments.sort();
        for &(num, start, _) in &comments {
            if start {
                let _ = write!(self.body, r#"<w:commentRangeStart w:id="{num}"/>"#);
            }
        }
        // Text can be both inserted and deleted (by another reviewer): w:ins holds w:del.
        let changes: Vec<&Value> = ["insertion", "deletion"].iter().filter_map(|k| marks.iter().find(|m| m["type"] == *k)).collect();
        let deleted = changes.iter().any(|c| c["type"] == "deletion");
        for c in &changes {
            let tag = if c["type"] == "deletion" { "del" } else { "ins" };
            self.change_id += 1;
            let _ = write!(self.body, r#"<w:{tag} w:id="{}" w:author="{}""#, self.change_id, esc(c["attrs"]["author"].as_str().unwrap_or("Author")));
            if let Some(d) = c["attrs"]["date"].as_str() {
                let _ = write!(self.body, r#" w:date="{}""#, esc(d));
            }
            self.body.push('>');
        }
        let run_start = |w: &mut Self, extra: &str| {
            let rpr = rpr(marks, link);
            w.body.push_str("<w:r>");
            if !rpr.is_empty() || !extra.is_empty() {
                let _ = write!(w.body, "<w:rPr>{extra}{rpr}</w:rPr>");
            }
        };
        match n["type"].as_str().unwrap_or("") {
            "text" => {
                run_start(self, "");
                self.text_runs(n["text"].as_str().unwrap_or(""), deleted);
                self.body.push_str("</w:r>");
            }
            "hardBreak" => self.body.push_str("<w:r><w:br/></w:r>"),
            "image" => self.image(n),
            "field" => {
                let instr = if n["attrs"]["kind"] == "pages" { "NUMPAGES" } else { "PAGE" };
                let _ = write!(self.body, r#"<w:fldSimple w:instr=" {instr} \* MERGEFORMAT ">"#);
                run_start(self, "");
                self.body.push_str("<w:t>1</w:t></w:r></w:fldSimple>");
            }
            "footnote" => {
                let end = n["attrs"]["kind"] == "endnote";
                let (tag, style) = if end { ("endnote", "EndnoteReference") } else { ("footnote", "FootnoteReference") };
                let id = self.note(&n["attrs"]["content"], tag, style);
                run_start(self, &format!(r#"<w:rStyle w:val="{style}"/>"#));
                let _ = write!(self.body, r#"<w:{tag}Reference w:id="{id}"/></w:r>"#);
            }
            _ => {}
        }
        for c in changes.iter().rev() {
            let _ = write!(self.body, "</w:{}>", if c["type"] == "deletion" { "del" } else { "ins" });
        }
        for &(num, _, end) in &comments {
            if end {
                let _ = write!(
                    self.body,
                    r#"<w:commentRangeEnd w:id="{num}"/><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="{num}"/></w:r>"#
                );
            }
        }
    }

    /// Writes a footnote or endnote body; returns its id.
    fn note(&mut self, content: &Value, tag: &str, style: &str) -> usize {
        let blocks: Vec<Value> = match content.as_array() {
            Some(b) if !b.is_empty() => b.clone(),
            _ => vec![serde_json::json!({"type": "paragraph"})],
        };
        let rels = std::mem::take(&mut self.note_rels);
        let prefix = std::mem::take(&mut self.para_prefix);
        let (xml, rels) = self.capture(rels, |w| {
            w.para_prefix = Some(format!(r#"<w:r><w:rPr><w:rStyle w:val="{style}"/></w:rPr><w:{tag}Ref/></w:r><w:r><w:t xml:space="preserve"> </w:t></w:r>"#));
            w.blocks(&blocks, ParaCtx::default(), 0);
            w.para_prefix = None;
            if !w.body.ends_with("</w:p>") {
                w.body.push_str("<w:p/>");
            }
        });
        self.note_rels = rels;
        self.para_prefix = prefix;
        let list = if tag == "endnote" { &mut self.endnotes } else { &mut self.footnotes };
        list.push(xml);
        list.len()
    }

    fn text_box(&mut self, b: &Value) {
        let max_w = self.text_width / 15.0;
        let w = b["attrs"]["width"].as_f64().unwrap_or(max_w / 2.0).clamp(24.0, max_w);
        // Word grows the box to fit its text (spAutoFit); start from an estimate.
        let lines: f64 = arr(b)
            .iter()
            .map(|p| (plain_text(p).chars().count() as f64 * 7.0 / (w - 20.0).max(10.0)).ceil().max(1.0))
            .sum();
        let h = lines * 20.0 + 12.0;
        let (xml, _) = {
            let rels = std::mem::take(&mut self.rels);
            let (xml, rels) = self.capture(rels, |w| {
                w.blocks(arr(b), ParaCtx::default(), 0);
                if !w.body.ends_with("</w:p>") {
                    w.body.push_str("<w:p/>");
                }
            });
            self.rels = rels;
            (xml, ())
        };
        self.drawing_id += 1;
        let idx = self.drawing_id;
        let (cx, cy) = ((w * 9525.0).round() as i64, (h * 9525.0).round() as i64);
        let a = &b["attrs"];
        // Floating, it is anchored where the reader found it; in line, it sits in the text.
        let (open, close) = match a["wrap"].as_str() {
            Some(wrap @ ("square" | "topBottom" | "behind" | "front")) => {
                let wrap = match wrap {
                    "square" => r#"<wp:wrapSquare wrapText="bothSides"/>"#,
                    "topBottom" => "<wp:wrapTopAndBottom/>",
                    _ => "<wp:wrapNone/>",
                };
                (format!("{}{wrap}", anchor_open(a, idx, cx, cy)), "</wp:anchor>")
            }
            _ => (format!(r#"<wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/>"#), "</wp:inline>"),
        };
        let _ = write!(
            self.body,
            r#"<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing>{open}<wp:docPr id="{idx}" name="Text Box {idx}"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill><a:ln w="6350"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln></wps:spPr><wps:txbx><w:txbxContent>{xml}</w:txbxContent></wps:txbx><wps:bodyPr rot="0" vert="horz" wrap="square" lIns="91440" tIns="45720" rIns="91440" bIns="45720" anchor="t" anchorCtr="0"><a:spAutoFit/></wps:bodyPr></wps:wsp></a:graphicData></a:graphic>{close}</w:drawing></mc:Choice></mc:AlternateContent></w:r>"#
        );
    }

    /// Text content of a run: tabs and newlines become their Word elements.
    fn text_runs(&mut self, text: &str, deleted: bool) {
        let mut buf = String::new();
        let t = if deleted { "w:delText" } else { "w:t" };
        let flush = |buf: &mut String, out: &mut String| {
            if !buf.is_empty() {
                let _ = write!(out, r#"<{t} xml:space="preserve">{}</{t}>"#, esc(buf));
                buf.clear();
            }
        };
        for c in text.chars() {
            match c {
                '\t' => {
                    flush(&mut buf, &mut self.body);
                    self.body.push_str("<w:tab/>");
                }
                '\n' => {
                    flush(&mut buf, &mut self.body);
                    self.body.push_str("<w:br/>");
                }
                '\u{2011}' => {
                    flush(&mut buf, &mut self.body);
                    self.body.push_str("<w:noBreakHyphen/>");
                }
                c => buf.push(c),
            }
        }
        flush(&mut buf, &mut self.body);
    }

    fn image(&mut self, n: &Value) {
        let a = &n["attrs"];
        let b64 = base64::engine::general_purpose::STANDARD;
        // Pictures Word stores in formats a browser can't show keep their original bytes.
        let (ext, bytes) = if let (Some(orig), Some(kind)) = (a["original"].as_str(), a["originalType"].as_str()) {
            let ext = match kind {
                "emf" | "emz" | "wmf" | "wmz" | "tif" | "tiff" => kind,
                _ => return,
            };
            let Ok(bytes) = b64.decode(orig.trim()) else { return };
            (ext, bytes)
        } else {
            let Some(src) = a["src"].as_str() else { return };
            let Some((meta, data)) = src.strip_prefix("data:").and_then(|s| s.split_once(',')) else { return };
            if !meta.ends_with(";base64") {
                return;
            }
            let ext = match meta.trim_end_matches(";base64") {
                "image/png" => "png",
                "image/jpeg" | "image/jpg" => "jpeg",
                "image/gif" => "gif",
                "image/bmp" => "bmp",
                _ => return, // the UI converts other formats to PNG before saving
            };
            let Ok(bytes) = b64.decode(data.trim()) else { return };
            (ext, bytes)
        };
        let natural = imagesize::blob_size(&bytes).ok().map(|s| (s.width as f64, s.height as f64));
        let (mut w, mut h) = match (a["width"].as_f64(), a["height"].as_f64(), natural) {
            (Some(w), Some(h), _) => (w, h),
            (Some(w), None, Some((nw, nh))) => (w, w * nh / nw.max(1.0)),
            (None, Some(h), Some((nw, nh))) => (h * nw / nh.max(1.0), h),
            (_, _, Some(s)) => s,
            _ => (300.0, 200.0),
        };
        // Never wider than the text column (px at 96 dpi = twips / 15).
        let max_w = self.text_width / 15.0;
        if w > max_w {
            h *= max_w / w;
            w = max_w;
        }
        self.drawing_id += 1;
        let idx = self.drawing_id;
        let file = format!("media/image{idx}.{ext}");
        self.media.push((format!("word/{file}"), bytes));
        let rid = self.rel(REL_IMAGE, file.clone(), false);
        let (cx, cy) = ((w * 9525.0).round() as i64, (h * 9525.0).round() as i64);
        let graphic = format!(
            r#"<wp:docPr id="{idx}" name="Picture {idx}"/><wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect="1"/></wp:cNvGraphicFramePr><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{idx}" name="image{idx}.{ext}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>"#
        );
        let wrap = match a["wrap"].as_str() {
            Some("square") => Some(r#"<wp:wrapSquare wrapText="bothSides"/>"#),
            Some("topBottom") => Some("<wp:wrapTopAndBottom/>"),
            Some("behind") | Some("front") => Some("<wp:wrapNone/>"),
            _ => None,
        };
        let Some(wrap) = wrap else {
            let _ = write!(
                self.body,
                r#"<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/>{graphic}</wp:inline></w:drawing></w:r>"#
            );
            return;
        };
        let _ = write!(self.body, r#"<w:r><w:drawing>{}{wrap}{graphic}</wp:anchor></w:drawing></w:r>"#, anchor_open(a, idx, cx, cy));
    }

    fn table(&mut self, t: &Value) {
        let rows = arr(t);
        // Column count = widest row once row spans are accounted for.
        let mut ncols = 0usize;
        let mut occupied: Vec<usize> = Vec::new(); // remaining rows per column
        let mut first_row_widths: Vec<Option<f64>> = Vec::new();
        for (ri, r) in rows.iter().enumerate() {
            let mut col = 0usize;
            for c in arr(r) {
                while col < occupied.len() && occupied[col] > 0 {
                    col += 1;
                }
                let span = c["attrs"]["colspan"].as_u64().unwrap_or(1).max(1) as usize;
                let rs = c["attrs"]["rowspan"].as_u64().unwrap_or(1).max(1) as usize;
                if occupied.len() < col + span {
                    occupied.resize(col + span, 0);
                }
                for k in 0..span {
                    occupied[col + k] = occupied[col + k].max(rs);
                    if ri == 0 {
                        let w = c["attrs"]["colwidth"].as_array().and_then(|ws| ws.get(k)).and_then(Value::as_f64);
                        first_row_widths.push(w);
                    }
                }
                col += span;
            }
            ncols = ncols.max(occupied.len());
            for o in occupied.iter_mut() {
                *o = o.saturating_sub(1);
            }
        }
        if ncols == 0 {
            return;
        }
        first_row_widths.resize(ncols, None);
        let known: f64 = first_row_widths.iter().flatten().map(|w| w * 15.0).sum();
        let unknown = first_row_widths.iter().filter(|w| w.is_none()).count();
        let fill = if unknown > 0 { ((self.text_width - known) / unknown as f64).max(720.0) } else { 0.0 };
        let mut grid: Vec<f64> = first_row_widths.iter().map(|w| w.map(|w| w * 15.0).unwrap_or(fill)).collect();
        let total: f64 = grid.iter().sum();
        if total > self.text_width * 1.02 {
            let k = self.text_width / total;
            grid.iter_mut().for_each(|g| *g *= k);
        }

        self.body.push_str(r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/><w:tblLook w:val="04A0" w:firstRow="1" w:lastRow="0" w:firstColumn="1" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/></w:tblPr><w:tblGrid>"#);
        for g in &grid {
            let _ = write!(self.body, r#"<w:gridCol w:w="{}"/>"#, g.round() as i64);
        }
        self.body.push_str("</w:tblGrid>");

        // pending[col] = (rows still covered, colspan)
        let mut pending: Vec<Option<(usize, usize)>> = vec![None; ncols];
        for r in rows {
            let cells = arr(r);
            let header = !cells.is_empty() && cells.iter().all(|c| c["type"] == "tableHeader");
            self.body.push_str("<w:tr>");
            let keep = r["attrs"]["cantSplit"] == true;
            if header || keep {
                self.body.push_str("<w:trPr>");
                if keep {
                    self.body.push_str("<w:cantSplit/>");
                }
                if header {
                    self.body.push_str("<w:tblHeader/>");
                }
                self.body.push_str("</w:trPr>");
            }
            let mut col = 0usize;
            let mut it = cells.iter();
            loop {
                if col < ncols {
                    if let Some((left, span)) = pending[col] {
                        let w: f64 = grid[col..(col + span).min(ncols)].iter().sum();
                        let _ = write!(
                            self.body,
                            r#"<w:tc><w:tcPr><w:tcW w:w="{}" w:type="dxa"/>{}<w:vMerge/></w:tcPr><w:p/></w:tc>"#,
                            w.round() as i64,
                            if span > 1 { format!(r#"<w:gridSpan w:val="{span}"/>"#) } else { String::new() }
                        );
                        pending[col] = if left > 1 { Some((left - 1, span)) } else { None };
                        col += span;
                        continue;
                    }
                }
                let Some(c) = it.next() else { break };
                let span = (c["attrs"]["colspan"].as_u64().unwrap_or(1).max(1) as usize).min(ncols.saturating_sub(col).max(1));
                let rs = c["attrs"]["rowspan"].as_u64().unwrap_or(1).max(1) as usize;
                let w: f64 = grid.get(col..(col + span).min(ncols)).map(|s| s.iter().sum()).unwrap_or(grid[0]);
                let _ = write!(self.body, r#"<w:tc><w:tcPr><w:tcW w:w="{}" w:type="dxa"/>"#, w.round() as i64);
                if span > 1 {
                    let _ = write!(self.body, r#"<w:gridSpan w:val="{span}"/>"#);
                }
                if rs > 1 {
                    self.body.push_str(r#"<w:vMerge w:val="restart"/>"#);
                    if col < ncols {
                        pending[col] = Some((rs - 1, span));
                    }
                }
                if let Some(bg) = c["attrs"]["backgroundColor"].as_str().and_then(hex) {
                    let _ = write!(self.body, r#"<w:shd w:val="clear" w:color="auto" w:fill="{bg}"/>"#);
                }
                self.body.push_str("</w:tcPr>");
                let start = self.body.len();
                self.blocks(arr(c), ParaCtx::default(), 0);
                if self.body.len() == start || !self.body.ends_with("</w:p>") {
                    self.body.push_str("<w:p/>");
                }
                self.body.push_str("</w:tc>");
                col += span;
            }
            self.body.push_str("</w:tr>");
        }
        self.body.push_str("</w:tbl>");
    }

    fn package(self, even_odd: bool, has_notes: bool, pageless: bool) -> Result<Vec<u8>, String> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opt = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let mut put = |path: &str, data: &[u8]| -> Result<(), String> {
            zip.start_file(path, opt).map_err(|e| e.to_string())?;
            zip.write_all(data).map_err(|e| e.to_string())
        };

        let mut types = CONTENT_TYPES.replace("</Types>", "");
        for (file, ct, _, _) in &self.parts {
            let _ = write!(types, r#"<Override PartName="/word/{file}" ContentType="{CT_MAIN}{ct}"/>"#);
        }
        types.push_str("</Types>");
        put("[Content_Types].xml", types.as_bytes())?;
        put("_rels/.rels", ROOT_RELS.as_bytes())?;
        put("docProps/app.xml", APP_XML.as_bytes())?;
        put("docProps/core.xml", CORE_XML.as_bytes())?;
        put("word/styles.xml", STYLES_XML.as_bytes())?;
        let mut settings = SETTINGS_XML.to_string();
        if pageless {
            // Word's Web Layout is its pageless view.
            settings = settings.replace("<w:defaultTabStop", r#"<w:view w:val="web"/><w:defaultTabStop"#);
        }
        if even_odd {
            settings = settings.replace("<w:characterSpacingControl", "<w:evenAndOddHeaders/><w:characterSpacingControl");
        }
        if has_notes {
            settings = settings.replace(
                "<w:compat>",
                r#"<w:footnotePr><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr><w:endnotePr><w:endnote w:id="-1"/><w:endnote w:id="0"/></w:endnotePr><w:compat>"#,
            );
        }
        put("word/settings.xml", settings.as_bytes())?;
        put("word/numbering.xml", numbering_xml(&self.nums).as_bytes())?;

        let rels_xml = |rels: &[Rel]| {
            let mut x = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#);
            for r in rels {
                let _ = write!(
                    x,
                    r#"<Relationship Id="{}" Type="{}" Target="{}"{}/>"#,
                    r.id,
                    r.kind,
                    esc(&r.target),
                    if r.external { r#" TargetMode="External""# } else { "" }
                );
            }
            x.push_str("</Relationships>");
            x
        };
        for (file, _, xml, rels) in &self.parts {
            put(&format!("word/{file}"), xml.as_bytes())?;
            if !rels.is_empty() {
                put(&format!("word/_rels/{file}.rels"), rels_xml(rels).as_bytes())?;
            }
        }
        let mut rels = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>"#);
        for r in &self.rels {
            let _ = write!(
                rels,
                r#"<Relationship Id="{}" Type="{}" Target="{}"{}/>"#,
                r.id,
                r.kind,
                esc(&r.target),
                if r.external { r#" TargetMode="External""# } else { "" }
            );
        }
        rels.push_str("</Relationships>");
        put("word/_rels/document.xml.rels", rels.as_bytes())?;

        let doc = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {NS}><w:body>{}</w:body></w:document>"#, self.body);
        put("word/document.xml", doc.as_bytes())?;
        for (path, bytes) in &self.media {
            put(path, bytes)?;
        }
        let cursor = zip.finish().map_err(|e| e.to_string())?;
        Ok(cursor.into_inner())
    }
}

fn rpr(marks: &[Value], link: bool) -> String {
    let has = |t: &str| marks.iter().any(|m| m["type"] == t);
    let ts = marks.iter().find(|m| m["type"] == "textStyle").map(|m| &m["attrs"]);
    let mut o = String::new();
    // Code (and raw HTML from Markdown) is in Pandoc's Verbatim Char style.
    let code = has("code") || has("rawHtml");
    if link {
        o.push_str(r#"<w:rStyle w:val="Hyperlink"/>"#);
    } else if code {
        o.push_str(r#"<w:rStyle w:val="VerbatimChar"/>"#);
    }
    if code {
        o.push_str(r#"<w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:cs="Consolas"/>"#);
    } else if let Some(f) = ts.and_then(|a| a["fontFamily"].as_str()) {
        let f = esc(f.split(',').next().unwrap_or(f).trim().trim_matches(|c| c == '"' || c == '\''));
        let _ = write!(o, r#"<w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:cs="{f}" w:eastAsia="{f}"/>"#);
    }
    if has("bold") {
        o.push_str("<w:b/><w:bCs/>");
    }
    if has("italic") {
        o.push_str("<w:i/><w:iCs/>");
    }
    if has("strike") {
        o.push_str("<w:strike/>");
    }
    if let Some(c) = ts.and_then(|a| a["color"].as_str()).and_then(hex) {
        let _ = write!(o, r#"<w:color w:val="{c}"/>"#);
    }
    if let Some(s) = ts.and_then(|a| {
        let v = &a["fontSize"];
        let s = v.as_str()?;
        if let Some(px) = s.strip_suffix("px") { px.trim().parse::<f64>().ok().map(|p| p * 0.75) } else { pt(v) }
    }) {
        let hp = (s * 2.0).round() as i64;
        let _ = write!(o, r#"<w:sz w:val="{hp}"/><w:szCs w:val="{hp}"/>"#);
    }
    if has("underline") {
        o.push_str(r#"<w:u w:val="single"/>"#);
    }
    if let Some(h) = marks.iter().find(|m| m["type"] == "highlight") {
        let c = h["attrs"]["color"].as_str().and_then(hex).unwrap_or_else(|| "FFFF00".into());
        let _ = write!(o, r#"<w:shd w:val="clear" w:color="auto" w:fill="{c}"/>"#);
    }
    if has("superscript") {
        o.push_str(r#"<w:vertAlign w:val="superscript"/>"#);
    } else if has("subscript") {
        o.push_str(r#"<w:vertAlign w:val="subscript"/>"#);
    }
    o
}

fn plain_text(v: &Value) -> String {
    match v["text"].as_str() {
        Some(t) => t.to_string(),
        None => arr(v).iter().map(plain_text).collect(),
    }
}

fn numbering_xml(nums: &[(u32, u32, u32, i64)]) -> String {
    let mut x = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#);
    let bullets = ["\u{F0B7}", "o", "\u{F0A7}"];
    x.push_str(r#"<w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="hybridMultilevel"/>"#);
    for l in 0..9 {
        let b = bullets[l % 3];
        let font = match l % 3 {
            0 => "Symbol",
            1 => "Courier New",
            _ => "Wingdings",
        };
        let _ = write!(
            x,
            r#"<w:lvl w:ilvl="{l}"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="{b}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{}" w:hanging="360"/></w:pPr><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:hint="default"/></w:rPr></w:lvl>"#,
            720 * (l + 1)
        );
    }
    x.push_str("</w:abstractNum>");
    x.push_str(r#"<w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="hybridMultilevel"/>"#);
    for l in 0..9 {
        let fmt = ["decimal", "lowerLetter", "lowerRoman"][l % 3];
        let _ = write!(
            x,
            r#"<w:lvl w:ilvl="{l}"><w:start w:val="1"/><w:numFmt w:val="{fmt}"/><w:lvlText w:val="%{}."/><w:lvlJc w:val="{}"/><w:pPr><w:ind w:left="{}" w:hanging="360"/></w:pPr></w:lvl>"#,
            l + 1,
            if fmt == "lowerRoman" { "right" } else { "left" },
            720 * (l + 1)
        );
    }
    x.push_str("</w:abstractNum>");
    x.push_str(r#"<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#);
    for (id, abs, lvl, start) in nums {
        let _ = write!(
            x,
            r#"<w:num w:numId="{id}"><w:abstractNumId w:val="{abs}"/><w:lvlOverride w:ilvl="{lvl}"><w:startOverride w:val="{start}"/></w:lvlOverride></w:num>"#
        );
    }
    x.push_str("</w:numbering>");
    x
}

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="jpeg" ContentType="image/jpeg"/><Default Extension="gif" ContentType="image/gif"/><Default Extension="bmp" ContentType="image/bmp"/><Default Extension="emf" ContentType="image/x-emf"/><Default Extension="emz" ContentType="image/x-emz"/><Default Extension="wmf" ContentType="image/x-wmf"/><Default Extension="wmz" ContentType="image/x-wmz"/><Default Extension="tif" ContentType="image/tiff"/><Default Extension="tiff" ContentType="image/tiff"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/><Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/><Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/></Types>"#;

const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties" Target="docProps/app.xml"/></Relationships>"#;

const APP_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Application>Chaapa</Application></Properties>"#;

const CORE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>Chaapa</dc:creator></cp:coreProperties>"#;

const SETTINGS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:defaultTabStop w:val="720"/><w:characterSpacingControl w:val="doNotCompress"/><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#;

/// Mirrors the editor's CSS so documents look the same in Word.
const STYLES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>
<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style>
<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="240" w:after="0"/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:rFonts w:ascii="Calibri Light" w:hAnsi="Calibri Light"/><w:color w:val="2F5496"/><w:sz w:val="32"/><w:szCs w:val="32"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:unhideWhenUsed/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="40" w:after="0"/><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:rFonts w:ascii="Calibri Light" w:hAnsi="Calibri Light"/><w:color w:val="2F5496"/><w:sz w:val="26"/><w:szCs w:val="26"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:unhideWhenUsed/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="40" w:after="0"/><w:outlineLvl w:val="2"/></w:pPr><w:rPr><w:rFonts w:ascii="Calibri Light" w:hAnsi="Calibri Light"/><w:color w:val="1F3763"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading4"><w:name w:val="heading 4"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:unhideWhenUsed/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="40" w:after="0"/><w:outlineLvl w:val="3"/></w:pPr><w:rPr><w:rFonts w:ascii="Calibri Light" w:hAnsi="Calibri Light"/><w:i/><w:color w:val="2F5496"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading5"><w:name w:val="heading 5"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:unhideWhenUsed/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="40" w:after="0"/><w:outlineLvl w:val="4"/></w:pPr><w:rPr><w:rFonts w:ascii="Calibri Light" w:hAnsi="Calibri Light"/><w:color w:val="2F5496"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading6"><w:name w:val="heading 6"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:unhideWhenUsed/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="40" w:after="0"/><w:outlineLvl w:val="5"/></w:pPr><w:rPr><w:rFonts w:ascii="Calibri Light" w:hAnsi="Calibri Light"/><w:color w:val="1F3763"/></w:rPr></w:style>
<w:style w:type="paragraph" w:customStyle="1" w:styleId="SourceCode"><w:name w:val="Source Code"/><w:basedOn w:val="Normal"/><w:qFormat/><w:pPr><w:shd w:val="clear" w:color="auto" w:fill="F6F8FA"/><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:cs="Consolas"/><w:sz w:val="20"/></w:rPr></w:style><w:style w:type="character" w:customStyle="1" w:styleId="VerbatimChar"><w:name w:val="Verbatim Char"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:cs="Consolas"/><w:sz w:val="20"/><w:shd w:val="clear" w:color="auto" w:fill="F0F0F0"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/><w:basedOn w:val="Normal"/><w:qFormat/><w:pPr><w:pBdr><w:left w:val="single" w:sz="18" w:space="8" w:color="D0D7DE"/></w:pBdr><w:ind w:left="360"/></w:pPr><w:rPr><w:color w:val="59636E"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="ListParagraph"><w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/><w:uiPriority w:val="34"/><w:qFormat/><w:pPr><w:ind w:left="720"/><w:contextualSpacing/></w:pPr></w:style>
<w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style>
<w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:basedOn w:val="DefaultParagraphFont"/><w:uiPriority w:val="99"/><w:unhideWhenUsed/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style>
<w:style w:type="character" w:styleId="FootnoteReference"><w:name w:val="footnote reference"/><w:basedOn w:val="DefaultParagraphFont"/><w:uiPriority w:val="99"/><w:unhideWhenUsed/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style>
<w:style w:type="character" w:styleId="EndnoteReference"><w:name w:val="endnote reference"/><w:basedOn w:val="DefaultParagraphFont"/><w:uiPriority w:val="99"/><w:unhideWhenUsed/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style>
<w:style w:type="character" w:styleId="CommentReference"><w:name w:val="annotation reference"/><w:basedOn w:val="DefaultParagraphFont"/><w:uiPriority w:val="99"/><w:unhideWhenUsed/><w:rPr><w:sz w:val="16"/><w:szCs w:val="16"/></w:rPr></w:style>
<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>
<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:uiPriority w:val="39"/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:left w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:right w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="auto"/></w:tblBorders></w:tblPr></w:style>
</w:styles>"#;
