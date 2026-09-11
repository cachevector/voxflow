use crate::state::AppState;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

#[derive(Debug, Clone, Serialize)]
pub struct SpeechPreparationProgress {
    pub stage: String,
    pub fraction: f32,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct SpeechCapabilities {
    #[serde(flatten)]
    pub apple: voxflow_apple_speech::SpeechCapabilities,
    pub fallback_model_id: String,
    pub fallback_model_ready: bool,
    pub preparation_required: bool,
}

#[derive(Debug, Serialize)]
pub struct PermissionStatus {
    pub accessibility_hint: String,
    pub accessibility_granted: bool,
    pub microphone_hint: String,
    pub input_monitoring_hint: String,
    pub input_monitoring_granted: bool,
}

#[tauri::command]
pub fn get_permission_status() -> PermissionStatus {
    PermissionStatus {
        accessibility_hint: "System Settings → Privacy & Security → Accessibility — enable VoxFlow for global Option+Ctrl and paste.".into(),
        accessibility_granted: accessibility_granted(),
        microphone_hint: "System Settings → Privacy & Security → Microphone — enable VoxFlow.".into(),
        input_monitoring_hint: "System Settings → Privacy & Security → Input Monitoring — enable VoxFlow to learn a correction made immediately after dictation.".into(),
        input_monitoring_granted: input_monitoring_granted(),
    }
}

#[cfg(target_os = "macos")]
fn accessibility_granted() -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }
    unsafe { AXIsProcessTrusted() }
}

#[cfg(not(target_os = "macos"))]
fn accessibility_granted() -> bool {
    false
}

#[tauri::command]
pub fn open_input_monitoring_settings(app: AppHandle) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn input_monitoring_granted() -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightListenEventAccess() -> bool;
    }

    // This check does not request permission or begin input observation.
    unsafe { CGPreflightListenEventAccess() }
}

#[cfg(not(target_os = "macos"))]
fn input_monitoring_granted() -> bool {
    false
}

#[tauri::command]
pub fn open_accessibility_settings(app: AppHandle) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
    }
    Ok(())
}

#[tauri::command]
pub fn paste_text(app: AppHandle, text: String) -> Result<voxflow_insert::InsertResult, String> {
    let state = app.state::<AppState>();
    state.engine.paste_text(text).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn whisper_model_ready(app: AppHandle) -> bool {
    let state = app.state::<AppState>();
    state.engine.whisper_model_ready()
}

#[tauri::command]
pub async fn get_speech_capabilities(app: AppHandle) -> Result<SpeechCapabilities, String> {
    let settings_app = app.clone();
    let settings = tauri::async_runtime::spawn_blocking(move || {
        settings_app.state::<AppState>().engine.get_settings()
    })
    .await
    .map_err(|error| error.to_string())?;
    let apple =
        voxflow_apple_speech::AppleSpeechEngine::capabilities(&settings.speech.preferred_locale)
            .await;
    Ok(SpeechCapabilities {
        fallback_model_ready: voxflow_whisper::model_exists(&settings.speech.fallback_model_id),
        fallback_model_id: settings.speech.fallback_model_id,
        preparation_required: settings.speech.preparation_version < 1,
        apple,
    })
}

#[tauri::command]
pub async fn prepare_speech_models(app: AppHandle) -> Result<String, String> {
    let settings_app = app.clone();
    let settings = tauri::async_runtime::spawn_blocking(move || {
        settings_app.state::<AppState>().engine.get_settings()
    })
    .await
    .map_err(|error| error.to_string())?;
    let apple_app = app.clone();
    let _ = apple_app.emit(
        "speech://preparation-progress",
        SpeechPreparationProgress {
            stage: "apple_asset".into(),
            fraction: 0.0,
            downloaded_bytes: None,
            total_bytes: None,
            message: "Preparing Apple on-device speech…".into(),
        },
    );
    let progress_app = app.clone();
    if let Err(error) = voxflow_apple_speech::AppleSpeechEngine::prepare(
        &settings.speech.preferred_locale,
        move |fraction| {
            let _ = progress_app.emit(
                "speech://preparation-progress",
                SpeechPreparationProgress {
                    stage: "apple_asset".into(),
                    fraction,
                    downloaded_bytes: None,
                    total_bytes: None,
                    message: "Installing Apple speech asset…".into(),
                },
            );
        },
    )
    .await
    {
        tracing::warn!(
            "Apple speech asset preparation failed; Automatic mode will use Whisper: {error}"
        );
    }

    let download_app = app.clone();
    let model_id = settings.speech.fallback_model_id.clone();
    let progress = std::sync::Arc::new(move |downloaded, total| {
        let fraction = if total == 0 {
            0.0
        } else {
            downloaded as f32 / total as f32
        };
        let _ = download_app.emit(
            "speech://preparation-progress",
            SpeechPreparationProgress {
                stage: "whisper_download".into(),
                fraction,
                downloaded_bytes: Some(downloaded),
                total_bytes: Some(total),
                message: "Downloading verified Whisper fallback…".into(),
            },
        );
    });
    let path = voxflow_whisper::ensure_model_downloaded_with_progress(&model_id, Some(progress))
        .await
        .map_err(|error| error.to_string())?;
    let save_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = save_app.state::<AppState>();
        let mut settings = state.engine.get_settings();
        settings.speech.preparation_version = 1;
        state
            .engine
            .save_settings(settings)
            .map_err(|error| error.to_string())?;
        state
            .engine
            .activate_fallback_model()
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())??;
    let _ = app.emit(
        "speech://preparation-progress",
        SpeechPreparationProgress {
            stage: "complete".into(),
            fraction: 1.0,
            downloaded_bytes: None,
            total_bytes: None,
            message: "On-device transcription is ready.".into(),
        },
    );
    Ok(path.display().to_string())
}

#[tauri::command]
pub async fn download_whisper_model(app: AppHandle) -> Result<String, String> {
    // `get_settings`/`prewarm` use the engine's own runtime internally, so they
    // must not run on this async command's tokio worker.
    let settings_app = app.clone();
    let model_id = tauri::async_runtime::spawn_blocking(move || {
        settings_app
            .state::<AppState>()
            .engine
            .get_settings()
            .speech
            .fallback_model_id
    })
    .await
    .map_err(|e| e.to_string())?;

    let path = voxflow_whisper::ensure_model_downloaded(&model_id)
        .await
        .map_err(|e| e.to_string())?;

    tauri::async_runtime::spawn_blocking(move || {
        if let Err(e) = app.state::<AppState>().engine.activate_fallback_model() {
            tracing::warn!("prewarm after model download failed: {e}");
        }
    })
    .await
    .map_err(|e| e.to_string())?;

    Ok(path.display().to_string())
}

#[tauri::command]
pub fn complete_onboarding(app: AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let mut settings = state.engine.get_settings();
    settings.onboarding_complete = true;
    state
        .engine
        .save_settings(settings)
        .map_err(|e| e.to_string())
}
