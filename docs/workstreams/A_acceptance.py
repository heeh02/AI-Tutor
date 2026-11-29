#!/usr/bin/env python3
"""Run Pro A's F acceptance cases. With no flags, print the unexecuted matrix.

Use --case to rerun selected IDs, --software for real Rust tests, and --http
for an isolated simulator process. Only --allow-model-call permits a model
request, after verifying that the local Omni provider is selected and ready.
Exit 0 means the selected scope passed, 1 means failure, 2 means incomplete.
"""
import argparse
import datetime as dt
import http.client
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import time
import uuid
from pathlib import Path
from urllib.parse import urlsplit


HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
MANIFEST = HERE / "A_ACCEPTANCE_CASES.json"
BASE = "/api/companion"
V1 = "companion_motion_c1_v1"
V2 = "companion_motion_c1_v2"


class NotRun(Exception):
    def __init__(self, reason, detail):
        super().__init__(detail)
        self.reason = reason


class Failed(Exception):
    pass


def require(condition, detail):
    if not condition:
        raise Failed(detail)


def loopback(value):
    try:
        url = urlsplit(value)
        port = url.port
    except ValueError as error:
        raise argparse.ArgumentTypeError("invalid local workstation URL") from error
    if (url.scheme != "http" or url.hostname not in {"127.0.0.1", "localhost"}
            or not port or url.username is not None or url.password is not None
            or url.path not in {"", "/"} or url.query or url.fragment):
        raise argparse.ArgumentTypeError("supply http://127.0.0.1:PORT without a path or credentials")
    return port


class LocalWorkstation:
    def __init__(self, port):
        self.port = port
        self.token = os.environ.get("AI_TUTOR_TOKEN", "")
        if not re.fullmatch(r"[A-Za-z0-9_.~-]{1,256}", self.token):
            raise NotRun("ENV_REQUIRED", "Set AI_TUTOR_TOKEN to the local launch token.")
        health = self.request("GET", "/api/health", authenticated=False)
        if health.get("application") != "ai-tutor-local":
            raise NotRun("ENV_REQUIRED", "The specified port does not identify an AI Tutor workstation.")
        require(health.get("status") == "ok", "The AI Tutor workstation reported an unhealthy state.")

    def request(self, method, path, data=None, *, authenticated=True, timeout=10, invalid_probe=False):
        # A literal loopback connection bypasses proxies and never follows a redirect.
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=timeout)
        headers = {"Content-Type": "application/json", "Accept": "application/json"}
        if authenticated:
            headers["Cookie"] = "ai_tutor_local=" + self.token
        try:
            try:
                conn.connect()
            except OSError as error:
                raise NotRun("ENV_REQUIRED", "Cannot connect to the dedicated loopback workstation.") from error
            conn.request(method, path, None if data is None else json.dumps(data).encode(), headers)
            reply = conn.getresponse()
            status = reply.status
            raw = reply.read(2 * 1024 * 1024 + 1)
        except (OSError, http.client.HTTPException) as error:
            raise Failed(f"{method} {path} did not complete after connecting.") from error
        finally:
            conn.close()
        if status in {401, 403}:
            raise NotRun("ENV_REQUIRED", "Workstation authorization failed. Check the current loopback launch token.")
        if status in {404, 405}:
            raise NotRun("DEP_REQUIRED", f"{method} {path} needs the integrated PM route.")
        require(len(raw) <= 2 * 1024 * 1024, f"Oversize response for {path}.")
        try:
            body = json.loads(raw)
        except (ValueError, UnicodeError) as error:
            raise Failed(f"{method} {path} returned HTTP {status} and invalid JSON.") from error
        if status == 400 and isinstance(body, dict) and body.get("detail") == "接口不存在":
            raise NotRun("DEP_REQUIRED", f"{method} {path} needs the integrated PM route.")
        if invalid_probe:
            require(status in {400, 422} and isinstance(body, dict) and bool(body.get("detail")),
                    f"{path} did not reject a malformed empty envelope during route preflight.")
            return body
        require(200 <= status < 300 and isinstance(body, dict), f"{method} {path} returned HTTP {status} or an invalid object.")
        return body


