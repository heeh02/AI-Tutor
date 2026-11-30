"""Bind C's selected C6 runs or the native microphone diagnostic to the central release receipt."""
import argparse
from collections import Counter
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import uuid

from release_artifacts import check_hash, checked_path, checkout_git, hash_file, read_json, verify_candidate
from release_evidence import CAPTURE_RECEIPT, FILE_LIMIT, capture as capture_log, captured_log, timestamp
from release_preflight import MODEL_DEVICE_SCOPES as SCOPE, model_site_identity
SELECTED = {"c.real_omni_motion": ("motion.omni", "motion.cancel-recover"),
            "c.real_deepseek_fallback": ("motion.no-fallback", "motion.fallback", "motion.cancel-fallback", "motion.deepseek-direct"),
            "c.synthetic_voice": ("voice.asr.zh", "voice.asr.en", "voice.asr-cancel-recover.zh",
                                  "voice.tts.zh", "voice.tts.en", "voice.tts-cancel-recover.en")}
# These stronger assertions need producer-side evidence which the existing owner probes cannot observe.
DEPENDENCIES = {"c.real_omni_motion": ("c.gpu_lease_and_engine_exit_after_cancel",),
                "c.real_deepseek_fallback": ("c.request_bound_upstream_attempt_counts_and_late_result",),
                "c.synthetic_voice": ("c.native_first_frame_and_owned_speech_process_exit",),
                "c.field_microphone": ("c.physical_microphone_transcript_confirmation_receipt",)}
# C3 emits a digest of a fixed reason rather than arbitrary child text. Attribute only specific
# assertions made after the product endpoint responded. Fixture, slot and diagnostic errors stay separate.
PRODUCT_ERRORS = frozenset("""
    motion_response_identity_mismatch motion_response_snapshot_mismatch motion_actual_provider_mismatch
    motion_planning_only_receipt_invalid invalid_named_plan_fields invalid_named_wave_candidate
    motion_fallback_receipt_mismatch unexpected_motion_fallback invalid_motion_cancel_receipt
    motion_cancel_did_not_fence_old_request expected_local_failure_without_fallback unrecognized_local_failure
    named_wave_requested_duration_mismatch motion_registration_still_active_or_unconfirmed
    asr_stale_or_nonfinal_transcript asr_model_receipt_mismatch asr_truncation_or_generation_count
    asr_incomplete_generation asr_empty_or_invalid_text asr_fixture_transcript_or_language_mismatch
    asr_idle_unconfirmed asr_cancel_identity_mismatch asr_cancel_state_invalid
    asr_cancel_did_not_fence_old_final asr_worker_retirement_unconfirmed
    omni_service_restarted_during_probe omni_event_gap_or_busy_after_recovery
    omni_cancel_exit_and_readmission_order_unconfirmed omni_cancel_exit_and_readmission_identity_unconfirmed
    tts_model_catalog_mismatch tts_audio_headers_invalid tts_first_request_did_not_expire
""".split())
HEX = re.compile(r"[0-9a-f]{64}")


class Missing(Exception):
    def __init__(self, detail, reason="ENV_REQUIRED"):
        super().__init__(detail)
        self.reason = reason


def require(ok, detail):
    if not ok:
        raise ValueError(detail)


def pin(value):
    return isinstance(value, str) and HEX.fullmatch(value) is not None


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def uuid_value(value):
    return isinstance(value, str) and str(uuid.UUID(value)) == value


def bounded_json(path, expected=None):
    require(checked_path(path).stat().st_size <= FILE_LIMIT, "oversize evidence JSON")
    return read_json(path, expected)


