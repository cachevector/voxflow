//! Application commands are scoped as well as plugin capabilities.
pub fn allowed(window: &str, command: &str, url: &str, development: bool) -> bool {
    let local = url.starts_with("tauri://localhost/")
        || url.starts_with("http://tauri.localhost/")
        || url.starts_with("https://tauri.localhost/")
        || (development
            && (url.starts_with("http://localhost:1420/")
                || url.starts_with("http://127.0.0.1:1420/")));
    local
        && match window {
            "main" => true,
            "overlay" => matches!(
                command,
                "respond_to_edit_learning_suggestion" | "cancel_current" | "overlay_frame_shown"
            ),
            _ => false,
        }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_pages_and_overlay_cannot_modify_settings_or_storage() {
        assert!(allowed(
            "main",
            "save_settings",
            "tauri://localhost/index.html",
            false
        ));
        assert!(!allowed(
            "main",
            "save_settings",
            "https://example.com/",
            false
        ));
        assert!(!allowed(
            "main",
            "save_settings",
            "tauri://localhost.evil/index.html",
            false
        ));
        assert!(!allowed(
            "overlay",
            "clear_history",
            "tauri://localhost/overlay.html",
            false
        ));
        assert!(allowed(
            "overlay",
            "cancel_current",
            "tauri://localhost/overlay.html",
            false
        ));
        assert!(!allowed(
            "other",
            "cancel_current",
            "tauri://localhost/overlay.html",
            false
        ));
        assert!(!allowed(
            "main",
            "save_settings",
            "http://localhost:1420/",
            false
        ));
        assert!(allowed(
            "main",
            "save_settings",
            "http://localhost:1420/",
            true
        ));
    }
}
