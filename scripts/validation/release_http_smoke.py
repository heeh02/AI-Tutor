"""Check one frozen release candidate over HTTP using an isolated synthetic profile.

This probe always starts its owned process with --no-browser. It does not certify
WebGL, models, native audio, or physical devices. The same candidate manifest can
be retained and supplied to a later browser or Windows run.
"""
import argparse
from contextlib import closing
import datetime
import hashlib
import http.client
import json
import os
from pathlib import Path
import shutil
import socket
import sqlite3
import subprocess
import time
from urllib.parse import quote
import uuid

from database_compatibility_smoke import isolated_environment
from release_artifacts import check_hash, create_candidate, hash_file, teaching_asset_source, verify_candidate

VISUAL_MEDIA_TYPES = {".png": "image/png", ".glb": "model/gltf-binary"}


class SmokeFailure(RuntimeError):
    """Diagnostic codes contain no HTTP bodies, cookies, or provider output."""


class HttpClient:
    def __init__(self, port, token):
        self.port = port
        self.token = token

    def request(self, method, path, data=None, authenticated=True):
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        headers = {"Content-Type": "application/json"}
        if authenticated:
            headers["Cookie"] = "ai_tutor_local=" + self.token
        try:
            connection.request(method, path, json.dumps(data) if data is not None else None, headers)
            response = connection.getresponse()
            raw = response.read(4 * 1024 * 1024 + 1)
            if len(raw) > 4 * 1024 * 1024:
                raise SmokeFailure("http_response_too_large")
            content_type = response.getheader("Content-Type", "")
            return response.status, json.loads(raw) if "json" in content_type else raw
        finally:
            connection.close()

    def api(self, method, path, data=None):
        status, result = self.request(method, path, data)
        if status != 200:
            raise SmokeFailure(f"api_status:{method}:{path}:{status}")
        return result

    def asset_digest(self, relative):
        path = "/" if relative == "index.html" else "/" + quote(relative, safe="/")
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        try:
            connection.request("GET", path, headers={"Cookie": "ai_tutor_local=" + self.token})
            response = connection.getresponse()
            digest, size = hashlib.sha256(), 0
            while True:
                chunk = response.read(1024 * 1024)
                if not chunk:
                    break
                size += len(chunk)
                if size > 256 * 1024 * 1024:
                    raise SmokeFailure("asset_response_too_large:" + relative)
                digest.update(chunk)
            content_type = response.getheader("Content-Type", "").partition(";")[0].strip().lower()
            return {"http_status": response.status, "sha256": digest.hexdigest(), "bytes": size,
                    "content_type": content_type}
        finally:
            connection.close()


def verify_served_files(client, files, observations, *, check_visual_media=False):
    """Keep expected and observed digests, including the first failed receipt."""
    for relative, expected in sorted(files.items()):
        observed = client.asset_digest(relative)
        observations[relative] = {"expected_sha256": expected, **observed}
        if observed["http_status"] != 200:
            raise SmokeFailure("asset_http_status:" + relative)
        if observed["sha256"] != expected:
            raise SmokeFailure("asset_http_hash_mismatch:" + relative)
        if check_visual_media:
            media = VISUAL_MEDIA_TYPES.get(Path(relative).suffix)
            if media and observed["content_type"] != media:
                raise SmokeFailure("asset_media_type_mismatch:" + relative)


def read_owned_descriptor(descriptor, process, port, deadline):
    """Rust publishes this small file with write(), so an initial read may be partial."""
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise SmokeFailure("owned_server_exited_before_ready")
        try:
            info = json.loads(descriptor.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError, UnicodeDecodeError):
            time.sleep(.05)
            continue
        if (not isinstance(info, dict) or info.get("pid") != process.pid
                or info.get("port") != port or not isinstance(info.get("token"), str)
                or not info["token"]):
            raise SmokeFailure("owned_server_descriptor_mismatch")
        return info
    raise SmokeFailure("owned_server_descriptor_timeout")


