//! DOCX -> document model (ProseMirror/TipTap compatible JSON).

use base64::Engine;
use roxmltree::{Document, Node};
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Cursor, Read};

use crate::{PageSetup, DEFAULT_FONT, DEFAULT_SIZE_PT};

// ---------------------------------------------------------------- helpers

fn name<'a>(n: &Node<'a, 'a>) -> &'a str {
    n.tag_name().name()
}

/// Attribute by local name, ignoring namespace (w:val, r:id, ...).
fn attr<'a>(n: &Node<'a, 'a>, local: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == local).map(|a| a.value())
}

fn child<'a>(n: &Node<'a, 'a>, local: &str) -> Option<Node<'a, 'a>> {
    n.children().find(|c| c.is_element() && name(c) == local)
}

fn val<'a>(n: &Node<'a, 'a>, local: &str) -> Option<&'a str> {
    child(n, local).and_then(|c| attr(&c, "val"))
}

fn on_off(n: &Node) -> bool {
    !matches!(attr(n, "val"), Some("0") | Some("false") | Some("off") | Some("none"))
}

fn flag(n: &Node, local: &str) -> Option<bool> {
    child(n, local).map(|c| on_off(&c))
}

fn num(s: Option<&str>) -> Option<f64> {
    s.and_then(|v| v.trim().parse::<f64>().ok())
}

fn highlight_hex(name: &str) -> Option<&'static str> {
    Some(match name {
        "yellow" => "#ffff00",
        "green" => "#00ff00",
        "cyan" => "#00ffff",
        "magenta" => "#ff00ff",
        "blue" => "#0000ff",
        "red" => "#ff0000",
        "darkBlue" => "#000080",
        "darkCyan" => "#008080",
        "darkGreen" => "#008000",
        "darkMagenta" => "#800080",
        "darkRed" => "#800000",
        "darkYellow" => "#808000",
        "darkGray" => "#808080",
        "lightGray" => "#c0c0c0",
        "black" => "#000000",
        "white" => "#ffffff",
        _ => return None,
    })
}

fn is_hex(s: &str) -> bool {
    s.len() == 6 && s.chars().all(|c| c.is_ascii_hexdigit())
}

// ---------------------------------------------------------------- properties

#[derive(Clone, Default, Debug)]
struct RunProps {
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    color: Option<String>,
    size: Option<f64>,
    font: Option<String>,
    highlight: Option<String>,
    valign: Option<String>,
    caps: Option<bool>,
}

impl RunProps {
    fn merge(&mut self, o: &RunProps) {
        macro_rules! m { ($($f:ident),*) => { $( if o.$f.is_some() { self.$f = o.$f.clone(); } )* } }
        m!(bold, italic, underline, strike, color, size, font, highlight, valign, caps);
    }
}

#[derive(Clone, Default, Debug)]
struct ParaProps {
    style: Option<String>,
    align: Option<String>,
    line: Option<String>,
    before: Option<f64>,
    after: Option<f64>,
    indent_left: Option<f64>,
    num: Option<(String, u32)>,
    page_break_before: Option<bool>,
    contextual: Option<bool>,
}

impl ParaProps {
    fn merge(&mut self, o: &ParaProps) {
        macro_rules! m { ($($f:ident),*) => { $( if o.$f.is_some() { self.$f = o.$f.clone(); } )* } }
        m!(style, align, line, before, after, indent_left, num, page_break_before, contextual);
    }
}

#[derive(Default, Debug)]
struct Style {
    name: String,
    based_on: Option<String>,
    ppr: ParaProps,
    rpr: RunProps,
}

/// A numbering instance: its numId, its abstract numbering, and whether it
/// restarts numbering (a startOverride) rather than continuing the abstract list.
#[derive(Clone, Default, PartialEq)]
struct Inst {
    id: String,
    abs: String,
    restart: bool,
}

#[derive(Clone, Copy)]
struct ListLevel {
    ordered: bool,
    start: i64,
}

struct Ctx {
    styles: HashMap<String, Style>,
    default_para_style: Option<String>,
    default_ppr: ParaProps,
    default_rpr: RunProps,
    /// Relationships of the part being read (document, a header, footnotes, ...).
    rels: RefCell<Rels>,
    files: HashMap<String, Vec<u8>>,
    numbering: HashMap<String, HashMap<u32, ListLevel>>,
    instances: HashMap<String, Inst>,
    theme_major: Option<String>,
    theme_minor: Option<String>,
    footnotes: HashMap<String, Vec<Value>>,
    endnotes: HashMap<String, Vec<Value>>,
    comments: Map<String, Value>,
    /// Comments whose range is open at the current point of the document.
    open_comments: RefCell<Vec<String>>,
    /// Width of the text column in twips (to tell left from right floats).
    /// The text width (twips) of the section being read.
    text_width: std::cell::Cell<f64>,
    /// Each section's text width, in order (read ahead, so a section's content knows it).
    section_widths: Vec<f64>,
    /// Sections ended by paragraphs, in order (the body's own is the last one).
    sections: RefCell<Vec<Sect>>,
}

#[derive(Clone)]
struct Rel {
    target: String,
    external: bool,
    kind: String,
}

type Rels = HashMap<String, Rel>;

fn load_rels(files: &HashMap<String, Vec<u8>>, part: &str) -> Rels {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    let mut out = HashMap::new();
    let Some(x) = text_of(files, &format!("{dir}/_rels/{file}.rels")) else { return out };
    let Ok(d) = Document::parse(&x) else { return out };
    for r in d.root_element().children().filter(|n| n.is_element()) {
        if let (Some(id), Some(t)) = (attr(&r, "Id"), attr(&r, "Target")) {
            let external = attr(&r, "TargetMode") == Some("External");
            let target = if external {
                t.to_string()
            } else if let Some(abs) = t.strip_prefix('/') {
                abs.to_string()
            } else {
                normalize(&format!("{dir}/{t}"))
            };
            let kind = attr(&r, "Type").and_then(|t| t.rsplit('/').next()).unwrap_or("").to_string();
            out.insert(id.to_string(), Rel { target, external, kind });
        }
    }
    out
}

/// Anything that ends up in a block list before list items are grouped.
#[allow(clippy::enum_variant_names)] // ListItem is the clearest name.
enum Item {
    Block(Value),
    /// The end of a section (a paragraph that carries a w:sectPr).
    Section,
    ListItem { level: u32, ordered: bool, start: i64, inst: Inst, para: Value },
}

/// One section's layout, as read from its w:sectPr.
#[derive(Clone, Debug)]
pub(crate) struct Sect {
    page: PageSetup,
    cols: u32,
    space: f64,
    /// How the section starts: "nextPage" or "continuous".
    start: &'static str,
    title_page: bool,
    refs: Vec<(bool, String, String)>,
    /// w:pgNumType: numbering restarts at this number, in this format.
    pg_start: Option<i64>,
    pg_fmt: Option<String>,
}

fn read_sect(sect: &Node, defaults: &PageSetup) -> Sect {
    let mut page = defaults.clone();
    read_section(sect, &mut page);
    let (mut cols, mut space) = (1, 0.5);
    if let Some(c) = child(sect, "cols") {
        let listed = c.children().filter(|n| n.is_element() && name(n) == "col").count() as u32;
        cols = num(attr(&c, "num")).map(|n| n as u32).filter(|n| *n > 0).unwrap_or(if listed > 0 { listed } else { 1 });
        if let Some(s) = num(attr(&c, "space")).or_else(|| c.children().find(|n| n.is_element() && name(n) == "col").and_then(|n| num(attr(&n, "space")))) {
            space = round2(s / 1440.0);
        }
    }
    let start = match val(sect, "type") {
        Some("continuous") => "continuous",
        _ => "nextPage",
    };
    let refs = sect
        .children()
        .filter(|n| n.is_element() && matches!(name(n), "headerReference" | "footerReference"))
        .filter_map(|r| Some((name(&r) == "headerReference", attr(&r, "type").unwrap_or("default").to_string(), attr(&r, "id")?.to_string())))
        .collect();
    let pg = child(sect, "pgNumType");
    let pg_start = pg.as_ref().and_then(|p| num(attr(p, "start"))).map(|n| n.round() as i64).filter(|n| (0..=99999).contains(n));
    let pg_fmt = pg
        .as_ref()
        .and_then(|p| attr(p, "fmt"))
        .filter(|f| matches!(*f, "lowerRoman" | "upperRoman" | "lowerLetter" | "upperLetter"))
        .map(str::to_string);
    Sect { page, cols: cols.clamp(1, 6), space, start, title_page: flag(sect, "titlePg") == Some(true), refs, pg_start, pg_fmt }
}

fn page_attrs(p: &PageSetup) -> Value {
    let r = |v: f64| (v * 1000.0).round() / 1000.0;
    json!({
        "width": r(p.width), "height": r(p.height),
        "marginTop": r(p.margin_top), "marginRight": r(p.margin_right),
        "marginBottom": r(p.margin_bottom), "marginLeft": r(p.margin_left),
    })
}

fn same_page(a: &PageSetup, b: &PageSetup) -> bool {
    page_attrs(a) == page_attrs(b)
}

