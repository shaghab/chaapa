//! Markdown (GitHub flavour) to and from the editor's document model.
//!
//! Opening keeps the file's text and, for each top-level block, where it was
//! and a fingerprint of what it says. Saving a document nobody changed gives
//! back the file byte for byte. Otherwise each block that still says the same
//! is written as it was in the file (same markers, wrapping and spacing), and
//! only new or changed blocks are written afresh, in the file's own style.

use base64::Engine;
use comrak::nodes::{AstNode, ListDelimType, ListType, NodeValue, TableAlignment};
use comrak::{parse_document, Arena, Options};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

// ---------------------------------------------------------------- reading

fn options() -> Options<'static> {
    let mut o = Options::default();
    o.extension.strikethrough = true;
    o.extension.table = true;
    o.extension.autolink = true;
    o.extension.tasklist = true;
    o.extension.footnotes = true;
    o.extension.front_matter_delimiter = Some("---".into());
    o.parse.leave_footnote_definitions = true;
    o.parse.leave_link_reference_definitions = true;
    o
}

/// How the file writes things, for blocks written afresh.
#[derive(Clone)]
struct Style {
    bullet: char,
    delim: char,
    em: char,
    strong: String,
    fence: char,
    hr: String,
}

impl Default for Style {
    fn default() -> Self {
        Style { bullet: '-', delim: '.', em: '*', strong: "**".into(), fence: '`', hr: "---".into() }
    }
}

impl Style {
    fn to_json(&self) -> Value {
        json!({"bullet": self.bullet.to_string(), "delim": self.delim.to_string(), "em": self.em.to_string(), "strong": self.strong, "fence": self.fence.to_string(), "hr": self.hr})
    }
    fn from_json(v: &Value) -> Style {
        let d = Style::default();
        let ch = |k: &str, def: char| v[k].as_str().and_then(|s| s.chars().next()).unwrap_or(def);
        Style {
            bullet: ch("bullet", d.bullet),
            delim: ch("delim", d.delim),
            em: ch("em", d.em),
            strong: v["strong"].as_str().unwrap_or(&d.strong).to_string(),
            fence: ch("fence", d.fence),
            hr: v["hr"].as_str().unwrap_or(&d.hr).to_string(),
        }
    }
}

struct Reader<'s> {
    src: &'s str,
    line_starts: Vec<usize>,
    base: Option<&'s Path>,
    notes: HashMap<String, Vec<Value>>,
    style: Style,
    seen: HashSet<&'static str>,
}

impl<'s> Reader<'s> {
    fn offset(&self, line: usize, col: usize) -> usize {
        let start = self.line_starts.get(line.saturating_sub(1)).copied().unwrap_or(self.src.len());
        (start + col.saturating_sub(1)).min(self.src.len())
    }

