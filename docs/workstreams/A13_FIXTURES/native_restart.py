#!/usr/bin/env python3
"""Kill only the spawned synthetic Core, start the pinned binary on its old database, and reconcile."""
import argparse
from contextlib import ExitStack
from importlib import import_module
import hashlib
import json
import math
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.request import ProxyHandler, Request, build_opener

SCENES = Path(__file__).resolve().parents[1] / "A_SIM_FIXTURES" / "s1_scenes_v1.json"
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "scripts/workstreams"))
isolated_environment = import_module("pm-v12-learning-http").isolated_environment


class Failed(Exception):
    pass


def check(condition, code):
    if not condition:
        raise Failed(code)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


class Core:
    def __init__(self, binary, root, report, stack, stage):
        self.report, self.stage = report, stage
        self.opener = build_opener(ProxyHandler({}))
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        self.base = f"http://127.0.0.1:{port}/api/"
        self.process = subprocess.Popen(
            [str(binary), "--root", str(root), "--port", str(port), "--no-browser"],
            cwd=root, env=isolated_environment(root), stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        stack.callback(self.close)
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            check(self.process.poll() is None, "core_startup_failed")
            try:
                desc = json.loads((root / "runtime/server.json").read_bytes())
                if desc["pid"] == self.process.pid and desc["port"] == port and desc["token"]:
                    self.cookie = "ai_tutor_local=" + desc["token"]
                    with self.opener.open(self.base + "health", timeout=1) as health:
                        if json.load(health).get("status") == "ok":
                            break
            except (OSError, URLError, ValueError, KeyError):
                pass
            time.sleep(0.05)
        else:
            raise Failed("core_startup_timeout")
        live_image = Path(f"/proc/{self.process.pid}/exe")
        if live_image.exists():
            check(sha(live_image) == report["core_sha256"], "running_core_digest_mismatch")
            report["live_image_sha256_checks"] += 1

    def close(self):
        if self.process.poll() is None:
            self.process.kill()
        self.process.wait(timeout=10)

    def request(self, path, data=None, *, reject=()):
        request = Request(self.base + path, headers={"Cookie": self.cookie, "Content-Type": "application/json"},
                          data=None if data is None else json.dumps(data).encode())
        t0 = time.monotonic_ns()
        try:
            response = self.opener.open(request, timeout=5)
        except HTTPError as error:
            response = error
        with response:
            status = response.status
            body = json.load(response)
        entry = {"boot": self.stage, "operation": path.rsplit("/", 1)[-1],
                 "http": status, "elapsed_us": (time.monotonic_ns() - t0) // 1000}
        self.report["events"].append(entry)
        if status != 200:
            reason = body.get("detail")
            entry["reason"] = reason if isinstance(reason, str) and re.fullmatch(r"[a-z][a-z0-9_]{0,63}", reason) else "unclassified"
        if reject:
            check(status == 400 and entry.get("reason") in reject, "wrong_rejection")
        else:
            check(status == 200, "unexpected_http_status")
        return body

    def bind(self, identity, activity, scene_fixture, name):
        registration = self.request("companion/renderer/register", {
            "contract_version": "companion_motion_c1_v1", "expected_identity": identity,
            "renderer_instance_id": name,
            "rig": {"rig_id": "xiaoyu_lite", "rig_version": "wave_stay_v1", "named_actions": ["wave"]}})
        owner = {"protocol_version": "companion_scene_task_v1", "expected_identity": identity,
                 "scope": {"activity_id": activity}, "backend": scene_fixture["task"]["backend"],
                 "renderer": registration["renderer"]}
        self.request("companion/scene/bind", owner)
        return owner


def run(binary, report):
    fixture = json.loads(SCENES.read_bytes())
    with tempfile.TemporaryDirectory(prefix="a13-core-crash-") as directory, ExitStack() as stack:
        root = Path(directory)
        first = Core(binary, root, report, stack, 1)
        learner = first.request("learners", {"name": "Synthetic A13 probe", "language": "en",
                                           "help_style": "guided", "namespace": "simulator"})
        session = first.request("sessions", {"learner_id": learner["learner_id"], "resume": True})
        identity = first.request("companion/world")["identity"]
        check(identity["namespace"] == "simulator", "wrong_namespace")
        old = first.bind(identity, session["activity_id"], fixture, "a13-before-boot")
        key = {**old, "task_id": "crash-during-wave"}
        obs = fixture["scenes"]["near"]
        first.request("companion/scene/observe", {**old, "snapshot": obs})
        first.request("companion/scene/create", {**key, "goal": fixture["task"]["goal"]})
        turn = first.request("companion/scene/claim", key)["step"]
        check(turn["kind"] == "face_entity", "first_step_not_turn")
        # Controlled renderer pose. Core independently checks tick, speed, dependency and endpoint.
        time.sleep(turn["skill"]["duration_ms"] / 1000)
        obs["robot"]["yaw_rad"] = turn["skill"]["to_yaw_rad"]
        obs["tick"] += 1
        obs["observation_seq"] += 1
        first.request("companion/scene/observe", {**old, "snapshot": obs})
        finished = first.request("companion/scene/finish", {**key, "step_id": turn["step_id"]})
        prefix = finished["completed_prefix"]
        check(len(prefix) == 1 and prefix[0]["kind"] == "face_entity"
              and prefix[0]["source"] == "accepted_scene_observation", "missing_verified_prefix")
        wave = first.request("companion/scene/claim", key)["step"]
        check(wave["kind"] == "wave" and wave["requires_c1_claim"] is True, "wave_not_prepared")
        c1 = {"contract_version": "companion_motion_c1_v1", "expected_identity": identity, "renderer": old["renderer"]}
        first.request("companion/renderer/observe", {**c1, "observation_seq": 1,
                      "position": [obs["robot"]["x"], 0, obs["robot"]["z"]], "yaw_deg": math.degrees(obs["robot"]["yaw_rad"])})
        grant = first.request("companion/motion/claim", {**c1, "request_id": wave["step_id"]})
        receipt = {**c1, "execution_id": grant["execution_id"]}
        started = first.request("companion/motion/receipt", {**receipt, "receipt_seq": 1, "status": "started"})
        check(started["status"] == "started", "c1_not_started")
        first.close()
        report["events"].append({"boot": 1, "operation": "kill_and_wait", "issued_steps": 2, "prefix_length": 1,
                                 "c1_receipt_seq": 1})
        second = Core(binary, root, report, stack, 2)
        reopened = second.request("sessions", {"learner_id": learner["learner_id"], "resume": True})
        check(reopened["session_id"] == identity["session_id"], "learning_session_changed")
        world = second.request("companion/world")
        check(world["identity"] == identity and world["virtual"].get("renderer_binding") is None, "old_binding_restored")
        second.request("companion/motion/receipt", {**receipt, "receipt_seq": 2, "status": "completed"},
                       reject=("motion_renderer_unregistered",))
        current = second.bind(identity, session["activity_id"], fixture, "a13-after-boot")
        envelope = {**current, "task_id": key["task_id"], "previous_owner": old}
        for _ in range(2):
            archived = second.request("companion/scene/recover", envelope)
            check(archived["status"] == "unknown" and archived["reason"] == "scene_core_restarted", "wrong_restart_outcome")
            check(archived["read_only"] is True and archived["automatic_replay"] is False, "archive_not_read_only")
            check(archived["step"] is None and archived["completed_prefix"] == prefix, "restarted_prefix_changed")
            uncertain = archived["unconfirmed_step"]
            check(uncertain["step_id"] == wave["step_id"] and uncertain["status"] == "unknown"
                  and uncertain["lease_remaining_ms"] == 0, "restored_old_lease")
        # The previous C1 tuple can only read accepted history. It carries no new permit.
        c1_old = {**c1, "request_id": wave["step_id"]}
        archived_c1 = second.request("companion/motion/execution/status", c1_old)
        check(archived_c1["read_only"] is True and archived_c1["automatic_replay"] is False
              and archived_c1["can_execute"] is False and archived_c1["lease_remaining_ms"] == 0,
              "c1_history_granted_authority")
        check(archived_c1["status"] == "unknown" and archived_c1["reason"] == "motion_core_restarted"
              and archived_c1["last_receipt"]["receipt_seq"] == 1 and archived_c1["last_receipt"]["status"] == "started"
              and archived_c1["last_receipt"]["source"] == "browser_renderer_report", "lost_c1_receipt_prefix")
        check(archived_c1["execution_digest"] == hashlib.sha256(grant["execution_id"].encode()).hexdigest()
              and "plan" not in archived_c1 and "execution_id" not in archived_c1, "c1_execution_not_attributable")
        second.request("companion/motion/execution/status", {**c1_old, "contract_version":"companion_motion_c1_v2"},
                       reject=("motion_contract_version",))
        second.request("companion/scene/cancel", key, reject=("scene_owner_mismatch",))
        second.request("companion/motion/receipt", {**receipt, "receipt_seq": 2, "status": "completed"},
                       reject=("motion_renderer_mismatch",))
        wrong = {**old, "scope": {"activity_id": "other-activity"}}
        second.request("companion/scene/recover", {**envelope, "previous_owner": wrong}, reject=("scene_owner_mismatch",))
        after = second.request("companion/world")
        check(after["execution_runtime"]["diagnostics"]["outcomes"]["issued"] == 0, "automatic_c1_reissue")
        newkey = {**current, "task_id": "new-separate-operator-intent"}
        second.request("companion/scene/observe", {**current, "snapshot": obs})
        second.request("companion/scene/create", {**newkey, "goal": fixture["task"]["goal"]})
        # A new process conservatively holds resources for one maximum scene lease.
        # Archive reads expose zero authority. Only a later observation can open a new grant.
        second.request("companion/scene/claim", newkey, reject=("scene_resources_busy",))
        time.sleep(5)
        obs["observation_seq"] += 1
        second.request("companion/scene/observe", {**current, "snapshot": obs})
        new = second.request("companion/scene/claim", newkey)
        check(new["steps_issued"] == 1 and new["step"]["step_id"] != wave["step_id"]
              and new["completed_prefix"] == [], "new_task_inherited_old_grant")
        report["events"].append({"boot": 2, "operation": "verified_read_only_recovery", "original_prefix_length": 1,
                                 "restored_lease_ms": 0, "automatic_c1_grants": 0, "fresh_scene_grants": 1})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core", type=Path, required=True)
    parser.add_argument("--expected-core-sha256", required=True)
    parser.add_argument("--candidate", required=True)
    parser.add_argument("--output", type=Path, required=True, help="new JSON report path; an earlier run is never replaced")
    args = parser.parse_args()
    if not re.fullmatch(r"[0-9a-f]{64}", args.expected_core_sha256) or not re.fullmatch(r"[0-9a-f]{40}", args.candidate):
        parser.error("supply a full candidate and executable digest")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    try:
        out = args.output.open("x", encoding="utf-8")
    except FileExistsError:
        parser.error("evidence output already exists; choose a new path")
    with out:
        report = {"schema_version": "a13_native_restart_v1", "candidate": args.candidate, "driver_sha256": sha(Path(__file__)),
                  "fixture_sha256": sha(SCENES), "expected_core_sha256": args.expected_core_sha256,
                  "live_image_sha256_checks": 0, "events": [], "verified_cases": []}
        try:
            binary = args.core.resolve()
            if not binary.is_file():
                report.update(result="WAIT_ENV", reason="pinned_native_core_missing")
            else:
                report["core_sha256"] = sha(binary)
                check(report["core_sha256"] == args.expected_core_sha256, "core_digest_mismatch")
                run(binary, report)
                report.update(result="PASS", verified_cases=["kill_inflight_wave_recover_confirmed_prefix"])
        except Failed as error:
            report.update(result="FAIL", reason=str(error))
        except KeyError as error:
            # Only literal protocol field names may enter the diagnostic report.
            field = error.args[0]
            code = field if isinstance(field, str) and re.fullmatch(r"[a-z][a-z_]{0,48}", field) else "unclassified"
            report.update(result="FAIL", reason="missing_field_" + code)
        except (TypeError, ValueError, OSError, URLError, subprocess.SubprocessError) as error:
            report.update(result="FAIL", reason=type(error).__name__)
        print(json.dumps(report, indent=2), file=out)
    print(json.dumps({"result": report["result"], "reason": report.get("reason"), "checks": len(report["verified_cases"])}))
    return {"PASS": 0, "FAIL": 1, "WAIT_ENV": 2}[report["result"]]


if __name__ == "__main__":
    sys.exit(main())
