"""Bounded private command logs and an allowlisted public release evidence index."""
from contextlib import contextmanager
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import threading

from release_artifacts import checked_path, read_json
from release_preflight import MODEL_DEVICE_SCOPES

LOG_LIMIT = 1024 * 1024
FILE_LIMIT = 16 * 1024 * 1024
PUBLIC_LIMIT = 1024 * 1024
CAPTURE_RECEIPT = "probe-log-capture.json"
REASONS = {"PRODUCT_ASSERTION", "ENV_REQUIRED", "DEP_REQUIRED", "NOT_AUTHORIZED", "NOT_SELECTED",
           "CANCELLED", "CLEANUP_UNCONFIRMED", "EXECUTOR_ERROR"}

# Fixed codes emitted by release_browser_smoke.py and its read_owned_descriptor helper.
# Parameters on the second set of codes are private asset names or exception types.
WEBGL_FAILURE_CODES = {
    'PRODUCT_ASSERTION': frozenset('''
        alternating_footsteps_or_contact_shadow_missing background_frames_or_route_advanced browser_assertion_failed
        companion_component_error hidden_motion_caught_up_on_frame hidden_motion_caught_up_on_show motion_did_not_resume
        narrow_canvas_or_layout_clipped narrow_webgl_unavailable owned_server_descriptor_timeout
        navigation_playback_stop_failed navigation_playback_stop_receipt_missing
        owned_server_exited_before_ready owned_server_unreachable pinned_whale_textures_not_displayed
        reduced_motion_did_not_pause reduced_motion_route_advanced remounted_whale_not_ready
        rendered_footsteps_visually_identical required_browser_assets_not_loaded restore_frame_not_observed
        robot_not_visible robot_switch_back_failed same_mount_after_navigation synthetic_session_unavailable
        unauthenticated_state uncaught_browser_exception unexpected_network_operation unexpected_websocket
        workbench_dom_or_render_timeout workbench_webgl_not_rendered
        natural_whale_media_response_missing trusted_visibility_event_missing'''.split()),
    'EXECUTOR_ERROR': frozenset('''
        candidate_or_evidence_integrity chromium_launch_failed http_evidence_from_another_run http_evidence_incomplete
        http_evidence_mismatch incomplete_network_receipts incomplete_scenario_receipts missing_screenshot_receipts
        normal_server_shutdown_not_confirmed output_inside_candidate owned_cleanup_unconfirmed owned_server_descriptor_mismatch
        navigation_playback_stop_receipt_unavailable
        probe_incomplete screenshot_digest_mismatch unsafe_report_path
        media_request_limit duplicate_media_request browser_page_crashed browser_disconnected'''.split()),
    'ENV_REQUIRED': frozenset('''
        python_playwright_unavailable chromium_executable_unavailable chromium_could_not_launch_on_this_host
        webgl2_context_unavailable_on_blank_page browser_did_not_hide_background_tab
        native_window_requires_headed_desktop native_window_visibility_unavailable requested_webgl_backend_unavailable'''.split()),
}
WEBGL_PARAMETER_CODES = {
    'PRODUCT_ASSERTION': {'browser_asset_http_status'},
    'EXECUTOR_ERROR': {'browser_asset_identity', 'browser_response_missing', 'cannot_read_browser_response',
                       'http_evidence_invalid_response', 'invalid_network_receipt', 'probe_exception', 'unexpected_browser_asset'},
}
WEBGL_FAILURE_STAGES = frozenset("""
    candidate_verification prior_http_evidence browser_launch blank_webgl2 fixture_staging
    server_start server_descriptor server_authentication synthetic_session browser_context
    home_navigation home_robot_visible desktop_pose_api desktop_webgl_ready gait_sampling
    gait_support_capture desktop_walking_capture reduced_motion_pause reduced_motion_stability
    hidden_tab_observation hidden_motion_stability foreground_restore restored_walking restored_frame
    whale_switch whale_textures whale_capture old_mount_handle activities_navigation old_mount_disposal
    remount_home_navigation remount_robot_visible remount_textures robot_switch_back robot_switch_recovery
    narrow_viewport narrow_robot_visible narrow_layout narrow_capture component_errors
    distributed_execution_bridge distributed_c1_transport distributed_xr_scene network_receipts scenario_receipts
    candidate_reverification owned_cleanup window_preflight home_media_responses remount_media_responses
""".split())


def webgl_stage(value):
    return isinstance(value, str) and len(value) <= 64 and value in WEBGL_FAILURE_STAGES