    /// The bytes a block covers in the file.
    fn span<'a>(&self, n: &'a AstNode<'a>) -> (usize, usize) {
        let sp = n.data().sourcepos;
        let start = self.offset(sp.start.line, sp.start.column);
        let mut end = if sp.end.column == 0 { self.offset(sp.end.line, 1) } else { self.offset(sp.end.line, sp.end.column) + 1 };
        end = end.min(self.src.len());
        // Never a line ending: what lies between blocks belongs to the gap.
        while end > start && matches!(self.src.as_bytes()[end - 1], b'\n' | b'\r') {
            end -= 1;
        }
        (start, end.max(start))
    }

    fn text_of<'a>(&self, n: &'a AstNode<'a>) -> String {
        let (s, e) = self.span(n);
        self.src[s..e].to_string()
    }

    /// Notes the file's own way of writing a construct, the first time it is met.
    fn learn<'a>(&mut self, n: &'a AstNode<'a>) {
        let (s, _) = self.span(n);
        let at = |i: usize| self.src.as_bytes().get(i).copied().map(char::from);
        match &n.data().value {
            NodeValue::List(l) if l.list_type == ListType::Bullet && self.seen.insert("bullet") => self.style.bullet = char::from(l.bullet_char),
            NodeValue::List(l) if l.list_type == ListType::Ordered && self.seen.insert("delim") => {
                self.style.delim = if l.delimiter == ListDelimType::Paren { ')' } else { '.' }
            }
            NodeValue::Emph(_) if self.seen.insert("em") => {
                if let Some(c @ ('*' | '_')) = at(s) {
                    self.style.em = c;
                }
            }
            NodeValue::Strong(_) if self.seen.insert("strong") => {
                if let Some(c @ ('*' | '_')) = at(s) {
                    self.style.strong = format!("{c}{c}");
                }
            }
            NodeValue::CodeBlock(c) if c.fenced && self.seen.insert("fence") => self.style.fence = char::from(c.fence_char),
            NodeValue::ThematicBreak(_) if self.seen.insert("hr") => {
                let t = self.text_of(n);
                let t = t.trim();
                if !t.is_empty() {
                    self.style.hr = t.to_string();
                }
            }
            _ => {}
        }
    }

    fn blocks<'a>(&mut self, parent: &'a AstNode<'a>) -> Vec<Value> {
        parent.children().flat_map(|c| self.block(c)).collect()
    }

    fn block<'a>(&mut self, n: &'a AstNode<'a>) -> Vec<Value> {
        self.learn(n);
        let value = n.data().value.clone();
        match value {
            NodeValue::Paragraph => vec![json!({"type": "paragraph", "content": self.inlines(n)}).clean()],
            NodeValue::Heading(h) => vec![json!({"type": "heading", "attrs": {"level": h.level.clamp(1, 6)}, "content": self.inlines(n)}).clean()],
            NodeValue::BlockQuote => {
                let mut kids = self.blocks(n);
                if kids.is_empty() {
                    kids.push(json!({"type": "paragraph"}));
                }
                vec![json!({"type": "blockquote", "content": kids})]
            }
            NodeValue::List(l) => {
                let task = n.children().all(|c| matches!(c.data().value, NodeValue::TaskItem(_)));
                let items: Vec<Value> = n.children().map(|c| self.item(c, task, !l.tight)).collect();
                vec![match (task, l.list_type) {
                    (true, _) => json!({"type": "taskList", "content": items}),
                    (false, ListType::Ordered) => json!({"type": "orderedList", "attrs": {"start": l.start}, "content": items}),
                    (false, ListType::Bullet) => json!({"type": "bulletList", "content": items}),
                }]
            }
            NodeValue::CodeBlock(c) => {
                let text = c.literal.strip_suffix('\n').unwrap_or(&c.literal).to_string();
                let lang = c.info.split_whitespace().next().map(str::to_string);
                let mut node = json!({"type": "codeBlock", "attrs": {"language": lang}});
                if !text.is_empty() {
                    node["content"] = json!([{"type": "text", "text": text}]);
                }
                vec![node]
            }
            NodeValue::HtmlBlock(h) => vec![json!({"type": "htmlBlock", "attrs": {"html": h.literal.trim_end_matches(['\n', '\r'])}})],
            NodeValue::ThematicBreak(_) => vec![json!({"type": "horizontalRule"})],
            NodeValue::Table(t) => vec![self.table(n, &t.alignments)],
            // Kept in the file's text; the editor doesn't show them.
            NodeValue::FrontMatter(_) | NodeValue::LinkReferenceDefinition(_) | NodeValue::FootnoteDefinition(_) => vec![],
            // Anything else is kept as it was written.
            _ => vec![json!({"type": "htmlBlock", "attrs": {"html": self.text_of(n)}})],
        }
    }

    fn item<'a>(&mut self, n: &'a AstNode<'a>, task: bool, loose: bool) -> Value {
        let checked = match &n.data().value {
            NodeValue::TaskItem(t) => Some(t.symbol.is_some()),
            _ => None,
        };
        let mut kids = self.blocks(n);
        // A list item starts with a paragraph.
        if kids.first().is_none_or(|k| k["type"] != "paragraph") {
            kids.insert(0, json!({"type": "paragraph"}));
        }
        // An item of a list that also has plain ones keeps its box as text.
        if let (Some(c), false) = (checked, task) {
            let bx = json!({"type": "text", "text": if c { "[x] " } else { "[ ] " }});
            match kids[0]["content"].as_array_mut() {
                Some(inl) => inl.insert(0, bx),
                None => kids[0]["content"] = json!([bx]),
            }
        }
        // A loose list has room between its items, as it is shown on GitHub.
        if loose {
            for k in kids.iter_mut().filter(|k| k["type"] == "paragraph") {
                k["attrs"] = json!({"spaceAfter": 8});
            }
        }
        if task {
            json!({"type": "taskItem", "attrs": {"checked": checked == Some(true)}, "content": kids})
        } else {
            json!({"type": "listItem", "content": kids})
        }
    }

    fn table<'a>(&mut self, n: &'a AstNode<'a>, aligns: &[TableAlignment]) -> Value {
        let rows: Vec<Value> = n
            .children()
            .enumerate()
            .map(|(r, row)| {
                let cells: Vec<Value> = row
                    .children()
                    .enumerate()
                    .map(|(c, cell)| {
                        let mut p = json!({"type": "paragraph", "content": self.inlines(cell)}).clean();
                        let align = match aligns.get(c) {
                            Some(TableAlignment::Center) => Some("center"),
                            Some(TableAlignment::Right) => Some("right"),
                            Some(TableAlignment::Left) => Some("left"),
                            _ => None,
                        };
                        if let Some(a) = align {
                            p["attrs"] = json!({"textAlign": a});
                        }
                        json!({"type": if r == 0 { "tableHeader" } else { "tableCell" }, "content": [p]})
                    })
                    .collect();
                json!({"type": "tableRow", "content": cells})
            })
            .collect();
        json!({"type": "table", "content": rows})
    }

    fn inlines<'a>(&mut self, n: &'a AstNode<'a>) -> Vec<Value> {
        let mut out = Vec::new();
        let mut marks: Vec<Value> = Vec::new();
        self.inline_children(n, &mut marks, &mut out);
        merge(out)
    }

    fn inline_children<'a>(&mut self, n: &'a AstNode<'a>, marks: &mut Vec<Value>, out: &mut Vec<Value>) {
        for c in n.children() {
            self.inline(c, marks, out);
        }
    }

    fn inline<'a>(&mut self, n: &'a AstNode<'a>, marks: &mut Vec<Value>, out: &mut Vec<Value>) {
        self.learn(n);
        let value = n.data().value.clone();
        let with = |m: Value, this: &mut Self, marks: &mut Vec<Value>, out: &mut Vec<Value>| {
            marks.push(m);
            this.inline_children(n, marks, out);
            marks.pop();
        };
        match value {
            NodeValue::Text(t) => push_text(out, &t, marks),
            NodeValue::SoftBreak => push_text(out, " ", marks),
            NodeValue::LineBreak => out.push(json!({"type": "hardBreak"})),
            NodeValue::Code(c) => {
                let mut m = marks.clone();
                m.push(json!({"type": "code"}));
                push_text(out, &c.literal, &m)
            }
            NodeValue::Emph(_) => with(json!({"type": "italic"}), self, marks, out),
            NodeValue::Strong(_) => with(json!({"type": "bold"}), self, marks, out),
            NodeValue::Strikethrough(_) => with(json!({"type": "strike"}), self, marks, out),
            NodeValue::Link(l) => with(json!({"type": "link", "attrs": {"href": l.url, "title": nonempty(&l.title)}}), self, marks, out),
            NodeValue::Image(l) => {
                let mut alt = String::new();
                collect_text(n, &mut alt);
                let src = load_image(&l.url, self.base).unwrap_or_else(|| l.url.clone());
                let mut img = json!({"type": "image", "attrs": {"src": src, "alt": nonempty(&alt), "title": nonempty(&l.title), "file": l.url}});
                let keep: Vec<Value> = marks.iter().filter(|m| m["type"] == "link").cloned().collect();
                if !keep.is_empty() {
                    img["marks"] = json!(keep);
                }
                out.push(img)
            }
            NodeValue::FootnoteReference(f) => {
                let content = self.notes.get(&f.name).cloned().filter(|c| !c.is_empty()).unwrap_or_else(|| vec![json!({"type": "paragraph"})]);
                out.push(json!({"type": "footnote", "attrs": {"kind": "footnote", "content": content, "label": f.name}}))
            }
            NodeValue::HtmlInline(h) => self.html_inline(&h, marks, out),
            _ => {
                let t = self.text_of(n);
                push_text(out, &t, &[json!({"type": "rawHtml"})])
            }
        }
    }

    /// `<u>`, `<sub>`, `<sup>`, `<em>`, `<strong>` and `<br>` become formatting; other HTML stays as written.
    fn html_inline(&mut self, h: &str, marks: &mut Vec<Value>, out: &mut Vec<Value>) {
        let tag = h.trim().to_ascii_lowercase();
        let kind = |t: &str| match t {
            "u" | "ins" => Some("underline"),
            "em" | "i" => Some("italic"),
            "strong" | "b" => Some("bold"),
            "sub" => Some("subscript"),
            "sup" => Some("superscript"),
            _ => None,
        };
        if matches!(tag.as_str(), "<br>" | "<br/>" | "<br />") {
            return out.push(json!({"type": "hardBreak"}));
        }
        if let Some(name) = tag.strip_prefix("</").and_then(|t| t.strip_suffix('>')) {
            if let Some(k) = kind(name.trim()) {
                if let Some(i) = marks.iter().rposition(|m| m["type"] == k) {
                    marks.remove(i);
                    return;
                }
            }
        } else if let Some(name) = tag.strip_prefix('<').and_then(|t| t.strip_suffix('>')) {
            if let Some(k) = kind(name.trim()) {
                marks.push(json!({"type": k}));
                return;
            }
        }
        let mut m = marks.clone();
        m.push(json!({"type": "rawHtml"}));
        push_text(out, h, &m)
    }
}

trait Clean {
    fn clean(self) -> Self;
}
impl Clean for Value {
    /// An empty paragraph or heading has no content array at all, as the editor wants.
    fn clean(mut self) -> Self {
        if self["content"].as_array().is_some_and(Vec::is_empty) {
            self.as_object_mut().unwrap().remove("content");
        }
        self
    }
}

fn nonempty(s: &str) -> Value {
    if s.is_empty() {
        Value::Null
    } else {
        json!(s)
    }
}

fn collect_text<'a>(n: &'a AstNode<'a>, out: &mut String) {
    for c in n.children() {
        match &c.data().value {
            NodeValue::Text(t) => out.push_str(t),
            NodeValue::Code(c) => out.push_str(&c.literal),
            NodeValue::SoftBreak | NodeValue::LineBreak => out.push(' '),
            _ => {}
        }
        collect_text(c, out);
    }
}

fn push_text(out: &mut Vec<Value>, t: &str, marks: &[Value]) {
    if t.is_empty() {
        return;
    }
    let mut node = json!({"type": "text", "text": t});
    if !marks.is_empty() {
        node["marks"] = json!(marks);
    }
    out.push(node);
}

