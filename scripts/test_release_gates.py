import copy
import importlib.util
import json
import unittest
from pathlib import Path


def load(name):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


verify = load("verify-readiness")
select = load("select-engine")


class ReleaseGateTests(unittest.TestCase):
    def test_empty_template_cannot_release(self):
        template = json.loads((Path(__file__).parent.parent / "release/readiness.json").read_text())
        self.assertGreater(len(verify.validate(template, "test-commit")), 10)

    def test_non_finite_values_and_booleans_are_not_measurements(self):
        report = {"schema_version": 1, "candidate_commit": "test", "selected_engine": "whisper",
                  "clean_wer": float("nan"), "m4_p95_ms": True, "evidence": []}
        errors = verify.validate(report, "different-commit")
        self.assertTrue(any("exact candidate" in error for error in errors))
        self.assertTrue(any("clean_wer" in error for error in errors))
        self.assertTrue(any("m4_p95_ms" in error for error in errors))

    def candidates(self):
        # Synthetic unit-test metadata; never emitted as release evidence.
        base = {"corpus_kind": "real", "locale": "en-US", "corpus_recordings": 200,
                "clean_wer": .04, "noisy_wer": .09, "technical_recall": .98,
                "numbers_negations_accuracy": 1, "m4_p50_ms": 300, "m4_p95_ms": 800,
                "m1_p95_ms": 1200, "ready_memory_gb": 2, "idle_cpu_percent": 1,
                "download_bytes": 1000, "heldout_wer": .05,
                "idle_30s_passed": True, "idle_5min_passed": True}
        return [dict(base, selected_engine=engine, selected_model=model) for engine, model in
                [("apple", "DictationTranscriber"), ("whisper", "large-v3-turbo-q5_0"),
                 ("whisperkit", "base"), ("whisperkit", "small"), ("whisperkit", "turbo")]]

    def test_missing_comparison_or_failed_gates_never_choose_a_default(self):
        with self.assertRaises(ValueError):
            select.choose(self.candidates()[:1])
        candidates = self.candidates()
        for candidate in candidates:
            candidate["corpus_kind"] = "synthetic"
        with self.assertRaises(ValueError):
            select.choose(candidates)

    def test_near_tied_accuracy_prefers_lower_latency(self):
        candidates = self.candidates()
        candidates[1]["heldout_wer"] = .046
        candidates[2]["m4_p95_ms"] = 600
        winner = select.choose(candidates)
        self.assertEqual((winner["engine"], winner["model"]), ("whisperkit", "base"))
        worse = copy.deepcopy(candidates)
        worse[2]["heldout_wer"] = .06
        self.assertNotEqual(select.choose(worse)["model"], "base")
