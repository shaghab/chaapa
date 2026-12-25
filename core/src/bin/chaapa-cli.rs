//! Command-line access to the converter (used by tests and the dev server).
//!   chaapa-cli import <file.docx|file.md|-> [--md]      prints {doc, page, view[, md]} JSON
//!   chaapa-cli export <file.json|-> <out.docx|out.md|-> [--md]
//!   chaapa-cli md-losses <file.json|->                  what Markdown can't keep, as a JSON list
//! A Markdown file is known by its extension, or by --md (for standard input and output).
use std::io::{Read, Write};
use std::path::Path;

fn read_input(p: &str) -> std::io::Result<Vec<u8>> {
    if p == "-" {
        let mut b = Vec::new();
        std::io::stdin().read_to_end(&mut b)?;
        Ok(b)
    } else {
        std::fs::read(p)
    }
}

fn is_md(p: &str, args: &[String]) -> bool {
    let lower = p.to_ascii_lowercase();
    args.iter().any(|a| a == "--md") || lower.ends_with(".md") || lower.ends_with(".markdown")
}

fn json_of(b: &[u8]) -> Result<serde_json::Value, String> {
    serde_json::from_slice(b).map_err(|e| e.to_string())
}

/// The folder a file is in, as a full path.
fn folder(file: &Path) -> std::path::PathBuf {
    let dir = file.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let result: Result<(Vec<u8>, String), String> = match (args.get(1).map(String::as_str), args.get(2), args.get(3)) {
        (Some("import"), Some(src), _) => read_input(src).map_err(|e| e.to_string()).and_then(|b| {
            if is_md(src, &args) {
                let text = String::from_utf8_lossy(&b).into_owned();
                let base = (src != "-").then(|| folder(Path::new(src)));
                Ok((chaapa_core::md_to_json(&text, base.as_deref()).to_string().into_bytes(), "-".into()))
            } else {
                chaapa_core::docx_to_json(&b).map(|v| (v.to_string().into_bytes(), "-".into()))
            }
        }),
        (Some("export"), Some(src), Some(out)) => read_input(src).map_err(|e| e.to_string()).and_then(|b| json_of(&b)).and_then(|v| {
            if is_md(out, &args) {
                let dir = (out != "-").then(|| folder(Path::new(out)));
                // Written to stdout, there is nowhere for pictures' files: they stay in the text.
                let mut v = v;
                if out == "-" {
                    v["embed"] = serde_json::json!(true);
                }
                let w = chaapa_core::json_to_md(&v, dir.as_deref());
                // Pictures with no file of their own go next to the Markdown file.
                if let Some(dir) = &dir {
                    for (name, bytes) in &w.assets {
                        let p = dir.join(name);
                        if let Some(d) = p.parent() {
                            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                        }
                        std::fs::write(&p, bytes).map_err(|e| e.to_string())?;
                    }
                }
                Ok((w.text.into_bytes(), out.clone()))
            } else {
                chaapa_core::json_to_docx(&v).map(|b| (b, out.clone()))
            }
        }),
        (Some("md-losses"), Some(src), _) => read_input(src)
            .map_err(|e| e.to_string())
            .and_then(|b| json_of(&b))
            .map(|v| (serde_json::json!(chaapa_core::md_losses(v.get("doc").unwrap_or(&v))).to_string().into_bytes(), "-".into())),
        _ => {
            eprintln!("usage: chaapa-cli import <file.docx|file.md|-> [--md]\n       chaapa-cli export <file.json|-> <out.docx|out.md|-> [--md]\n       chaapa-cli md-losses <file.json|->");
            std::process::exit(2);
        }
    };
    match result {
        Ok((bytes, out)) => {
            let r = if out == "-" { std::io::stdout().write_all(&bytes) } else { std::fs::write(&out, &bytes) };
            if let Err(e) = r {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