/// Joins neighbouring text with the same formatting, as the editor does.
fn merge(nodes: Vec<Value>) -> Vec<Value> {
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

fn mime_of(ext: &str) -> Option<&'static str> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => return None,
    })
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A picture next to the file (or anywhere on disk), as a data URL the editor can show.
fn load_image(url: &str, base: Option<&Path>) -> Option<String> {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("data:") {
        return None;
    }
    let path = percent_decode(url.split(['?', '#']).next().unwrap_or(url));
    let path = path.strip_prefix("file:///").map(str::to_string).unwrap_or(path);
    let p = Path::new(&path);
    let full = if p.is_absolute() { p.to_path_buf() } else { base?.join(p) };
    let mime = mime_of(full.extension()?.to_str()?)?;
    let bytes = std::fs::read(&full).ok()?;
    Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// Reads Markdown. Pictures with a relative path are looked for in `base`.
pub fn read_md(text: &str, base: Option<&Path>) -> Value {
    let bom = text.starts_with('\u{feff}');
    let src = text.strip_prefix('\u{feff}').unwrap_or(text);
    let crlf = src.contains("\r\n");
    let arena = Arena::new();
    let opts = options();
    let root = parse_document(&arena, src, &opts);
    let mut line_starts = vec![0];
    line_starts.extend(src.match_indices('\n').map(|(i, _)| i + 1));
    let mut r = Reader { src, line_starts, base, notes: HashMap::new(), style: Style::default(), seen: HashSet::new() };

    // Notes first: the text that refers to one holds its content.
    let defs: Vec<_> = root.descendants().filter(|n| matches!(n.data().value, NodeValue::FootnoteDefinition(_))).collect();
    for d in &defs {
        if let NodeValue::FootnoteDefinition(f) = d.data().value.clone() {
            let content = r.blocks(d);
            r.notes.insert(f.name.clone(), content);
        }
    }

    let mut content = Vec::new();
    let mut spans = Vec::new();
    for n in root.children() {
        let (start, end) = r.span(n);
        let kind = match &n.data().value {
            NodeValue::FrontMatter(_) => continue,
            NodeValue::LinkReferenceDefinition(_) => "link",
            NodeValue::FootnoteDefinition(_) => "note",
            _ => "block",
        };
        let label = match &n.data().value {
            NodeValue::FootnoteDefinition(f) => Some(f.name.clone()),
            _ => None,
        };
        let made = r.block(n);
        spans.push((start, end, kind, label, made.clone()));
        content.extend(made);
    }
    if content.is_empty() {
        content.push(json!({"type": "paragraph"}));
    }
    let doc = json!({"type": "doc", "content": content});

    // Fingerprints, by the same writer that saves: a block that comes back the same is kept as written.
    let w = Writer::new(&r.style, &doc);
    // Notes the text refers to; a definition nothing refers to is kept as it is.
    let mut refs = Vec::new();
    collect_notes(&doc, &mut refs);
    let referred: HashSet<&str> = refs.iter().filter_map(|n| n["attrs"]["label"].as_str()).collect();
    let blocks: Vec<Value> = spans
        .iter()
        .map(|(s, e, kind, label, made)| {
            let fp = match *kind {
                "block" => hash(&made.iter().map(|b| w.block(b)).collect::<Vec<_>>().join("\n\n")),
                "note" => hash(&w.note_body(label.as_deref().and_then(|l| r.notes.get(l)).map(Vec::as_slice).unwrap_or(&[]))),
                _ => String::new(),
            };
            let unreferred = *kind == "note" && !label.as_deref().is_some_and(|l| referred.contains(l));
            json!({"start": s, "end": e, "kind": kind, "label": label, "fp": fp, "n": made.len(), "unreferred": unreferred})
        })
        .collect();
    let md = json!({
        "source": src,
        "bom": bom,
        "crlf": crlf,
        "style": r.style.to_json(),
        "blocks": blocks,
        "fp": hash(&w.document(&doc)),
        // The folder its pictures' paths start from: saved elsewhere, they go with it.
        "base": base.map(|b| b.to_string_lossy().into_owned()),
    });
    json!({"doc": doc, "md": md})
}

// ---------------------------------------------------------------- writing

fn hash(s: &str) -> String {
    // FNV-1a: the same on every run, unlike std's hasher.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn arr(v: &Value) -> &[Value] {
    v["content"].as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// Blocks as they are written: columns and text boxes give up their content; breaks have no Markdown.
fn flat(blocks: &[Value]) -> Vec<&Value> {
    let mut out = Vec::new();
    for b in blocks {
        match b["type"].as_str() {
            Some("columns" | "textBox") => out.extend(flat(arr(b))),
            Some("pageBreak" | "sectionBreak") => {}
            _ => out.push(b),
        }
    }
    out
}

struct Writer {
    style: Style,
    /// Note labels in the order the notes are referred to: the file's own, or new numbers.
    labels: HashMap<usize, String>,
}

impl Writer {
    fn new(style: &Style, doc: &Value) -> Writer {
        Writer::keeping(style, doc, &HashSet::new())
    }

    /// A writer whose new notes also skip the labels in `taken` (definitions in the file that
    /// the text doesn't refer to, which are kept).
    fn keeping(style: &Style, doc: &Value, taken: &HashSet<String>) -> Writer {
        let mut notes = Vec::new();
        collect_notes(doc, &mut notes);
        let mut used: HashSet<String> = notes.iter().filter_map(|n| n["attrs"]["label"].as_str().map(str::to_string)).collect();
        used.extend(taken.iter().cloned());
        let mut next = 1;
        let mut labels = HashMap::new();
        let mut given = HashSet::new();
        // Notes from the file keep their labels; new ones take the next free number.
        for n in notes.into_iter().filter(|n| n["attrs"]["label"].as_str().is_none_or(str::is_empty)) {
            while used.contains(&next.to_string()) || given.contains(&next.to_string()) {
                next += 1;
            }
            given.insert(next.to_string());
            labels.insert(n as *const Value as usize, next.to_string());
        }
        Writer { style: style.clone(), labels }
    }

    /// The same writer with the other bullet and number style, for a list that follows
    /// another one (written alike, the two would be read as one list).
    fn alt(&self) -> Writer {
        let mut style = self.style.clone();
        style.bullet = if style.bullet == '-' { '*' } else { '-' };
        style.delim = if style.delim == '.' { ')' } else { '.' };
        Writer { style, labels: self.labels.clone() }
    }

    fn label(&self, note: &Value) -> String {
        match note["attrs"]["label"].as_str().filter(|l| !l.is_empty()) {
            Some(l) => l.to_string(),
            None => self.labels.get(&(note as *const Value as usize)).cloned().unwrap_or_else(|| "1".into()),
        }
    }

    /// The whole document written afresh: its fingerprint says whether anything changed.
    fn document(&self, doc: &Value) -> String {
        let mut parts: Vec<String> = flat(arr(doc)).into_iter().map(|b| self.block(b)).filter(|s| !s.is_empty()).collect();
        let mut notes = Vec::new();
        collect_notes(doc, &mut notes);
        for n in notes {
            parts.push(format!("[^{}]: {}", self.label(n), self.note_body(arr(&n["attrs"]))));
        }
        parts.join("\n\n")
    }

    fn note_body(&self, blocks: &[Value]) -> String {
        let text = flat(blocks).into_iter().map(|b| self.block(b)).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
        indent_rest(&text, "    ")
    }

    fn blocks_joined(&self, blocks: &[Value], sep: &str) -> String {
        flat(blocks).into_iter().map(|b| self.block(b)).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(sep)
    }

    fn block(&self, b: &Value) -> String {
        match b["type"].as_str().unwrap_or("") {
            "paragraph" => self.para_text(arr(b)),
            "heading" => {
                let lvl = b["attrs"]["level"].as_u64().unwrap_or(1).clamp(1, 6) as usize;
                let t = self.inlines(arr(b), false).replace('\n', " ");
                let t = t.trim_end();
                // A run of # at the end, after a space (or as the whole text), would be read as the
                // heading's closing sequence: escape its first one.
                let body = t.trim_end_matches('#');
                let t = if body.len() < t.len() && (body.is_empty() || body.ends_with([' ', '\t'])) {
                    format!("{body}\\{}", &t[body.len()..])
                } else {
                    t.to_string()
                };
                format!("{} {}", "#".repeat(lvl), t).trim_end().to_string()
            }
            "blockquote" => {
                let inner = self.blocks_joined(arr(b), "\n\n");
                inner.lines().map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") }).collect::<Vec<_>>().join("\n")
            }
            "bulletList" | "orderedList" | "taskList" => self.list(b),
            "codeBlock" => {
                let text: String = arr(b).iter().filter_map(|t| t["text"].as_str()).collect();
                let f = self.style.fence;
                let longest = longest_run(&text, f);
                let fence = f.to_string().repeat(longest.max(2) + 1);
                let lang = b["attrs"]["language"].as_str().unwrap_or("");
                format!("{fence}{lang}\n{text}{}{fence}", if text.is_empty() { "" } else { "\n" })
            }
            "htmlBlock" => b["attrs"]["html"].as_str().unwrap_or("").to_string(),
            "horizontalRule" => self.style.hr.clone(),
            "table" => self.table(b),
            "image" => self.inlines(std::slice::from_ref(b), false),
            _ => self.blocks_joined(arr(b), "\n\n"),
        }
    }

    fn para_text(&self, inl: &[Value]) -> String {
        let t = self.inlines(inl, false);
        // A line that would start a heading, quote, list or rule is text: escape its first character.
        t.split('\n').map(escape_line_start).collect::<Vec<_>>().join("\n")
    }

    fn list(&self, b: &Value) -> String {
        let ty = b["type"].as_str().unwrap_or("");
        let items = arr(b);
        let loose = items.iter().any(|li| {
            let kids = arr(li);
            kids.windows(2).any(|w| w[0]["type"] == "paragraph" && w[1]["type"] == "paragraph")
                || kids.iter().any(|k| k["type"] == "paragraph" && k["attrs"]["spaceAfter"].as_f64().is_some_and(|v| v > 0.0))
        });
        let start = b["attrs"]["start"].as_i64().unwrap_or(1);
        let mut out = Vec::new();
        for (i, li) in items.iter().enumerate() {
            let marker = match ty {
                "orderedList" => format!("{}{}", start + i as i64, self.style.delim),
                _ => self.style.bullet.to_string(),
            };
            let bx = if ty == "taskList" { if li["attrs"]["checked"] == true { "[x] " } else { "[ ] " } } else { "" };
            let body = self.item_body(arr(li), loose);
            let pad = " ".repeat(marker.len() + 1);
            out.push(format!("{marker} {bx}{}", indent_rest(&body, &pad)).trim_end().to_string());
        }
        out.join(if loose { "\n\n" } else { "\n" })
    }

    /// The blocks of a list item. In a tight list they follow each other line by line,
    /// except a block that can't break into a paragraph, which needs a blank line.
    fn item_body(&self, blocks: &[Value], loose: bool) -> String {
        let mut out = String::new();
        let mut prev: Option<&Value> = None;
        for b in flat(blocks) {
            let t = self.block(b);
            if t.is_empty() {
                continue;
            }
            if let Some(p) = prev {
                let interrupts = match b["type"].as_str().unwrap_or("") {
                    "bulletList" | "taskList" | "codeBlock" | "blockquote" | "heading" | "horizontalRule" => true,
                    "orderedList" => b["attrs"]["start"].as_i64().unwrap_or(1) == 1,
                    _ => false,
                };
                // Anything else after a line of text would join it, or end the list item.
                out.push_str(if !loose && p["type"] == "paragraph" && interrupts { "\n" } else { "\n\n" });
            }
            out.push_str(&t);
            prev = Some(b);
        }
        out
    }

    /// The lines of a table cell. A cell holds one line of text in Markdown, so lists, quotes and
    /// code in it become lines of their own; a list item keeps its bullet, number or box as text,
    /// before its first line (`prefix`).
    fn cell_lines(&self, blocks: &[Value], prefix: &str, out: &mut Vec<String>) {
        let n = out.len();
        let blocks = flat(blocks);
        let only = blocks.len() == 1;
        for b in blocks {
            match b["type"].as_str().unwrap_or("") {
                "bulletList" | "orderedList" | "taskList" => {
                    let start = b["attrs"]["start"].as_u64().unwrap_or(1);
                    for (k, item) in arr(b).iter().enumerate() {
                        let mark = match b["type"].as_str() {
                            Some("orderedList") => format!("{}. ", start + k as u64),
                            Some("taskList") if item["attrs"]["checked"] == true => "☒ ".to_string(),
                            Some("taskList") => "☐ ".to_string(),
                            _ => "• ".to_string(),
                        };
                        self.cell_lines(arr(item), &mark, out);
                    }
                }
                "blockquote" => self.cell_lines(arr(b), "", out),
                "codeBlock" => {
                    let text: String = arr(b).iter().filter_map(|t| t["text"].as_str()).collect();
                    out.extend(text.lines().map(|l| code_span(l).replace('|', "\\|")));
                }
                "horizontalRule" | "htmlBlock" => {}
                _ => {
                    let t = self.inlines(arr(b), true);
                    // An empty paragraph is a cell's only line, or nothing.
                    if !t.is_empty() || only {
                        out.push(t);
                    }
                }
            }
        }
        if !prefix.is_empty() {
            if out.len() > n {
                out[n] = format!("{prefix}{}", out[n]);
            } else {
                out.push(prefix.trim_end().to_string());
            }
        }
    }

    fn table(&self, b: &Value) -> String {
        let rows: Vec<Vec<(String, Option<String>)>> = arr(b)
            .iter()
            .map(|row| {
                let mut cells = Vec::new();
                for cell in arr(row) {
                    let paras = arr(cell);
                    let mut lines = Vec::new();
                    self.cell_lines(paras, "", &mut lines);
                    let text = lines.join("<br>");
                    let align = paras.first().and_then(|p| p["attrs"]["textAlign"].as_str()).map(str::to_string);
                    cells.push((text, align));
                    for _ in 1..cell["attrs"]["colspan"].as_u64().unwrap_or(1) {
                        cells.push((String::new(), None));
                    }
                }
                cells
            })
            .collect();
        let cols = rows.iter().map(Vec::len).max().unwrap_or(0).max(1);
        let line = |cells: Vec<String>| format!("| {} |", cells.join(" | "));
        let mut out = Vec::new();
        let head = rows.first().cloned().unwrap_or_default();
        out.push(line((0..cols).map(|c| head.get(c).map(|x| x.0.clone()).unwrap_or_default()).collect()));
        out.push(line(
            (0..cols)
                .map(|c| match head.get(c).and_then(|x| x.1.as_deref()) {
                    Some("center") => ":---:".to_string(),
                    Some("right") => "---:".to_string(),
                    Some("left") => ":---".to_string(),
                    _ => "---".to_string(),
                })
                .collect(),
        ));
        for r in rows.iter().skip(1) {
            out.push(line((0..cols).map(|c| r.get(c).map(|x| x.0.clone()).unwrap_or_default()).collect()));
        }
        out.join("\n")
    }

    /// Inline content: the marks open and close around runs of text, outside spaces.
    fn inlines(&self, nodes: &[Value], in_table: bool) -> String {
        // Emphasis delimiters only work where CommonMark's flanking rules let them open and close
        // (`foo_bar_` and `Hello**!**world` are plain text). Where the file's `_` can't, `*` is
        // used; where `*` can't either, the tags <em> and <strong>.
        if self.style.em != HTML && !emphasis_reads_back(nodes, self.style.em, self.style.strong.starts_with('_')) {
            let mut style = self.style.clone();
            if (style.em == '_' || style.strong.starts_with('_')) && emphasis_reads_back(nodes, '*', false) {
                style.em = '*';
                style.strong = "**".into();
            } else {
                style.em = HTML;
                style.strong = HTML.to_string();
            }
            return Writer { style, labels: self.labels.clone() }.inlines(nodes, in_table);
        }
        // Text that is deleted (tracked) is left out, as if the change were accepted.
        let nodes: Vec<&Value> = nodes.iter().filter(|n| !has(n, "deletion") && n["type"] != "field").collect();
        let mut out = String::new();
        let mut open: Vec<&'static str> = Vec::new();
        // What the next node wants open: a link, a break or a note closes everything first.
        let next_want = |i: usize| match nodes.get(i + 1) {
            Some(n) if link_of(n).is_none() && matches!(n["type"].as_str(), Some("text" | "image")) => wanted(n),
            _ => Vec::new(),
        };
        let mut i = 0;
        while i < nodes.len() {
            let n = nodes[i];
            // A link spans its neighbours with the same address.
            if let Some(href) = link_of(n) {
                let mut j = i;
                while j < nodes.len() && link_of(nodes[j]) == Some(href) {
                    j += 1;
                }
                self.close_to(&mut out, &mut open, 0);
                let group: Vec<Value> = nodes[i..j].iter().map(|n| strip_link(n)).collect();
                let text = self.inlines(&group, in_table);
                let title = n["marks"].as_array().and_then(|ms| ms.iter().find(|m| m["type"] == "link")).and_then(|m| m["attrs"]["title"].as_str());
                let plain: String = group.iter().filter_map(|g| g["text"].as_str()).collect();
                let bare = group.iter().all(|g| g["type"] == "text" && g.get("marks").is_none());
                // Autolinks decode entities and take no escapes: an address with either is written as a link.
                let hc: Vec<char> = href.chars().collect();
                let as_is = !href.contains('\\') && !(0..hc.len()).any(|k| hc[k] == '&' && entity_at(&hc[k..]));
                let auto = title.is_none() && bare && as_is && plain == href && (href.starts_with("http://") || href.starts_with("https://"));
                if auto && bare_url_ends_here(href, out.chars().last(), nodes.get(j).copied()) {
                    // Written bare only where it reads back with the same address.
                    out.push_str(&pipes(href.to_string(), in_table));
                } else if auto && !href.contains([' ', '<', '>']) && !href.chars().any(char::is_control) {
                    out.push_str(&pipes(format!("<{href}>"), in_table));
                } else {
                    let dest = format!("({}{})", url(href), title.map(|t| format!(" \"{}\"", literal(t, "\\\""))).unwrap_or_default());
                    out.push_str(&format!("[{text}]{}", pipes(dest, in_table)));
                }
                i = j;
                continue;
            }
            let want = wanted(n);
            match n["type"].as_str().unwrap_or("") {
                "text" => {
                    let t = n["text"].as_str().unwrap_or("");
                    if has(n, "rawHtml") || has(n, "code") {
                        self.close_for(&mut out, &mut open, &want);
                        self.open_rest(&mut out, &mut open, &want);
                        let raw = if has(n, "code") { code_span(t) } else { t.to_string() };
                        out.push_str(&pipes(raw, in_table));
                    } else {
                        // Spaces go outside the marks: "** bold**" isn't bold.
                        let lead = t.len() - t.trim_start().len();
                        let trail = t.trim_end().len().max(lead);
                        let (a, mid, z) = (&t[..lead], &t[lead..trail], &t[trail..]);
                        self.close_for(&mut out, &mut open, &want);
                        out.push_str(&escape(a, in_table));
                        if !mid.is_empty() {
                            self.open_rest(&mut out, &mut open, &want);
                            out.push_str(&escape(mid, in_table));
                            if !z.is_empty() {
                                let nw = next_want(i);
                                self.close_for(&mut out, &mut open, &nw);
                                out.push_str(&escape(z, in_table));
                            }
                        }
                    }
                }
                "hardBreak" => {
                    self.close_to(&mut out, &mut open, 0);
                    out.push_str(if in_table { "<br>" } else { "\\\n" });
                }
                "image" => {
                    self.close_for(&mut out, &mut open, &want);
                    self.open_rest(&mut out, &mut open, &want);
                    let a = &n["attrs"];
                    let src = a["file"].as_str().filter(|s| !s.is_empty()).or(a["src"].as_str()).unwrap_or("");
                    let alt = literal(&a["alt"].as_str().unwrap_or("").replace(['\n', '\r'], " "), "\\[]*_`<>~!");
                    let title = a["title"].as_str().map(|t| format!(" \"{}\"", literal(t, "\\\""))).unwrap_or_default();
                    out.push_str(&pipes(format!("![{alt}]({}{title})", url(src)), in_table));
                }
                "footnote" => {
                    self.close_to(&mut out, &mut open, 0);
                    out.push_str(&format!("[^{}]", self.label(n)));
                }
                _ => {}
            }
            i += 1;
        }
        self.close_to(&mut out, &mut open, 0);
        out
    }

    /// Closes the open marks the next text doesn't want.
    fn close_for(&self, out: &mut String, open: &mut Vec<&'static str>, want: &[&'static str]) {
        let keep = common(open, want);
        self.close_to(out, open, keep)
    }

    fn open_rest(&self, out: &mut String, open: &mut Vec<&'static str>, want: &[&'static str]) {
        for m in want.iter().skip(open.len()) {
            out.push_str(&self.delim(m, true));
            open.push(m);
        }
    }

    fn delim(&self, m: &str, opening: bool) -> String {
        match m {
            "bold" if self.style.em == HTML => if opening { "<strong>" } else { "</strong>" }.into(),
            "italic" if self.style.em == HTML => if opening { "<em>" } else { "</em>" }.into(),
            "bold" => self.style.strong.clone(),
            "italic" => self.style.em.to_string(),
            "strike" => "~~".into(),
            "underline" => if opening { "<u>" } else { "</u>" }.into(),
            "subscript" => if opening { "<sub>" } else { "</sub>" }.into(),
            "superscript" => if opening { "<sup>" } else { "</sup>" }.into(),
            _ => String::new(),
        }
    }

    /// Closes open marks until only the first `keep` are left.
    fn close_to(&self, out: &mut String, open: &mut Vec<&'static str>, keep: usize) {
        while open.len() > keep {
            let m = open.pop().unwrap();
            out.push_str(&self.delim(m, false));
        }
    }
}