def http_case(args, case):
    if args.http is None:
        raise NotRun(case["reason"], "Supply --http on an isolated simulator after PM integrates the routes.")
    real_model = case["runner"] == "model"
    if real_model and not args.allow_model_call:
        raise NotRun("AUTHORIZATION_REQUIRED", "This case needs --allow-model-call.")
    client = LocalWorkstation(args.http)
    world = client.request("GET", BASE + "/world")
    identity = world.get("identity")
    if not isinstance(identity, dict) or identity.get("namespace") != "simulator":
        raise NotRun("ENV_REQUIRED", "Select a disposable simulator session for this release probe.")
    require(all(key in identity for key in ("learner_id", "learner_epoch", "session_id", "generation")),
            "World response lacks the complete caller identity.")
    virtual = world.get("virtual", {})
    if virtual.get("mount_state") == "active":
        raise NotRun("ENV_REQUIRED", "The current simulator has an active renderer. Use an isolated session.")
    if real_model:
        status = client.request("GET", "/api/state").get("teaching", {})
        if status.get("provider") != "qwen_omni" or status.get("local") is not True or status.get("available") is not True:
            raise NotRun("ENV_REQUIRED", "Select and provision a ready local qwen_omni provider on the candidate.")
        if status.get("running") != 0:
            raise NotRun("ENV_REQUIRED", "Choose an idle simulator with a verified empty foreground queue.")
    # These empty messages cannot identify a mount or a request. Check cleanup
    # availability before registering anything, including on partial PM integrations.
    routes = ["/renderer/register", "/renderer/observe", "/motion/execution/status", "/motion/execution/cancel"]
    if real_model:
        routes.append("/motion/claim")
    for route in routes:
        client.request("POST", BASE + route, {}, invalid_probe=True)
    run_id = uuid.uuid4().hex
    version = V1 if real_model else V2
    instance = "a-probe-" + run_id
    rid = "wave-" + run_id
    rig = {"rig_id": "xiaoyu_lite", "rig_version": "wave_stay_v1" if real_model else "named_actions_v1",
           "named_actions": ["wave"] if real_model else ["wave", "nod"]}
    common = {"contract_version": version, "expected_identity": identity}
    registration = dict(common, renderer_instance_id=instance, rig=rig)
    previous = virtual.get("renderer_binding")
    if previous is not None:
        require(virtual.get("mount_state") == "retired" and isinstance(previous, dict),
                "World reported an ambiguous pre-existing renderer.")
        registration["replaces_renderer"] = previous
    registered = client.request("POST", BASE + "/renderer/register", registration)
    renderer = registered.get("renderer")
    require(isinstance(renderer, dict) and renderer.get("renderer_instance_id") == instance
            and renderer.get("rig_version") == rig["rig_version"]
            and type(renderer.get("execution_epoch")) is int and renderer["execution_epoch"] > 0,
            f"Registration returned an invalid binding for {instance}.")
    envelope = dict(common, renderer=renderer)
    request = dict(envelope, request_id=rid)
    observation = dict(envelope, observation_seq=1, position=[0.0, 0.0, 0.5], yaw_deg=0)
    error = None
    evidence = {"mount": instance, "request_id": rid, "contract": version}
    try:
        require(registered.get("contract_version") == version and registered.get("identity") == identity,
                "Registration echoed a different contract or identity.")
        if real_model:
            candidate = client.request("POST", BASE + "/motion/plan",
                dict(request, learner_id=identity["learner_id"], instruction="请原地轻轻挥手，时长1200毫秒。",
                     allow_remote_fallback=False), timeout=105)
            plan = candidate.get("plan", {})
            require(candidate.get("provider") == "qwen_omni" and candidate.get("fallback_from") is None
                    and plan.get("action") == "wave" and plan.get("duration_ms") == 1200
                    and plan.get("root_motion", {}).get("kind") == "stay" and plan.get("keyframes") == []
                    and candidate.get("execution", {}).get("status") == "candidate_ready",
                    "Local provider did not produce the expected strictly bound wave.")
        accepted = client.request("POST", BASE + "/renderer/observe", observation).get("observation", {})
        require(accepted.get("source") == "browser_renderer_report" and accepted.get("renderer") == renderer
                and accepted.get("observation_seq") == 1 and accepted.get("position") == observation["position"],
                "The root observation lacks the requested source, binding or position.")
        if real_model:
            grant = client.request("POST", BASE + "/motion/claim", request)
            require(grant.get("status") == "authorized" and grant.get("renderer") == renderer
                    and grant.get("plan") == plan and bool(grant.get("execution_id")), "The grant did not match the saved plan.")
            evidence.update(provider=candidate["provider"], execution_id=grant["execution_id"])
        cancelled = client.request("POST", BASE + "/motion/execution/cancel", dict(request, reason="explicit_cancel"))
        expected = "revoked_unconfirmed" if real_model else "retired"
        current = client.request("POST", BASE + "/motion/execution/status", request)
        require(cancelled.get("status") == expected and current.get("status") == expected
                and current.get("reason") == "explicit_cancel", "Cancellation and status disagree.")
        evidence["final_status"] = expected
    except (NotRun, Failed, KeyError, TypeError, AttributeError) as caught:
        error = caught
    finally:
        try:
            cleanup = client.request("POST", BASE + "/motion/execution/cancel", dict(request, reason="unmounted"))
            require(cleanup.get("renderer_retired") is True, "Cleanup did not retire the probe mount.")
        except (NotRun, Failed) as cleanup_error:
            raise Failed(f"Could not verify cleanup of probe mount {instance}: {cleanup_error}") from error
    if error is not None:
        raise error
    return evidence


