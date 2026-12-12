#!/usr/bin/env python3
"""Run the ordinary Workstation teaching story using a candidate's compiled Rust library tests."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import uuid

from release_artifacts import ArtifactError, hash_file
from release_contract_checks import libtest_rows

PREFIX = "server::tutor_delivery::tests::teaching_matrix::"
TESTS = {"whole_reply": PREFIX + "whole_reply_submitted_story_matrix",
         "segments": PREFIX + "segments_submitted_story_matrix",
         "segments_speech": PREFIX + "segments_with_speech_submitted_story_matrix"}
SCENARIOS = {"Local", "UnavailableDenied", "Fallback", "InvalidDenied", "Oversized", "DuplicateFinal",
             "HalfJson", "Deadline", "PrefixFails", "CancelBefore", "RevokeBefore", "RevokeAfter",
             "ConsumerClosed", "Direct"}
FALLBACK = {"Fallback", "Deadline", "DuplicateFinal", "HalfJson", "RevokeAfter"}
VALIDATED = {"Local", "Fallback", "Direct"}
MARKER = "C_TEACHING_FIXTURE "


def observations(modes, output, exit_code):
    names, failed = libtest_rows([TESTS[m] for m in modes], output, exit_code)
    facts = {}
    for line in output.splitlines():
        if not line.startswith(MARKER):
            continue
        row = json.loads(line[len(MARKER):])
        if not isinstance(row, dict) or set(row) != {"mode", "scenario", "status", "fallback_dispatches", "validated_reply"}:
            raise ArtifactError("invalid_scenario_observation")
        mode, case = row["mode"], row["scenario"]
        if (mode not in modes or case not in SCENARIOS or (mode, case) in facts or row["status"] != "PASS"
                or type(row["fallback_dispatches"]) is not int or row["fallback_dispatches"] != int(case in FALLBACK)
                or row["validated_reply"] is not (case in VALIDATED)):
            raise ArtifactError("mismatched_scenario_observation")
        facts[mode, case] = row
    for mode in modes:
        if names[TESTS[mode]] == "ok" and not all((mode, c) in facts for c in SCENARIOS):
            raise ArtifactError("missing_scenario_observations")
    return names, list(facts.values()), failed


def run(binary, modes, pin, report):
    if report.exists() or not report.parent.is_dir():
        raise ValueError("fresh_report_location_required")
    log = report.with_suffix(".log")
    if log == report or log.exists():
        raise ValueError("fresh_log_location_required")
    result = {"version": "teaching_workstation_matrix_v1", "run_id": str(uuid.uuid4()),
              "execution_layer": "workstation_sqlite_scripted_model_transport",
              "modes": modes, "status": "NOT_RUN", "libtest_sha256": None,
              "request_payload_in_report": False, "log_scope": "synthetic_libtest_output",
              "real_model": False, "physical_playback": False,
              "tests": {}, "observations": []}
    code = 3
    with report.open("x", encoding="utf-8") as record:
        try:
            if not binary.exists():
                raise FileNotFoundError("libtest_missing")
            before = hash_file(binary)
            result["libtest_sha256"] = before
            if pin and before != pin.lower():
                raise ArtifactError("libtest_digest_mismatch")
            args = [str(binary), "--exact", "--format", "pretty", "--test-threads=1", "--show-output",
                    *[TESTS[m] for m in modes]]
            with log.open("xb") as stream:
                completed = subprocess.run(args, stdout=stream, stderr=subprocess.STDOUT, timeout=240, check=False)
            if hash_file(binary) != before:
                raise ArtifactError("libtest_changed")
            output = log.read_bytes()
            result["log_sha256"] = hashlib.sha256(output).hexdigest()
            names, rows, failed = observations(modes, output.decode("utf-8", "replace"), completed.returncode)
            result.update(tests=names, observations=rows, status="FAIL" if failed else "PASS")
            code = int(bool(failed))
        except FileNotFoundError:
            result.update(status="WAIT_ENV", reason="libtest_missing")
            code = 2
        except (ValueError, OSError, subprocess.SubprocessError) as error:
            result["reason"] = str(error) if isinstance(error, ArtifactError) else type(error).__name__
        json.dump(result, record, indent=2)
        record.write("\n")
    return code


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--libtest", type=Path, required=True, help="ai-tutor library test executable")
    parser.add_argument("--sha256", help="optional expected candidate libtest hash")
    parser.add_argument("--mode", choices=["all", *TESTS], default="all")
    parser.add_argument("--report", type=Path, required=True, help="new JSON path; adjacent .log records libtest output")
    args = parser.parse_args()
    try:
        return run(args.libtest.resolve(), list(TESTS) if args.mode == "all" else [args.mode], args.sha256, args.report)
    except (ValueError, OSError) as error:
        print(str(error), file=sys.stderr)
        return 3


if __name__ == "__main__":
    sys.exit(main())
