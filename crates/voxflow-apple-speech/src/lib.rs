use serde::{Deserialize, Serialize};
use thiserror::Error;
use voxflow_transcription::TranscriptionResult;

#[derive(Debug, Error)]
pub enum AppleSpeechError {
    #[error("Apple SpeechAnalyzer is unavailable on this platform")]
    Unavailable,
    #[error("Apple speech error: {0}")]
    Engine(String),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SpeechCapabilities {
    pub available: bool,
    pub selected_locale: String,
    pub supported_english_locales: Vec<String>,
    pub installed_locales: Vec<String>,
    pub downloadable_locales: Vec<String>,
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::ptr::NonNull;
    use tokio::sync::oneshot;

    type JsonCallback = extern "C" fn(*mut c_void, *const c_char);
    type ProgressCallback = extern "C" fn(*mut c_void, f64);

    unsafe extern "C" {
        fn vf_apple_speech_create(
            locale: *const c_char,
            vocabulary_json: *const c_char,
        ) -> *mut c_void;
        fn vf_apple_speech_destroy(handle: *mut c_void);
        fn vf_apple_speech_start(handle: *mut c_void) -> i32;
        fn vf_apple_speech_push_pcm(handle: *mut c_void, samples: *const i16, count: usize) -> i32;
        fn vf_apple_speech_finish(
            handle: *mut c_void,
            context: *mut c_void,
            callback: JsonCallback,
        );
        fn vf_apple_speech_cancel(handle: *mut c_void);
        fn vf_apple_speech_capabilities(
            locale: *const c_char,
            context: *mut c_void,
            callback: JsonCallback,
        );
        fn vf_apple_speech_prepare(
            locale: *const c_char,
            progress_context: *mut c_void,
            progress: ProgressCallback,
            completion_context: *mut c_void,
            callback: JsonCallback,
        );
        fn vf_apple_speech_free_string(value: *mut c_char);
    }

    pub struct AppleSpeechEngine {
        handle: NonNull<c_void>,
    }
    unsafe impl Send for AppleSpeechEngine {}
    unsafe impl Sync for AppleSpeechEngine {}

    impl AppleSpeechEngine {
        pub fn new(locale: &str, vocabulary: &[String]) -> Result<Self, AppleSpeechError> {
            let locale = CString::new(locale)
                .map_err(|error| AppleSpeechError::Engine(error.to_string()))?;
            let vocabulary = CString::new(
                serde_json::to_string(vocabulary)
                    .map_err(|error| AppleSpeechError::Engine(error.to_string()))?,
            )
            .map_err(|error| AppleSpeechError::Engine(error.to_string()))?;
            let handle = unsafe { vf_apple_speech_create(locale.as_ptr(), vocabulary.as_ptr()) };
            Ok(Self {
                handle: NonNull::new(handle).ok_or(AppleSpeechError::Unavailable)?,
            })
        }

        pub async fn capabilities(preferred_locale: &str) -> SpeechCapabilities {
            let locale = CString::new(preferred_locale).unwrap_or_default();
            let json = invoke_json(|context, callback| unsafe {
                vf_apple_speech_capabilities(locale.as_ptr(), context, callback)
            })
            .await;
            json.ok()
                .and_then(|json| serde_json::from_str(&json).ok())
                .unwrap_or_default()
        }

        pub async fn prepare<F>(locale: &str, progress: F) -> Result<(), AppleSpeechError>
        where
            F: Fn(f32) + Send + Sync + 'static,
        {
            let locale = CString::new(locale)
                .map_err(|error| AppleSpeechError::Engine(error.to_string()))?;
            let progress: Box<Box<dyn Fn(f32) + Send + Sync>> = Box::new(Box::new(progress));
            let progress_context = Box::into_raw(progress) as usize;
            let result = invoke_json(|context, callback| unsafe {
                vf_apple_speech_prepare(
                    locale.as_ptr(),
                    progress_context as *mut c_void,
                    progress_callback,
                    callback_context(context),
                    callback,
                )
            })
            .await;
            unsafe {
                drop(Box::from_raw(
                    progress_context as *mut Box<dyn Fn(f32) + Send + Sync>,
                ));
            }
            let json = result?;
            let value: serde_json::Value = serde_json::from_str(&json)
                .map_err(|error| AppleSpeechError::Engine(error.to_string()))?;
            if value.get("ok").and_then(|value| value.as_bool()) == Some(true) {
                Ok(())
            } else {
                Err(AppleSpeechError::Engine(
                    value
                        .get("error")
                        .and_then(|value| value.as_str())
                        .unwrap_or("asset installation failed")
                        .into(),
                ))
            }
        }

        pub fn start(&self) -> Result<(), AppleSpeechError> {
            status(unsafe { vf_apple_speech_start(self.handle.as_ptr()) })
        }
        pub fn push_pcm(&self, pcm: &[i16]) -> Result<(), AppleSpeechError> {
            status(unsafe {
                vf_apple_speech_push_pcm(self.handle.as_ptr(), pcm.as_ptr(), pcm.len())
            })
        }
        pub async fn finish(&self) -> Result<TranscriptionResult, AppleSpeechError> {
            let handle = self.handle.as_ptr();
            let json = invoke_json(|context, callback| unsafe {
                vf_apple_speech_finish(handle, context, callback)
            })
            .await?;
            let value: serde_json::Value = serde_json::from_str(&json)
                .map_err(|error| AppleSpeechError::Engine(error.to_string()))?;
            if let Some(error) = value.get("error").and_then(|value| value.as_str()) {
                return Err(AppleSpeechError::Engine(error.into()));
            }
            serde_json::from_value(value)
                .map_err(|error| AppleSpeechError::Engine(error.to_string()))
        }
        pub fn cancel(&self) {
            unsafe { vf_apple_speech_cancel(self.handle.as_ptr()) }
        }
    }

    impl Drop for AppleSpeechEngine {
        fn drop(&mut self) {
            unsafe { vf_apple_speech_destroy(self.handle.as_ptr()) }
        }
    }

    fn status(value: i32) -> Result<(), AppleSpeechError> {
        if value == 0 {
            Ok(())
        } else {
            Err(AppleSpeechError::Engine(format!("status {value}")))
        }
    }
    fn callback_context(context: *mut c_void) -> *mut c_void {
        context
    }

    async fn invoke_json(
        start: impl FnOnce(*mut c_void, JsonCallback),
    ) -> Result<String, AppleSpeechError> {
        let (sender, receiver) = oneshot::channel::<String>();
        let context = Box::into_raw(Box::new(sender)).cast::<c_void>();
        start(context, json_callback);
        receiver
            .await
            .map_err(|_| AppleSpeechError::Engine("Swift callback closed".into()))
    }

    extern "C" fn json_callback(context: *mut c_void, json: *const c_char) {
        let sender = unsafe { Box::from_raw(context.cast::<oneshot::Sender<String>>()) };
        let value = if json.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(json) }
                .to_string_lossy()
                .into_owned()
        };
        if !json.is_null() {
            unsafe { vf_apple_speech_free_string(json.cast_mut()) };
        }
        let _ = sender.send(value);
    }

    extern "C" fn progress_callback(context: *mut c_void, value: f64) {
        if context.is_null() {
            return;
        }
        let callback = unsafe { &*context.cast::<Box<dyn Fn(f32) + Send + Sync>>() };
        callback(value as f32);
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::*;
    #[derive(Default)]
    pub struct AppleSpeechEngine;
    impl AppleSpeechEngine {
        pub fn new(_locale: &str, _vocabulary: &[String]) -> Result<Self, AppleSpeechError> {
            Err(AppleSpeechError::Unavailable)
        }
        pub async fn capabilities(_preferred_locale: &str) -> SpeechCapabilities {
            SpeechCapabilities::default()
        }
        pub async fn prepare<F>(_locale: &str, _progress: F) -> Result<(), AppleSpeechError>
        where
            F: Fn(f32) + Send + Sync + 'static,
        {
            Err(AppleSpeechError::Unavailable)
        }
        pub fn start(&self) -> Result<(), AppleSpeechError> {
            Err(AppleSpeechError::Unavailable)
        }
        pub fn push_pcm(&self, _pcm: &[i16]) -> Result<(), AppleSpeechError> {
            Err(AppleSpeechError::Unavailable)
        }
        pub async fn finish(&self) -> Result<TranscriptionResult, AppleSpeechError> {
            Err(AppleSpeechError::Unavailable)
        }
        pub fn cancel(&self) {}
    }
}

pub use platform::AppleSpeechEngine;

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn capabilities_only_expose_english_locales() {
        let capabilities = AppleSpeechEngine::capabilities("en-US").await;
        assert!(capabilities.available);
        assert!(capabilities
            .supported_english_locales
            .iter()
            .all(|locale| locale.to_lowercase().starts_with("en-")));
    }

    #[test]
    fn repeated_session_ownership_is_safe() {
        for _ in 0..10 {
            let engine = AppleSpeechEngine::new("en-US", &[]).unwrap();
            drop(engine);
        }
    }

    #[tokio::test]
    async fn accepts_streamed_int16_pcm_without_trapping() {
        let engine = AppleSpeechEngine::new("en-US", &[]).unwrap();
        engine.start().unwrap();
        let frame = vec![0_i16; 480];
        for _ in 0..10 {
            engine.push_pcm(&frame).unwrap();
        }
        let result = tokio::time::timeout(std::time::Duration::from_secs(10), engine.finish())
            .await
            .expect("Apple speech finalization timed out");
        assert!(result.is_ok(), "Apple speech returned {result:?}");
    }
}
