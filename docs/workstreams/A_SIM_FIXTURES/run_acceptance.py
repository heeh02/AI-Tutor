#!/usr/bin/env python3
"""Run named Pro A S1 scene checks on one checkout. Exit 0 PASS, 1 FAIL, 2 INCOMPLETE."""
import argparse
import datetime as dt
import hashlib
import json
from pathlib import Path
import re
import shutil
import sys
import tempfile
import time

WORKSTREAMS = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(WORKSTREAMS))
import A_v12_acceptance as evidence

MANIFEST = WORKSTREAMS / "A_SIM_ACCEPTANCE_CASES.json"
REFERENCE_SOURCES = {"world.mjs", "task.mjs"}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def check_reference(case, manifest, fixture_hash, reference_hashes, timeout):
    command = case["command"]
    if not shutil.which(command[0]):
        return evidence.missing("Node unavailable on PATH"), b""
    code, raw = evidence.run(command, timeout)
    receipt = {"command":command, "child_exit":code}
    if code:
        return {**receipt, "result":"FAIL", "reason":"Reference runner returned a failure"}, raw
    try:
        report = json.loads(raw)
        names = manifest["reference_ids"]
        if (not names or len(names) != len(set(names)) or report["verified"] != names
                or report["fixture_sha256"] != fixture_hash or report["pm_reference_sha256"] != reference_hashes
                or report["pm_reference_commit"] != manifest["pm_reference_commit"]
                or report["evidence"] != "headless_pm_reference_kinematics" or report["renderer_observed"] is not False):
            raise ValueError("Reference case names, input digests or execution boundary differ")
        return {**receipt, "result":"PASS", "verified_names":names}, raw
    except (ValueError, KeyError, TypeError) as error:
        return {**receipt, "result":"FAIL", "reason":f"Invalid reference receipt: {error}"}, raw


def save_report(output, report, logs):
    output.parent.mkdir(parents=True, exist_ok=True)
    log_dir = Path(tempfile.mkdtemp(prefix=output.stem + "-logs-", dir=output.parent))
    for row in report["cases"]:
        log = log_dir / (row["id"] + ".log")
        log.write_bytes(logs[row["id"]])
        row["log"] = str(log.relative_to(output.parent))
    staged = tempfile.NamedTemporaryFile(dir=output.parent, delete=False, mode="w", encoding="utf-8")
    try:
        with staged:
            json.dump(report, staged, ensure_ascii=False, indent=2)
            staged.write("\n")
        Path(staged.name).replace(output)
    finally:
        Path(staged.name).unlink(missing_ok=True)


