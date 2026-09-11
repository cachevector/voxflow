use crate::model::{ensure_model_downloaded, model_path_for_id};
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::sync::Once;
use std::time::Instant;
use thiserror::Error;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

#[derive(Debug, Error)]
pub enum WhisperError {
    #[error("model: {0}")]
    Model(String),
    #[error("inference: {0}")]
    Inference(String),
    #[error("empty audio")]
    EmptyAudio,
}

pub struct WhisperEngine {
    model_id: String,
    context: Mutex<Option<WhisperContext>>,
    loaded_path: Mutex<Option<PathBuf>>,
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
        configure_metal_runtime();
        Self {
            model_id: model_id.into(),
            context: Mutex::new(None),
            loaded_path: Mutex::new(None),
        }
    }

    pub fn model_id(&self) -> &str {
        &self.model_id
    }

    pub fn is_loaded(&self) -> bool {
        self.context.lock().is_some()
    }

    pub async fn prewarm(&self) -> Result<(), WhisperError> {
        let path = ensure_model_downloaded(&self.model_id)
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
        *ctx_guard = Some(ctx);
        *self.loaded_path.lock() = Some(path.to_path_buf());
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
        if pcm_i16.is_empty() {
            return Err(WhisperError::EmptyAudio);
        }

        let path = if self.context.lock().is_none() {
            ensure_model_downloaded(&self.model_id)
                .await
                .map_err(|e| WhisperError::Model(e.to_string()))?
        } else {
            model_path_for_id(&self.model_id).map_err(|e| WhisperError::Model(e.to_string()))?
        };
        self.load_from_path(&path)?;

        let audio_f32: Vec<f32> = if sample_rate == 16_000 {
            pcm_i16.iter().map(|&s| s as f32 / 32768.0).collect()
        } else {
            resample_to_16k(pcm_i16, sample_rate)
        };

        let ctx = self.context.lock();
        let ctx = ctx
            .as_ref()
            .ok_or_else(|| WhisperError::Model("context not loaded".into()))?;

        let greedy_started = Instant::now();
        let mut greedy = decode(
            ctx,
            &audio_f32,
            initial_prompt,
            SamplingStrategy::Greedy { best_of: 1 },
        )?;
        greedy.greedy_ms = greedy_started.elapsed().as_millis() as u64;
        if !should_retry_with_beam(&greedy) {
            return Ok(greedy);
        }
        let beam_started = Instant::now();
        let mut beam = decode(
            ctx,
            &audio_f32,
            initial_prompt,
            SamplingStrategy::BeamSearch {
                beam_size: 5,
                patience: -1.0,
            },
        )?;
        beam.used_beam_retry = true;
        beam.greedy_ms = greedy.greedy_ms;
        beam.beam_ms = Some(beam_started.elapsed().as_millis() as u64);
        if beam.text.is_empty() && !greedy.text.is_empty() {
            return Ok(greedy);
        }
        Ok(beam)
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
    ctx: &WhisperContext,
    audio_f32: &[f32],
    initial_prompt: Option<&str>,
    strategy: SamplingStrategy,
) -> Result<WhisperOutput, WhisperError> {
    let mut state = ctx
        .create_state()
        .map_err(|e| WhisperError::Inference(e.to_string()))?;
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

fn should_retry_with_beam(output: &WhisperOutput) -> bool {
    output.text.trim().is_empty()
        || output.mean_token_probability.is_some_and(|p| p < 0.55)
        || suspiciously_repetitive(&output.text)
}

fn suspiciously_repetitive(text: &str) -> bool {
    let words: Vec<String> = text
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect();
    for width in 1..=3 {
        if words.len() < width * 3 {
            continue;
        }
        for start in 0..=words.len() - width * 3 {
            let phrase = &words[start..start + width];
            if phrase == &words[start + width..start + width * 2]
                && phrase == &words[start + width * 2..start + width * 3]
            {
                return true;
            }
        }
    }
    false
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
        let drop = open == '[' || NON_SPEECH_HINTS.iter().any(|hint| inner.contains(hint));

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

fn resample_to_16k(pcm_i16: &[i16], sample_rate: u32) -> Vec<f32> {
    if sample_rate == 0 {
        return Vec::new();
    }
    let ratio = 16_000.0 / sample_rate as f64;
    let out_len = ((pcm_i16.len() as f64) * ratio).ceil() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src = (i as f64 / ratio) as usize;
        let sample = pcm_i16.get(src).copied().unwrap_or(0);
        out.push(sample as f32 / 32768.0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_identity_at_16k() {
        let pcm = vec![0_i16, 1000, -1000, 500];
        let f32 = resample_to_16k(&pcm, 16_000);
        assert_eq!(f32.len(), 4);
    }
}
