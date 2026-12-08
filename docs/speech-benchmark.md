# Speech evaluation

The benchmark uses the same `LocalSpeechSession`, inference preprocessing, vocabulary replacement, and faithful text finalization as the app. It requires an explicit engine; no comparison run silently falls back.

```sh
cargo run --release -p voxflow-benchmark -- fixtures/speech.jsonl --engine whisper --mode file --context /path/to/context.json
cargo run --release -p voxflow-benchmark -- fixtures/speech.jsonl --engine apple --mode stream --context /path/to/context.json
cargo run --release -p voxflow-benchmark --features whisperkit -- fixtures/speech.jsonl --engine whisperkit --mode file --context /path/to/context.json
```

Models/assets must already be installed. Add `--install-model` only when explicitly installing them. WhisperKit accepts `openai_whisper-base.en`, `openai_whisper-small.en`, and `openai_whisper-large-v3-v20240930_turbo`. The package is pinned to 1.1.0. Weights and tokenizer artifacts are pinned and hash-verified through `models/whisperkit.json`. Initial installation uses the registry; inference cannot fall back to Hub downloads. GGML models accept `base.en`, `small.en`, and `large-v3-turbo-q5_0`.

Each manifest line names a 16 kHz mono PCM16 WAV, a written reference, optional scoring terms, a noise label, and `split` (`tuning` or `heldout`). Missing `split` means `heldout` for compatibility. Each recording must be nonempty and at most 120 seconds.

```json
{"wav":"audio/001.wav","reference":"Do not deploy build 42.","dictionary_terms":[],"noisy":false,"split":"heldout"}
```

Use a fixed context file for each speaker's entire corpus, not a reference-derived prompt for each clip:

```json
{"locale":"en-US","example_sentence":"I checked the Cloudflare deployment before opening the pull request.","dictionary":[{"term":"cloud flare","replacement":"Cloudflare"}]}
```

`dictionary_terms` in the manifest are used only for scoring. Do not tune on held-out recordings. Keep consented recordings and transcript references outside source control; the repository contains examples, not a qualified corpus.

`file` feeds an existing recording without pacing. Its timing is inference/replay processing, not live finalization. `stream` feeds 30 ms chunks at capture speed and measures finalization from the final supplied sample. Neither includes live capture or paste delivery. `--idle-ms 30000` and `--idle-ms 300000` exercise idle recovery. Use optimized release builds for performance comparisons.

The JSON report includes raw/final WER, clean/noisy WER, exact dictionary-term accuracy, failures, per-recording stage timings, architecture, OS, chip, and p50/p95 finalization. Missing categories are null. Failed recognition counts as missing reference words and causes a nonzero exit. Recordings and transcripts are not printed in the report.

Before selecting a production engine, collect at least 200 real US English recordings, including noise, quiet speech, numbers, negations, jargon, short commands, and recordings exceeding 30 seconds. Compare repaired Apple, GGML Turbo Q5, and WhisperKit variants. Choose qualifying candidates by lowest held-out WER; candidates within 0.5 percentage points are ranked by p95 latency, memory, then download size. The release checklist defines qualification budgets. Synthetic smoke results do not qualify an engine.
