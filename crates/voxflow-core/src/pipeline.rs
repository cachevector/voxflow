use crate::events::{DictationState, StateEvent};
use crate::latency::LatencyTracker;
use crate::speech::{LocalSpeechSession, SpeechBackend, SpeechContext};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::RwLock;
use tracing::{info, warn};
use voxflow_audio::AudioCapture;
use voxflow_config::{
    DictionaryEntry, OutputMode, Settings, TranscriptionEnginePreference,
    VocabularySuggestionDismissal,
};
use voxflow_history::{new_entry, HistoryStore};
use voxflow_insert::{InsertResult, InsertionBridge};
use voxflow_provider::{apply_dictionary, apply_rules, finalize_text};
use voxflow_transcription::TranscriptionEngine;
use voxflow_vad::VoiceActivityDetector;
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
    whisperkit_loaded: Option<String>,
    capture_device: Option<String>,
    recording_settings: Option<Settings>,
    inserter: Arc<InsertionBridge>,
    whisper: Arc<WhisperEngine>,
    speech_session: Option<Arc<LocalSpeechSession>>,
    focus_at_start: Option<voxflow_apple_speech::FocusSnapshot>,
    latest_result: Option<String>,
    practice: bool,
    captured_audio: Option<voxflow_audio::CaptureOutcome>,
    retry_audio: Option<voxflow_audio::CaptureOutcome>,
    pub cancelled: Arc<std::sync::atomic::AtomicBool>,
    history: HistoryStore,
    latency: LatencyTracker,
    state: DictationState,
}

impl DictationPipeline {
    pub fn new(
        settings: Settings,
        inserter: Arc<InsertionBridge>,
        whisper: Arc<WhisperEngine>,
    ) -> Result<Self> {
        // History is opened lazily; a broken optional database cannot prevent dictation.
        let history = HistoryStore;
        Ok(Self {
            settings: Arc::new(RwLock::new(settings)),
            capture: None,
            whisperkit_loaded: None,
            capture_device: None,
            recording_settings: None,
            inserter,
            whisper,
            speech_session: None,
            focus_at_start: None,
            latest_result: None,
            practice: false,
            captured_audio: None,
            retry_audio: None,
            cancelled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            history,
            latency: LatencyTracker::new(),
            state: DictationState::Idle,
        })
    }

    pub fn state(&self) -> DictationState {
        self.state
    }

    /// Current mic input level (0.0..1.0) for the live overlay waveform.
    /// Returns 0.0 when no capture is active.
    pub fn input_status(&self) -> (bool, bool) {
        self.capture
            .as_ref()
            .map_or((false, false), |c| c.input_status())
    }

    pub fn mark_bar_shown(&mut self) {
        self.latency.mark_bar_shown();
    }

    pub fn current_level(&self) -> f32 {
        self.capture
            .as_ref()
            .map(|c| c.current_level())
            .unwrap_or(0.0)
    }

    pub fn whisper_handle(&self) -> Arc<WhisperEngine> {
        self.whisper.clone()
    }
    pub fn set_whisperkit_ready(&mut self, model: String) {
        self.whisperkit_loaded = Some(model);
    }

