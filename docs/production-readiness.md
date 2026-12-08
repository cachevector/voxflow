# Production readiness

This branch implements the offline production contract for **US English**, Apple Silicon, macOS 26+, minimum M1/8 GB. It must not be described as production-qualified until measured evidence passes every release gate.

Implemented areas include resampler tail preservation, recording-only stream control, Apple audio conversion/queue handoff, bounded FIFO processing, focus-checked delivery, asynchronous rich-clipboard restoration, faithful text output, history opt-in/migration, explicit model installation, practice setup, local diagnostics, shared file/stream benchmarks, and fail-closed release packaging.

Local validation on 8 December 2026:

- Workspace Rust tests: 62 passed, one Apple asset-dependent test explicitly ignored.
- Strict workspace Clippy (`--all-targets -- -D warnings`), Rust formatting, and diff whitespace checks passed.
- Frontend: four onboarding tests passed; TypeScript/Vite production build passed.
- Native Swift: three rich-clipboard restoration tests passed.
- Optional WhisperKit app integration compiled, and the benchmark executable linked with the feature enabled. Pinned asset registry tests passed (nine Whisper tests with `coreml-assets`).
- A three-clip synthetic streaming smoke run completed without recognition failures using the existing local whisper.cpp turbo model; this checks integration only and does not qualify real-voice accuracy or release latency. Native inference emitted no transcript/token logs.
- Four release/engine-selection gate tests passed. The incomplete readiness report intentionally remains ineligible for release.

Automated tests do not establish hardware or real-voice results. No live insertion matrix, microphone matrix, or WhisperKit model accuracy run is claimed by these checks.

Still required before release:

- A consented real US English corpus (at least 200 recordings) with a tuning/held-out split and fixed per-speaker context.
- Full Apple/whisper.cpp/WhisperKit model comparison, optimized-build memory/latency measurements, and selection of one production engine/model. Automatic remains an evaluation default, not a qualified recommendation.
- M1/8 GB and M4 runs on macOS 26 and the current supported macOS release; idle recovery after 30 seconds and five minutes.
- Built-in, USB, Bluetooth, route changes, sleep/wake, permissions, actual idle input activity, and blocked-network validation.
- Insertion in Cursor, VS Code, Terminal, iTerm2, Safari, Chrome, Slack, Notes, and Mail. Test changed fields, cursor movement, user clipboard changes, rich clipboard data, held modifiers, and unsupported accessibility targets.
- 1,000 sessions, seven days of daily use, and no unresolved critical defects.
- Developer ID signing, notarized/stapled DMG, quarantined fresh-install and upgrade validation, permission continuity, and rollback compatibility.

Do not bypass the release verifier when recordings, hardware, or credentials are unavailable. The remaining limitations are qualification dependencies, not permission to invent measurements.
