//! Opt-in, bounded observation of the just-inserted range, never a whole field.
#[cfg(target_os = "macos")]
pub fn begin(app: tauri::AppHandle, inserted: String, blocklist: Vec<String>) {
    use tauri::Manager;
    use voxflow_apple_speech::{capture_focus, focused_range};
    if inserted.trim().is_empty() || inserted.encode_utf16().count() > 512 {
        return;
    }
    let focus = capture_focus();
    if focus.secure || !focus.editable || blocklist.contains(&focus.bundle_id) {
        return;
    }
    let Some(cursor) = focus.selection_location else {
        return;
    };
    let length = inserted.encode_utf16().count() as i64;
    let start = cursor - length;
    if start < 0
        || focused_range(start, length).as_deref().map(str::trim_end) != Some(inserted.trim_end())
    {
        return;
    }
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let mut previous = None;
        while std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let now = capture_focus();
            if now.secure
                || now.pid != focus.pid
                || now.window != focus.window
                || now.element != focus.element
            {
                return;
            }
            let Some(end) = now.selection_location else {
                return;
            };
            if now.selection_length != Some(0) || end <= start || end - start > 512 {
                return;
            }
            let Some(text) = focused_range(start, end - start) else {
                return;
            };
            if text.trim_end() == inserted.trim_end() {
                continue;
            }
            if previous.as_deref() != Some(text.as_str()) {
                previous = Some(text);
                continue;
            }
            let Some(suggestion) = app
                .state::<crate::state::AppState>()
                .engine
                .vocabulary_suggestion_for_edit(inserted.clone(), text)
            else {
                return;
            };
            crate::windows::show_overlay(&app);
            crate::edit_learning_shortcuts::show(&app, suggestion);
            return;
        }
    });
}
#[cfg(not(target_os = "macos"))]
pub fn begin(_app: tauri::AppHandle, _inserted: String, _blocklist: Vec<String>) {}