def model_site(case, site, binding, *, current_slot=True):
    """Read the operator's pinned, private slot config and hash source evidence without publishing its contents."""
    import c_acceptance_batch as c6

    if not site:
        raise Missing("reserved_c6_slot_config_and_inventory_required")
    config_path = Path(site["config"])
    inventory_path = Path(site["inventory"])
    if not config_path.is_file() or not inventory_path.is_file():
        raise Missing("pinned_site_config_or_inventory_file_unavailable")
    require(checked_path(config_path).stat().st_size <= 65536, "oversize C6 environment")
    config, _ = bounded_json(config_path, site["config_sha256"])
    require(config.get("schema") == "c6.environment.v1" and set(config) <= {
            "schema", "motion", "tts", "asr", "slot_window", "playback", "model_witness"}, "invalid C6 environment")
    try:
        window = c6.slot_window(config)
    except c6.ProbeError as exc:
        raise ValueError("invalid C6 slot window") from exc
    current = datetime.now(timezone.utc)
    if not window or (current_slot and not timestamp(window["start_utc"]) <= current < timestamp(window["end_utc"])):
        raise Missing("current_exclusive_c6_slot_window_required")
    inventory, _ = bounded_json(inventory_path, site["inventory_sha256"])
    require(inventory.get("schema") == "f.model-site.v1" and all(
            inventory.get(k) == binding[k] for k in ("source_sha", "candidate_manifest_sha256", "executable_sha256"))
            and inventory.get("slot_label_sha256") == digest(site["slot"].encode()), "site inventory identity mismatch")
    models = ("omni_manifest", "asr_manifest") if case == "c.synthetic_voice" else ("omni_manifest",)
    inventory_pins = {}
    for name in ("driver", "device_topology", *models):
        source = inventory.get(name)
        if not source or not isinstance(source, dict):
            raise Missing("current_site_" + name + "_record_required")
        require(set(source) == {"path", "sha256"} and pin(source["sha256"]), "invalid pinned site inventory item")
        path = inventory_path.parent / source["path"]
        if not path.is_file():
            raise Missing("current_site_" + name + "_file_unavailable")
        require(checked_path(path).stat().st_size <= FILE_LIMIT, "oversize site material")
        check_hash(name, source["sha256"], hash_file(path))
        inventory_pins[name] = source["sha256"]
    # C6 resolves descriptor paths relative to its config file. Freeze the exact private settings in
    # a temporary snapshot and preserve those semantics when invoking the same owner CLI.
    for profile in config.get("motion", {}).values():
        if "descriptor" in profile:
            profile["descriptor"] = str((config_path.parent / profile["descriptor"]).absolute())
    return config, window, inventory_pins


def candidate(args, binding):
    record = verify_candidate(args.root, args.exe, args.ui, args.manifest, expected_manifest_sha256=args.manifest_sha256)
    require(record["git"] == {"sha": binding["source_sha"], "dirty": False} and record["git"] == checkout_git(args.root)
            and record["executable"]["sha256"] == binding["executable_sha256"]
            and args.manifest_sha256 == binding["candidate_manifest_sha256"], "candidate differs from central binding")


def console_files(work):
    directory = work / "owner-console"
    record = captured_log(directory / "stdout-stderr.log")
    return {"owner-console/stdout-stderr.log": record["sha256"],
            "owner-console/" + CAPTURE_RECEIPT: record["capture_receipt_sha256"]}


def invoke(argv, args, report):
    console = args.report.parent / "owner-console"
    console.mkdir(exist_ok=False)
    with capture_log(console / "stdout-stderr.log") as output:
        result = subprocess.run(argv, cwd=args.root, stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT, check=False)
    report["evidence_files"].update(console_files(args.report.parent))
    return result.returncode


