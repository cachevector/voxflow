# VoxFlow

Free, offline voice dictation for Apple Silicon Macs running macOS 26 or later.
Hold **Option+Control** (or configure **Fn**), speak, and release. Toggle recording is also available.

VoxFlow preserves your wording, applies your vocabulary corrections, and dispatches a paste into the original focused field. If focus changes, the result stays recoverable instead of being pasted into a different field. Code and terminal profiles preserve literal output.

- No account, subscription, cloud transcription, cloud rewriting, or telemetry.
- Model installation is an explicit setup operation. Dictation does not download models.
- Microphone input starts with recording and stops on release or cancellation.
- Audio stays in memory. History is off by default; optional local history has retention and deletion controls.
- The latest transcript is recoverable in memory. Failed-recording audio expires after five minutes or dismissal.
- macOS clipboard restoration preserves rich representations and respects a newer user copy.

## Status

This branch implements production hardening. **It is not yet production-qualified.** Real US English corpus evaluation, engine selection, M1/8 GB testing, microphone/app compatibility tests, and a seven-day release-candidate run remain release requirements. No latency or accuracy target should be read as an achieved result.

See [production readiness](docs/production-readiness.md), [benchmarks](docs/speech-benchmark.md), and [architecture](docs/architecture.md).

## Development

Install Rust, Xcode with the macOS 26+ SDK and Swift 6.2+, CMake, Node.js, and pnpm 9.

```sh
pnpm install --frozen-lockfile
pnpm tauri dev
```

First launch opens setup. Grant Microphone and Accessibility, explicitly prepare the local model, and complete a practice dictation. No provider key is needed. The evaluation engine defaults to Automatic (Apple, then installed Whisper on an engine failure); a production default will be selected only after the benchmark gates pass.

```sh
cargo test --workspace --locked
pnpm test
pnpm build
swift test --package-path crates/voxflow-apple-speech/swift
```

Tests requiring installed Apple speech assets are explicitly ignored by default and can be run with `--ignored` on a prepared test Mac. They are not substitutes for the hardware validation matrix.

Public packaging requires reviewed release evidence, Developer ID Application signing, and notarization. See [macOS release](docs/macos-release.md). Building locally does not publish a release.

## License

MIT. Speech models and third-party packages retain their own licenses.
