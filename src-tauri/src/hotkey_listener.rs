//! Spawns the platform hotkey backend and coordinates one dictation session at a time.

use crate::{events, state::AppState, windows};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use voxflow_config::DictationMode;
use voxflow_core::{DictationState, StateEvent};
use voxflow_platform::{default_hotkey_backend, HotkeyBinding, HotkeyEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lifecycle {
    Idle,
    Listening {
        session_id: u64,
        mode: DictationMode,
    },
}

#[derive(Debug)]
struct Controller {
    lifecycle: Lifecycle,
    next_session_id: u64,
    processing: usize,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            lifecycle: Lifecycle::Idle,
            next_session_id: 1,
            processing: 0,
        }
    }
}

impl Controller {
    fn begin(&mut self, mode: DictationMode) -> Option<u64> {
        if self.lifecycle != Lifecycle::Idle || self.processing >= 2 {
            return None;
        }
        let id = self.next_session_id;
        self.next_session_id = id.checked_add(1)?;
        self.lifecycle = Lifecycle::Listening {
            session_id: id,
            mode,
        };
        Some(id)
    }
    fn finish(&mut self, id: u64) -> bool {
        if !matches!(self.lifecycle, Lifecycle::Listening { session_id, .. } if session_id == id) {
            return false;
        }
        self.lifecycle = Lifecycle::Idle;
        self.processing += 1;
        true
    }
}

static CONTROLLER: LazyLock<Mutex<Controller>> =
    LazyLock::new(|| Mutex::new(Controller::default()));

type Job = (u64, voxflow_core::DictationPipeline);
static JOBS: LazyLock<Mutex<Option<std::sync::mpsc::SyncSender<Job>>>> =
    LazyLock::new(|| Mutex::new(None));

fn lifecycle() -> Lifecycle {
    CONTROLLER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .lifecycle
}

/// Runs the platform event receiver on a dedicated OS thread. Expensive
/// transcription work is dispatched to a separate worker so this loop never
/// accumulates stale press/release pairs while VoxFlow is processing audio.
pub fn spawn(app: AppHandle) {
    let (sender, receiver) = std::sync::mpsc::sync_channel::<Job>(2);
    *JOBS.lock().unwrap() = Some(sender);
    let worker_app = app.clone();
    std::thread::spawn(move || {
        while let Ok((id, job)) = receiver.recv() {
            process_dictation(worker_app.clone(), id, job);
        }
    });
    let spawned = std::thread::Builder::new()
        .name("voxflow-hotkey-listener".into())
        .spawn(move || {
            let backend = match default_hotkey_backend() {
                Ok(b) => b,
                Err(e) => {
                    tracing::error!("hotkey backend unavailable: {e}");
                    return;
                }
            };

            let mut binding = HotkeyBinding::default_binding();
            binding.label = app.state::<AppState>().engine.get_settings().hotkey.label;
            let registered = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt.block_on(backend.register(binding)),
                Err(e) => {
                    tracing::error!("hotkey runtime unavailable: {e}");
                    return;
                }
            };
            if let Err(e) = registered {
                tracing::error!("hotkey registration failed: {e}");
                return;
            }

            let rx = backend.events();
            while let Ok(event) = rx.recv_blocking() {
                handle_hotkey_event(&app, event);
            }
        });

    if let Err(e) = spawned {
        tracing::error!("failed to spawn hotkey listener thread: {e}");
    }
}

fn handle_hotkey_event(app: &AppHandle, event: HotkeyEvent) {
    if event == HotkeyEvent::Interrupted {
        cancel_interrupted_dictation(app);
        return;
    }

    match lifecycle() {
        Lifecycle::Listening { session_id, mode } => {
            let should_stop = event == HotkeyEvent::Toggled
                || match mode {
                    DictationMode::PushToTalk => event == HotkeyEvent::Released,
                    DictationMode::Toggle => event == HotkeyEvent::Pressed,
                };
            if should_stop {
                stop_dictation(app, session_id);
            }
        }
        Lifecycle::Idle => {
            if !matches!(event, HotkeyEvent::Pressed | HotkeyEvent::Toggled) {
                return;
            }
            let mode = app.state::<AppState>().engine.get_settings().dictation_mode;
            start_dictation(app, mode);
        }
    }
}

pub fn mark_overlay_shown(app: &AppHandle, id: u64) {
    if matches!(lifecycle(), Lifecycle::Listening { session_id, .. } if session_id == id) {
        app.state::<AppState>().engine.mark_bar_shown();
    }
}