def public_webgl_failure(row, status):
    reason = row['reason']
    if not row['probe_started'] or (status, reason) not in (('FAIL','PRODUCT_ASSERTION'), ('NOT_RUN','EXECUTOR_ERROR'),
                                                           ('NOT_RUN','ENV_REQUIRED')):
        return {}
    observed = row.get('observed')
    stage = observed.get('browser_failure_stage') if isinstance(observed, dict) else None
    result = {'browser_failure_stage':stage} if webgl_stage(stage) else {}
    field = 'error_code' if reason=='EXECUTOR_ERROR' else 'detail'
    value = observed.get(field) if isinstance(observed, dict) else None
    if isinstance(value, str):
        if len(value)<=64 and value in WEBGL_FAILURE_CODES[reason]:
            return {**result, 'browser_error_code':value}
        # Only inspect the fixed-size code prefix. Never copy, hash or publish the private suffix.
        prefix, colon, _ = value[:64].partition(':')
        if colon and len(value)>len(prefix)+1 and prefix in WEBGL_PARAMETER_CODES.get(reason, ()):
            return {**result, 'browser_error_code':prefix}
    return {**result, 'browser_error_unclassified':True}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def timestamp(value):
    require(isinstance(value, str), "missing evidence timestamp")
    result = datetime.fromisoformat(value.replace("Z", "+00:00"))
    require(result.utcoffset() is not None, "evidence timestamp lacks timezone")
    return result.astimezone(timezone.utc)


def file_record(path):
    path = Path(path)
    checked_path(path.parent, directory=True)
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT,
            "evidence is not a regular file")
    require(info.st_size <= FILE_LIMIT, "evidence exceeds the per-file byte limit")
    sha = hashlib.sha256()
    size = 0
    with path.open("rb") as source:
        for block in iter(lambda: source.read(65536), b""):
            size += len(block)
            require(size <= FILE_LIMIT, "evidence grew beyond the per-file byte limit")
            sha.update(block)
        final = os.fstat(source.fileno())
    require(size == info.st_size == final.st_size and info.st_mtime_ns == final.st_mtime_ns
            and os.path.samestat(info, final) and os.path.samestat(final, path.lstat()),
            "evidence changed while reading")
    return {"file": path.name, "bytes": size, "sha256": sha.hexdigest()}


@contextmanager
def capture(log):
    """Drain stdout+stderr to EOF, hashing every byte while retaining a bounded head and tail."""
    read_fd, write_fd = os.pipe()
    receipt = {}
    errors = []

    def drain():
        try:
            total = head_size = 0
            tail = bytearray()
            head_limit, tail_limit = LOG_LIMIT // 2, LOG_LIMIT - LOG_LIMIT // 2
            raw, stored = hashlib.sha256(), hashlib.sha256()
            with os.fdopen(read_fd, "rb", buffering=0) as source, log.open("xb") as out:
                for chunk in iter(lambda: source.read(65536), b""):
                    total += len(chunk)
                    raw.update(chunk)
                    part = chunk[:max(head_limit - head_size, 0)]
                    if part:
                        out.write(part)
                        stored.update(part)
                        head_size += len(part)
                    tail.extend(chunk[len(part):])
                    if len(tail) > tail_limit:
                        del tail[:-tail_limit]
                out.write(tail)
                stored.update(tail)
            receipt.update(schema_version=1, kind="full" if total <= LOG_LIMIT else "head_tail",
                           limit_bytes=LOG_LIMIT, source_bytes=total, source_sha256=raw.hexdigest(),
                           stored_bytes=head_size + len(tail), stored_sha256=stored.hexdigest())
        except (OSError, ValueError) as exc:
            errors.append(exc)

    thread = threading.Thread(target=drain, name="release-log-reader", daemon=True)
    with os.fdopen(write_fd, "wb", buffering=0) as writer:
        thread.start()
        try:
            yield writer
        finally:
            writer.close()
            thread.join(timeout=5)
            require(not thread.is_alive() and not errors and receipt, "incomplete bounded log capture")
            with (log.parent / CAPTURE_RECEIPT).open("x", encoding="ascii") as output:
                json.dump(receipt, output, sort_keys=True)


def captured_log(path):
    record = file_record(path)
    cap, receipt_pin = read_json(path.parent / CAPTURE_RECEIPT)
    total = cap.get("source_bytes")
    require(cap.get("schema_version") == 1 and cap.get("limit_bytes") == LOG_LIMIT
            and type(total) is int and total >= 0 and type(cap.get("stored_bytes")) is int
            and cap["stored_bytes"] == record["bytes"] == min(total, LOG_LIMIT)
            and cap.get("stored_sha256") == record["sha256"]
            and isinstance(cap.get("source_sha256"), str) and re.fullmatch("[0-9a-f]{64}", cap["source_sha256"])
            and cap.get("kind") == ("head_tail" if total > LOG_LIMIT else "full")
            and (total > LOG_LIMIT or cap["source_sha256"] == record["sha256"]),
            "probe log digest, byte count or capture receipt disagrees")
    return {**record, "capture_receipt_sha256": receipt_pin, **cap}


