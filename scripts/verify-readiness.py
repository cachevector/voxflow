#!/usr/bin/env python3
"""Fail closed until independently collected release evidence meets the contract."""
import json
import math
import subprocess
import sys
from pathlib import Path


def validate(report, commit):
    failures = []
    if report.get("schema_version") != 1:
        failures.append("unsupported readiness schema")
    if report.get("candidate_commit") != commit:
        failures.append("evidence must identify the exact candidate commit")
    if report.get("selected_engine") not in ("apple", "whisper", "whisperkit"):
        failures.append("select a benchmark-qualified engine")
    if report.get("locale") != "en-US" or report.get("corpus_kind") != "real":
        failures.append("qualification requires real US English recordings")
    checks = {
        "corpus_recordings": (200, None), "clean_wer": (0, .08), "noisy_wer": (0, .15),
        "technical_recall": (.95, 1), "numbers_negations_accuracy": (.98, 1),
        "silence_trials": (100, None), "silence_insertions": (0, 0),
        "m4_p50_ms": (0, 500), "m4_p95_ms": (0, 1000), "m1_p95_ms": (0, 1500),
        "idle_cpu_percent": (0, 2), "ready_memory_gb": (0, 3),
        "soak_sessions": (1000, None), "daily_use_days": (7, None),
        "unresolved_critical_defects": (0, 0),
    }
    for key, (minimum, maximum) in checks.items():
        value = report.get(key)
        if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
            failures.append(f"{key}: measurement missing")
        elif value < minimum or (maximum is not None and value > maximum):
            failures.append(f"{key}: outside release budget")
    for key in ("idle_30s_passed", "idle_5min_passed", "offline_network_verified",
                "idle_microphone_verified", "hardware_app_matrix_passed", "fresh_install_upgrade_passed"):
        if report.get(key) is not True:
            failures.append(f"{key}: validation missing")
    evidence = report.get("evidence")
    if not isinstance(evidence, list) or not evidence or any(not isinstance(v, str) or not v.strip() for v in evidence):
        failures.append("attach reviewable benchmark and hardware-test evidence")
    return failures


if __name__ == "__main__":
    report = json.loads(Path(sys.argv[1] if len(sys.argv) > 1 else "release/readiness.json").read_text())
    commit = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    errors = validate(report, commit)
    engine = json.loads(Path("release/engine.json").read_text())
    if engine.get("qualified") is not True or engine.get("engine") != report.get("selected_engine") or engine.get("model") != report.get("selected_model"):
        errors.append("the compiled engine selection must match the qualified candidate")
    if subprocess.run(["git", "diff", "--quiet", "HEAD"], check=False).returncode != 0:
        errors.append("tracked source changes must be committed before qualification")
    if errors:
        print("Release blocked:\n" + "\n".join(f"- {error}" for error in errors), file=sys.stderr)
        sys.exit(1)
    print("Release evidence meets production gates.")
