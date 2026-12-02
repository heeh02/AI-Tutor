#!/usr/bin/env python3
"""Run each named Workstation libtest once. Exit 0 PASS, 1 FAIL, 2 unavailable."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import sys
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import A_v12_acceptance as previous

PREFIX = "server::companion_motion::tests::"
CASES = [
    ("clock", "v12_tests::a13_pose_and_scene_deadlines_use_independent_nanosecond_boundaries", False),
    ("http-faults", "scene_api_tests::v13::a13_http_faults_recover_one_create_grant_receipt_and_finish", False),
    ("http-journal-witness", "scene_api_tests::v13::a13_http_journal_failure_cannot_hide_a_wave_root_departure", False),
    ("http-stop-recover", "scene_api_tests::v13::a13_http_late_scene_reply_cancel_recovery_and_successor_owner", False),
    ("http-capacity", "scene_api_tests::v13::a13_http_capacity_and_poll_races_preserve_tombstones_and_one_grant", False),
    ("http-missing-target", "scene_api_tests::v13::a13_http_missing_target_and_untrusted_source_issue_zero_steps", False),
    ("http-three-activity", "scene_api_tests::v13::a13_http_activity_turn_drives_three_roots_and_ordered_c1_receipts", True),
    ("http-three-stop", "scene_api_tests::v13::a13_http_product_stop_discards_an_already_issued_late_reply", True),
]


def named_verdict(name, code, raw):
    rows = re.findall(rb'(?m)^test (\S+) \.\.\. (ok|FAILED|ignored)(?:, [^\r\n]*)?\r?$', raw)
    if code:
        if (name.encode(), b"FAILED") in rows:
            return "FAIL", "product_assertion"
        if not rows and re.search(rb"SIGKILL|signal: 9|out of memory", raw, re.I):
            return "FAIL", "build_or_process_killed"
        return "FAIL", "child_failed"
    if rows != [(name.encode(), b"ok")]:
        return "FAIL", "missing_exact_test"
    summary = re.findall(rb"(?m)^test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored;", raw)
    if summary != [(b"1", b"0", b"0")]:
        return "FAIL", "count_disagreement"
    return "PASS", None


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--list", action="store_true")
    p.add_argument("--case", choices=[c[0] for c in CASES], action="append")
    p.add_argument("--expected-commit", help="require this clean checkout at a full source SHA")
    p.add_argument("--timeout", type=int, default=1800)
    p.add_argument("--output", type=Path)
    args = p.parse_args()
    if args.expected_commit and not re.fullmatch("[0-9a-f]{40}", args.expected_commit):
        p.error("specify the full commit")
    cases = [c for c in CASES if not args.case or c[0] in args.case]
    if args.list:
        for label, name, node in cases:
            print(label, PREFIX + name, "(Node CPU peer)" if node else "")
        return 0
    if not args.output or args.output.resolve().is_relative_to(previous.ROOT) or args.timeout <= 0:
        p.error("choose an external report path and positive timeout")
    output = args.output.resolve()
    local = output.with_name(output.name + ".private")
    if output.exists() or local.exists():
        p.error("evidence exists; use a new path to preserve the earlier result")
    output.parent.mkdir(parents=True, exist_ok=True)
    local.mkdir(mode=0o700)
    with output.open("x", encoding="utf-8") as dest:
        start = previous.source()
        report = {"schema_version":"pro_a13_named_http_libtest_v1", "source":start, "cases":[]}
        for label, short, node in cases:
            name = PREFIX + short
            command = previous.command({"kind":"rust", "test":name, "ignored":node})
            now = time.monotonic_ns()
            code, raw = None, b""
            if args.expected_commit and (start["dirty"] or args.expected_commit != start["commit"]):
                verdict, reason = "NOT_RUN", "candidate_unavailable"
            elif not shutil.which("cargo") or (node and not shutil.which("node")):
                verdict, reason = "WAIT_ENV", "required_program_missing"
            else:
                code, raw = previous.run(command, args.timeout)
                verdict, reason = named_verdict(name, code, raw)
            (local / (label + ".log")).write_bytes(raw)
            report["cases"].append({"id":label, "test":name, "result":verdict, "reason":reason,
                "elapsed_ms":(time.monotonic_ns() - now)//1_000_000, "child_exit":code,
                "verified_cases":int(verdict == "PASS"), "output_sha256":hashlib.sha256(raw).hexdigest()})
        stable = start == previous.source() and not start["unfingerprinted"]
        statuses = {r["result"] for r in report["cases"]}
        report["source_stable"] = stable
        report["result"] = "FAIL" if "FAIL" in statuses else "PASS" if stable and statuses == {"PASS"} else "INCOMPLETE"
        print(json.dumps(report, indent=2), file=dest)
    print(json.dumps({"result":report["result"], "cases":{r["id"]:r["result"] for r in report["cases"]}}))
    return {"FAIL":1, "PASS":0, "INCOMPLETE":2}[report["result"]]


if __name__ == "__main__":
    sys.exit(main())
