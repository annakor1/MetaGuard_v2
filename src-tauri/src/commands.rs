use metaguard_core::{ApplyResult, FileDescriptor, MetadataSnapshot, ReadService, Tag, TagChange};
use metaguard_engines::LibraryEngine;
use metaguard_platform::probe_file;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

const FILE_OPENED_EVENT: &str = "metaguard-file-opened";
const FILE_UPDATED_EVENT: &str = "metaguard-file-updated";

static CURRENT_PATH: Mutex<Option<String>> = Mutex::new(None);

fn current_path() -> Option<String> {
    CURRENT_PATH
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

fn set_current_path(path: String) -> Option<String> {
    CURRENT_PATH
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .replace(path)
}

fn snapshot(path: &str) -> Result<MetadataSnapshot, String> {
    let (probe, fp) = probe_file(path).map_err(|e| format!("{}: {e}", e.code()))?;
    let engine = LibraryEngine::new();
    ReadService::build_snapshot(&probe, fp, &engine).map_err(|e| format!("{}: {e}", e.code()))
}

fn ensure_window(
    app: &AppHandle,
    label: &str,
    title: &str,
    view: &str,
    width: f64,
    height: f64,
) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(label) {
        window.set_focus().map_err(|e| e.to_string())?;
        return Ok(());
    }
    WebviewWindowBuilder::new(
        app,
        label,
        WebviewUrl::App(format!("index.html?view={view}").into()),
    )
    .title(title)
    .inner_size(width, height)
    .min_inner_size(380.0, 300.0)
    .resizable(true)
    .build()
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn open_file_dialog(app: tauri::AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    eprintln!("[MG][open_file_dialog] вызван, открываю диалог выбора файла…");
    let picked = app
        .dialog()
        .file()
        .add_filter(
            "Поддерживаемые файлы",
            &[
                "jpg", "jpeg", "png", "tif", "tiff", "webp", "pdf", "mp3", "flac", "ogg", "wav",
                "docx", "xlsx", "pptx", "doc", "xls", "ppt",
            ],
        )
        .add_filter("Все файлы", &["*"])
        .blocking_pick_file();
    match picked {
        None => {
            eprintln!("[MG][open_file_dialog] диалог закрыт без выбора (None)");
            Ok(None)
        }
        Some(p) => {
            let path = p
                .into_path()
                .map_err(|e| format!("Не удалось получить путь к файлу: {e}"))?;
            eprintln!("[MG][open_file_dialog] выбран файл: {}", path.display());
            Ok(Some(path.display().to_string()))
        }
    }
}

/// Validate a file and notify every open view about it.
/// The Ghidra-style docking panels live in the main window; separate OS windows
/// are opened on demand through `open_companion_window`.
#[tauri::command]
pub fn open_file_session(app: AppHandle, path: String) -> Result<String, String> {
    eprintln!("[MG][open_file_session] path={path}");
    let snap = snapshot(&path)?;
    let canonical = snap.document.path.clone();

    set_current_path(canonical.clone());
    app.emit(FILE_OPENED_EVENT, canonical.clone())
        .map_err(|e| e.to_string())?;
    eprintln!("[MG][open_file_session] OK, canonical={canonical}, событие отправлено");
    Ok(canonical)
}

/// Open (or focus) a panel as a standalone OS window.
#[tauri::command]
pub async fn save_copy_as(app: AppHandle, source_path: String) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    eprintln!("[MG][save_copy_as] source={source_path}");
    let src = std::path::PathBuf::from(&source_path);
    let default_name = src
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("copy");
    let picked = app
        .dialog()
        .file()
        .set_file_name(default_name)
        .blocking_save_file();
    eprintln!("[MG][save_copy_as] диалог вернул: {}", picked.as_ref().map(|p| p.to_string()).unwrap_or_else(|| "None".into()));
    match picked {
        None => Ok(None),
        Some(p) => {
            let dest = p
                .into_path()
                .map_err(|e| format!("Не удалось получить путь для сохранения: {e}"))?;
            let src_canonical = std::fs::canonicalize(&src).map_err(|e| e.to_string())?;
            let dest_canonical = match std::fs::canonicalize(&dest) {
                Ok(p) => p,
                Err(_) => dest.clone(),
            };
            if src_canonical == dest_canonical {
                return Err("Нельзя сохранить копию поверх исходного файла".to_string());
            }
            std::fs::copy(&src, &dest).map_err(|e| format!("Не удалось сохранить копию: {e}"))?;
            Ok(Some(dest.display().to_string()))
        }
    }
}

#[tauri::command]
pub fn open_companion_window(app: AppHandle, view: String) -> Result<(), String> {
    eprintln!("[MG][open_companion_window] view={view}");
    let (title, width, height) = match view.as_str() {
        "sensitive" => ("MetaGuard — конфиденциальные данные", 780.0, 620.0),
        "cleanup" => ("MetaGuard — очистка метаданных", 520.0, 420.0),
        "main" => ("MetaGuard — метаданные", 900.0, 700.0),
        other => return Err(format!("unknown view: {other}")),
    };
    ensure_window(
        &app,
        &format!("companion_{view}"),
        title,
        &view,
        width,
        height,
    )
}

/// Lets a window that starts later pick up the already opened file.
#[tauri::command]
pub fn get_current_file() -> Option<String> {
    let cur = current_path();
    eprintln!("[MG][get_current_file] → {cur:?}");
    cur
}

#[tauri::command]
pub fn probe_document(path: String) -> Result<FileDescriptor, String> {
    eprintln!("[MG][probe_document] path={path}");
    Ok(snapshot(&path)?.document)
}

#[tauri::command]
pub fn load_tags(path: String) -> Result<Vec<Tag>, String> {
    eprintln!("[MG][load_tags] path={path}");
    let tags = Ok(snapshot(&path)?.tags);
    match &tags {
        Ok(t) => eprintln!("[MG][load_tags] получено {} тегов", t.len()),
        Err(e) => eprintln!("[MG][load_tags] ошибка: {e}"),
    }
    tags
}

#[tauri::command]
pub fn apply_changes(
    app: AppHandle,
    path: String,
    changes: Vec<TagChange>,
    backup: bool,
) -> Result<ApplyResult, String> {
    eprintln!("[MG][apply_changes] path={path}, backup={backup}, операций={}", changes.len());
    let snap = snapshot(&path)?;
    let engine = LibraryEngine::new();
    let fs = metaguard_platform::PlatformFs;
    let result = metaguard_core::WriteService::apply(
        &snap,
        &changes,
        &engine,
        &engine,
        &fs,
        &metaguard_core::ApplyOptions { backup },
    )
    .map_err(|e| format!("{}: {e}", e.code()))?;

    // All three windows must show the new state after a write.
    app.emit(FILE_UPDATED_EVENT, snap.document.path.clone())
        .map_err(|e| e.to_string())?;
    Ok(result)
}