/// Turns the section markers in the body into the editor's model: a
/// `sectionBreak` (holding the page setup of the section it ends and how the
/// next one starts) between sections, and a `columns` block around the content
/// of each section with more than one column.
/// The editor's attributes for a section's own headers, footers and numbering
/// (`hf` holds the header and footer parts each of its references reads as).
fn section_props(s: &Sect, hf: &HashMap<String, Value>) -> Map<String, Value> {
    let mut headers = Map::new();
    let mut footers = Map::new();
    for (header, kind, id) in &s.refs {
        let Some(part) = hf.get(id) else { continue };
        if !matches!(kind.as_str(), "default" | "first" | "even") {
            continue;
        }
        (if *header { &mut headers } else { &mut footers }).insert(kind.clone(), part.clone());
    }
    let mut out = Map::new();
    if !headers.is_empty() {
        out.insert("headers".into(), Value::Object(headers));
    }
    if !footers.is_empty() {
        out.insert("footers".into(), Value::Object(footers));
    }
    if s.title_page {
        out.insert("titlePage".into(), json!(true));
    }
    if let Some(n) = s.pg_start {
        out.insert("pageStart".into(), json!(n));
    }
    if let Some(f) = &s.pg_fmt {
        out.insert("pageFormat".into(), json!(f));
    }
    out
}

/// Word sections the editor keeps as one (a columns block and its neighbours)
/// show the headers of the first of them; later ones only add kinds it lacks.
fn merge_props(into: &mut Option<Map<String, Value>>, next: Map<String, Value>) {
    let Some(cur) = into else {
        *into = Some(next);
        return;
    };
    for key in ["headers", "footers"] {
        let Some(add) = next.get(key).and_then(|v| v.as_object()) else { continue };
        let map = cur.entry(key).or_insert_with(|| json!({}));
        if let Some(m) = map.as_object_mut() {
            for (k, v) in add {
                m.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
    }
}

/// Body blocks with Word's sections made into section breaks and columns blocks;
/// also the last section's headers, footers and numbering, for the document.
fn build_sections(content: Vec<Value>, mut sects: Vec<Sect>, last: Sect, hf: &HashMap<String, Value>) -> (Vec<Value>, Map<String, Value>) {
    sects.push(last);
    let mut pending: Option<Map<String, Value>> = None;
    let mut groups: Vec<Vec<Value>> = vec![Vec::new()];
    for b in content {
        if b["type"] == "__section" {
            groups.push(Vec::new());
        } else {
            groups.last_mut().unwrap().push(b);
        }
    }
    let mut out = Vec::new();
    for (i, blocks) in groups.into_iter().enumerate() {
        let s = &sects[i.min(sects.len() - 1)];
        if i > 0 {
            let prev = &sects[i - 1];
            merge_props(&mut pending, section_props(prev, hf));
            let implied = s.start == "continuous" && same_page(&prev.page, &s.page) && (prev.cols > 1 || s.cols > 1);
            if !implied {
                let mut a = page_attrs(&prev.page);
                a["start"] = json!(s.start);
                for (k, v) in pending.take().unwrap_or_default() {
                    a[k] = v;
                }
                out.push(json!({"type": "sectionBreak", "attrs": a}));
            }
        }
        if s.cols > 1 && !blocks.is_empty() {
            out.push(json!({"type": "columns", "attrs": {"count": s.cols, "space": s.space}, "content": blocks}));
        } else {
            out.extend(blocks);
        }
    }
    merge_props(&mut pending, section_props(sects.last().unwrap(), hf));
    (out, pending.unwrap_or_default())
}

#[derive(Clone, Copy, PartialEq)]
enum BlockKind {
    Plain,
    Code,
    Quote,
}

pub struct Imported {
    pub doc: Value,
    pub page: PageSetup,
    /// Saved in Web Layout: opens in the Pageless view.
    pub pageless: bool,
}

// ---------------------------------------------------------------- entry

pub fn read_docx(bytes: &[u8]) -> Result<Imported, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("Not a valid .docx file ({e})"))?;
    let mut files = HashMap::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
        if f.is_dir() {
            continue;
        }
        let mut buf = Vec::with_capacity(f.size() as usize);
        f.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        files.insert(f.name().trim_start_matches('/').to_string(), buf);
    }

    let main_path = find_main_part(&files).unwrap_or_else(|| "word/document.xml".to_string());
    let main_xml = text_of(&files, &main_path).ok_or("The file has no word/document.xml – is it a Word document?")?;
    let dir = main_path.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default();

    let doc_rels = load_rels(&files, &main_path);
    let mut ctx = Ctx {
        styles: HashMap::new(),
        default_para_style: None,
        default_ppr: ParaProps::default(),
        default_rpr: RunProps::default(),
        rels: RefCell::new(doc_rels.clone()),
        files: HashMap::new(),
        numbering: HashMap::new(),
        instances: HashMap::new(),
        theme_major: None,
        theme_minor: None,
        footnotes: HashMap::new(),
        endnotes: HashMap::new(),
        comments: Map::new(),
        open_comments: RefCell::new(Vec::new()),
        text_width: std::cell::Cell::new(9360.0),
        section_widths: Vec::new(),
        sections: RefCell::new(Vec::new()),
    };
    let part_of = |kind: &str| doc_rels.values().find(|r| r.kind == kind && !r.external).map(|r| r.target.clone());

    if let Some(x) = text_of(&files, &part_of("theme").unwrap_or_else(|| format!("{dir}/theme/theme1.xml"))) {
        if let Ok(d) = Document::parse(&x) {
            for n in d.descendants().filter(|n| n.is_element()) {
                if name(&n) == "majorFont" || name(&n) == "minorFont" {
                    let face = child(&n, "latin").and_then(|l| attr(&l, "typeface")).map(str::to_string);
                    if name(&n) == "majorFont" { ctx.theme_major = face } else { ctx.theme_minor = face }
                }
            }
        }
    }
    if let Some(x) = text_of(&files, &part_of("styles").unwrap_or_else(|| format!("{dir}/styles.xml"))) {
        if let Ok(d) = Document::parse(&x) {
            ctx.load_styles(&d);
        }
    }
    if let Some(x) = text_of(&files, &part_of("numbering").unwrap_or_else(|| format!("{dir}/numbering.xml"))) {
        if let Ok(d) = Document::parse(&x) {
            ctx.load_numbering(&d);
        }
    }
    let settings = part_of("settings").and_then(|p| text_of(&files, &p));
    let settings = settings.as_deref().and_then(|x| Document::parse(x).ok());
    let even_odd = settings.as_ref().is_some_and(|d| flag(&d.root_element(), "evenAndOddHeaders") == Some(true));
    let pageless = settings
        .as_ref()
        .and_then(|d| child(&d.root_element(), "view").and_then(|v| attr(&v, "val").map(|v| v == "web")))
        .unwrap_or(false);
    ctx.files = files;

    let d = Document::parse(&main_xml).map_err(|e| format!("Corrupt document.xml: {e}"))?;
    let body = d
        .root_element()
        .children()
        .find(|n| n.is_element() && name(n) == "body")
        .ok_or("document.xml has no body")?;

    let mut page = PageSetup::default();
    let sect = child(&body, "sectPr");
    if let Some(sect) = &sect {
        read_section(sect, &mut page);
    }
    let width_of = |p: &PageSetup| ((p.width - p.margin_left - p.margin_right) * 1440.0).max(1440.0);
    ctx.section_widths = body
        .descendants()
        .filter(|n| n.is_element() && name(n) == "sectPr" && n.parent().is_some_and(|p| name(&p) == "pPr"))
        .map(|n| width_of(&read_sect(&n, &PageSetup::default()).page))
        .chain(std::iter::once(width_of(&page)))
        .collect();
    ctx.text_width.set(ctx.section_widths[0]);

    // Parts the body refers to: notes and comments first, so references resolve.
    if let Some(p) = part_of("footnotes") {
        ctx.footnotes = ctx.read_notes(&p, "footnote");
    }
    if let Some(p) = part_of("endnotes") {
        ctx.endnotes = ctx.read_notes(&p, "endnote");
    }
    if let Some(p) = part_of("comments") {
        ctx.comments = ctx.read_comments(&p);
    }

    let content = ctx.body_blocks(&body);
    let last = sect.as_ref().map(|s| read_sect(s, &page)).unwrap_or_else(|| read_sect(&body, &page));
    let sects = ctx.sections.take();
    // Each header and footer part, read once, at the width of the first section that uses it.
    // (A section without a reference of a kind shows the previous section's: linked.)
    let mut hf: HashMap<String, Value> = HashMap::new();
    for s in sects.iter().chain(std::iter::once(&last)) {
        for (_, _, id) in &s.refs {
            if hf.contains_key(id) {
                continue;
            }
            let Some(rel) = doc_rels.get(id) else { continue };
            ctx.text_width.set(width_of(&s.page));
            if let Some(blocks) = ctx.read_part_blocks(&rel.target) {
                hf.insert(id.clone(), json!({"type": "doc", "content": blocks}));
            }
        }
    }
    let (content, mut attrs) = build_sections(content, sects, last, &hf);
    let mut content = regroup(content);
    if content.is_empty() {
        content.push(json!({"type": "paragraph"}));
    }

    if even_odd {
        attrs.insert("evenOdd".into(), json!(true));
    }
    // Keep only comments that are anchored somewhere in the text.
    let used = used_comment_ids(&content);
    let comments: Map<String, Value> = ctx.comments.iter().filter(|(k, _)| used.contains(*k)).map(|(k, v)| (k.clone(), v.clone())).collect();
    if !comments.is_empty() {
        attrs.insert("comments".into(), Value::Object(comments));
    }
    let mut doc = json!({"type": "doc", "content": content});
    if !attrs.is_empty() {
        doc["attrs"] = Value::Object(attrs);
    }
    Ok(Imported { doc, page, pageless })
}