def software_case(args, case):
    if not args.software:
        raise NotRun("NOT_SELECTED", "Pass --software to run this Rust check on the selected candidate.")
    cargo = shutil.which("cargo")
    if not cargo:
        raise NotRun("ENV_REQUIRED", "Cargo is missing from PATH.")
    command = [cargo, "test", "--locked", "-p", "ai-tutor", "--lib", case["filter"], "--", "--test-threads=4"]
    env = dict(os.environ, CARGO_TERM_COLOR="never")
    env.pop("AI_TUTOR_TOKEN", None)
    try:
        done = subprocess.run(command, cwd=REPO, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                              encoding="utf-8", errors="replace", timeout=args.cargo_timeout, check=False)
    except subprocess.TimeoutExpired as error:
        raise Failed(f"Cargo exceeded the configured {args.cargo_timeout}s limit.") from error
    lines = done.stdout.splitlines()
    summary = next((line for line in reversed(lines) if line.startswith("test result:")), None)
    if done.returncode:
        if not summary and any(marker in done.stdout for marker in
                ("No space left on device", "Unable to find libclang", "no matching package named",
                 "failed to download", "Could not find directory of OpenSSL installation")):
            raise NotRun("ENV_REQUIRED", "Cargo dependencies, native toolchain or free disk space need provisioning.")
        failed = [line for line in lines if line.startswith("test ") and line.endswith(" ... FAILED")]
        compiler = next((line for line in lines if line.startswith(("error[", "error:"))), None)
        raise Failed(" | ".join(failed + [summary or compiler or f"Cargo exited {done.returncode}."]))
    passed = [line[5:-len(" ... ok")] for line in lines if line.startswith("test ") and line.endswith(" ... ok")]
    # Match the named tests, not an empty filter or an unrelated all-green command.
    passed_names = {name.strip().split("::")[-1] for name in passed}
    missing = sorted(set(case["required_tests"]) - passed_names)
    require(bool(summary) and not missing and any(re.match(r"test result: ok\. [1-9][0-9]* passed; 0 failed; 0 ignored;", line)
                for line in lines), f"Required tests did not all run: {missing or summary}.")
    return {"command": command[1:], "summary": summary, "passed_tests": [name.strip() for name in passed]}