def check_companion_and_learning(client, fixture, state):
    api, call = client.api, client.request
    catalog = state["companion"]["capabilities"]
    models = {row["id"]: row for row in catalog["models"]}
    assert catalog["protocol_version"] == 1
    omni = models["qwen_omni"]
    assert omni["adapter_registered"] is True and omni["weights_installed"] is False and omni["ready"] is False
    assert omni["evidence"]["assets"]["state"] == "missing" and omni["evidence"]["inference"] == "not_observed"
    assert state["teaching_remote_fallback"]["configuration"] == "default_disabled"
    for name, contract in [("activity_start", "c2_activity_start_v1"), ("confirmed_input", "confirmed_input_v1"),
                           ("selective_forget", "selective_forget_v1")]:
        assert state["capabilities"][name] == {"contract_version": contract, "available": True}

    world = api("GET", "/api/companion/world")
    owner = world["identity"]
    assert owner["namespace"] == "simulator" and owner["session_id"] == state["session"]["session_id"]
    wire = {"contract_version": "companion_motion_c1_v2", "expected_identity": owner}
    registration = {**wire, "renderer_instance_id": "release-http-renderer", "rig": {
        "rig_id": "xiaoyu_lite", "rig_version": "named_actions_v1", "named_actions": ["wave", "nod"]}}
    base = "/api/companion/"
    assert call("POST", base+"renderer/register", registration, authenticated=False)[0] == 401
    registered = api("POST", base+"renderer/register", registration)
    assert registered["identity"] == owner and registered["replay"] is False
    renderer = registered["renderer"]
    assert api("POST", base+"renderer/register", registration)["renderer"] == renderer
    ctx = {**wire, "renderer": renderer}
    motion = {**ctx, "request_id": "release-http-motion"}
    observed = api("POST", base+"renderer/observe", {**ctx, "observation_seq": 1,
                   "position": [0.0, 0.0, 0.5], "yaw_deg": 0})["observation"]
    assert observed["source"] == "browser_renderer_report" and observed["renderer"] == renderer
    assert observed["position"] == [0.0, 0.0, 0.5]
    cancelled = api("POST", base+"motion/execution/cancel", {**motion, "reason": "explicit_cancel"})
    status = api("POST", base+"motion/execution/status", motion)
    assert status["status"] == cancelled["status"] == "retired" and status["executed"] is False
    assert call("POST", base+"motion/claim", motion)[0] == 400
    assert api("POST", base+"motion/execution/cancel", {**motion, "reason": "unmounted"})["renderer_retired"] is True

    activity = {"namespace": "simulator", "learner_id": owner["learner_id"], "learner_epoch": owner["learner_epoch"],
                "expected_current_session_id": owner["session_id"], "expected_generation": owner["generation"],
                "client_submission_id": "release-http-story", "activity_kind": "story"}
    path = "/api/activities/start"
    first = api("POST", path, activity)
    replay = api("POST", path, activity)
    assert first["activity_kind"] == "story" and first["session_id"] != owner["session_id"]
    assert replay["replayed"] is True and replay["activity_id"] == first["activity_id"]
    assert call("POST", path, {**activity, "activity_kind": "play"})[0] == 400
    active = api("GET", "/api/state")["session"]
    identity = {"namespace": "simulator", "learner_id": owner["learner_id"], "learner_epoch": owner["learner_epoch"],
                "session_id": active["session_id"], "activity_id": active["activity_id"], "generation": active["generation"]}
    questions, answers = "/api/learning/questions", "/api/learning/answers"
    q = api("POST", questions, {"identity": identity, "text": "1/2 + 1/3?"})
    answer = {"identity": identity, "question": {k: q[k] for k in ("event_id", "event_version")},
              "request_id": "release-http-answer", "text": " 2/5 ", "input": {"kind": "typed"},
              "revision": {"kind": "initial"}, "hint": None}
    assert call("POST", answers, {**answer, "input": {"kind": "asr_confirmed", "transcript": "5/6"}})[0] == 400
    reply = api("POST", answers, answer)
    assert reply["answer_text"] == answer["text"] and reply["support_level"] == "unknown"
    assert call("POST", answers, answer)[0] == 400
    with closing(sqlite3.connect(fixture/"runtime/data/simulator.sqlite3")) as db:
        assert db.execute("SELECT COUNT(*) FROM learner_answer_records WHERE request_id=?", (answer["request_id"],)).fetchone() == (1,)
        preview_req = {"identity": identity, "mode": "withdraw_source", "target_id": q["event_id"]}
        preview = api("POST", "/api/learning/forget/preview", preview_req)
        commit = {**preview_req, "learner_epoch": preview["learner_epoch"], "preview_digest": preview["preview_digest"]}
        assert len(preview["preview_digest"]) == 64
        assert call("POST", "/api/learning/forget/commit", {**commit, "preview_digest": "0"*64})[0] == 409
        assert db.execute("SELECT COUNT(*) FROM events WHERE event_id=?", (q["event_id"],)).fetchone() == (1,)
        assert api("POST", "/api/learning/forget/commit", commit)["committed"] is True
        assert db.execute("SELECT COUNT(*) FROM events WHERE event_id=?", (q["event_id"],)).fetchone() == (0,)
        retained = db.execute("SELECT content FROM events WHERE event_id=?", (reply["event_id"],)).fetchone()
        assert retained and json.loads(retained[0])["text"] == answer["text"]
    assert api("GET", "/api/state")["kimi"]["metrics"].get("requests", 0) == 0
    return {"capabilities_missing_weights": True, "teaching_permission": "default_disabled",
            "renderer_binding_and_observation": True, "retired_claim_rejected": True, "renderer_retired": True,
            "activity_retry_same_instance": True, "unverified_asr_rejected": True, "typed_answer_writes": 1,
            "stale_forget_http": 409, "source_withdrawn": True, "independent_answer_retained": True}


