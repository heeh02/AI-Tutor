"""Report/transport tests. Synthetic peers cannot provide real-model evidence."""
from contextlib import contextmanager, redirect_stdout
from copy import deepcopy
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch
import wave

import c_layered_probe as probe
import c_motion_probe as motion
import c_voice_probe as voice
from c_probe_common import parse_object, ProbeError, Reply, sha


ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/final-asr"))
from qwen_final_engine import FinalResult
from qwen_final_service import FinalService, FinalHTTPServer
sys.path.pop(0)

TOKEN = "synthetic-probe-token-never-share-0123"
INSTANCE = "a" * 32
WORLD = {"identity": {"namespace": "simulator", "learner_id": "test-learner",
                      "session_id": "test-session", "learner_epoch": 1, "generation": 2},
         "world_revision": "world_" + "a" * 64, "rig_version": "lite_motion_v1"}


def reported(*args):
    return probe.execute(probe.parser().parse_args([str(a) for a in args]), protocol_mock=True)


def wave_response(rid, provider="qwen_omni", fallback=False):
    return {"request_id": rid, "identity": deepcopy(WORLD["identity"]),
            "world_revision": WORLD["world_revision"], "rig_version": WORLD["rig_version"],
            "context_snapshot_id": "ctx_" + "c" * 64, "provider": provider,
            "fallback_from": "qwen_omni" if fallback else None,
            "fallback_reason": "motion_invalid_output" if fallback else None,
            "execution": {"status": "planned_only", "executed": False, "virtual_only": True,
                          "actuator_execution": False, "requires_renderer_binding": True},
            "plan": {"protocol_version": 1, "plan_id": rid, "duration_ms": 1200,
                     "action": "wave", "keyframes": [], "root_motion": {"kind": "stay", "target": None}}}


def json_result(value, status=200):
    return status, {"Content-Type": "application/json"}, json.dumps(value).encode()


@contextmanager
def serve(server):
    thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": .01})
    thread.start()
    try:
        yield server.server_port
    finally:
        server.shutdown()
        server.server_close()
        thread.join(2)


@contextmanager
def stub(callback):
    class Handler(BaseHTTPRequestHandler):
        def handle_request(self):
            body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
            status, headers, output = callback(self.command, self.path, self.headers, body)
            self.send_response(status)
            for name, value in headers.items():
                self.send_header(name, value)
            self.send_header("Content-Length", str(len(output)))
            self.end_headers()
            self.wfile.write(output)

        do_GET = do_POST = handle_request

        def log_message(self, *_):
            pass

    with serve(ThreadingHTTPServer(("127.0.0.1", 0), Handler)) as port:
        yield port


class WorkstationReplies:
    """Scripted HTTP envelopes only. Upstream attempts belong to the Rust tests."""

    def __init__(self, plan, selected="qwen_omni", world=WORLD):
        self.plan, self.selected, self.world = plan, selected, world
        self.plans, self.cancels, self.http = [], [], []
        self.registered, self.cancelled = threading.Event(), threading.Event()

    def __call__(self, method, path, headers, body):
        self.http.append((method, path))
        if headers.get("Cookie") != "ai_tutor_local=" + TOKEN or headers.get("Authorization"):
            return json_result({"detail": "private authorization detail"}, 401)
        if path == "/api/health":
            return json_result({"application": "ai-tutor-local", "implementation": "Rust", "status": "ok"})
        if path == "/api/companion/world":
            return json_result(self.world)
        if path == "/api/companion/capabilities":
            return json_result({"models": [{"id": self.selected, "selected": True}]})
        data = json.loads(body)
        if path == motion.PLAN and method == "POST":
            self.plans.append(data)
            return self.plan(self, data)
        if path == motion.CANCEL and method == "POST":
            self.cancels.append(data)
            active = self.registered.is_set() and not self.cancelled.is_set()
            if active:
                self.cancelled.set()
            return json_result({"request_id": data["request_id"], "cancelled": active})
        return json_result({}, 404)


