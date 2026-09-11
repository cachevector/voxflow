use crate::events::{DictationState, StateEvent};
use crate::latency::LatencyTracker;
use anyhow::{Context, Result};
use chrono::Datelike;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use tracing::{info, warn};
use voxflow_apple_speech::AppleSpeechEngine;
use voxflow_audio::AudioCapture;
use voxflow_config::{
    DictionaryEntry, OutputMode, ProviderConfig, Settings, TranscriptionEnginePreference,
    VocabularySuggestionDismissal,
};
use voxflow_cost::{build_dashboard, cap_reached, MonthlyUsage, UsageRecord};
use voxflow_history::{new_entry, HistoryStore};
use voxflow_insert::{InsertResult, InsertionBridge};
use voxflow_provider::{
    apply_dictionary, apply_rules, apply_snippets, finalize_text, rewritten_output_is_safe,
    should_cloud_rewrite, system_prompt_for_mode, whisper_initial_prompt,
};
use voxflow_transcription::{
    FallbackReason, StageTimings, TranscriptionEngine, TranscriptionResult,
};
use voxflow_vad::{VoiceActivityDetector, SAMPLE_RATE};
use voxflow_whisper::WhisperEngine;

pub struct DictationResult {
    pub text: String,
    pub state: DictationState,
    pub insert_result: Option<InsertResult>,
    pub latency_ms: u64,
}

/// An exact phrase replacement inferred from a small, intentional history edit.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VocabularySuggestion {
    pub term: String,
    pub replacement: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryCorrectionResult {
    pub entry: voxflow_history::HistoryEntry,
    pub suggestion: Option<VocabularySuggestion>,
}

pub struct DictationPipeline {
    settings: Arc<RwLock<Settings>>,
    capture: Option<AudioCapture>,
    inserter: Arc<InsertionBridge>,
    whisper: Arc<WhisperEngine>,
    apple: Option<Arc<AppleSpeechEngine>>,
    apple_session_active: bool,
    history: HistoryStore,
    monthly_usage: MonthlyUsage,
    latency: LatencyTracker,
    state: DictationState,
}

impl DictationPipeline {
    pub fn new(
        settings: Settings,
        inserter: Arc<InsertionBridge>,
        whisper: Arc<WhisperEngine>,
    ) -> Result<Self> {
        let history = HistoryStore::open().context("open history")?;
        let mut monthly_usage = MonthlyUsage::current();
        let now = chrono::Local::now();
        if let Ok(Some(json)) = history.load_monthly_usage(now.month(), now.year()) {
            if let Ok(loaded) = serde_json::from_str(&json) {
                monthly_usage = loaded;
            }
        }

        let vocabulary: Vec<String> = settings
            .dictionary
            .iter()
            .flat_map(|entry| {
                [
                    entry.term.clone(),
                    entry.replacement.clone().unwrap_or_default(),
                ]
            })
            .filter(|term| !term.is_empty())
            .collect();
        let apple = AppleSpeechEngine::new(&settings.speech.preferred_locale, &vocabulary)
            .ok()
            .map(Arc::new);
        Ok(Self {
            settings: Arc::new(RwLock::new(settings)),
            capture: None,
            inserter,
            whisper,
            apple,
            apple_session_active: false,
            history,
            monthly_usage,
            latency: LatencyTracker::new(),
            state: DictationState::Idle,
        })
    }

    pub fn state(&self) -> DictationState {
        self.state
    }

    /// Current mic input level (0.0..1.0) for the live overlay waveform.
    /// Returns 0.0 when no capture is active.
    pub fn current_level(&self) -> f32 {
        self.capture
            .as_ref()
            .map(|c| c.current_level())
            .unwrap_or(0.0)
    }

