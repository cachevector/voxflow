#!/usr/bin/env python3
"""Select a local backend only from reviewed, real-voice candidate summaries."""
import json
import math
import sys
from pathlib import Path


def choose(candidates):
    kinds = {c.get("selected_engine") for c in candidates}
    wk_models = {c.get("selected_model") for c in candidates if c.get("selected_engine") == "whisperkit"}
    if not {"apple", "whisper", "whisperkit"}.issubset(kinds) or len(wk_models) < 3:
        raise ValueError("Compare Apple, whisper.cpp, and three WhisperKit variants before selecting")
    bounds = {"clean_wer": (0, .08), "noisy_wer": (0, .15), "technical_recall": (.95, 1),
              "numbers_negations_accuracy": (.98, 1), "m4_p50_ms": (0, 500),
              "m4_p95_ms": (0, 1000), "m1_p95_ms": (0, 1500),
              "ready_memory_gb": (0, 3), "idle_cpu_percent": (0, 2),
              "download_bytes": (0, math.inf), "heldout_wer": (0, 1)}
    eligible = []
    for candidate in candidates:
        if candidate.get("corpus_kind") != "real" or candidate.get("locale") != "en-US" or candidate.get("corpus_recordings", 0) < 200:
            continue
        if candidate.get("idle_30s_passed") is not True or candidate.get("idle_5min_passed") is not True:
            continue
        valid = True
        for key, (minimum, maximum) in bounds.items():
            value = candidate.get(key)
            if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value) or not minimum <= value <= maximum:
                valid = False
                break
        if valid and candidate.get("selected_model"):
            eligible.append(candidate)
    if not eligible:
        raise ValueError("No candidate meets the US English accuracy, latency, and resource gates")
    best_wer = min(c["heldout_wer"] for c in eligible)
    tied = [c for c in eligible if c["heldout_wer"] <= best_wer + .005]
    winner = min(tied, key=lambda c: (c["m4_p95_ms"], c["ready_memory_gb"], c["download_bytes"], c["selected_engine"], c["selected_model"]))
    return {"qualified": True, "engine": winner["selected_engine"], "model": winner["selected_model"], "locale": "en-US"}


if __name__ == "__main__":
    try:
        print(json.dumps(choose([json.loads(Path(path).read_text()) for path in sys.argv[1:]]), indent=2))
    except (ValueError, TypeError) as error:
        sys.exit(str(error))
