use crate::events::{DictationState, StateEvent};
use crate::pipeline::{
    DictationPipeline, DictationResult, HistoryCorrectionResult, VocabularySuggestion,
};
use anyhow::Result;
use parking_lot::Mutex;
use std::sync::Arc;
use tokio::runtime::Runtime;
use tokio::sync::RwLock;
use voxflow_config::Settings;
use voxflow_insert::InsertionBridge;
use voxflow_whisper::WhisperEngine;

pub struct DictationEngine {
    ready: std::sync::atomic::AtomicBool,
    runtime: Runtime,
    pipeline: Arc<RwLock<DictationPipeline>>,
    last_event: Mutex<Option<StateEvent>>,
    retry: Arc<Mutex<Option<(std::time::Instant, DictationPipeline)>>>,
    active_jobs: Mutex<Vec<std::sync::Weak<std::sync::atomic::AtomicBool>>>,
}

impl DictationEngine {
    pub fn new(settings: Settings, inserter: Arc<InsertionBridge>) -> Result<Self> {
        let runtime = Runtime::new()?;
        let preferred = settings.speech.fallback_model_id.clone();
        let model_id = if voxflow_whisper::model_exists(&preferred) {
            preferred
        } else if voxflow_whisper::model_exists("small.en") {
            "small.en".into()
        } else {
            preferred
        };
        let whisper = Arc::new(WhisperEngine::new(model_id));
        let pipeline = DictationPipeline::new(settings, inserter, whisper)?;
        Ok(Self {
            ready: std::sync::atomic::AtomicBool::new(false),
            runtime,
            pipeline: Arc::new(RwLock::new(pipeline)),
            last_event: Mutex::new(None),
            retry: Arc::new(Mutex::new(None)),
            active_jobs: Mutex::new(Vec::new()),
        })
    }

    pub fn block_on<F, T>(&self, f: F) -> T
    where
        F: std::future::Future<Output = T>,
    {
        self.runtime.block_on(f)
    }

    pub fn prewarm(&self) -> Result<()> {
        let result = self.block_on(async {
            let (settings, whisper) = {
                let pipeline = self.pipeline.read().await;
                (pipeline.settings().await, pipeline.whisper_handle())
            };
            if settings.speech.engine == voxflow_config::TranscriptionEnginePreference::WhisperKit {
                #[cfg(all(feature = "whisperkit", target_os = "macos"))]
                {
                    voxflow_apple_speech::whisperkit::prepare(
                        &settings.speech.whisperkit_model_id,
                        false,
                    )
                    .await?;
                    self.pipeline
                        .write()
                        .await
                        .set_whisperkit_ready(settings.speech.whisperkit_model_id);
                }
                #[cfg(not(all(feature = "whisperkit", target_os = "macos")))]
                anyhow::bail!("This build does not include WhisperKit");
            } else if settings.speech.engine != voxflow_config::TranscriptionEnginePreference::Apple
                && settings.speech.prewarm_on_launch
            {
                whisper.prewarm().await?;
            }
            Ok(())
        });
        self.ready
            .store(result.is_ok(), std::sync::atomic::Ordering::Release);
        result
    }

    pub fn start_practice(&self) -> StateEvent {
        if !self.ready.load(std::sync::atomic::Ordering::Acquire) {
            return StateEvent::new(
                DictationState::Error,
                Some(
                    "Prepare the speech model in Settings, or wait for it to finish loading".into(),
                ),
            );
        }
        let focus = voxflow_apple_speech::capture_focus();
        self.block_on(async { self.pipeline.write().await.start_practice(focus).await })
    }

    pub fn on_hotkey_down(&self) -> StateEvent {
        if !self.ready.load(std::sync::atomic::Ordering::Acquire) {
            return StateEvent::new(
                DictationState::Error,
                Some(
                    "Prepare the speech model in Settings, or wait for it to finish loading".into(),
                ),
            );
        }
        let focus = voxflow_apple_speech::capture_focus();
        self.block_on(async {
            let mut p = self.pipeline.write().await;
            let event = p.start_listening(focus).await;
            *self.last_event.lock() = Some(event.clone());
            event
        })
    }

