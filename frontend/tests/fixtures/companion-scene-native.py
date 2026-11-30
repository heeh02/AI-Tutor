"""Run pinned JS drivers against an isolated native Core, with no shared service directory."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import tempfile
import time
import urllib.request


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=8)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=3)


def descriptor(process, desc, port):
    for _ in range(120):
        if desc.is_file():
            info = json.loads(desc.read_bytes())
            if int(info["port"]) != port:
                raise RuntimeError("service descriptor port mismatch")
            return info
        if process.poll() is not None:
            raise RuntimeError("core exited during startup")
        time.sleep(0.1)
    raise RuntimeError("core descriptor timeout")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("driver", choices=("manual", "v13"))
    parser.add_argument("dist", type=Path)
    args = parser.parse_args()
    required = {"B_SCENE_NATIVE_EXE", "B_SCENE_NATIVE_SOURCE", "B_SCENE_NATIVE_SHA256",
                "B_RENDERER_CANDIDATE", "B_RENDERER_UI_MANIFEST_SHA256", "B_RENDERER_DRIVER_SHA256",
                "B_RENDERER_EVIDENCE_DIR"}
    missing = sorted(key for key in required if not os.environ.get(key))
    if missing:
        parser.error("missing: " + ", ".join(missing))
    env = os.environ.copy()
    for key in required - {"B_SCENE_NATIVE_EXE", "B_RENDERER_EVIDENCE_DIR"}:
        length = 40 if key in {"B_SCENE_NATIVE_SOURCE", "B_RENDERER_CANDIDATE"} else 64
        if not re.fullmatch(f"[0-9a-f]{{{length}}}", env[key]):
            parser.error("invalid pin: " + key)
    binary = Path(env["B_SCENE_NATIVE_EXE"]).resolve(strict=True)
    dist = args.dist.resolve(strict=True)
    tests = Path(__file__).resolve().parents[1]
    name = "companion-scene-product.browser.mjs" if args.driver == "manual" else "companion-scene-v13.browser.mjs"
    driver = tests / name
    manifest_file = dist / "build-manifest.json"
    manifest = json.loads(manifest_file.read_bytes())
    if manifest["git"] != {"sha": env["B_RENDERER_CANDIDATE"], "dirty": False} or manifest["build_mode"] != "release":
        parser.error("fixed release UI source mismatch")
    for path, key in [(binary, "B_SCENE_NATIVE_SHA256"), (manifest_file, "B_RENDERER_UI_MANIFEST_SHA256"),
                      (driver, "B_RENDERER_DRIVER_SHA256")]:
        if sha(path) != env[key]:
            parser.error("wrong digest for " + path.name)
    evidence = Path(env["B_RENDERER_EVIDENCE_DIR"]).resolve()
    evidence.mkdir(parents=True, exist_ok=True)
    run = Path(tempfile.mkdtemp(prefix="native-scene-", dir=evidence))
    env["B_RENDERER_EVIDENCE_DIR"] = str(run)
    report = {"native_source": env["B_SCENE_NATIVE_SOURCE"], "native_executable_sha256": sha(binary),
              "ui_source": manifest["git"]["sha"], "ui_manifest_sha256": sha(manifest_file),
              "launcher_sha256": sha(Path(__file__)), "driver": name, "driver_sha256": sha(driver),
              "source_match": env["B_RENDERER_CANDIDATE"] == env["B_SCENE_NATIVE_SOURCE"], "status": "FAIL"}
    try:
        with tempfile.TemporaryDirectory(prefix="b13-scene-core-") as folder:
            root = Path(folder)
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                port = sock.getsockname()[1]
            with (root / "core.log").open("wb") as log:
                command = [binary, "--root", root, "--no-browser", "--port", str(port)]
                process = subprocess.Popen(command, stdout=log, stderr=log)
                try:
                    desc = root / "runtime" / "server.json"
                    info = descriptor(process, desc, port)
                    origin = f"http://127.0.0.1:{port}"
                    if os.path.isdir("/proc/self"):
                        observed = sha(Path(f"/proc/{process.pid}/exe"))
                        if observed != report["native_executable_sha256"]:
                            raise RuntimeError("running Core image mismatch")
                        report["observed_process_sha256"] = observed

                    def post(path, data):
                        request = urllib.request.Request(origin + "/api/" + path, json.dumps(data).encode(),
                            {"Content-Type": "application/json", "Cookie": "ai_tutor_local=" + info["token"]})
                        with urllib.request.urlopen(request, timeout=4) as reply:
                            return json.load(reply)

                    learner = post("learners", {"name": "Renderer test learner", "language": "en",
                                                "help_style": "guided", "namespace": "simulator"})
                    session = post("sessions", {"learner_id": learner["learner_id"], "resume": True})
                    if session.get("namespace") != "simulator" or not session.get("activity_id"):
                        raise RuntimeError("isolated simulator activity was not established")
                    env["AI_TUTOR_SCENE_TEST_SERVER_FILE"] = str(desc)
                    node = shutil.which("node")
                    requested = root / "restart.requested"
                    observed_restart = root / "restart.observed"
                    restart_cases = {"core-restart", "core-restart-resident"}.intersection(env.get("B_SCENE_V13_CASES", "").split(","))
                    if len(restart_cases) > 1:
                        raise ValueError("each restart case needs an independently seeded native process")
                    with_restart = args.driver == "v13" and bool(restart_cases)
                    if with_restart:
                        env["B_SCENE_RESTART_REQUEST"] = str(requested)
                        env["B_SCENE_RESTART_OBSERVED"] = str(observed_restart)
                    completed = subprocess.Popen([node, driver, origin, dist, root / "frontend" / "dist"], env=env)
                    deadline = time.monotonic() + 300
                    try:
                        while completed.poll() is None:
                            if time.monotonic() >= deadline:
                                raise RuntimeError("browser driver timeout")
                            if with_restart and requested.is_file() and "restart" not in report:
                                old_pid = process.pid
                                stop(process)
                                old_exit = process.returncode
                                desc.unlink(missing_ok=True)
                                process = subprocess.Popen(command, stdout=log, stderr=log)
                                descriptor(process, desc, port)
                                proc_exe = Path(f"/proc/{process.pid}/exe")
                                after = sha(proc_exe) if proc_exe.exists() else None
                                if after is not None and after != report["native_executable_sha256"]:
                                    raise RuntimeError("restarted Core image mismatch")
                                report["restart"] = {"old_pid": old_pid, "old_exit": old_exit, "new_pid": process.pid,
                                                     "new_executable_sha256": after, "same_root_and_port": True}
                                observed_restart.write_text(json.dumps(report["restart"]))
                            time.sleep(0.1)
                    finally:
                        stop(completed)
                    report["driver_exit"] = completed.returncode
                    reports = sorted(run.glob("*/report.json"))
                    report["browser_reports"] = {str(p.relative_to(run)): sha(p) for p in reports}
                    if completed.returncode or len(reports) != 1:
                        return completed.returncode or 1
                    result = json.loads(reports[0].read_bytes())
                    if result.get("status") != "PASS":
                        return 1
                    report["status"] = "PASS"
                finally:
                    stop(process)
        return 0
    finally:
        destination = run / "native-core.json"
        destination.write_text(json.dumps(report, indent=2) + "\n")
        print(destination, flush=True)


if __name__ == "__main__":
    raise SystemExit(main())
