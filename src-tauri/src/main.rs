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
}

fn display_name(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Document".into())
}

fn load(path: PathBuf) -> Result<Opened, String> {
    let bytes = std::fs::read(&path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    let r = chaapa_core::docx_to_json(&bytes)?;
    Ok(Opened { name: display_name(&path), path: path.to_string_lossy().into_owned(), doc: r["doc"].clone(), page: r["page"].clone() })
}

/// Show the Open dialog and load the chosen document. `None` when cancelled.
#[tauri::command]
async fn open_dialog(window: WebviewWindow) -> Result<Option<Opened>, String> {
    let picked = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("Open")
        .add_filter("Word Document", &["docx"])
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

/// Write the document. With no `path` (new document or "Save As"), asks
/// where to save first. Returns the saved path and name, or `None` if cancelled.
#[tauri::command]
async fn save(window: WebviewWindow, path: Option<String>, suggested_name: String, payload: Value) -> Result<Option<(String, String)>, String> {
    let target = match path {
        Some(p) => PathBuf::from(p),
        None => {
            let name = if suggested_name.to_lowercase().ends_with(".docx") { suggested_name } else { format!("{suggested_name}.docx") };
            let Some(p) = window
                .dialog()
                .file()
                .set_parent(&window)
                .set_title("Save As")
                .set_file_name(name)
                .add_filter("Word Document", &["docx"])
                .blocking_save_file()
            else {
                return Ok(None);
            };
            let mut p = p.into_path().map_err(|e| e.to_string())?;
            if p.extension().is_none() {
                p.set_extension("docx");
            }
            p
        }
    };
    let bytes = chaapa_core::json_to_docx(&payload)?;
    // Write to a temp file first so a failed save never corrupts the original.
    let tmp = target.with_extension("docx.chaapa-tmp");
    std::fs::write(&tmp, &bytes).map_err(|e| format!("Could not save {}: {e}", target.display()))?;
    std::fs::rename(&tmp, &target).or_else(|_| {
        let r = std::fs::copy(&tmp, &target).map(|_| ());
        let _ = std::fs::remove_file(&tmp);
        r
    }).map_err(|e| format!("Could not save {}: {e}", target.display()))?;
    Ok(Some((target.to_string_lossy().into_owned(), display_name(&target))))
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
        .invoke_handler(tauri::generate_handler![open_dialog, open_path, launch_file, read_image, open_url, save, ask_save_changes, show_error, user_name])
        .setup(|app| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_focus();
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Chaapa");
}