def checked_source(row, source, directory):
    """Recheck the original C3 correlation projection against the C6 row and the frozen fixture."""
    import c_motion_probe as motion
    import c_voice_probe as voice

    case = row["case"]
    layer = "product_http" if case.startswith("motion.") else "model_service_http"
    require(source.get("schema") == "c3.probe.v1" and source.get("layer") == layer
            and uuid_value(source.get("run_id")) and pin(source.get("report_sha256"))
            and row.get("source_output_sha256") == source["report_sha256"], "mismatched C3 source report")
    if row["status"] != "PASS":
        return None
    inputs = source["input_digests"]
    if layer == "product_http":
        require(inputs.get("sha256") == digest(motion.INSTRUCTION.encode())
                and source.get("upstream_counts_observed_by_http") is False, "motion input or assertion boundary mismatch")
        if case == "motion.no-fallback":
            require("wire_projection" not in source, "unexpected fallback response projection")
            return None
        provider = "qwen_omni" if case in SELECTED["c.real_omni_motion"] else "deepseek_flash"
        require(source.get("provider") == provider and source.get("plan_delivery") == "planned_only",
                "motion provider or planned-only assertion missing")
        require(bool(source.get("fallback_reason")) == (case in ("motion.fallback", "motion.cancel-fallback")),
                "unobserved or contradictory fallback outcome")
    else:
        language = case.split(".")[-1]
        text, wav_digest, _ = voice.CLIPS[language]
        require(inputs.get("text_sha256") == digest(text.encode()), "voice fixture text digest mismatch")
        provider = voice.ASR_PROVIDER if case.startswith("voice.asr") else voice.OMNI_MODEL
        if case.startswith("voice.asr"):
            require(inputs.get("wav_sha256") == wav_digest and pin(inputs.get("pcm_sha256"))
                    and source.get("final_matches_reference") is True and pin(source.get("final_sha256")),
                    "missing matching ASR fixture and actual transcript digest")
        else:
            require(source.get("format") == "audio/wav" and type(source.get("received_frames")) is int
                    and source["received_frames"] > 0 and pin(source.get("returned_wav_sha256")),
                    "missing nonempty TTS WAV evidence")
    projection = source["wire_projection"]
    name = row["case_run_id"] + ".wire.json"
    require(projection["file"] == name, "wire projection belongs to a different case")
    wire, _ = bounded_json(directory / name, projection["sha256"])
    require(wire.get("schema") == "c3.probe.v1" and wire.get("projection") == "c6.correlation-wire.v1"
            and wire.get("source_report_sha256") == source["report_sha256"] and wire.get("run_id") == source["run_id"]
            and wire.get("area") == case.split(".")[0] and wire.get("case") == case.split(".")[1]
            and wire.get("layer") == layer and wire.get("status") == "PASS"
            and wire.get("model_evidence", {}).get("provider") == provider
            and all(wire["input"].get(k) == v for k, v in inputs.items()), "mismatched C3 wire projection")
    if case.startswith("voice.asr"):
        require(wire["model_evidence"].get("model_version") == voice.ASR_REVISION, "wrong ASR model revision")
    if case.startswith("voice.tts"):
        require(wire["observed"]["waveform"]["sha256"] == source["returned_wav_sha256"], "wrong returned WAV")
    return name