    pub async fn prewarm(&mut self) -> Result<()> {
        let settings = self.settings.read().await.clone();
        let device = settings.microphone_device.clone();
        let capture = AudioCapture::prewarm(device.as_deref()).context("prewarm audio")?;
        self.capture = Some(capture);
        if settings.speech.prewarm_on_launch
            && voxflow_whisper::model_exists(self.whisper.model_id())
        {
            self.whisper
                .prewarm()
                .await
                .context("prewarm whisper model")?;
        }
        Ok(())
    }
    pub async fn start_listening(&mut self) -> StateEvent {
        self.latency.reset();
        self.latency.mark_hotkey_down();
        self.state = DictationState::Listening;

        if self
            .capture
            .as_ref()
            .is_some_and(|capture| !capture.is_healthy())
        {
            warn!("audio capture became unhealthy; reopening input stream");
            self.capture = None;
        }

        if self.capture.is_none() {
            let device = self.settings.read().await.microphone_device.clone();
            match AudioCapture::open(device.as_deref()) {
                Ok(c) => self.capture = Some(c),
                Err(e) => {
                    self.state = DictationState::Error;
                    return StateEvent::new(self.state, Some(format!("Microphone error: {e}")));
                }
            }
        }

        self.latency.mark_recording_start();
        self.latency.mark_bar_shown();
        if let Some(capture) = self.capture.as_ref() {
            self.apple_session_active = false;
            if !matches!(
                self.settings.read().await.speech.engine,
                TranscriptionEnginePreference::Whisper
            ) {
                if let Some(apple) = &self.apple {
                    if apple.start().is_ok() {
                        self.apple_session_active = true;
                        let apple = apple.clone();
                        capture.set_processed_audio_sink(Some(Arc::new(move |pcm| {
                            let _ = apple.push_pcm(pcm);
                        })));
                    }
                }
            }
            capture.begin_utterance();
        }
        StateEvent::new(self.state, None)
    }

    pub fn cancel_listening(&mut self) {
        if let Some(capture) = self.capture.as_ref() {
            capture.cancel_utterance();
            capture.set_processed_audio_sink(None);
        }
        if let Some(apple) = &self.apple {
            apple.cancel();
        }
        self.apple_session_active = false;
        self.state = DictationState::Idle;
    }

    pub async fn stop_and_process(
        &mut self,
        active_app_id: Option<String>,
    ) -> Result<(StateEvent, DictationResult)> {
        self.stop_and_process_with_completion(active_app_id, || {})
            .await
    }

    pub async fn stop_and_process_with_completion<F>(
        &mut self,
        active_app_id: Option<String>,
        on_insertion_complete: F,
    ) -> Result<(StateEvent, DictationResult)>
    where
        F: FnOnce() + Send + 'static,
    {
        self.stop_and_process_inner(active_app_id, on_insertion_complete)
            .await
    }

    fn error_result(&mut self, message: impl Into<String>) -> (StateEvent, DictationResult) {
        self.state = DictationState::Error;
        (
            StateEvent::new(self.state, Some(message.into())),
            DictationResult {
                text: String::new(),
                state: self.state,
                insert_result: None,
                latency_ms: 0,
            },
        )
    }

    async fn resolve_client(config: &ProviderConfig) -> voxflow_provider::OpenAiCompatibleClient {
        let secret = match &config.api_key_ref {
            Some(key_ref) => voxflow_secrets::get_secret(key_ref).ok().flatten(),
            None => None,
        };
        voxflow_provider::build_client(config, secret)
    }

