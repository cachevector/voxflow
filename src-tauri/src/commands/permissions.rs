use crate::state::AppState;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

static PREPARATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static CANCEL_INSTALL: std::sync::LazyLock<std::sync::Arc<std::sync::atomic::AtomicBool>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));

#[tauri::command]
pub fn cancel_model_install() {
    CANCEL_INSTALL.store(true, std::sync::atomic::Ordering::Relaxed);
    voxflow_apple_speech::cancel_asset_preparation();
}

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
    pub fallback_model_loaded: bool,
    pub whisperkit_available: bool,
    pub ready: bool,
    pub preparation_required: bool,
}

#[derive(Debug, Serialize)]
pub struct PermissionStatus {
    pub accessibility_hint: String,
    pub accessibility_granted: bool,
    pub microphone_hint: String,
    pub microphone_authorization: i32,
    pub input_monitoring_hint: String,
    pub input_monitoring_granted: bool,
}

#[tauri::command]
pub fn get_permission_status() -> PermissionStatus {
    PermissionStatus {
        microphone_authorization: voxflow_apple_speech::microphone_authorization(),
        accessibility_hint: "System Settings → Privacy & Security → Device Control and Data Access (Accessibility on older macOS) — enable VoxFlow for the shortcut and paste.".into(),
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
    // Engine accessors block on the engine's own runtime, which panics when
    // called from an async worker; both must run on a blocking thread.
    let (settings, loaded) = tauri::async_runtime::spawn_blocking(move || {
        let engine = &settings_app.state::<AppState>().engine;
        (engine.get_settings(), engine.model_loaded())
    })
    .await
    .map_err(|error| error.to_string())?;
    let apple =
        voxflow_apple_speech::AppleSpeechEngine::capabilities(&settings.speech.preferred_locale)
            .await;
    let apple_ready = apple.available && apple.installed_locales.contains(&apple.selected_locale);
    let ready = match settings.speech.engine {
        voxflow_config::TranscriptionEnginePreference::Apple => apple_ready,
        voxflow_config::TranscriptionEnginePreference::WhisperKit => loaded,
        _ => loaded && voxflow_whisper::model_exists(&settings.speech.fallback_model_id),
    };
    Ok(SpeechCapabilities {
        ready,
        whisperkit_available: cfg!(feature = "whisperkit"),
        fallback_model_loaded: loaded,
        fallback_model_ready: voxflow_whisper::model_exists(&settings.speech.fallback_model_id),
        fallback_model_id: settings.speech.fallback_model_id,
        preparation_required: settings.speech.preparation_version < 1,
        apple,
    })
}

#[tauri::command]
pub async fn prepare_speech_models(app: AppHandle) -> Result<String, String> {
    let _guard = PREPARATION
        .try_lock()
        .map_err(|_| "Model installation is already running")?;
    CANCEL_INSTALL.store(false, std::sync::atomic::Ordering::Relaxed);
    let settings_app = app.clone();
    let settings = tauri::async_runtime::spawn_blocking(move || {
        settings_app.state::<AppState>().engine.get_settings()
    })
    .await
    .map_err(|error| error.to_string())?;
    if settings.speech.engine == voxflow_config::TranscriptionEnginePreference::WhisperKit {
        #[cfg(feature = "whisperkit")]
        {
            voxflow_apple_speech::whisperkit::prepare_controlled(
                &settings.speech.whisperkit_model_id,
                true,
                Some(CANCEL_INSTALL.clone()),
                None,
            )
            .await
            .map_err(|e| e.to_string())?;
            let save_app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let engine = &save_app.state::<AppState>().engine;
                engine
                    .activate_fallback_model()
                    .map_err(|e| e.to_string())?;
                let mut settings = engine.get_settings();
                settings.speech.preparation_version = 1;
                engine.save_settings(settings).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())??;
            return Ok("WhisperKit prepared locally".into());
        }
        #[cfg(not(feature = "whisperkit"))]
        return Err("This build does not include WhisperKit".into());
    }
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
        if settings.speech.engine == voxflow_config::TranscriptionEnginePreference::Apple {
            return Err(error.to_string());
        }
        tracing::warn!(
            "Apple speech asset preparation failed; Automatic mode will use Whisper: {error}"
        );
    }

    if settings.speech.engine == voxflow_config::TranscriptionEnginePreference::Apple {
        let save_app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let engine = &save_app.state::<AppState>().engine;
            engine.prewarm().map_err(|e| e.to_string())?;
            let mut settings = engine.get_settings();
            settings.speech.preparation_version = 1;
            engine.save_settings(settings).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())??;
        return Ok("Apple speech prepared locally".into());
    }
    if CANCEL_INSTALL.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("Model installation cancelled".into());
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
    let path = voxflow_whisper::ensure_model_downloaded_controlled(
        &model_id,
        Some(progress),
        Some(CANCEL_INSTALL.clone()),
    )
    .await
    .map_err(|error| error.to_string())?;
    let save_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = save_app.state::<AppState>();
        state
            .engine
            .activate_fallback_model()
            .map_err(|error| error.to_string())?;
        let mut settings = state.engine.get_settings();
        settings.speech.preparation_version = 1;
        state
            .engine
            .save_settings(settings)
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
pub fn complete_onboarding(app: AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let mut settings = state.engine.get_settings();
    if voxflow_apple_speech::microphone_authorization() != 1
        || !accessibility_granted()
        || state.engine.latest_result().is_none()
    {
        return Err("Grant permissions and complete a practice dictation first".into());
    }
    settings.onboarding_complete = true;
    state
        .engine
        .save_settings(settings)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn request_microphone() {
    if voxflow_apple_speech::microphone_authorization() >= 2 {
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")
            .spawn();
    } else {
        voxflow_apple_speech::request_microphone();
    }
}

#[tauri::command]
pub fn practice_start(app: AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let event = state.engine.start_practice();
    if event.state == voxflow_core::DictationState::Error {
        return Err(event
            .message
            .unwrap_or_else(|| "Could not start practice".into()));
    }
    let cap = state.engine.get_settings().session_cap_seconds.min(120);
    let generation = PRACTICE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let timer_app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(cap as u64)).await;
        if PRACTICE_GENERATION.load(std::sync::atomic::Ordering::SeqCst) == generation {
            let _ = tauri::async_runtime::spawn_blocking(move || {
                timer_app.state::<AppState>().engine.cancel_practice();
                let _ = timer_app.emit("speech://practice-expired", ());
            })
            .await;
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn practice_stop(app: AppHandle) -> Result<String, String> {
    PRACTICE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<AppState>()
            .engine
            .on_hotkey_up(None)
            .map(|result| result.text)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
pub struct InstalledModel {
    id: String,
    bytes: u64,
    active: bool,
}

#[tauri::command]
pub fn installed_models(app: AppHandle) -> Result<Vec<InstalledModel>, String> {
    let engine = &app.state::<AppState>().engine;
    let actual = engine.actual_model();
    let selected = engine.get_settings().speech.fallback_model_id;
    let mut models = Vec::new();
    for id in ["base.en", "small.en", "large-v3-turbo-q5_0"] {
        let path = voxflow_whisper::model_path_for_id(id).map_err(|e| e.to_string())?;
        if let Ok(metadata) = std::fs::metadata(path) {
            models.push(InstalledModel {
                id: id.into(),
                bytes: metadata.len(),
                active: id == actual || id == selected,
            });
        }
    }
    Ok(models)
}

#[tauri::command]
pub fn remove_model(app: AppHandle, model_id: String) -> Result<(), String> {
    let _guard = PREPARATION
        .try_lock()
        .map_err(|_| "Wait for model preparation to finish")?;
    let engine = &app.state::<AppState>().engine;
    if engine.has_active_jobs() || engine.current_state() == voxflow_core::DictationState::Listening
    {
        return Err("Finish or dismiss retained dictation before removing a model".into());
    }
    if model_id == engine.actual_model()
        || model_id == engine.get_settings().speech.fallback_model_id
    {
        return Err("Select and prepare a different model before removing this model".into());
    }
    if !["base.en", "small.en", "large-v3-turbo-q5_0"].contains(&model_id.as_str()) {
        return Err("Unknown model".into());
    }
    let path = voxflow_whisper::model_path_for_id(&model_id).map_err(|e| e.to_string())?;
    std::fs::remove_file(path).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_releases() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("https://github.com/cachevector/voxflow/releases")
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

static PRACTICE_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[tauri::command]
pub fn cancel_practice(state: tauri::State<'_, AppState>) {
    PRACTICE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    state.engine.cancel_practice();
}
