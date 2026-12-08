use crate::model::model_path_for_id;
use parking_lot::Mutex;
use std::path::Path;
#[cfg(target_os = "macos")]
use std::sync::Once;
use std::time::Instant;
use thiserror::Error;
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

#[derive(Debug, Error)]
pub enum WhisperError {
    #[error("model: {0}")]
    Model(String),
    #[error("inference: {0}")]
    Inference(String),
    #[error("empty audio")]
    EmptyAudio,
}

struct LoadedWhisper {
    state: WhisperState,
    _context: WhisperContext,
}

pub struct WhisperEngine {
    model_id: String,
    context: Mutex<Option<LoadedWhisper>>,
}

#[derive(Debug, Clone)]
pub struct WhisperOutput {
    pub text: String,
    pub mean_token_probability: Option<f32>,
    pub used_beam_retry: bool,
    pub greedy_ms: u64,
    pub beam_ms: Option<u64>,
}

impl WhisperEngine {
    pub fn new(model_id: impl Into<String>) -> Self {
        // whisper.cpp debug logs can contain decoded tokens. Disable its native
        // logging before creating any model; app diagnostics are structured.
        whisper_rs::install_logging_hooks();
        configure_metal_runtime();
        Self {
            model_id: model_id.into(),
            context: Mutex::new(None),
        }
    }

    pub fn model_id(&self) -> &str {
        &self.model_id
    }

    pub fn is_loaded(&self) -> bool {
        self.context.lock().is_some()
    }

    pub async fn prewarm(&self) -> Result<(), WhisperError> {
        let path =
            model_path_for_id(&self.model_id).map_err(|e| WhisperError::Model(e.to_string()))?;
        if !path.is_file() {
            return Err(WhisperError::Model(
                "Install the model in Settings first".into(),
            ));
        }
        crate::model::verify_model(&path, &self.model_id)
            .await
            .map_err(|e| WhisperError::Model(e.to_string()))?;
        self.load_from_path(&path)
    }

    fn load_from_path(&self, path: &Path) -> Result<(), WhisperError> {
        let mut ctx_guard = self.context.lock();
        if ctx_guard.is_some() {
            return Ok(());
        }
        let mut context_params = WhisperContextParameters::default();
        context_params.flash_attn(true);
        let ctx = WhisperContext::new_with_params(
            path.to_str()
                .ok_or_else(|| WhisperError::Model("invalid model path".into()))?,
            context_params,
        )
        .map_err(|e| WhisperError::Model(e.to_string()))?;
        let mut state = ctx
            .create_state()
            .map_err(|e| WhisperError::Inference(e.to_string()))?;
        // Allocate and compile inference kernels before reporting readiness.
        let _ = decode(
            &mut state,
            &vec![0.0; 16_000],
            None,
            SamplingStrategy::Greedy { best_of: 1 },
        )?;
        *ctx_guard = Some(LoadedWhisper {
            state,
            _context: ctx,
        });
        Ok(())
    }

    pub async fn transcribe_pcm_i16(
        &self,
        pcm_i16: &[i16],
        sample_rate: u32,
        initial_prompt: Option<&str>,
    ) -> Result<String, WhisperError> {
        self.transcribe_pcm_i16_detailed(pcm_i16, sample_rate, initial_prompt)
            .await
            .map(|output| output.text)
    }