    async fn stop_and_process_inner<F>(
        &mut self,
        active_app_id: Option<String>,
        on_insertion_complete: F,
    ) -> Result<(StateEvent, DictationResult)>
    where
        F: FnOnce() + Send + 'static,
    {
        self.latency.mark_hotkey_up();
        self.state = DictationState::Finalizing;

        let capture = self
            .capture
            .as_ref()
            .map(|capture| capture.finish_utterance())
            .unwrap_or_default();
        if let Some(audio) = self.capture.as_ref() {
            audio.set_processed_audio_sink(None);
        }
        let pcm_i16 = capture.pcm_i16;

        // Whisper returns "[BLANK_AUDIO]" for anything at room-noise level, which
        // is indistinguishable from a pipeline fault without the captured level.
        let capture_peak =
            pcm_i16.iter().fold(0i16, |m, &s| m.max(s.saturating_abs())) as f32 / i16::MAX as f32;
        info!(
            samples = pcm_i16.len(),
            peak = capture_peak,
            "captured utterance"
        );

        let mut vad = VoiceActivityDetector::default_detector();
        let trim = vad
            .trim_silence(&pcm_i16)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        self.latency.mark_vad_done();
        info!(trimmed_samples = trim.trimmed.len(), "vad trim complete");

        let settings = self.settings.read().await.clone();

        let output_mode = active_app_id
            .as_ref()
            .and_then(|id| {
                settings
                    .app_profiles
                    .iter()
                    .find(|p| &p.app_id == id)
                    .map(|p| p.output_mode)
            })
            .unwrap_or(OutputMode::Balanced);

        if trim.trimmed.is_empty() {
            return Ok(self.error_result("No speech detected — try speaking closer to the mic"));
        }

        self.state = DictationState::Transcribing;
        self.latency.mark_transcribe_start();

        let initial_prompt = whisper_initial_prompt(&settings.dictionary);
        let mut apple_candidate = None;
        let mut fallback_reason = None;
        if !matches!(
            settings.speech.engine,
            TranscriptionEnginePreference::Whisper
        ) {
            if self.apple_session_active {
                if let Some(apple) = &self.apple {
                    let started = Instant::now();
                    match tokio::time::timeout(Duration::from_millis(450), apple.finish()).await {
                        Ok(Ok(mut result)) => {
                            result.dropped_audio |= capture.dropped_audio;
                            result.timings.apple_finalize_ms =
                                Some(started.elapsed().as_millis() as u64);
                            fallback_reason = result.requires_fallback();
                            apple_candidate = Some(result);
                        }
                        Ok(Err(error)) => {
                            warn!("Apple transcription failed: {error}");
                            fallback_reason = Some(FallbackReason::AppleError);
                        }
                        Err(_) => {
                            apple.cancel();
                            fallback_reason = Some(FallbackReason::FinalizationTimeout);
                        }
                    }
                }
            } else {
                fallback_reason = Some(FallbackReason::AppleUnavailable);
            }
        } else {
            fallback_reason = Some(FallbackReason::ForcedWhisper);
        }
        self.apple_session_active = false;

        let apple_is_forced =
            matches!(settings.speech.engine, TranscriptionEnginePreference::Apple);
        let should_use_whisper = matches!(
            settings.speech.engine,
            TranscriptionEnginePreference::Whisper
        ) || (!apple_is_forced
            && (apple_candidate.is_none() || fallback_reason.is_some()));

        let mut transcription = apple_candidate.clone();
        if should_use_whisper {
            match self
                .whisper
                .transcribe_pcm_i16_detailed(&trim.trimmed, SAMPLE_RATE, Some(&initial_prompt))
                .await
            {
                Ok(output) => {
                    let valid = !output.text.trim().is_empty()
                        && output.mean_token_probability.unwrap_or(1.0) >= 0.55;
                    let whisper_result = TranscriptionResult {
                        text: output.text,
                        engine: TranscriptionEngine::Whisper,
                        model: self.whisper.model_id().into(),
                        locale: "en".into(),
                        confidence: output.mean_token_probability,
                        word_confidences: Vec::new(),
                        fallback_reason: fallback_reason.clone(),
                        dropped_audio: capture.dropped_audio,
                        timings: StageTimings {
                            whisper_greedy_ms: Some(output.greedy_ms),
                            whisper_beam_ms: output.beam_ms,
                            ..Default::default()
                        },
                    };
                    if valid
                        || transcription
                            .as_ref()
                            .is_none_or(|apple| apple.text.trim().is_empty())
                    {
                        transcription = Some(whisper_result);
                    }
                }
                Err(error) => {
                    warn!("Whisper fallback failed: {error}");
                }
            }
        }

        let Some(mut transcription) = transcription else {
            return Ok(self.error_result(if apple_is_forced {
                "Apple transcription failed; Apple-only mode does not use fallback"
            } else {
                "Transcription failed in both local engines"
            }));
        };
        if apple_is_forced && transcription.engine != TranscriptionEngine::Apple {
            return Ok(self.error_result("Apple transcription is unavailable"));
        }
        let raw_transcript = transcription.text.clone();

        self.latency.mark_transcribe_done();

        // Silence transcribes to non-speech markers, which are stripped to
        // nothing upstream — surface that as "no speech" instead of pasting.
        if raw_transcript.trim().is_empty() {
            return Ok(self.error_result("No speech detected — check the mic is picking you up"));
        }

        let estimated_usd = 0.0_f32;
        let provider_id = match transcription.engine {
            TranscriptionEngine::Apple => "apple-speech",
            TranscriptionEngine::Whisper => "local-whisper",
        }
        .to_string();
        let model = transcription.model.clone();
        let is_self_hosted = true;

        let local_cleanup_started = Instant::now();
        let mut transcript_text = apply_rules(&raw_transcript, output_mode);
        transcript_text = apply_snippets(&transcript_text, &settings.snippets);
        transcript_text = apply_dictionary(&transcript_text, &settings.dictionary);
        transcript_text = finalize_text(&transcript_text, output_mode);
        transcription.timings.local_cleanup_ms = local_cleanup_started.elapsed().as_millis() as u64;

        let cloud_disabled = active_app_id.as_ref().is_some_and(|id| {
            settings
                .app_profiles
                .iter()
                .any(|profile| &profile.app_id == id && profile.disable_cloud)
        });
        let rewrite_key_available =
            settings
                .rewrite_provider
                .api_key_ref
                .as_ref()
                .is_some_and(|key_ref| {
                    voxflow_secrets::get_secret(key_ref)
                        .ok()
                        .flatten()
                        .is_some()
                });
        if should_cloud_rewrite(settings.rewrite_policy, output_mode, &transcript_text)
            && !cloud_disabled
            && rewrite_key_available
            && !self.cap_reached(&settings)
        {
            self.state = DictationState::Cleaning;
            let rewrite_client = Self::resolve_client(&settings.rewrite_provider).await;
            let system_prompt =
                system_prompt_for_mode(output_mode, &settings.rewrite_prompt, &settings.dictionary);
            let cleanup_started = Instant::now();
            match tokio::time::timeout(
                Duration::from_millis(900),
                rewrite_client.chat_rewrite(
                    &transcript_text,
                    &system_prompt,
                    &settings.rewrite_provider.model,
                ),
            )
            .await
            {
                Ok(Ok(rewritten))
                    if rewritten_output_is_safe(
                        &transcript_text,
                        &rewritten,
                        output_mode,
                        &settings.dictionary,
                    ) =>
                {
                    transcript_text = rewritten;
                    transcription.timings.cloud_cleanup_ms =
                        Some(cleanup_started.elapsed().as_millis() as u64);
                }
                Ok(Ok(_)) => warn!("unsafe rewrite rejected, keeping local transcript"),
                Ok(Err(error)) => warn!("rewrite failed: {error}"),
                Err(_) => warn!("rewrite timed out after 900 ms"),
            }
        }

        // The rewrite model is given vocabulary context, but a confirmed exact
        // user replacement must win if the model changes it back.
        transcript_text = apply_dictionary(&transcript_text, &settings.dictionary);

        // Final sentence-level cleanup: capitalization, terminal punctuation,
        // question detection, and a trailing space between dictations. Runs
        // after the (optional) AI rewrite so it also cleans up local-only output
        // and normalizes the AI result's spacing.
        transcript_text = finalize_text(&transcript_text, output_mode);

        self.state = DictationState::Inserting;
        self.latency.mark_insert_start();

        let insert_result = match self
            .inserter
            .insert_with_dispatch(
                &transcript_text,
                settings.clipboard_restore,
                on_insertion_complete,
            )
            .await
        {
            Ok(r) => {
                self.state = DictationState::Done;
                r
            }
            Err(e) => {
                warn!("insert failed: {e}, copying to clipboard");
                let _ = self.inserter.copy_only(&transcript_text).await;
                self.state = DictationState::Copied;
                voxflow_insert::InsertResult {
                    success: false,
                    method: voxflow_insert::InsertMethod::CopyOnly,
                    restored_clipboard: false,
                }
            }
        };
        self.latency.mark_insert_done();
        let report = self.latency.report();
        transcription.timings.capture_ms = report.capture_ms.unwrap_or(0);
        transcription.timings.vad_ms = report.end_to_vad_ms.unwrap_or(0);
        transcription.timings.insertion_ms = report.insert_ms.unwrap_or(0);
        transcription.timings.total_after_key_up_ms = report.total_after_key_up_ms.unwrap_or(0);
        info!(?report, "dictation latency");

        if settings.privacy.save_history {
            let mut entry = new_entry(
                raw_transcript.trim().to_string(),
                transcript_text.trim().to_string(),
                &provider_id,
                &model,
                trim.raw_duration_secs,
                trim.trimmed_duration_secs,
                active_app_id.clone(),
                estimated_usd,
            );
            entry.engine = match transcription.engine {
                TranscriptionEngine::Apple => "apple".into(),
                TranscriptionEngine::Whisper => "whisper".into(),
            };
            entry.locale = Some(transcription.locale.clone());
            entry.confidence = transcription.confidence;
            entry.fallback_reason = transcription
                .fallback_reason
                .as_ref()
                .map(|reason| format!("{reason:?}"));
            entry.metrics_json =
                serde_json::to_string(&transcription.timings).unwrap_or_else(|_| "{}".into());
            let _ = self.history.insert(&entry);
            let _ = self.history.enforce_limit(settings.max_history_entries());
        }

        self.monthly_usage.add_record(UsageRecord {
            date: chrono::Local::now().date_naive(),
            duration_raw_secs: trim.raw_duration_secs,
            duration_billable_secs: trim.trimmed_duration_secs,
            provider: provider_id.clone(),
            model: model.clone(),
            estimated_usd,
            was_self_hosted: is_self_hosted,
        });

        let now = chrono::Local::now();
        let _ = self.history.save_monthly_usage(
            now.month(),
            now.year(),
            &serde_json::to_string(&self.monthly_usage)?,
        );

        let latency_ms = report.total_after_key_up_ms.unwrap_or(0);
        let event = StateEvent {
            session_id: 0,
            state: self.state,
            ui_state: self.state.into(),
            message: None,
            transcript_preview: Some(transcript_text.chars().take(80).collect()),
        };

        Ok((
            event,
            DictationResult {
                text: transcript_text,
                state: self.state,
                insert_result: Some(insert_result),
                latency_ms,
            },
        ))
    }

