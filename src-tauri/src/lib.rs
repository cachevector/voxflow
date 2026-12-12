mod commands;
mod edit_learning;
mod edit_learning_shortcuts;
mod events;
mod hotkey_listener;
mod ipc;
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

            engine.start_maintenance();
            let needs_setup = !engine.get_settings().onboarding_complete;
            if needs_setup {
                windows::show_main(app.handle());
            }
            let warm_engine = engine.clone();
            std::thread::spawn(move || {
                if let Err(error) = warm_engine.prewarm() {
                    tracing::warn!("Speech preparation failed: {error}");
                }
            });

            hotkey_listener::spawn(app.handle().clone());
            tray::build(app.handle())?;

            Ok(())
        })
        .invoke_handler({
            let handler: Box<dyn Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync> =
                Box::new(tauri::generate_handler![
                    commands::settings::get_settings,
                    commands::settings::save_settings,
                    commands::history::list_history,
                    commands::history::clear_history,
                    commands::history::latest_result,
                    commands::history::retry_last,
                    commands::history::cancel_current,
                    commands::history::overlay_frame_shown,
                    commands::history::dismiss_latest_result,
                    commands::history::diagnostics,
                    commands::history::export_history_json,
                    commands::history::export_history_csv,
                    commands::history::correct_history_entry,
                    commands::history::accept_vocabulary_suggestion,
                    commands::history::dismiss_vocabulary_suggestion,
                    commands::history::restore_vocabulary_suggestion,
                    commands::history::respond_to_edit_learning_suggestion,
                    commands::audio::list_audio_devices,
                    commands::permissions::get_permission_status,
                    commands::permissions::installed_models,
                    commands::permissions::remove_model,
                    commands::permissions::open_releases,
                    commands::permissions::request_microphone,
                    commands::permissions::practice_start,
                    commands::permissions::practice_stop,
                    commands::permissions::cancel_practice,
                    commands::permissions::open_accessibility_settings,
                    commands::permissions::open_input_monitoring_settings,
                    commands::permissions::paste_text,
                    commands::permissions::whisper_model_ready,
                    commands::permissions::cancel_model_install,
                    commands::permissions::get_speech_capabilities,
                    commands::permissions::prepare_speech_models,
                    commands::permissions::complete_onboarding,
                ]);
            move |invoke: tauri::ipc::Invoke<tauri::Wry>| {
                let window = invoke.message.webview();
                let url = window.url().map(|url| url.to_string()).unwrap_or_default();
                if !ipc::allowed(
                    window.label(),
                    invoke.message.command(),
                    &url,
                    cfg!(debug_assertions),
                ) {
                    tracing::warn!(
                        window = window.label(),
                        command = invoke.message.command(),
                        url = %url,
                        "rejected IPC command"
                    );
                    invoke
                        .resolver
                        .reject("Command is not available to this window or origin");
                    true
                } else {
                    handler(invoke)
                }
            }
        })
        .on_window_event(|window, event| {
            // Closing Settings must only hide it: tray "Open Settings…" and Dock
            // reopen both look the window up by label, and a destroyed window
            // would leave them silently doing nothing until relaunch.
            if window.label() == windows::MAIN_LABEL {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building voxflow")
        .run(|app, event| {
            // Clicking the Dock icon, or launching VoxFlow from Finder/Spotlight
            // while it is already running, delivers Reopen to this instance
            // instead of starting a second process.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                windows::show_main(app);
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app, event);
        });
}
