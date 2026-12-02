"""Prepare a blank field request or import a redacted, independently recorded observation.

No device, network, model, audio endpoint or OS image is opened by this program.
The local source record is hash-verified. Its evidence digests identify originals
retained by the operator; an import does not attest to observing those originals.
"""
import argparse
from datetime import datetime, timezone, timedelta
import hashlib
import json
import os
from pathlib import Path, PureWindowsPath
import re
import sys

from release_artifacts import check_hash, checked_path, read_json


RULES = {
    "f.windows.clean_system": {
        "scope": "disposable_windows_image", "platforms": ("windows_x64",),
        "methods": ("clean_image_inventory_and_first_launch",),
        "inputs": "clean_image_install_plan",
        "checks": ("clean_snapshot_or_new_image_verified", "prior_program_and_profile_absent",
                   "first_install_succeeded", "installed_files_match_candidate", "first_launch_succeeded"),
        "cleanup": ("owned_processes_stopped", "disposable_image_restored_or_discarded"),
        "evidence": ("clean_image_inventory", "installation_and_launch_record", "installed_file_inventory"),
        "site_details": ("image_id",),
    },
    "f.field_touch": {
        "scope": "physical_touch", "platforms": ("windows_x64", "windows_arm64", "android", "ios", "ipados", "linux", "macos"),
        "methods": ("direct_physical_touch",), "inputs": "agreed_tap_sequence",
        "checks": ("physical_touch_events_observed", "agreed_taps_completed", "expected_controls_reached",
                   "focus_and_visible_response_matched"),
        "cleanup": ("owned_session_closed", "test_state_restored"),
        "evidence": ("touch_session_observation", "redacted_control_outcomes"), "site_details": ("touch_device_id",),
    },
    "c.field_listening": {
        "scope": "speaker_listening", "platforms": ("windows_x64",),
        "methods": ("independent_in_person_listening",), "inputs": "fixed_synthetic_audio_sample",
        "checks": ("fixed_synthetic_sample_used", "independent_listener_at_recorded_position",
                   "reference_audible", "utterance_intelligible", "interruption_confirmed_by_ear"),
        "cleanup": ("playback_stopped", "audio_route_and_volume_restored"),
        "evidence": ("synthetic_sample_record", "independent_listening_observation"),
        "site_details": ("speaker_id", "listening_position_id"),
    },
    "f.field_ptz": {
        "scope": "physical_ptz_motion", "platforms": ("windows_x64",),
        "methods": ("direct_visual_observation", "independent_video_observation"), "inputs": "bounded_calibrated_motion_plan",
        "checks": ("device_and_calibration_matched_plan", "approved_motion_bounds_observed",
                   "requested_direction_physically_observed", "physical_stop_observed", "baseline_restored_observed"),
        "cleanup": ("actuation_stopped", "owned_controller_closed", "device_handed_back"),
        "evidence": ("calibration_and_bounded_plan", "independent_motion_stop_and_restore_observation"),
        "site_details": ("ptz_device_id", "calibration_id"),
    },
}
NATIVE_FILES = ("ai-tutor.exe", "ptz-read-probe.exe", "ptz-calibrate-probe.exe", "tutorctl.exe")
SITE_RESOURCES = {"f.windows.clean_system": ("clean_vm",), "f.field_touch": ("touch_device",),
                  "c.field_listening": ("audio_output",), "f.field_ptz": ("camera", "ptz")}
CANDIDATE_KEYS = ("source_sha", "executable_sha256", "candidate_manifest_sha256", "ui_manifest_sha256")
SHA = re.compile(r"[0-9a-f]{64}")
ALIAS = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{1,79}")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def keys(data, allowed, name):
    require(isinstance(data, dict) and set(data) == set(allowed), f"unexpected, duplicate or missing {name} fields")


def is_hash(value):
    return isinstance(value, str) and bool(SHA.fullmatch(value))


def alias(value, name):
    require(isinstance(value, str) and ALIAS.fullmatch(value), f"redacted alias required: {name}")
    return value


def observed_time(value):
    require(isinstance(value, str) and "T" in value, "an ISO timestamp and UTC offset are required")
    try:
        when = datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError as exc:
        raise ValueError("invalid field observation time") from exc
    require(when.tzinfo is not None and when <= datetime.now(timezone.utc) + timedelta(minutes=5),
            "field observation time lacks a UTC offset or is in the future")


