"""Run the complete Windows candidate catalog without model or equipment authorizations."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

from release_acceptance import digest, new_file, require
from release_artifacts import checked_path, hash_file, read_json
from release_ci_export import matched_bundle


OUTCOMES = ("REQUIRED_PASSED", "PRODUCT_FAILED", "INCOMPLETE", "EXECUTOR_ERROR")
POLICIES = ("internal-software-trial", "full-release")
ERRORS = (OSError, ValueError, KeyError, TypeError, IndexError, AttributeError, subprocess.SubprocessError)


def invoke(entry, arguments, log):
    # Keep the program's structured stdout separate from its private diagnostics.
    with log.open("xb") as stream, log.with_suffix(".stderr").open("xb") as errors:
        return subprocess.run([sys.executable, "-B", str(entry), *map(str, arguments)],
                              cwd=entry.parents[2], stdin=subprocess.DEVNULL,
                              stdout=stream, stderr=errors, check=False).returncode


def public_admission(raw, receipt_sha, code, policy, index, program):
    allowed = {row["case_id"] for row in index["cases"]}
    decisions = ("READY_FOR_RELEASE" if policy == "full-release" else "INTERNAL_SOFTWARE_TRIAL_ONLY",
                 "BLOCKED_ASSERTION_FAILURE", "BLOCKED_INCOMPLETE", "BLOCKED_EVIDENCE_ERROR")
    require(code in range(4) and type(raw["exit_code"]) is int and raw["exit_code"] == code and raw["decision"] == decisions[code]
            and raw["kind"] == "candidate_admission" and raw["policy"] == policy
            and raw["native_source_attestation"] == "MATCHED"
            and raw["decision_program_sha256"] == hash_file(program), "Admission result differs from the policy process")
    identity = {k: index[k] for k in ("source_sha", "candidate_manifest_sha256", "run_id", "run_sha256", "freeze_sha256")}
    # Admission uses Counter and omits empty categories; the central index explicitly includes the zeros.
    counts = {key: raw["counts"].get(key, 0) for key in index["counts"]}
    require(all(raw[k] == v for k, v in identity.items()) and set(raw["counts"]) <= set(counts)
            and all(type(n) is int and n >= 0 for n in raw["counts"].values())
            and counts == index["counts"] and isinstance(raw["errors"], list) and len(raw["errors"]) == index["runner_error_count"]
            and raw["canonical_catalog_git_blob_sha256"] == index["catalog_sha256"],
            "Admission and public index identify different evidence")
    required = raw["required_cases"]
    blocked = [r["case_id"] for r in raw["pending"]]
    failed = [r["case_id"] for r in raw["failures"]]
    require(bool(required) and len(required) == len(set(required)) and set(required) <= allowed
            and (policy != "full-release" or set(required) == allowed)
            and blocked == [r["case_id"] for r in index["cases"] if r["case_id"] in required and r["status"] != "PASS"]
            and failed == [r["case_id"] for r in index["cases"] if r["status"] == "FAIL"],
            "Admission cases differ from the audited matrix")
    return {"schema_version": 1, "kind": "public_candidate_admission", **identity, "policy": policy,
            "decision": decisions[code], "exit_code": code, "counts": index["counts"], "required_cases": required,
            "pending_cases": blocked, "failed_cases": failed, "error_count": len(raw["errors"]),
            "private_decision_sha256": receipt_sha, "decision_program_sha256": raw["decision_program_sha256"],
            "canonical_catalog_git_blob_sha256": raw["canonical_catalog_git_blob_sha256"]}


def run(root, bundle, manifest_pin, build_pin, output, previous_install=None, *, catalog="central"):
    require(catalog in ("central", "simulation"), "Unknown fixed catalog")
    root, bundle, output = (Path(os.path.abspath(p)) for p in (root, bundle, output))
    checked_path(output.parent, directory=True)
    require(not output.is_relative_to(bundle), "Batch output overlaps the frozen bundle")
    output.mkdir(mode=0o700)  # Create exclusively before any runner or admission process starts.
    private = output/"private"
    private.mkdir(mode=0o700)
    staged = private/"publish"
    staged.mkdir()
    public = output/"public"
    stage = "candidate"
    try:
        candidate = matched_bundle(root, bundle, manifest_pin, build_pin)
        git = candidate.candidate["git"]
        require(git["dirty"] is False, "Expected clean source checkout")
        central, policy_program = (checked_path(root/"scripts/validation"/name)
                                   for name in ("release_acceptance.py", "release_admission.py"))
        freeze_file, run_dir = private/"freeze.json", private/"run"
        stage = "freeze"
        arguments = ["freeze", "--root", root, "--exe", bundle/"bin/ai-tutor.exe", "--ui", bundle/"ui",
                     "--manifest", bundle/"candidate-manifest.json", "--manifest-sha256", manifest_pin,
                     "--build-report", bundle/"release-build.json", "--build-report-sha256", build_pin, "--output", freeze_file]
        if catalog == "simulation":
            arguments.extend(["--catalog", root/"scripts/validation/release_simulation_cases_v1.json"])
        if previous_install:
            arguments.extend(["--previous-install", Path(previous_install).absolute()])
        require(invoke(central, arguments, private/"freeze.log") == 0, "Candidate freeze failed")
        freeze_ack, _ = read_json(private/"freeze.log")
        frozen, freeze_pin = read_json(freeze_file, freeze_ack["freeze_sha256"])
        order = frozen["case_order"]
        require(freeze_ack["exit_code"] == 0 and freeze_ack["freeze_sha256"] == freeze_pin
                and len(order) == len(set(order)) == freeze_ack["cases"] == (31 if catalog == "central" else 6)
                and freeze_ack["source_sha"] == frozen["source_sha"] == git["sha"]
                and frozen["candidate_manifest_sha256"] == manifest_pin
                and frozen["native_provenance"]["source_input_attestation"] == "MATCHED"
                and frozen["native_provenance"]["sha256"] == build_pin, "Freeze does not bind the complete candidate")
        common = ["--freeze", freeze_file, "--freeze-sha256", freeze_pin]
        stage = "run"
        run_code = invoke(central, ["run", *common, "--output", run_dir], private/"run.log")
        run_ack, _ = read_json(private/"run.log")
        record, run_pin = read_json(run_dir/"run.json", run_ack["run_sha256"])
        summary, _ = read_json(run_dir/"summary.json")
        require(run_ack == summary and run_code in range(4) and type(summary["exit_code"]) is int
                and summary["exit_code"] == run_code and summary["run_sha256"] == run_pin
                and record["context_sha256"] == digest({}) and record["previous"] is None
                and record["requested"] == record["selected"] == order, "Run status, selection or authorization mismatch")
        evidence = [*common, "--run", run_dir, "--run-sha256", run_pin]
        stage = "audit_export"
        # The central export independently reopens the freeze, run, per-case receipts and their raw evidence.
        code = invoke(central, ["export", *evidence, "--output", staged/"index.json"], private/"export.log")
        export_ack, _ = read_json(private/"export.log")
        index, index_pin = read_json(staged/"index.json", export_ack["index_sha256"])
        require(export_ack == {"kind": "public_release_evidence_index", "index_sha256": index_pin,
                               "outcome": index["outcome"], "exit_code": code}, "Public index acknowledgement mismatch")
        counts = index["counts"]
        require(set(counts) == {"PASS", "FAIL", "NOT_RUN"} and all(type(n) is int and n >= 0 for n in counts.values())
                and sum(counts.values()) == len(order) and all(r["required"] is True for r in index["cases"]),
                "Incomplete published matrix")
        if index["runner_error_count"]:
            expected_code = 3
        elif counts["FAIL"]:
            expected_code = 1
        elif counts["NOT_RUN"]:
            expected_code = 2
        else:
            expected_code = 0
        require(type(index["exit_code"]) is int and code == run_code == index["exit_code"] == expected_code
                and index["outcome"] == OUTCOMES[code]
                and index["kind"] == "public_release_evidence_index" and index["counts"] == summary["counts"]
                and [r["case_id"] for r in index["cases"]] == order and index["run_sha256"] == run_pin
                and index["freeze_sha256"] == freeze_pin and index["source_sha"] == git["sha"]
                and index["candidate_manifest_sha256"] == manifest_pin, "Pinned export disagrees with the matrix")
        decisions = {}
        public_files = {"index.json": index_pin}
        for policy in (POLICIES if catalog == "central" else ()):
            stage = policy
            target = private/(policy+".json")
            decision_code = invoke(policy_program, [*evidence, "--expected-source", git["sha"], "--policy", policy,
                                                     "--output", target], private/(policy+".log"))
            raw, pin = read_json(target)
            if policy == "full-release" or code in (0, 1, 3):
                require(decision_code == code, "Admission and matrix outcomes disagree")
            else:
                require(decision_code in (0, 2), "Internal admission disagrees with incomplete matrix")
            decision = public_admission(raw, pin, decision_code, policy, index, policy_program)
            new_file(staged/(policy+".json"), decision)
            public_files[policy+".json"] = digest(decision)
            decisions[policy] = decision["decision"]
        stage = "final_identity"
        candidate = matched_bundle(root, bundle, manifest_pin, build_pin)
        require(candidate.candidate["git"] == git and hash_file(freeze_file) == freeze_pin
                and hash_file(run_dir/"run.json") == run_pin and hash_file(staged/"index.json") == index_pin,
                "Candidate or evidence changed during the batch")
        status = {"schema_version": 1, "kind": "release_ci_batch", "exit_code": code, "outcome": OUTCOMES[code],
                  "catalog": catalog, "case_count": len(order), "counts": index["counts"], "source_sha": git["sha"],
                  "candidate_manifest_sha256": manifest_pin, "build_report_sha256": build_pin, "freeze_sha256": freeze_pin,
                  "run_sha256": run_pin, "index_sha256": index_pin, "decisions": decisions}
        new_file(staged/"status.json", status)
        public_files["status.json"] = digest(status)
        require({p.name for p in staged.iterdir()} == set(public_files)
                and all(hash_file(staged/name) == pin for name, pin in public_files.items()),
                "Public directory changed before publication")
        staged.rename(public)
        return status
    except ERRORS as exc:
        new_file(private/"error.json", {"stage": stage, "detail": str(exc)})
        public.mkdir()
        status = {"schema_version": 1, "kind": "release_ci_batch", "exit_code": 3, "outcome": OUTCOMES[3], "catalog": catalog, "stage": stage}
        new_file(public/"status.json", status)
        return status


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for name in ("root", "bundle", "output"):
        p.add_argument("--"+name, type=Path, required=True)
    p.add_argument("--manifest-sha256", required=True)
    p.add_argument("--build-report-sha256", required=True)
    p.add_argument("--previous-install", type=Path)
    p.add_argument("--catalog", choices=("central", "simulation"), default="central")
    try:
        a = p.parse_args()
    except SystemExit as exc:
        # Exit 2 is reserved for a real, audited matrix with incomplete coverage.
        raise SystemExit(3 if exc.code == 2 else exc.code) from None
    try:
        result = run(a.root, a.bundle, a.manifest_sha256, a.build_report_sha256, a.output, a.previous_install, catalog=a.catalog)
    except ERRORS:
        p.exit(3, "Batch requires a fresh output path with an existing, ordinary parent.\n")
    print(json.dumps(result, sort_keys=True))
    return result["exit_code"]


if __name__ == "__main__":
    sys.exit(main())
