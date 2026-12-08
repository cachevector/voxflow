# Release budgets

These are acceptance gates, not measured product claims. Performance must be measured in optimized builds on macOS 26 and the current supported macOS version.

| Metric | Gate |
|---|---|
| Clean real US English WER | ≤8% |
| Noisy real US English WER | ≤15% |
| Technical-term recall | ≥95% |
| Numbers and negations | ≥98% |
| Warm release-to-paste, 2–10 seconds of speech, M4 | p50 ≤500 ms, p95 ≤1 second |
| Warm release-to-paste, M1/8 GB | p95 ≤1.5 seconds |
| Idle recovery, 30 seconds and five minutes | Same latency budgets |
| Idle app CPU, five-minute average | ≤2% |
| Ready-state app memory | ≤3 GB |
| Silence/noise-only trials | No insertion in 100 trials |
| Reliability | 1,000 sessions and seven days of daily use without critical defects |

Capture startup, inference, paste dispatch, clipboard restoration, and readiness for another recording are distinct measurements. File benchmark latency is not release-to-paste latency. Clipboard restoration is asynchronous and must not inflate the paste-dispatch metric. Bluetooth startup can deliver digital silence; record first-sample and first-signal timing separately in hardware validation.
