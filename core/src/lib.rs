//! Chaapa core: converts Word documents (.docx) to and from the editor's
//! document model. The model is ProseMirror/TipTap JSON, so the UI can load it
//! directly and hand it back unchanged for saving.

mod md;
mod read;
mod write;

use serde_json::{json, Value};

pub const DEFAULT_FONT: &str = "Calibri";
pub const DEFAULT_SIZE_PT: f64 = 11.0;

/// Page size and margins, all in inches.
#[derive(Clone, Debug, PartialEq)]
pub struct PageSetup {
    pub width: f64,
    pub height: f64,
    pub margin_top: f64,
    pub margin_right: f64,
    pub margin_bottom: f64,
    pub margin_left: f64,
}

impl Default for PageSetup {
    fn default() -> Self {
        // US Letter, Word's "Normal" margins.
        PageSetup { width: 8.5, height: 11.0, margin_top: 1.0, margin_right: 1.0, margin_bottom: 1.0, margin_left: 1.0 }
    }
}

impl PageSetup {
    pub fn to_json(&self) -> Value {
        json!({
            "width": self.width, "height": self.height,
            "marginTop": self.margin_top, "marginRight": self.margin_right,
            "marginBottom": self.margin_bottom, "marginLeft": self.margin_left,
        })
    }

    pub fn from_json(v: &Value) -> Self {
        let d = PageSetup::default();
        let g = |k: &str, def: f64| v.get(k).and_then(Value::as_f64).filter(|x| *x > 0.0 || k.starts_with("margin")).unwrap_or(def);
        PageSetup {
            width: g("width", d.width),
            height: g("height", d.height),
            margin_top: g("marginTop", d.margin_top),
            margin_right: g("marginRight", d.margin_right),
            margin_bottom: g("marginBottom", d.margin_bottom),
            margin_left: g("marginLeft", d.margin_left),
        }
    }
}

/// Read a .docx file. Returns `{ "doc": <editor JSON>, "page": <PageSetup>, "view": "print" | "pageless" }`.
pub fn docx_to_json(bytes: &[u8]) -> Result<Value, String> {
    let r = read::read_docx(bytes)?;
    Ok(json!({ "doc": r.doc, "page": r.page.to_json(), "view": if r.pageless { "pageless" } else { "print" } }))
}

/// Write a .docx file from `{ "doc": <editor JSON>, "page": <PageSetup> }`.
pub fn json_to_docx(payload: &Value) -> Result<Vec<u8>, String> {
    let doc = payload.get("doc").ok_or("missing doc")?;
    let page = payload.get("page").map(PageSetup::from_json).unwrap_or_default();
    write::write_docx(doc, &page, payload["view"] == "pageless")
}

/// Read a Markdown file. Pictures with a relative path are looked for in `base`.
/// Returns `{ "doc", "page", "view": "pageless", "md" }`; `md` goes back to `json_to_md` on saving.
pub fn md_to_json(text: &str, base: Option<&std::path::Path>) -> Value {
    let mut r = md::read_md(text, base);
    r["page"] = PageSetup::default().to_json();
    r["view"] = json!("pageless");
    r
}

pub use md::Written;

/// Write Markdown from `{ "doc", "md" }` (`md` as `md_to_json` gave it, or none for a new file),
/// to be saved in the folder `dir` (when known). Pictures with no file of their own, and those
/// a file saved in another folder needs there, come back as `assets`, to save next to the file
/// (with `"embed": true` in the payload, pictures with no file stay in the text instead).
pub fn json_to_md(payload: &Value, dir: Option<&std::path::Path>) -> Written {
    md::write_md(payload.get("doc").unwrap_or(&Value::Null), payload.get("md").unwrap_or(&Value::Null), dir, payload["embed"] == true)
}

/// What Markdown can't keep of a document, for a warning before saving as Markdown.
pub fn md_losses(doc: &Value) -> Vec<&'static str> {
    md::losses(doc)
}
