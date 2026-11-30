"""Export the verified Windows distribution and a publishable fresh-install receipt."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

from release_artifacts import checked_path, hash_file, read_json
from release_install_smoke import NATIVE, copy_checked, files_under, verify_bundle


RECEIPT_LIMIT = 16 * 1024 * 1024
FORMAL_MANIFESTS = ("candidate-manifest.json", "release-build.json")
CASES = {"manual_install_fresh", "f.windows.frozen_install"}


class ExportRejected(ValueError):
    """A fixed diagnostic that is safe to print in a public CI log."""


def require(condition, message):
    if not condition:
        raise ExportRejected(message)


def sole_row(table, label):
    require(isinstance(table, list) and len(table) == 1 and isinstance(table[0], dict), label)
    return table[0]


def zero(value):
    return type(value) is int and value == 0


def matched_bundle(root, directory, manifest_pin, build_pin):
    # Do not project paths, filenames from unexpected inputs, or tool output into CI logs.
    try:
        bundle = verify_bundle(root, directory, manifest_pin, build_pin)
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        raise ExportRejected("Candidate or build report failed pinned verification") from error
    require(bundle.source_input_attestation == "MATCHED", "Native and UI release source attestations must match")
    return bundle


def live_retirement_counts(replacements, current, previous):
    """Recheck new live-replacement claims against both pinned distributions."""
    require(isinstance(replacements, list) and len(replacements) == 2,
            "Both ordered live replacements require retirement evidence")
    totals = {"retired_program_files": 0, "retired_ui_files": 0}
    for observed, (outgoing, incoming) in zip(replacements, ((current, previous), (previous, current))):
        require(isinstance(observed, dict)
                and observed.get("old_executable_sha256") == outgoing.expected["bin/ai-tutor.exe"]
                and observed.get("new_executable_sha256") == incoming.expected["bin/ai-tutor.exe"]
                and type(observed.get("managed_files_verified")) is int
                and observed["managed_files_verified"] == len(incoming.expected),
                "Live managed-file verification is missing or bound to another release")
        # The current installer owns its registered destinations. A previous
        # version may also contain extensions outside that registry; retain them.
        programs = {name: pin for name, pin in outgoing.programs.items()
                    if name in current.programs and name not in incoming.programs}
        ui = {name: pin for name, pin in outgoing.expected.items()
              if name.startswith("frontend/dist/") and name not in incoming.expected}
        require(observed.get("retired_program_backup_sha256") == programs
                and observed.get("retired_ui_backup_sha256") == ui,
                "Live retirement backups differ from the pinned outgoing release")
        totals["retired_program_files"] += len(programs)
        totals["retired_ui_files"] += len(ui)
    return totals


def public_receipt(receipt, receipt_digest, bundle):
    candidate = bundle.candidate
    require(type(receipt.get("schema_version")) is int and receipt["schema_version"] == 1
            and receipt.get("test_type") == "frozen_release_install" and receipt.get("scenario") == "fresh"
            and receipt.get("status") == "PASS" and "reason" in receipt and receipt["reason"] is None,
            "A successful formal fresh-install receipt is required")
    run_id, case_id = receipt.get("run_id"), receipt.get("case_id")
    require(isinstance(run_id, str) and re.fullmatch("[0-9a-f]{32}", run_id)
            and isinstance(case_id, str) and case_id in CASES, "Fresh-install receipt identity is invalid")
    require(receipt.get("candidate_manifest_sha256") == bundle.manifest_sha256
            and receipt.get("build_report_sha256") == bundle.build_sha256
            and receipt.get("executable_sha256") == candidate["executable"]["sha256"]
            and receipt.get("git") == candidate["git"] and receipt["git"].get("dirty") is False
            and receipt.get("source_input_attestation") == "MATCHED", "Receipt refers to a different release")
    require(receipt.get("scope") == "same-host disposable project directory"
            and receipt.get("clean_machine_observed") is False and receipt.get("prior_source") == "empty_directory"
            and "fault" in receipt and receipt["fault"] is None, "Fresh-install scope is missing or inconsistent")
    cleanup = receipt.get("cleanup")
    require(isinstance(cleanup, dict) and all(cleanup.get(key) is True for key in
            ("confirmed", "fixture_removed", "owned_product_processes_reaped")), "Installation cleanup is unconfirmed")
    require(receipt.get("installed_before") == {} and receipt.get("installed_after") == bundle.expected
            and receipt.get("prior_programs_retained_in_place") == {}, "Installed files differ from the pinned distribution")
    stage = sole_row(receipt.get("stages"), "Expected exactly one current install transaction")
    installed = stage.get("install")
    require(stage.get("bundle") == "current" and stage.get("operation") == "install"
            and stage.get("fault_injected") is False and zero(stage.get("process_start_attempts"))
            and isinstance(installed, dict) and zero(installed.get("exit_code")), "Current installation did not complete")
    transaction = installed.get("installation")
    require(isinstance(transaction, dict) and transaction.get("status") == "published"
            and "backup" in transaction and transaction["backup"] is None, "Fresh installation did not publish")
    protected = receipt.get("protected_before")
    require(isinstance(protected, dict) and protected.get("sqlite_integrity") == "ok"
            and type(protected.get("synthetic_rows")) is int and protected["synthetic_rows"] == 1
            and protected == stage.get("protected") == receipt.get("protected_after"),
            "Protected fixture state changed or was not measured")
    protected_hashes = protected.get("sha256")
    require(isinstance(protected_hashes, dict) and set(protected_hashes) == {"database", "policy", "credential"}
            and all(isinstance(h, str) and re.fullmatch("[0-9a-f]{64}", h) for h in protected_hashes.values()),
            "Protected fixture hashes are incomplete")
    boot = sole_row(receipt.get("post_install_smokes"), "Expected cold startup of the installed executable")
    process = sole_row(boot.get("stages"), "Missing owned installed process observation")
    require(boot.get("label") == "installed_current" and boot.get("candidate_manifest_sha256") == bundle.manifest_sha256
            and boot.get("executable_sha256") == candidate["executable"]["sha256"]
            and process.get("stage") == "installed_process" and process.get("checks_passed") is True
            and process.get("descriptor_bound") is True and process.get("shutdown_http_accepted") is True
            and process.get("owned_process_reaped") is True and process.get("forced_owned_process_stop") is False
            and zero(process.get("exit_code")), "Installed process identity, normal shutdown or cleanup is unconfirmed")
    served = boot.get("served_files")
    require(isinstance(served, dict) and set(served) == set(candidate["files"]), "Installed HTTP inventory is incomplete")
    for name, digest in candidate["files"].items():
        result = served[name]
        require(isinstance(result, dict) and result.get("http_status") == 200
                and result.get("expected_sha256") == result.get("sha256") == digest
                and type(result.get("bytes")) is int and result["bytes"] == (bundle.directory/"ui"/name).stat().st_size,
                "Installed HTTP response differs from the pinned UI")

    # Only fixed labels, validated opaque identifiers, measured counts and verified hashes leave the runner.
    return {"schema_version": 1, "kind": "public_fresh_install", "scenario": "fresh", "status": "PASS",
            "run_id": run_id, "case_id": case_id, "source_sha": candidate["git"]["sha"],
            "source_input_attestation": "MATCHED", "source_inputs_sha256": candidate["ui_build"]["source_inputs_sha256"],
            "candidate_manifest_sha256": bundle.manifest_sha256, "build_report_sha256": bundle.build_sha256,
            "executable_sha256": candidate["executable"]["sha256"], "ui_manifest_sha256": candidate["ui_manifest_sha256"],
            "install_report_sha256": receipt_digest, "clean_machine_observed": False, "cleanup_confirmed": True,
            "stages": [{"operation": "install", "bundle": "current", "status": "published",
                        "installed_files": len(bundle.expected)},
                       {"operation": "installed_http", "bundle": "current", "status": "PASS",
                        "verified_ui_files": len(served)}]}


def distribution_pins(bundle):
    files = {"bin/"+name: bundle.expected["bin/"+name] for name in NATIVE}
    files.update({"program-files/"+name: digest for name, digest in bundle.programs.items()})
    files.update({"ui/"+name: digest for name, digest in bundle.candidate["files"].items()})
    files.update({"ui/build-manifest.json": bundle.candidate["ui_manifest_sha256"],
                  FORMAL_MANIFESTS[0]: bundle.manifest_sha256, FORMAL_MANIFESTS[1]: bundle.build_sha256})
    build, _ = read_json(bundle.directory/FORMAL_MANIFESTS[1], bundle.build_sha256)
    # verify_bundle has already bound the declared sidecars to their exact bytes,
    # embedded receipts, selected tools and completed native/UI build commands.
    for role, record in build.get('compiler_receipts', {}).items():
        require(role in ('native', 'ui'), 'Unknown compiler evidence role')
        files['compiler-receipts/'+role+'.json'] = record['sha256']
    return files


def export(root, directory, manifest_pin, build_pin, install_report, output):
    root, directory, output = (Path(os.path.abspath(path)) for path in (root, directory, output))
    checked_path(output.parent, directory=True)
    require(not os.path.lexists(output), "Export directory already exists")
    require(not output.is_relative_to(directory) and not directory.is_relative_to(output), "Export overlaps the candidate")
    require(not output.is_relative_to(root) or output.is_relative_to(root/"target"),
            "Export belongs outside the checkout or under target")
    receipt_path = checked_path(install_report)
    require(receipt_path.stat().st_size <= RECEIPT_LIMIT, "Installation receipt exceeds its size limit")
    bundle = matched_bundle(root, directory, manifest_pin, build_pin)
    receipt, receipt_digest = read_json(receipt_path)
    public = public_receipt(receipt, receipt_digest, bundle)
    pins = distribution_pins(bundle)
    with tempfile.TemporaryDirectory(dir=output.parent) as temp_dir:
        staged = Path(temp_dir)
        dist = staged/"distributable"
        for name, digest in sorted(pins.items()):
            copy_checked(directory/name, dist/name, digest)
        for name in FORMAL_MANIFESTS:
            sidecar = Path(name).with_suffix(".sha256").name
            data = (pins[name]+"  "+name+"\n").encode("ascii")
            with (dist/sidecar).open("xb") as side:
                side.write(data)
            pins[sidecar] = hashlib.sha256(data).hexdigest()
        require(files_under(dist) == pins, "Staged distribution file set or hashes changed")
        # Verify both independently pinned source manifests and the private receipt again after the copy.
        matched_bundle(root, directory, manifest_pin, build_pin)
        require(hash_file(receipt_path) == receipt_digest, "Install receipt changed during export")
        public_file = staged/"public-install.json"
        public_file.write_text(json.dumps(public, indent=2, sort_keys=True)+"\n", encoding="utf-8")
        output.mkdir(mode=0o700)
        try:
            dist.rename(output/dist.name)
            public_file.rename(output/public_file.name)  # publish the success marker last
        except BaseException:
            shutil.rmtree(output)
            raise
    return public


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("root", "bundle", "install-report", "output"):
        cli.add_argument("--"+name, type=Path, required=True)
    for name in ("manifest-sha256", "build-report-sha256"):
        cli.add_argument("--"+name, required=True)
    args = cli.parse_args(argv)
    try:
        public = export(args.root, args.bundle, args.manifest_sha256, args.build_report_sha256,
                        args.install_report, args.output)
    except ExportRejected as error:
        print(str(error), file=sys.stderr)
        return 3
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError):
        print("Export failed input, filesystem or JSON integrity checks", file=sys.stderr)
        return 3
    print(json.dumps({"status": public["status"], "candidate_manifest_sha256": public["candidate_manifest_sha256"]}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