    pub async fn settings(&self) -> Settings {
        self.settings.read().await.clone()
    }

    pub async fn update_settings(&mut self, settings: Settings) -> Result<()> {
        voxflow_config::save_settings(&settings)?;
        let vocabulary: Vec<String> = settings
            .dictionary
            .iter()
            .flat_map(|entry| {
                [
                    entry.term.clone(),
                    entry.replacement.clone().unwrap_or_default(),
                ]
            })
            .filter(|term| !term.is_empty())
            .collect();
        self.apple = AppleSpeechEngine::new(&settings.speech.preferred_locale, &vocabulary)
            .ok()
            .map(Arc::new);
        if settings.speech.fallback_model_id != self.whisper.model_id()
            && voxflow_whisper::model_exists(&settings.speech.fallback_model_id)
        {
            self.whisper = Arc::new(WhisperEngine::new(
                settings.speech.fallback_model_id.clone(),
            ));
        }
        *self.settings.write().await = settings;
        Ok(())
    }

    pub async fn activate_fallback_model(&mut self) -> Result<()> {
        let model_id = self.settings.read().await.speech.fallback_model_id.clone();
        let engine = Arc::new(WhisperEngine::new(model_id));
        engine
            .prewarm()
            .await
            .context("prewarm prepared fallback")?;
        self.whisper = engine;
        Ok(())
    }