fn used_comment_ids(blocks: &[Value]) -> std::collections::HashSet<String> {
    fn walk(v: &Value, out: &mut std::collections::HashSet<String>) {
        if let Some(ms) = v["marks"].as_array() {
            for m in ms.iter().filter(|m| m["type"] == "comment") {
                if let Some(id) = m["attrs"]["id"].as_str() {
                    out.insert(id.to_string());
                }
            }
        }
        if let Some(c) = v["content"].as_array() {
            c.iter().for_each(|c| walk(c, out));
        }
    }
    let mut out = std::collections::HashSet::new();
    blocks.iter().for_each(|b| walk(b, &mut out));
    out
}

fn find_main_part(files: &HashMap<String, Vec<u8>>) -> Option<String> {
    let x = text_of(files, "_rels/.rels")?;
    let d = Document::parse(&x).ok()?;
    let r = d.root_element().children().find(|r| {
        r.is_element() && attr(r, "Type").map(|t| t.ends_with("/officeDocument")).unwrap_or(false)
    })?;
    Some(attr(&r, "Target")?.trim_start_matches('/').to_string())
}

fn text_of(files: &HashMap<String, Vec<u8>>, path: &str) -> Option<String> {
    let b = files.get(path.trim_start_matches('/'))?;
    let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b);
    Some(String::from_utf8_lossy(b).into_owned())
}

fn normalize(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    out.join("/")
}

fn read_section(sect: &Node, page: &mut PageSetup) {
    if let Some(sz) = child(sect, "pgSz") {
        if let (Some(w), Some(h)) = (num(attr(&sz, "w")), num(attr(&sz, "h"))) {
            page.width = w / 1440.0;
            page.height = h / 1440.0;
        }
    }
    if let Some(m) = child(sect, "pgMar") {
        let g = |k| num(attr(&m, k)).map(|v| (v / 1440.0).abs());
        if let Some(v) = g("top") { page.margin_top = v }
        if let Some(v) = g("bottom") { page.margin_bottom = v }
        if let Some(v) = g("left").or(g("start")) { page.margin_left = v }
        if let Some(v) = g("right").or(g("end")) { page.margin_right = v }
    }
}

// ---------------------------------------------------------------- styles

impl Ctx {
    fn load_styles(&mut self, d: &Document) {
        let root = d.root_element();
        if let Some(dd) = child(&root, "docDefaults") {
            if let Some(r) = child(&dd, "rPrDefault").and_then(|n| child(&n, "rPr")) {
                self.default_rpr = self.parse_rpr(&r);
            }
            if let Some(p) = child(&dd, "pPrDefault").and_then(|n| child(&n, "pPr")) {
                self.default_ppr = parse_ppr(&p);
            }
        }
        for s in root.children().filter(|n| n.is_element() && name(n) == "style") {
            let Some(id) = attr(&s, "styleId") else { continue };
            let kind = attr(&s, "type").unwrap_or("paragraph");
            if kind == "paragraph" && attr(&s, "default").map(|v| v == "1" || v == "true").unwrap_or(false) {
                self.default_para_style = Some(id.to_string());
            }
            let style = Style {
                name: val(&s, "name").unwrap_or(id).to_string(),
                based_on: val(&s, "basedOn").map(str::to_string),
                ppr: child(&s, "pPr").map(|p| parse_ppr(&p)).unwrap_or_default(),
                rpr: child(&s, "rPr").map(|r| self.parse_rpr(&r)).unwrap_or_default(),
            };
            self.styles.insert(id.to_string(), style);
        }
    }

    fn load_numbering(&mut self, d: &Document) {
        let root = d.root_element();
        let mut abstracts: HashMap<String, HashMap<u32, ListLevel>> = HashMap::new();
        for a in root.children().filter(|n| n.is_element() && name(n) == "abstractNum") {
            let Some(id) = attr(&a, "abstractNumId") else { continue };
            let mut levels = HashMap::new();
            for l in a.children().filter(|n| n.is_element() && name(n) == "lvl") {
                let ilvl = num(attr(&l, "ilvl")).unwrap_or(0.0) as u32;
                let fmt = val(&l, "numFmt").unwrap_or("decimal");
                let start = num(val(&l, "start")).unwrap_or(1.0) as i64;
                levels.insert(ilvl, ListLevel { ordered: fmt != "bullet" && fmt != "none", start });
            }
            abstracts.insert(id.to_string(), levels);
        }
        for n in root.children().filter(|n| n.is_element() && name(n) == "num") {
            let (Some(id), Some(aid)) = (attr(&n, "numId"), val(&n, "abstractNumId")) else { continue };
            let mut levels = abstracts.get(aid).cloned().unwrap_or_default();
            let mut restart = false;
            for o in n.children().filter(|c| c.is_element() && name(c) == "lvlOverride") {
                let ilvl = num(attr(&o, "ilvl")).unwrap_or(0.0) as u32;
                if let Some(s) = num(val(&o, "startOverride")) {
                    levels.entry(ilvl).or_insert(ListLevel { ordered: true, start: 1 }).start = s as i64;
                    restart = true;
                }
            }
            self.instances.insert(id.to_string(), Inst { id: id.to_string(), abs: aid.to_string(), restart });
            self.numbering.insert(id.to_string(), levels);
        }
    }

    /// Parse the blocks of another part (header, footer) with that part's relationships.
    fn read_part_blocks(&self, path: &str) -> Option<Vec<Value>> {
        let x = text_of(&self.files, path)?;
        let d = Document::parse(&x).ok()?;
        let saved = self.rels.replace(load_rels(&self.files, path));
        let blocks = self.blocks(&d.root_element());
        self.rels.replace(saved);
        Some(blocks)
    }

    fn read_notes(&self, path: &str, tag: &str) -> HashMap<String, Vec<Value>> {
        let mut out = HashMap::new();
        let Some(x) = text_of(&self.files, path) else { return out };
        let Ok(d) = Document::parse(&x) else { return out };
        let saved = self.rels.replace(load_rels(&self.files, path));
        for n in d.root_element().children().filter(|n| n.is_element() && name(n) == tag) {
            if matches!(attr(&n, "type"), Some("separator") | Some("continuationSeparator") | Some("continuationNotice")) {
                continue;
            }
            if let Some(id) = attr(&n, "id") {
                let mut blocks = self.blocks(&n);
                trim_leading_space(&mut blocks);
                out.insert(id.to_string(), blocks);
            }
        }
        self.rels.replace(saved);
        out
    }

