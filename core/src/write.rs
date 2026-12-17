//! Document model (TipTap JSON) -> DOCX.

use base64::Engine;
use serde_json::Value;
use std::fmt::Write as _;
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;

use crate::PageSetup;

const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture""#;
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
    /// (numId, abstractNumId, start) for every list instance.
    nums: Vec<(u32, u32, i64)>,
    drawing_id: u32,
    text_width: f64,
}

#[derive(Clone, Copy, Default)]
struct ParaCtx {
    num: Option<(u32, u32)>,
    extra_indent: u32,
}

pub fn write_docx(doc: &Value, page: &PageSetup) -> Result<Vec<u8>, String> {
    let mut w = Writer {
        body: String::new(),
        rels: Vec::new(),
        media: Vec::new(),
        nums: Vec::new(),
        drawing_id: 0,
        text_width: ((page.width - page.margin_left - page.margin_right) * 1440.0).max(1440.0),
    };
    let blocks = arr(doc);
    w.blocks(blocks, ParaCtx::default(), 0);
    // A document must end in a paragraph (and so must a table's neighbour).
    if !w.body.ends_with("</w:p>") {
        w.body.push_str("<w:p/>");
    }
    let landscape = page.width > page.height;
    let tw = |inch: f64| (inch * 1440.0).round() as i64;
    let _ = write!(
        w.body,
        r#"<w:sectPr><w:pgSz w:w="{}" w:h="{}"{}/><w:pgMar w:top="{}" w:right="{}" w:bottom="{}" w:left="{}" w:header="720" w:footer="720" w:gutter="0"/><w:cols w:space="720"/></w:sectPr>"#,
        tw(page.width),
        tw(page.height),
        if landscape { r#" w:orient="landscape""# } else { "" },
        tw(page.margin_top),
        tw(page.margin_right),
        tw(page.margin_bottom),
        tw(page.margin_left)
    );
    w.package()
}

impl Writer {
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
            "bulletList" | "orderedList" => self.list(b, list_level, ctx),
            "table" => self.table(b),
            "pageBreak" => self.body.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#),
            "horizontalRule" => self.body.push_str(
                r#"<w:p><w:pPr><w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="auto"/></w:pBdr></w:pPr></w:p>"#,
            ),
            "blockquote" => self.blocks(arr(b), ParaCtx { extra_indent: ctx.extra_indent + 1, ..ctx }, list_level),
            "codeBlock" => {
                let text = arr(b).iter().filter_map(|t| t["text"].as_str()).collect::<String>();
                for line in text.split('\n') {
                    self.body.push_str(r#"<w:p><w:pPr><w:spacing w:after="0"/></w:pPr><w:r><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas"/></w:rPr>"#);
                    self.text_runs(line);
                    self.body.push_str("</w:r></w:p>");
                }
            }
            "image" => {
                self.body.push_str("<w:p>");
                self.image(b);
                self.body.push_str("</w:p>");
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
            self.nums.push((id, 1, start));
            id
        } else {
            1
        };
        for li in arr(list) {
            let mut first = true;
            for c in arr(li) {
                match c["type"].as_str() {
                    Some("paragraph") | Some("heading") if first => {
                        self.paragraph(c, None, ParaCtx { num: Some((num_id, level.min(8))), ..ctx });
                    }
                    Some("bulletList") | Some("orderedList") => self.list(c, level + 1, ctx),
                    _ => self.block(c, ParaCtx { num: None, extra_indent: ctx.extra_indent + level + 1 }, level),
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
        self.body.push_str("<w:p>");
        if !ppr.is_empty() {
            let _ = write!(self.body, "<w:pPr>{ppr}</w:pPr>");
        }
        self.inlines(arr(p));
        self.body.push_str("</w:p>");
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
        match n["type"].as_str().unwrap_or("") {
            "text" => {
                let rpr = rpr(n["marks"].as_array().map(Vec::as_slice).unwrap_or(&[]), link);
                self.body.push_str("<w:r>");
                if !rpr.is_empty() {
                    let _ = write!(self.body, "<w:rPr>{rpr}</w:rPr>");
                }
                self.text_runs(n["text"].as_str().unwrap_or(""));
                self.body.push_str("</w:r>");
            }
            "hardBreak" => self.body.push_str("<w:r><w:br/></w:r>"),
            "image" => self.image(n),
            _ => {}
        }
    }

    /// Text content of a run: tabs and newlines become their Word elements.
    fn text_runs(&mut self, text: &str) {
        let mut buf = String::new();
        let flush = |buf: &mut String, out: &mut String| {
            if !buf.is_empty() {
                let _ = write!(out, r#"<w:t xml:space="preserve">{}</w:t>"#, esc(buf));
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
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data.trim()) else { return };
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
        let _ = write!(
            self.body,
            r#"<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="{idx}" name="Picture {idx}"/><wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect="1"/></wp:cNvGraphicFramePr><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{idx}" name="image{idx}.{ext}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
        );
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
            if header {
                self.body.push_str("<w:trPr><w:tblHeader/></w:trPr>");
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

    fn package(self) -> Result<Vec<u8>, String> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opt = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let mut put = |path: &str, data: &[u8]| -> Result<(), String> {
            zip.start_file(path, opt).map_err(|e| e.to_string())?;
            zip.write_all(data).map_err(|e| e.to_string())
        };

        put("[Content_Types].xml", CONTENT_TYPES.as_bytes())?;
        put("_rels/.rels", ROOT_RELS.as_bytes())?;
        put("docProps/app.xml", APP_XML.as_bytes())?;
        put("docProps/core.xml", CORE_XML.as_bytes())?;
        put("word/styles.xml", STYLES_XML.as_bytes())?;
        put("word/settings.xml", SETTINGS_XML.as_bytes())?;
        put("word/numbering.xml", numbering_xml(&self.nums).as_bytes())?;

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
    if link {
        o.push_str(r#"<w:rStyle w:val="Hyperlink"/>"#);
    }
    if let Some(f) = ts.and_then(|a| a["fontFamily"].as_str()) {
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

fn numbering_xml(nums: &[(u32, u32, i64)]) -> String {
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
    for (id, abs, start) in nums {
        let _ = write!(
            x,
            r#"<w:num w:numId="{id}"><w:abstractNumId w:val="{abs}"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="{start}"/></w:lvlOverride></w:num>"#
        );
    }
    x.push_str("</w:numbering>");
    x
}

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="jpeg" ContentType="image/jpeg"/><Default Extension="gif" ContentType="image/gif"/><Default Extension="bmp" ContentType="image/bmp"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/><Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/><Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/></Types>"#;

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
<w:style w:type="paragraph" w:styleId="ListParagraph"><w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/><w:uiPriority w:val="34"/><w:qFormat/><w:pPr><w:ind w:left="720"/><w:contextualSpacing/></w:pPr></w:style>
<w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style>
<w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:basedOn w:val="DefaultParagraphFont"/><w:uiPriority w:val="99"/><w:unhideWhenUsed/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style>
<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>
<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:uiPriority w:val="39"/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:left w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:right w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="auto"/></w:tblBorders></w:tblPr></w:style>
</w:styles>"#;
