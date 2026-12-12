"""Synthetic B failure reports. No browser, child process or real identity is involved."""
import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from wave_diagnostic import LIMIT, project


class WaveDiagnosticTests(unittest.TestCase):
    pins = ("a" * 40, "b" * 64, "c" * 64)

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.file = self.root / "product-complete-2026-11-30T12-00-00.000Z-123" / "report.json"
        self.file.parent.mkdir()
        candidate, ui, host = self.pins
        private = "canary-private-identity-request-execution-url-body-stack"
        self.row = {
            "status": "FAIL", "scenario": "complete", "error": private, "screenshot": private,
            "assets": {"mode": "pinned_dist", "git": {"sha": candidate, "dirty": False}, "manifest_sha256": ui},
            "inputs": {"parent_executable_sha256": host}, "owner_states": [{"request_id": private}],
            "readiness": {"state": "ready", "reason": None},
            "observed": {"http": [["POST", "/api/companion/motion/claim", 400],
                                  ["GET", "/api/companion/motion/claim", 200]], "omitted_http": 0},
            "trace": {"requests": [["/api/companion/motion/plan", None, None],
                                   ["/api/companion/motion/receipt", "started", private],
                                   ["/api/companion/motion/receipt", "interrupted", private]],
                      "responses": [[private, 400, private, private, private, private]],
                      "state": {"phase": "started", "binding": private, "controller": {"execution_id": private},
                                "current": {"state": "warming", "reason": "frame_gap", "other": private},
                                "measured": {"state": "unavailable", "reason": private},
                                "local": [[i, "started", None, 0] for i in range(1, 5)]
                                         + [[5, "interrupted", "frame_gap", 130.25]]}}}

    def save(self):
        raw = json.dumps(self.row).encode()
        self.file.write_bytes(raw)
        return hashlib.sha256(raw).hexdigest()

    def test_only_pinned_counters_and_four_fixed_vocabulary_receipts(self):
        digest = self.save()
        value = project(self.root, *self.pins, digest)
        self.assertEqual([value[k] for k in ("candidate", "ui_manifest_sha256", "parent_executable_sha256", "report_sha256")],
                         [*self.pins, digest])
        self.assertEqual(value["post_request_counts"], dict(plan=1, claim=0, receipt=2, register=0))
        self.assertEqual(value["post_http_status_counts"], dict(plan={}, claim={"400": 1}, receipt={}, register={}))
        self.assertEqual(value["phase"], "started")
        self.assertEqual(value["renderer_readiness"], {"before_gesture": {"state": "ready", "reason": None},
            "at_failure": {"state": "warming", "reason": "frame_gap"},
            "original_at_failure": {"state": "unavailable", "reason": None}})
        self.assertEqual(value["local_receipts"], [{"status": "started", "reason": None, "elapsed_ms": 0}] * 3
                         + [{"status": "interrupted", "reason": "frame_gap", "elapsed_ms": 130.25}])
        self.assertEqual(value["missing"], ["earlier_local_receipts", "readiness_reason_original_at_failure"])
        for secret in ("canary", "/api/", "owner_states", "receipt_seq", "controller", "execution_id", "screenshot"):
            self.assertNotIn(secret, json.dumps(value))

    def test_mismatched_bindings_and_changed_report_cannot_supply_observations(self):
        digest = self.save()
        for i, key in enumerate(("candidate_unverified", "ui_manifest_unverified", "parent_executable_mismatch")):
            pins = list(self.pins)
            pins[i] = "d" * len(pins[i])
            value = project(self.root, *pins)
            self.assertEqual(value["missing"], [key])
            self.assertIsNone(value["post_request_counts"])
        self.row["inputs"]["parent_executable_sha256"] = None
        self.save()
        self.assertEqual(project(self.root, *self.pins)["missing"], ["parent_executable_unavailable"])
        self.assertEqual(project(self.root, *self.pins, digest)["missing"], ["report_digest_mismatch"])
        self.row["status"] = "PASS"
        self.save()
        self.assertEqual(project(self.root, *self.pins)["missing"], ["not_product_complete_failure"])

    def test_missing_is_distinct_from_empty_and_unrecognized_values_are_dropped(self):
        self.row["observed"] = {"http": [], "omitted_http": 2}
        self.row["trace"]["requests"] = []
        self.row["trace"]["state"] = {"phase": ["canary"], "local": [
            [1, "canary", None, 0], [2, "interrupted", "canary", True]]}
        self.save()
        value = project(self.root, *self.pins)
        self.assertEqual(list(value["post_request_counts"].values()), [0] * 4)
        self.assertIn("complete_http_responses", value["missing"])
        self.assertIn("phase", value["missing"])
        self.assertEqual(value["local_receipts"], [{"status": "interrupted", "reason": None, "elapsed_ms": None}])
        self.assertNotIn("canary", json.dumps(value))
        self.row["observed"]["http"] = [["POST", "/api/companion/motion/plan", True]]
        self.row["trace"]["requests"] = [["/api/companion/motion/plan", {}, None]]
        self.save()
        value = project(self.root, *self.pins)
        self.assertIsNone(value["post_request_counts"])
        self.assertIsNone(value["post_http_status_counts"])

    def test_single_bounded_report_no_selection_by_recency(self):
        self.assertEqual(project(self.root, *self.pins)["missing"], ["product_report_missing"])
        self.save()
        self.file.write_bytes(self.file.read_bytes().ljust(LIMIT, b" "))
        self.assertIsNotNone(project(self.root, *self.pins)["phase"])
        with self.file.open("ab") as stream:
            stream.write(b" ")
        self.assertEqual(project(self.root, *self.pins)["missing"], ["report_too_large"])
        self.file.write_text('{"status":"FAIL","status":"PASS"}')
        self.assertEqual(project(self.root, *self.pins)["missing"], ["report_unreadable"])
        (self.root / "product-complete-second").mkdir()
        self.assertEqual(project(self.root, *self.pins)["missing"], ["multiple_product_reports"])


if __name__ == "__main__":
    unittest.main()