    fn read_comments(&self, path: &str) -> Map<String, Value> {
        let mut out = Map::new();
        let Some(x) = text_of(&self.files, path) else { return out };
        let Ok(d) = Document::parse(&x) else { return out };
        for c in d.root_element().children().filter(|n| n.is_element() && name(n) == "comment") {
            let Some(id) = attr(&c, "id") else { continue };
            let text = c
                .children()
                .filter(|p| p.is_element() && name(p) == "p")
                .map(|p| {
                    p.descendants()
                        .filter(|t| t.is_element())
                        .map(|t| match name(&t) {
                            "t" => t.text().unwrap_or("").to_string(),
                            "tab" => "\t".into(),
                            "br" => "\n".into(),
                            _ => String::new(),
                        })
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n");
            let mut v = json!({"author": attr(&c, "author").unwrap_or(""), "text": text});
            if let Some(i) = attr(&c, "initials") {
                v["initials"] = json!(i);
            }
            if let Some(date) = attr(&c, "date") {
                v["date"] = json!(date);
            }
            out.insert(id.to_string(), v);
        }
        out
    }

    fn style_chain(&self, id: &str) -> Vec<&Style> {
        let mut chain = Vec::new();
        let mut cur = Some(id.to_string());
        while let Some(id) = cur {
            if chain.len() > 16 {
                break;
            }
            let Some(s) = self.styles.get(&id) else { break };
            chain.push(s);
            cur = s.based_on.clone();
        }
        chain.reverse();
        chain
    }

    fn parse_rpr(&self, r: &Node) -> RunProps {
        let mut p = RunProps {
            bold: flag(r, "b"),
            italic: flag(r, "i"),
            strike: flag(r, "strike").or(flag(r, "dstrike")),
            caps: flag(r, "caps"),
            ..Default::default()
        };
        if let Some(u) = child(r, "u") {
            p.underline = Some(attr(&u, "val").map(|v| v != "none").unwrap_or(true));
        }
        if let Some(c) = val(r, "color") {
            if is_hex(c) {
                p.color = Some(format!("#{}", c.to_ascii_lowercase()));
            } else if c == "auto" {
                p.color = Some(String::new());
            }
        }
        if let Some(s) = num(val(r, "sz")) {
            p.size = Some(s / 2.0);
        }
        if let Some(f) = child(r, "rFonts") {
            let theme = |t: Option<&str>| match t {
                Some(t) if t.starts_with("major") => self.theme_major.clone(),
                Some(t) if t.starts_with("minor") => self.theme_minor.clone(),
                _ => None,
            };
            p.font = theme(attr(&f, "asciiTheme"))
                .or_else(|| attr(&f, "ascii").map(str::to_string))
                .or_else(|| theme(attr(&f, "hAnsiTheme")))
                .or_else(|| attr(&f, "hAnsi").map(str::to_string));
        }
        if let Some(h) = val(r, "highlight") {
            p.highlight = Some(highlight_hex(h).map(str::to_string).unwrap_or_default());
        } else if let Some(shd) = child(r, "shd") {
            if let Some(fill) = attr(&shd, "fill").filter(|f| is_hex(f) && !f.eq_ignore_ascii_case("ffffff")) {
                p.highlight = Some(format!("#{}", fill.to_ascii_lowercase()));
            }
        }
        if let Some(v) = val(r, "vertAlign") {
            p.valign = Some(v.to_string());
        }
        p
    }

    fn para_props(&self, p: &Node) -> ParaProps {
        let direct = child(p, "pPr").map(|n| parse_ppr(&n)).unwrap_or_default();
        let style_id = direct.style.clone().or_else(|| self.default_para_style.clone());
        let mut out = self.default_ppr.clone();
        if let Some(id) = &style_id {
            for s in self.style_chain(id) {
                out.merge(&s.ppr);
            }
        }
        out.merge(&direct);
        out.style = style_id;
        out
    }

    fn para_run_base(&self, ppr: &ParaProps) -> RunProps {
        let mut out = self.default_rpr.clone();
        if let Some(id) = &ppr.style {
            for s in self.style_chain(id) {
                out.merge(&s.rpr);
            }
        }
        out
    }

    /// The name of a style, lower case (its id when it has none).
    fn style_name(&self, id: &str) -> String {
        self.styles.get(id).map(|s| s.name.to_ascii_lowercase()).unwrap_or_else(|| id.to_ascii_lowercase())
    }

    /// A paragraph style that is a code block (Pandoc's Source Code) or a quote.
    fn block_kind(&self, ppr: &ParaProps) -> BlockKind {
        match ppr.style.as_deref().map(|id| self.style_name(id)).as_deref() {
            Some("source code" | "sourcecode" | "html preformatted") => BlockKind::Code,
            Some("quote" | "block text" | "blocktext" | "intense quote") => BlockKind::Quote,
            _ => BlockKind::Plain,
        }
    }

    fn heading_level(&self, ppr: &ParaProps) -> Option<u32> {
        let id = ppr.style.as_ref()?;
        let n = self.styles.get(id).map(|s| s.name.to_ascii_lowercase()).unwrap_or_else(|| id.to_ascii_lowercase());
        if n == "title" {
            return Some(1);
        }
        let rest = n.strip_prefix("heading").map(str::trim)?;
        match rest.parse::<u32>() {
            Ok(l @ 1..=6) => Some(l),
            _ => None,
        }
    }
}

fn parse_ppr(p: &Node) -> ParaProps {
    let mut o = ParaProps {
        style: val(p, "pStyle").map(str::to_string),
        page_break_before: flag(p, "pageBreakBefore"),
        contextual: flag(p, "contextualSpacing"),
        ..Default::default()
    };
    if let Some(jc) = val(p, "jc") {
        o.align = Some(
            match jc {
                "center" => "center",
                "right" | "end" => "right",
                "both" | "distribute" => "justify",
                _ => "left",
            }
            .to_string(),
        );
    }
    if let Some(sp) = child(p, "spacing") {
        o.before = num(attr(&sp, "before")).map(|v| v / 20.0);
        o.after = num(attr(&sp, "after")).map(|v| v / 20.0);
        if let Some(line) = num(attr(&sp, "line")) {
            o.line = Some(match attr(&sp, "lineRule") {
                Some("exact") | Some("atLeast") => format!("{}pt", round2(line / 20.0)),
                _ => format!("{}", round2(line / 240.0)),
            });
        }
    }
    if let Some(ind) = child(p, "ind") {
        o.indent_left = num(attr(&ind, "left").or(attr(&ind, "start")));
    }
    if let Some(np) = child(p, "numPr") {
        let id = val(&np, "numId").unwrap_or("0").to_string();
        let lvl = num(val(&np, "ilvl")).unwrap_or(0.0) as u32;
        o.num = Some((id, lvl));
    }
    o
}

fn trim_leading_space(blocks: &mut [Value]) {
    if let Some(first) = blocks.first_mut().and_then(|b| b["content"].as_array_mut()).and_then(|c| c.first_mut()) {
        if let Some(t) = first["text"].as_str() {
            first["text"] = json!(t.trim_start());
        }
    }
    if let Some(c) = blocks.first_mut().and_then(|b| b["content"].as_array_mut()) {
        c.retain(|n| n["type"] != "text" || n["text"].as_str().is_some_and(|t| !t.is_empty()));
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

// ---------------------------------------------------------------- blocks

impl Ctx {
    fn blocks(&self, parent: &Node) -> Vec<Value> {
        let mut blocks = self.body_blocks(parent);
        blocks.retain(|b| b["type"] != "__section");
        blocks
    }

    /// Blocks with a `__section` marker after each section that ends in them.
    fn body_blocks(&self, parent: &Node) -> Vec<Value> {
        let mut items = Vec::new();
        self.collect_blocks(parent, &mut items);
        group_lists(items)
    }

    fn collect_blocks(&self, parent: &Node, out: &mut Vec<Item>) {
        for n in parent.children().filter(|n| n.is_element()) {
            match name(&n) {
                "p" => self.paragraph(&n, out),
                "tbl" => out.push(Item::Block(self.table(&n))),
                "sdt" => {
                    if let Some(c) = child(&n, "sdtContent") {
                        self.collect_blocks(&c, out)
                    }
                }
                "customXml" | "ins" | "moveTo" | "AlternateContent" | "Choice" => self.collect_blocks(&n, out),
                "commentRangeStart" => self.open_comment(&n),
                "commentRangeEnd" => self.close_comment(&n),
                _ => {}
            }
        }
    }

    fn open_comment(&self, n: &Node) {
        if let Some(id) = attr(n, "id").filter(|id| self.comments.contains_key(*id)) {
            let mut open = self.open_comments.borrow_mut();
            if !open.iter().any(|o| o == id) {
                open.push(id.to_string());
            }
        }
    }

    fn close_comment(&self, n: &Node) {
        if let Some(id) = attr(n, "id") {
            self.open_comments.borrow_mut().retain(|o| o != id);
        }
    }

    fn paragraph(&self, p: &Node, out: &mut Vec<Item>) {
        let ppr = self.para_props(p);
        let base = self.para_run_base(&ppr);
        let list_num = ppr.num.as_ref().is_some_and(|(id, _)| id != "0");
        let look = match self.heading_level(&ppr) {
            Some(l) if !list_num => heading_look(l),
            _ => NORMAL_LOOK,
        };
        let kind = self.block_kind(&ppr);
        let mut st = InlineState::default();
        self.inlines(p, &base, None, look, &mut st);
        let content = merge_text(st.nodes);
        let sect = child(p, "pPr").and_then(|x| child(&x, "sectPr"));

        if ppr.page_break_before == Some(true) {
            out.push(Item::Block(json!({"type": "pageBreak"})));
        }

        // "Don't add space between paragraphs of the same style" – in practice
        // this is what keeps list items tight.
        let tight = ppr.contextual == Some(true) && ppr.num.as_ref().is_some_and(|(id, _)| id != "0");
        let mut attrs = Map::new();
        if let Some(a) = ppr.align.as_ref().filter(|a| *a != "left") {
            attrs.insert("textAlign".into(), json!(a));
        }
        attrs.insert("lineHeight".into(), json!(ppr.line.clone().unwrap_or_else(|| "1".into())));
        attrs.insert("spaceBefore".into(), json!(if tight { 0.0 } else { ppr.before.unwrap_or(0.0) }));
        attrs.insert("spaceAfter".into(), json!(if tight { 0.0 } else { ppr.after.unwrap_or(0.0) }));

        let list = ppr.num.as_ref().filter(|(id, _)| id != "0").map(|(id, lvl)| {
            let l = self.numbering.get(id).and_then(|m| m.get(lvl)).copied().unwrap_or(ListLevel { ordered: false, start: 1 });
            let inst = self.instances.get(id).cloned().unwrap_or_else(|| Inst { id: id.clone(), abs: id.clone(), restart: false });
            (*lvl, l, inst)
        });

        // Text before each page break becomes its own paragraph, with the same
        // paragraph properties; only the first piece keeps the list numbering.
        let mut pieces: Vec<(Vec<Value>, bool)> = st.pieces.drain(..).map(|p| (merge_text(p), true)).collect();
        let only_extras = content.is_empty() && (!pieces.is_empty() || !st.after.is_empty());
        pieces.push((content, false));
        let mut list = list;
        for (content, broken) in pieces {
            let last = !broken;
            // The empty paragraph that only carries a section's properties is dropped.
            if !content.is_empty() || (last && !only_extras && sect.is_none()) {
                let mut attrs = attrs.clone();
                let mut node = Map::new();
                match (list.is_none(), self.heading_level(&ppr)) {
                    (true, Some(level)) => {
                        node.insert("type".into(), json!("heading"));
                        attrs.insert("level".into(), json!(level));
                    }
                    _ => {
                        node.insert("type".into(), json!("paragraph"));
                        if list.is_none() {
                            let ind = (ppr.indent_left.unwrap_or(0.0) / 720.0).round() as i64;
                            if ind > 0 {
                                attrs.insert("indent".into(), json!(ind.min(8)));
                            }
                        }
                    }
                }
                node.insert("attrs".into(), Value::Object(attrs));
                if !content.is_empty() {
                    node.insert("content".into(), Value::Array(content));
                }
                let mut node = Value::Object(node);
                if list.is_none() && node["type"] == "paragraph" {
                    match kind {
                        BlockKind::Code => node = code_block(&node),
                        // Grouped into a quote with the paragraphs next to it (see `regroup`).
                        BlockKind::Quote => node["_quote"] = json!(true),
                        BlockKind::Plain => {}
                    }
                }
                match list.take() {
                    Some((level, l, inst)) => out.push(Item::ListItem { level, ordered: l.ordered, start: l.start, inst, para: node }),
                    None => out.push(Item::Block(node)),
                }
            }
            if broken {
                out.push(Item::Block(json!({"type": "pageBreak"})));
            }
        }
        for tb in st.after.drain(..) {
            out.push(Item::Block(tb));
        }
        if let Some(sect) = sect {
            let mut sections = self.sections.borrow_mut();
            sections.push(read_sect(&sect, &PageSetup::default()));
            if let Some(w) = self.section_widths.get(sections.len()) {
                self.text_width.set(*w);
            }
            out.push(Item::Section);
        }
    }

    fn inlines(&self, parent: &Node, base: &RunProps, link: Option<&str>, look: Look, st: &mut InlineState) {
        for n in parent.children().filter(|n| n.is_element()) {
            match name(&n) {
                "r" => self.run(&n, base, link, look, st),
                "hyperlink" => {
                    let href = attr(&n, "id")
                        .and_then(|id| self.rels.borrow().get(id).cloned())
                        .filter(|r| r.external)
                        .map(|r| r.target);
                    self.inlines(&n, base, href.as_deref().or(link), look, st);
                }
                "sdt" => {
                    if let Some(c) = child(&n, "sdtContent") {
                        self.inlines(&c, base, link, look, st)
                    }
                }
                "ins" | "moveTo" | "del" | "moveFrom" => {
                    let kind = if matches!(name(&n), "ins" | "moveTo") { "insertion" } else { "deletion" };
                    let mut a = Map::new();
                    if let Some(v) = attr(&n, "author") {
                        a.insert("author".into(), json!(v));
                    }
                    if let Some(v) = attr(&n, "date") {
                        a.insert("date".into(), json!(v));
                    }
                    // An insertion can hold a deletion (someone deleted text another
                    // author inserted); the run then carries both marks.
                    let mark = json!({"type": kind, "attrs": a});
                    let prev = st.change.iter().position(|c| c["type"] == kind).map(|i| st.change.remove(i));
                    st.change.push(mark);
                    self.inlines(&n, base, link, look, st);
                    st.change.retain(|c| c["type"] != kind);
                    st.change.extend(prev);
                }
                "fldSimple" => match field_kind(attr(&n, "instr").unwrap_or("")) {
                    Some(kind) => st.field(kind, base, link, look),
                    None => self.inlines(&n, base, link, look, st),
                },
                "smartTag" | "customXml" | "dir" | "bdo" => self.inlines(&n, base, link, look, st),
                "commentRangeStart" => self.open_comment(&n),
                "commentRangeEnd" => self.close_comment(&n),
                _ => {}
            }
        }
    }

    fn run(&self, r: &Node, base: &RunProps, link: Option<&str>, look: Look, st: &mut InlineState) {
        let mut props = base.clone();
        let rpr = child(r, "rPr");
        if let Some(id) = rpr.as_ref().and_then(|x| val(x, "rStyle")) {
            for s in self.style_chain(id) {
                props.merge(&s.rpr);
            }
        }
        if let Some(x) = &rpr {
            props.merge(&self.parse_rpr(x));
        }
        let mut marks = marks_for(&props, link, look);
        // Pandoc's Verbatim Char style is inline code: its font goes with it.
        let code = rpr.as_ref().and_then(|x| val(x, "rStyle")).is_some_and(|id| matches!(self.style_name(id).as_str(), "verbatim char" | "verbatimchar" | "html code"));
        if code {
            marks.retain(|m| !matches!(m["type"].as_str(), Some("textStyle" | "highlight")));
            marks.push(json!({"type": "code"}));
        }
        for id in self.open_comments.borrow().iter() {
            marks.push(json!({"type": "comment", "attrs": {"id": id}}));
        }
        marks.extend(st.change.iter().cloned());
        for c in r.children().filter(|n| n.is_element()) {
            if st.in_field_result() && matches!(name(&c), "t" | "tab" | "br" | "cr" | "noBreakHyphen" | "sym") {
                continue; // a PAGE/NUMPAGES result is recomputed by the editor
            }
            match name(&c) {
                "fldChar" => match attr(&c, "fldCharType") {
                    Some("begin") => st.fields.push(Fld::default()),
                    Some("separate") => {
                        if let Some(f) = st.fields.last_mut() {
                            f.result = true;
                            if let Some(kind) = field_kind(&f.instr) {
                                f.emitted = true;
                                f.hide = true;
                                st.nodes.push(field_node(kind, &marks));
                            }
                        }
                    }
                    Some("end") => {
                        if let Some(f) = st.fields.pop() {
                            if !f.emitted {
                                if let Some(kind) = field_kind(&f.instr) {
                                    st.nodes.push(field_node(kind, &marks));
                                }
                            }
                        }
                    }
                    _ => {}
                },
                "instrText" => {
                    if let Some(f) = st.fields.last_mut().filter(|f| !f.result) {
                        f.instr.push_str(c.text().unwrap_or(""));
                    }
                }
                "footnoteReference" | "endnoteReference" => {
                    let kind = if name(&c) == "footnoteReference" { "footnote" } else { "endnote" };
                    let notes = if kind == "footnote" { &self.footnotes } else { &self.endnotes };
                    if let Some(blocks) = attr(&c, "id").and_then(|id| notes.get(id)) {
                        let content = if blocks.is_empty() { vec![json!({"type": "paragraph"})] } else { blocks.clone() };
                        let mut node = json!({"type": "footnote", "attrs": {"kind": kind, "content": content}});
                        let keep: Vec<Value> = marks.iter().filter(|m| matches!(m["type"].as_str(), Some("insertion" | "deletion" | "comment"))).cloned().collect();
                        if !keep.is_empty() {
                            node["marks"] = json!(keep);
                        }
                        st.nodes.push(node);
                    }
                }
                "delText" if st.change.iter().any(|c| c["type"] == "deletion") => {
                    st.text(c.text().unwrap_or(""), &marks);
                }
                "t" => {
                    let t = c.text().unwrap_or("");
                    let t = if props.caps == Some(true) { t.to_uppercase() } else { t.to_string() };
                    st.text(&t, &marks);
                }
                "tab" | "ptab" => st.text("\t", &marks),
                "noBreakHyphen" => st.text("\u{2011}", &marks),
                "sym" => {
                    if let Some(ch) = attr(&c, "char").and_then(|h| u32::from_str_radix(h, 16).ok()) {
                        let ch = if (0xF000..=0xF0FF).contains(&ch) { ch - 0xF000 } else { ch };
                        if let Some(ch) = char::from_u32(ch) {
                            st.text(&ch.to_string(), &marks);
                        }
                    }
                }
                "br" => match attr(&c, "type") {
                    Some("page") => {
                        let before = std::mem::take(&mut st.nodes);
                        st.pieces.push(before);
                    }
                    _ => st.nodes.push(json!({"type": "hardBreak"})),
                },
                "cr" => st.nodes.push(json!({"type": "hardBreak"})),
                "drawing" | "pict" | "AlternateContent" | "object" => {
                    if let Some(tb) = self.text_box(&c) {
                        st.after.push(tb);
                    } else if let Some(mut img) = self.image(&c) {
                        if !marks.is_empty() {
                            let keep: Vec<Value> = marks.iter().filter(|m| matches!(m["type"].as_str(), Some("insertion" | "deletion" | "comment" | "link"))).cloned().collect();
                            if !keep.is_empty() {
                                img["marks"] = json!(keep);
                            }
                        }
                        st.nodes.push(img);
                    }
                }
                _ => {}
            }
        }
    }

    fn image(&self, n: &Node) -> Option<Value> {
        // Prefer DrawingML (a:blip), fall back to VML (v:imagedata).
        let (rid, extent) = if let Some(blip) = n.descendants().find(|d| d.is_element() && name(d) == "blip") {
            let ext = n
                .descendants()
                .find(|d| d.is_element() && name(d) == "extent")
                .and_then(|e| Some((num(attr(&e, "cx"))?, num(attr(&e, "cy"))?)));
            (attr(&blip, "embed")?, ext)
        } else {
            let d = n.descendants().find(|d| d.is_element() && name(d) == "imagedata")?;
            (attr(&d, "id")?, None)
        };
        let rel = self.rels.borrow().get(rid).cloned()?;
        if rel.external {
            return None;
        }
        let bytes = self.files.get(&rel.target)?;
        let lower = rel.target.to_ascii_lowercase();
        let ext = lower.rsplit('.').next()?.to_string();
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        let size = extent.map(|(cx, cy)| ((cx / 9525.0).round() as i64, (cy / 9525.0).round() as i64));
        let mut attrs = Map::new();
        let mime = match ext.as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" | "jpe" => Some("image/jpeg"),
            "gif" => Some("image/gif"),
            "bmp" => Some("image/bmp"),
            "svg" => Some("image/svg+xml"),
            "webp" => Some("image/webp"),
            _ => None,
        };
        match mime {
            Some(mime) => {
                attrs.insert("src".into(), json!(format!("data:{mime};base64,{b64}")));
            }
            None => {
                // EMF/WMF/TIFF: a web view cannot draw these. Keep the original
                // bytes for saving and show a placeholder (the desktop app
                // replaces it with a rendered preview where it can).
                let kind = match ext.as_str() {
                    "emf" | "emz" => "emf",
                    "wmf" | "wmz" => "wmf",
                    "tif" | "tiff" => "tiff",
                    _ => return None,
                };
                let (w, h) = size.unwrap_or((200, 150));
                attrs.insert("src".into(), json!(placeholder_svg(kind, w, h)));
                attrs.insert("original".into(), json!(b64));
                attrs.insert("originalType".into(), json!(if ext.ends_with('z') { ext.clone() } else { kind.to_string() }));
            }
        }
        if let Some((w, h)) = size {
            attrs.insert("width".into(), json!(w));
            attrs.insert("height".into(), json!(h));
        }
        if let Some(anchor) = n.descendants().find(|d| d.is_element() && name(d) == "anchor") {
            let (wrap, align) = self.float_layout(&anchor, size.map(|s| s.0 as f64 * 15.0).unwrap_or(0.0));
            attrs.insert("wrap".into(), json!(wrap));
            attrs.insert("align".into(), json!(align));
            attrs.extend(Self::anchor_position(&anchor));
        } else if let Some(vml) = Self::vml_float(n) {
            attrs.extend(vml);
        }
        Some(json!({"type": "image", "attrs": attrs}))
    }

    /// Where an anchored drawing sits: an offset (px) or alignment on each axis, and
/// what it is measured from.
fn anchor_position(anchor: &Node) -> Map<String, Value> {
    let mut out = Map::new();
    for (tag, rel_key, pos_key, align_key, rels, default_rel) in [
        ("positionH", "relX", "posX", "alignX", &["page", "margin", "column", "character", "leftMargin", "rightMargin", "insideMargin", "outsideMargin"][..], "column"),
        ("positionV", "relY", "posY", "alignY", &["page", "margin", "paragraph", "line", "topMargin", "bottomMargin", "insideMargin", "outsideMargin"][..], "paragraph"),
    ] {
        let Some(p) = child(anchor, tag) else { continue };
        let rel = attr(&p, "relativeFrom").filter(|r| rels.contains(r)).unwrap_or(default_rel);
        // The editor measures from the page, its margins, a margin's own area, the column
        // or the paragraph; a character or line is taken as its column or paragraph.
        let rel = match rel {
            "character" => "column",
            "line" => "paragraph",
            r => r,
        };
        out.insert(rel_key.into(), json!(rel));
        if let Some(off) = child(&p, "posOffset").and_then(|o| num(o.text())) {
            out.insert(pos_key.into(), json!((off / 9525.0 * 100.0).round() / 100.0));
        } else if let Some(al) = child(&p, "align").and_then(|a| a.text()) {
            let al = match al {
                "right" | "outside" | "bottom" => if tag == "positionH" { "right" } else { "bottom" },
                "center" => "center",
                _ => if tag == "positionH" { "left" } else { "top" },
            };
            out.insert(align_key.into(), json!(al));
        }
    }
    out
}

/// A VML shape's floating position, from its style (`position:absolute; margin-left: ...`).
fn vml_float(n: &Node) -> Option<Map<String, Value>> {
    let shape = n
        .descendants()
        .find(|d| d.is_element() && matches!(name(d), "shape" | "rect" | "roundrect") && attr(d, "style").is_some() && d.ancestors().take_while(|a| a != n).all(|a| name(&a) != "txbxContent"))?;
    let style = attr(&shape, "style")?;
    let get = |k: &str| style.split(';').find_map(|kv| kv.split_once(':').filter(|(a, _)| a.trim().eq_ignore_ascii_case(k)).map(|(_, v)| v.trim().to_string()));
    if !get("position").is_some_and(|p| p.eq_ignore_ascii_case("absolute")) {
        return None;
    }
    let len = |v: Option<String>| -> Option<f64> {
        let v = v?;
        let (n, unit) = v.trim().split_at(v.trim().find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.trim().len()));
        let n: f64 = n.trim().parse().ok()?;
        Some(match unit {
            "pt" => n * 4.0 / 3.0,
            "in" => n * 96.0,
            "cm" => n * 96.0 / 2.54,
            "mm" => n * 96.0 / 25.4,
            "px" | "" => n,
            _ => return None,
        })
    };
    let mut out = Map::new();
    let wrap = n.descendants().find(|d| d.is_element() && name(d) == "wrap").and_then(|w| attr(&w, "type").map(str::to_string));
    let z: f64 = get("z-index").and_then(|z| z.parse().ok()).unwrap_or(0.0);
    let wrap = match wrap.as_deref() {
        Some("topAndBottom") => "topBottom",
        Some("square" | "tight" | "through") => "square",
        _ if z < 0.0 => "behind",
        _ => "front",
    };
    out.insert("wrap".into(), json!(wrap));
    // The same references as DrawingML's: a margin's own area keeps its name.
    let rel = |k: &str, default: &str| match get(k).as_deref() {
        Some("page") => "page".to_string(),
        Some("margin") => "margin".to_string(),
        Some("left-margin-area") => "leftMargin".to_string(),
        Some("right-margin-area") => "rightMargin".to_string(),
        Some("top-margin-area") => "topMargin".to_string(),
        Some("bottom-margin-area") => "bottomMargin".to_string(),
        Some("inner-margin-area") => "insideMargin".to_string(),
        Some("outer-margin-area") => "outsideMargin".to_string(),
        _ => default.to_string(),
    };
    out.insert("relX".into(), json!(rel("mso-position-horizontal-relative", "column")));
    out.insert("relY".into(), json!(rel("mso-position-vertical-relative", "paragraph")));
    match get("mso-position-horizontal").as_deref() {
        Some(al @ ("left" | "center" | "right")) => {
            out.insert("alignX".into(), json!(al));
        }
        _ => {
            out.insert("posX".into(), json!((len(get("margin-left")).unwrap_or(0.0) * 100.0).round() / 100.0));
        }
    }
    match get("mso-position-vertical").as_deref() {
        Some(al @ ("top" | "center" | "bottom")) => {
            out.insert("alignY".into(), json!(al));
        }
        _ => {
            out.insert("posY".into(), json!((len(get("margin-top")).unwrap_or(0.0) * 100.0).round() / 100.0));
        }
    }
    let side = if out.get("alignX").and_then(|v| v.as_str()) == Some("right") { "right" } else if out.get("alignX").and_then(|v| v.as_str()) == Some("center") { "center" } else { "left" };
    out.insert("align".into(), json!(side));
    Some(out)
}

/// Wrapping style and horizontal side of a floating (anchored) drawing.
    fn float_layout(&self, anchor: &Node, width_twips: f64) -> (&'static str, &'static str) {
        let kid = |n: &str| child(anchor, n);
        let wrap = if kid("wrapTopAndBottom").is_some() {
            "topBottom"
        } else if kid("wrapSquare").is_some() || kid("wrapTight").is_some() || kid("wrapThrough").is_some() {
            "square"
        } else if attr(anchor, "behindDoc").is_some_and(|v| v == "1" || v == "true") {
            "behind"
        } else {
            "front"
        };
        let align = match kid("positionH").and_then(|p| child(&p, "align")).and_then(|a| a.text()) {
            Some("right") | Some("outside") => "right",
            Some("center") => "center",
            Some(_) => "left",
            None => {
                let off = kid("positionH").and_then(|p| child(&p, "posOffset")).and_then(|o| num(o.text())).unwrap_or(0.0) / 635.0;
                if off + width_twips / 2.0 > self.text_width.get() / 2.0 { "right" } else { "left" }
            }
        };
        (wrap, align)
    }

    /// A text box (DrawingML or VML) as a block holding its paragraphs.
    fn text_box(&self, n: &Node) -> Option<Value> {
        let content = n.descendants().find(|d| d.is_element() && name(d) == "txbxContent")?;
        let mut blocks = self.blocks(&content);
        if blocks.is_empty() {
            blocks.push(json!({"type": "paragraph"}));
        }
        // The box's own drawing, not one in its text (a picture in the box has its own).
        let own = |d: &Node| d.is_element() && d.ancestors().take_while(|a| a != n).all(|a| name(&a) != "txbxContent");
        let width = n
            .descendants()
            .find(|d| own(d) && name(d) == "extent")
            .and_then(|e| num(attr(&e, "cx")))
            .map(|cx| (cx / 9525.0).round() as i64)
            .or_else(|| {
                let style = n.descendants().find(|d| own(d) && attr(d, "style").is_some()).and_then(|d| attr(&d, "style"))?;
                let w = style.split(';').find_map(|kv| kv.trim().strip_prefix("width:"))?;
                let w = w.trim();
                let pt: f64 = w.trim_end_matches("pt").trim_end_matches("px").parse().ok()?;
                Some(if w.ends_with("pt") { (pt * 4.0 / 3.0).round() as i64 } else { pt.round() as i64 })
            });
        let mut attrs = Map::new();
        if let Some(w) = width.filter(|w| *w > 0) {
            attrs.insert("width".into(), json!(w));
        }
        // Floating: where it sits on the page, and how text wraps around it.
        // (DrawingML first; a VML-only box says it in its style.)
        let drawing = n.descendants().find(|d| own(d) && name(d) == "anchor" && d.ancestors().all(|a| name(&a) != "Fallback"));
        if let Some(anchor) = drawing {
            let (wrap, align) = self.float_layout(&anchor, width.unwrap_or(0) as f64 * 15.0);
            attrs.insert("wrap".into(), json!(wrap));
            attrs.insert("align".into(), json!(align));
            attrs.extend(Self::anchor_position(&anchor));
        } else if n.descendants().all(|d| !(own(&d) && name(&d) == "inline")) {
            if let Some(vml) = Self::vml_float(n) {
                attrs.extend(vml);
            }
        }
        Some(json!({"type": "textBox", "attrs": attrs, "content": blocks}))
    }

    fn table(&self, tbl: &Node) -> Value {
        let grid: Vec<f64> = child(tbl, "tblGrid")
            .map(|g| {
                g.children()
                    .filter(|c| c.is_element() && name(c) == "gridCol")
                    .map(|c| num(attr(&c, "w")).unwrap_or(0.0))
                    .collect()
            })
            .unwrap_or_default();

        let mut keep: Vec<bool> = Vec::new();
        let mut rows: Vec<Vec<Value>> = Vec::new();
        let mut origin: HashMap<usize, (usize, usize)> = HashMap::new();
        let trs: Vec<Node> = tbl
            .children()
            .filter(|c| c.is_element())
            .flat_map(|c| match name(&c) {
                "tr" => vec![c],
                "sdt" | "customXml" => c.descendants().filter(|d| d.is_element() && name(d) == "tr").collect(),
                _ => vec![],
            })
            .collect();

        for tr in trs {
            let row_idx = rows.len();
            let mut cells = Vec::new();
            let mut col = 0usize;
            let trpr = child(&tr, "trPr");
            if let Some(before) = trpr.as_ref().and_then(|t| num(val(t, "gridBefore"))) {
                col += before as usize;
            }
            let header = trpr.as_ref().and_then(|t| flag(t, "tblHeader")) == Some(true);
            // "Allow row to break across pages" off.
            keep.push(trpr.as_ref().and_then(|t| flag(t, "cantSplit")) == Some(true));
            // Cells above that this row extends; undone if the row ends up empty.
            let mut extended: Vec<(usize, usize)> = Vec::new();
            for tc in tr.children().filter(|c| c.is_element() && name(c) == "tc") {
                let tcpr = child(&tc, "tcPr");
                let span = tcpr.as_ref().and_then(|p| num(val(p, "gridSpan"))).unwrap_or(1.0).max(1.0) as usize;
                let vmerge = tcpr.as_ref().and_then(|p| child(p, "vMerge")).map(|v| attr(&v, "val").unwrap_or("continue").to_string());
                if vmerge.as_deref() == Some("continue") {
                    if let Some(&(r, i)) = origin.get(&col) {
                        let cell: &mut Value = &mut rows[r][i];
                        let rs = cell["attrs"]["rowspan"].as_i64().unwrap_or(1);
                        cell["attrs"]["rowspan"] = json!(rs + 1);
                        extended.push((r, i));
                        col += span;
                        continue;
                    }
                }
                let mut content = self.blocks(&tc);
                if content.is_empty() {
                    content.push(json!({"type": "paragraph"}));
                }
                let widths: Vec<i64> = (col..col + span)
                    .map(|c| grid.get(c).copied().unwrap_or(0.0))
                    .map(|w| (w / 15.0).round() as i64)
                    .collect();
                let colwidth = if widths.iter().all(|w| *w > 0) { json!(widths) } else { Value::Null };
                let mut attrs = json!({"colspan": span, "rowspan": 1, "colwidth": colwidth});
                if let Some(fill) = tcpr.as_ref().and_then(|p| child(p, "shd")).and_then(|s| attr(&s, "fill")).filter(|f| is_hex(f)) {
                    if !fill.eq_ignore_ascii_case("ffffff") {
                        attrs["backgroundColor"] = json!(format!("#{}", fill.to_ascii_lowercase()));
                    }
                }
                if vmerge.as_deref() == Some("restart") {
                    origin.insert(col, (row_idx, cells.len()));
                } else {
                    origin.remove(&col);
                }
                let kind = if header { "tableHeader" } else { "tableCell" };
                cells.push(json!({"type": kind, "attrs": attrs, "content": content}));
                col += span;
            }
            // A row made only of vertical-merge continuations can't exist in the
            // editor; drop it and shrink the merges over it to match.
            if cells.is_empty() {
                for (r, i) in extended {
                    let cell: &mut Value = &mut rows[r][i];
                    let rs = cell["attrs"]["rowspan"].as_i64().unwrap_or(2);
                    cell["attrs"]["rowspan"] = json!((rs - 1).max(1));
                }
            }
            rows.push(cells);
        }
        let rows: Vec<Value> = rows
            .into_iter()
            .zip(keep)
            .filter(|(r, _)| !r.is_empty())
            .map(|(cells, keep)| {
                let mut row = json!({"type": "tableRow", "content": cells});
                if keep {
                    row["attrs"] = json!({"cantSplit": true});
                }
                row
            })
            .collect();
        if rows.is_empty() {
            return json!({"type": "paragraph"});
        }
        json!({"type": "table", "content": rows})
    }
}

#[derive(Default)]
struct InlineState {
    nodes: Vec<Value>,
    /// Content before each page break in the paragraph, in order.
    pieces: Vec<Vec<Value>>,
    /// Blocks (text boxes) found inside the paragraph, placed after it.
    after: Vec<Value>,
    /// Tracked-change mark (insertion/deletion) for runs being read.
    change: Vec<Value>,
    /// Complex fields (fldChar begin/separate/end) currently open.
    fields: Vec<Fld>,
}

#[derive(Default)]
struct Fld {
    instr: String,
    result: bool,
    emitted: bool,
    hide: bool,
}

/// PAGE and NUMPAGES fields become live fields; others keep their result text.
fn field_kind(instr: &str) -> Option<&'static str> {
    match instr.split_whitespace().next().map(str::to_ascii_uppercase).as_deref() {
        Some("PAGE") => Some("page"),
        Some("NUMPAGES") | Some("SECTIONPAGES") => Some("pages"),
        _ => None,
    }
}

fn field_node(kind: &str, marks: &[Value]) -> Value {
    let mut n = json!({"type": "field", "attrs": {"kind": kind}});
    let keep: Vec<Value> = marks.iter().filter(|m| !matches!(m["type"].as_str(), Some("link"))).cloned().collect();
    if !keep.is_empty() {
        n["marks"] = json!(keep);
    }
    n
}

fn placeholder_svg(kind: &str, w: i64, h: i64) -> String {
    let label = format!("{} picture", kind.to_uppercase());
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><rect x="0.5" y="0.5" width="{}" height="{}" fill="#f4f4f4" stroke="#b0b0b0" stroke-dasharray="4 3"/><text x="50%" y="50%" font-family="Segoe UI,Arial,sans-serif" font-size="12" fill="#707070" text-anchor="middle" dominant-baseline="middle">{label}</text></svg>"##,
        (w - 1).max(1),
        (h - 1).max(1)
    );
    format!("data:image/svg+xml;base64,{}", base64::engine::general_purpose::STANDARD.encode(svg))
}