    pub async fn prewarm(&mut self) -> Result<()> {
        let settings = self.settings.read().await.clone();
        if settings.speech.engine == TranscriptionEnginePreference::WhisperKit {
            #[cfg(all(feature = "whisperkit", target_os = "macos"))]
            {
                voxflow_apple_speech::whisperkit::prepare(
                    &settings.speech.whisperkit_model_id,
                    false,
                )
                .await?;
                self.whisperkit_loaded = Some(settings.speech.whisperkit_model_id.clone());
                return Ok(());
            }
            #[cfg(not(all(feature = "whisperkit", target_os = "macos")))]
            anyhow::bail!("This build does not include WhisperKit");
        }
        let device = settings.microphone_device.clone();
        // Preparing the model does not need to open an input device or request permission.
        self.capture_device = device;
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
    pub async fn detach_recording(&mut self) -> Self {
        self.latency.mark_hotkey_up();
        let capture = self
            .capture
            .as_ref()
            .map(|c| c.finish_utterance())
            .unwrap_or_default();
        if let Some(c) = &self.capture {
            c.set_processed_audio_sink(None);
        }
        let snapshot = match self.recording_settings.take() {
            Some(settings) => settings,
            None => self.settings.read().await.clone(),
        };
        let job = Self {
            settings: Arc::new(RwLock::new(snapshot)),
            capture: None,
            whisperkit_loaded: self.whisperkit_loaded.clone(),
            capture_device: self.capture_device.clone(),
            recording_settings: None,
            inserter: self.inserter.clone(),
            whisper: self.whisper.clone(),
            speech_session: self.speech_session.take(),
            focus_at_start: self.focus_at_start.take(),
            latest_result: None,
            history: self.history.clone(),
            latency: std::mem::take(&mut self.latency),
            state: DictationState::Finalizing,
            practice: self.practice,
            retry_audio: Some(capture.clone()),
            captured_audio: Some(capture),
            cancelled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        self.state = DictationState::Idle;
        job
    }

    pub async fn start_practice(
        &mut self,
        focus: voxflow_apple_speech::FocusSnapshot,
    ) -> StateEvent {
        let event = self.start_listening(focus).await;
        self.practice = true;
        event
    }

    pub async fn start_listening(
        &mut self,
        focus: voxflow_apple_speech::FocusSnapshot,
    ) -> StateEvent {
        if self.state == DictationState::Listening {
            return StateEvent::new(
                DictationState::Error,
                Some("A recording is already active".into()),
            );
        }
        self.practice = false;
        let settings = self.settings.read().await.clone();
        if focus.secure
            || settings
                .privacy
                .sensitive_app_blocklist
                .contains(&focus.bundle_id)
        {
            return StateEvent::new(
                DictationState::Error,
                Some("Dictation is blocked in this field or application".into()),
            );
        }
        if self.capture_device != settings.microphone_device {
            self.capture = None;
        }
        self.capture_device = settings.microphone_device.clone();
        self.recording_settings = Some(settings.clone());
        self.focus_at_start = Some(focus);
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
        let backend = match settings.speech.engine {
            TranscriptionEnginePreference::Automatic => SpeechBackend::Automatic,
            TranscriptionEnginePreference::Apple => SpeechBackend::Apple,
            TranscriptionEnginePreference::Whisper => SpeechBackend::Whisper,
            TranscriptionEnginePreference::WhisperKit => SpeechBackend::WhisperKit,
        };
        let context = SpeechContext {
            locale: settings.speech.preferred_locale.clone(),
            prompt: settings.speech.example_sentence.clone(),
            whisperkit_model: settings.speech.whisperkit_model_id.clone(),
            vocabulary: settings
                .dictionary
                .iter()
                .map(|e| e.replacement.clone().unwrap_or_else(|| e.term.clone()))
                .collect(),
        };
        let session = match LocalSpeechSession::start(backend, context, self.whisper.clone()) {
            Ok(session) => Arc::new(session),
            Err(error) => {
                self.state = DictationState::Error;
                return StateEvent::new(self.state, Some(error.to_string()));
            }
        };
        if let Some(capture) = &self.capture {
            let sink_session = session.clone();
            capture.set_processed_audio_sink(Some(Arc::new(move |pcm| {
                if sink_session.push_audio(pcm).is_err() {
                    sink_session.cancel();
                }
            })));
            if let Err(error) = capture.begin_utterance() {
                capture.cancel_utterance();
                session.cancel();
                self.state = DictationState::Error;
                return StateEvent::new(
                    self.state,
                    Some(format!("Microphone could not start: {error}")),
                );
            }
        }
        self.speech_session = Some(session);
        StateEvent::new(self.state, None)
    }

    pub fn cancel_practice(&mut self) {
        if self.practice && self.state == DictationState::Listening {
            self.cancel_listening();
        }
    }

    pub fn cancel_listening(&mut self) {
        if let Some(capture) = self.capture.as_ref() {
            capture.cancel_utterance();
            capture.set_processed_audio_sink(None);
        }
        if let Some(session) = self.speech_session.take() {
            session.cancel();
        }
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
        if let Some(session) = self.speech_session.take() {
            session.cancel();
        }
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

    async fn stop_and_process_inner<F>(
        &mut self,
        active_app_id: Option<String>,
        on_insertion_complete: F,
    ) -> Result<(StateEvent, DictationResult)>
    where
        F: FnOnce() + Send + 'static,
    {
        if self.captured_audio.is_none() {
            self.latency.mark_hotkey_up();
        }
        self.state = DictationState::Finalizing;

        let capture = self.captured_audio.take().unwrap_or_else(|| {
            self.capture
                .as_ref()
                .map(|capture| capture.finish_utterance())
                .unwrap_or_default()
        });
        if let Some(audio) = self.capture.as_ref() {
            audio.set_processed_audio_sink(None);
        }
        if capture.dropped_audio || capture.barrier_timed_out {
            self.cancel_listening();
            return Ok(self.error_result("Recording was interrupted; please retry"));
        }
        let pcm_i16 = capture.pcm_i16;
        if pcm_i16.iter().all(|sample| *sample == 0) {
            return Ok(self.error_result("No microphone signal; check the input device"));
        }
        if self.cancelled.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(self.error_result("Dictation cancelled"));
        }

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

        let active_app_id = self
            .focus_at_start
            .as_ref()
            .map(|f| f.bundle_id.clone())
            .filter(|id| !id.is_empty())
            .or(active_app_id);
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

        let Some(session) = self.speech_session.take() else {
            return Ok(self.error_result("No recording is active"));
        };
        let mut transcription = match session.finish(&pcm_i16).await {
            Ok(result) => result,
            Err(error) => return Ok(self.error_result(error.to_string())),
        };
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
            TranscriptionEngine::WhisperKit => "whisperkit",
        }
        .to_string();
        let model = transcription.model.clone();

        let local_cleanup_started = Instant::now();
        let mut transcript_text = apply_rules(&raw_transcript, output_mode);
        transcript_text = apply_dictionary(&transcript_text, &settings.dictionary);
        transcript_text = finalize_text(&transcript_text, output_mode);
        transcription.timings.local_cleanup_ms = local_cleanup_started.elapsed().as_millis() as u64;

        self.state = DictationState::Inserting;
        self.latency.mark_insert_start();

        if self.cancelled.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(self.error_result("Dictation cancelled"));
        }
        self.latest_result = Some(transcript_text.clone());
        let focus_started = Instant::now();
        let now = voxflow_apple_speech::capture_focus();
        let insert_focus_ms = focus_started.elapsed().as_millis() as u64;
        if now.secure {
            self.cancelled
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.latest_result = None;
            return Ok(self.error_result("Secure field focused; transcript discarded"));
        }
        if !matches!(
            output_mode,
            OutputMode::CodePreserve | OutputMode::TerminalSafe
        ) && now
            .before_cursor
            .as_ref()
            .and_then(|s| s.chars().next_back())
            .is_some_and(|c| !c.is_whitespace())
            && transcript_text
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric())
        {
            transcript_text.insert(0, ' ');
        }
        let safe_to_deliver = self
            .focus_at_start
            .take()
            .is_some_and(|start| start.can_deliver_to(&now));
        let callback_timer = Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX));
        let mut paste_call_ms: Option<u64> = None;
        let insert_result = if self.practice {
            self.state = DictationState::Done;
            InsertResult {
                success: false,
                method: voxflow_insert::InsertMethod::CopyOnly,
                restored_clipboard: false,
            }
        } else if !safe_to_deliver {
            self.state = DictationState::Copied;
            // Secure fields never receive text, even via the clipboard.
            if !now.secure {
                self.inserter.copy_only(&transcript_text).await?;
            }
            InsertResult {
                success: false,
                method: voxflow_insert::InsertMethod::CopyOnly,
                restored_clipboard: false,
            }
        } else {
            // The completion callback runs inside the insert call; time it
            // separately so the paste itself can be told apart from UI work.
            let callback_ms = callback_timer.clone();
            let timed_completion = move || {
                let started = Instant::now();
                on_insertion_complete();
                callback_ms.store(
                    started.elapsed().as_millis() as u64,
                    std::sync::atomic::Ordering::Relaxed,
                );
            };
            let paste_started = Instant::now();
            let outcome = self
                .inserter
                .insert_with_dispatch(
                    &transcript_text,
                    settings.clipboard_restore,
                    timed_completion,
                )
                .await;
            paste_call_ms = Some(paste_started.elapsed().as_millis() as u64);
            match outcome {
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
            }
        };
        self.latency.mark_insert_done();
        let report = self.latency.report();
        transcription.timings.first_sample_ms = capture.first_sample_ms;
        transcription.timings.first_signal_ms = capture.first_signal_ms;
        transcription.timings.native_sample_rate = Some(capture.native_sample_rate);
        transcription.timings.capture_ms = report.capture_ms.unwrap_or(0);
        transcription.timings.vad_ms = report.end_to_vad_ms.unwrap_or(0);
        transcription.timings.insertion_ms = report.insert_ms.unwrap_or(0);
        let callback_ms = match callback_timer.load(std::sync::atomic::Ordering::Relaxed) {
            u64::MAX => None,
            ms => Some(ms),
        };
        transcription.timings.insert_focus_ms = Some(insert_focus_ms);
        transcription.timings.insert_callback_ms = callback_ms;
        transcription.timings.insert_paste_ms =
            paste_call_ms.map(|total| total.saturating_sub(callback_ms.unwrap_or(0)));
        info!(
            focus_ms = insert_focus_ms,
            paste_ms = ?transcription.timings.insert_paste_ms,
            callback_ms = ?callback_ms,
            "insertion breakdown"
        );
        transcription.timings.total_after_key_up_ms = report.total_after_key_up_ms.unwrap_or(0);
        info!(?report, "dictation latency");

        if settings.privacy.save_history && !self.practice {
            if let Some(days) = settings.privacy.auto_delete_days {
                self.history.delete_older_than_days(days)?;
            }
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
                TranscriptionEngine::WhisperKit => "whisperkit".into(),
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

        let latency_ms = report.total_after_key_up_ms.unwrap_or(0);
        let event = StateEvent {
            session_id: 0,
            state: self.state,
            ui_state: self.state.into(),
            message: None,
            transcript_preview: None,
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
        *self.settings.write().await = settings;
        Ok(())
    }

    pub fn replace_whisper(&mut self, engine: Arc<WhisperEngine>) {
        self.whisper = engine;
    }
    pub fn actual_model(&self) -> String {
        self.whisper.model_id().into()
    }

    pub async fn activate_fallback_model(&mut self) -> Result<()> {
        if self.settings.read().await.speech.engine == TranscriptionEnginePreference::WhisperKit {
            return self.prewarm().await;
        }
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

    pub fn can_retry(&self) -> bool {
        !self.cancelled.load(std::sync::atomic::Ordering::SeqCst)
            && self.retry_audio.as_ref().is_some_and(|audio| {
                !audio.dropped_audio
                    && !audio.barrier_timed_out
                    && audio.pcm_i16.iter().any(|sample| *sample != 0)
            })
    }

    pub async fn prepare_retry(&mut self) -> Result<()> {
        anyhow::ensure!(
            self.can_retry(),
            "This recording was incomplete or cancelled; record it again"
        );
        let audio = self
            .retry_audio
            .clone()
            .context("No recording available to retry")?;
        let settings = self.settings.read().await.clone();
        let backend = match settings.speech.engine {
            TranscriptionEnginePreference::Apple => SpeechBackend::Apple,
            TranscriptionEnginePreference::Whisper => SpeechBackend::Whisper,
            TranscriptionEnginePreference::WhisperKit => SpeechBackend::WhisperKit,
            TranscriptionEnginePreference::Automatic => SpeechBackend::Automatic,
        };
        let session = LocalSpeechSession::start(
            backend,
            SpeechContext {
                locale: settings.speech.preferred_locale,
                prompt: settings.speech.example_sentence,
                whisperkit_model: settings.speech.whisperkit_model_id,
                vocabulary: settings
                    .dictionary
                    .iter()
                    .map(|e| e.replacement.clone().unwrap_or_else(|| e.term.clone()))
                    .collect(),
            },
            self.whisper.clone(),
        )?;
        session.push_audio(&audio.pcm_i16)?;
        self.speech_session = Some(Arc::new(session));
        self.captured_audio = Some(audio);
        self.cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.latency.reset();
        self.latency.mark_hotkey_up();
        Ok(())
    }

    pub fn set_latest_result(&mut self, text: Option<String>) {
        self.latest_result = text;
    }

    pub async fn model_loaded(&self) -> bool {
        let settings = self.settings.read().await;
        if settings.speech.engine == TranscriptionEnginePreference::WhisperKit {
            self.whisperkit_loaded.as_deref() == Some(settings.speech.whisperkit_model_id.as_str())
        } else {
            self.whisper.is_loaded()
        }
    }

    pub async fn maintain_history(&self) -> Result<()> {
        let settings = self.settings.read().await;
        if settings.privacy.save_history {
            if let Some(days) = settings.privacy.auto_delete_days {
                self.history.delete_older_than_days(days)?;
            }
        }
        Ok(())
    }

    pub fn latest_result(&self) -> Option<String> {
        self.latest_result.clone()
    }
    pub fn dismiss_latest_result(&mut self) {
        self.latest_result = None;
    }
    pub fn clear_history(&self) -> Result<()> {
        self.history.clear()?;
        Ok(())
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
