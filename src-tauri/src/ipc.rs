//! Application commands are scoped as well as plugin capabilities.
pub fn allowed(window: &str, command: &str, url: &str, development: bool) -> bool {
    local_origin(url, development)
        && match window {
            "main" => true,
            "overlay" => matches!(
                command,
                "respond_to_edit_learning_suggestion" | "cancel_current" | "overlay_frame_shown"
            ),
            _ => false,
        }
}

/// Compares the parsed origin rather than a string prefix: WebKit reports the
/// bundled page as `tauri://localhost` with no path, and a prefix check cannot
/// accept that without also accepting `tauri://localhost.evil`.
fn local_origin(url: &str, development: bool) -> bool {
    let Ok(url) = tauri::Url::parse(url) else {
        return false;
    };
    if url.username() != "" || url.password().is_some() {
        return false;
    }
    let host = url.host_str();
    match url.scheme() {
        "tauri" => host == Some("localhost") && url.port().is_none(),
        "http" | "https" if host == Some("tauri.localhost") => url.port().is_none(),
        "http" if development => {
            matches!(host, Some("localhost") | Some("127.0.0.1")) && url.port() == Some(1420)
        }
        _ => false,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_the_bundled_origin_as_webkit_reports_it() {
        for url in [
            "tauri://localhost",
            "tauri://localhost/",
            "tauri://localhost/index.html",
            "http://tauri.localhost/index.html",
            "https://tauri.localhost",
        ] {
            assert!(allowed("main", "get_settings", url, false), "{url}");
        }
        for url in [
            "tauri://localhost.evil",
            "tauri://localhost:8080/",
            "tauri://user@localhost/",
            "https://tauri.localhost.evil/",
            "http://localhost:1421/",
            "not a url",
            "",
        ] {
            assert!(!allowed("main", "get_settings", url, false), "{url}");
        }
    }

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
