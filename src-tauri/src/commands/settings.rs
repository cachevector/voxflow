use crate::state::AppState;
use tauri::{AppHandle, State};
use tauri_plugin_autostart::ManagerExt;
use voxflow_config::Settings;

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.engine.get_settings()
}

#[tauri::command]
pub fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> Result<(), String> {
    sync_launch_at_login(&app, settings.launch_at_login)?;
    state
        .engine
        .save_settings(settings)
        .map_err(|e| e.to_string())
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