def inspect_batch(case, output, code, binding, site_identity, window, started, finished):
    import c_acceptance_batch as c6

    children = list(output.iterdir())
    require(len(children) == 1 and uuid_value(children[0].name), "missing or ambiguous fresh C6 batch")
    directory = checked_path(children[0], directory=True)
    batch, summary_pin = bounded_json(directory / "summary.json")
    batch_id = directory.name
    require(batch.get("schema") == c6.SCHEMA and batch.get("batch_run_id") == batch_id
            and started <= timestamp(batch["started_utc"]) <= timestamp(batch["finished_utc"]) <= finished,
            "stale or incomplete C6 batch")
    for key in ("candidate_before", "candidate_after"):
        require(batch.get(key) == {"actual_commit": binding["source_sha"], "expected_commit": binding["source_sha"],
                "dirty": False, "status": "MATCH"}, "C6 source identity mismatch")
    for key in ("release_before", "release_after"):
        require(batch.get(key) == {"observed_sha256": binding["executable_sha256"], "expected_sha256": binding["executable_sha256"],
                "status": "MATCH"}, "C6 executable identity mismatch")
    require(batch.get("fixed_candidate_materials") == "MATCHED" and batch.get("live_authorized") is True
            and batch.get("remote_authorized") is (case == "c.real_deepseek_fallback")
            and batch.get("slot_label_sha256") == site_identity["slot_label_sha256"]
            and batch.get("operator_alias_sha256") == site_identity["operator_alias_sha256"]
            and batch.get("slot_window") == window, "C6 scope or reservation mismatch")
    receipts = batch["cases"]
    require([r["case"] for r in receipts] == list(c6.CASES) and batch["counts"] == dict(Counter(r["status"] for r in receipts)),
            "missing, duplicate or inconsistent C6 case rows")
    chosen, ids, source_ids = SELECTED[case], set(), set()
    files = {f"probe/{batch_id}/summary.json": summary_pin}
    checks = []
    cleanup = True
    for row in receipts:
        name, rid, status = row["case"], row["case_run_id"], row["status"]
        require(uuid_value(rid) and rid not in ids, "reused C6 case run ID")
        ids.add(rid)
        if name not in chosen:
            require(status == "NOT_RUN" and row.get("executed") is False and row.get("reason") == "outside_selected_cases",
                    "C6 ran a case outside authorized scope")
            continue
        raw_name = rid + ".json"
        raw, raw_pin = bounded_json(directory / raw_name)
        require(raw == {"batch_run_id": batch_id, **row} and status in {"PASS", "WAIT_ENV", "FAIL"}
                and timestamp(batch["started_utc"]) <= timestamp(row["started_utc"]) <= timestamp(batch["finished_utc"])
                and type(row.get("elapsed_ms")) in (float, int) and row["elapsed_ms"] >= 0,
                "missing, stale or incomplete C6 case receipt")
        files[f"probe/{batch_id}/{raw_name}"] = raw_pin
        executed = row["executed"]
        require(type(executed) is bool and (status != "PASS" or executed), "C6 PASS without execution")
        fact = {"check": name, "status": status, "executed": executed, "case_run_id": rid, "receipt_sha256": raw_pin}
        if executed:
            clean = row.get("runner_cleanup") in {"runner_exited", "owned_job_termination_requested", "owned_group_termination_requested"}
            layer = ("descriptor_pid_executable_matches_release_digest" if name.startswith("motion.")
                     else "model_service_endpoint_supplied_by_slot_owner")
            require(row.get("artifact_binding") == layer, "unexpected C6 artifact binding")
            cleanup = cleanup and clean
            fact.update(artifact_binding=layer, runner_cleanup_confirmed=clean)
        if "source" in row:
            source = row["source"]
            wire = checked_source(row, source, directory)
            require(source["run_id"] not in source_ids and row["exit_code"] == {"PASS": 0, "WAIT_ENV": 2, "FAIL": 1}[status],
                    "reused C3 run or exit mismatch")
            source_ids.add(source["run_id"])
            fact.update(source_run_id=source["run_id"], source_report_sha256=source["report_sha256"],
                        input_digests=source["input_digests"], layer=source["layer"])
            if wire:
                files[f"probe/{batch_id}/{wire}"] = source["wire_projection"]["sha256"]
            if status == "FAIL":
                reasons = {digest(s.encode()): s for s in PRODUCT_ERRORS}
                assertion = reasons.get(source.get("reason_sha256"))
                fact["product_assertion"] = assertion is not None
                if assertion:
                    fact["failed_assertion"] = assertion
        else:
            require(status != "PASS", "C6 PASS lacks an original source report")
        if row.get("reason"):
            # The C-owned batch writes enumerated reason codes. A private path or arbitrary source message cannot pass through.
            require(isinstance(row["reason"], str) and re.fullmatch("[a-z][a-z0-9_]{1,96}", row["reason"]),
                    "invalid C6 diagnostic category")
            fact["reason"] = row["reason"]
            if row["reason"] in {"owned_runner_timeout", "owned_runner_cleanup_unconfirmed", "operator_interrupted"}:
                cleanup = False
        # C6 retains the child/Job cleanup outcome, but omits C3's resource cleanup fields on failure.
        # A returned child process cannot establish retirement of a request on a borrowed service.
        if executed and (status == "FAIL" or row.get("reason") == "http_transport_interrupted"):
            cleanup = False
        checks.append(fact)
    expected_status, expected_code = (("FAIL", 1) if any(c["status"] == "FAIL" for c in checks)
        else ("PARTIAL_WAIT_ENV", 2) if any(c["status"] == "WAIT_ENV" for c in checks) else ("SELECTED_CASES_COMPLETE", 0))
    require((batch["status"], code) == (expected_status, expected_code), "C6 status/exit disagreement")
    require(not (set(p.name for p in directory.iterdir()) - {Path(n).name for n in files}), "untracked C6 evidence")
    require(all(timestamp(window["start_utc"]) <= timestamp(r["started_utc"]) <= timestamp(window["end_utc"])
                for r in receipts if r["case"] in chosen and r.get("executed")), "C6 execution outside its reservation")
    require(not any(r.get("executed") for r in receipts) or timestamp(batch["finished_utc"]) <= timestamp(window["end_utc"]),
            "C6 evidence arrived after the reservation closed")
    return checks, files, cleanup