def local_path(value):
    # UNC and Windows device namespaces can open a remote share or a device.
    name = os.fspath(value)
    require(isinstance(name, str) and not name.startswith(("//", "\\\\")) and "://" not in name
            and "\x00" not in name, "a local observation file path is required")
    return Path(name)


def load_spec(path, known_cases):
    spec, sha = read_json(local_path(path))
    keys(spec, ("schema_version", "observations"), "observation spec")
    require(type(spec["schema_version"]) is int and spec["schema_version"] == 1
            and isinstance(spec["observations"], dict) and spec["observations"], "expected a non-empty observation spec v1")
    for cid, entry in spec["observations"].items():
        require(cid in RULES and cid in known_cases, f"unknown field case ID: {cid}")
        keys(entry, ("path", "sha256"), "observation locator")
        require(is_hash(entry["sha256"]) and isinstance(entry["path"], str)
                and (local_path(entry["path"]).is_absolute() or PureWindowsPath(entry["path"]).is_absolute()),
                f"{cid}: absolute receipt path and SHA-256 required")
    return spec["observations"], sha


def frozen_spec(path, known_cases):
    if not path:
        return None
    entries, spec_sha = load_spec(path, known_cases)
    pins = {cid: item["sha256"] for cid, item in entries.items()}
    return {"spec_sha256": spec_sha, "receipt_sha256": pins}


def locator(freeze, cid):
    spec = freeze.get("observations")
    if not spec or cid not in spec["receipt_sha256"]:
        return None
    entries, sha = load_spec(freeze["paths"]["observations"], freeze["case_order"])
    check_hash("observation spec", spec["spec_sha256"], sha)
    entry = entries[cid]
    check_hash("observation pin", spec["receipt_sha256"][cid], entry["sha256"])
    return entry


def candidate_identity(binding):
    result = {key: binding.get(key) for key in CANDIDATE_KEYS}
    require(isinstance(result["source_sha"], str) and re.fullmatch("[0-9a-f]{40}", result["source_sha"])
            and all(is_hash(result[k]) for k in CANDIDATE_KEYS[1:]), "invalid candidate identity")
    return result


def blank_checks(names):
    return {name: {"expected": True, "observed": None} for name in names}


def template(case, snapshot_sha, candidate, input_sha):
    rules = RULES[case]
    require(is_hash(snapshot_sha) and is_hash(input_sha), "case and fixed input digests must be SHA-256")
    request = {"case_id": case, "case_snapshot_sha256": snapshot_sha, "candidate": candidate_identity(candidate),
               "authorization_scope": rules["scope"], "fixed_input": {"kind": rules["inputs"], "sha256": input_sha}}
    data = {"schema_version": 1, "kind": "operator_field_observation", "request": request,
            "request_sha256": hashlib.sha256(json.dumps(request, sort_keys=True, separators=(",", ":")).encode()).hexdigest(),
            "source_run_id": None, "observed_at": None, "operator_id": None, "authorization_record_sha256": None,
            "site": {"host_id": None, "platform": None, "method": None,
                     **{k: None for k in rules["site_details"]}},
            "checks": blank_checks(rules["checks"]), "evidence_sha256": {k: None for k in rules["evidence"]},
            "cleanup": {"checks": blank_checks(rules["cleanup"]), "evidence_sha256": None}}
    if case == "f.windows.clean_system":
        data["installed_sha256"] = {name: None for name in (*NATIVE_FILES, "ui_manifest")}
    if case == "f.field_touch":
        data["viewport_css_px"] = {"width": None, "height": None}
    return data


def check_values(observed, expected):
    keys(observed, expected, "checks")
    for key, row in observed.items():
        keys(row, ("expected", "observed"), "field check")
        require(row["expected"] is True and type(row["observed"]) is bool,
                f"{key}: a real boolean observation is required")
    return [key for key, row in observed.items() if not row["observed"]]