class MotionReportTests(unittest.TestCase):
    def run_stub(self, peer, *args):
        with tempfile.TemporaryDirectory() as temp, stub(peer) as port:
            descriptor = Path(temp) / "server.json"
            descriptor.write_text(json.dumps({"port": port, "token": TOKEN}))
            return reported("motion", "--server-descriptor", descriptor, "--learner-id", "test-learner", *args)

    def test_default_never_connects_and_runs_get_distinct_ids(self):
        with patch("http.client.HTTPConnection", side_effect=AssertionError):
            rows = [reported("motion"), reported("motion"), reported("voice", "--case", "asr", "--lang", "zh"),
                    reported("voice", "--case", "tts", "--lang", "en")]
        self.assertEqual(len({row["run_id"] for row in rows}), 4)
        for row in rows:
            self.assertEqual((row["status"], row["http_samples"]), ("WAIT_ENV", []))
            self.assertEqual(row["field_observation"]["status"], "WAIT_ENV")

    def test_remote_opt_in_is_required_before_contacting_any_peer(self):
        with patch("http.client.HTTPConnection", side_effect=AssertionError):
            for case in ("fallback", "deepseek-direct", "cancel-fallback"):
                self.assertEqual(reported("motion", "--case", case)["reason"],
                                 "explicit_remote_authorization_required")

    def test_plan_and_cancel_use_only_original_wire_fields_and_synthetic_data(self):
        peer = WorkstationReplies(lambda _, data: json_result(wave_response(data["request_id"])))
        result = self.run_stub(peer, "--case", "omni")
        self.assertEqual(result["status"], "PASS", result)
        self.assertEqual(len(peer.plans), 1)
        request = peer.plans[0]
        self.assertEqual(set(request), {"request_id", "learner_id", "instruction", "allow_remote_fallback"})
        self.assertEqual(request["instruction"], motion.INSTRUCTION)
        self.assertIs(request["allow_remote_fallback"], False)
        self.assertEqual(peer.cancels, [{"request_id": request["request_id"]}])
        self.assertIs(result["observed"]["result"]["executed"], False)
        self.assertIsNone(result["observed"]["provider_attempt_counts"])
        self.assertEqual(result["layer"], "protocol_mock")
        self.assertEqual(result["model_evidence"]["status"], "WAIT_ENV")
        self.assertNotIn(TOKEN, json.dumps(result))
        self.assertNotIn("test-session", json.dumps(result))

    def test_deepseek_primary_keeps_false_fallback_bit(self):
        peer = WorkstationReplies(lambda _, d: json_result(wave_response(d["request_id"], "deepseek_flash")),
                                  selected="deepseek_flash")
        result = self.run_stub(peer, "--case", "deepseek-direct", "--remote-authorized")
        self.assertEqual(result["status"], "PASS", result)
        self.assertEqual([p["allow_remote_fallback"] for p in peer.plans], [False])
        self.assertIsNone(result["observed"]["result"]["fallback_from"])

    def test_legal_plan_with_other_duration_is_retained_as_a_fixture_mismatch(self):
        def shorter_wave(_, data):
            value = wave_response(data["request_id"])
            value["plan"]["duration_ms"] = 800
            return json_result(value)
        row = self.run_stub(WorkstationReplies(shorter_wave))
        self.assertEqual((row["status"], row["reason"]), ("FAIL", "named_wave_requested_duration_mismatch"))
        self.assertFalse(row["observed"]["result"]["matches_requested_duration"])
        self.assertEqual(row["observed"]["result"]["plan"]["duration_ms"], 800)

    def test_fault_origin_and_actual_fallback_receipt_remain_distinct(self):
        peer = WorkstationReplies(lambda _, d: json_result(wave_response(d["request_id"], "deepseek_flash", True)))
        result = self.run_stub(peer, "--case", "fallback", "--remote-authorized", "--local-fault", "injected")
        self.assertEqual(result["status"], "PASS", result)
        self.assertEqual([p["allow_remote_fallback"] for p in peer.plans], [True])
        self.assertEqual(result["observed"]["local_fault_origin"], "injected")
        self.assertEqual(result["observed"]["result"]["fallback_reason"], "motion_invalid_output")
        self.assertIsNone(result["observed"]["provider_attempt_counts"])

    def test_local_failure_redaction_and_no_inferred_remote_count(self):
        for reason, status in [("motion_invalid_output", "PASS"), ("private-learner-message", "FAIL")]:
            peer = WorkstationReplies(lambda _, __: json_result({"detail": reason}, 400))
            result = self.run_stub(peer, "--case", "no-fallback", "--local-fault", "natural")
            self.assertEqual(result["status"], status)
            self.assertIsNone(result["observed"]["provider_attempt_counts"])
            self.assertNotIn("private-learner-message", json.dumps(result))

    def test_preflight_blocks_wrong_identity_and_selected_primary(self):
        world = deepcopy(WORLD)
        world["identity"]["namespace"] = "real"
        for peer in (WorkstationReplies(None, world=world), WorkstationReplies(None, selected="deepseek_flash")):
            result = self.run_stub(peer)
            self.assertIn(result["status"], {"FAIL", "WAIT_ENV"})
            self.assertEqual(peer.plans, [])

    def test_wrong_plan_provider_snapshot_execution_and_identity_are_rejected(self):
        value = wave_response("c3-test")
        changes = [
            ("", "provider", "deepseek_flash"), ("", "context_snapshot_id", "ctx_abc"),
            ("", "world_revision", "world_" + "d" * 64), ("", "fallback_from", "qwen_omni"),
            ("plan", "protocol_version", True), ("plan", "duration_ms", 1200.0),
            ("plan", "duration_ms", 10001), ("plan", "plan_id", "old"), ("plan", "walk_to", True),
            ("plan", "keyframes", [{}]), ("plan", "root_motion", {"kind": "walk_to", "target": [0, 0]}),
            ("execution", "executed", 0), ("execution", "actuator_execution", True),
            ("identity", "generation", 3), ("identity", "learner_epoch", True),
        ]
        for parent, key, mutation in changes:
            with self.subTest(key=key):
                row = deepcopy(value)
                (row[parent] if parent else row)[key] = mutation
                reply = Reply(200, "application/json", {}, json.dumps(row).encode())
                with self.assertRaises(ProbeError):
                    motion.named_wave(reply, "c3-test", WORLD, "qwen_omni", False)
        with self.assertRaisesRegex(ProbeError, "duplicate_json_key"):
            parse_object(b'{"plan":{"action":"wave","action":"nod"}}')

    def test_cancel_then_new_id_and_late_candidate_is_never_a_pass(self):
        for late in (False, True):
            def plan(peer, data):
                if len(peer.plans) == 1:
                    peer.registered.set()
                    if not peer.cancelled.wait(2):
                        return json_result({}, 500)
                    if not late:
                        return json_result({"detail": "foreground_cancelled"}, 400)
                return json_result(wave_response(data["request_id"]))

            peer = WorkstationReplies(plan)
            result = self.run_stub(peer, "--case", "cancel-recover", "--cancel-delay-ms", "20")
            cancel = result["observed"]["cancellation"]
            self.assertTrue(cancel["registration_matched"])
            self.assertEqual(cancel["old_plan_returned"], late)
            self.assertEqual(result["status"], "FAIL" if late else "PASS", result)
            ids = [p["request_id"] for p in peer.plans]
            self.assertEqual(len(set(ids)), 1 if late else 2)

    def test_output_directory_preserves_each_single_sample_report(self):
        with tempfile.TemporaryDirectory() as temp, redirect_stdout(io.StringIO()):
            for _ in range(2):
                self.assertEqual(probe.main(["motion", "--output-dir", temp]), 2)
            files = list(Path(temp).glob("*.json"))
            self.assertEqual(len(files), 2)
            for file in files:
                row = json.loads(file.read_text())
                self.assertEqual(file.stem, row["run_id"])
                self.assertEqual(row["http_samples"], [])