def inspect_capture(raw, code, pins, binding, started, finished, expected_key_set_sha256=None, *, legacy=False):
    require(raw.get("test_type") == "input_capture_open_reopen_and_stale_discard"
            and raw.get("executable_sha256") == binding["executable_sha256"]
            and raw.get("script_sha256") == pins["scripts/validation/input_capture_reopen_smoke.py"]
            and all(raw.get("helper_sha256", {}).get(name) == pins["scripts/validation/" + name]
                    for name in ("database_compatibility_smoke.py", "input_device_binding_smoke.py"))
            and started <= timestamp(raw["checked_at"]) <= finished, "stale or wrong native microphone evidence")
    require(all(raw.get(k) is False for k in ("raw_audio_saved", "production_database_opened", "asr_or_model_request_requested",
                "record_stop_transcription_requested", "speaker_camera_ptz_requested", "audio_sample_or_signal_inspected"))
            and raw.get("synthetic_fixture_only") is True, "microphone diagnostic exceeded its scope")
    if legacy:
        require(expected_key_set_sha256 is None and raw.get("expected_key_set_sha256") is None,
                "a legacy archive cannot attest an operator-bound physical endpoint")
    else:
        require(pin(expected_key_set_sha256) and raw.get("expected_key_set_sha256") == expected_key_set_sha256,
                "native microphone report differs from the run's physical endpoint pin")
        requests = raw.get("capture_start_requests")
        require(type(requests) is int and 0 <= requests <= 2, "invalid native microphone start count")
        if requests:
            observations = raw.get("enumeration")
            require(isinstance(observations, list) and len(observations) == 2
                    and all(isinstance(row, dict) and row.get("count") == 1
                            and row.get("key_set_sha256") == expected_key_set_sha256 for row in observations),
                    "recorded capture opened a different physical endpoint")
    owner = raw.get("owner", {})
    clean = (owner.get("shutdown_http_accepted") is True and type(owner.get("exit_code")) is int and owner["exit_code"] == 0
             and owner.get("forced_owned_process_stop") is False and raw.get("descriptor_removed") is True
             and raw.get("protected_files_unchanged") is True and not raw.get("cleanup_error_code")
             and not raw.get("protection_error_code") and not raw.get("failure_exact_discard_unconfirmed"))
    outcome = raw.get("outcome")
    if code == 2:
        require(raw.get("passed") is False and outcome in {"no_input_devices", "multiple_input_devices_no_selection",
                "operator_physical_binding_unavailable"}
                and raw.get("capture_start_requests") == 0, "invalid native microphone skip")
        if outcome == "operator_physical_binding_unavailable":
            observations = raw.get("enumeration")
            require(not legacy and isinstance(observations, list) and len(observations) == 2
                    and all(isinstance(row, dict) and pin(row.get("key_set_sha256")) for row in observations)
                    and any(row["key_set_sha256"] != expected_key_set_sha256 for row in observations)
                    and raw.get("captures") == [] and raw.get("successful_open_receipts") == 0,
                    "physical endpoint mismatch must be observed before capture")
        return [{"check": "microphone.open_reopen", "status": "WAIT_ENV", "reason": outcome}], clean
    if code == 1:
        require(raw.get("passed") is False and outcome == "failed", "invalid native microphone failure")
        product = raw.get("error_type") == "SmokeFailure" and raw.get("error_code") in {
            "capture_ticket_invalid", "capture_ended_before_explicit_discard", "discard_receipt_mismatch",
            "old_discard_affected_reopened_capture", "discard_did_not_revoke_exact_audio_token", "discard_idle_status_not_observed"}
        return [{"check": "microphone.open_reopen", "status": "FAIL", "product_assertion": product}], clean
    require(code == 0 and raw.get("passed") is True and outcome == "open_reopen_and_stale_discard_passed"
            and raw.get("successful_open_receipts") == raw.get("capture_start_requests") == 2
            and raw.get("successful_reopen_receipts") == 1 and len(raw["captures"]) == 2, "missing two real capture receipts")
    topology = raw["enumeration"]
    require(len(topology) == 2 and topology[0] == topology[1] and topology[0].get("count") == 1
            and pin(topology[0].get("key_set_sha256")), "missing stable physical input topology")
    durations = []
    for i, capture in enumerate(raw["captures"], 1):
        duration = capture["start_receipt_to_discard_request_ms"]
        require(type(duration) in (int, float) and 300 <= duration < 900_000 and capture.get("index") == i
                and capture.get("status") == "discarded_idle_observed"
                and capture["final_audio_status"].get("state") == "idle" and capture["final_audio_status"].get("recording") is False,
                "missing capture duration or matching discard-to-idle observation")
        durations.append(duration)
    stale = raw["captures"][1]["stale_discard"]
    require(stale.get("http_status") == 400 and stale.get("current_recording_token_and_session_unchanged") is True,
            "missing stale-discard rejection after reopening")
    return [{"check": "microphone.open_reopen", "status": "PASS", "capture_to_discard_ms": durations,
             "input_topology": topology[0], "stale_discard_http_status": 400}], clean


