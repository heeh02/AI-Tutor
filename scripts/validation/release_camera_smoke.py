"""Bind the existing, explicitly authorized native single-camera diagnostic to a release."""
import argparse
from datetime import datetime, timezone
import importlib.metadata
import json
import math
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import uuid

import camera_stream_smoke as camera
from release_artifacts import ArtifactError, check_hash, checked_path, checkout_git, hash_file, read_json, safe_name, verify_candidate


METHOD_ID = "camera_stream_native_main_v1_20261104"
PHASES = (("normal", 60, 0), ("slow_ack", 10, 150), ("reopened", 15, 0))
PACKAGES = {"websockets": "15.0.1", "Pillow": "12.3.0", "psutil": "7.0.0"}
ABSENT_CAMERA = "single_camera_required_or_explicit_id"
# Only explicit assertions of the frozen consumer or native-main protocol count
# as product failures. A new/unknown diagnostic error needs executor review.
PRODUCT_ERRORS = frozenset("""
    age_origin_changed audio_not_idle camera_catalog_not_array camera_close_not_acknowledged
    camera_epoch_invalid camera_id_missing camera_not_closed delivery_id_not_strictly_increasing
    duplicate_or_reversed_frame epoch_changed_between_consumers first_frame_timeout frame_id_invalid
    frame_stream_stalled image_dimensions_invalid insufficient_frames_or_no_owned_worker_observed
    jpeg_header_dimensions_mismatch jpeg_length_invalid jpeg_length_over_limit local_voice_became_active
    local_voice_policy_not_disabled message_type_invalid metadata_length_invalid metadata_protocol_invalid
    model_request_observed no_valid_capture_age_measurements owned_camera_worker_still_alive_after_close
    owned_descriptor_remained owned_main_shutdown_not_clean pixel_format_missing_or_invalid
    process_exited_before_ready provider_not_disabled ptz_not_off recording_unexpected
    reopen_reused_old_epoch reopened_worker_not_independently_observed second_jpeg_before_ack
    startup_deadline_exceeded state_contains_pixels stream_selected_target_unexpected track_key_invalid
    tracks_not_array unexpected_audio_activity unexpected_camera_restart unexpected_local_speech_service
    unexpected_ptz_activity unexpected_remote_model_activity unexpected_selected_target
    worker_alive_after_main_exit ws_binary_packet_required
""".split())


class Gate(Exception):
    def __init__(self, reason, detail):
        super().__init__(detail)
        self.reason = reason


class CameraEvidenceError(ArtifactError):
    """A diagnostic check with an operator-readable, non-identifying message."""


def require(condition, message):
    if not condition:
        raise CameraEvidenceError(message)


def digest_string(value):
    return isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value) is not None


def integer(value):
    return type(value) is int and value >= 0


def source_hashes(root):
    directory = root / "scripts/validation"
    return {key: hash_file(directory / name) for key, name in (
        ("script_sha256", "camera_stream_smoke.py"), ("helper_sha256", "database_compatibility_smoke.py"),
        ("method_sha256", "camera_stream_method_v1.json"))}


def prerequisites(root):
    for name, pin in camera.ASSETS.items():
        path = root / name
        if not path.exists():
            raise Gate("ENV_REQUIRED", f"Required fixed camera asset is absent: {name}")
        check_hash(name, pin, hash_file(path))
    for name, version in PACKAGES.items():
        try:
            installed = importlib.metadata.version(name)
        except importlib.metadata.PackageNotFoundError:
            installed = None
        if installed != version:
            raise Gate("ENV_REQUIRED", f"Camera diagnostic requires {name} {version}")


def verified_candidate(args):
    record = verify_candidate(args.root, args.exe, args.ui, args.manifest, expected_manifest_sha256=args.manifest_sha256)
    require(not record["git"]["dirty"] and record["git"] == checkout_git(args.root),
            "Camera diagnostic requires the clean source checkout recorded for this candidate")
    for key, actual in (("CANDIDATE_MANIFEST_SHA256", args.manifest_sha256),
                        ("EXECUTABLE_SHA256", record["executable"]["sha256"]), ("SOURCE_SHA", record["git"]["sha"])):
        bound = os.environ.get("AI_TUTOR_ACCEPTANCE_"+key)
        require(bound is None or bound == actual, "Frozen candidate binding differs from camera inputs")
    return record