def git_info():
    def read(*args):
        try:
            result = subprocess.run(["git", *args], cwd=REPO, text=True, stdout=subprocess.PIPE,
                                    stderr=subprocess.DEVNULL, check=True, timeout=10)
            return result.stdout.strip()
        except (OSError, subprocess.SubprocessError):
            return None
    head = read("rev-parse", "--verify", "HEAD")
    dirty = read("status", "--porcelain", "--untracked-files=normal")
    return head, None if dirty is None else bool(dirty)


def main():
    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
    cases = manifest["cases"]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--software", action="store_true", help="execute the selected Rust tests")
    parser.add_argument("--http", type=loopback, metavar="LOOPBACK_URL", help="probe a dedicated simulator process")
    parser.add_argument("--allow-model-call", action="store_true", help="authorize one local Omni planning attempt")
    parser.add_argument("--case", dest="ids", action="append", choices=[case["case_id"] for case in cases])
    parser.add_argument("--expected-commit", metavar="SHA", help="require a clean checkout at this full candidate SHA")
    parser.add_argument("--cargo-timeout", type=int, default=1200, metavar="SECONDS")
    parser.add_argument("--output", type=Path, help="write result JSON here instead of standard output")
    args = parser.parse_args()
    if args.allow_model_call and args.http is None:
        parser.error("--allow-model-call requires --http")
    if args.cargo_timeout < 1:
        parser.error("--cargo-timeout must be positive")
    if args.expected_commit and not re.fullmatch("[0-9a-fA-F]{40}", args.expected_commit):
        parser.error("--expected-commit needs a 40-digit Git SHA")
    if args.output and args.output.resolve() in {MANIFEST, Path(__file__).resolve()}:
        parser.error("choose an output file distinct from the manifest and runner")
    head, dirty = git_info()
    chosen = set(args.ids or (case["case_id"] for case in cases))
    records = []
    for case in cases:
        if case["case_id"] not in chosen:
            continue
        row = dict(case, implementation_commit=head, result="NOT_RUN", reason=None)
        started = time.monotonic()
        try:
            if args.expected_commit and (head != args.expected_commit.lower() or dirty is not False):
                raise NotRun("DEP_REQUIRED", "Checkout does not match the requested clean candidate commit.")
            if case["runner"] == "external":
                raise NotRun(case["reason"], case["evidence_required"])
            row["evidence"] = software_case(args, case) if case["runner"] == "cargo" else http_case(args, case)
            row["result"] = "PASS"
        except NotRun as skipped:
            row.update(reason=skipped.reason, detail=str(skipped))
        except (Failed, OSError, ValueError, KeyError, TypeError, AttributeError) as issue:
            row.update(result="FAIL", reason="CHECK_FAILED", detail=str(issue))
        row["elapsed_seconds"] = round(time.monotonic() - started, 3)
        records.append(row)
    counts = {state: sum(row["result"] == state for row in records) for state in ("PASS", "FAIL", "NOT_RUN")}
    outcome = "FAIL" if counts["FAIL"] else "INCOMPLETE" if counts["NOT_RUN"] or not records else "PASS"
    report = {"schema_version": 1, "timestamp_utc": dt.datetime.now(dt.timezone.utc).isoformat(),
              "scope": "entire_manifest" if len(records) == len(cases) else "selected_cases",
              "entire_manifest_passed": len(records) == len(cases) and outcome == "PASS",
              "implementation_commit": head, "working_tree_dirty": dirty,
              "runner_platform": platform.platform(), "outcome": outcome, "counts": counts, "cases": records}
    payload = json.dumps(report, indent=2, ensure_ascii=False) + "\n"
    if args.output:
        args.output.write_text(payload, encoding="utf-8")
    else:
        sys.stdout.write(payload)
    return {"PASS": 0, "FAIL": 1, "INCOMPLETE": 2}[outcome]


if __name__ == "__main__":
    sys.exit(main())