class VoiceReportTests(unittest.TestCase):
    def test_tts_cancel_requires_same_instance_exit_before_readmission(self):
        container = io.BytesIO()
        with wave.open(container, "wb") as stream:
            stream.setparams((1, 2, 24000, 0, "NONE", "not compressed"))
            stream.writeframes(b"\x01\x00" * 64)
        events = [
            {"seq": 1, "work_id": 7, "operation": "speech", "event": "admitted", "reason": "private wire field"},
            {"seq": 2, "work_id": 7, "operation": "speech", "event": "caller_cancelled",
             "reason": "deadline", "phase": "running"},
            {"seq": 3, "work_id": 7, "operation": "speech", "event": "engine_exited", "reason": "returned"},
            {"seq": 4, "work_id": 8, "operation": "speech", "event": "admitted"},
            {"seq": 5, "work_id": 8, "operation": "speech", "event": "engine_exited", "reason": "returned"},
        ]
        for scenario in ("ordered", "no-events", "old-exit-missing", "restarted", "wrong-work", "gap"):
            with self.subTest(scenario=scenario):
                budgets = []

                def tts(method, path, headers, data):
                    if path == "/v1/models":
                        model = {"data": [{"id": voice.OMNI_MODEL, "checkpoint": voice.OMNI_CHECKPOINT,
                                           "local": True}]}
                        if scenario != "no-events":
                            rows = deepcopy(events) if budgets else []
                            instance = INSTANCE
                            if rows and scenario == "restarted":
                                instance = "b" * 32
                            if rows and scenario == "old-exit-missing":
                                rows[2]["event"] = "admission_revoked"
                            if rows and scenario == "wrong-work":
                                rows[2]["work_id"] = 99
                            if rows and scenario == "gap":
                                rows = rows[1:]
                            model["x_ai_tutor"] = {"runtime": {"schema_version": 1, "instance_id": instance,
                                                               "queued": 0, "active": None, "events": rows}}
                        return json_result(model)
                    budgets.append(headers.get("X-AI-Tutor-Timeout-Ms"))
                    if len(budgets) == 1:
                        return json_result({"error": {"code": "deadline_exceeded"}}, 504)
                    return 200, {"Content-Type": "audio/wav", "X-Speech-Sample-Rate": "24000",
                                 "X-Speech-Validation": "model_text_match_only"}, container.getvalue()

                with stub(tts) as port, patch.dict(os.environ, {"AI_TUTOR_C3_TTS_TOKEN": TOKEN}):
                    row = reported("voice", "--case", "tts-cancel-recover", "--lang", "zh", "--tts-port", port)
                if scenario == "no-events":
                    self.assertEqual((row["status"], budgets), ("WAIT_ENV", []))
                else:
                    self.assertEqual(budgets, ["250", "120000"])
                    self.assertEqual(row["status"], "PASS" if scenario == "ordered" else "FAIL", row)
                    self.assertFalse(row["observed"]["cancellation"]["old_wav_returned"])
                if scenario == "ordered":
                    self.assertTrue(row["cleanup"]["omni_idle_after_recovery"])
                    self.assertNotIn("private wire field", json.dumps(row))

    def run_asr(self, language, *, cancel=False, wrong_text=False):
        class TestEngine:
            provider = voice.ASR_PROVIDER  # Exercise the production metadata contract with a fake engine.
            calls = 0

            def load(self):
                pass

            def warm(self, *, cancelled):
                return FinalResult("synthetic", "English", ({"new_tokens": 2, "hit_token_limit": False,
                                   "ended_with_eos": True, "raw_decoder_text": "synthetic"},))

            def transcribe(self, pcm, *, cancelled):
                self.calls += 1
                expected, _, lang = voice.CLIPS[language]
                fixture = voice.wav_pcm((voice.FIXTURES / (language + "_short.wav")).read_bytes(), 16000)
                if bytes(pcm) != fixture:
                    raise ValueError("unexpected synthetic input")
                if cancel and self.calls == 1:
                    deadline = time.monotonic() + 2
                    while not cancelled() and time.monotonic() < deadline:
                        time.sleep(.005)
                    time.sleep(.04)
                    # A late successful engine return cannot revive a canceled job.
                return FinalResult("private wrong transcript" if wrong_text else expected, lang,
                                   self.warm(cancelled=cancelled).generation_calls)

        engine = TestEngine()
        service = FinalService(engine, INSTANCE, TOKEN)
        service.prepare()
        try:
            with serve(FinalHTTPServer(0, service)) as port, patch.dict(os.environ, {"AI_TUTOR_C3_ASR_TOKEN": TOKEN}):
                row = reported("voice", "--case", "asr-cancel-recover" if cancel else "asr",
                               "--lang", language, "--asr-port", port, "--asr-instance", INSTANCE,
                               "--generation", 11)
        finally:
            self.assertTrue(service.close(timeout=2))
        return row, engine.calls

    def test_asr_file_pcm_and_language_specific_final(self):
        for lang in voice.CLIPS:
            row, calls = self.run_asr(lang)
            self.assertEqual(row["status"], "PASS", row)
            self.assertEqual((calls, row["observed"]["final"]["matches_fixture_normalized"]), (1, True))
            self.assertEqual(row["input"]["wav_sha256"], voice.CLIPS[lang][1])
            self.assertTrue(row["cleanup"]["asr_idle"])
            self.assertEqual(row["model_evidence"]["status"], "WAIT_ENV")
            self.assertNotIn(TOKEN, json.dumps(row))

    def test_asr_wrong_final_does_not_leak_raw_text(self):
        row, _ = self.run_asr("en", wrong_text=True)
        self.assertEqual(row["status"], "FAIL")
        self.assertFalse(row["observed"]["final"]["matches_fixture_normalized"])
        self.assertNotIn("private wrong transcript", json.dumps(row))

    def test_asr_cancel_then_wait_for_retirement_before_new_generation(self):
        row, calls = self.run_asr("zh", cancel=True)
        self.assertEqual(row["status"], "PASS", row)
        receipt = row["observed"]["cancellation"]
        self.assertEqual((receipt["matched"], receipt["old_reply_canceled"], receipt["old_final_returned"]),
                         (True, True, False))
        self.assertFalse(receipt["worker_retired_at_cancel"])
        self.assertTrue(row["observed"]["idle_before_next_request"])
        self.assertEqual((calls, row["observed"]["final"]["generation"]), (2, 12))

    def test_tts_checks_real_wav_container_and_pcm_without_playing_it(self):
        container = io.BytesIO()
        with wave.open(container, "wb") as stream:
            stream.setparams((1, 2, 24000, 0, "NONE", "not compressed"))
            stream.writeframes(b"\x01\x00" * 64)
        valid = container.getvalue()
        for body, status in ((valid, "PASS"), (valid[:-2], "FAIL"), (b"RIFF" * 12, "FAIL")):
            def tts(method, path, headers, data):
                if headers.get("Authorization") != "Bearer " + TOKEN:
                    return json_result({}, 401)
                if path == "/v1/models" and method == "GET":
                    return json_result({"data": [{"id": voice.OMNI_MODEL, "checkpoint": voice.OMNI_CHECKPOINT,
                                                  "local": True}]})
                self.assertEqual((method, path), ("POST", "/v1/audio/speech"))
                self.assertEqual(json.loads(data)["response_format"], "wav")
                return 200, {"Content-Type": "audio/wav", "X-Speech-Sample-Rate": "24000",
                             "X-Speech-Validation": "model_text_match_only"}, body
            with stub(tts) as port, patch.dict(os.environ, {"AI_TUTOR_C3_TTS_TOKEN": TOKEN}):
                row = reported("voice", "--case", "tts", "--lang", "en", "--tts-port", port)
            self.assertEqual(row["status"], status, row)
            self.assertFalse(row["observed"]["speaker_output_requested"])
            self.assertEqual(row["field_observation"]["status"], "WAIT_ENV")
            if status == "PASS":
                self.assertEqual(row["observed"]["waveform"]["frames_received_by_probe"], 64)
                self.assertFalse(row["observed"]["waveform"]["pcm_sent_to_output_device"])