    pub async fn correct_history_entry(
        &mut self,
        id: &str,
        corrected_text: &str,
    ) -> Result<HistoryCorrectionResult> {
        let corrected_text = corrected_text.trim();
        if corrected_text.is_empty() {
            anyhow::bail!("corrected text cannot be empty");
        }

        let entry = self
            .history
            .get(id)?
            .ok_or_else(|| anyhow::anyhow!("history entry not found"))?;
        let settings = self.settings.read().await.clone();
        let suggestion = vocabulary_suggestion(&entry.text, corrected_text).filter(|candidate| {
            !settings.dictionary.iter().any(|entry| {
                entry.term.eq_ignore_ascii_case(&candidate.term)
                    && entry
                        .replacement
                        .as_deref()
                        .is_some_and(|value| value.eq_ignore_ascii_case(&candidate.replacement))
            }) && !settings
                .vocabulary_suggestion_dismissals
                .iter()
                .any(|dismissal| {
                    dismissal.term.eq_ignore_ascii_case(&candidate.term)
                        && dismissal
                            .replacement
                            .eq_ignore_ascii_case(&candidate.replacement)
                })
        });
        self.history.update_text(id, corrected_text)?;
        self.inserter
            .copy_only(corrected_text)
            .await
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;

        Ok(HistoryCorrectionResult {
            entry: voxflow_history::HistoryEntry {
                text: corrected_text.to_string(),
                corrected_text: Some(corrected_text.to_string()),
                ..entry
            },
            suggestion,
        })
    }