    pub fn on_hotkey_up(&self, active_app_id: Option<String>) -> Result<DictationResult> {
        self.on_hotkey_up_with_completion(active_app_id, || {})
    }

    pub fn on_hotkey_up_with_completion<F>(
        &self,
        active_app_id: Option<String>,
        on_insertion_complete: F,
    ) -> Result<DictationResult>
    where
        F: FnOnce() + Send + 'static,
    {
        let job = self.finish_recording();
        self.process_recording(job, active_app_id, on_insertion_complete)
    }

    pub fn finish_recording(&self) -> DictationPipeline {
        let job = self.block_on(async { self.pipeline.write().await.detach_recording().await });
        let mut active = self.active_jobs.lock();
        active.retain(|job| job.strong_count() > 0);
        active.push(Arc::downgrade(&job.cancelled));
        job
    }

    pub fn process_recording<F>(
        &self,
        mut job: DictationPipeline,
        active_app_id: Option<String>,
        on_insertion_complete: F,
    ) -> Result<DictationResult>
    where
        F: FnOnce() + Send + 'static,
    {
        self.block_on(async {
            let outcome = job
                .stop_and_process_with_completion(active_app_id, on_insertion_complete)
                .await;
            let latest = job.latest_result();
            if latest.is_some() {
                self.pipeline.write().await.set_latest_result(latest);
            }
            let (event, result) = outcome?;
            if result.state == DictationState::Error && job.can_retry() {
                let at = std::time::Instant::now();
                *self.retry.lock() = Some((at, job));
                let retry = self.retry.clone();
                self.runtime.spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(300)).await;
                    let mut pending = retry.lock();
                    if pending.as_ref().is_some_and(|(created, _)| *created == at) {
                        *pending = None;
                    }
                });
            }
            *self.last_event.lock() = Some(event);
            Ok(result)
        })
    }

    pub fn cancel_current(&self) {
        if self.current_state() == DictationState::Listening {
            self.cancel_listening();
            return;
        }
        if let Some(token) = self
            .active_jobs
            .lock()
            .iter()
            .rev()
            .find_map(|job| job.upgrade())
        {
            token.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        self.cancel_listening();
    }

    pub fn take_retry_job(&self) -> Result<DictationPipeline> {
        let (created, mut job) = self
            .retry
            .lock()
            .take()
            .ok_or_else(|| anyhow::anyhow!("No recording available to retry"))?;
        anyhow::ensure!(
            created.elapsed().as_secs() < 300,
            "The retained recording expired"
        );
        self.block_on(job.prepare_retry())?;
        self.active_jobs.lock().push(Arc::downgrade(&job.cancelled));
        Ok(job)
    }

    pub fn cancel_practice(&self) {
        self.block_on(async { self.pipeline.write().await.cancel_practice() })
    }

    pub fn cancel_listening(&self) {
        self.block_on(async { self.pipeline.write().await.cancel_listening() });
    }

    /// Snapshot of the current mic input level (0.0..1.0) for the live overlay
    /// waveform. Cheap enough to poll at frame rate while listening.
    pub fn mark_bar_shown(&self) {
        self.block_on(async { self.pipeline.write().await.mark_bar_shown() })
    }

    pub fn input_status(&self) -> (bool, bool) {
        self.block_on(async { self.pipeline.read().await.input_status() })
    }

    pub fn current_input_level(&self) -> f32 {
        self.block_on(async { self.pipeline.read().await.current_level() })
    }

    pub fn current_state(&self) -> DictationState {
        self.block_on(async { self.pipeline.read().await.state() })
    }

    pub fn last_event(&self) -> Option<StateEvent> {
        self.last_event.lock().clone()
    }

    pub fn get_settings(&self) -> Settings {
        self.block_on(async { self.pipeline.read().await.settings().await })
    }

    pub fn save_settings(&self, settings: Settings) -> Result<()> {
        self.block_on(async {
            let actual = self.pipeline.read().await.actual_model();
            let prepared = if settings.speech.fallback_model_id != actual
                && voxflow_whisper::model_exists(&settings.speech.fallback_model_id)
            {
                let engine = Arc::new(WhisperEngine::new(
                    settings.speech.fallback_model_id.clone(),
                ));
                engine.prewarm().await?;
                Some(engine)
            } else {
                None
            };
            let mut pipeline = self.pipeline.write().await;
            pipeline.update_settings(settings).await?;
            if let Some(engine) = prepared {
                pipeline.replace_whisper(engine);
            }
            Ok(())
        })
    }

    pub fn actual_model(&self) -> String {
        self.block_on(async { self.pipeline.read().await.actual_model() })
    }
    pub fn has_active_jobs(&self) -> bool {
        self.active_jobs
            .lock()
            .iter()
            .any(|job| job.strong_count() > 0)
    }

    pub fn model_loaded(&self) -> bool {
        self.block_on(async { self.pipeline.read().await.model_loaded().await })
    }
    pub fn start_maintenance(&self) {
        let pipeline = self.pipeline.clone();
        self.runtime.spawn(async move {
            loop {
                if let Err(error) = pipeline.read().await.maintain_history().await {
                    tracing::warn!("History retention failed: {error}");
                }
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
        });
    }

    pub fn latest_result(&self) -> Option<String> {
        self.block_on(async { self.pipeline.read().await.latest_result() })
    }
    pub fn dismiss_latest_result(&self) {
        *self.retry.lock() = None;
        self.block_on(async { self.pipeline.write().await.dismiss_latest_result() })
    }
    pub fn clear_history(&self) -> Result<()> {
        self.block_on(async { self.pipeline.read().await.clear_history() })
    }

    pub fn list_history(&self, limit: u32) -> Result<Vec<voxflow_history::HistoryEntry>> {
        self.block_on(async { self.pipeline.read().await.list_history(limit) })
    }

    pub fn vocabulary_suggestion_for_edit(
        &self,
        original: String,
        corrected: String,
    ) -> Option<VocabularySuggestion> {
        self.block_on(async {
            self.pipeline
                .read()
                .await
                .vocabulary_suggestion_for_edit(&original, &corrected)
                .await
        })
    }

    pub fn correct_history_entry(
        &self,
        id: String,
        corrected_text: String,
    ) -> Result<HistoryCorrectionResult> {
        self.block_on(async {
            self.pipeline
                .write()
                .await
                .correct_history_entry(&id, &corrected_text)
                .await
        })
    }

    pub fn accept_vocabulary_suggestion(&self, suggestion: VocabularySuggestion) -> Result<()> {
        self.block_on(async {
            self.pipeline
                .write()
                .await
                .accept_vocabulary_suggestion(suggestion)
                .await
        })
    }

    pub fn dismiss_vocabulary_suggestion(&self, suggestion: VocabularySuggestion) -> Result<()> {
        self.block_on(async {
            self.pipeline
                .write()
                .await
                .dismiss_vocabulary_suggestion(suggestion)
                .await
        })
    }

    pub fn restore_vocabulary_suggestion(&self, suggestion: VocabularySuggestion) -> Result<()> {
        self.block_on(async {
            self.pipeline
                .write()
                .await
                .restore_vocabulary_suggestion(suggestion)
                .await
        })
    }

    pub fn export_history_json(&self, limit: u32) -> Result<String> {
        self.block_on(async { self.pipeline.read().await.export_history_json(limit) })
    }

    pub fn export_history_csv(&self, limit: u32) -> Result<String> {
        self.block_on(async { self.pipeline.read().await.export_history_csv(limit) })
    }

    pub fn paste_text(&self, text: String) -> Result<voxflow_insert::InsertResult> {
        self.block_on(async { self.pipeline.read().await.paste_text(&text).await })
    }

    pub fn whisper_model_ready(&self) -> bool {
        let id = self.block_on(async {
            self.pipeline
                .read()
                .await
                .settings()
                .await
                .speech
                .fallback_model_id
        });
        voxflow_whisper::model_exists(&id)
    }

    pub fn activate_fallback_model(&self) -> Result<()> {
        let result =
            self.block_on(async { self.pipeline.write().await.activate_fallback_model().await });
        self.ready
            .store(result.is_ok(), std::sync::atomic::Ordering::Release);
        result
    }
}
