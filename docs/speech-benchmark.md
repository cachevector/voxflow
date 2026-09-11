# Speech benchmark

The macOS-only benchmark runner measures the Automatic engine against local 16 kHz mono PCM16 WAV fixtures:

```bash
cargo run -p voxflow-benchmark -- fixtures/speech.jsonl
```

Use `--model small.en` to establish the previous local baseline, then run the default `large-v3-turbo-q5_0` model for comparison.

Each JSONL row has this shape:

```json
{"wav":"audio/001.wav","reference":"Deploy VoxFlow to Cloudflare.","dictionary_terms":["VoxFlow","Cloudflare"],"locale":"en-IN","noisy":false}
```

Paths are relative to the JSONL file. The JSON report contains WER, exact dictionary-term accuracy, total/clean/noisy fallback rates, and finalization p50/p95. Fixtures are read as input; the runner and app never record audio to disk.