def main():
    manifest_bytes = MANIFEST.read_bytes()
    manifest = json.loads(manifest_bytes)
    cases = manifest["cases"]
    ids = [case["id"] for case in cases]
    if not ids or len(ids) != len(set(ids)) or any(not re.fullmatch(r"A-SIM-[A-Z0-9-]+", name) for name in ids):
        raise ValueError("Named SIM manifest cases must be unique and use filesystem-safe IDs")
    parser = argparse.ArgumentParser(description=__doc__,
        epilog="By default, only cases supported on the candidate are executed. The report also lists external and patched-checkout requirements. Select the PM router explicitly on a patched checkout.")
    parser.add_argument("--list", action="store_true", help="show the selected exact programs or external evidence requirements without running them")
    select = parser.add_mutually_exclusive_group()
    select.add_argument("--case", choices=ids, action="append", help="repeat for selected cases")
    select.add_argument("--software", action="store_true", help="run cases supported by the unpatched candidate checkout")
    parser.add_argument("--expected-commit", help="require a clean checkout at the full SHA")
    parser.add_argument("--timeout", type=int, default=1800, help="per-case seconds")
    parser.add_argument("--output", type=Path, help="save report and raw logs outside the checkout")
    args = parser.parse_args()
    if args.timeout <= 0 or (args.expected_commit and not re.fullmatch(r"[0-9a-fA-F]{40}", args.expected_commit)):
        parser.error("Use a positive timeout and a full hexadecimal candidate SHA")
    output = args.output.resolve() if args.output else None
    if output and (output.is_relative_to(evidence.ROOT) or output.is_dir()):
        parser.error("Choose a report file outside this checkout")

    chosen = [c for c in cases if (not args.case or c["id"] in args.case)
              and (not args.software or (c["kind"] != "external" and not c.get("patched_checkout")))]
    if not chosen:
        parser.error("No acceptance cases selected")
    if args.list:
        for case in chosen:
            program = case.get("command") or evidence.command(case) or case["rerun"]
            print(case["id"], json.dumps(program, ensure_ascii=False))
        return 0

    start = evidence.source()
    fixture_hash = digest(evidence.ROOT / manifest["fixture"])
    reference_hashes = {name:digest(evidence.ROOT / "scripts/simulation-lab" / name) for name in sorted(REFERENCE_SOURCES)}
    manifest_hash = hashlib.sha256(manifest_bytes).hexdigest()
    environment = evidence.environment(chosen)
    started = dt.datetime.now(dt.timezone.utc)
    unavailable = None
    if start["unfingerprinted"]:
        unavailable = "Source fingerprint incomplete"
    elif args.expected_commit and (start["dirty"] or start["commit"] != args.expected_commit.lower()):
        unavailable = "Requested clean candidate unavailable"

    rows, logs = [], {}
    for case in chosen:
        begin = time.monotonic()
        if unavailable:
            outcome, raw = evidence.missing(unavailable), b""
        elif case.get("patched_checkout") and not args.case:
            outcome, raw = evidence.missing(case["boundary"], rerun=case["rerun"]), b""
        elif case["kind"] == "node":
            outcome, raw = check_reference(case, manifest, fixture_hash, reference_hashes, args.timeout)
        else:
            # The A12 runner verifies full --exact libtest names, child exit, required
            # environments, and rejects zero or ignored tests in a successful process.
            outcome, raw = evidence.check_case(case, args.timeout)
        name = case["id"]
        rows.append({"id":name, "boundary":case["boundary"], **outcome,
                     "seconds":round(time.monotonic() - begin, 3), "output_sha256":hashlib.sha256(raw).hexdigest()})
        logs[name] = raw
    finish = evidence.source()
    stable = start == finish and not finish["unfingerprinted"] and manifest_hash == digest(MANIFEST)
    failed = any(row["result"] == "FAIL" for row in rows)
    incomplete = not stable or any(row["result"] == "NOT_RUN" for row in rows)
    status = "FAIL" if failed else "INCOMPLETE" if incomplete else "PASS"
    report = {"schema_version":"pro_a_scene_s1_acceptance_result_v1", "result":status, "candidate":start,
              "source_after":finish, "candidate_stable":stable, "expected_commit":args.expected_commit,
              "started_at":started.isoformat(), "finished_at":dt.datetime.now(dt.timezone.utc).isoformat(),
              "environment":environment, "manifest_sha256":manifest_hash, "fixture_sha256":fixture_hash,
              "pm_reference_baseline_commit":manifest["pm_reference_commit"], "pm_source_sha256":reference_hashes,
              "provenance":"Candidate checkout and named software tests. Product, model and device have individual evidence requirements.",
              "cases":rows}
    if output:
        save_report(output, report, logs)
        print(json.dumps({"result":status, "candidate":start["commit"], "output":str(output),
                          "cases":{row["id"]:row["result"] for row in rows}}))
    else:
        for row in rows:
            if row["result"] == "FAIL":
                row["output_tail"] = logs[row["id"]].decode("utf-8", "replace")[-4500:]
        print(json.dumps(report, ensure_ascii=False, indent=2))
    return 1 if failed else 2 if incomplete else 0


if __name__ == "__main__":
    sys.exit(main())