impl InlineState {
    fn in_field_result(&self) -> bool {
        self.fields.iter().any(|f| f.hide)
    }

    fn field(&mut self, kind: &str, base: &RunProps, link: Option<&str>, look: Look) {
        let mut marks = marks_for(base, link, look);
        marks.extend(self.change.iter().cloned());
        self.nodes.push(field_node(kind, &marks));
    }

    fn text(&mut self, t: &str, marks: &[Value]) {
        if t.is_empty() {
            return;
        }
        let mut n = json!({"type": "text", "text": t});
        if !marks.is_empty() {
            n["marks"] = json!(marks);
        }
        self.nodes.push(n);
    }
}

/// What the editor shows without any run formatting, per paragraph kind.
#[derive(Clone, Copy)]
struct Look {
    font: &'static str,
    size: f64,
    color: &'static str,
}

const NORMAL_LOOK: Look = Look { font: DEFAULT_FONT, size: DEFAULT_SIZE_PT, color: "#000000" };

fn heading_look(level: u32) -> Look {
    let (size, color) = match level {
        1 => (16.0, "#2f5496"),
        2 => (13.0, "#2f5496"),
        3 => (12.0, "#1f3763"),
        4 | 5 => (11.0, "#2f5496"),
        _ => (11.0, "#1f3763"),
    };
    Look { font: "Calibri Light", size, color }
}

