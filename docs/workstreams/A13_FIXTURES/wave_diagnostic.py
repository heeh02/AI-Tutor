"""Project a B product-complete failure report. Exit 0 for a matched report, 2 for unavailable bindings."""
import argparse
from collections import Counter
import hashlib
import json
import math
from pathlib import Path
import re
import stat
import sys

LIMIT = 2 * 1024 * 1024
PATHS = {"/api/companion/" + path: name for name, path in (
    ("plan", "motion/plan"), ("claim", "motion/claim"), ("receipt", "motion/receipt"), ("register", "renderer/register"))}
PHASES = set("idle planning planned_only claiming authorized started completed interrupted cancelling expired_unconfirmed revoked_unconfirmed unconfirmed".split())
READINESS = {"ready", "warming", "unavailable", "loading"}
REASONS = set("""explicit_cancel preempted profile_changed privacy stop voice hidden offscreen reduced_motion character_changed
context_lost unmounted renderer_error rig_unavailable frame_gap cancelled disposed identity_changed binding_changed planning_timeout
transport_error invalid_candidate invalid_authorization renderer_rejected profile pose_start_expired pose_guard_invalidated loading
zero_area element_hidden visibility_pending unsupported_rig local_greet gpu_pending stabilizing slow_renderer invalid_clock
clock_regression preempted_voice""".split())


def object_fields(value):
    return value if isinstance(value, dict) else {}


def enum(value, known):
    return value if isinstance(value, str) and value in known else None


