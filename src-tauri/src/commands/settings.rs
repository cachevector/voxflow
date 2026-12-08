use crate::state::AppState;
use tauri::{AppHandle, State};
use tauri_plugin_autostart::ManagerExt;
use voxflow_config::Settings;

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.engine.get_settings()
}

#[tauri::command]
pub async fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        use tauri::Manager;
        let state = app.state::<AppState>();
        voxflow_config::validate_settings(&settings).map_err(|error| error.to_string())?;
        let previous = state.engine.get_settings();
        let changes_engine = previous.speech.engine != settings.speech.engine
            || previous.speech.fallback_model_id != settings.speech.fallback_model_id
            || previous.speech.whisperkit_model_id != settings.speech.whisperkit_model_id;
        if changes_engine
            && (state.engine.has_active_jobs()
                || state.engine.current_state() == voxflow_core::DictationState::Listening)
        {
            return Err(
                "Finish or dismiss retained dictation before changing speech models".into(),
            );
        }
        sync_launch_at_login(&app, settings.launch_at_login)?;
        let binding = settings.hotkey.label.clone();
        if let Err(error) = state.engine.save_settings(settings) {
            let _ = sync_launch_at_login(&app, previous.launch_at_login);
            return Err(error.to_string());
        }
        #[cfg(target_os = "macos")]
        voxflow_platform::set_modifier_binding(&binding);
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Reconcile VoxFlow's saved preference with the operating system's login item.
///
/// Keeping this in the Rust shell makes the setting effective even when settings
/// are changed outside the webview and lets startup repair a missing launch agent.
pub fn sync_launch_at_login(app: &AppHandle, enabled: bool) -> Result<(), String> {
    let autolaunch = app.autolaunch();
    let currently_enabled = autolaunch.is_enabled().map_err(|e| e.to_string())?;

    match (enabled, currently_enabled) {
        (true, false) => autolaunch.enable().map_err(|e| e.to_string()),
        (false, true) => autolaunch.disable().map_err(|e| e.to_string()),
        _ => Ok(()),
    }
}
