"""Cross the real C6 writer/reader boundary with scripted C3 responses and no model or device."""
from contextlib import redirect_stdout
from datetime import datetime, timedelta, timezone
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch
import uuid

import c_acceptance_batch as c6
import c_motion_probe as motion
import c_voice_probe as voice
import input_capture_reopen_smoke as mic
import release_acceptance as central
import release_model_batch as adapter
import release_preflight as pre

HERE = Path(__file__).resolve().parent


def write(path, obj):
    path.write_text(json.dumps(obj), encoding="utf-8")


class ModelBatchTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.top = Path(temporary.name)
        self.root = self.top / "source"
        self.root.mkdir()
        self.release = self.top / "candidate"
        self.release.write_bytes(b"synthetic executable bytes read for a digest, never launched")
        def git(*args):
            return subprocess.check_output(["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                                            "-c", "commit.gpgsign=false", "-C", str(self.root), *args]).decode().strip()
        git("init", "-q")
        git("commit", "--allow-empty", "-qm", "frozen fixture")
        self.binding = dict(source_sha=git("rev-parse", "HEAD"), candidate_manifest_sha256="f" * 64,
                            executable_sha256=c6.file_digest(self.release))
        self.before = datetime.now(timezone.utc) - timedelta(seconds=10)
        self.after = self.before + timedelta(hours=1)
        self.window = dict(start_utc=self.before.isoformat(), end_utc=self.after.isoformat())
        self.config = self.top / "config.json"
        write(self.config, {"schema": "c6.environment.v1", "slot_window": self.window,
              "motion": {k: {"descriptor": "private.json", "learner_id": "private-profile", "local_fault": "injected"}
                         for k in ("omni", "fault", "deepseek")},
              "asr": {"port": 18800, "instance": "c" * 32, "first_generation": 1}, "tts": {"port": 18801}})
        self.site = {"inventory_sha256": "e"*64, "slot": "slot01", "operator": "operator01", "config": str(self.config), "config_sha256": c6.file_digest(self.config)}
        self.output = self.top / "probe"

    def response(self, name):
        group, operation, *lang = name.split(".")
        source = {"schema": "c3.probe.v1", "run_id": str(uuid.uuid4()), "status": "PASS", "reason": None,
                  "area": group, "case": operation, "layer": "product_http" if group == "motion" else "model_service_http",
                  "untrusted_text": "private-raw-text-never-in-projection"}
        if group == "motion":
            provider = "deepseek_flash" if name in c6.REMOTE else "qwen_omni"
            source.update(input={"sha256": adapter.digest(motion.INSTRUCTION.encode()), "fixture": "named_wave_stay_v1"},
                          model_evidence={"provider": provider},
                          observed={"result": {"request_id": "c3-" + uuid.uuid4().hex, "execution_status": "planned_only",
                                "provider": provider, "executed": False,
                                "fallback_reason": "motion_provider_unavailable" if operation in {"fallback", "cancel-fallback"} else None}})
        else:
            text, wav, _ = voice.CLIPS[lang[0]]
            inputs = {"fixture": lang[0] + "_short", "language": lang[0], "text_sha256": adapter.digest(text.encode())}
            if operation.startswith("asr"):
                inputs.update(wav_sha256=wav, pcm_sha256="d" * 64)
                source.update(model_evidence={"provider": voice.ASR_PROVIDER, "model_version": voice.ASR_REVISION},
                              observed={"final": {"request_id": str(uuid.uuid4()), "normalized_text_sha256": "c" * 64,
                                                  "matches_fixture_normalized": True}, "asr_instance": "b" * 32})
            else:
                source.update(model_evidence={"provider": voice.OMNI_MODEL}, observed={
                    "waveform": {"sha256": "e" * 64, "frames_received_by_probe": 2400},
                    "exclusive_slot_events": {"instance_id": "b" * 32}})
            source["input"] = inputs
        return c6.Result(0, json.dumps(source).encode())

    def batch(self, case):
        selected = adapter.SELECTED[case]
        args = c6.cli().parse_args(["--candidate", self.binding["source_sha"], "--output-dir", str(self.output),
                "--release-binary", str(self.release), "--release-sha256", self.binding["executable_sha256"],
                "--config", str(self.config), "--slot", self.site["slot"], "--operator", self.site["operator"], "--live",
                *(["--allow-remote"] if case == "c.real_deepseek_fallback" else []),
                *(value for n in selected for value in ("--only", n))])
        queue = iter(selected)
        with patch.object(c6, "windows_remote_supported", return_value=True), patch.object(c6, "same_workstation_binary", return_value=True), \
                patch.dict(os.environ, {"AI_TUTOR_C3_ASR_TOKEN": "mock", "AI_TUTOR_C3_TTS_TOKEN": "mock"}):
            report, code = c6.run_batch(args, self.root, run_command=lambda *_: self.response(next(queue)))
        self.assertEqual(code, 0, [(r["case"], r["reason"]) for r in report["cases"] if r["status"] == "FAIL"])
        return report, code

    def inspect(self, case, code=0):
        return adapter.inspect_batch(case, self.output, code, self.binding, adapter.model_site_identity(self.site), self.window, self.before, self.after)

    def test_real_c6_receipts_and_wire_selected_per_scope(self):
        for case in adapter.SELECTED:
            with self.subTest(case=case):
                self.output = self.top / case
                self.batch(case)
                facts, files, clean = self.inspect(case)
                self.assertTrue(clean)
                self.assertEqual([f["check"] for f in facts], list(adapter.SELECTED[case]))
                self.assertTrue(all(f["status"] == "PASS" for f in facts))
                self.assertLessEqual(len(files), 16)
                self.assertTrue(adapter.DEPENDENCIES[case])
                self.assertFalse(any("private-raw-text" in p.read_text() for p in self.output.rglob("*.json")))

    def test_aggregation_reopens_originals_and_rejects_unsupported_release_pass(self):
        case = "c.real_omni_motion"
        self.batch(case)
        facts, files, _ = self.inspect(case)
        env_site = adapter.model_site_identity(self.site)
        self.binding["case_snapshot_sha256"] = "e" * 64
        work = self.top
        (work / "owner-console").mkdir()
        with adapter.capture_log(work / "owner-console/stdout-stderr.log") as stream:
            stream.write(b"original bounded owner CLI output")
        files.update(adapter.console_files(work))
        receipt = {"status":"NOT_RUN", "reason":"DEP_REQUIRED", "evidence_files":files, "cleanup":{"confirmed":True},
                   "observation":{"checks":facts,"owner_exit_code":0,"site":env_site,"slot_window":self.window,
                                  "unobserved_required":list(adapter.DEPENDENCIES[case]),"case_snapshot_sha256":"e"*64}}
        def replay():
            adapter.recheck_receipt(case, work, receipt, self.binding, {}, self.before, self.after, env_site)
        replay()
        receipt["status"] = "PASS"
        with self.assertRaisesRegex(ValueError, "still unavailable"):
            replay()
        receipt["status"] = "NOT_RUN"
        receipt["observation"]["checks"][0]["status"] = "FAIL"
        with self.assertRaisesRegex(ValueError, "disagree with original"):
            replay()

    def test_swapped_selected_row_missing_wire_unselected_execution_and_late_batch_are_rejected(self):
        case = "c.real_omni_motion"
        batch, _ = self.batch(case)
        original_exe = self.binding["executable_sha256"]
        self.binding["executable_sha256"] = "1" * 64
        with self.assertRaisesRegex(ValueError, "executable identity"):
            self.inspect(case)
        self.binding["executable_sha256"] = original_exe
        folder = self.output / batch["batch_run_id"]
        first = next(r for r in batch["cases"] if r["case"] == adapter.SELECTED[case][0])
        wire = folder / first["source"]["wire_projection"]["file"]
        original = wire.read_bytes()
        wire.unlink()
        with self.assertRaises(ValueError):
            self.inspect(case)
        wire.write_bytes(original)
        row_file = folder / (first["case_run_id"] + ".json")
        saved = row_file.read_bytes()
        write(row_file, {**first, "batch_run_id": str(uuid.uuid4())})
        with self.assertRaisesRegex(ValueError, "C6 case receipt"):
            self.inspect(case)
        row_file.write_bytes(saved)
        other = next(r for r in batch["cases"] if r["status"] == "NOT_RUN")
        other["executed"] = True
        write(folder / "summary.json", batch)
        with self.assertRaisesRegex(ValueError, "outside authorized scope"):
            self.inspect(case)
        other["executed"] = False
        batch["finished_utc"] = (self.after + timedelta(minutes=1)).isoformat()
        write(folder / "summary.json", batch)
        with self.assertRaisesRegex(ValueError, "stale or incomplete"):
            self.inspect(case)

    def test_failed_live_request_keeps_its_product_assertion_and_quarantines_the_slot(self):
        case = "c.real_omni_motion"
        preserved = self.response
        def counterexample(name):
            result = preserved(name)
            if name != "motion.omni":
                return result
            source = json.loads(result.output)
            source.update(status="FAIL", reason="named_wave_requested_duration_mismatch")
            return c6.Result(1, json.dumps(source).encode())
        selected = iter(adapter.SELECTED[case])
        args = c6.cli().parse_args(["--candidate",self.binding["source_sha"],"--output-dir",str(self.output),
            "--release-binary",str(self.release),"--release-sha256",self.binding["executable_sha256"],"--config",str(self.config),
            "--slot",self.site["slot"],"--operator",self.site["operator"],"--live","--only","motion.omni","--only","motion.cancel-recover"])
        with patch.object(c6, "same_workstation_binary",return_value=True):
            _, code = c6.run_batch(args, self.root, run_command=lambda *_: counterexample(next(selected)))
        facts, _, clean = self.inspect(case, code)
        self.assertFalse(clean)
        self.assertTrue(facts[0]["product_assertion"])
        self.assertEqual(facts[0]["failed_assertion"],"named_wave_requested_duration_mismatch")
        self.assertEqual(facts[1]["status"],"PASS")

    def test_external_inventory_and_private_config_are_pinned_and_replay_rejected(self):
        receipt = self.top / "inventory.json"
        driver = self.top / "driver.json"
        write(driver, {"private_hardware": "operator-local-only"})
        entry = {"path": driver.name, "sha256": c6.file_digest(driver)}
        inventory = {"schema": "f.model-site.v1", **self.binding, "slot_label_sha256": adapter.digest(b"slot01"),
                     **dict.fromkeys(("driver", "device_topology", "omni_manifest", "asr_manifest"), entry)}
        write(receipt, inventory)
        self.site.update(inventory=str(receipt), inventory_sha256=c6.file_digest(receipt))
        config, _, projected = adapter.model_site("c.synthetic_voice", self.site, self.binding)
        self.assertTrue(Path(config["motion"]["omni"]["descriptor"]).is_absolute())
        self.assertEqual(set(projected.values()), {entry["sha256"]})
        self.assertNotIn("private_hardware", repr(projected))
        with self.assertRaisesRegex(ValueError, "identity mismatch"):
            adapter.model_site("c.synthetic_voice", self.site, {**self.binding, "source_sha": "e" * 40})
        write(driver, {"different": "driver evidence"})
        with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
            adapter.model_site("c.synthetic_voice", self.site, self.binding)

    def test_without_central_grants_or_platform_no_child_is_created(self):
        for case, auth, platform, reason in (
            ("c.real_deepseek_fallback", ["local_omni_inference"], "win32", "NOT_AUTHORIZED"),
            ("c.field_microphone", [], "win32", "NOT_AUTHORIZED"),
            ("c.field_microphone", ["physical_microphone"], "linux", "ENV_REQUIRED"),
            ("c.field_microphone", ["physical_microphone"], "win32", "ENV_REQUIRED"),
            ("c.synthetic_voice", ["local_voice_inference"], "win32", "ENV_REQUIRED"),
        ):
            with self.subTest(case=case, reason=reason):
                work = self.top / uuid.uuid4().hex
                work.mkdir()
                context = {"case_id": case, "run_id": uuid.uuid4().hex, "freeze_sha256": "1" * 64,
                           "case_snapshot_sha256": "2" * 64, **self.binding, "authorizations": json.dumps(auth)}
                env = {"AI_TUTOR_ACCEPTANCE_" + k.upper(): v for k, v in context.items()}
                env.update(AI_TUTOR_C_SLOT_FILE=str(self.config), AI_TUTOR_C_SLOT_SHA256=c6.file_digest(self.config))
                with patch.dict(os.environ, env, clear=True), patch.object(adapter.sys, "platform", platform), \
                        patch.object(adapter, "candidate"), patch.object(adapter, "invoke", side_effect=AssertionError("probe started")):
                    code = adapter.main(["--root", str(self.root), "--exe", str(self.release), "--ui", str(self.top),
                           "--manifest", str(self.top / "manifest.json"), "--manifest-sha256", self.binding["candidate_manifest_sha256"],
                           "--output", str(work / "probe"), "--report", str(work / "probe-report.json")])
                self.assertEqual(code, 2)
                raw = json.loads((work / "probe-report.json").read_bytes())
                self.assertEqual((raw["status"], raw["reason"], raw["cleanup"]["confirmed"]), ("NOT_RUN", reason, True))

    def test_scoped_case_ids_reject_unreviewed_owner_or_exit_only_before_launch_and_at_replay(self):
        catalog = json.loads((HERE / "release_cases_v1.json").read_bytes())
        rows = {r["case_id"]: r for r in pre.validate_catalog(catalog)}
        for cid in pre.MODEL_DEVICE_SCOPES:
            row = rows[cid]
            for change in ({"argv": ["{python}", "scripts/validation/c_acceptance_batch.py", "release", "--case", cid]},
                           {"argv": ["{python}", "unreviewed.py", pre.MODEL_DEVICE_ADAPTER]}, {"result_format": "exit_code"},
                           {"requirements": {**row["requirements"], "authorizations": []}}, {"resources": []}, {"required": False}):
                with self.subTest(case=cid, change=change), self.assertRaises(pre.PreflightError):
                    pre.validate_catalog({**catalog, "cases": [{**row, **change}]})
                with self.assertRaises(pre.PreflightError):
                    central.parse_probe({**row, **change}, self.top, {}, 0)

    def test_operator_pin_and_scope_belong_to_one_run_and_are_never_inherited(self):
        rows = {r["case_id"]: r for r in json.loads((HERE / "release_cases_v1.json").read_bytes())["cases"]}
        row = rows["c.field_microphone"]
        pin = "b"*64
        name = "AI_TUTOR_ACCEPTANCE_PHYSICAL_MICROPHONE_KEY_SET_SHA256"
        valid = {"authorizations": ["physical_microphone"], pre.MICROPHONE_PIN: pin, "occupancy": {"microphone": "free"}}
        for invalid in ("", "B"*64, "a"*63, False, None):
            with self.subTest(invalid=invalid), self.assertRaises(pre.PreflightError):
                pre.validate_context({**valid, pre.MICROPHONE_PIN: invalid})
        with patch.dict(os.environ, {name:"a"*64, "AI_TUTOR_C_SLOT_FILE": "private-slot", "AI_TUTOR_C_SLOT_SHA256": "c"*64}):
            with patch.object(pre, "observe_host", return_value={}), patch.object(pre, "resolve_tool", return_value=True), \
                    patch.object(pre.platform, "system", return_value="Windows"), patch.object(pre.platform, "machine", return_value="AMD64"):
                self.assertEqual(pre.check_requirements(row, self.root, valid), [])
                self.assertEqual(pre.inspect_environment(self.root, valid)[pre.MICROPHONE_PIN], pin)
                unpinned = {k:v for k,v in valid.items() if k != pre.MICROPHONE_PIN}
                self.assertEqual([i["reason"] for i in pre.check_requirements(row, self.root, unpinned)], ["ENV_REQUIRED"])
                self.assertEqual([i["reason"] for i in pre.check_requirements(row, self.root, {**valid, "authorizations":[]})],
                                 ["NOT_AUTHORIZED"])
            with self.assertRaisesRegex(ValueError, "authorization or endpoint pin"):
                central.case_environment(row, self.binding, unpinned)
            env = central.case_environment(row, self.binding, valid)
            self.assertEqual(env[name], pin)
            self.assertNotIn("AI_TUTOR_C_SLOT_FILE", env)
            self.assertNotIn("AI_TUTOR_C_SLOT_SHA256", env)
            self.assertNotIn(name, central.case_environment(rows["c.synthetic_voice"], self.binding, valid))
            self.assertNotIn(name, central.case_environment(rows["f.release.http"], self.binding, valid))

    def test_probe_checks_reviewed_hardware_pin_before_any_record_start(self):
        ui = self.top / "ui"
        ui.mkdir()
        (ui / "index.html").write_text("<html></html>")
        destination = self.top / "diagnostic"
        owner = Mock()
        owner.ready.return_value = {"learners": []}
        listed = [{"device_key": key, "stable_binding_available": True, "input_topology_revision": 1}
                  for key in ("reviewed_device", "changed_device")]
        pin = mic.catalog(listed[:1])[1]["key_set_sha256"]
        owner.call.side_effect = [listed[:1], listed[1:]]
        owner.descriptor = self.top / "absent"
        owner.process.poll.return_value = 0
        def workstation(exe, fixture, environment, receipt):
            receipt.update(shutdown_http_accepted=True, exit_code=0, forced_owned_process_stop=False)
            return owner
        with patch.object(mic, "os", SimpleNamespace(name="nt")), patch.object(mic, "CaptureWorkstation", workstation), \
                patch.object(mic, "quiet_state"), patch.object(mic, "check_isolation"), redirect_stdout(io.StringIO()):
            code = mic.run(self.root, self.release, ui, destination, pin)
        receipt = json.loads((destination/"report.json").read_bytes())
        self.assertEqual((code, receipt["outcome"], receipt["capture_start_requests"], receipt["captures"]),
                         (2, "operator_physical_binding_unavailable", 0, []))
        self.assertEqual([c.args for c in owner.call.call_args_list], [("GET", "/api/audio/devices")]*2)
        owner.start_capture.assert_not_called()
        owner.stop.assert_called_once()

    def test_capture_checks_native_tickets_separately_from_asr(self):
        checks = {"test_type": "input_capture_open_reopen_and_stale_discard", "executable_sha256": self.binding["executable_sha256"],
                  "script_sha256": c6.file_digest(HERE / "input_capture_reopen_smoke.py"),
                  "helper_sha256": {n: c6.file_digest(HERE / n) for n in ("database_compatibility_smoke.py", "input_device_binding_smoke.py")},
                  "checked_at": datetime.now(timezone.utc).isoformat(), "synthetic_fixture_only": True, "passed": True,
                  "owner": {"shutdown_http_accepted": True, "exit_code": 0, "forced_owned_process_stop": False},
                  "descriptor_removed": True, "protected_files_unchanged": True, "capture_start_requests": 2,
                  "outcome": "open_reopen_and_stale_discard_passed", "successful_open_receipts": 2, "successful_reopen_receipts": 1,
                  "expected_key_set_sha256": "e" * 64,
                  "enumeration": [{"count": 1, "key_set_sha256": "e" * 64, "input_topology_revision": 2} for _ in range(2)],
                  "captures": [{"index": i, "start_receipt_to_discard_request_ms": 313, "status": "discarded_idle_observed",
                                "final_audio_status": {"state": "idle", "recording": False}} for i in (1, 2)],
                  **dict.fromkeys(("raw_audio_saved", "production_database_opened", "asr_or_model_request_requested",
                                   "record_stop_transcription_requested", "speaker_camera_ptz_requested", "audio_sample_or_signal_inspected"), False)}
        checks["captures"][1]["stale_discard"] = {"http_status": 400, "current_recording_token_and_session_unchanged": True}
        def observe(code, endpoint="e" * 64, legacy=False):
            pins = {"scripts/validation/" + name: c6.file_digest(HERE / name) for name in
                    ("input_capture_reopen_smoke.py", "input_device_binding_smoke.py", "database_compatibility_smoke.py")}
            return adapter.inspect_capture(checks, code, pins, self.binding, self.before, self.after, endpoint, legacy=legacy)
        facts, clean = observe(0)
        self.assertTrue(clean)
        self.assertEqual(facts[0]["status"], "PASS")
        self.assertIn("c.physical_microphone_transcript_confirmation_receipt", adapter.DEPENDENCIES["c.field_microphone"])
        case = next(c for c in json.loads((HERE/"release_cases_v1.json").read_bytes())["cases"] if c["case_id"] == "c.field_microphone")
        work = self.top / "capture-case"
        (work / "probe").mkdir(parents=True)
        (work / "owner-console").mkdir()
        with adapter.capture_log(work/"owner-console/stdout-stderr.log") as stream:
            stream.write(b"only synthetic receipt metadata")
        original = work/"probe/microphone-report.json"
        write(original, checks)
        pins = {"scripts/validation/" + name: c6.file_digest(HERE/name) for name in
                ("input_capture_reopen_smoke.py", "input_device_binding_smoke.py", "database_compatibility_smoke.py")}
        binding = {**self.binding, "case_id":case["case_id"], "case_snapshot_sha256": "d"*64,
                   "run_id":uuid.uuid4().hex, "freeze_sha256":"4"*64}
        report = {"schema_version":1, "case_id":case["case_id"], "run_id":binding["run_id"], "git":{"sha":binding["source_sha"]},
                  **{k:binding[k] for k in ("freeze_sha256","executable_sha256","candidate_manifest_sha256")},
                  "status":"NOT_RUN", "reason":"DEP_REQUIRED", "cleanup":{"confirmed":True},
                  "evidence_files":{"probe/microphone-report.json":c6.file_digest(original), **adapter.console_files(work)},
                  "observation":{"case_snapshot_sha256":binding["case_snapshot_sha256"], "checks":facts,"owner_exit_code":0,
                                 "unobserved_required":list(adapter.DEPENDENCIES[case["case_id"]])}}
        def replay(expected, code=2):
            write(work/"probe-report.json", report)
            return central.parse_probe(case, work, binding, code, window=(self.before,self.after), snapshot={"probes":pins},
                                       microphone_pin=expected)
        self.assertEqual(replay("e"*64)[:2], ("NOT_RUN","DEP_REQUIRED"))
        with self.assertRaisesRegex(ValueError, "run's physical endpoint pin"):
            replay("a"*64)
        report.update(status="PASS",reason=None)
        with self.assertRaisesRegex(ValueError, "still unavailable"):
            replay("e"*64,0)
        with self.assertRaisesRegex(ValueError, "run's physical endpoint pin"):
            observe(0, "a" * 64)
        checks["enumeration"][1]["key_set_sha256"] = "a" * 64
        with self.assertRaisesRegex(ValueError, "different physical endpoint"):
            observe(0)
        checks["enumeration"][1]["key_set_sha256"] = "e" * 64
        del checks["expected_key_set_sha256"]
        self.assertEqual(observe(0, None, legacy=True), (facts, clean))
        with self.assertRaisesRegex(ValueError, "run's physical endpoint pin"):
            observe(0)
        checks["expected_key_set_sha256"] = "e" * 64
        checks["captures"][1]["start_receipt_to_discard_request_ms"] = 0
        with self.assertRaisesRegex(ValueError, "duration"):
            observe(0)
        checks.update(passed=False, outcome="no_input_devices", capture_start_requests=0)
        self.assertEqual(observe(2)[0][0]["status"], "WAIT_ENV")
        checks.update(outcome="operator_physical_binding_unavailable", captures=[], successful_open_receipts=0)
        with self.assertRaisesRegex(ValueError, "mismatch must be observed"):
            observe(2)
        checks["enumeration"][0]["key_set_sha256"] = "b" * 64
        self.assertEqual(observe(2)[0][0]["reason"], "operator_physical_binding_unavailable")
        checks["capture_start_requests"] = 1
        with self.assertRaisesRegex(ValueError, "different physical endpoint"):
            observe(2)


if __name__ == "__main__":
    unittest.main()
