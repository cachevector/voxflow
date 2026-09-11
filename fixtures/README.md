# Speech benchmark fixtures

Input for `cargo run -p voxflow-benchmark -- fixtures/speech.jsonl`. The audio is
not committed — these are your recordings, and the runner never writes audio to
disk.

## Recording requirements

Every WAV must be **16 kHz, mono, PCM signed 16-bit**, or the runner rejects it
with `<path> must be 16 kHz mono PCM16`. Convert anything you already have:

```bash
ffmpeg -i input.m4a -ar 16000 -ac 1 -c:a pcm_s16le fixtures/audio/001.wav
```

## The manifest

`speech.jsonl` is one JSON object per line. Paths are resolved relative to the
JSONL file itself.

| Field | Required | Meaning |
|---|---|---|
| `wav` | yes | Path to the recording. |
| `reference` | yes | What you actually said, written correctly. This is the ground truth WER is measured against. |
| `dictionary_terms` | no | Vocabulary terms for this clip. Fed to Apple Speech as contextual strings and to Whisper in its initial prompt, then scored for exact-match accuracy. |
| `noisy` | no | `true` for clips recorded with background noise. Reported as a separate fallback rate. |
| `locale` | no | BCP-47 locale, defaults to `en-US`. |

## What you get

A JSON report with `wer`, `dictionary_exact_accuracy`, `fallback_rate`,
`clean_fallback_rate`, `noisy_fallback_rate`, `latency_p50_ms`, and
`latency_p95_ms`.

Run the previous local baseline for comparison with
`--model small.en`; the default is the current `large-v3-turbo-q5_0` fallback.

## Coverage worth having

Aim for a spread rather than a pile of easy clips: short commands and long
dictation, clean and noisy, and some carrying the jargon you actually use —
that last group is what `dictionary_exact_accuracy` measures.
