//! Command-line access to the converter (used by tests and the dev server).
//!   chaapa-cli import <file.docx|->            prints {doc, page} JSON
//!   chaapa-cli export <file.json|-> <out.docx|->
use std::io::{Read, Write};

fn read_input(p: &str) -> std::io::Result<Vec<u8>> {
    if p == "-" {
        let mut b = Vec::new();
        std::io::stdin().read_to_end(&mut b)?;
        Ok(b)
    } else {
        std::fs::read(p)
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let result = match (args.get(1).map(String::as_str), args.get(2), args.get(3)) {
        (Some("import"), Some(src), _) => read_input(src)
            .map_err(|e| e.to_string())
            .and_then(|b| chaapa_core::docx_to_json(&b))
            .map(|v| v.to_string().into_bytes()),
        (Some("export"), Some(src), Some(_)) => read_input(src)
            .map_err(|e| e.to_string())
            .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
            .and_then(|v| chaapa_core::json_to_docx(&v)),
        _ => {
            eprintln!("usage: chaapa-cli import <file.docx|->\n       chaapa-cli export <file.json|-> <out.docx|->");
            std::process::exit(2);
        }
    };
    match result {
        Ok(bytes) => {
            let out = if args[1] == "export" { args[3].as_str() } else { "-" };
            let r = if out == "-" { std::io::stdout().write_all(&bytes) } else { std::fs::write(out, &bytes) };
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
