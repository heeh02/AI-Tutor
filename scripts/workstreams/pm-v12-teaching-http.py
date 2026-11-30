"""Verify that an ambiguous local teaching send survives retries and process restart."""

import hashlib
from importlib import import_module
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
import uuid

# Both probes start the same production executable and use only its public routes.
http = import_module("pm-v12-learning-http")


def install_fixture(source, root, delivery, sidecar_mode):
    try:
        import cryptography
    except ImportError as error:
        raise RuntimeError("The probe's Python interpreter needs cryptography for the loopback TLS fixture") from error

    http.disable_speech(root)
    http.write_json(root / "runtime/teaching-provider-policy.json", {"protocol_version": 1, "provider": "qwen_omni"})
    http.write_json(root / "runtime/tutor-delivery.json", {"protocol_version": 1, "mode": delivery})
    http.write_json(root / "models/qwen-omni/download-manifest.json", {
        "repository": "Qwen/Qwen2.5-Omni-7B-GPTQ-Int4", "metadata_only": False,
    })
    runtime = root / "runtime/omni-runtime"
    interpreter = runtime / "Scripts/python.exe"
    if os.name == "nt":
        subprocess.run([sys.executable, "-m", "venv", "--without-pip", "--system-site-packages", str(runtime)], check=True)
    else:
        interpreter.parent.mkdir(parents=True)
        interpreter.symlink_to(Path(sys.executable).resolve())
    http.require(interpreter.is_file(), "Could not prepare the candidate's managed Python executable")

    for name in (source / "scripts/teaching-runtime-files.txt").read_text().splitlines():
        target = root / name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source / name, target)
    service = source / "scripts/omni-service"
    bundle = root / "bin/omni-service"
    shutil.copytree(service, bundle, ignore=shutil.ignore_patterns("__pycache__", "test*", "*.ps1"))
    fixture = root / "synthetic-omni"
    fixture.mkdir()
    shutil.copyfile(service / "managed_owner.py", fixture / "managed_owner.py")
    shutil.copyfile(service / "test_managed_owner.py", fixture / "test_managed_owner.py")
    # Production starts Python with -S. The existing fixture runs the real owner/TLS
    # handshake, then reads the authenticated POST body, records one line and closes
    # or waits for shutdown. The only synthetic component is the model application.
    packages = str(Path(cryptography.__file__).resolve().parents[1])
    (bundle / "managed_owner.py").write_text(
        "import argparse, asyncio, sys\n"
        "from pathlib import Path\n"
        "sys.path.insert(0, str(Path.cwd() / 'synthetic-omni'))\n"
        f"sys.path.append({packages!r})\n"
        "from test_managed_owner import fixture\n"
        "parser = argparse.ArgumentParser()\n"
        "parser.add_argument('--port', type=int, required=True)\n"
        "parser.add_argument('--instance', required=True)\n"
        "args = parser.parse_args()\n"
        f"mode = {sidecar_mode!r} + '=' + str(Path.cwd() / 'received')\n"
        "raise SystemExit(asyncio.run(fixture(mode, args.instance, args.port)))\n",
        encoding="utf-8",
    )


def record_session_grant(root, identity):
    scope = {key: identity[key] for key in ("namespace", "learner_id", "session_id")}
    http.write_json(root / "runtime/teaching-fallback-permission.json", {
        "version": "teaching_fallback_permission_v1", "purpose": "ordinary_teaching_omni_to_deepseek", "revision": 1,
        "grants": [{"grant_id": str(uuid.uuid4()), "scope": dict(scope, kind="session"),
                    "expires_at_unix_ms": int(time.time() * 1000) + 600_000}],
    })


def ready(app):
    teaching = app.state()["teaching"]
    service = teaching.get("service") or {}
    http.require(not teaching.get("error") and service.get("phase") != "error",
                 f"Managed synthetic Omni could not start: {teaching.get('error') or service.get('error')}")
    return teaching["available"]


def verify_counts(root, delivery):
    with http.database(root) as db:
        counts = {table: http.scalar(db, "SELECT count(*) FROM " + table)
                  for table in ("submission_receipts_v2", "teaching_outbox_v2", "provider_runs", "tutor_segments")}
        counts["user_turns"] = http.scalar(db, "SELECT count(*) FROM turns WHERE role='user'")
        counts["assistant_turns_with_content"] = http.scalar(db, "SELECT count(*) FROM turns WHERE role='assistant' AND content!=''")
        counts["empty_cancelled_streams"] = http.scalar(db, "SELECT count(*) FROM turns WHERE role='assistant' AND status='cancelled' AND content=''")
        counts["unknown_outbox"] = http.scalar(db, "SELECT count(*) FROM teaching_outbox_v2 WHERE status='unknown'")
    http.require(counts == {
        "submission_receipts_v2": 1, "teaching_outbox_v2": 1, "provider_runs": 1, "tutor_segments": 0,
        "user_turns": 1, "assistant_turns_with_content": 0, "empty_cancelled_streams": int(delivery == "segments"),
        "unknown_outbox": 1,
    }, "Unexpected SQLite counts " + str(counts))
    return counts


