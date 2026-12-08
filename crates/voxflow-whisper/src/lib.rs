#[cfg(feature = "coreml-assets")]
mod assets;
#[cfg(feature = "coreml-assets")]
pub use assets::prepare_whisperkit_assets;
mod engine;
mod model;

pub use engine::{strip_non_speech_markers, WhisperEngine, WhisperError, WhisperOutput};
pub use model::{
    default_model_filename, ensure_model_downloaded, ensure_model_downloaded_controlled,
    ensure_model_downloaded_with_progress, model_exists, model_path_for_id, DownloadProgress,
    TURBO_MODEL_BYTES, TURBO_MODEL_ID, TURBO_MODEL_SHA256,
};
