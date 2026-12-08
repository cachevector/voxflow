//! Shared recognition path used by interactive dictation and corpus replay.
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant};
use voxflow_apple_speech::AppleSpeechEngine;
use voxflow_transcription::{
    FallbackReason, StageTimings, TranscriptionEngine, TranscriptionResult,
};
use voxflow_whisper::WhisperEngine;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SpeechBackend {
    Automatic,
    Apple,
    Whisper,
    #[serde(rename = "whisperkit")]
    WhisperKit,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SpeechContext {
    pub locale: String,
    pub prompt: String,
    pub vocabulary: Vec<String>,
    pub whisperkit_model: String,
}

pub struct LocalSpeechSession {
    backend: SpeechBackend,
    context: SpeechContext,
    whisper: Arc<WhisperEngine>,
    apple: Option<AppleSpeechEngine>,
}

impl LocalSpeechSession {
    pub fn start(
        backend: SpeechBackend,
        context: SpeechContext,
        whisper: Arc<WhisperEngine>,
    ) -> Result<Self> {
        if backend == SpeechBackend::WhisperKit && !cfg!(feature = "whisperkit") {
            bail!("This build does not include WhisperKit; select an available local engine");
        }
        let apple = if matches!(backend, SpeechBackend::Apple | SpeechBackend::Automatic) {
            match AppleSpeechEngine::new(&context.locale, &context.vocabulary).and_then(|engine| {
                engine.start()?;
                Ok(engine)
            }) {
                Ok(engine) => Some(engine),
                Err(error) if backend == SpeechBackend::Apple => return Err(error.into()),
                Err(_) => None,
            }
        } else {
            None
        };
        Ok(Self {
            backend,
            context,
            whisper,
            apple,
        })
    }

    pub fn push_audio(&self, audio: &[i16]) -> Result<()> {
        if let Some(engine) = &self.apple {
            engine.push_pcm(audio)?;
        }
        Ok(())
    }

    pub fn cancel(&self) {
        if let Some(engine) = &self.apple {
            engine.cancel();
        }
    }

    pub async fn finish(&self, audio: &[i16]) -> Result<TranscriptionResult> {
        let mut timings = StageTimings::default();
        let mut reason = None;
        if matches!(
            self.backend,
            SpeechBackend::Apple | SpeechBackend::Automatic
        ) {
            if let Some(engine) = &self.apple {
                let started = Instant::now();
                let result = tokio::time::timeout(Duration::from_secs(10), engine.finish()).await;
                timings.apple_finalize_ms = Some(started.elapsed().as_millis() as u64);
                match result {
                    Ok(Ok(mut result))
                        if !result.dropped_audio && !result.text.trim().is_empty() =>
                    {
                        result.timings = timings;
                        return Ok(result);
                    }
                    Ok(Ok(_)) => reason = Some(FallbackReason::EmptyResult),
                    Ok(Err(_)) => reason = Some(FallbackReason::AppleError),
                    Err(_) => {
                        engine.cancel();
                        reason = Some(FallbackReason::FinalizationTimeout);
                    }
                }
            } else {
                reason = Some(FallbackReason::AppleUnavailable);
            }
            if self.backend == SpeechBackend::Apple {
                bail!("Apple speech could not complete this recording; retry or select an installed local engine");
            }
        }
        // All backends share this conservative inference copy. Raw capture is
        // retained separately, and streaming Apple receives the untrimmed audio.
        let vad_started = Instant::now();
        let prepared =
            voxflow_vad::VoiceActivityDetector::default_detector().trim_silence(audio)?;
        timings.vad_ms = vad_started.elapsed().as_millis() as u64;
        if self.backend == SpeechBackend::WhisperKit {
            #[cfg(all(feature = "whisperkit", target_os = "macos"))]
            {
                let started = Instant::now();
                let text = voxflow_apple_speech::whisperkit::transcribe(
                    &self.context.whisperkit_model,
                    &self.context.prompt,
                    &prepared.trimmed,
                )
                .await?;
                timings.whisper_greedy_ms = Some(started.elapsed().as_millis() as u64);
                return Ok(TranscriptionResult {
                    text: voxflow_whisper::strip_non_speech_markers(&text),
                    engine: TranscriptionEngine::WhisperKit,
                    model: self.context.whisperkit_model.clone(),
                    locale: self.context.locale.clone(),
                    confidence: None,
                    word_confidences: vec![],
                    fallback_reason: None,
                    dropped_audio: false,
                    timings,
                });
            }
            #[cfg(not(all(feature = "whisperkit", target_os = "macos")))]
            bail!("Build the benchmark with --features whisperkit to evaluate WhisperKit");
        }
        let output = self
            .whisper
            .transcribe_pcm_i16_detailed(&prepared.trimmed, 16_000, Some(&self.context.prompt))
            .await?;
        timings.whisper_greedy_ms = Some(output.greedy_ms);
        timings.whisper_beam_ms = output.beam_ms;
        Ok(TranscriptionResult {
            text: output.text,
            engine: TranscriptionEngine::Whisper,
            model: self.whisper.model_id().into(),
            locale: self.context.locale.clone(),
            confidence: output.mean_token_probability,
            word_confidences: vec![],
            fallback_reason: reason,
            dropped_audio: false,
            timings,
        })
    }
}