def run_api_checks(client, fixture, report):
    call, api = client.request, client.api
    learner = api("POST", "/api/learners", {"name": "Synthetic smoke", "namespace": "simulator"})
    other = api("POST", "/api/learners", {"name": "Synthetic other", "namespace": "simulator"})
    lid = learner["learner_id"]
    session = api("POST", "/api/sessions", {"learner_id": lid, "resume": True})
    sid = session["session_id"]
    with sqlite3.connect(fixture / "runtime/data/simulator.sqlite3") as db:
        for index in range(130):
            db.execute("INSERT INTO turns VALUES(?,?,?,?,?,?,?,?,?,?)",
                       ("turn_" + uuid.uuid4().hex, lid, sid, "synthetic", session["generation"],
                        "user", f"history {index}", "shown", "[]", "2026-11-04T00:00:00Z"))
    state = api("GET", "/api/state")
    cursor = state["session"]["history_before"]
    path = f"/api/learners/{lid}/sessions/{sid}/history"
    history = api("GET", path + f"?before={cursor}&limit=2")
    assert [row["content"] for row in history["items"]] == ["history 104", "history 105"]
    assert call("GET", path + "?limit=51")[0] == 400
    assert call("GET", f"/api/learners/{other['learner_id']}/sessions/{sid}/history")[0] == 400
    comparison_path = f"/api/learners/{lid}/sessions/{sid}/comparisons"
    comparison = {
        "submission_id": "release-smoke-comparison-1", "question": "Does threshold change stopping?",
        "changed_variable": "distance threshold",
        "conditions": [{"name": "same car and speed", "status": "reported_same"}],
        "trials": [{"label": "A", "setting": "20 cm", "status": "reported",
                    "result": "hit the wall once", "trial_count": 1},
                   {"label": "B", "setting": "30 cm", "status": "not_tested",
                    "result": None, "trial_count": None}],
        "pending_plan": {"text": "Try thirty centimeters next time", "accepted": False},
        "source_type": "learner_report"}
    saved = api("POST", comparison_path, comparison)
    assert saved["item"]["source_type"] == "simulated" and not saved["item"]["hardware_verified"]
    assert api("POST", comparison_path, comparison) == saved
    assert api("GET", comparison_path)["items"] == [saved["item"]]
    assert call("GET", f"/api/learners/{other['learner_id']}/sessions/{sid}/comparisons")[0] == 400
    state = api("GET", "/api/state")
    assert len(state["session"]["state"]["attempts"]) == 1
    assert not state["session"]["state"].get("pending_step")
    assert api("GET", f"/api/learners/{lid}/memories") == []
    # Reject stale capture/submit requests before opening a device or making a
    # model request. Actual capture remains a separate device acceptance task.
    before_generation = state["session"]["generation"]
    before_recording = state["audio"]["recording_generation"]
    before_requests = state["kimi"]["metrics"].get("requests", 0)
    assert before_requests == 0, "unexpected_model_request"
    # This fixture has no delivery policy, models, device enumeration, or loop
    # permission. Exercise only rejected API paths; never enable a real lease.
    assert state["voice_loop"]["available"] is False
    assert not state["voice_loop"].get("client_loop_id")
    loop_before = state["voice_loop"]
    loop_state_before = state["session"]["state"]
    loop_turns_before = state["session"]["turns"]
    loop_status_before = state["session"]["status"]
    stale = before_generation + 1
    # Stable selection is lazy: state reads/start validation must not enumerate
    # or open devices. An unknown/incomplete binding is rejected before cancel.
    assert state["audio"]["stable_binding_available"] is False
    topology_before = state["audio"]["input_topology_revision"]
    loop_path = f"/api/sessions/{sid}/voice-loop"
    loop_tag = {"client_loop_id": "synthetic-never-enabled", "loop_epoch": 1}
    enable = {"client_loop_id": loop_tag["client_loop_id"], "expected_generation": before_generation,
              "language": learner.get("language", "zh"), "device_key": "synthetic-not-enumerated",
              "expected_input_topology_revision": max(1, topology_before)}
    loop_start = {"session_id": sid, "expected_generation": before_generation,
                  "voice_loop": loop_tag}
    loop_turn = {"text": "Synthetic voice-loop rejection", "expected_generation": before_generation,
                 "auto_speak": True, "client_submission_id": "synthetic-loop-submit",
                 "voice_loop": loop_tag, "recording_generation": before_recording}
    loop_cases = [
        ("enable_missing_fields", loop_path + "/enable", {}),
        ("enable_disabled", loop_path + "/enable", enable),
        ("enable_invalid_id", loop_path + "/enable", {**enable, "client_loop_id": "not/a/loop"}),
        ("enable_stale_generation", loop_path + "/enable", {**enable, "expected_generation": stale}),
        ("heartbeat_no_lease", loop_path + "/synthetic-never-enabled/heartbeat", {"loop_epoch": 1}),
        ("heartbeat_invalid_epoch", loop_path + "/synthetic-never-enabled/heartbeat", {"loop_epoch": 0}),
        ("stop_no_lease", loop_path + "/synthetic-never-enabled/stop", {"loop_epoch": 1, "reason": "user"}),
        ("stop_invalid_epoch", loop_path + "/synthetic-never-enabled/stop", {"loop_epoch": 0, "reason": "user"}),
        ("start_without_lease", "/api/audio/record/start", loop_start),
        ("endpoint_requires_bound_input", "/api/audio/record/start", {**loop_start, "endpoint_mode": "voice_endpoint_v1"}),
        ("start_stale_generation", "/api/audio/record/start", {**loop_start, "expected_generation": stale}),
        ("turn_without_lease", f"/api/sessions/{sid}/turns", loop_turn),
        ("turn_stale_generation", f"/api/sessions/{sid}/turns", {**loop_turn, "expected_generation": stale}),
        ("turn_missing_recording", f"/api/sessions/{sid}/turns", {k: v for k, v in loop_turn.items() if k != "recording_generation"}),
        ("turn_missing_loop", f"/api/sessions/{sid}/turns", {k: v for k, v in loop_turn.items() if k != "voice_loop"}),
    ]
    report["voice_loop_negative_cases"] = []
    for case_id, request_path, payload in loop_cases:
        status, _ = call("POST", request_path, payload)
        report["voice_loop_negative_cases"].append({"id": case_id, "http_status": status})
        assert status == 400, (case_id, status)
        unchanged = api("GET", "/api/state")
        assert unchanged["voice_loop"] == loop_before, case_id
        assert unchanged["session"]["generation"] == before_generation, case_id
        assert unchanged["session"]["state"] == loop_state_before, case_id
        assert unchanged["session"]["turns"] == loop_turns_before, case_id
        assert unchanged["session"]["status"] == loop_status_before, case_id
        assert unchanged["audio"]["recording_generation"] == before_recording, case_id
        assert unchanged["audio"]["recording"] is False, case_id
        assert unchanged["audio"]["capture_pending_result"] is False, case_id
        assert unchanged["audio"]["input_topology_revision"] == topology_before, case_id
        assert unchanged["audio"]["stable_binding_available"] is False, case_id
        assert unchanged["kimi"]["metrics"].get("requests", 0) == before_requests, case_id
    invalid_selections = [
        {"device_key": "synthetic-not-enumerated", "expected_input_topology_revision": topology_before},
        {"device_key": "synthetic-not-enumerated"},
        {"expected_input_topology_revision": topology_before},
        {"device_key": "synthetic-not-enumerated", "expected_input_topology_revision": 0},
        {"device_key": "synthetic-not-enumerated", "expected_input_topology_revision": topology_before,
         "device_id": 0},
    ]
    for selection in invalid_selections:
        assert call("POST", "/api/audio/record/start",
                    {"session_id": sid, "expected_generation": before_generation, **selection})[0] == 400
    assert call("POST", "/api/audio/record/start",
                {"session_id": sid, "expected_generation": stale})[0] == 400
    assert call("POST", f"/api/sessions/{sid}/turns",
                {"text": "Synthetic stale submission", "expected_generation": stale})[0] == 400
    for action in ("stop", "discard"):
        assert call("POST", "/api/audio/record/" + action,
                    {"session_id": sid, "recording_generation": before_recording,
                     "session_generation": before_generation})[0] == 400
    state = api("GET", "/api/state")
    assert state["session"]["generation"] == before_generation
    assert state["audio"]["recording_generation"] == before_recording
    assert state["audio"]["input_topology_revision"] == topology_before
    assert state["audio"]["stable_binding_available"] is False
    assert state["kimi"]["metrics"].get("requests", 0) == before_requests
    # The candidate verifier checks the WASM v1 header; streamed HTTP digests
    # above prove those same bytes were served, without the JSON API size cap.
    assert state["camera"]["state"] == "closed"
    assert state["audio"]["recording"] is False
    assert state["local_asr"]["phase"] == "disabled"
    assert state["local_asr"]["active"] is False and state["local_asr"]["busy"] is False
    assert state["audio"]["asr_ready"] is False
    assert state["ptz"]["mode"] == "off"
    report["integrated_contracts"] = check_companion_and_learning(client, fixture, state)
    report.update(checks_passed=True, namespace="simulator", synthetic_turns=130,
                  history_query_and_owner=True, ui_assets_available=True,
                  comparison_saved_and_replayed=True, plan_not_promoted_to_completion=True,
                  stale_recording_and_submission_rejected_without_mutation=True,
                  voice_loop_disabled_by_default=True,
                  voice_loop_rejections_preserve_owner_and_audio=True,
                  unconfigured_local_asr_disabled=True,
                  invalid_stable_bindings_rejected_without_mutation=len(invalid_selections),
                  device_enumeration_initialized=False,
                  camera_open=False, audio_recording=False, ptz_mode="off")

