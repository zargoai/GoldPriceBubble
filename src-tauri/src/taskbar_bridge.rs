// Adapt shared taskbar operations to Tauri 2 webview windows.
use serde::Serialize;
pub use tauri::AppHandle as TaskbarApp;

pub trait TaskbarManager {
    fn emit_all<T: Serialize + Clone>(&self, event: &str, payload: T) -> tauri::Result<()>;
    fn get_window(&self, label: &str) -> Option<tauri::WebviewWindow>;
}
impl TaskbarManager for TaskbarApp {
    fn emit_all<T: Serialize + Clone>(&self, event: &str, payload: T) -> tauri::Result<()> {
        tauri::Emitter::emit(self, event, payload)
    }
    fn get_window(&self, label: &str) -> Option<tauri::WebviewWindow> {
        tauri::Manager::get_webview_window(self, label)
    }
}