def capture(args, binding, report, expected_key_set_sha256):
    args.output.mkdir(exist_ok=False)
    scratch = Path(tempfile.mkdtemp(prefix="ai-tutor-microphone-"))
    try:
        destination = scratch / "diagnostic"
        started = datetime.now(timezone.utc)
        code = invoke([sys.executable, "-B", str(args.root / "scripts/validation/input_capture_reopen_smoke.py"),
            "--root", str(args.root), "--executable", str(args.exe), "--ui", str(args.ui), "--output",
            str(destination), "--capture-reopen-only", "--expected-key-set-sha256", expected_key_set_sha256], args, report)
        finished = datetime.now(timezone.utc)
        raw_path = destination / "report.json"
        raw, raw_pin = bounded_json(raw_path)
        stored = args.output / "microphone-report.json"
        with stored.open("xb") as out:
            out.write(checked_path(raw_path).read_bytes())
        check_hash("native microphone report", raw_pin, hash_file(stored))
        report["evidence_files"]["probe/microphone-report.json"] = raw_pin
        pins = {"scripts/validation/" + name: hash_file(args.root / "scripts/validation" / name) for name in
                ("input_capture_reopen_smoke.py", "input_device_binding_smoke.py", "database_compatibility_smoke.py")}
        report["observation"]["owner_exit_code"] = code
        facts, clean = inspect_capture(raw, code, pins, binding, started, finished, expected_key_set_sha256)
        report["cleanup"]["confirmed"] = clean
        return facts
    finally:
        if report["cleanup"]["confirmed"]:
            try:
                shutil.rmtree(scratch)
            except OSError:
                report["cleanup"]["confirmed"] = False
                raise
        else:
            report["cleanup"]["private_recovery_directory"] = str(scratch)