pub fn retry_last(app: &AppHandle) -> Result<(), String> {
    let mut controller = CONTROLLER.lock().unwrap();
    if controller.lifecycle != Lifecycle::Idle || controller.processing != 0 {
        return Err("Wait for active dictation before retrying".into());
    }
    let job = app
        .state::<AppState>()
        .engine
        .take_retry_job()
        .map_err(|e| e.to_string())?;
    let id = controller.next_session_id;
    controller.next_session_id = controller.next_session_id.wrapping_add(1).max(1);
    JOBS.lock()
        .unwrap()
        .as_ref()
        .ok_or("Dictation worker unavailable")?
        .try_send((id, job))
        .map_err(|_| "Dictation queue unavailable")?;
    controller.processing += 1;
    drop(controller);
    emit_session_state(
        app,
        StateEvent::new(
            DictationState::Transcribing,
            Some("Retrying retained recording…".into()),
        ),
        id,
    );
    windows::show_overlay(app);
    Ok(())
}

pub fn cancel_user_dictation(app: &AppHandle) {
    CONTROLLER.lock().unwrap().lifecycle = Lifecycle::Idle;
    app.state::<AppState>().engine.cancel_current();
    windows::hide_overlay(app);
}

fn cancel_interrupted_dictation(app: &AppHandle) {
    let interrupted_session = {
        let mut controller = CONTROLLER.lock().unwrap_or_else(|e| e.into_inner());
        match controller.lifecycle {
            Lifecycle::Listening { session_id, .. } => {
                controller.lifecycle = Lifecycle::Idle;
                Some(session_id)
            }
            Lifecycle::Idle => None,
        }
    };

    if let Some(session_id) = interrupted_session {
        tracing::info!(
            session_id,
            "cancelled dictation after input monitoring interruption"
        );
        app.state::<AppState>().engine.cancel_listening();
        events::emit_amplitude(app, 0.0);
        windows::hide_overlay(app);
    }
}

fn start_dictation(app: &AppHandle, mode: DictationMode) {
    let session_id = {
        let mut controller = CONTROLLER.lock().unwrap_or_else(|e| e.into_inner());
        let Some(id) = controller.begin(mode) else {
            let current = controller.next_session_id.saturating_sub(1);
            drop(controller);
            emit_session_state(
                app,
                StateEvent::new(
                    DictationState::Transcribing,
                    Some("The dictation queue is full; please wait".into()),
                ),
                current,
            );
            return;
        };
        id
    };

    // A pending vocabulary prompt shares the overlay. Clear it before the
    // dictation event so it cannot visually mask the waveform and timer.
    crate::edit_learning_shortcuts::clear(app);

    // Capture starts before window work, and React receives the new state
    // before show(), so stale processing UI is never the first visible frame.
    let event = app.state::<AppState>().engine.on_hotkey_down();
    let start_failed = event.state == DictationState::Error;
    emit_session_state(app, event, session_id);
    windows::show_overlay(app);

    if start_failed {
        set_idle_if_session(session_id);
        windows::hide_overlay_after(app.clone(), Duration::from_millis(1500));
    } else {
        spawn_amplitude_poller(app.clone(), session_id);
    }
}

fn spawn_amplitude_poller(app: AppHandle, session_id: u64) {
    let _ = std::thread::Builder::new()
        .name(format!("voxflow-amplitude-{session_id}"))
        .spawn(move || {
            let started = std::time::Instant::now();
            let cap = app
                .state::<AppState>()
                .engine
                .get_settings()
                .session_cap_seconds
                .min(120);
            while matches!(
                lifecycle(),
                Lifecycle::Listening {
                    session_id: active,
                    ..
                } if active == session_id
            ) {
                if started.elapsed().as_secs() >= cap as u64 {
                    stop_dictation(&app, session_id);
                    break;
                }
                let (receiving, signal) = app.state::<AppState>().engine.input_status();
                use tauri::Emitter;
                let _ = app.emit("dictation://input-status", (receiving, signal));
                if !receiving && started.elapsed().as_secs() >= 3 {
                    cancel_interrupted_dictation(&app);
                    emit_session_state(
                        &app,
                        StateEvent::new(
                            DictationState::Error,
                            Some(
                                "Microphone is not delivering audio; check the selected device"
                                    .into(),
                            ),
                        ),
                        session_id,
                    );
                    break;
                }
                let level = app.state::<AppState>().engine.current_input_level();
                events::emit_amplitude(&app, level);
                std::thread::sleep(Duration::from_millis(33));
            }
            if !matches!(lifecycle(), Lifecycle::Listening { .. }) {
                events::emit_amplitude(&app, 0.0);
            }
        });
}