    pub async fn transcribe_pcm_i16_detailed(
        &self,
        pcm_i16: &[i16],
        sample_rate: u32,
        initial_prompt: Option<&str>,
    ) -> Result<WhisperOutput, WhisperError> {
        if sample_rate != 16_000 {
            return Err(WhisperError::Inference(
                "Expected preprocessed 16 kHz mono PCM".into(),
            ));
        }
        if pcm_i16.is_empty() {
            return Err(WhisperError::EmptyAudio);
        }

        let path = if self.context.lock().is_none() {
            let path = model_path_for_id(&self.model_id)
                .map_err(|e| WhisperError::Model(e.to_string()))?;
            if !path.is_file() {
                return Err(WhisperError::Model(
                    "Prepare the speech model in Settings before recording".into(),
                ));
            }
            path
        } else {
            model_path_for_id(&self.model_id).map_err(|e| WhisperError::Model(e.to_string()))?
        };
        if self.context.lock().is_none() {
            crate::model::verify_model(&path, &self.model_id)
                .await
                .map_err(|e| WhisperError::Model(e.to_string()))?;
        }
        self.load_from_path(&path)?;

        let audio_f32: Vec<f32> = pcm_i16.iter().map(|&s| s as f32 / 32768.0).collect();
        let mut loaded = self.context.lock();
        let loaded = loaded
            .as_mut()
            .ok_or_else(|| WhisperError::Model("context not loaded".into()))?;
        let greedy_started = Instant::now();
        let mut greedy = decode(
            &mut loaded.state,
            &audio_f32,
            initial_prompt,
            SamplingStrategy::Greedy { best_of: 1 },
        )?;
        greedy.greedy_ms = greedy_started.elapsed().as_millis() as u64;
        // Production dictation performs one decode. Confidence-triggered full
        // reruns have no corpus evidence and cause unpredictable tail latency.
        Ok(greedy)
    }
}

#[cfg(target_os = "macos")]
fn configure_metal_runtime() {
    static CONFIGURE: Once = Once::new();
    CONFIGURE.call_once(|| {
        // whisper.cpp's current residency-set teardown can abort the process on
        // macOS. This keeps Metal acceleration enabled while opting out of only
        // that optional resource-management path.
        std::env::set_var("GGML_METAL_NO_RESIDENCY", "1");
    });
}

#[cfg(not(target_os = "macos"))]
fn configure_metal_runtime() {}

fn decode(
    state: &mut WhisperState,
    audio_f32: &[f32],
    initial_prompt: Option<&str>,
    strategy: SamplingStrategy,
) -> Result<WhisperOutput, WhisperError> {
    let mut params = FullParams::new(strategy);
    params.set_n_threads(num_cpus());
    params.set_translate(false);
    params.set_language(Some("en"));
    params.set_no_context(true);
    params.set_temperature(0.0);
    params.set_suppress_nst(true);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_no_timestamps(audio_f32.len() <= 30 * 16_000);
    if let Some(prompt) = initial_prompt.filter(|p| !p.is_empty()) {
        params.set_initial_prompt(prompt);
    }

    state
        .full(params, audio_f32)
        .map_err(|e| WhisperError::Inference(e.to_string()))?;

    // Whisper emits one segment per utterance chunk, each normally carrying a
    // leading space (" Hello there." / " How are you?"). Each segment is
    // trimmed and rejoined with exactly one space — trimming without
    // re-adding the separator is what used to glue sentences together as
    // "Hello there.How are you?".
    let mut text = String::new();
    let mut probabilities = Vec::new();
    for segment in state.as_iter() {
        if let Ok(segment_text) = segment.to_str() {
            let segment_text = segment_text.trim();
            if segment_text.is_empty() {
                continue;
            }
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(segment_text);
        }
        for token_index in 0..segment.n_tokens() {
            if let Some(token) = segment.get_token(token_index) {
                let token_text = token.to_str_lossy().unwrap_or_default();
                if !token_text.starts_with("<|") {
                    probabilities.push(token.token_probability());
                }
            }
        }
    }
    let mean_token_probability = (!probabilities.is_empty())
        .then(|| probabilities.iter().copied().sum::<f32>() / probabilities.len() as f32);
    Ok(WhisperOutput {
        text: strip_non_speech_markers(text.trim()),
        mean_token_probability,
        used_beam_retry: false,
        greedy_ms: 0,
        beam_ms: None,
    })
}

/// Parenthesised sound events Whisper emits when it hears no speech.
const NON_SPEECH_HINTS: &[&str] = &[
    "blank_audio",
    "silence",
    "music",
    "applause",
    "laughter",
    "laughs",
    "inaudible",
    "noise",
    "beep",
    "static",
    "coughs",
    "sighs",
    "clears throat",
];

