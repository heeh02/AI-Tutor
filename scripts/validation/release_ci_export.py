"""Export a verified Windows distribution or independent program-removal evidence."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PureWindowsPath
import re
import shutil
import subprocess
import sys
import tempfile

from release_artifacts import ArtifactError, checked_path, hash_file, read_json, verify_candidate
from release_install_smoke import NATIVE, copy_checked, files_under, verify_bundle


RECEIPT_LIMIT = 16 * 1024 * 1024
FORMAL_MANIFESTS = ("candidate-manifest.json", "release-build.json")
CASES = {"manual_install_fresh", "f.windows.frozen_install"}
UNINSTALL_SEQUENCE = ["installed", "interrupted_replacing", "recovered_rollback", "interrupted_committed",
                      "recovered_commit", "already_absent", "live_removed"]
PROTECTED_UNINSTALL_FILES = {"database", "policy", "credential", "unknown_bin", "unknown_ui", "model", "log", "prior_backup"}
TRANSACTION_ID = re.compile(r"[0-9]{8}-[0-9]{6}-[0-9a-f]{32}\Z")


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
        verify_candidate(Path(root), Path(directory)/"bin/ai-tutor.exe", Path(directory)/"ui",
                         Path(directory)/"candidate-manifest.json", expected_manifest_sha256=manifest_pin,
                         recheck_source_inputs=True)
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


def uninstall_object(record, key):
    value = record.get(key)
    require(isinstance(value, dict), "Uninstall evidence lacks a required measurement object")
    return value


def interrupted_removal(stage, point, recovery_status):
    interruption, recovered = uninstall_object(stage, "interruption"), uninstall_object(stage, "recovery")
    require(interruption.get("point") == point and type(interruption.get("owned_driver_pid")) is int
            and 0 < interruption["owned_driver_pid"] <= 0xffffffff and interruption.get("owned_driver_reaped") is True
            and type(interruption.get("exit_code")) is int and interruption["exit_code"] != 0,
            "The removal driver interruption was not observed")
    transaction = recovered.get("transaction_id")
    require(type(recovered.get("schema_version")) is int and recovered["schema_version"] == 1
            and recovered.get("status") == recovery_status and isinstance(transaction, str)
            and TRANSACTION_ID.fullmatch(transaction), "Removal recovery did not identify the expected transaction")
    return transaction


def removal_result(raw, status, count, bundle):
    identity = uninstall_object(raw, "bundle")
    require(type(raw.get("uninstall_result_version")) is int and raw["uninstall_result_version"] == 1
            and zero(raw.get("exit_code")) and identity.get("candidate_manifest_sha256") == bundle.manifest_sha256
            and identity.get("build_report_sha256") == bundle.build_sha256, "Public uninstall command or pins differ")
    recovered = uninstall_object(raw, "recovery")
    require(type(recovered.get("schema_version")) is int and recovered["schema_version"] == 1
            and recovered.get("status") == "none" and "transaction_id" in recovered and recovered["transaction_id"] is None,
            "The uninstall command encountered a different pending recovery")
    removal = uninstall_object(raw, "uninstallation")
    require(removal.get("status") == status and removal.get("phase") == "complete"
            and "reason" in removal and removal["reason"] is None and type(removal.get("removed_files")) is int
            and removal["removed_files"] == count and "backup" in removal, "The uninstall command did not complete its measured removal")
    if status == "already_absent":
        require(removal["backup"] is None, "Repeated uninstall unexpectedly created a backup")
        return None
    backup = removal["backup"]
    require(isinstance(backup, str) and 0 < len(backup) <= 32767, "Missing the private removal backup identity")
    path = PureWindowsPath(backup)
    require(path.is_absolute() and ".." not in path.parts and path.parent.name.casefold() == "program-backups"
            and path.parent.parent.name.casefold() == "runtime" and TRANSACTION_ID.fullmatch(path.name),
            "Private backup does not identify a removal transaction")
    return path.name


def removal_processes(live, exe_pin):
    owner, witness = uninstall_object(live, "owner"), uninstall_object(live, "witness")
    for process in (owner, witness):
        require(process.get("executable_sha256") == exe_pin and process.get("descriptor_bound") is True
                and type(process.get("pid")) is int and 0 < process["pid"] <= 0xffffffff
                and type(process.get("port")) is int and 0 < process["port"] <= 65535
                and process.get("owned_process_reaped") is True and process.get("forced_owned_process_stop") is False
                and zero(process.get("exit_code")), "Uninstall process identity or cleanup was not verified")
    require(owner["pid"] != witness["pid"] and owner["port"] != witness["port"]
            and owner.get("exited_during_uninstall") is True and owner.get("descriptor_removed_before_cleanup") is True,
            "Uninstall did not prove a normal exit for the selected instance")
    require(witness.get("responded_after_uninstall") is True and witness.get("shutdown_http_accepted") is True
            and type(witness.get("serving_pid_after_uninstall")) is int and witness["serving_pid_after_uninstall"] == witness["pid"]
            and type(witness.get("serving_port_after_uninstall")) is int and witness["serving_port_after_uninstall"] == witness["port"],
            "The independent installed instance was not still serving")


def public_uninstall(receipt, receipt_digest, bundle):
    candidate, expected = bundle.candidate, bundle.expected
    require(type(receipt.get("schema_version")) is int and receipt["schema_version"] == 1
            and receipt.get("test_type") == "frozen_release_install" and receipt.get("scenario") == "uninstall"
            and receipt.get("scope") == "same-host disposable project directory"
            and receipt.get("case_id") == "manual_install_uninstall" and receipt.get("status") == "PASS"
            and "reason" in receipt and receipt["reason"] is None and receipt.get("prior_source") == "installed_current_release"
            and receipt.get("clean_machine_observed") is False and "fault" in receipt and receipt["fault"] is None
            and isinstance(receipt.get("run_id"), str) and re.fullmatch("[0-9a-f]{32}", receipt["run_id"]),
            "A successful independent uninstall receipt is required")
    git = uninstall_object(receipt, "git")
    require(git == candidate["git"] and git.get("dirty") is False
            and receipt.get("candidate_manifest_sha256") == bundle.manifest_sha256 and receipt.get("build_report_sha256") == bundle.build_sha256
            and receipt.get("executable_sha256") == candidate["executable"]["sha256"]
            and receipt.get("source_input_attestation") == bundle.source_input_attestation == "MATCHED",
            "Uninstall receipt refers to a different release")
    cleanup = uninstall_object(receipt, "cleanup")
    require(all(cleanup.get(key) is True for key in ("confirmed", "fixture_removed", "owned_product_processes_reaped")),
            "Uninstall fixture cleanup is unconfirmed")
    data = uninstall_object(receipt, "uninstall")
    require(data.get("sequence") == UNINSTALL_SEQUENCE and data.get("managed_before") == expected,
            "Uninstall sequence or installed input bytes differ")
    before, after = uninstall_object(data, "protected_before"), uninstall_object(data, "protected_after")
    for protected in (before, after):
        hashes = uninstall_object(protected, "sha256")
        require(protected.get("sqlite_integrity") == "ok" and type(protected.get("synthetic_rows")) is int
                and protected["synthetic_rows"] == 1 and isinstance(hashes, dict) and set(hashes) == PROTECTED_UNINSTALL_FILES
                and all(isinstance(pin, str) and re.fullmatch("[0-9a-f]{64}", pin) for pin in hashes.values()),
                "Protected uninstall state is missing or unverified")
    require(before == after, "Uninstall changed protected fixture state")
    pre, committed, live = (uninstall_object(data, key) for key in ("precommit", "committed", "live"))
    rolled_back = interrupted_removal(pre, "first_uninstall_file_backed_up", "rolled_back")
    kept = interrupted_removal(committed, "uninstall_committed_before_cleanup", "committed")
    first = {name: pin for name, pin in expected.items() if name != "bin/ai-tutor.exe"}
    require(pre.get("remaining") == first and pre.get("restored") == expected and committed.get("remaining") == {}
            and committed.get("backup") == expected, "Removal recovery differs from the pinned per-file inventory")
    removal_result(uninstall_object(data, "repeated"), "already_absent", 0, bundle)
    transaction = removal_result(uninstall_object(live, "receipt"), "removed", len(expected), bundle)
    require(len({rolled_back, kept, transaction}) == 3 and live.get("remaining") == {} and live.get("backup") == expected,
            "Live removal could not verify its own complete backup and empty managed inventory")
    removal_processes(live, candidate["executable"]["sha256"])
    checks = {}
    extra_fields = {"protected_at_interruption", "protected_after_recovery", "backup_at_interruption", "transaction_id"}
    if "inventory_refusals" in data or "backup" in pre or any(extra_fields.intersection(row) for row in (pre, committed)):
        from release_install_smoke import InstallAssertion, verify_inventory_refusals
        try:
            checks = {"v13_checks": verify_inventory_refusals(data, bundle)}
        except (InstallAssertion, ArtifactError) as error:
            raise ExportRejected(str(error)) from None
    inventory = json.dumps(expected, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("utf-8")
    return {"schema_version": 1, "kind": "public_program_uninstall", "scenario": "uninstall", "status": "PASS",
            "run_id": receipt["run_id"], "case_id": "manual_install_uninstall", "source_sha": candidate["git"]["sha"],
            "source_input_attestation": "MATCHED", "source_inputs_sha256": candidate["ui_build"]["source_inputs_sha256"],
            "candidate_manifest_sha256": bundle.manifest_sha256, "build_report_sha256": bundle.build_sha256,
            "executable_sha256": candidate["executable"]["sha256"], "ui_manifest_sha256": candidate["ui_manifest_sha256"],
            "uninstall_report_sha256": receipt_digest, "managed_inventory_sha256": hashlib.sha256(inventory).hexdigest(),
            "clean_machine_observed": False, "cleanup_confirmed": True, "protected_files_verified": len(after["sha256"]), **checks,
            "stages": [{"operation": "recover_uncommitted_removal", "status": "rolled_back",
                        "interrupted_after_files": len(expected) - len(pre["remaining"]), "restored_files": len(pre["restored"])},
                       {"operation": "recover_committed_removal", "status": "committed",
                        "remaining_files": len(committed["remaining"]), "backup_files_verified": len(committed["backup"])},
                       {"operation": "repeat_uninstall", "status": "already_absent", "removed_files": 0},
                       {"operation": "live_uninstall", "status": "removed", "removed_files": len(expected) - len(live["remaining"]),
                        "backup_files_verified": len(live["backup"]), "owned_instances_stopped": 1, "other_instances_still_serving": 1}]}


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


def export(root, directory, manifest_pin, build_pin, install_report, output, *, uninstall=False, receipt_pin=None):
    root, directory = (checked_path(path, directory=True).resolve(strict=True) for path in (root, directory))
    output = Path(os.path.abspath(output))
    # Resolve 8.3 aliases only after all existing components pass the no-reparse check.
    output = checked_path(output.parent, directory=True).resolve(strict=True) / output.name
    require(not os.path.lexists(output), "Export directory already exists")
    require(not output.is_relative_to(directory) and not directory.is_relative_to(output), "Export overlaps the candidate")
    require(not output.is_relative_to(root) or output.is_relative_to(root/"target"),
            "Export belongs outside the checkout or under target")
    receipt_path = checked_path(install_report)
    require(receipt_path.stat().st_size <= RECEIPT_LIMIT, "Installation receipt exceeds its size limit")
    bundle = matched_bundle(root, directory, manifest_pin, build_pin)
    receipt, receipt_digest = read_json(receipt_path, receipt_pin)
    public = public_uninstall(receipt, receipt_digest, bundle) if uninstall else public_receipt(receipt, receipt_digest, bundle)
    with tempfile.TemporaryDirectory(dir=output.parent) as temp_dir:
        staged = Path(temp_dir)
        dist = staged/"distributable"
        if not uninstall:
            pins = distribution_pins(bundle)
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
        public_file = staged/("public-uninstall.json" if uninstall else "public-install.json")
        public_file.write_text(json.dumps(public, indent=2, sort_keys=True)+"\n", encoding="utf-8")
        output.mkdir(mode=0o700)
        try:
            if not uninstall:
                dist.rename(output/dist.name)
            public_file.rename(output/public_file.name)  # publish the success marker last
        except BaseException:
            shutil.rmtree(output)
            raise
    return public


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("root", "bundle", "output"):
        cli.add_argument("--"+name, type=Path, required=True)
    receipts = cli.add_mutually_exclusive_group(required=True)
    for name in ("install-report", "uninstall-report"):
        receipts.add_argument("--"+name, type=Path)
    for name in ("manifest-sha256", "build-report-sha256"):
        cli.add_argument("--"+name, required=True)
    cli.add_argument("--receipt-sha256", help="independent producer hash of the selected private receipt")
    args = cli.parse_args(argv)
    try:
        public = export(args.root, args.bundle, args.manifest_sha256, args.build_report_sha256,
                        args.uninstall_report or args.install_report, args.output, uninstall=args.uninstall_report is not None, receipt_pin=args.receipt_sha256)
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