class EvidenceTests(unittest.TestCase):
    def test_native_pcm_receipt_and_human_listening_are_independently_recorded(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "synthetic-bridge.json"
            start = {"event": "speech_started", "sequence": 5, "id": "r5",
                     "data": {"receipt": {"engine_kind": "qwen_pcm", "epoch": 2, "playback_id": "test",
                                          "milestone": "first_callback_submission"}}}
            finish = {"event": "completed", "sequence": 5, "id": "r5", "data": {}}
            bridge = {"models": True, "playback": True, "microphone_opened": False,
                      "acoustic_measurement": False, "events": [start, finish]}
            path.write_text(json.dumps(bridge))
            base = ["playback", "--playback-report", path, "--sequence", 5]
            pcm = reported(*base)
            self.assertEqual((pcm["status"], pcm["field_observation"]["status"]), ("PASS", "WAIT_ENV"))
            self.assertEqual(reported(*base, "--heard", "no_sound")["status"], "WAIT_ENV")
            row = reported(*base, "--heard", "no_sound", "--observer-code", "F-slot01",
                           "--observed-utc", "2026-11-28T10:00:00Z")
            self.assertEqual((row["status"], row["field_observation"]["operator_observed"]), ("RECORDED", "no_sound"))
            self.assertNotIn("F-slot01", json.dumps(row))
            bridge["events"] = [finish, start]
            path.write_text(json.dumps(bridge))
            self.assertEqual(reported(*base)["status"], "FAIL")

    def test_only_independently_joined_wire_and_model_record_can_be_corroborated(self):
        # Synthetic metadata for testing the evidence join; no model is invoked.
        run = "00000000-0000-4000-8000-000000000001"
        rid = "c3-" + "d" * 32
        wire = {"schema": "c3.probe.v1", "status": "PASS", "layer": "product_http",
                "run_id": run, "area": "motion", "case": "omni",
                "observed": {"result": {"request_id": rid}}, "model_evidence": {"provider": "qwen_omni"},
                "input": {"fixture": "named_wave_stay_v1", "sha256": "e" * 64}}
        with tempfile.TemporaryDirectory() as temp:
            report_file, witness_file = Path(temp) / "report.json", Path(temp) / "witness.json"
            report_file.write_text(json.dumps(wire))
            source = Path(temp) / "test-runtime-receipt.json"
            engine_record = {"schema": "c3.runtime-receipt.v1", "source": "owned_model_runtime",
                             "provider": "qwen_omni", "model_version": "synthetic-test-revision",
                             "correlation": {"request_id": rid}, "engine_inference_ms": 12,
                             "candidate_commit": "c" * 40, "candidate_binary_sha256": "e" * 64}
            source.write_text(json.dumps(engine_record))
            witness = {"schema": "c3.model-witness.v1", "run_id": run,
                       "wire_sha256": sha(report_file.read_bytes()), "source": "owned_model_runtime",
                       "provider": "qwen_omni", "model_version": "synthetic-test-revision",
                       "correlation": {"request_id": rid}, "cold_start_ms": None, "engine_inference_ms": 12,
                       "candidate_commit": "c" * 40, "candidate_binary_sha256": "e" * 64,
                       "source_receipt_sha256": sha(source.read_bytes())}

            def check_witness(value):
                witness_file.write_text(json.dumps(value))
                return reported("correlate", "--wire-report", report_file, "--witness", witness_file,
                                "--source-receipt", source)

            row = check_witness(witness)
            self.assertEqual((row["status"], row["model_evidence"]["status"]),
                             ("PASS", "OPERATOR_ATTESTED_ONLY"), row)
            self.assertEqual(row["field_observation"]["status"], "WAIT_ENV")
            for invalid in ({"wire_sha256": "0" * 64}, {"run_id": "other"}, {"source": "http_reply"},
                            {"correlation": {"request_id": "stale"}}, {"provider": "deepseek_flash"},
                            {"source_receipt_sha256": "a" * 64}, {"cold_start_ms": 3}):
                self.assertEqual(check_witness(dict(witness, **invalid))["status"], "FAIL")
            for unrelated in ({"provider": "deepseek_flash"}, {"correlation": {"request_id": "old"}},
                              {"candidate_commit": "0" * 40}, {"schema": "unrelated"}):
                source.write_text(json.dumps(dict(engine_record, **unrelated)))
                self.assertEqual(check_witness(dict(witness, source_receipt_sha256=sha(source.read_bytes())))["status"], "FAIL")
            source.write_text(json.dumps(engine_record))
            wire["layer"] = "protocol_mock"
            report_file.write_text(json.dumps(wire))
            self.assertEqual(check_witness(dict(witness, wire_sha256=sha(report_file.read_bytes())))["status"], "FAIL")


if __name__ == "__main__":
    unittest.main()