/// Whisper annotates non-speech audio inline — `[BLANK_AUDIO]`, `[ Silence ]`,
/// `(upbeat music)`. Pasting those into the user's document is never correct.
///
/// Square brackets are always annotations: dictated speech does not produce
/// them. Parentheses are only dropped when the content looks like a sound
/// event, since "(see figure 3)" is plausible dictation.
pub fn strip_non_speech_markers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(start) = rest.find(['[', '(']) {
        let open = rest.as_bytes()[start] as char;
        let close = if open == '[' { ']' } else { ')' };

        let Some(end) = rest[start..].find(close).map(|i| start + i) else {
            break;
        };

        let inner = rest[start + 1..end].trim().to_lowercase();
        let drop = NON_SPEECH_HINTS.iter().any(|hint| inner == *hint)
            || ["upbeat music", "music playing", "background noise"].contains(&inner.as_str());

        out.push_str(&rest[..start]);
        if !drop {
            out.push_str(&rest[start..=end]);
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);

    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod marker_tests {
    use super::strip_non_speech_markers;

    #[test]
    fn drops_blank_audio_sentinel() {
        assert_eq!(strip_non_speech_markers("[BLANK_AUDIO]"), "");
        assert_eq!(strip_non_speech_markers("[ Silence ]"), "");
    }

    #[test]
    fn drops_markers_mixed_with_speech() {
        assert_eq!(
            strip_non_speech_markers("[BLANK_AUDIO] hello there [MUSIC]"),
            "hello there"
        );
        assert_eq!(
            strip_non_speech_markers("hi (upbeat music) there"),
            "hi there"
        );
    }

    #[test]
    fn keeps_ordinary_parenthetical_speech() {
        assert_eq!(
            strip_non_speech_markers("check the value (see figure 3) first"),
            "check the value (see figure 3) first"
        );
    }

    #[test]
    fn joined_segments_keep_sentence_spacing() {
        // Mirrors the segment-join loop in transcribe_pcm_i16: Whisper hands back
        // segments with leading spaces, and they must not be glued together.
        let segments = [" Hello there.", " How are you?"];
        let mut text = String::new();
        for segment in segments {
            let segment = segment.trim();
            if segment.is_empty() {
                continue;
            }
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(segment);
        }
        assert_eq!(text, "Hello there. How are you?");
    }

    #[test]
    fn leaves_plain_speech_untouched() {
        assert_eq!(
            strip_non_speech_markers("let's try again"),
            "let's try again"
        );
    }

    #[test]
    fn tolerates_unclosed_bracket() {
        assert_eq!(strip_non_speech_markers("hello [oops"), "hello [oops");
        assert_eq!(
            strip_non_speech_markers("use array[index] and (music theory)"),
            "use array[index] and (music theory)"
        );
    }
}

fn num_cpus() -> i32 {
    #[cfg(target_os = "macos")]
    if let Ok(output) = std::process::Command::new("sysctl")
        .args(["-n", "hw.perflevel0.physicalcpu"])
        .output()
    {
        if let Ok(value) = String::from_utf8(output.stdout) {
            if let Ok(cores) = value.trim().parse::<i32>() {
                return cores.clamp(1, 8);
            }
        }
    }
    std::thread::available_parallelism()
        .map(|n| n.get() as i32)
        .unwrap_or(4)
        .clamp(1, 8)
}

#[cfg(test)]
mod input_tests {
    use super::*;
    #[tokio::test]
    async fn rejects_unprocessed_audio_before_loading_any_model() {
        let engine = WhisperEngine::new("large-v3-turbo-q5_0");
        assert!(matches!(
            engine.transcribe_pcm_i16(&[1, 2, 3], 48_000, None).await,
            Err(WhisperError::Inference(_))
        ));
        assert!(!engine.is_loaded());
    }
}