def evaluate(data, cid, candidate, snapshot_sha, build_path=None, build_pin=None, allow_missing_build=False):
    rules = RULES[cid]
    request = data.get("request")
    require(isinstance(request, dict) and isinstance(request.get("fixed_input"), dict), "missing field request")
    blank = template(cid, snapshot_sha, candidate, request["fixed_input"].get("sha256"))
    keys(data, blank, "field observation")
    require(type(data["schema_version"]) is int and data["schema_version"] == 1
            and data["kind"] == blank["kind"] and data["request"] == blank["request"]
            and data["request_sha256"] == blank["request_sha256"], "wrong candidate, case, fixed input or request identity")
    source_run = alias(data["source_run_id"], "source_run_id")
    operator = alias(data["operator_id"], "operator_id")
    observed_time(data["observed_at"])
    require(is_hash(data["authorization_record_sha256"]), "missing field authorization record digest")
    site = data["site"]
    keys(site, blank["site"], "site")
    alias(site["host_id"], "host_id")
    for name in rules["site_details"]:
        alias(site[name], name)
    require(site["platform"] in rules["platforms"] and site["method"] in rules["methods"],
            "field platform or independent observation method does not satisfy the case")
    keys(data["evidence_sha256"], rules["evidence"], "original evidence")
    require(all(is_hash(v) for v in data["evidence_sha256"].values()), "missing original evidence digest")
    failed = check_values(data["checks"], rules["checks"])
    keys(data["cleanup"], ("checks", "evidence_sha256"), "cleanup")
    cleanup_failed = check_values(data["cleanup"]["checks"], rules["cleanup"])
    require(is_hash(data["cleanup"]["evidence_sha256"]), "missing field cleanup evidence digest")
    if cid == "f.field_touch":
        viewport = data["viewport_css_px"]
        keys(viewport, ("width", "height"), "touch viewport")
        require(all(type(n) is int and 1 <= n <= 32768 for n in viewport.values()), "invalid physical touch viewport")
    installed = None
    if cid == "f.windows.clean_system":
        actual = data["installed_sha256"]
        keys(actual, (*NATIVE_FILES, "ui_manifest"), "installed file hashes")
        require(all(is_hash(v) or v == "ABSENT" for v in actual.values()), "record each installed file SHA-256 or ABSENT")
        if build_path or not allow_missing_build:
            require(build_path and is_hash(build_pin), "a frozen native build report is required")
            build, _ = read_json(local_path(build_path), build_pin)
            require(build.get("candidate_manifest_sha256") == candidate["candidate_manifest_sha256"]
                    and build.get("git") == {"sha": candidate["source_sha"], "dirty": False}, "native report candidate mismatch")
            source = build.get("native_files", {})
            require(isinstance(source, dict) and all(is_hash(source.get(n)) for n in NATIVE_FILES)
                    and source["ai-tutor.exe"] == candidate["executable_sha256"], "missing or wrong candidate native file digests")
            expected = {**{n: source[n] for n in NATIVE_FILES}, "ui_manifest": candidate["ui_manifest_sha256"]}
            require(data["checks"]["installed_files_match_candidate"]["observed"] is (actual == expected),
                    "reported installed-file result disagrees with observed digests")
            installed = {"expected": expected, "observed": actual}
    outcome = {"source": "operator_observation", "source_run_id": source_run, "observed_at": data["observed_at"],
               "operator_id": operator, "site": site, "fixed_input": request["fixed_input"],
               "request_sha256": data["request_sha256"], "authorization_record_sha256": data["authorization_record_sha256"],
               "failed_checks": failed, "failed_field_cleanup_checks": cleanup_failed,
               "site_cleanup_confirmed": not cleanup_failed, "original_evidence_sha256": data["evidence_sha256"],
               "field_cleanup_evidence_sha256": data["cleanup"]["evidence_sha256"],
               "original_evidence_verification": "digests_recorded_by_observer"}
    if installed:
        outcome["installed_sha256"] = installed
    if cid == "f.field_touch":
        outcome["viewport_css_px"] = data["viewport_css_px"]
    return not failed and not cleanup_failed, outcome


def read_observation(path, expected_sha):
    path = checked_path(local_path(path))
    require(path.stat().st_size <= 1024 * 1024, "field receipt exceeds 1 MiB")
    return read_json(path, expected_sha)


def validate_present_records(freeze):
    from release_acceptance import digest
    entries, sha = load_spec(freeze["paths"]["observations"], freeze["case_order"])
    spec = freeze["observations"]
    check_hash("observation spec", spec["spec_sha256"], sha)
    for cid, entry in entries.items():
        check_hash(cid, spec["receipt_sha256"][cid], entry["sha256"])
        path = Path(entry["path"])
        if path.exists() or path.is_symlink():
            data, _ = read_observation(path, entry["sha256"])
            evaluate(data, cid, freeze, digest(freeze["cases"][cid]), freeze["paths"].get("build_report"),
                     freeze["native_provenance"].get("sha256"), allow_missing_build=True)