def run_smoke(args):
    if not __debug__:
        raise SmokeFailure("run_without_python_optimization_to_keep_api_assertions")
    root, ui, output = args.root.resolve(), args.ui.resolve(), args.output.resolve()
    executable = (args.exe or root / "target/release" /
                  ("ai-tutor.exe" if os.name == "nt" else "ai-tutor")).resolve()
    if output == ui or output.is_relative_to(ui):
        raise SmokeFailure("output_must_be_outside_ui")
    output.mkdir(parents=True, exist_ok=False)
    fixture = output / "fixture"
    descriptor = fixture / "runtime/server.json"
    candidate_path = args.manifest.resolve() if args.manifest else output / "candidate-manifest.json"
    report = {
        "schema_version": 1, "run_id": uuid.uuid4().hex,
        "acceptance_run_id": os.environ.get("AI_TUTOR_ACCEPTANCE_RUN_ID"),
        "acceptance_case_id": os.environ.get("AI_TUTOR_ACCEPTANCE_CASE_ID"),
        "test_type": "release_process_http_fixture", "passed": False,
        "checks_passed": False, "production_data_used": False,
        "devices_requested": False, "browser_requested": False,
        "visual_browser_acceptance": "NOT_RUN_separate_browser_acceptance",
        "real_model_acceptance": "NOT_RUN_no_inference_requested",
        "physical_device_acceptance": "NOT_RUN_no_device_requested",
        "http_assets": {}, "candidate_verified": False,
        "candidate_manifest_origin": "provided" if args.manifest else "created_from_existing_files",
        "native_source_provenance": "NOT_ESTABLISHED_by_http_probe; correlate release-build.json by manifest SHA",
    }
    process, client, manifest_digest = None, None, None
    try:
        if args.manifest_sha256 and not args.manifest:
            raise SmokeFailure("manifest_digest_requires_existing_manifest")
        if not args.manifest:
            create_candidate(root, executable, ui, candidate_path)
        manifest_digest = args.manifest_sha256 or hash_file(candidate_path)
        candidate = verify_candidate(root, executable, ui, candidate_path,
                                     expected_manifest_sha256=manifest_digest)
        report.update(ui_build_git=candidate["git"], executable=candidate["executable"],
                      candidate_manifest_sha256=manifest_digest,
                      ui_manifest_sha256=candidate["ui_manifest_sha256"],
                      expected_files=candidate["files"])
        shutil.copytree(ui, fixture / "frontend/dist")
        pins = candidate.get("teaching_runtime_files", {})
        if pins:
            program_source = teaching_asset_source(root, executable)
            for name, digest in pins.items():
                target = fixture/name
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(program_source/name, target)
                check_hash(name, digest, hash_file(target))
            report["installed_teaching_files"] = pins
            report["teaching_file_origin"] = "frozen_bundle" if program_source != root else "source_checkout"
        verify_candidate(root, executable, fixture / "frontend/dist", candidate_path,
                         expected_manifest_sha256=manifest_digest)
        report["candidate_verified"] = True
        with socket.socket() as reserved:
            reserved.bind(("127.0.0.1", 0))
            port = reserved.getsockname()[1]
        command = [str(executable), "--root", str(fixture), "--port", str(port), "--no-browser"]
        process = subprocess.Popen(command, cwd=fixture, env=isolated_environment(fixture),
                                   creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        report["owned_process_id"] = process.pid
        deadline = time.monotonic() + 30
        info = read_owned_descriptor(descriptor, process, port, deadline)
        client = HttpClient(port, info["token"])
        while True:
            try:
                if client.request("GET", "/api/state", authenticated=False)[0] != 401:
                    raise SmokeFailure("unauthenticated_api_not_rejected")
                break
            except (ConnectionRefusedError, ConnectionResetError):
                if time.monotonic() >= deadline or process.poll() is not None:
                    raise
                time.sleep(.05)
        verify_served_files(client, candidate["files"], report["http_assets"], check_visual_media=True)
        run_api_checks(client, fixture, report)
    except Exception as error:
        report["error_type"] = type(error).__name__
        # Errors generated here include only paths, codes and digests.
        report["error"] = str(error)
    finally:
        if process is not None:
            if client is not None and process.poll() is None:
                try:
                    client.api("POST", "/api/shutdown", {})
                    report["shutdown_http_accepted"] = True
                except (OSError, ValueError, SmokeFailure, http.client.HTTPException):
                    report["shutdown_http_accepted"] = False
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.terminate()
                report["forced_owned_process_stop"] = True
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=5)
                    report["forced_owned_process_kill"] = True
            report["process_exit_code"] = process.returncode
            report["descriptor_removed_by_process"] = not descriptor.exists()
            if descriptor.exists():
                # Delete only this exited process's local token-bearing descriptor.
                try:
                    if json.loads(descriptor.read_text(encoding="utf-8")).get("pid") == process.pid:
                        descriptor.unlink()
                        report["stale_owned_descriptor_removed_by_probe"] = True
                except (OSError, ValueError):
                    pass
        if report["candidate_verified"]:
            try:
                verify_candidate(root, executable, ui, candidate_path,
                                 expected_manifest_sha256=manifest_digest)
                verify_candidate(root, executable, fixture / "frontend/dist", candidate_path,
                                 expected_manifest_sha256=manifest_digest)
                report["candidate_unchanged_after_run"] = True
            except Exception as error:
                report["candidate_unchanged_after_run"] = False
                report["post_run_artifact_error"] = str(error)
        report["passed"] = bool(
            report["checks_passed"] and "error" not in report
            and report.get("candidate_unchanged_after_run")
            and report.get("shutdown_http_accepted")
            and report.get("descriptor_removed_by_process")
            and report.get("process_exit_code") == 0
            and not report.get("forced_owned_process_stop"))
        report["checked_at"] = datetime.datetime.now(datetime.timezone.utc).isoformat()
        (output / "report.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
        print(json.dumps({"passed": report["passed"], "report": str(output / "report.json"),
                          "candidate_manifest_sha256": report.get("candidate_manifest_sha256"),
                          "error": report.get("error")}))
    return 0 if report["passed"] else 1


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--ui", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--exe", type=Path, help="Use this candidate binary; otherwise target/release/ai-tutor[.exe].")
    parser.add_argument("--manifest", type=Path, help="Verify an existing frozen candidate; otherwise create one in output.")
    parser.add_argument("--manifest-sha256", help="Independently retained candidate manifest digest.")
    parser.add_argument("--no-browser", action="store_true", help="Explicitly document HTTP-only intent (always enforced).")
    args = parser.parse_args(argv)
    try:
        return run_smoke(args)
    except (OSError, ValueError, SmokeFailure) as error:
        print(json.dumps({"passed": False, "error_type": type(error).__name__, "error": str(error)}))
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