/// Marks written around text, in a fixed order (outermost first).
const ORDER: [&str; 6] = ["bold", "italic", "strike", "underline", "subscript", "superscript"];

fn wanted(n: &Value) -> Vec<&'static str> {
    ORDER.iter().copied().filter(|m| has(n, m)).collect()
}

/// How many of the open marks are also wanted, counting from the outermost.
fn common(open: &[&'static str], want: &[&'static str]) -> usize {
    open.iter().zip(want).take_while(|(a, b)| a == b).count()
}

fn has(n: &Value, ty: &str) -> bool {
    n["marks"].as_array().is_some_and(|ms| ms.iter().any(|m| m["type"] == ty))
}

fn link_of(n: &Value) -> Option<&str> {
    n["marks"].as_array()?.iter().find(|m| m["type"] == "link")?["attrs"]["href"].as_str()
}

fn strip_link(n: &Value) -> Value {
    let mut n = n.clone();
    if let Some(ms) = n["marks"].as_array_mut() {
        ms.retain(|m| m["type"] != "link");
        if ms.is_empty() {
            n.as_object_mut().unwrap().remove("marks");
        }
    }
    n
}

fn collect_notes<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
    if v["type"] == "footnote" {
        out.push(v);
        return;
    }
    for c in arr(v) {
        collect_notes(c, out);
    }
}