def scenario(binary, source, root, report, delivery, sidecar_mode):
    root.mkdir()
    install_fixture(source, root, delivery, sidecar_mode)
    evidence = report["checks"][delivery] = {}
    with http.Core(binary, root, report) as app:
        http.wait_for(lambda: ready(app), "managed Omni TLS readiness", timeout=30)
        identity = http.new_session(app)
        record_session_grant(root, identity)
        permission = app.state()["teaching_remote_fallback"]
        http.require(permission["configuration_checked"] and permission["current_session"]["all_future_requests_in_session"],
                     "The scoped operator grant was not live")
        lookup = {"identity": identity, "schema_version": 2, "client_submission_id": "core-teaching"}
        body = dict(lookup, input_origin={"kind": "typed"}, auto_speak=False, text="test-missing-reply, synthetic transport check")
        path = "/api/sessions/" + identity["session_id"] + "/turns"
        receipt = app.post(path, body)
        received = root / "received"
        http.wait_for(lambda: received.is_file() and received.stat().st_size > 0, "authenticated full POST at the model boundary")
        evidence["sidecar_mode"] = sidecar_mode
        http.require(received.read_bytes() == b"POST\n", "Multiple local POSTs reached the sidecar")
        if sidecar_mode == "hold-after-body":
            http.require(app.post(http.STATUS, lookup)["teaching"]["state"] == "sending", "Outbox lost its in-flight send")
            app.post("/api/sessions/" + identity["session_id"] + "/cancel", {})
            evidence["cancelled_through_product_after_receipt"] = True

        def settle():
            row = app.post(http.STATUS, lookup)
            return row if row["teaching"]["state"] not in {"pending", "sending", "claimed"} else None

        settled = http.wait_for(settle, "terminal teaching receipt")
        http.require(settled["teaching"]["state"] == "unknown" and app.post(path, body) == settled,
                     "An ambiguous send did not replay its original unknown receipt")
        route = app.state()["teaching_remote_fallback"]["last_request"]
        http.require(route["request_id_sha256"] == hashlib.sha256(receipt["request_id"].encode()).hexdigest()
                     and route["generation"] == receipt["generation"], "Fallback evidence belongs to another request")
        http.require(route["allowed_at_capture"] and not route["fallback_claimed"]
                     and route["fallback_transport"] == "not_dispatched", "A remote fallback was claimed or dispatched")
        http.require(not any(route[key] for key in ("shown", "audio_started", "handed_off")), "Unreceived reply appeared as delivered")
        for key in ("allowed_at_capture", "fallback_claimed", "fallback_transport", "shown", "audio_started", "handed_off"):
            evidence[key] = route[key]
        evidence["teaching_status"] = settled["teaching"]["state"]
        evidence["sqlite"] = verify_counts(root, delivery)
        http.require(received.read_bytes() == b"POST\n", "Replaying the receipt resubmitted the model request")

    with http.Core(binary, root, report) as app:
        http.resume(app, identity)
        http.require(app.post(http.STATUS, lookup) == settled and app.post(path, body) == settled,
                     "An uncertain teaching receipt changed across restart")
        http.require(received.read_bytes() == b"POST\n", "Restart sent another POST")
        http.require(verify_counts(root, delivery) == evidence["sqlite"], "Restart duplicated teaching work")
        evidence["post_count_after_retry_and_restart"] = 1


def teaching_probe(binary, source, root, report):
    service = source / "scripts/omni-service"
    report.update({
        "model_application": "synthetic local TLS responder", "model_weights_loaded": False,
        "real_learner_or_device_used": False, "remote_credential_supplied": False,
        "managed_owner_sha256": http.digest(service / "managed_owner.py"),
        "synthetic_sidecar_sha256": http.digest(service / "test_managed_owner.py"),
    })
    scenario(binary, source, root / "whole", report, "whole_reply", "drop-after-body")
    scenario(binary, source, root / "segments", report, "segments", "hold-after-body")


if __name__ == "__main__":
    http.run_probe("v1.2_teaching_http_dispatch", __file__, teaching_probe)