def public_index(directory, freeze, summary):
    """The published derivative contains identities, counts and fixed outcomes only."""
    require(not summary["integrity_errors"], "cannot export missing or corrupt evidence")
    records = []
    for item in summary["cases"]:
        case = item["case_id"]
        row, _ = read_json(directory / "cases" / case / "result.json", item["receipt_sha256"])
        reason = row["reason"]
        require(reason is None or reason in REASONS, "unrecognized public result category")
        entry = {"case_id": case, "status": item["status"], "reason": reason, "required": item["required"],
                 "probe_started": row["probe_started"], "executed": row["executed"],
                 "receipt_sha256": item["receipt_sha256"], "case_snapshot_sha256": row["binding"]["case_snapshot_sha256"],
                 "cleanup_confirmed": row["cleanup"]["confirmed"],
                 "evidence_sha256": sorted(row["evidence"].values())}
        if "argv" in row:
            # Hash the local command including substitutions. Paths, arguments and free text stay private.
            entry["command_sha256"] = hashlib.sha256(json.dumps(row["argv"], ensure_ascii=True,
                                                       separators=(",", ":")).encode()).hexdigest()
            entry["launch_program_sha256"] = row["launch_program"]["sha256"]
        if row.get("started_at"):
            entry["started_at"] = timestamp(row["started_at"]).isoformat()
        if row.get("ended_at"):
            entry["ended_at"] = timestamp(row["ended_at"]).isoformat()
        if type(row.get("exit_code")) is int:
            entry["exit_code"] = row["exit_code"]
        if "log" in row:
            entry["log"] = {k: row["log"][k] for k in ("bytes", "sha256", "source_bytes", "source_sha256",
                            "capture_receipt_sha256", "kind") if k in row["log"]}
        definition = freeze["cases"][case]["definition"]
        if case=='f.release.webgl' and definition.get('result_format')=='browser_v1':
            entry.update(public_webgl_failure(row, item['status']))
        observed = row.get('observed', {})
        named = observed.get('named_assertions_rechecked') if isinstance(observed, dict) else None
        if (any(arg in ('scripts/validation/release_contract_checks.py', '{root}/scripts/validation/release_contract_checks.py')
                for arg in definition.get('argv', ())) and type(named) is int and 0 < named <= 10000):
            pin = observed.get('named_test_log_sha256')
            if isinstance(pin, str) and re.fullmatch('[0-9a-f]{64}', pin):
                entry.update(named_assertions_rechecked=named, named_test_log_sha256=pin)
                if case == 'ab.m1.wave_stay' and (item['status'], reason) == ('FAIL', 'PRODUCT_ASSERTION'):
                    from release_wave_diagnostics import public_wave_failure
                    detail = observed.get('detail')
                    projected = public_wave_failure(detail.get('wave_failure')) if isinstance(detail, dict) else None
                    if projected:
                        entry['wave_failure'] = projected
        layer = observed.get('simulation_layer_rechecked') if isinstance(observed, dict) else None
        if (layer in ('headless', 'core', 'webgl') and case == 'sim.'+layer
                and 'scripts/validation/release_simulation.py' in definition.get('argv', ())):
            detail = observed.get('detail')
            entry.update(simulation_layer_rechecked=layer,
                         candidate_process_verified=isinstance(detail, dict) and detail.get('candidate_executed') is True)
            if layer == 'webgl' and observed.get('scene_failure_rechecked') is not None:
                from release_scene_probe import public_scene_failure
                failure = public_scene_failure(observed['scene_failure_rechecked'])
                if failure and failure['category'] == reason:
                    entry['scene_failure'] = failure
        if case in MODEL_DEVICE_SCOPES:
            from release_model_batch import DEPENDENCIES, SELECTED
            detail = row["observed"].get("detail")
            checks = detail.get("checks", []) if isinstance(detail, dict) else []
            allowed = SELECTED.get(case, ("microphone.open_reopen",))
            entry["measured_checks"] = [{"check": c["check"], "status": c["status"]} for c in checks
                                        if c.get("check") in allowed and c.get("status") in {"PASS", "FAIL", "WAIT_ENV"}]
            entry["pending_owner_evidence"] = list(DEPENDENCIES[case])
        records.append(entry)
    return {"schema_version": 1, "kind": "public_release_evidence_index", "derivative": "allowlisted_metadata_only",
            **{k: summary[k] for k in ("run_id", "run_sha256", "freeze_sha256", "source_sha",
               "candidate_manifest_sha256", "executable_sha256", "outcome", "exit_code", "counts")},
            "catalog_sha256": freeze["catalog_sha256"], "ui_manifest_sha256": freeze["ui_manifest_sha256"],
            "wasm_sha256": freeze["wasm_sha256"], "runner_error_count": len(summary["runner_errors"]),
            "cases": records}