/// Whether a web address written bare (a GFM autolink) is read back as exactly that address:
/// it must start after a space, the line's start or `*_~(`, not end with what autolinks leave
/// out (`?!.,:*_~` or `)`), and be followed by a space, the end, or closing punctuation and then
/// one of those.
fn bare_url_ends_here(href: &str, before: Option<char>, next: Option<&Value>) -> bool {
    let starts = before.is_none_or(|c| c.is_whitespace() || "*_~(".contains(c));
    let ends_clean = !href.ends_with(['?', '!', '.', ',', ':', '*', '_', '~', ')', ';', '\'', '"']);
    let plain = href.chars().all(|c| c.is_ascii_graphic() && !"<>*_~`[]\\".contains(c));
    let after: Vec<char> = match next {
        None => Vec::new(),
        Some(n) if n["type"] == "hardBreak" => vec!['\n'],
        Some(n) if n["type"] == "text" && !has(n, "code") && link_of(n).is_none() => n["text"].as_str().unwrap_or("").chars().take(2).collect(),
        Some(_) => return false,
    };
    let stop = |c: Option<&char>| c.is_none_or(|c| c.is_whitespace());
    let follows = stop(after.first()) || (after.first().is_some_and(|c| ".,:;!?".contains(*c)) && stop(after.get(1)));
    starts && ends_clean && plain && follows
}

/// Written in place of a delimiter character: emphasis as the tags <em> and <strong>.
const HTML: char = '<';

