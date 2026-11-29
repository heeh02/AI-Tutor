"""Camera acceptance fixtures never invoke the device diagnostic."""
import contextlib
from datetime import datetime, timezone
import io
import json
import os
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

import release_camera_smoke as adapter
from release_artifacts import ArtifactError, hash_file
from test_release_install_smoke import synthetic_bundle


HERE = Path(__file__).resolve().parent
START = 1800000000
END = START + 90
PINS = {"method_sha256": "1"*64, "script_sha256": "2"*64, "helper_sha256": "3"*64, "executable_sha256": "4"*64}


def completed(pins=PINS):
    return {"method_id": adapter.METHOD_ID, **pins, "passed": True,
            "checked_at": datetime.fromtimestamp(END, timezone.utc).isoformat(),
            "production_database_opened": False, "raw_media_saved": False,
            "physical_gimbal_stationarity_claimed": False, "browser_used": False,
            "audio_api_calls": 0, "target_selection_api_calls": 0, "ptz_api_calls": 0,
            "diagnostic_dependencies": adapter.PACKAGES.copy(),
            "assets": {k: {"sha256": v, "bytes": 100} for k, v in adapter.camera.ASSETS.items()},
            "selected_device_id_sha256": "c"*64, "enumerated_camera_count": 1,
            "phases": [{"id": name, "status": "completed", "requested_seconds": sec, "requested_ack_delay_ms": delay,
                        "camera_epoch_sha256": ("b" if name == "reopened" else "a")*64, "frames": 10,
                        "clock_invalid_frames": 1} for name, sec, delay in adapter.PHASES],
            "owner": {"descriptor_bound": True, "owned_process_reaped": True, "shutdown_http_accepted": True,
                      "forced_owned_process_stop": False, "exit_code": 0},
            "protected_before_sha256": dict.fromkeys(adapter.camera.PROTECTED),
            "protected_after_sha256": dict.fromkeys(adapter.camera.PROTECTED), "protected_files_unchanged": True,
            "closes": [{"camera_closed": True, "workers_alive": 0, "observed_worker_count": n} for n in (1, 2, 2)],
            "worker_processes_observed": [{"pid": 200+n, "created": 10000+n} for n in range(2)],
            "worker_cleanup_confirmed": True}


def absent(pins=PINS):
    raw = completed(pins)
    del raw["selected_device_id_sha256"]
    raw.update(passed=False, enumerated_camera_count=0, error_code=adapter.ABSENT_CAMERA,
               phases=[{"id": name, "status": "not_run"} for name, _, _ in adapter.PHASES],
               worker_processes_observed=[], worker_cleanup_confirmed=False,
               closes=[{"camera_closed": True, "workers_alive": 0, "observed_worker_count": 0}])
    return raw


