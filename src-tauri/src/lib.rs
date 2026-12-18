mod commands;

use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    eprintln!("[MG] run() старт: MetaGuard, tauri v{}", tauri::VERSION);
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            commands::open_file_dialog,
            commands::save_copy_as,
            commands::open_file_session,
            commands::open_companion_window,
            commands::get_current_file,
            commands::probe_document,
            commands::load_tags,
            commands::apply_changes
        ])
        .on_window_event(|window, event| {
            // Companion windows follow the main window's lifetime.
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
                let app = window.app_handle();
                for label in ["companion_main", "companion_sensitive", "companion_cleanup"] {
                    if let Some(w) = app.get_webview_window(label) {
                        let _ = w.close();
                    }
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("failed to run MetaGuard");
}
