use crate::state::AppState;
use tauri::State;
use voxflow_core::{HistoryCorrectionResult, VocabularySuggestion};
use voxflow_history::HistoryEntry;

#[tauri::command]
pub fn list_history(state: State<'_, AppState>, limit: u32) -> Result<Vec<HistoryEntry>, String> {
    state.engine.list_history(limit).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn export_history_json(state: State<'_, AppState>, limit: u32) -> Result<String, String> {
    state
        .engine
        .export_history_json(limit)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn export_history_csv(state: State<'_, AppState>, limit: u32) -> Result<String, String> {
    state
        .engine
        .export_history_csv(limit)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn correct_history_entry(
    state: State<'_, AppState>,
    id: String,
    corrected_text: String,
) -> Result<HistoryCorrectionResult, String> {
    state
        .engine
        .correct_history_entry(id, corrected_text)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn accept_vocabulary_suggestion(
    state: State<'_, AppState>,
    suggestion: VocabularySuggestion,
) -> Result<(), String> {
    state
        .engine
        .accept_vocabulary_suggestion(suggestion)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn dismiss_vocabulary_suggestion(
    state: State<'_, AppState>,
    suggestion: VocabularySuggestion,
) -> Result<(), String> {
    state
        .engine
        .dismiss_vocabulary_suggestion(suggestion)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn restore_vocabulary_suggestion(
    state: State<'_, AppState>,
    suggestion: VocabularySuggestion,
) -> Result<(), String> {
    state
        .engine
        .restore_vocabulary_suggestion(suggestion)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn respond_to_edit_learning_suggestion(
    app: tauri::AppHandle,
    accepted: bool,
) -> Result<(), String> {
    crate::edit_learning_shortcuts::respond(&app, accepted);
    Ok(())
}

#[tauri::command]
pub fn clear_history(state: State<'_, AppState>) -> Result<(), String> {
    state.engine.clear_history().map_err(|e| e.to_string())
}
#[tauri::command]
pub fn latest_result(state: State<'_, AppState>) -> Option<String> {
    state.engine.latest_result()
}
#[tauri::command]
pub fn dismiss_latest_result(state: State<'_, AppState>) {
    state.engine.dismiss_latest_result();
}
#[tauri::command]
pub fn diagnostics(state: State<'_, AppState>) -> serde_json::Value {
    let settings = state.engine.get_settings();
    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"), "platform": std::env::consts::OS,
        "architecture": std::env::consts::ARCH, "settings_schema": settings.schema_version,
        "engine": settings.speech.engine, "model": settings.speech.fallback_model_id,
        "model_installed": state.engine.whisper_model_ready(), "offline": true,
        "microphone_authorization": voxflow_apple_speech::microphone_authorization()
    })
}

#[tauri::command]
pub async fn retry_last(app: tauri::AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || crate::hotkey_listener::retry_last(&app))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub fn cancel_current(app: tauri::AppHandle) {
    crate::hotkey_listener::cancel_user_dictation(&app);
}

#[tauri::command]
pub fn overlay_frame_shown(app: tauri::AppHandle, session_id: u64) {
    crate::hotkey_listener::mark_overlay_shown(&app, session_id);
}
