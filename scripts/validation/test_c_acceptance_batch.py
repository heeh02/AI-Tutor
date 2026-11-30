"""Offline C6 orchestration tests; synthetic child results are never hardware evidence."""
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
import json
import os
import shutil
import subprocess
import sys
import time
import unittest
import uuid

import c_acceptance_batch as batch
import c_layered_probe


COMMIT = "a" * 40
PRIVATE = "never-publish-this-private-value"


class MatrixFixture:
    def __init__(self, case_ids, release_hash):
        self.ids = iter(case_ids)
        self.seen = []
        self.release_hash = release_hash
        self.override = {}

    def __call__(self, argv, root, timeout):
        case = next(self.ids)
        self.seen.append((case, argv))
        if case in self.override:
            return self.override[case]
        if case in batch.PYTHON_CASES:
            return batch.Result(0, (PRIVATE + "\nRan 2 tests in 0.04s\n\nOK\n").encode())
        if case in batch.RUST_CASES:
            return batch.Result(0, b"test foreground_provider::omni::tests::cancelled_stop_waiter_retains_cleanup_and_only_escalates_after_grace ... ok\n"
                                   b"test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 12 filtered out;\n")
        source = {"schema": "c3.probe.v1", "run_id": str(uuid.uuid4()), "status": "PASS",
                  "reason": None, "input": {}, "observed": {}, "untrusted": PRIVATE}
        group = batch.scope(case)
        if group == "motion":
            source.update(area="motion", case=case.split(".")[1], layer="product_http")
            provider = "deepseek_flash" if case in batch.REMOTE else "qwen_omni"
            source["input"] = {"sha256": "b" * 64, "fixture": "named_wave_stay_v1"}
            source["model_evidence"] = {"provider": provider}
            source["observed"] = {"result": {"execution_status": "planned_only", "executed": False,
                                             "provider": provider, "request_id": "c3-" + uuid.uuid4().hex,
                                             "context_snapshot_id": "ctx_" + "c" * 64}}
        elif group == "voice":
            _, operation, lang = case.split(".")
            source.update(area="voice", case=operation, layer="model_service_http",
                          input={"language": lang, "fixture": lang + "_short", "text_sha256": "a" * 64})
            if operation.startswith("asr"):
                source["input"]["wav_sha256"] = "b" * 64
                source["observed"].update(final={"request_id": str(uuid.uuid4())}, asr_instance="c" * 32)
                source["model_evidence"] = {"provider": batch.ASR_PROVIDER, "model_version": batch.ASR_REVISION}
            else:
                source["observed"].update(waveform={"sha256": "b" * 64})
                source["model_evidence"] = {"provider": batch.OMNI_MODEL}
                if operation == "tts-cancel-recover":
                    source["observed"]["exclusive_slot_events"] = {"instance_id": "c" * 32}
        elif group == "playback":
            source.update(area="playback", case="native_speech", layer="native_pcm_receipt")
            source["observed"]["native_engine"] = "qwen_pcm"
            if case == "playback.field":
                source.update(layer="field_observed", status="RECORDED", field_observation={"operator_observed": "no_sound"})
        else:
            source.update(area="correlate", case="omni", layer="operator_attestation",
                          model_evidence={"status": "OPERATOR_ATTESTED_ONLY"},
                          observed={"candidate_commit": COMMIT, "candidate_binary_sha256": self.release_hash,
                                    "wire_sha256": "b" * 64})
        return batch.Result(0, json.dumps(source).encode())


class BatchTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.top = Path(temp.name)
        self.root = self.top / "candidate"
        self.root.mkdir()
        self.output = self.top / "evidence"
        self.release = self.top / "release-candidate"
        self.release.write_bytes(b"synthetic candidate")
        self.release_hash = batch.file_digest(self.release)
        self.clean = {"expected_commit": COMMIT, "actual_commit": COMMIT, "status": "MATCH", "dirty": False}
        self.args = batch.cli().parse_args(["--candidate", COMMIT, "--output-dir", str(self.output),
            "--release-binary", str(self.release), "--release-sha256", self.release_hash])
        self.addCleanup(patch.stopall)

    def config(self):
        self.args.config = self.top / "private.json"
        motion = {"descriptor": "server.json", "learner_id": PRIVATE}
        section = {"report": "native.json", "sequence": 7, "heard": "no_sound", "observed_utc": "2026-11-28T10:00:00Z"}
        config = {"schema": "c6.environment.v1",
                  "motion": {"omni": motion, "fault": dict(motion, local_fault="injected"), "deepseek": motion},
                  "asr": {"port": 10000, "instance": "c" * 32, "first_generation": 5},
                  "tts": {"port": 10001}, "playback": section,
                  "model_witness": {"wire": "wire.json", "source": "source.json", "witness": "witness.json"}}
        self.args.config.write_text(json.dumps(config))
        return config

    def run_matrix(self, case_ids):
        fixture = MatrixFixture(case_ids, self.release_hash)
        patch.object(batch, "candidate", return_value=self.clean).start()
        return fixture

    def test_complete_config_runs_all_fixed_cases_without_shell_or_secret_output(self):
        self.config()
        self.args.live, self.args.allow_remote = True, True
        self.args.slot, self.args.operator = "F-slot-1", "F-operator-1"
        self.args.rust_binary, self.args.rust_sha256 = self.release, self.release_hash
        fixture = self.run_matrix(batch.CASES)
        with patch.object(batch, "windows_remote_supported", return_value=True), \
                patch.object(batch, "same_workstation_binary", return_value=True), \
                patch.object(batch.importlib.util, "find_spec", return_value=True), \
                patch.dict(os.environ, {"AI_TUTOR_C3_ASR_TOKEN": PRIVATE, "AI_TUTOR_C3_TTS_TOKEN": PRIVATE}):
            report, code = batch.run_batch(self.args, self.root, run_command=fixture)
        self.assertEqual((report["status"], code), ("SELECTED_CASES_COMPLETE", 0), report)
        self.assertEqual(len(fixture.seen), len(batch.CASES))
        self.assertEqual(report["counts"], {"PASS": len(batch.CASES) - 1, "RECORDED": 1})
        for case, argv in fixture.seen:
            self.assertIsInstance(argv, list)
            self.assertEqual("--remote-authorized" in argv, case in batch.REMOTE)
            if case.startswith("voice.asr"):
                index = argv.index("--generation")
                self.assertEqual(argv[index + 1], {"voice.asr.zh": "5", "voice.asr.en": "6",
                                                  "voice.asr-cancel-recover.zh": "7"}[case])
        rows = {r["case"]: r for r in report["cases"]}
        self.assertEqual(rows["playback.field"]["source"]["operator_heard"], "no_sound")
        self.assertEqual(rows["evidence.model"]["source"]["attestation"], "OPERATOR_ATTESTED_ONLY")
        for file in self.output.rglob("*.json"):
            text = file.read_text()
            self.assertNotIn(PRIVATE, text)
            self.assertNotIn(str(self.top), text)
            self.assertNotIn("F-operator-1", text)

    def test_existing_c3_correlates_sanitized_wire_from_same_batch_run(self):
        case = "voice.tts-cancel-recover.en"
        self.config()
        self.args.only, self.args.live = [case], True
        self.args.slot, self.args.operator = "slot01", "operator01"
        fixture = self.run_matrix([case])
        with patch.dict(os.environ, {"AI_TUTOR_C3_TTS_TOKEN": PRIVATE}):
            report, code = batch.run_batch(self.args, self.root, run_command=fixture)
        self.assertEqual(code, 0)
        row = next(r for r in report["cases"] if r["case"] == case)
        pointer = row["source"]["wire_projection"]
        wire_path = self.output / report["batch_run_id"] / pointer["file"]
        wire = json.loads(wire_path.read_bytes())
        self.assertEqual(batch.file_digest(wire_path), pointer["sha256"])
        self.assertNotEqual(wire["source_report_sha256"], pointer["sha256"])
        self.assertEqual(wire["source_report_sha256"], row["source_output_sha256"])
        self.assertNotIn(PRIVATE, wire_path.read_text())
        shared = {"source": "owned_model_runtime", "provider": batch.OMNI_MODEL, "model_version": "fixture-r1",
                  "correlation": {"returned_wav_sha256": wire["observed"]["waveform"]["sha256"]},
                  "candidate_commit": COMMIT, "candidate_binary_sha256": self.release_hash}
        receipt = self.top / "source.json"
        receipt.write_text(json.dumps(dict(shared, schema="c3.runtime-receipt.v1", instance_id="c" * 32)))
        witness = self.top / "witness.json"
        witness.write_text(json.dumps(dict(shared, schema="c3.model-witness.v1", run_id=wire["run_id"],
                                           wire_sha256=pointer["sha256"], source_receipt_sha256=batch.file_digest(receipt))))
        args = c_layered_probe.parser().parse_args(["correlate", "--wire-report", str(wire_path), "--witness", str(witness),
                                                  "--source-receipt", str(receipt)])
        result = c_layered_probe.execute(args)
        self.assertEqual((result["status"], result["linked_run_id"]), ("PASS", row["source"]["run_id"]))
        self.assertEqual(result["model_evidence"]["status"], "OPERATOR_ATTESTED_ONLY")

    def test_missing_environment_continues_and_each_wait_case_has_one_record(self):
        self.args.only = ["motion.omni", "playback.pcm", "protocol.c3", "rust.omni"]
        fixture = self.run_matrix(["protocol.c3"])
        report, code = batch.run_batch(self.args, self.root, run_command=fixture)
        self.assertEqual((code, len(fixture.seen)), (2, 1))
        rows = {r["case"]: r for r in report["cases"]}
        self.assertEqual(rows["protocol.c3"]["status"], "PASS")
        self.assertEqual(rows["motion.omni"]["reason"], "explicit_live_run_required")
        self.assertEqual(rows["playback.pcm"]["reason"], "playback_configuration_required")
        self.assertEqual(rows["rust.omni"]["status"], "WAIT_ENV")
        self.assertEqual(rows["motion.fallback"]["status"], "NOT_RUN")
        self.assertEqual(len(list((self.output / report["batch_run_id"]).glob("*.json"))), 5)

    def test_assertion_failure_persists_but_later_case_still_runs(self):
        self.args.only = ["protocol.c3", "protocol.voice_receipts"]
        fixture = self.run_matrix(self.args.only)
        fixture.override["protocol.c3"] = batch.Result(1, (PRIVATE + "\nRan 4 tests in 0.02s\nFAILED (failures=1)\n").encode())
        report, code = batch.run_batch(self.args, self.root, run_command=fixture)
        self.assertEqual(code, 1)
        first, second = report["cases"][:2]
        self.assertEqual(first["counts"], {"ran": 4, "passed": 3, "failed": 1, "skipped": 0})
        self.assertEqual((first["status"], second["status"]), ("FAIL", "PASS"))
        self.assertNotIn(PRIVATE, json.dumps(report))

    def test_c3_failure_and_wait_are_not_inferred_from_generic_nonzero_exit(self):
        self.args.only = ["playback.pcm", "playback.field"]
        self.args.operator = "F01"
        self.config()
        fixture = self.run_matrix(self.args.only)
        for case, status, code, layer in (("playback.pcm", "FAIL", 1, "native_pcm_receipt"),
                                          ("playback.field", "WAIT_ENV", 2, "field_observed")):
            raw = {"schema": "c3.probe.v1", "run_id": str(uuid.uuid4()), "area": "playback", "case": None,
                   "layer": layer, "status": status, "reason": PRIVATE, "input": {}, "observed": {}}
            fixture.override[case] = batch.Result(code, json.dumps(raw).encode())
        report, code = batch.run_batch(self.args, self.root, run_command=fixture)
        self.assertEqual((code, report["counts"]["FAIL"], report["counts"]["WAIT_ENV"]), (1, 1, 1))
        self.assertNotIn(PRIVATE, json.dumps(report))

    def test_mismatched_dirty_or_unpinned_candidate_never_performs_live_call(self):
        self.args.only = ["protocol.c3", "motion.omni"]
        self.args.live = True
        self.args.slot = self.args.operator = "synthetic"
        self.config()
        for source, expected_hash, exit_code in (("MISMATCH", self.release_hash, 1), ("DIRTY", self.release_hash, 2),
                                                  ("MATCH", None, 2), ("MATCH", "b" * 64, 1)):
            self.args.release_sha256 = expected_hash
            identity = dict(self.clean, status=source, dirty=source == "DIRTY")
            fixture = MatrixFixture(["protocol.c3"], self.release_hash)
            with patch.object(batch, "candidate", return_value=identity):
                report, code = batch.run_batch(self.args, self.root, run_command=fixture)
            self.assertEqual((code, report["fixed_candidate_materials"]), (exit_code, "UNVERIFIED"))
            self.assertEqual([r["status"] for r in report["cases"] if r["case"] in self.args.only],
                             ["PASS", "WAIT_ENV"])
            self.assertEqual(len(fixture.seen), 1)

    def test_output_never_overwrites_and_after_run_identity_is_checked(self):
        self.args.only = ["protocol.c3"]
        fixture = MatrixFixture(["protocol.c3", "protocol.c3"], self.release_hash)
        with patch.object(batch, "candidate", side_effect=[self.clean, self.clean, self.clean, dict(self.clean, status="DIRTY")]):
            first, _ = batch.run_batch(self.args, self.root, run_command=fixture)
            file = self.output / first["batch_run_id"] / "summary.json"
            previous_bytes = file.read_bytes()
            second, code = batch.run_batch(self.args, self.root, run_command=fixture)
        self.assertEqual((code, second["fixed_candidate_materials"]), (2, "UNVERIFIED"))
        self.assertEqual(previous_bytes, file.read_bytes())
        self.assertNotEqual(first["batch_run_id"], second["batch_run_id"])
        first_ids = {r["case_run_id"] for r in first["cases"]}
        self.assertFalse(first_ids.intersection(r["case_run_id"] for r in second["cases"]))
        self.args.output_dir = self.root / "results"
        with self.assertRaisesRegex(batch.ProbeError, "outside_checkout"):
            batch.run_batch(self.args, self.root)
        self.assertFalse(self.args.output_dir.exists())

    def test_offline_cargo_preparation_failure_is_not_retried_for_other_filters(self):
        self.args.only = list(batch.RUST_CASES)
        self.args.cargo = True
        calls = []
        def failed(argv, _root, _timeout):
            calls.append(argv)
            return batch.Result(101, b"error: no matching package named example found")
        with patch.object(batch, "candidate", return_value=self.clean), patch.object(batch.shutil, "which", return_value="cargo"):
            report, code = batch.run_batch(self.args, self.root, run_command=failed)
        self.assertEqual((code, len(calls), report["counts"]["WAIT_ENV"]), (2, 1, len(batch.RUST_CASES)))
        self.assertIn("--offline", calls[0])
        self.assertEqual(report["cargo_preparation"]["status"], "WAIT_ENV")

    def test_zero_matching_tests_fails_and_does_not_certify_filter(self):
        self.args.only = ["rust.omni"]
        self.args.rust_binary, self.args.rust_sha256 = self.release, self.release_hash
        fixture = self.run_matrix(self.args.only)
        fixture.override["rust.omni"] = batch.Result(0, b"test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 104 filtered out;")
        report, code = batch.run_batch(self.args, self.root, run_command=fixture)
        self.assertEqual((code, report["counts"]["FAIL"]), (1, 1))

    @unittest.skipUnless(os.name == "posix", "C5 Rust owner fixture runs on Unix")
    def test_pre_c5_binary_cannot_claim_new_omni_owner_coverage(self):
        old = batch.Result(0, b"test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 5 filtered out;")
        with self.assertRaisesRegex(batch.ProbeError, "candidate_c5_owner_test_missing"):
            batch.test_counts("rust.omni", old)

    def test_unavailable_endpoint_is_not_contacted_again_and_other_service_continues(self):
        self.args.only = ["voice.asr.zh", "voice.asr.en", "voice.asr-cancel-recover.zh", "voice.tts.en"]
        self.args.live = True
        self.args.slot = self.args.operator = "F01"
        self.config()
        fixture = self.run_matrix(["voice.asr.zh", "voice.tts.en"])
        source = {"schema": "c3.probe.v1", "run_id": str(uuid.uuid4()), "area": "voice", "case": "asr",
                  "layer": "model_service_http", "status": "WAIT_ENV", "reason": "loopback_service_not_listening",
                  "input": {"language": "zh"}, "observed": {}}
        fixture.override["voice.asr.zh"] = batch.Result(2, json.dumps(source).encode())
        with patch.dict(os.environ, {"AI_TUTOR_C3_ASR_TOKEN": PRIVATE, "AI_TUTOR_C3_TTS_TOKEN": PRIVATE}):
            report, code = batch.run_batch(self.args, self.root, run_command=fixture)
        self.assertEqual((code, len(fixture.seen)), (2, 2))
        rows = {r["case"]: r for r in report["cases"]}
        for case in ("voice.asr.en", "voice.asr-cancel-recover.zh"):
            self.assertFalse(rows[case]["executed"])
            self.assertEqual(rows[case]["blocked_by_case_run_id"], rows["voice.asr.zh"]["case_run_id"])
        self.assertEqual(rows["voice.tts.en"]["status"], "PASS")

    @unittest.skipUnless(sys.platform.startswith("linux") or sys.platform == "win32", "requires process image lookup")
    def test_descriptor_pid_must_identify_release_even_when_installed_as_a_copy(self):
        image = batch.executable_for_pid(os.getpid())
        copied = self.top / "copy.exe"
        shutil.copyfile(image, copied)
        descriptor = self.top / "server.json"
        descriptor.write_text(json.dumps({"pid": os.getpid(), "token": PRIVATE, "port": 1}))
        self.assertTrue(batch.same_workstation_binary(descriptor, copied, batch.file_digest(copied)))
        self.assertFalse(batch.same_workstation_binary(descriptor, self.release, self.release_hash))

    @unittest.skipUnless(shutil.which("git"), "requires local Git")
    def test_git_preflight_observes_clean_dirty_and_actual_sha(self):
        def git(*args):
            return subprocess.run(["git", "-C", str(self.root), *args], check=True, capture_output=True).stdout
        git("init", "-q")
        git("-c", "user.name=C6 Test", "-c", "user.email=c6@example.invalid",
            "-c", "commit.gpgSign=false", "commit", "--allow-empty", "-qm", "synthetic")
        actual = git("rev-parse", "HEAD").decode().strip()
        self.assertEqual(batch.candidate(self.root, actual)["status"], "MATCH")
        (self.root / "private-name").write_text("temporary test content")
        self.assertEqual(batch.candidate(self.root, actual)["status"], "DIRTY")
        self.assertEqual(batch.candidate(self.root, COMMIT)["status"], "MISMATCH")

    def test_real_timeout_terminates_owned_family_and_leaves_unrelated_process(self):
        marker = self.top / "late"
        child = "import pathlib,sys,time; time.sleep(1.1); pathlib.Path(sys.argv[1]).touch()"
        parent = ("import subprocess,sys,time; subprocess.Popen([sys.executable,'-c',sys.argv[1],sys.argv[2]]);"
                  "print('started',flush=True); time.sleep(30)")
        other = subprocess.Popen([sys.executable, "-c", "import time;time.sleep(30)"])
        try:
            result = batch.command([sys.executable, "-c", parent, child, str(marker)], self.root, .5)
            self.assertTrue(result.timed_out)
            self.assertIn(b"started", result.output)
            self.assertIsNotNone(result.code)
            time.sleep(.8)
            self.assertFalse(marker.exists())
            self.assertIsNone(other.poll())
        finally:
            other.kill()
            other.wait()


if __name__ == "__main__":
    unittest.main()
