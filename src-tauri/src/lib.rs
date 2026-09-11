mod commands;
mod edit_learning;
mod edit_learning_shortcuts;
mod events;
mod hotkey_listener;
mod state;
mod tray;
mod windows;

use state::AppState;
use std::sync::Arc;
use tauri::Manager;
use voxflow_core::DictationEngine;
use voxflow_insert::{ClipboardPasteInserter, InsertionBridge};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt::init();

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            crate::windows::show_main(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_positioner::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(|app| {
            let settings = voxflow_config::load_settings().unwrap_or_default();
            if let Err(e) =
                commands::settings::sync_launch_at_login(app.handle(), settings.launch_at_login)
            {
                tracing::warn!("failed to synchronize launch-at-login setting: {e}");
            }
            if let Some(legacy_key) = voxflow_config::legacy_plaintext_openai_key() {
                if let Err(e) = voxflow_secrets::set_secret("transcription", &legacy_key) {
                    tracing::warn!("failed to migrate legacy API key into keychain: {e}");
                }
            }

            let inserter = Arc::new(InsertionBridge::new(Box::new(
                ClipboardPasteInserter::default(),
            )));
            let engine = Arc::new(
                DictationEngine::new(settings, inserter).expect("failed to start dictation engine"),
            );
            app.manage(AppState {
                engine: engine.clone(),
                edit_learning_suggestion: parking_lot::Mutex::new(None),
                edit_learning_revision: std::sync::atomic::AtomicU64::new(0),
            });

            if let Err(e) = engine.prewarm() {
                tracing::warn!("prewarm failed (mic/model may download on first dictation): {e}");
            }

            hotkey_listener::spawn(app.handle().clone());
            tray::build(app.handle())?;

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::settings::get_settings,
            commands::settings::save_settings,
            commands::secrets::set_provider_key,
            commands::secrets::delete_provider_key,
            commands::cost::get_cost_dashboard,
            commands::history::list_history,
            commands::history::export_history_json,
            commands::history::export_history_csv,
            commands::history::correct_history_entry,
            commands::history::accept_vocabulary_suggestion,
            commands::history::dismiss_vocabulary_suggestion,
            commands::history::restore_vocabulary_suggestion,
            commands::history::respond_to_edit_learning_suggestion,
            commands::audio::list_audio_devices,
            commands::permissions::get_permission_status,
            commands::permissions::open_accessibility_settings,
            commands::permissions::open_input_monitoring_settings,
            commands::permissions::paste_text,
            commands::permissions::whisper_model_ready,
            commands::permissions::download_whisper_model,
            commands::permissions::get_speech_capabilities,
            commands::permissions::prepare_speech_models,
            commands::permissions::complete_onboarding,
        ])
        .run(tauri::generate_context!())
        .expect("error while running voxflow");
}
