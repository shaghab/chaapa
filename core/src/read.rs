//! DOCX -> document model (ProseMirror/TipTap compatible JSON).

use base64::Engine;
use roxmltree::{Document, Node};
use serde_json::{json, Map, Value};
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
    rels: HashMap<String, (String, bool)>, // id -> (target, external)
    files: HashMap<String, Vec<u8>>,
    numbering: HashMap<String, HashMap<u32, ListLevel>>,
    theme_major: Option<String>,
    theme_minor: Option<String>,
}

/// Anything that ends up in a block list before list items are grouped.
enum Item {
    Block(Value),
    ListItem { level: u32, ordered: bool, start: i64, para: Value },
}

pub struct Imported {
    pub doc: Value,
    pub page: PageSetup,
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
    let part_name = main_path.rsplit('/').next().unwrap_or("document.xml");

    let mut ctx = Ctx {
        styles: HashMap::new(),
        default_para_style: None,
        default_ppr: ParaProps::default(),
        default_rpr: RunProps::default(),
        rels: HashMap::new(),
        files: HashMap::new(),
        numbering: HashMap::new(),
        theme_major: None,
        theme_minor: None,
    };

    if let Some(x) = text_of(&files, &format!("{dir}/theme/theme1.xml")) {
        if let Ok(d) = Document::parse(&x) {
            for n in d.descendants().filter(|n| n.is_element()) {
                if name(&n) == "majorFont" || name(&n) == "minorFont" {
                    let face = child(&n, "latin").and_then(|l| attr(&l, "typeface")).map(str::to_string);
                    if name(&n) == "majorFont" { ctx.theme_major = face } else { ctx.theme_minor = face }
                }
            }
        }
    }
    if let Some(x) = text_of(&files, &format!("{dir}/_rels/{part_name}.rels")) {
        if let Ok(d) = Document::parse(&x) {
            for r in d.root_element().children().filter(|n| n.is_element()) {
                if let (Some(id), Some(t)) = (attr(&r, "Id"), attr(&r, "Target")) {
                    let ext = attr(&r, "TargetMode") == Some("External");
                    let target = if ext {
                        t.to_string()
                    } else if let Some(abs) = t.strip_prefix('/') {
                        abs.to_string()
                    } else {
                        normalize(&format!("{dir}/{t}"))
                    };
                    ctx.rels.insert(id.to_string(), (target, ext));
                }
            }
        }
    }
    if let Some(x) = text_of(&files, &format!("{dir}/styles.xml")) {
        if let Ok(d) = Document::parse(&x) {
            ctx.load_styles(&d);
        }
    }
    if let Some(x) = text_of(&files, &format!("{dir}/numbering.xml")) {
        if let Ok(d) = Document::parse(&x) {
            ctx.load_numbering(&d);
        }
    }
    ctx.files = files;

    let d = Document::parse(&main_xml).map_err(|e| format!("Corrupt document.xml: {e}"))?;
    let body = d
        .root_element()
        .children()
        .find(|n| n.is_element() && name(n) == "body")
        .ok_or("document.xml has no body")?;

    let mut page = PageSetup::default();
    if let Some(sect) = child(&body, "sectPr") {
        read_section(&sect, &mut page);
    }

    let mut content = ctx.blocks(&body);
    if content.is_empty() {
        content.push(json!({"type": "paragraph"}));
    }
    Ok(Imported { doc: json!({"type": "doc", "content": content}), page })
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
            for o in n.children().filter(|c| c.is_element() && name(c) == "lvlOverride") {
                let ilvl = num(attr(&o, "ilvl")).unwrap_or(0.0) as u32;
                if let Some(s) = num(val(&o, "startOverride")) {
                    levels.entry(ilvl).or_insert(ListLevel { ordered: true, start: 1 }).start = s as i64;
                }
            }
            self.numbering.insert(id.to_string(), levels);
        }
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

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

// ---------------------------------------------------------------- blocks

impl Ctx {
    fn blocks(&self, parent: &Node) -> Vec<Value> {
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
                _ => {}
            }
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
        let mut st = InlineState::default();
        self.inlines(p, &base, None, look, &mut st);
        let content = merge_text(st.nodes);