def invoke_legacy(args, destination):
    # Leave the consumer's existing bounded timeouts and finally/owned-process
    # cleanup intact. The central runner owns the outer timeout and process job.
    command = [sys.executable, str(args.root / "scripts/validation/camera_stream_smoke.py"),
               "--real-camera", "--single-camera", "--root", str(args.root), "--exe", str(args.exe),
               "--ui", str(args.ui), "--output", str(destination)]
    return subprocess.run(command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL, check=False).returncode


def evaluate(raw, returncode, pins, started, finished):
    """Project only fixed method fields and cleanup observations into retained evidence."""
    require(type(raw.get("passed")) is bool and returncode in (0, 1) and raw["passed"] == (returncode == 0),
            "Camera child exit and report disagree")
    require(raw.get("method_id") == METHOD_ID, "Unexpected camera method")
    for key, expected in pins.items():
        observed = raw.get(key)
        require(digest_string(observed), f"Missing canonical digest for {key}")
        require(observed == expected, f"Digest mismatch for {key}: expected {expected}, observed {observed}")
    checked = datetime.fromisoformat(raw["checked_at"])
    require(checked.tzinfo is not None and started <= checked.timestamp() <= finished,
            "Camera report is outside this execution window")
    require(all(raw.get(key) is False for key in (
        "production_database_opened", "raw_media_saved", "physical_gimbal_stationarity_claimed", "browser_used"))
        and all(type(raw.get(key)) is int and raw[key] == 0 for key in (
            "audio_api_calls", "target_selection_api_calls", "ptz_api_calls")), "Unexpected diagnostic scope")
    require(raw.get("diagnostic_dependencies") == PACKAGES, "Camera child dependency metadata differs from the preflight")
    assets = raw.get("assets")
    require(isinstance(assets, dict) and set(assets) == set(camera.ASSETS), "Missing fixed camera asset observation")
    for path, expected in camera.ASSETS.items():
        check_hash(path, expected, assets[path]["sha256"])
    rows = raw["phases"]
    require(isinstance(rows, list) and len(rows) == len(PHASES), "Incorrect camera phase count")
    observation = {"method_id": METHOD_ID, **pins, "phases": [], "checked_at": checked.isoformat(),
                   "raw_media_saved": False, "audio_api_calls": 0, "target_selection_api_calls": 0, "ptz_api_calls": 0}
    epochs = []
    for row, (name, seconds, delay) in zip(rows, PHASES):
        status, frames = row["status"], row.get("frames", 0)
        require(row["id"] == name and status in ("not_run", "completed", "failed_partial_results_retained")
                and integer(frames), "Unexpected camera phase observation")
        if status != "not_run":
            require(row["requested_seconds"] == seconds and row["requested_ack_delay_ms"] == delay,
                    "Camera phase duration or ACK schedule differs from the frozen method")
        if status == "completed":
            epoch = row.get("camera_epoch_sha256")
            require(digest_string(epoch) and frames >= 2 and integer(row.get("clock_invalid_frames"))
                    and row["clock_invalid_frames"] < frames, "Incomplete completed camera phase")
            epochs.append(epoch)
        observation["phases"].append({"id": name, "status": status, "frames": frames,
                                      "seconds": seconds, "ack_delay_ms": delay})
    observed = raw.get("worker_processes_observed")
    require(isinstance(observed, list) and all(isinstance(w, dict) and integer(w.get("pid")) and w["pid"] > 0
            and type(w.get("created")) in (int, float) and math.isfinite(w["created"]) for w in observed),
            "Invalid owned-worker observation")
    workers = {(worker["pid"], worker["created"]) for worker in observed}
    require(len(workers) == len(observed), "Duplicate camera worker identity")
    closes = raw["closes"]
    require(isinstance(closes, list) and all(isinstance(c, dict) and c.get("camera_closed") is True
            and type(c.get("workers_alive")) is int and c["workers_alive"] == 0 and integer(c.get("observed_worker_count"))
            and c["observed_worker_count"] <= len(workers) for c in closes), "Invalid camera close observation")
    owner = raw["owner"]
    require(isinstance(owner, dict), "Invalid process owner observation")
    before, after = raw.get("protected_before_sha256"), raw.get("protected_after_sha256")
    protected = (isinstance(before, dict) and set(before) == set(camera.PROTECTED) and before == after
                 and all(v is None or digest_string(v) for v in before.values()) and raw.get("protected_files_unchanged") is True)
    never_opened = (raw.get("error_code") == ABSENT_CAMERA and not workers and "selected_device_id_sha256" not in raw
                    and integer(raw.get("enumerated_camera_count")) and raw["enumerated_camera_count"] != 1
                    and all(row["status"] == "not_run" for row in rows))
    cleanup = (owner.get("descriptor_bound") is True and owner.get("owned_process_reaped") is True
               and owner.get("shutdown_http_accepted") is True and owner.get("forced_owned_process_stop") is False
               and type(owner.get("exit_code")) is int and owner["exit_code"] == 0
               and bool(closes) and (raw.get("worker_cleanup_confirmed") is True or never_opened)
               and protected and not any(raw.get(k) for k in ("main_cleanup_error", "camera_cleanup_error", "protection_error")))
    observation.update(owned_workers=len(workers), acknowledged_closes=len(closes), protected_files_unchanged=protected)
    if raw["passed"]:
        require(cleanup and len(epochs) == 3 and epochs[0] == epochs[1] and epochs[1] != epochs[2]
                and len(workers) >= 2 and len(closes) >= 2 and 0 < closes[0]["observed_worker_count"] < closes[-1]["observed_worker_count"]
                and digest_string(raw.get("selected_device_id_sha256")) and raw.get("enumerated_camera_count") == 1
                and finished-started >= sum(item[1] for item in PHASES)
                and not raw.get("error_code"), "A passing camera report lacks its fixed phases, resource release or reopen evidence")
        return "PASS", None, 0, cleanup, observation
    if never_opened and cleanup:
        return "NOT_RUN", "ENV_REQUIRED", 2, cleanup, observation
    errors = [raw[k] for k in ("error_code", "main_cleanup_error", "camera_cleanup_error", "protection_error") if raw.get(k)]
    error_kinds = []
    for error in errors:
        http_error = any(re.fullmatch(f"http_{verb}_{re.escape(path)}_[45][0-9]{{2}}", str(error)) for verb, path in camera.ALLOWED)
        if error in PRODUCT_ERRORS or http_error:
            error_kinds.append(error)
        else:
            return "NOT_RUN", "EXECUTOR_ERROR", 3, cleanup, observation
    if error_kinds:
        observation["failed_assertions"] = error_kinds
        return "FAIL", "PRODUCT_ASSERTION", 1, cleanup, observation
    raise ArtifactError("Camera diagnostic failed without a classified assertion")


