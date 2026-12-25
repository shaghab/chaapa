// Hide the console window in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use tauri::{Manager, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult};

/// Path given on the command line (double-clicking a .docx in Explorer).
struct LaunchFile(Option<PathBuf>);

#[derive(Serialize)]
struct Opened {
    path: String,
    name: String,
    doc: Value,
    page: Value,
    view: Value,
    /// "docx" or "md".
    format: &'static str,
    /// For Markdown: the file as read, so saving can keep what wasn't changed.
    md: Value,
}

fn is_markdown(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(), Some("md" | "markdown"))
}

fn display_name(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Document".into())
}

fn load(path: PathBuf) -> Result<Opened, String> {
    let bytes = std::fs::read(&path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    let (r, format) = if is_markdown(&path) {
        let text = String::from_utf8(bytes).map_err(|_| format!("{} is not a UTF-8 text file.", path.display()))?;
        (chaapa_core::md_to_json(&text, path.parent()), "md")
    } else {
        (chaapa_core::docx_to_json(&bytes)?, "docx")
    };
    Ok(Opened {
        name: display_name(&path),
        path: path.to_string_lossy().into_owned(),
        doc: r["doc"].clone(),
        page: r["page"].clone(),
        view: r["view"].clone(),
        format,
        md: r["md"].clone(),
    })
}

/// Show the Open dialog and load the chosen document. `None` when cancelled.
#[tauri::command]
async fn open_dialog(window: WebviewWindow) -> Result<Option<Opened>, String> {
    let picked = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("Open")
        .add_filter("Documents", &["docx", "md", "markdown"])
        .add_filter("Word Document", &["docx"])
        .add_filter("Markdown", &["md", "markdown"])
        .add_filter("All Files", &["*"])
        .blocking_pick_file();
    match picked {
        Some(p) => load(p.into_path().map_err(|e| e.to_string())?).map(Some),
        None => Ok(None),
    }
}

#[tauri::command]
async fn open_path(path: String) -> Result<Opened, String> {
    load(PathBuf::from(path))
}

/// An image dropped from Explorer, as a data URL.
#[tauri::command]
async fn read_image(path: String) -> Result<String, String> {
    use base64::Engine;
    let p = PathBuf::from(&path);
    let mime = match p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        _ => return Err("Unsupported picture format".into()),
    };
    let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
    Ok(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

#[tauri::command]
fn launch_file(state: tauri::State<LaunchFile>) -> Option<String> {
    state.0.as_ref().map(|p| p.to_string_lossy().into_owned())
}

/// Ask where to save: the format offered first is the document's own.
#[tauri::command]
async fn save_as_dialog(window: WebviewWindow, suggested_name: String, format: String) -> Option<String> {
    let ext = if format == "md" { "md" } else { "docx" };
    let stem = suggested_name.strip_suffix(".docx").or_else(|| suggested_name.strip_suffix(".md")).unwrap_or(&suggested_name);
    let dialog = window.dialog().file().set_parent(&window).set_title("Save As").set_file_name(format!("{stem}.{ext}"));
    let dialog = if ext == "md" {
        dialog.add_filter("Markdown", &["md"]).add_filter("Word Document", &["docx"])
    } else {
        dialog.add_filter("Word Document", &["docx"]).add_filter("Markdown", &["md"])
    };
    let mut p = dialog.blocking_save_file()?.into_path().ok()?;
    if p.extension().is_none() {
        p.set_extension(ext);
    }
    Some(p.to_string_lossy().into_owned())
}

/// Writes bytes through a temporary file, so a failed save never damages the original.
fn write_safely(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut tmp = target.as_os_str().to_owned();
    tmp.push(".chaapa-tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, bytes).map_err(|e| format!("Could not save {}: {e}", target.display()))?;
    std::fs::rename(&tmp, target)
        .or_else(|_| {
            let r = std::fs::copy(&tmp, target).map(|_| ());
            let _ = std::fs::remove_file(&tmp);
            r
        })
        .map_err(|e| format!("Could not save {}: {e}", target.display()))
}

/// Write the document to `path`: Markdown for a .md file, else Word.
/// Returns the saved path, name and format ("docx" or "md"), and for Markdown the
/// file as saved, read again (`{doc, md}`): the next save keeps its text.
#[tauri::command]
async fn save(path: String, payload: Value) -> Result<(String, String, String, Value), String> {
    let target = PathBuf::from(path);
    let md = is_markdown(&target);
    if md {
        // New pictures go into an assets folder next to the file; their names come from their content.
        // Saved in another folder, the file takes its pictures with it.
        let dir = target.parent().unwrap_or(Path::new("."));
        let w = chaapa_core::json_to_md(&payload, Some(dir));
        for (name, bytes) in &w.assets {
            let p = dir.join(name);
            if p.exists() {
                continue;
            }
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|e| format!("Could not save {}: {e}", p.display()))?;
            }
            std::fs::write(&p, bytes).map_err(|e| format!("Could not save {}: {e}", p.display()))?;
        }
        write_safely(&target, w.text.as_bytes())?;
        let r = chaapa_core::md_to_json(&w.text, Some(dir));
        // Pictures whose address changed: the open document follows them.
        let renamed: serde_json::Map<String, Value> = w.renamed.into_iter().map(|(a, b)| (a, Value::String(b))).collect();
        let reread = serde_json::json!({"doc": r["doc"], "md": r["md"], "renamed": renamed});
        return Ok((target.to_string_lossy().into_owned(), display_name(&target), "md".into(), reread));
    }
    write_safely(&target, &chaapa_core::json_to_docx(&payload)?)?;
    Ok((target.to_string_lossy().into_owned(), display_name(&target), "docx".into(), Value::Null))
}

/// A question with a button that goes ahead (`yes`) and Cancel.
#[tauri::command]
async fn ask_continue(window: WebviewWindow, message: String, yes: String) -> bool {
    let r = window
        .dialog()
        .message(message)
        .title("Chaapa")
        .parent(&window)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(yes.clone(), "Cancel".into()))
        .blocking_show_with_result();
    matches!(r, MessageDialogResult::Ok) || matches!(r, MessageDialogResult::Custom(s) if s == yes)
}

