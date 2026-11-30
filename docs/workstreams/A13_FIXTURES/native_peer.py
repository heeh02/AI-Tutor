#!/usr/bin/env python3
"""Run the CPU renderer peer over authenticated HTTP against one pinned native child."""
import argparse
import hashlib
from importlib import import_module
from importlib.util import find_spec
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

import wire_faults
import withdrawal_probe

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(ROOT / "scripts/workstreams"))
vehicle = import_module("pm-v12-teaching-http")
http = vehicle.http
SHA = http.digest
TEACHING_MODES = ("activity", "missing", "withdrawn")
NODE_MODES = ("activity", "missing", "stop")

# In the fixture's private copy only, replace the synthetic model output. The
# subprocess manager, TLS ownership verification, real teaching POST and Core stay unchanged.
SCRIPTED_REPLY = '''                        if mode == "wire":
                            assert authorized and headers[0].startswith("POST /v1/chat/completions ")
                            prompts = [m["content"] for m in json.loads(body)["messages"] if m["role"] == "user"]
                            assert len(prompts) == 1
                            marker = "\\n\\nREQUEST_DATA:\\n"
                            if marker in prompts[0]:
                                request = json.loads(prompts[0].rsplit(marker, 1)[1])
                                rid = request["request_id"]
                                eid = request["context"]["current_user_event_id"]
                                assert rid and eid
                                proof = b"POST\\n"
                                reply = {"schema_version":"1.0", "request_id":rid, "reply_text":"请观察积木。",
                                         "teaching_move":"give_hint", "used_evidence_ids":[eid], "needs_clarification":False,
                                         "task_update_candidates":[], "memory_candidates":[]}
                            else:
                                # Only the separately requested standalone plan after the withdrawn activity.
                                request = json.loads(prompts[0])
                                rid = request["request_id"]
                                assert request["task"] == "motion_plan" and rid == "a13-unrelated-standalone"
                                proof = b"PLAN\\n"
                                reply = {"protocol_version":1, "plan_id":rid, "duration_ms":800,
                                         "action":"wave", "root_motion":{"kind":"stay"}, "keyframes":[]}
                            with Path(proof_path).open("ab") as counter:
                                counter.write(proof)
                            result["choices"][0]["message"]["content"] = json.dumps(reply,ensure_ascii=False)
'''


class Failed(Exception):
    pass


def check(condition, reason):
    if not condition:
        raise Failed(reason)


def teach(app, activity, root, report):
    nonce = "native-a13-policy-turn"
    turn = {"schema_version":2, "identity":activity, "client_submission_id":nonce,
            "text":"请演示如何走近红色积木。", "auto_speak":False, "input_origin":{"kind":"typed"}}
    submission = app.post("/api/sessions/" + activity["session_id"] + "/turns", turn)
    check(submission["status"] == "accepted" and submission["kind"] == "turn", "turn_rejected")
    lookup = {key:turn[key] for key in ("schema_version", "identity", "client_submission_id")}

    def settled():
        receipt = app.post("/api/learning/submissions/status", lookup)
        return receipt if receipt["teaching"]["state"] not in ("pending", "claimed", "sending") else None

    saved = http.wait_for(settled, "a13_teaching_settled", timeout=25)
    check(saved["teaching"]["state"] == "completed", "teaching_not_completed")
    check((root / "received").read_bytes() == b"POST\n", "teaching_dispatch_count")
    with http.database(root) as db:
        check(http.scalar(db, "SELECT count(*) FROM provider_runs") == 1, "teaching_provider_run_count")
    report["teaching_transport_calls_before_motion"] = 1
    source_event = {key:saved[key] for key in ("event_id", "event_version", "request_id")}
    return {"opportunity_id":saved["request_id"], "source_event":source_event,
            "source":{"client_submission_id":nonce, "original_generation":activity["generation"]}}