def run(args, launcher=None):
    args.root, args.exe, args.ui, args.manifest = (Path(os.path.abspath(p)) for p in (args.root, args.exe, args.ui, args.manifest))
    output = Path(os.path.abspath(args.output))
    receipt = Path(os.path.abspath(args.report)) if args.report else output / "report.json"
    checked_path(output.parent, directory=True)
    require(not output.exists() and not output.is_symlink() and receipt != output and receipt.parent in (output, output.parent)
            and not receipt.exists() and not receipt.is_symlink(), "Camera evidence requires fresh output and report paths")
    bundle = args.manifest.parent
    canonical_bundle = args.exe == bundle/"bin/ai-tutor.exe" and args.ui == bundle/"ui"
    for path in (output, receipt):
        require(not path.is_relative_to(args.ui) and path not in (args.exe, args.manifest) and
                (not canonical_bundle or not path.is_relative_to(bundle)) and
                (not path.is_relative_to(args.root) or path.is_relative_to(args.root/"target")), "Output overlaps candidate or source")
    output.mkdir()
    result = {"schema_version": 1, "test_type": "native_single_camera", "run_id": os.environ.get("AI_TUTOR_ACCEPTANCE_RUN_ID", uuid.uuid4().hex),
              "case_id": os.environ.get("AI_TUTOR_ACCEPTANCE_CASE_ID", "manual_single_camera"),
              "freeze_sha256": os.environ.get("AI_TUTOR_ACCEPTANCE_FREEZE_SHA256"), "candidate_manifest_sha256": args.manifest_sha256,
              "executable_sha256": None, "git": None, "status": "NOT_RUN", "reason": "EXECUTOR_ERROR",
              "cleanup": {"confirmed": True, "probe_started": False}, "observation": {}, "evidence_files": {}}
    code, scratch = 3, None
    stage = "verify_candidate"
    try:
        record = verified_candidate(args)
        result.update(git=record["git"], executable_sha256=record["executable"]["sha256"])
        if not args.real_single_camera:
            raise Gate("NOT_AUTHORIZED", "A single-camera capture grant is required")
        if platform.system() != "Windows" or platform.machine().lower() not in ("x86_64", "amd64"):
            raise Gate("ENV_REQUIRED", "Native camera acceptance requires Windows x64")
        stage = "check_local_camera_inputs"
        prerequisites(args.root)
        pins = {**source_hashes(args.root), "executable_sha256": result["executable_sha256"]}
        scratch = Path(tempfile.mkdtemp(prefix="ai-tutor-accept-camera-"))
        raw_directory = scratch / "observation"
        result["cleanup"] = {"confirmed": False, "probe_started": True}
        try:
            stage = "run_existing_camera_consumer"
            started = datetime.now(timezone.utc).timestamp()
            child_code = (launcher or invoke_legacy)(args, raw_directory)
            finished = datetime.now(timezone.utc).timestamp()
            stage = "read_camera_report"
            raw_path = checked_path(raw_directory / "report.json")
            require(raw_path.stat().st_size <= 16*1024*1024, "Camera diagnostic JSON exceeds the report limit")
            raw, raw_sha256 = read_json(raw_path)
            stage = "validate_camera_observations"
            status, reason, outcome, clean, observation = evaluate(raw, child_code, pins, started, finished)
            result["cleanup"]["confirmed"] = clean
            # Keep a whitelisted projection with the source digest. Original fixture
            # contents may include a temporary descriptor and per-device metadata.
            saved = output / "raw-camera" / "report.json"
            saved.parent.mkdir()
            with saved.open("x", encoding="utf-8") as out:
                json.dump({"schema_version": 1, "kind": "redacted_camera_observation", "source_report_sha256": raw_sha256, "child_exit": child_code,
                           "status": status, "reason": reason, "cleanup_confirmed": clean, **observation}, out, indent=2)
                out.write("\n")
            result["evidence_files"][safe_name(saved.relative_to(receipt.parent).as_posix())] = hash_file(saved)
            result.update(status=status, reason=reason, observation=observation)
            code = outcome
        finally:
            try:
                verified_candidate(args)
                require(source_hashes(args.root) == {k: v for k, v in pins.items() if k != "executable_sha256"},
                        "Camera method or source changed during the diagnostic")
            except (OSError, ValueError):
                stage = "reverify_candidate_and_probe"
                raise
    except Gate as exc:
        result.update(status="NOT_RUN", reason=exc.reason, observation={"detail": str(exc)})
        code = 2
    except (OSError, ValueError, TypeError, KeyError, AttributeError, subprocess.SubprocessError) as exc:
        error = {"stage": stage, "error_type": type(exc).__name__}
        if isinstance(exc, CameraEvidenceError):
            error["detail"] = str(exc)
        if stage in ("verify_candidate", "reverify_candidate_and_probe"):
            for label, path in (("observed_manifest_sha256", args.manifest), ("observed_executable_sha256", args.exe)):
                try:
                    error[label] = hash_file(path)
                except (OSError, ValueError):
                    error[label] = None
        result.update(status="NOT_RUN", reason="EXECUTOR_ERROR", observation=error)
        code = 3
    finally:
        if scratch is not None:
            if result["cleanup"]["confirmed"]:
                try:
                    shutil.rmtree(scratch)
                except OSError:
                    result["cleanup"]["confirmed"] = False
                    result.update(status="NOT_RUN", reason="EXECUTOR_ERROR")
                    code = 3
            if scratch.exists():
                result["cleanup"]["recovery_fixture_under_system_temp"] = scratch.name
        result["candidate_attributed"] = result["status"] in ("PASS", "FAIL")
        with receipt.open("x", encoding="utf-8") as out:
            json.dump(result, out, indent=2)
            out.write("\n")
    print(json.dumps({"status": result["status"], "reason": result["reason"], "report": str(receipt)}))
    return code


def parser():
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("root", "exe", "ui", "manifest", "output"):
        cli.add_argument("--"+name, type=Path, required=True)
    cli.add_argument("--report", type=Path)
    cli.add_argument("--manifest-sha256", required=True)
    cli.add_argument("--real-single-camera", action="store_true", help="explicit grant for the agreed single camera")
    return cli


if __name__ == "__main__":
    try:
        raise SystemExit(run(parser().parse_args()))
    except (OSError, ValueError) as error:
        print(json.dumps({"status": "NOT_RUN", "reason": "EXECUTOR_ERROR", "error_type": type(error).__name__}))
        raise SystemExit(3)