    /// Returns a vocabulary suggestion for an externally observed, short-lived
    /// edit session. The caller owns the platform-specific observation; core
    /// only applies the same conservative eligibility and suppression rules as
    /// the History correction flow.
    pub async fn vocabulary_suggestion_for_edit(
        &self,
        original: &str,
        corrected: &str,
    ) -> Option<VocabularySuggestion> {
        let settings = self.settings.read().await;
        vocabulary_suggestion(original, corrected).filter(|candidate| {
            !settings.dictionary.iter().any(|entry| {
                entry.term.eq_ignore_ascii_case(&candidate.term)
                    && entry
                        .replacement
                        .as_deref()
                        .is_some_and(|value| value.eq_ignore_ascii_case(&candidate.replacement))
            }) && !settings
                .vocabulary_suggestion_dismissals
                .iter()
                .any(|dismissal| {
                    dismissal.term.eq_ignore_ascii_case(&candidate.term)
                        && dismissal
                            .replacement
                            .eq_ignore_ascii_case(&candidate.replacement)
                })
        })
    }

    pub async fn accept_vocabulary_suggestion(
        &mut self,
        suggestion: VocabularySuggestion,
    ) -> Result<()> {
        let term = suggestion.term.trim();
        let replacement = suggestion.replacement.trim();
        if !is_valid_vocabulary_phrase(term) || !is_valid_vocabulary_phrase(replacement) {
            anyhow::bail!("invalid vocabulary suggestion");
        }

        let mut settings = self.settings.read().await.clone();
        let duplicate = settings.dictionary.iter().any(|entry| {
            entry.term.eq_ignore_ascii_case(term)
                && entry
                    .replacement
                    .as_deref()
                    .is_some_and(|value| value.eq_ignore_ascii_case(replacement))
        });
        if !duplicate {
            settings.dictionary.push(DictionaryEntry {
                term: term.to_string(),
                replacement: Some(replacement.to_string()),
            });
        }
        settings
            .vocabulary_suggestion_dismissals
            .retain(|dismissal| {
                !(dismissal.term.eq_ignore_ascii_case(term)
                    && dismissal.replacement.eq_ignore_ascii_case(replacement))
            });
        voxflow_config::save_settings(&settings)?;
        *self.settings.write().await = settings;
        Ok(())
    }

    pub async fn dismiss_vocabulary_suggestion(
        &mut self,
        suggestion: VocabularySuggestion,
    ) -> Result<()> {
        let term = suggestion.term.trim();
        let replacement = suggestion.replacement.trim();
        if term.is_empty() || replacement.is_empty() {
            anyhow::bail!("invalid vocabulary suggestion");
        }

        let mut settings = self.settings.read().await.clone();
        let exists = settings
            .vocabulary_suggestion_dismissals
            .iter()
            .any(|dismissal| {
                dismissal.term.eq_ignore_ascii_case(term)
                    && dismissal.replacement.eq_ignore_ascii_case(replacement)
            });
        if !exists {
            settings
                .vocabulary_suggestion_dismissals
                .push(VocabularySuggestionDismissal {
                    term: term.to_string(),
                    replacement: replacement.to_string(),
                });
            // Retain the most recent dismissals without letting a settings file
            // grow unbounded from one-off edits.
            const MAX_DISMISSALS: usize = 100;
            if settings.vocabulary_suggestion_dismissals.len() > MAX_DISMISSALS {
                let excess = settings.vocabulary_suggestion_dismissals.len() - MAX_DISMISSALS;
                settings.vocabulary_suggestion_dismissals.drain(0..excess);
            }
            voxflow_config::save_settings(&settings)?;
            *self.settings.write().await = settings;
        }
        Ok(())
    }

    pub async fn restore_vocabulary_suggestion(
        &mut self,
        suggestion: VocabularySuggestion,
    ) -> Result<()> {
        let mut settings = self.settings.read().await.clone();
        let before = settings.vocabulary_suggestion_dismissals.len();
        settings
            .vocabulary_suggestion_dismissals
            .retain(|dismissal| {
                !(dismissal.term.eq_ignore_ascii_case(&suggestion.term)
                    && dismissal
                        .replacement
                        .eq_ignore_ascii_case(&suggestion.replacement))
            });
        if settings.vocabulary_suggestion_dismissals.len() != before {
            voxflow_config::save_settings(&settings)?;
            *self.settings.write().await = settings;
        }
        Ok(())
    }