/// What Markdown can't keep of a document, for a warning before saving as Markdown.
#[tauri::command]
fn md_losses(doc: Value) -> Vec<&'static str> {
    chaapa_core::md_losses(&doc)
}

#[tauri::command]
fn open_url(app: tauri::AppHandle, url: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")) {
        return Err("Only web and e-mail links can be opened".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/// "Do you want to save changes?" → "save" | "discard" | "cancel".
#[tauri::command]
async fn ask_save_changes(window: WebviewWindow, name: String) -> String {
    let r = window
        .dialog()
        .message(format!("Do you want to save changes to \"{name}\"?"))
        .title("Chaapa")
        .parent(&window)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::YesNoCancelCustom("Save".into(), "Don't Save".into(), "Cancel".into()))
        .blocking_show_with_result();
    match r {
        MessageDialogResult::Yes => "save",
        MessageDialogResult::No => "discard",
        MessageDialogResult::Custom(s) if s == "Save" => "save",
        MessageDialogResult::Custom(s) if s == "Don't Save" => "discard",
        _ => "cancel",
    }
    .into()
}

#[tauri::command]
async fn show_error(window: WebviewWindow, message: String) {
    window.dialog().message(message).title("Chaapa").parent(&window).kind(MessageDialogKind::Error).blocking_show();
}

/// The signed-in user's name, used as the author of comments and tracked changes.
#[tauri::command]
fn user_name() -> Option<String> {
    ["USERNAME", "USER"].iter().find_map(|k| std::env::var(k).ok()).filter(|s| !s.trim().is_empty())
}

fn main() {
    let launch = std::env::args_os().skip(1).map(PathBuf::from).find(|p| p.is_file());
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(LaunchFile(launch))
        .invoke_handler(tauri::generate_handler![open_dialog, open_path, launch_file, read_image, open_url, save_as_dialog, save, md_losses, ask_continue, ask_save_changes, show_error, user_name])
        .setup(|app| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_focus();
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Chaapa");
}