def unique_object(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ValueError("duplicate_key")
        obj[key] = value
    return obj


def private_report(directory):
    """Pick exactly one B product-complete run from a dedicated per-case directory."""
    if directory.is_symlink() or not directory.is_dir():
        return None, "report_directory_unavailable"
    matches = []
    for index, run in enumerate(directory.iterdir()):
        if index >= 256:
            return None, "report_directory_too_large"
        if run.name.startswith("product-complete-"):
            matches.append(run)
            if len(matches) > 1:
                return None, "multiple_product_reports"
    if not matches:
        return None, "product_report_missing"
    if matches[0].is_symlink() or not matches[0].is_dir():
        return None, "product_report_unavailable"
    return matches[0] / "report.json", None


def project(directory, candidate, ui_manifest, parent_exe, report_pin=None):
    """Check independent pins and return only public counters and fixed-vocabulary facts."""
    result = {"candidate":None, "ui_manifest_sha256":None, "parent_executable_sha256":None, "report_sha256":None,
              "post_request_counts":None, "post_http_status_counts":None, "phase":None, "renderer_readiness":None,
              "local_receipts":None, "missing":[]}
    missing = result["missing"]
    if any(not isinstance(v, str) or not re.fullmatch(r"[a-f0-9]{%d}" % n, v)
           for v, n in ((candidate, 40), (ui_manifest, 64), (parent_exe, 64))
           ) or (report_pin is not None and (not isinstance(report_pin, str) or not re.fullmatch("[a-f0-9]{64}", report_pin))):
        missing.append("invalid_expected_pins")
        return result
    try:
        file, issue = private_report(Path(directory))
        if issue:
            missing.append(issue)
            return result
        info = file.lstat()
        if not stat.S_ISREG(info.st_mode) or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
            missing.append("report_not_regular")
            return result
        if info.st_size > LIMIT:
            missing.append("report_too_large")
            return result
        with file.open("rb") as source:
            raw = source.read(LIMIT + 1)
        if len(raw) > LIMIT:
            missing.append("report_too_large")
            return result
        digest = hashlib.sha256(raw).hexdigest()
        result["report_sha256"] = digest
        if report_pin is not None and report_pin != digest:
            missing.append("report_digest_mismatch")
            return result
        row = json.loads(raw, object_pairs_hook=unique_object)
    except FileNotFoundError:
        missing.append("product_report_missing")
        return result
    except (OSError, ValueError, RecursionError):
        missing.append("report_unreadable")
        return result
    if not isinstance(row, dict) or row.get("scenario") != "complete" or row.get("status") != "FAIL":
        missing.append("not_product_complete_failure")
        return result
    assets = object_fields(row.get("assets"))
    git = object_fields(assets.get("git"))
    if assets.get("mode") != "pinned_dist" or git.get("dirty") is not False or git.get("sha") != candidate:
        missing.append("candidate_unverified")
    else:
        result["candidate"] = candidate
    if assets.get("manifest_sha256") != ui_manifest:
        missing.append("ui_manifest_unverified")
    else:
        result["ui_manifest_sha256"] = ui_manifest
    host = object_fields(row.get("inputs")).get("parent_executable_sha256")
    if host != parent_exe:
        missing.append("parent_executable_unavailable" if host is None else "parent_executable_mismatch")
    else:
        result["parent_executable_sha256"] = parent_exe
    # B does not read the parent image on Windows. An unbound parent can be
    # diagnosed separately; the portable row must never attribute its observations.
    if missing:
        return result

    trace = object_fields(row.get("trace"))
    requests = trace.get("requests")
    if isinstance(requests, list) and len(requests) <= 4096 and all(
            isinstance(r, list) and len(r) == 3 and isinstance(r[0], str)
            and all(v is None or isinstance(v, str) for v in r[1:]) for r in requests):
        counts = dict.fromkeys(PATHS.values(), 0)
        for r in requests:
            if r[0] in PATHS:
                counts[PATHS[r[0]]] += 1
        result["post_request_counts"] = counts
    else:
        missing.append("post_requests")

    observed = object_fields(row.get("observed"))
    http = observed.get("http")
    if isinstance(http, list) and len(http) <= 128 and all(
            isinstance(h, list) and len(h) == 3 and isinstance(h[0], str) and isinstance(h[1], str)
            and type(h[2]) is int and 100 <= h[2] <= 599 for h in http):
        statuses = {name:Counter() for name in PATHS.values()}
        for method, path, status in http:
            if method == "POST" and path in PATHS:
                statuses[PATHS[path]][str(status)] += 1
        result["post_http_status_counts"] = statuses
        if type(observed.get("omitted_http")) is not int or observed["omitted_http"] != 0:
            missing.append("complete_http_responses")
    else:
        missing.append("http_responses")

    state = object_fields(trace.get("state"))
    result["phase"] = enum(state.get("phase"), PHASES)
    if result["phase"] is None:
        missing.append("phase")
    readiness = {}
    for name, value in (("before_gesture", row.get("readiness")), ("at_failure", state.get("current")),
                        ("original_at_failure", state.get("measured"))):
        fields = object_fields(value)
        known = enum(fields.get("state"), READINESS)
        reason = enum(fields.get("reason"), REASONS)
        readiness[name] = {"state":known, "reason":reason} if known is not None else None
        if known is None:
            missing.append("readiness_" + name)
        elif "reason" not in fields or (fields["reason"] is not None and reason is None):
            missing.append("readiness_reason_" + name)
    result["renderer_readiness"] = readiness

    local = state.get("local")
    if not isinstance(local, list) or len(local) > 128:
        missing.append("local_receipts")
    else:
        receipts = []
        if len(local) > 4:
            missing.append("earlier_local_receipts")
        for r in local[-4:]:
            if not isinstance(r, list) or len(r) != 4 or type(r[0]) is not int or r[0] < 1:
                missing.append("unrecognized_local_receipt")
                continue
            status = enum(r[1], {"started", "completed", "interrupted"})
            reason = enum(r[2], REASONS)
            if status is None:
                missing.append("unrecognized_local_receipt")
                continue
            if r[2] is not None and reason is None:
                missing.append("local_receipt_reason")
            number = r[3]
            elapsed = round(number, 3) if type(number) in (int, float) and 0 <= number <= 60000 and math.isfinite(number) else None
            if elapsed is None:
                missing.append("local_receipt_elapsed")
            receipts.append({"status":status, "reason":reason, "elapsed_ms":elapsed})
        result["local_receipts"] = receipts
    result["missing"] = sorted(set(missing))
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence-dir", type=Path, required=True)
    parser.add_argument("--candidate", required=True)
    parser.add_argument("--ui-manifest-sha256", required=True)
    parser.add_argument("--parent-executable-sha256", required=True)
    parser.add_argument("--expected-report-sha256")
    args = parser.parse_args()
    summary = project(args.evidence_dir, args.candidate, args.ui_manifest_sha256,
                      args.parent_executable_sha256, args.expected_report_sha256)
    print(json.dumps(summary, sort_keys=True))
    sys.exit(0 if summary["parent_executable_sha256"] and summary["candidate"] and summary["ui_manifest_sha256"] else 2)