/// Whether italic (with `em`) and bold (with `_` if `strong_underscore`, else `*`) open and close
/// where CommonMark reads them as emphasis, by its flanking rules. A mark's delimiter sits after
/// the leading spaces of its first text and before the trailing spaces of its last (spaces go
/// outside the marks); code, links, pictures and notes are written starting and ending with
/// punctuation.
fn emphasis_reads_back(nodes: &[Value], em: char, strong_underscore: bool) -> bool {
    let ws = |c: Option<char>| c.is_none_or(char::is_whitespace);
    let punct = |c: Option<char>| c.is_some_and(|c| !c.is_alphanumeric() && !c.is_whitespace());
    let left = |b: Option<char>, a: Option<char>| !ws(a) && (!punct(a) || ws(b) || punct(b));
    let right = |b: Option<char>, a: Option<char>| !ws(b) && (!punct(b) || ws(a) || punct(a));
    let opens = |under: bool, b, a| left(b, a) && (!under || !right(b, a) || punct(b));
    let closes = |under: bool, b, a| right(b, a) && (!under || !left(b, a) || punct(a));
    // The first and last character each node is written with.
    let ends = |n: &Value| -> (Option<char>, Option<char>) {
        match (n["type"].as_str(), n["text"].as_str()) {
            (Some("text"), Some(_)) if has(n, "code") => (Some('`'), Some('`')),
            (Some("text"), Some(_)) if has(n, "link") => (Some('['), Some(')')),
            (Some("text"), Some(t)) => (t.chars().next(), t.chars().last()),
            (Some("hardBreak"), _) => (Some('\n'), Some('\n')),
            (Some("image"), _) => (Some('!'), Some(')')),
            _ => (Some('['), Some(']')),
        }
    };
    let trimmed = |n: &Value| -> (Option<char>, Option<char>) {
        match n["text"].as_str() {
            Some(t) if !has(n, "code") && !has(n, "link") => (t.trim_start().chars().next(), t.trim_end().chars().last()),
            _ => ends(n),
        }
    };
    let nodes: Vec<&Value> = nodes.iter().filter(|n| !has(n, "deletion") && n["type"] != "field").collect();
    let kinds = [("italic", em == '_'), ("bold", strong_underscore)];
    for (i, n) in nodes.iter().enumerate() {
        let prev = i.checked_sub(1).map(|j| nodes[j]);
        for (mark, under) in kinds {
            let was = prev.is_some_and(|p| has(p, mark));
            let now = has(n, mark);
            if now && !was {
                // Opens before this node's text, after its leading spaces.
                let (first, _) = ends(n);
                let before = if ws(first) { Some(' ') } else { prev.and_then(|p| ends(p).1) };
                if !opens(under, before, trimmed(n).0) {
                    return false;
                }
            }
            if was && !now {
                // Closes after the previous node's text, before its trailing spaces.
                let p = prev.unwrap();
                let after = if ws(ends(p).1) { Some(' ') } else { ends(n).0 };
                if !closes(under, trimmed(p).1, after) {
                    return false;
                }
            }
        }
    }
    // What is still open closes at the end.
    if let Some(p) = nodes.last() {
        for (mark, under) in kinds {
            if has(p, mark) && !closes(under, trimmed(p).1, None) {
                return false;
            }
        }
    }
    true
}

/// In a table, every | must be escaped, or it ends the cell (even inside code, links and pictures).
fn pipes(s: String, in_table: bool) -> String {
    if in_table {
        s.replace('|', "\\|")
    } else {
        s
    }
}

fn url(u: &str) -> String {
    // Read back, a destination's backslash escapes and entities are decoded: a backslash before
    // punctuation is doubled and an `&` that starts an entity is written `&amp;`, so they stay as they are.
    let c: Vec<char> = u.chars().collect();
    let mut e = String::new();
    for (i, &ch) in c.iter().enumerate() {
        let next = c.get(i + 1).copied();
        if ch == '\\' && next.is_some_and(|n| n.is_ascii_punctuation()) {
            e.push_str("\\\\");
        } else if ch == '&' && entity_at(&c[i..]) {
            e.push_str("&amp;");
        } else {
            e.push(ch);
        }
    }
    if e.is_empty() || e.contains([' ', '(', ')', '<', '>']) {
        format!("<{}>", e.replace('<', "%3C").replace('>', "%3E"))
    } else {
        e
    }
}

/// Text that reads back as itself in a picture's description or a title: the characters in
/// `special` take a backslash, and an `&` that starts an entity is written `&amp;`.
fn literal(t: &str, special: &str) -> String {
    let c: Vec<char> = t.chars().collect();
    let mut out = String::with_capacity(t.len());
    for (i, &ch) in c.iter().enumerate() {
        if ch == '&' && entity_at(&c[i..]) {
            out.push_str("&amp;");
        } else {
            if special.contains(ch) {
                out.push('\\');
            }
            out.push(ch);
        }
    }
    out
}

/// Whether text starting with `&` reads as an entity reference: `&name;`, `&#123;` or `&#x1F;`.
fn entity_at(c: &[char]) -> bool {
    let end = match c.iter().position(|&x| x == ';') {
        Some(k) if k > 1 => k,
        _ => return false,
    };
    let body = &c[1..end];
    match body {
        ['#', 'x' | 'X', rest @ ..] => !rest.is_empty() && rest.len() <= 6 && rest.iter().all(char::is_ascii_hexdigit),
        ['#', rest @ ..] => !rest.is_empty() && rest.len() <= 7 && rest.iter().all(char::is_ascii_digit),
        _ => body.len() <= 32 && body.iter().all(char::is_ascii_alphanumeric),
    }
}