class CameraReceiptTests(unittest.TestCase):
    def test_completed_requires_independent_reopen_and_returns_only_whitelisted_fields(self):
        raw = completed()
        raw["device_name"] = "PRIVATE-FIXTURE"
        result = adapter.evaluate(raw, 0, PINS, START, END)
        self.assertEqual(result[:4], ("PASS", None, 0, True))
        self.assertEqual([p["id"] for p in result[4]["phases"]], ["normal", "slow_ack", "reopened"])
        self.assertNotIn("PRIVATE-FIXTURE", json.dumps(result))
        raw["phases"][-1]["camera_epoch_sha256"] = "a"*64
        with self.assertRaisesRegex(ValueError, "reopen"):
            adapter.evaluate(raw, 0, PINS, START, END)

    def test_wrong_hash_stale_timestamp_short_run_and_false_phase_are_executor_errors(self):
        alterations = [("method_sha256", "0"*64), ("checked_at", datetime.fromtimestamp(START-10, timezone.utc).isoformat()),
                       ("audio_api_calls", False)]
        for name, replacement in alterations:
            with self.subTest(name=name):
                raw = completed()
                raw[name] = replacement
                with self.assertRaises(ValueError):
                    adapter.evaluate(raw, 0, PINS, START, END)
        with self.assertRaises(ValueError):
            adapter.evaluate(completed(), 0, PINS, END-1, END)
        raw = completed()
        raw["phases"][1]["requested_seconds"] = 2
        with self.assertRaisesRegex(ValueError, "duration"):
            adapter.evaluate(raw, 0, PINS, START, END)

    def test_absence_of_single_authorized_camera_and_owned_shutdown_are_distinct(self):
        raw = absent()
        self.assertEqual(adapter.evaluate(raw, 1, PINS, START, END)[:4], ("NOT_RUN", "ENV_REQUIRED", 2, True))
        raw["owner"]["shutdown_http_accepted"] = False
        self.assertEqual(adapter.evaluate(raw, 1, PINS, START, END)[:4], ("NOT_RUN", "EXECUTOR_ERROR", 3, False))

    def test_known_assertions_unknown_diagnostic_and_partial_cleanup(self):
        raw = completed()
        raw.update(passed=False, error_code="second_jpeg_before_ack")
        self.assertEqual(adapter.evaluate(raw, 1, PINS, START, END)[:4], ("FAIL", "PRODUCT_ASSERTION", 1, True))
        raw["main_cleanup_error"] = "worker_alive_after_main_exit"
        self.assertEqual(adapter.evaluate(raw, 1, PINS, START, END)[:4], ("FAIL", "PRODUCT_ASSERTION", 1, False))
        raw["error_code"] = "diagnostic_TypeError"
        self.assertEqual(adapter.evaluate(raw, 1, PINS, START, END)[:4], ("NOT_RUN", "EXECUTOR_ERROR", 3, False))


class CameraDispatchTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="camera receipt fixtures ")
        self.addCleanup(self.temp.cleanup)
        self.work = Path(self.temp.name)
        self.args = adapter.parser().parse_args(["--root", str(HERE.parents[1]), "--exe", str(self.work/"fixture.exe"),
              "--ui", str(self.work/"ui"), "--manifest", str(self.work/"manifest.json"), "--manifest-sha256", "f"*64,
              "--output", str(self.work/"probe"), "--report", str(self.work/"receipt.json")])
        self.record = {"git": {"dirty": False, "sha": "a"*40}, "executable": {"sha256": PINS["executable_sha256"]}}
        self.addCleanup(patch.stopall)
        patch.dict(os.environ, {"AI_TUTOR_ACCEPTANCE_RUN_ID": "synthetic-run", "AI_TUTOR_ACCEPTANCE_CASE_ID": "f.field_camera",
                                "AI_TUTOR_ACCEPTANCE_FREEZE_SHA256": "9"*64}).start()
        self.redirect = contextlib.redirect_stdout(io.StringIO())
        self.redirect.__enter__()
        self.addCleanup(self.redirect.__exit__, None, None, None)

    def report(self):
        return json.loads(self.args.report.read_bytes())

    def test_no_grant_or_nonwindows_never_starts_probe(self):
        for auth, host, reason in [(False, "Windows", "NOT_AUTHORIZED"), (True, "Linux", "ENV_REQUIRED")]:
            with self.subTest(host=host):
                self.args.output = self.work/("probe-"+host)
                self.args.report = self.work/(host+".json")
                self.args.real_single_camera = auth
                with patch.object(adapter, "verified_candidate", return_value=self.record), \
                     patch.object(adapter.platform, "system", return_value=host), \
                     patch.object(adapter, "prerequisites", side_effect=AssertionError):
                    self.assertEqual(adapter.run(self.args, launcher=lambda *a: self.fail("Device launch")), 2)
                self.assertEqual(self.report()["reason"], reason)
                self.assertEqual(self.report()["evidence_files"], {})
                self.assertFalse(self.report()["cleanup"]["probe_started"])

    def test_bad_real_candidate_pin_prevents_device_even_when_granted(self):
        bundle = synthetic_bundle(self.work/"synthetic", "camera", ["bin/local-asr/example.py"])
        self.args.root, self.args.exe, self.args.ui = bundle.root, bundle.directory/"bin/ai-tutor.exe", bundle.directory/"ui"
        self.args.manifest, self.args.real_single_camera = bundle.directory/"candidate-manifest.json", True
        self.assertEqual(adapter.run(self.args, launcher=lambda *a: self.fail("Device launch")), 3)
        self.assertEqual(self.report()["reason"], "EXECUTOR_ERROR")
        self.assertFalse(self.report()["cleanup"]["probe_started"])

    def test_missing_pinned_package_prevents_launch(self):
        self.args.real_single_camera = True
        with patch.object(adapter, "verified_candidate", return_value=self.record), \
             patch.object(adapter.platform, "system", return_value="Windows"), \
             patch.object(adapter.platform, "machine", return_value="AMD64"), \
             patch.dict(adapter.camera.ASSETS, {}, clear=True), \
             patch.object(adapter.importlib.metadata, "version", return_value="0.0"):
            self.assertEqual(adapter.run(self.args, launcher=lambda *a: self.fail("Device launch")), 2)
        self.assertFalse(self.report()["cleanup"]["probe_started"])

    def test_synthetic_child_keeps_bound_redacted_evidence_and_cleans_owned_fixture(self):
        self.args.real_single_camera = True
        saved_scratch = []
        def fake_child(args, destination):
            saved_scratch.append(destination.parent)
            destination.mkdir()
            pins = {**adapter.source_hashes(args.root), "executable_sha256": PINS["executable_sha256"]}
            raw = absent(pins)
            raw.update(checked_at=datetime.now(timezone.utc).isoformat(), device_name="PRIVATE-SYNTHETIC-ONLY")
            (destination/"report.json").write_text(json.dumps(raw), encoding="utf-8")
            (destination/"fixture-token.txt").write_text("PRIVATE-SYNTHETIC-ONLY", encoding="utf-8")
            return 1
        with patch.object(adapter, "verified_candidate", return_value=self.record), \
             patch.object(adapter.platform, "system", return_value="Windows"), \
             patch.object(adapter.platform, "machine", return_value="AMD64"), patch.object(adapter, "prerequisites"):
            self.assertEqual(adapter.run(self.args, launcher=fake_child), 2)
        raw_saved = self.work/"probe/raw-camera/report.json"
        report = self.report()
        self.assertEqual((report["status"], report["reason"]), ("NOT_RUN", "ENV_REQUIRED"))
        self.assertTrue(report["cleanup"]["confirmed"])
        self.assertFalse(saved_scratch[0].exists())
        self.assertEqual(report["evidence_files"], {"probe/raw-camera/report.json": hash_file(raw_saved)})
        self.assertEqual(report["run_id"], "synthetic-run")
        self.assertEqual(report["freeze_sha256"], "9"*64)
        self.assertNotIn("PRIVATE-SYNTHETIC-ONLY", raw_saved.read_text(encoding="utf-8")+self.args.report.read_text(encoding="utf-8"))

    def test_changed_candidate_after_real_product_assertion_prevents_attribution(self):
        self.args.real_single_camera = True
        def fake_child(args, destination):
            destination.mkdir()
            raw = completed({**adapter.source_hashes(args.root), "executable_sha256": PINS["executable_sha256"]})
            raw.update(checked_at=datetime.now(timezone.utc).isoformat(), passed=False, error_code="frame_stream_stalled")
            (destination/"report.json").write_text(json.dumps(raw), encoding="utf-8")
            return 1
        with patch.object(adapter, "verified_candidate", side_effect=[self.record, ArtifactError("Candidate changed")]), \
             patch.object(adapter.platform, "system", return_value="Windows"), \
             patch.object(adapter.platform, "machine", return_value="AMD64"), patch.object(adapter, "prerequisites"):
            self.assertEqual(adapter.run(self.args, launcher=fake_child), 3)
        self.assertEqual(self.report()["reason"], "EXECUTOR_ERROR")


if __name__ == "__main__":
    unittest.main()