fn marks_for(p: &RunProps, link: Option<&str>, look: Look) -> Vec<Value> {
    let mut m = Vec::new();
    if let Some(href) = link {
        m.push(json!({"type": "link", "attrs": {"href": href}}));
    }
    if p.bold == Some(true) { m.push(json!({"type": "bold"})) }
    if p.italic == Some(true) { m.push(json!({"type": "italic"})) }
    if p.underline == Some(true) && link.is_none() { m.push(json!({"type": "underline"})) }
    if p.strike == Some(true) { m.push(json!({"type": "strike"})) }
    match p.valign.as_deref() {
        Some("superscript") => m.push(json!({"type": "superscript"})),
        Some("subscript") => m.push(json!({"type": "subscript"})),
        _ => {}
    }
    let mut ts = Map::new();
    if p.color.as_deref() == Some("") && look.color != "#000000" {
        ts.insert("color".into(), json!("#000000"));
    }
    if let Some(c) = p.color.as_ref().filter(|c| !c.is_empty() && *c != look.color) {
        if link.is_none() || c != "#0563c1" {
            ts.insert("color".into(), json!(c));
        }
    }
    if let Some(f) = p.font.as_ref().filter(|f| !f.is_empty() && *f != look.font) {
        ts.insert("fontFamily".into(), json!(f));
    }
    if let Some(s) = p.size.filter(|s| (*s - look.size).abs() > 0.01) {
        ts.insert("fontSize".into(), json!(format!("{}pt", s)));
    }
    if !ts.is_empty() {
        m.push(json!({"type": "textStyle", "attrs": ts}));
    }
    if let Some(h) = p.highlight.as_ref().filter(|h| !h.is_empty()) {
        m.push(json!({"type": "highlight", "attrs": {"color": h}}));
    }
    m
}