def run_c6(args, case, binding, site, config, window, report):
    args.output.mkdir(exist_ok=False)
    with tempfile.TemporaryDirectory(prefix="ai-tutor-private-c6-") as temp:
        frozen = Path(temp) / "config.json"
        frozen.write_text(json.dumps(config, ensure_ascii=True), encoding="ascii")
        cmd = [sys.executable, "-B", str(args.root / "scripts/validation/c_acceptance_batch.py"),
               "--candidate", binding["source_sha"], "--release-binary", str(args.exe),
               "--release-sha256", binding["executable_sha256"], "--output-dir", str(args.output),
               "--config", str(frozen), "--slot", site["slot"], "--operator", site["operator"], "--live"]
        if case == "c.real_deepseek_fallback":
            cmd.append("--allow-remote")
        for selected in SELECTED[case]:
            cmd.extend(("--only", selected))
        started = datetime.now(timezone.utc)
        code = invoke(cmd, args, report)
        finished = datetime.now(timezone.utc)
    report["observation"].update(owner_exit_code=code, slot_window=window)
    facts, files, clean = inspect_batch(case, args.output, code, binding, model_site_identity(site), window, started, finished)
    report["evidence_files"].update(files)
    report["cleanup"].update(confirmed=clean, preexisting_services_borrowed=True, service_shutdown_requested=False)
    return facts


def recheck_receipt(case, work, data, binding, snapshot, started, finished, site_identity, *,
                    microphone_pin=None, legacy_capture=False):
    """Replay the source-file checks from the private archive after the live endpoints have gone away."""
    observation = data.get("observation")
    require(isinstance(observation, dict) and observation.get("case_snapshot_sha256") == binding["case_snapshot_sha256"]
            and observation.get("unobserved_required") == list(DEPENDENCIES[case]), "wrong model/device assertion scope")
    require(data["status"] != "PASS", "owner evidence for required model/device assertions is still unavailable")
    facts = observation.get("checks")
    require(isinstance(facts, list), "missing measured model/device checks")
    if not facts:
        require(data["status"] == "NOT_RUN" and (data["reason"] == "EXECUTOR_ERROR" or
                (data["reason"] in ("ENV_REQUIRED", "NOT_AUTHORIZED") and bool(observation.get("missing")))),
                "model/device outcome has no executed checks or missing prerequisite")
        return
    code = observation["owner_exit_code"]
    if case in SELECTED:
        require(site_identity is not None and observation.get("site") == site_identity, "C6 site material differs from run start")
        original, files, clean = inspect_batch(case, work / "probe", code, binding, site_identity,
                                               observation["slot_window"], started, finished)
    else:
        raw, sha = bounded_json(work / "probe/microphone-report.json")
        original, clean = inspect_capture(raw, code, snapshot["probes"], binding, started, finished,
                                          microphone_pin, legacy=legacy_capture)
        files = {"probe/microphone-report.json": sha}
    files.update(console_files(work))
    require(original == facts and files == data.get("evidence_files"), "model/device observations disagree with original evidence")
    require(not data["cleanup"]["confirmed"] or clean, "model/device cleanup disagrees with original observation")
    product_fail = any(c["status"] == "FAIL" and c.get("product_assertion") for c in facts)
    executor_failure = any(c["status"] == "FAIL" and not c.get("product_assertion") for c in facts)
    expected = ("EXECUTOR_ERROR" if executor_failure else "PRODUCT_ASSERTION" if product_fail
                else "EXECUTOR_ERROR" if not data["cleanup"]["confirmed"]
                else "ENV_REQUIRED" if any(c["status"] == "WAIT_ENV" for c in facts) else "DEP_REQUIRED")
    require(data["reason"] == expected, "model/device result disagrees with executed assertions")