def import_receipt(args):
    from release_acceptance import new_file
    report_path = local_path(args.report)
    env = os.environ
    ids = {key: env.get("AI_TUTOR_ACCEPTANCE_" + key.upper()) for key in
           ("run_id", "case_id", "source_sha", "executable_sha256", "candidate_manifest_sha256",
            "freeze_sha256", "ui_manifest_sha256")}
    # Local importer cleanup is separate from the original site restoration.
    report = {"schema_version": 1, "source": "operator_observation", "run_id": ids["run_id"], "case_id": ids["case_id"],
              "freeze_sha256": ids["freeze_sha256"], "candidate_manifest_sha256": ids["candidate_manifest_sha256"],
              "executable_sha256": ids["executable_sha256"], "git": {"sha": ids["source_sha"]},
              "cleanup": {"confirmed": True, "local_devices_opened": False}, "observation": None}
    try:
        cid = ids["case_id"]
        require(cid in RULES and ids["run_id"] and is_hash(ids["freeze_sha256"]) and is_hash(args.observation_sha256)
                and args.observation_sha256 == env.get("AI_TUTOR_ACCEPTANCE_OBSERVATION_SHA256")
                and args.case_snapshot_sha256 == env.get("AI_TUTOR_ACCEPTANCE_CASE_SNAPSHOT_SHA256"),
                "missing or invalid central acceptance binding")
        path = local_path(args.observation)
        if not path.exists() and not path.is_symlink():
            report.update(status="NOT_RUN", reason="ENV_REQUIRED", error_code="external_field_receipt_missing")
            code = 2
        else:
            data, sha = read_observation(path, args.observation_sha256)
            ok, observation = evaluate(data, cid, candidate_identity(ids), args.case_snapshot_sha256,
                                       args.build_report, args.build_report_sha256)
            require(observation["source_run_id"] != ids["run_id"], "physical observation and import run IDs must be independent")
            observation["source_receipt_sha256"] = sha
            raw = checked_path(path).read_bytes()
            check_hash("archived field source", sha, hashlib.sha256(raw).hexdigest())
            new_file(report_path.parent / "field-source.json", raw)
            report.update(status="PASS" if ok else "FAIL", reason=None if ok else "PRODUCT_ASSERTION",
                          observation=observation, evidence_files={"field-source.json": sha})
            code = 0 if ok else 1
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as exc:
        report.update(status="FAIL", reason="EXECUTOR_ERROR", error_code=str(exc))
        code = 3
    new_file(report_path, report)
    return code


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(required=True, dest="command")
    form = subs.add_parser("template", help="generate an unfilled operator request")
    form.add_argument("--freeze", type=Path, required=True)
    form.add_argument("--freeze-sha256")
    form.add_argument("--case", choices=sorted(RULES), required=True)
    form.add_argument("--input-sha256", required=True, help="already fixed plan, tap sequence or synthetic audio SHA-256")
    form.add_argument("--output", type=Path, required=True)
    subs.add_parser("describe", help="print the accepted platforms, methods and checks for all four cases")
    load = subs.add_parser("import", help="validate an externally pinned observation in a central case")
    load.add_argument("--observation", type=Path, required=True)
    load.add_argument("--observation-sha256", required=True)
    load.add_argument("--case-snapshot-sha256", required=True)
    load.add_argument("--build-report", type=Path)
    load.add_argument("--build-report-sha256")
    load.add_argument("--report", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        if args.command == "import":
            return import_receipt(args)
        if args.command == "describe":
            print(json.dumps(RULES, indent=2, ensure_ascii=True))
            return 0
        from release_acceptance import digest, load_freeze, new_file
        freeze, _ = load_freeze(args.freeze, args.freeze_sha256)
        require(args.case in freeze["cases"], "field case is absent from the freeze")
        record = template(args.case, digest(freeze["cases"][args.case]), freeze, args.input_sha256)
        new_file(args.output, record)
        print(json.dumps({"output": str(args.output), "request_sha256": record["request_sha256"],
                          "status": "TEMPLATE_NOT_OBSERVED", "observation_spec_example": {"schema_version": 1,
                          "observations": {args.case: {"path": str(args.output.absolute()), "sha256": None}}}}))
        return 0
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as exc:
        print(json.dumps({"error": str(exc), "exit_code": 3}))
        return 3


if __name__ == "__main__":
    raise SystemExit(main())