/// A Source Code paragraph's text as a code block; its line breaks are new lines.
fn code_block(p: &Value) -> Value {
    let text: String = p["content"]
        .as_array()
        .map(|c| c.iter().map(|n| if n["type"] == "hardBreak" { "\n" } else { n["text"].as_str().unwrap_or("") }).collect())
        .unwrap_or_default();
    if text.is_empty() {
        json!({"type": "codeBlock"})
    } else {
        json!({"type": "codeBlock", "content": [{"type": "text", "text": text}]})
    }
}

/// Joins what Word keeps as separate paragraphs: the lines of a code block, and the
/// paragraphs of a quote. Goes into every block and note.
fn regroup(blocks: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(blocks.len());
    let mut in_quote = false;
    for mut b in blocks {
        if let Some(c) = b.get_mut("content").and_then(Value::as_array_mut) {
            let kids = std::mem::take(c);
            *c = regroup(kids);
        }
        if let Some(c) = b.get_mut("attrs").and_then(|a| a.get_mut("content")).and_then(Value::as_array_mut) {
            let kids = std::mem::take(c);
            *c = regroup(kids);
        }
        if b.get("_quote").is_some() {
            if let Some(o) = b.as_object_mut() {
                o.remove("_quote");
            }
            match out.last_mut() {
                Some(q) if in_quote => q["content"].as_array_mut().unwrap().push(b),
                _ => out.push(json!({"type": "blockquote", "content": [b]})),
            }
            in_quote = true;
            continue;
        }
        in_quote = false;
        if b["type"] == "codeBlock" {
            if let Some(prev) = out.last_mut().filter(|l| l["type"] == "codeBlock") {
                let joined = format!("{}\n{}", plain(prev), plain(&b));
                *prev = json!({"type": "codeBlock", "content": [{"type": "text", "text": joined}]});
                continue;
            }
        }
        out.push(b);
    }
    out
}