fn longest_run(t: &str, c: char) -> usize {
    let mut best = 0;
    let mut cur = 0;
    for ch in t.chars() {
        if ch == c {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

fn code_span(t: &str) -> String {
    let ticks = "`".repeat(longest_run(t, '`') + 1);
    let pad = if t.starts_with('`') || t.ends_with('`') || (t.starts_with(' ') && t.ends_with(' ') && !t.trim().is_empty()) { " " } else { "" };
    format!("{ticks}{pad}{t}{pad}{ticks}")
}

/// Escapes what Markdown would read as formatting.
fn escape(t: &str, in_table: bool) -> String {
    let chars: Vec<char> = t.chars().collect();
    let mut out = String::with_capacity(t.len());
    for (i, &c) in chars.iter().enumerate() {
        let prev = i.checked_sub(1).map(|j| chars[j]);
        let next = chars.get(i + 1).copied();
        let word = |x: Option<char>| x.is_some_and(char::is_alphanumeric);
        let needs = match c {
            '\\' | '`' | '*' | '[' | ']' | '<' | '~' => true,
            // Inside a word, _ can't start or end emphasis.
            '_' => !(word(prev) && word(next)),
            '|' => in_table,
            '&' => {
                let rest: String = chars[i + 1..].iter().take(12).collect();
                rest.split(';').next().is_some_and(|e| rest.contains(';') && !e.is_empty() && e.chars().all(|x| x.is_alphanumeric() || x == '#'))
            }
            '!' => next == Some('['),
            _ => false,
        };
        if needs {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn escape_line_start(line: &str) -> String {
    // Spaces at the start of a line would make code of it: they go.
    let t = line.trim_start();
    let lead = "";
    let first = t.chars().next();
    match first {
        Some('#' | '>' | '+' | '=') => format!("{lead}\\{t}"),
        Some('-') if t.len() == 1 || t[1..].starts_with([' ', '-']) => format!("{lead}\\{t}"),
        Some(c) if c.is_ascii_digit() => {
            let digits = t.chars().take_while(char::is_ascii_digit).count();
            match t[digits..].chars().next() {
                Some(d @ ('.' | ')')) if t[digits + 1..].is_empty() || t[digits + 1..].starts_with(' ') => format!("{lead}{}\\{d}{}", &t[..digits], &t[digits + 1..]),
                _ => t.to_string(),
            }
        }
        _ => t.to_string(),
    }
}

fn indent_rest(text: &str, pad: &str) -> String {
    let mut lines = text.split('\n');
    let mut out = lines.next().unwrap_or("").to_string();
    for l in lines {
        out.push('\n');
        if !l.is_empty() {
            out.push_str(pad);
        }
        out.push_str(l);
    }
    out
}

/// What saving produced: the text and the pictures to put next to the file.
pub struct Written {
    pub text: String,
    pub assets: Vec<(String, Vec<u8>)>,
    /// Pictures whose address changed (a name taken in the new folder, or a path that left it):
    /// the address before and after, for the open document to follow.
    pub renamed: Vec<(String, String)>,
}

/// A piece of the file written: the original block it keeps (if any), its text, and the block it
/// was written from (if written afresh).
type Piece<'a> = (Option<usize>, String, Option<&'a Value>);

/// Writes the document as Markdown. `md` is what `read_md` gave when the file was opened (or null);
/// `dir` is the folder the file is saved in, when known. With `embed`, pictures with no file of
/// their own stay in the text as `data:` addresses (for a file saved where no assets can go).
pub fn write_md(doc: &Value, md: &Value, dir: Option<&Path>, embed: bool) -> Written {
    let src = md["source"].as_str().unwrap_or("");
    let style = Style::from_json(&md["style"]);
    let crlf = md["crlf"] == true;
    let bom = md["bom"] == true;
    let mut assets = Vec::new();
    // Saved in another folder than it was read from: its pictures' files go with it.
    let moved = match (md["base"].as_str(), dir) {
        (Some(b), Some(d)) => Path::new(b) != d,
        _ => false,
    };
    let mut renamed = Vec::new();
    let doc = with_assets(doc, &mut assets, &mut renamed, if moved { dir } else { None }, embed);
    // A new note mustn't take the label of a definition already in the file.
    let taken: HashSet<String> = md["blocks"].as_array().into_iter().flatten().filter(|b| b["kind"] == "note").filter_map(|b| b["label"].as_str().map(str::to_string)).collect();
    let w = Writer::keeping(&style, &doc, &taken);
    let finish = |t: String| {
        let t = if crlf { t.replace("\r\n", "\n").replace('\n', "\r\n") } else { t };
        if bom {
            format!("\u{feff}{t}")
        } else {
            t
        }
    };
    if md["fp"].as_str() == Some(&hash(&w.document(&doc))) {
        return Written { text: finish(src.to_string()), assets, renamed };
    }
    let originals: Vec<&Value> = md["blocks"].as_array().map(|v| v.iter().collect()).unwrap_or_default();
    let slice = |b: &Value| -> &str {
        let s = b["start"].as_u64().unwrap_or(0) as usize;
        let e = b["end"].as_u64().unwrap_or(0) as usize;
        src.get(s..e).unwrap_or("")
    };

    // A note definition that nothing referred to, and nothing refers to now: kept as written.
    let mut refs = Vec::new();
    collect_notes(&doc, &mut refs);
    let now: HashSet<String> = refs.iter().map(|n| w.label(n)).collect();
    let unreferred = |o: &Value| o["unreferred"] == true && !o["label"].as_str().is_some_and(|l| now.contains(l));

    // The document's blocks, each matched to an original block that says the same, in order.
    let mine: Vec<&Value> = flat(arr(&doc)).into_iter().collect();
    let mut pieces: Vec<Piece> = Vec::new();
    let mut next = 0;
    let mut used = vec![false; originals.len()];
    // An original block may have made several editor blocks (a list item rule never does, but a
    // footnote-only paragraph may make none): match by the joined text of its blocks.
    let mut i = 0;
    while i < mine.len() {
        let text = w.block(mine[i]);
        if text.is_empty() {
            i += 1;
            continue;
        }
        let found = (next..originals.len()).find(|&k| {
            let o = originals[k];
            o["kind"] == "block" && !used[k] && o["n"].as_u64() == Some(1) && o["fp"].as_str() == Some(&hash(&text))
        });
        match found {
            Some(k) => {
                // Link definitions and notes that lay before it stay there.
                for (j, o) in originals.iter().enumerate().take(k).skip(next) {
                    if (o["kind"] == "link" || unreferred(o)) && !used[j] {
                        used[j] = true;
                        pieces.push((Some(j), slice(o).to_string(), None));
                    }
                }
                used[k] = true;
                pieces.push((Some(k), slice(originals[k]).to_string(), None));
                next = k + 1;
            }
            None => pieces.push((None, text, Some(mine[i]))),
        }
        i += 1;
    }
    // What comes after the blocks: link definitions not yet written and the notes, in the order
    // the file had them (keeping their text when unchanged); new notes go last.
    let mut tail: Vec<(usize, Piece)> = Vec::new();
    let notes = refs;
    for (j, o) in originals.iter().enumerate() {
        if (o["kind"] == "link" || unreferred(o)) && !used[j] {
            used[j] = true;
            tail.push((j, (Some(j), slice(o).to_string(), None)));
        }
    }
    // A note referred to more than once is in the document once for each reference: if one of
    // them was edited, that one is what the note now says.
    let mut order: Vec<String> = Vec::new();
    let mut bodies: HashMap<String, Vec<String>> = HashMap::new();
    for n in notes {
        let label = w.label(n);
        if !bodies.contains_key(&label) {
            order.push(label.clone());
        }
        bodies.entry(label).or_default().push(w.note_body(arr(&n["attrs"])));
    }
    for label in order {
        let was = originals.iter().position(|o| o["kind"] == "note" && o["label"].as_str() == Some(label.as_str()));
        let fp = was.and_then(|j| originals[j]["fp"].as_str());
        let copies = &bodies[&label];
        let body = copies.iter().find(|b| Some(hash(b).as_str()) != fp).unwrap_or(&copies[0]);
        let at = was.unwrap_or(usize::MAX);
        match was {
            Some(j) if fp == Some(&hash(body)) => tail.push((at, (Some(j), slice(originals[j]).to_string(), None))),
            _ => tail.push((at, (None, format!("[^{label}]: {body}"), None))),
        }
    }
    tail.sort_by_key(|t| t.0);
    pieces.extend(tail.into_iter().map(|t| t.1));

    let first_start = originals.first().and_then(|b| b["start"].as_u64()).unwrap_or(src.len() as u64) as usize;
    let mut out = src.get(..first_start).unwrap_or("").to_string();
    // A list written afresh next to a list written alike takes the other style.
    let alt = w.alt();
    for k in 1..pieces.len() {
        if list_marker(&pieces[k - 1].1).is_some() && list_marker(&pieces[k - 1].1) == list_marker(&pieces[k].1) {
            if let Some(b) = pieces[k].2 {
                pieces[k].1 = alt.block(b);
            } else if let Some(b) = pieces[k - 1].2 {
                pieces[k - 1].1 = alt.block(b);
            }
        }
    }
    for (k, (orig, text, _)) in pieces.iter().enumerate() {
        if k > 0 {
            let prev = pieces[k - 1].0;
            match (prev, orig) {
                // Next to each other in the file: what was between them stays.
                (Some(a), Some(b)) if *b == a + 1 => {
                    let e = originals[a]["end"].as_u64().unwrap_or(0) as usize;
                    let s = originals[*b]["start"].as_u64().unwrap_or(0) as usize;
                    out.push_str(src.get(e..s).unwrap_or("\n\n"));
                }
                _ => out.push_str(&separator(&pieces[k - 1].1, text)),
            }
        }
        out.push_str(text);
    }
    // The end of the file: as it was after its last block, or one line ending.
    match pieces.last() {
        Some((Some(k), _, _)) if *k + 1 == originals.len() => {
            let e = originals[*k]["end"].as_u64().unwrap_or(0) as usize;
            out.push_str(src.get(e..).unwrap_or("\n"));
        }
        _ => out.push('\n'),
    }
    Written { text: finish(out), assets, renamed }
}

/// The kind of list a block of text starts: its bullet, or its number's delimiter.
fn list_marker(s: &str) -> Option<char> {
    let first = s.chars().next()?;
    if matches!(first, '-' | '*' | '+') && s[1..].starts_with([' ', '\n']) && !s.starts_with("---") && !s.starts_with("***") {
        return Some(first);
    }
    let digits = s.chars().take_while(char::is_ascii_digit).count();
    match s[digits..].chars().next() {
        Some(d @ ('.' | ')')) if digits > 0 && s[digits + 1..].starts_with([' ', '\n']) => Some(d),
        _ => None,
    }
}

/// Two blocks written one after the other. Lists alike that are both the file's own
/// and were apart in it are kept apart by an HTML comment.
fn separator(a: &str, b: &str) -> String {
    if list_marker(a).is_some() && list_marker(a) == list_marker(b) {
        return "\n\n<!-- -->\n\n".into();
    }
    "\n\n".into()
}

/// Pictures without a file of their own (pasted or inserted) are saved in an
/// `assets` folder next to the Markdown file, named after their content.
/// A picture path that stays inside the file's folder (no web address, root or `..`).
fn inside_folder(file: &str) -> bool {
    let p = Path::new(file);
    !file.contains("://")
        && !file.starts_with(['/', '\\'])
        && !p.is_absolute()
        && p.components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir))
}

fn is_local(file: &str) -> bool {
    !file.contains("://") && !file.starts_with("data:") && !file.starts_with("mailto:")
}

/// A file path as a Markdown address: what isn't plain is %-encoded.
fn percent_encode(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A name for a picture copied into `dir`: its own, unless a different picture has it there
/// (or is going there), then `name-2.png`, `name-3.png`...
fn free_name(dir: &Path, name: &str, bytes: &[u8], assets: &[(String, Vec<u8>)]) -> String {
    let p = Path::new(name);
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let folder = name.rsplit_once('/').map(|(f, _)| format!("{f}/")).unwrap_or_default();
    for k in 1.. {
        let candidate = if k == 1 { name.to_string() } else { format!("{folder}{stem}-{k}{ext}") };
        let taken = match assets.iter().find(|(n, _)| *n == candidate) {
            Some((_, b)) => b != bytes,
            None => match std::fs::read(dir.join(&candidate)) {
                Ok(b) => b != bytes,
                Err(_) => dir.join(&candidate).exists(),
            },
        };
        if !taken {
            return candidate;
        }
    }
    unreachable!()
}

/// Pictures with no file of their own are given one in `assets/`. When the file is saved in
/// another folder (`moved_to`), pictures from files next to it are saved there too, under the
/// same path (or a free name beside it, if another picture has it); a path that leaves the
/// folder can't be, so the picture goes into `assets/` instead.
fn with_assets(v: &Value, assets: &mut Vec<(String, Vec<u8>)>, renamed: &mut Vec<(String, String)>, moved_to: Option<&Path>, embed: bool) -> Value {
    let mut v = v.clone();
    fn walk(v: &mut Value, assets: &mut Vec<(String, Vec<u8>)>, renamed: &mut Vec<(String, String)>, moved_to: Option<&Path>, embed: bool) {
        let file = v["attrs"]["file"].as_str().unwrap_or("").to_string();
        let src = v["attrs"]["src"].as_str().unwrap_or("").to_string();
        if let Some(dir) = moved_to.filter(|_| v["type"] == "image" && !file.is_empty() && is_local(&file) && src.starts_with("data:")) {
            // The address as written (`my%20picture.png`) and the file it names (`my picture.png`).
            let path = percent_decode(file.split(['?', '#']).next().unwrap_or(&file));
            let path = path.trim_start_matches("./").to_string();
            if inside_folder(&path) {
                if let Some((_, bytes)) = decode_data_url(&src) {
                    let name = free_name(dir, &path, &bytes, assets);
                    if name != path {
                        v["attrs"]["file"] = json!(percent_encode(&name));
                    }
                    if !assets.iter().any(|(n, _)| *n == name) {
                        assets.push((name, bytes));
                    }
                }
            } else {
                v["attrs"]["file"] = Value::Null;
            }
        }
        if !embed && v["type"] == "image" && v["attrs"]["file"].as_str().is_none_or(str::is_empty) {
            if let Some((mime, bytes)) = decode_data_url(&src) {
                let ext = match mime.as_str() {
                    "image/jpeg" => "jpg",
                    "image/gif" => "gif",
                    "image/bmp" => "bmp",
                    "image/webp" => "webp",
                    "image/svg+xml" => "svg",
                    _ => "png",
                };
                let name = format!("assets/image-{}.{ext}", &hash(&base64::engine::general_purpose::STANDARD.encode(&bytes))[..10]);
                if !assets.iter().any(|(n, _)| *n == name) {
                    assets.push((name.clone(), bytes));
                }
                v["attrs"]["file"] = json!(name);
            }
        }
        let now = v["attrs"]["file"].as_str().unwrap_or("");
        if v["type"] == "image" && !file.is_empty() && now != file && !renamed.iter().any(|(a, _)| *a == file) {
            renamed.push((file, now.to_string()));
        }
        if let Some(c) = v.get_mut("content").and_then(Value::as_array_mut) {
            c.iter_mut().for_each(|c| walk(c, assets, renamed, moved_to, embed));
        }
        if let Some(c) = v.get_mut("attrs").and_then(|a| a.get_mut("content")).and_then(Value::as_array_mut) {
            c.iter_mut().for_each(|c| walk(c, assets, renamed, moved_to, embed));
        }
    }
    walk(&mut v, assets, renamed, moved_to, embed);
    v
}

/// The bytes of a `data:` address.
fn decode_data_url(src: &str) -> Option<(String, Vec<u8>)> {
    let (meta, data) = src.strip_prefix("data:")?.split_once(',')?;
    let bytes = if meta.ends_with(";base64") {
        base64::engine::general_purpose::STANDARD.decode(data).ok()?
    } else {
        percent_decode(data).into_bytes()
    };
    Some((meta.split(';').next().unwrap_or("").to_string(), bytes))
}

/// What a document has that Markdown can't keep (for a warning before saving as Markdown).
pub fn losses(doc: &Value) -> Vec<&'static str> {
    let mut found = HashSet::new();
    fn walk(v: &Value, top: bool, found: &mut HashSet<&'static str>) {
        if let Some(ms) = v["marks"].as_array() {
            for m in ms {
                match m["type"].as_str().unwrap_or("") {
                    "textStyle" => {
                        let a = &m["attrs"];
                        if a["fontFamily"].as_str().is_some() {
                            found.insert("fonts");
                        }
                        if a["fontSize"].as_str().is_some() {
                            found.insert("font sizes");
                        }
                        if a["color"].as_str().is_some() {
                            found.insert("font colours");
                        }
                    }
                    "highlight" => {
                        found.insert("highlighting");
                    }
                    "comment" => {
                        found.insert("comments");
                    }
                    "insertion" | "deletion" => {
                        found.insert("tracked changes (they are kept as accepted)");
                    }
                    _ => {}
                }
            }
        }
        let a = &v["attrs"];
        match v["type"].as_str().unwrap_or("") {
            "paragraph" | "heading" if a["textAlign"].as_str().is_some_and(|x| x != "left") && top => {
                found.insert("alignment");
            }
            "pageBreak" | "sectionBreak" => {
                found.insert("page and section breaks");
            }
            "columns" => {
                found.insert("columns");
            }
            "textBox" => {
                found.insert("text boxes (their text is kept)");
            }
            "footnote" if a["kind"] == "endnote" => {
                found.insert("endnotes (they become footnotes)");
            }
            "image" if a["wrap"].as_str().is_some_and(|w| w != "inline") => {
                found.insert("picture wrapping and position");
            }
            "tableCell" | "tableHeader" if a["colspan"].as_u64().unwrap_or(1) > 1 || a["rowspan"].as_u64().unwrap_or(1) > 1 => {
                found.insert("merged table cells");
            }
            "tableCell" | "tableHeader" if a["backgroundColor"].as_str().is_some() => {
                found.insert("cell shading");
            }
            "field" => {
                found.insert("page numbers");
            }
            _ => {}
        }
        if v["type"] == "doc" && (a["headers"].is_object() || a["footers"].is_object()) {
            found.insert("headers and footers");
        }
        let in_table = matches!(v["type"].as_str(), Some("tableCell" | "tableHeader"));
        for c in arr(v) {
            walk(c, top && !in_table, found);
        }
        if let Some(c) = a["content"].as_array() {
            for c in c {
                walk(c, top, found);
            }
        }
    }
    walk(doc, true, &mut found);
    let mut v: Vec<&'static str> = found.into_iter().collect();
    v.sort();
    v
}