        if ppr.page_break_before == Some(true) || st.break_before {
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
            (*lvl, l)
        });

        let only_break = content.is_empty() && (st.break_after || st.break_before);
        if !only_break {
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
            let node = Value::Object(node);
            match list {
                Some((level, l)) => out.push(Item::ListItem { level, ordered: l.ordered, start: l.start, para: node }),
                None => out.push(Item::Block(node)),
            }
        }
        if st.break_after {
            out.push(Item::Block(json!({"type": "pageBreak"})));
        }
    }

    fn inlines(&self, parent: &Node, base: &RunProps, link: Option<&str>, look: Look, st: &mut InlineState) {
        for n in parent.children().filter(|n| n.is_element()) {
            match name(&n) {
                "r" => self.run(&n, base, link, look, st),
                "hyperlink" => {
                    let href = attr(&n, "id")
                        .and_then(|id| self.rels.get(id))
                        .filter(|(_, ext)| *ext)
                        .map(|(t, _)| t.as_str());
                    self.inlines(&n, base, href.or(link), look, st);
                }
                "sdt" => {
                    if let Some(c) = child(&n, "sdtContent") {
                        self.inlines(&c, base, link, look, st)
                    }
                }
                "ins" | "smartTag" | "customXml" | "fldSimple" | "moveTo" | "dir" | "bdo" => self.inlines(&n, base, link, look, st),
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
        let marks = marks_for(&props, link, look);
        for c in r.children().filter(|n| n.is_element()) {
            match name(&c) {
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
                        if st.nodes.is_empty() { st.break_before = true } else { st.break_after = true }
                    }
                    _ => st.nodes.push(json!({"type": "hardBreak"})),
                },
                "cr" => st.nodes.push(json!({"type": "hardBreak"})),
                "drawing" | "pict" | "AlternateContent" | "object" => {
                    if let Some(img) = self.image(&c) {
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
        let (target, ext) = self.rels.get(rid)?;
        if *ext {
            return None;
        }
        let bytes = self.files.get(target)?;
        let lower = target.to_ascii_lowercase();
        let mime = match lower.rsplit('.').next()? {
            "png" => "image/png",
            "jpg" | "jpeg" | "jpe" => "image/jpeg",
            "gif" => "image/gif",
            "bmp" => "image/bmp",
            "svg" => "image/svg+xml",
            "webp" => "image/webp",
            _ => return None, // EMF/WMF/TIFF cannot be displayed in a web view
        };
        let src = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
        let mut attrs = Map::new();
        attrs.insert("src".into(), json!(src));
        if let Some((cx, cy)) = extent {
            attrs.insert("width".into(), json!((cx / 9525.0).round() as i64));
            attrs.insert("height".into(), json!((cy / 9525.0).round() as i64));
        }
        Some(json!({"type": "image", "attrs": attrs}))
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
            if let Some(before) = child(&tr, "trPr").and_then(|t| num(val(&t, "gridBefore"))) {
                col += before as usize;
            }
            for tc in tr.children().filter(|c| c.is_element() && name(c) == "tc") {
                let tcpr = child(&tc, "tcPr");
                let span = tcpr.as_ref().and_then(|p| num(val(p, "gridSpan"))).unwrap_or(1.0).max(1.0) as usize;
                let vmerge = tcpr.as_ref().and_then(|p| child(p, "vMerge")).map(|v| attr(&v, "val").unwrap_or("continue").to_string());
                if vmerge.as_deref() == Some("continue") {
                    if let Some(&(r, i)) = origin.get(&col) {
                        let cell: &mut Value = &mut rows[r][i];
                        let rs = cell["attrs"]["rowspan"].as_i64().unwrap_or(1);
                        cell["attrs"]["rowspan"] = json!(rs + 1);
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
                cells.push(json!({"type": "tableCell", "attrs": attrs, "content": content}));
                col += span;
            }
            rows.push(cells);
        }
        let rows: Vec<Value> = rows
            .into_iter()
            .filter(|r| !r.is_empty())
            .map(|cells| json!({"type": "tableRow", "content": cells}))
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
    break_before: bool,
    break_after: bool,
}

impl InlineState {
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
    para: Value,
}

fn group_lists(items: Vec<Item>) -> Vec<Value> {
    let mut out = Vec::new();
    let mut pending: Vec<Li> = Vec::new();
    for it in items {
        match it {
            Item::ListItem { level, ordered, start, para } => pending.push(Li { level, ordered, start, para }),
            Item::Block(b) => {
                flush_list(&mut pending, &mut out);
                out.push(b);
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

fn build_list(items: &[Li], i: &mut usize, level: u32) -> Value {
    let ordered = items[*i].ordered;
    let start = items[*i].start;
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
        if it.ordered != ordered && !lis.is_empty() {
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
        json!({"type": "bulletList", "content": lis})
    }
}