fn plain(code: &Value) -> String {
    code["content"].as_array().map(|c| c.iter().filter_map(|t| t["text"].as_str()).collect()).unwrap_or_default()
}

/// A bullet list whose every item starts with a box (as Chaapa writes a checklist) is a checklist.
fn checklist(list: Value) -> Value {
    let boxed = |li: &Value| {
        let t = li["content"][0]["content"][0]["text"].as_str().unwrap_or("");
        ["\u{2610} ", "\u{2612} ", "\u{2611} "].iter().find(|b| t.starts_with(*b)).map(|b| b.len())
    };
    let items = list["content"].as_array().cloned().unwrap_or_default();
    if items.is_empty() || !items.iter().all(|li| boxed(li).is_some()) {
        return list;
    }
    let items: Vec<Value> = items
        .into_iter()
        .map(|mut li| {
            let cut = boxed(&li).unwrap();
            let t = li["content"][0]["content"][0]["text"].as_str().unwrap_or("").to_string();
            let checked = !t.starts_with('\u{2610}');
            let rest = &t[cut..];
            let inl = li["content"][0]["content"].as_array_mut().unwrap();
            if rest.is_empty() {
                inl.remove(0);
            } else {
                inl[0]["text"] = json!(rest);
            }
            if inl.is_empty() {
                if let Some(o) = li["content"][0].as_object_mut() {
                    o.remove("content");
                }
            }
            li["type"] = json!("taskItem");
            li["attrs"] = json!({"checked": checked});
            li
        })
        .collect();
    json!({"type": "taskList", "content": items})
}

/// Merge adjacent text nodes that carry identical marks.
fn merge_text(nodes: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(nodes.len());
    for n in nodes {
        if let Some(last) = out.last_mut() {
            if last["type"] == "text" && n["type"] == "text" && last.get("marks") == n.get("marks") {
                let joined = format!("{}{}", last["text"].as_str().unwrap_or(""), n["text"].as_str().unwrap_or(""));
                last["text"] = json!(joined);
                continue;
            }
        }
        out.push(n);
    }
    out
}

// ---------------------------------------------------------------- lists

struct Li {
    level: u32,
    ordered: bool,
    start: i64,
    inst: Inst,
    para: Value,
}

fn group_lists(items: Vec<Item>) -> Vec<Value> {
    let mut out = Vec::new();
    let mut pending: Vec<Li> = Vec::new();
    for it in items {
        match it {
            Item::ListItem { level, ordered, start, inst, para } => pending.push(Li { level, ordered, start, inst, para }),
            Item::Block(b) => {
                flush_list(&mut pending, &mut out);
                out.push(b);
            }
            Item::Section => {
                flush_list(&mut pending, &mut out);
                out.push(json!({"type": "__section"}));
            }
        }
    }
    flush_list(&mut pending, &mut out);
    out
}

fn flush_list(pending: &mut Vec<Li>, out: &mut Vec<Value>) {
    if pending.is_empty() {
        return;
    }
    let items = std::mem::take(pending);
    let mut i = 0;
    while i < items.len() {
        let level = items[i].level;
        out.push(build_list(&items, &mut i, level));
    }
}

/// Word continues numbering across instances of the same abstract list unless
/// the new instance restarts it. (Only numbered lists are split this way:
/// adjacent bullet lists look the same either way.)
fn starts_new_list(cur: &Inst, next: &Inst) -> bool {
    cur.id != next.id && (cur.abs != next.abs || next.restart)
}

fn build_list(items: &[Li], i: &mut usize, level: u32) -> Value {
    let ordered = items[*i].ordered;
    let start = items[*i].start;
    let inst = items[*i].inst.clone();
    let mut lis: Vec<Value> = Vec::new();
    while *i < items.len() {
        let it = &items[*i];
        if it.level < level {
            break;
        }
        if it.level > level {
            let nested = build_list(items, i, it.level);
            if lis.is_empty() {
                lis.push(json!({"type": "listItem", "content": [{"type": "paragraph"}]}));
            }
            lis.last_mut().unwrap()["content"].as_array_mut().unwrap().push(nested);
            continue;
        }
        if !lis.is_empty() && (it.ordered != ordered || (ordered && starts_new_list(&inst, &it.inst))) {
            break;
        }
        let mut para = it.para.clone();
        para["type"] = json!("paragraph");
        if let Some(a) = para.get_mut("attrs").and_then(|a| a.as_object_mut()) {
            a.remove("level");
            a.remove("indent");
        }
        lis.push(json!({"type": "listItem", "content": [para]}));
        *i += 1;
    }
    if ordered {
        json!({"type": "orderedList", "attrs": {"start": start}, "content": lis})
    } else {
        checklist(json!({"type": "bulletList", "content": lis}))
    }
}
