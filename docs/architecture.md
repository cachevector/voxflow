# Architecture

The supported product is a Rust/Tauri menu-bar app for Apple Silicon, macOS 26+. React draws settings and the recording overlay. Audio and transcription run outside the webview. Legacy Linux and cloud-related crates are not product capabilities.

```text
Hotkey → capture → detach immutable recording → bounded FIFO worker
                  ↓                          ↓
          next recording allowed      LocalSpeechSession
                                      ↓
                              vocabulary + faithful spacing
                                      ↓
                              focus check → paste / recovery
```

The controller admits one inference job plus one further recording or queued job. Each recording has a monotonic session ID. Processing owns a settings snapshot and a separate speech session; it does not hold the active capture/settings lock. Cancellation is checked before delivery. The recording cap is enforced in the backend.

CPAL input is prepared without playing, starts for a recording, and pauses before processor messages are drained. The band-limited resampler compensates its delay and flushes the tail. Raw audio is retained in memory; trimming affects an inference copy. Actual microphone-off behavior and device transitions still require hardware qualification.

`voxflow-core::speech::LocalSpeechSession` is the shared app/benchmark recognition interface. Apple receives untrimmed streaming PCM; file and paced-replay benchmarks use that same session. Apple format conversion and queue publication occur under a single lock. Production does not trigger confidence-based reruns or beam-search retries. Automatic fallback on engine failure remains provisional pending engine selection.

Whisper models are hash-verified against a registry and a pinned repository revision. Loading and silent warmup happen during preparation. Inference never calls the downloader. WhisperKit is an optional feature with an exact Swift package dependency. Core ML weights and tokenizers are registered by immutable repository revision, size, and SHA-256 in `models/whisperkit.json`; installation is resumable and verification also runs before offline loading. A local-only tokenizer override removes the upstream Hub fallback. The feature is not included in the provisional default application build.

Native Swift delivery uses explicit Command-V event flags, checks focus against the recording snapshot, and schedules clipboard restoration independently of paste dispatch. Rich clipboard snapshots, overlapping pastes, and newer user copies are supported. Successful dispatch does not prove the target app inserted text.

The shipping Tauri command list has no provider-key or cloud-inference commands. The provider crate's network client is behind a non-default `cloud` feature. The webviews load bundled resources under a CSP. History is optional and opened lazily. Logs contain operational metadata, never transcript text; native Whisper logging is disabled because debug output can include decoded tokens.

Old preferences and history are migrated without deleting the existing database. Schema 8 requires fresh consent for future history storage and removes legacy cloud/license fields from serialized active settings. Legacy Keychain items are not touched.