fn stop_dictation(app: &AppHandle, session_id: u64) {
    {
        let mut controller = CONTROLLER.lock().unwrap_or_else(|e| e.into_inner());
        if !controller.finish(session_id) {
            return;
        }
    }

    emit_session_state(
        app,
        StateEvent::new(DictationState::Transcribing, None),
        session_id,
    );

    let job = app.state::<AppState>().engine.finish_recording();
    let sent = JOBS
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|sender| sender.try_send((session_id, job)).is_ok());
    if !sent {
        let mut controller = CONTROLLER.lock().unwrap();
        controller.processing = controller.processing.saturating_sub(1);
        drop(controller);
        emit_session_state(
            app,
            StateEvent::new(
                DictationState::Error,
                Some("Dictation queue unavailable".into()),
            ),
            session_id,
        );
    }
}

fn process_dictation(app: AppHandle, session_id: u64, job: voxflow_core::DictationPipeline) {
    let app_state = app.state::<AppState>();
    let mut hide_delay = Duration::from_millis(150);
    let completion_app = app.clone();

    match app_state.engine.process_recording(job, None, move || {
        emit_session_state(
            &completion_app,
            StateEvent::new(DictationState::Idle, None),
            session_id,
        );
        let controller = CONTROLLER.lock().unwrap();
        if controller.lifecycle == Lifecycle::Idle && controller.processing <= 1 {
            windows::hide_overlay(&completion_app);
        }
    }) {
        Ok(result) => {
            let privacy = app_state.engine.get_settings().privacy;
            if privacy.learn_from_manual_edits
                && result
                    .insert_result
                    .as_ref()
                    .is_some_and(|insert| insert.success)
            {
                crate::edit_learning::begin(
                    app.clone(),
                    result.text,
                    privacy.sensitive_app_blocklist,
                );
            }

            if let Some(event) = app_state.engine.last_event() {
                if event.state != DictationState::Done {
                    if matches!(event.state, DictationState::Error | DictationState::Copied) {
                        hide_delay = Duration::from_millis(1500);
                    }
                    emit_session_state(&app, event, session_id);
                }
            }
        }
        Err(error) => {
            tracing::warn!(session_id, "dictation failed: {error}");
            hide_delay = Duration::from_millis(1500);
            emit_session_state(
                &app,
                StateEvent::new(
                    DictationState::Error,
                    Some(format!("Transcription failed: {error}")),
                ),
                session_id,
            );
        }
    }

    {
        let mut controller = CONTROLLER.lock().unwrap();
        controller.processing = controller.processing.saturating_sub(1);
    }
    let controller = CONTROLLER.lock().unwrap();
    if controller.lifecycle == Lifecycle::Idle && controller.processing == 0 {
        windows::hide_overlay_after(app, hide_delay);
    }
}

fn emit_session_state(app: &AppHandle, mut event: StateEvent, session_id: u64) {
    event.session_id = session_id;
    events::emit_state(app, &event);
}

fn set_idle_if_session(session_id: u64) {
    let mut controller = CONTROLLER.lock().unwrap_or_else(|e| e.into_inner());
    let same_session = match controller.lifecycle {
        Lifecycle::Listening {
            session_id: active, ..
        } => active == session_id,
        Lifecycle::Idle => false,
    };
    if same_session {
        controller.lifecycle = Lifecycle::Idle;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controller_starts_idle_with_nonzero_session_id() {
        let controller = Controller::default();
        assert_eq!(controller.lifecycle, Lifecycle::Idle);
        assert_eq!(controller.next_session_id, 1);
    }

    #[test]
    fn bounded_queue_allows_a_second_recording_and_rejects_stale_releases() {
        let mut controller = Controller::default();
        let first = controller.begin(DictationMode::PushToTalk).unwrap();
        assert!(controller.begin(DictationMode::PushToTalk).is_none());
        assert!(controller.finish(first));
        let second = controller.begin(DictationMode::PushToTalk).unwrap();
        assert!(second > first);
        assert!(!controller.finish(first));
        assert!(controller.finish(second));
        assert!(controller.begin(DictationMode::PushToTalk).is_none());
        controller.processing -= 1;
        assert!(controller.begin(DictationMode::PushToTalk).unwrap() > second);
    }

    #[test]
    fn manual_toggled_events_can_stop_push_to_talk_sessions() {
        let mode = DictationMode::PushToTalk;
        let event = HotkeyEvent::Toggled;
        let should_stop = event == HotkeyEvent::Toggled
            || match mode {
                DictationMode::PushToTalk => event == HotkeyEvent::Released,
                DictationMode::Toggle => event == HotkeyEvent::Pressed,
            };
        assert!(should_stop);
    }
}