    pub fn cost_dashboard(&self, settings: &Settings) -> voxflow_cost::CostDashboard {
        build_dashboard(
            &self.monthly_usage,
            "On-device",
            &settings.speech.fallback_model_id,
            settings.cost_control.monthly_minute_cap,
            settings.cost_control.monthly_spend_cap_usd,
            &settings.cost_control.warn_at_percent,
        )
    }

    pub fn cap_reached(&self, settings: &Settings) -> bool {
        cap_reached(
            &self.monthly_usage,
            settings.cost_control.monthly_minute_cap,
            settings.cost_control.monthly_spend_cap_usd,
        )
    }

    pub fn list_history(&self, limit: u32) -> Result<Vec<voxflow_history::HistoryEntry>> {
        Ok(self.history.list(limit)?)
    }

    pub fn export_history_json(&self, limit: u32) -> Result<String> {
        Ok(self.history.export_json(limit)?)
    }

    pub fn export_history_csv(&self, limit: u32) -> Result<String> {
        Ok(self.history.export_csv(limit)?)
    }

    pub async fn paste_text(&self, text: &str) -> Result<InsertResult> {
        let settings = self.settings.read().await.clone();
        self.inserter
            .insert(text, settings.clipboard_restore)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
}

fn vocabulary_suggestion(original: &str, corrected: &str) -> Option<VocabularySuggestion> {
    let original_words: Vec<&str> = original.split_whitespace().collect();
    let corrected_words: Vec<&str> = corrected.split_whitespace().collect();
    if original_words.is_empty() || corrected_words.is_empty() {
        return None;
    }

    let mut prefix = 0;
    while prefix < original_words.len()
        && prefix < corrected_words.len()
        && comparable_word(original_words[prefix]) == comparable_word(corrected_words[prefix])
    {
        prefix += 1;
    }

    let mut original_end = original_words.len();
    let mut corrected_end = corrected_words.len();
    while original_end > prefix
        && corrected_end > prefix
        && comparable_word(original_words[original_end - 1])
            == comparable_word(corrected_words[corrected_end - 1])
    {
        original_end -= 1;
        corrected_end -= 1;
    }

    let term = phrase_without_edge_punctuation(&original_words[prefix..original_end]);
    let replacement = phrase_without_edge_punctuation(&corrected_words[prefix..corrected_end]);
    // A complete multi-word rewrite has no unchanged context proving this was
    // a spelling fix rather than normal editing. Only learn whole-utterance
    // replacements when both sides are a single token.
    let replaces_entire_utterance = prefix == 0
        && original_end == original_words.len()
        && corrected_end == corrected_words.len();
    if !is_valid_vocabulary_phrase(&term)
        || !is_valid_vocabulary_phrase(&replacement)
        || comparable_word(&term) == comparable_word(&replacement)
        || !looks_vocabulary_like(&term, &replacement)
        || (replaces_entire_utterance && (original_words.len() != 1 || corrected_words.len() != 1))
    {
        return None;
    }

    Some(VocabularySuggestion { term, replacement })
}

fn comparable_word(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

fn phrase_without_edge_punctuation(words: &[&str]) -> String {
    words
        .iter()
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_valid_vocabulary_phrase(phrase: &str) -> bool {
    let words: Vec<&str> = phrase.split_whitespace().collect();
    !words.is_empty()
        && words.len() <= 4
        && phrase.chars().count() <= 48
        && phrase
            .chars()
            .all(|c| c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' || c == '.')
        && phrase.chars().any(|c| c.is_alphanumeric())
}

fn looks_vocabulary_like(term: &str, replacement: &str) -> bool {
    term.chars()
        .chain(replacement.chars())
        .any(|c| c.is_uppercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'))
}

#[cfg(test)]
mod correction_tests {
    use super::*;

    #[test]
    fn suggests_a_small_distinctive_phrase_replacement() {
        assert_eq!(
            vocabulary_suggestion(
                "I want to submit this app for Shipper10.",
                "I want to submit this app for Shipaton."
            ),
            Some(VocabularySuggestion {
                term: "Shipper10".into(),
                replacement: "Shipaton".into(),
            })
        );
    }

    #[test]
    fn ignores_punctuation_and_sentence_rewrites() {
        assert!(vocabulary_suggestion("Hello world", "Hello, world!").is_none());
        assert!(vocabulary_suggestion("Ship it today", "Please submit this tomorrow").is_none());
    }

    #[test]
    fn ignores_common_word_replacements() {
        assert!(vocabulary_suggestion("I went home", "I go home").is_none());
    }
}