def run(args):
    env = os.environ
    binding = {k: env.get("AI_TUTOR_ACCEPTANCE_" + k.upper()) for k in (
        "case_id", "run_id", "source_sha", "executable_sha256", "candidate_manifest_sha256", "freeze_sha256", "case_snapshot_sha256")}
    case = binding["case_id"]
    require(case in SCOPE and re.fullmatch("[a-f0-9]{32}", binding["run_id"] or "")
            and re.fullmatch("[a-f0-9]{40}", binding["source_sha"] or "")
            and all(pin(binding[k]) for k in ("executable_sha256", "candidate_manifest_sha256", "freeze_sha256", "case_snapshot_sha256")),
            "this adapter requires a frozen central run binding")
    args.root, args.exe, args.ui, args.manifest, args.report, args.output = (
        Path(os.path.abspath(path)) for path in (args.root, args.exe, args.ui, args.manifest, args.report, args.output))
    require(args.output == args.report.parent / "probe" and not args.output.exists() and not args.report.exists()
            and (case not in SELECTED or not args.output.is_relative_to(args.root)),
            "new evidence directory required; C6 writes outside the checkout")
    observation = {"case_snapshot_sha256": binding["case_snapshot_sha256"], "checks": [],
                   "unobserved_required": list(DEPENDENCIES[case])}
    report = {"schema_version": 1, "run_id": binding["run_id"], "case_id": case, "git": {"sha": binding["source_sha"]},
              **{k: binding[k] for k in ("freeze_sha256", "candidate_manifest_sha256", "executable_sha256")},
              "status": "NOT_RUN", "reason": "EXECUTOR_ERROR", "cleanup": {"confirmed": True},
              "observation": observation, "evidence_files": {}}
    code = 3
    try:
        grants = json.loads(env.get("AI_TUTOR_ACCEPTANCE_AUTHORIZATIONS", "[]"))
        require(isinstance(grants, list) and all(isinstance(x, str) for x in grants), "invalid scope binding")
        if not set(SCOPE[case]) <= set(grants):
            raise Missing("central_operator_scope_required", "NOT_AUTHORIZED")
        if sys.platform != "win32":
            raise Missing("windows_x64_device_station_required")
        candidate(args, binding)
        if case in SELECTED:
            site = json.loads(env.get("AI_TUTOR_ACCEPTANCE_MODEL_BATCH", "null"))
            config, window, inventory = model_site(case, site, binding)
            observation.update(site=model_site_identity(site), inventory_source="slot_operator_supplied_files", inventory=inventory)
            report["cleanup"]["confirmed"] = False
            facts = run_c6(args, case, binding, site, config, window, report)
            try:
                require((config, window, inventory) == model_site(case, site, binding, current_slot=False),
                        "C6 site material changed during its run")
            except Missing as exc:
                raise ValueError("C6 site material unavailable after its run") from exc
        else:
            microphone_pin = env.get("AI_TUTOR_ACCEPTANCE_PHYSICAL_MICROPHONE_KEY_SET_SHA256")
            if not microphone_pin:
                raise Missing("operator_physical_microphone_pin_required")
            require(pin(microphone_pin), "invalid physical endpoint pin")
            report["cleanup"]["confirmed"] = False
            facts = capture(args, binding, report, microphone_pin)
        candidate(args, binding)
        observation["checks"] = facts
        if any(c["status"] == "FAIL" and not c.get("product_assertion") for c in facts):
            report["error_code"] = "owner_probe_or_unattributed_assertion_failed"
        elif any(c["status"] == "FAIL" for c in facts):
            report.update(status="FAIL", reason="PRODUCT_ASSERTION")
            code = 1
        else:
            report["reason"] = "ENV_REQUIRED" if any(c["status"] == "WAIT_ENV" for c in facts) else "DEP_REQUIRED"
            code = 2
        if not report["cleanup"]["confirmed"]:
            report["error_code"] = "site_resource_cleanup_unconfirmed"
            if code != 1:
                report.update(status="NOT_RUN", reason="EXECUTOR_ERROR")
                code = 3
            # A known product failure remains FAIL. The central runner additionally records
            # cleanup as an executor error, retains the lock, and returns 3 for the whole run.
    except Missing as exc:
        report["reason"] = exc.reason
        observation["missing"] = str(exc)
        code = 2
    except (OSError, ValueError, TypeError, KeyError, AttributeError, subprocess.SubprocessError) as exc:
        report["error_code"] = "model_or_device_evidence_invalid"
        observation["error_type"] = type(exc).__name__
    with args.report.open("x", encoding="utf-8") as out:
        json.dump(report, out, ensure_ascii=True, allow_nan=False, indent=2)
        out.write("\n")
    return code


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("root", "exe", "ui", "manifest", "output", "report"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--manifest-sha256", required=True)
    try:
        return run(parser.parse_args(argv))
    except (OSError, ValueError, KeyError, TypeError):
        return 3


if __name__ == "__main__":
    raise SystemExit(main())