def renderer_source_hash():
    files = (sorted((ROOT / "frontend").glob("*.js")) + sorted((ROOT / "frontend/vendor").rglob("*.js"))
             + [ROOT / "frontend/tests/fixtures/companion-scene-host-harness.mjs"])
    hashes = {str(path.relative_to(ROOT)): SHA(path) for path in files}
    return hashlib.sha256(json.dumps(hashes, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def run(a, report, log):
    with tempfile.TemporaryDirectory(prefix="a13-local-peer-") as directory:
        root = Path(directory)
        if a.mode in TEACHING_MODES:
            report["stage"] = "prepare_local_teaching_peer"
            vehicle.install_fixture(ROOT, root, "segments", "wire")
            script = root / "synthetic-omni/test_managed_owner.py"
            original = script.read_text()
            anchor = '                        if mode == "pool":\n'
            check(original.count(anchor) == 1, "teaching_fixture_anchor")
            script.write_text(original.replace(anchor, SCRIPTED_REPLY + anchor))
            compile(script.read_text(), str(script), "exec")
        else:
            http.disable_speech(root)
        report["stage"] = "start_core"
        with http.Core(a.core.resolve(), root, report) as app:
            live = Path(f"/proc/{app.process.pid}/exe")
            if live.exists():
                check(SHA(live) == report["core_sha256"], "running_core_digest_mismatch")
                report["live_core_sha256"] = SHA(live)
            if a.mode in TEACHING_MODES:
                report["stage"] = "local_teaching_ready"
                http.wait_for(lambda: vehicle.ready(app), "a13_managed_provider", timeout=30)
            identity = http.new_session(app)
            if a.mode == "faults":
                report["stage"] = "authenticated_delivery_faults"
                wire_faults.run(app, identity, report)
                report["stage"] = "verified"
                return
            config = {}
            if a.mode in TEACHING_MODES:
                report["stage"] = "submit_authenticated_turn"
                config = teach(app, identity, root, report)
                if a.mode == "withdrawn":
                    report["stage"] = "prepare_accepted_activity"
                    withdrawal_probe.run(app, root, identity["activity_id"], config, report)
                    check((root / "received").read_bytes() == b"POST\nPLAN\n", "independent_motion_plan_dispatch_count")
                    with http.database(root) as db:
                        revoked = http.scalar(db, "SELECT count(*) FROM submission_receipts_v2 WHERE kind='turn' AND status='revoked'")
                    check(revoked == 1, "withdrawal_receipt_not_revoked")
                    report.update(execution_model_calls=0, model_weights_loaded=False, revoked_turn_receipts=revoked,
                                  selection="one_fixed_activity_policy", stage="verified")
                    return
            world = app.read(app.request("GET", "/api/companion/world"), "/api/companion/world")
            config.update(mode=a.mode, identity=world["identity"], activity_id=identity["activity_id"],
                          base=f"http://127.0.0.1:{app.port}/api", cookie="ai_tutor_local=" + app.token)
            # The operator credential exists only in this ephemeral private directory.
            options = root / "private-input.json"
            options.write_text(json.dumps(config))
            options.chmod(0o600)
            output = root / "peer-result.json"
            report["stage"] = "cpu_peer"
            result = subprocess.run(["node", "--test", "--test-reporter=tap", str(HERE / "scene_peer.test.mjs")],
                                    cwd=ROOT, env=dict(os.environ, A13_PEER_INPUT=str(options), A13_PEER_REPORT=str(output)),
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=50)
            report["node_exit"] = result.returncode
            log.write(result.stdout.replace(app.token.encode(), b"[redacted]"))
            if result.returncode:
                reason = re.search(rb"(?m)^  error: '([a-z][a-z0-9_]{0,63})'\r?$", result.stdout)
                if reason:
                    report["renderer_rejection"] = reason.group(1).decode("ascii")
                raise Failed("renderer_peer_failed")
            check(re.search(rb"(?m)^# pass 1\r?$", result.stdout) and output.is_file(), "zero_renderer_cases")
            peer = json.loads(output.read_bytes())
            check(peer["version"] == "pro_a13_renderer_peer_v1" and peer["mode"] == a.mode
                  and peer["renderer"] == "three_cpu_objects_controlled_render_fence", "renderer_case_disagreement")
            report["peer"] = peer
            if a.mode in TEACHING_MODES:
                check((root / "received").read_bytes() == b"POST\n", "model_called_during_execution")
                with http.database(root) as db:
                    calls = http.scalar(db, "SELECT COUNT(*) FROM provider_runs")
                    turns = http.scalar(db, "SELECT COUNT(*) FROM submission_receipts_v2 WHERE kind='turn'")
                check(calls == 1 and turns == 1, "extra_model_or_input")
                report.update(execution_model_calls=0, model_weights_loaded=False,
                              selection="one_fixed_activity_policy", persisted_input_turns=turns)
            report["stage"] = "shutdown"
        check(report["clean_shutdowns"] == 1, "clean_shutdown_required")
        report["stage"] = "verified"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core", type=Path, required=True)
    parser.add_argument("--expected-core-sha256", required=True)
    parser.add_argument("--candidate", required=True)
    parser.add_argument("--mode", choices=["stop", "activity", "missing", "faults", "withdrawn"], required=True)
    parser.add_argument("--output", type=Path, required=True)
    a = parser.parse_args()
    if not re.fullmatch(r"[0-9a-f]{64}", a.expected_core_sha256) or not re.fullmatch(r"[0-9a-f]{40}", a.candidate):
        parser.error("supply a full candidate SHA and executable digest")
    if a.output.resolve().is_relative_to(ROOT) or a.output.exists() or a.output.with_suffix(".local.log").exists():
        parser.error("choose a fresh report and private log outside the checkout")
    a.output.parent.mkdir(parents=True, exist_ok=True)
    with a.output.open("x") as out, a.output.with_suffix(".local.log").open("xb") as log:
        r = {"schema_version":"a13_native_cpu_scene_peer_v1", "candidate":a.candidate, "mode":a.mode,
             "expected_core_sha256":a.expected_core_sha256, "clean_shutdowns":0, "verified_cases":[],
             "driver_sha256":SHA(Path(__file__)), "fixture_sha256":SHA(HERE / "activity_wire.json"),
             "node_peer_sha256":SHA(HERE / "scene_peer.test.mjs"),
             "fault_peer_sha256":SHA(HERE / "wire_faults.py"),
             "withdrawal_peer_sha256":SHA(HERE / "withdrawal_probe.py"),
             "renderer_sources_sha256":renderer_source_hash()}
        try:
            if not a.core.is_file() or (a.mode in NODE_MODES and not shutil.which("node")):
                r.update(result="WAIT_ENV", reason="missing_core_or_node")
            elif a.mode in TEACHING_MODES and not find_spec("cryptography"):
                r.update(result="WAIT_ENV", reason="missing_loopback_tls_dependency")
            else:
                r["core_sha256"] = SHA(a.core)
                check(r["core_sha256"] == a.expected_core_sha256, "core_digest_mismatch")
                run(a, r, log)
                check(r["clean_shutdowns"] == 1, "missing_native_shutdown")
                check(r["renderer_sources_sha256"] == renderer_source_hash(), "renderer_sources_changed")
                r.update(result="PASS", verified_cases=[a.mode])
        except AssertionError as error:
            reason = str(error)
            r.update(result="FAIL", reason=reason if re.fullmatch(r"[a-z][a-z0-9_]{0,64}", reason) else "assertion_failed")
        except Failed as error:
            r.update(result="FAIL", reason=str(error))
        except Exception as error:
            r.update(result="FAIL", reason=type(error).__name__)
        print(json.dumps(r, indent=2), file=out)
    print(json.dumps({"result": r["result"], "stage": r.get("stage"), "reason": r.get("reason"), "checks":len(r["verified_cases"])}))
    return {"PASS":0, "FAIL":1, "WAIT_ENV":2}[r["result"]]


if __name__ == "__main__":
    sys.exit(main())
