"""Install an externally pinned release bundle in an owned disposable project."""
import argparse
from contextlib import closing
from dataclasses import dataclass
import json
import os
from pathlib import Path
import platform
import re
import shutil
import sqlite3
import subprocess
import tempfile
import uuid

from release_artifacts import (ArtifactError, check_hash, checked_path, checkout_git, hash_file,
                               read_json, safe_name, teaching_file_names, verify_candidate)
from release_acceptance import native_provenance


NATIVE = {"ai-tutor.exe", "ptz-read-probe.exe", "tutorctl.exe", "ptz-calibrate-probe.exe"}
MANAGED = {"local-speech", "local-asr", "final-asr", "local-memory", "omni-service"}
TEACHING = frozenset(teaching_file_names(Path(__file__).resolve().parents[2]))


class InstallAssertion(AssertionError):
    """A real transaction violated a specific installation expectation."""


class MissingEnvironment(Exception):
    """The host or the independent earlier release needed by this case is absent."""


def ensure(condition, message):
    if not condition:
        raise ArtifactError(message)


def product(condition, message):
    if not condition:
        raise InstallAssertion(message)


def files_under(directory):
    checked_path(directory, directory=True)
    result = {}
    for current, dirs, names in os.walk(directory, followlinks=False, onerror=raise_walk_error):
        for item in dirs:
            checked_path(Path(current) / item, directory=True)
        for item in names:
            path = checked_path(Path(current) / item)
            name = safe_name(path.relative_to(directory).as_posix())
            ensure(name.casefold() not in result, "Case-colliding files in a release tree")
            result[name.casefold()] = (name, hash_file(path))
    return dict(result.values())


def raise_walk_error(exc):
    raise exc


@dataclass
class Bundle:
    root: Path
    directory: Path
    candidate: dict
    manifest_sha256: str
    build_sha256: str
    programs: dict
    expected: dict


def verify_bundle(root, directory, manifest_pin, build_pin, *, previous=False):
    root, directory = Path(root).absolute(), Path(directory).absolute()
    manifest = directory / "candidate-manifest.json"
    build_report = directory / "release-build.json"
    exe, ui = directory / "bin/ai-tutor.exe", directory / "ui"
    record = verify_candidate(root, exe, ui, manifest, expected_manifest_sha256=manifest_pin)
    ensure(not record["git"]["dirty"] and record["git"] == checkout_git(root), "Source checkout differs from the clean UI build")
    build, observed_build = read_json(build_report, expected_hash=build_pin)
    provenance = native_provenance(build_report, build_pin, record, manifest_pin, root)
    ensure(provenance.get("sha256") == observed_build, "Native build report changed during verification")
    natives = build.get("native_files")
    ensure(isinstance(natives, dict) and set(natives) == NATIVE, "Expected all four Windows native binaries")
    observed_native = files_under(directory / "bin")
    ensure(set(observed_native) == NATIVE, "Native bundle file set differs from release-build.json")
    for name, pin in natives.items():
        check_hash(name, pin, observed_native[name])
    programs = build.get("program_files")
    ensure(isinstance(programs, dict) and programs, "Missing frozen managed program inventory")
    # Earlier frozen versions may predate the separately installed teaching assets.
    if not previous or TEACHING.intersection(programs):
        ensure(TEACHING.issubset(programs), "Incomplete frozen teaching runtime assets")
    for name in programs:
        parts = safe_name(name).split("/")
        ensure(name in TEACHING or (len(parts) == 3 and parts[0] == "bin" and parts[1] in MANAGED),
               "Unexpected managed program destination")
    actual = files_under(directory / "program-files")
    ensure(set(actual) == set(programs), "Managed program bundle file set differs from release-build.json")
    for name, pin in programs.items():
        check_hash(name, pin, actual[name])
        if name in TEACHING:
            check_hash(name, pin, hash_file(root/name))
    expected = {"bin/" + name: digest for name, digest in natives.items()}
    expected.update(programs)
    expected.update({"frontend/dist/" + name: digest for name, digest in record["files"].items()})
    expected["frontend/dist/build-manifest.json"] = record["ui_manifest_sha256"]
    return Bundle(root, directory, record, manifest_pin, observed_build, programs, expected)


def copy_checked(source, destination, pin):
    checked_path(source)
    destination.parent.mkdir(parents=True, exist_ok=True)
    ensure(not destination.exists(), "Duplicate prepared input")
    shutil.copyfile(source, destination)
    check_hash(source.name, pin, hash_file(destination))


def stage_bundle(project, label, bundle):
    destination = project / "inputs" / label
    for name, digest in bundle.expected.items():
        if name.startswith("frontend/dist/"):
            rel = Path("ui") / name.removeprefix("frontend/dist/")
        elif name in bundle.programs:
            rel = Path("program-files") / name
        else:
            rel = Path(name)
        copy_checked(bundle.directory / rel, destination / rel, digest)
    (destination / "program.json").write_text(json.dumps({"program_files": sorted(bundle.programs),
                                                          "sha256": bundle.programs}), encoding="utf-8")


def installed_files(project):
    files = {}
    for relative in ("bin", "frontend/dist"):
        directory = project / relative
        if directory.exists():
            files.update({relative+"/"+name: digest for name, digest in files_under(directory).items()})
    for relative in TEACHING:
        if (project/relative).exists():
            files[relative] = hash_file(project/relative)
    return files


def seed_protected(project, account):
    db = project / "runtime/data/simulator.sqlite3"
    db.parent.mkdir(parents=True)
    with closing(sqlite3.connect(db)) as connection:
        connection.execute("CREATE TABLE observations (learner TEXT PRIMARY KEY, note TEXT)")
        connection.execute("INSERT INTO observations VALUES (?, ?)", ("synthetic-learner", "retained across installation"))
        connection.commit()
    policy = project / "runtime/teaching-provider-policy.json"
    policy.write_bytes(b'{"protocol_version":1,"provider":"deepseek_flash","thinking":"non_thinking"}')
    credential = account / "AI Tutor/secrets/deepseek.dpapi"
    credential.parent.mkdir(parents=True)
    credential.write_bytes(b"synthetic fixture, never decrypted")
    return {"database": db, "policy": policy, "credential": credential}


def retained_snapshot(paths):
    # Integrity, logical rows and file digests cover different failure modes.
    with closing(sqlite3.connect(paths["database"].as_uri()+"?mode=ro", uri=True)) as connection:
        integrity = connection.execute("PRAGMA integrity_check").fetchall()
        rows = connection.execute("SELECT learner, note FROM observations").fetchall()
    product(integrity == [("ok",)] and rows == [("synthetic-learner", "retained across installation")],
            "Synthetic SQLite rows or integrity changed")
    return {"sqlite_integrity": "ok", "synthetic_rows": len(rows),
            "sha256": {name: hash_file(path) for name, path in paths.items()}}


def invoke_driver(powershell, root, fixture, nonce, label, locked):
    # Python, Win32 GetTempPath and Windows PowerShell can choose different
    # TEMP/TMP variables or spell the same directory with an 8.3 alias.
    # Bind the child to Python's existing system temp, never to an arbitrary
    # parent supplied as a driver argument.
    temp_root = Path(tempfile.gettempdir()).resolve(strict=True)
    ensure(fixture.parent.resolve(strict=True) == temp_root, "Driver fixture is outside the system temporary directory")
    driver = checked_path(root / "scripts/validation/release_install_driver.ps1")
    args = [str(powershell), "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", str(driver),
            "-Fixture", str(fixture), "-Nonce", nonce, "-Bundle", label]
    if locked:
        args.append("-LockSecond")
    env = {**os.environ, "TMPDIR": str(temp_root), "TEMP": str(temp_root), "TMP": str(temp_root),
           "LOCALAPPDATA": str((fixture / "synthetic local profile").resolve(strict=True))}
    result = subprocess.run(args, env=env, stdin=subprocess.DEVNULL, capture_output=True,
                            encoding="utf-8", errors="replace", timeout=180, check=False)
    if result.returncode != 0:
        detail = diagnostic_excerpt(result.stderr or result.stdout, root, fixture, nonce)
        raise ArtifactError(f"Isolated PowerShell driver exited {result.returncode} before returning a receipt. {detail}")
    try:
        data = json.loads(result.stdout.strip().splitlines()[-1])
    except (IndexError, json.JSONDecodeError) as exc:
        raise ArtifactError("Missing or malformed installation driver receipt") from exc
    ensure(data.get("schema_version") == 1 and isinstance(data.get("install"), dict)
           and data["install"].get("install_result_version") == 1 and data.get("fault_injected") is locked,
           "Unexpected installation driver contract")
    return data


def diagnostic_excerpt(message, root, fixture, nonce):
    message = re.sub(r"\x1b\[[0-?]*[ -/]*[@-~]", "", message or "No diagnostic text")
    aliases = [(str(root), "<source>"), (str(fixture), "<fixture>"), (nonce, "<fixture-id>")]
    for name in ("USERPROFILE", "HOME", "TEMP", "TMP", "TMPDIR"):
        if value := os.environ.get(name):
            aliases.append((value, "<local-directory>"))
    for value, replacement in sorted(aliases, key=lambda pair: -len(pair[0])):
        message = re.sub(re.escape(value), lambda _: replacement, message, flags=re.IGNORECASE)
    message = " ".join(message.split())
    return message if len(message) <= 1600 else message[:1050]+" ... "+message[-500:]


def exercise(current, previous, scenario, report, powershell, driver=invoke_driver):
    temp_root = Path(tempfile.gettempdir()).resolve(strict=True)
    fixture = Path(tempfile.mkdtemp(prefix="ai-tutor-release-install-", dir=temp_root))
    project = fixture / "project with spaces"
    account = fixture / "synthetic local profile"
    nonce = uuid.uuid4().hex
    try:
        (fixture / "owner.txt").write_text(nonce, encoding="ascii")
        protected = seed_protected(project, account)
        initial = retained_snapshot(protected)
        report["protected_before"] = initial
        stage_bundle(project, "current", current)

        def perform(label, locked=False):
            raw = driver(powershell, current.root, fixture, nonce, label, locked)
            row = {"bundle": label, **raw}
            report["stages"].append(row)
            product(raw.get("process_start_attempts") == 0, "Installation attempted to activate another process")
            row["protected"] = retained_snapshot(protected)
            product(row["protected"] == initial, "Installation changed protected synthetic files")
            return raw["install"]

        def check_published(install, expected):
            product(install["installation"]["status"] == "published" and install["exit_code"] == 0,
                    "Production installer did not publish the candidate")
            product(install["selected_provider"] == "deepseek_flash" and install["verification"]["status"] == "pending"
                    and "credential_file_present" in install["verification"]["completed"]
                    and "deepseek_remote_inference" in install["verification"]["pending"],
                    "Unexpected provider selection or verification evidence")
            product(installed_files(project) == expected, "Installed bytes differ from the frozen release or retained prior program inventory")

        if scenario == "upgrade":
            if not previous or previous.manifest_sha256 == current.manifest_sha256 or (
                    previous.candidate["executable"]["sha256"] == current.candidate["executable"]["sha256"] or
                    previous.candidate["git"]["sha"] == current.candidate["git"]["sha"]):
                raise MissingEnvironment("A distinct previous source revision and executable are required")
            stage_bundle(project, "previous", previous)
            check_published(perform("previous"), previous.expected)
        if scenario == "rollback":
            # Deliberately recognizable local fixture bytes are the old installation.
            # This scenario proves rollback of an injected lock, not a past-version upgrade.
            for name in [*current.expected, "frontend/dist/retired-fixture.js"]:
                path = project / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(("synthetic prior file "+name).encode("ascii"))
        before = installed_files(project)
        install = perform("current", scenario == "rollback")
        after = installed_files(project)
        report.update(installed_before=before, installed_after=after)
        if scenario == "rollback":
            product(install["exit_code"] == 1 and install["installation"]["status"] == "rolled_back"
                    and install["installation"]["phase"] == "replace" and install["verification"]["status"] == "not_run",
                    "The second target's real Windows sharing lock did not produce a mid-publish rollback")
            product(before and after == before, "Rollback did not restore every original installed byte")
        else:
            # The installer replaces the whole generated UI but updates managed
            # runtime programs individually. Older programs outside this release's
            # named destinations must survive byte-for-byte in place.
            retained = {name: before[name] for name in (previous.programs.keys()-current.programs.keys())} if previous else {}
            check_published(install, {**retained, **current.expected})
            report["prior_programs_retained_in_place"] = retained
            backup = install["installation"]["backup"]
            if scenario == "fresh":
                product(not before and backup is None, "Fresh-directory install reported pre-existing programs")
            else:
                ensure(isinstance(backup, str) and safe_name(backup).startswith("runtime/program-backups/"),
                       "Invalid backup path in installation receipt")
                expected_backup = {name: pin for name, pin in before.items() if name not in retained}
                product(files_under(project / backup) == expected_backup, "Backup differs from the replaced parts of the earlier release")
        report["protected_after"] = retained_snapshot(protected)
    finally:
        shutil.rmtree(fixture)
        report["cleanup"] = {"confirmed": not fixture.exists(), "fixture_removed": not fixture.exists()}


def previous_spec(args):
    explicit = (args.previous_root, args.previous_bundle, args.previous_manifest_sha256, args.previous_build_sha256)
    if args.previous_spec:
        ensure(not any(explicit), "Choose either a previous-release spec or the four independent previous inputs")
        spec, _ = read_json(args.previous_spec)
        ensure(set(spec) == {"root", "bundle", "manifest_sha256", "build_sha256"}, "Invalid previous release specification")
        explicit = tuple(spec[k] for k in ("root", "bundle", "manifest_sha256", "build_sha256"))
    if not any(explicit) or not all(explicit):
        raise MissingEnvironment("Provide the earlier checkout, bundle, candidate manifest digest and build report digest")
    old_root, old_bundle, old_manifest, old_build = explicit
    ensure(Path(old_root).is_absolute() and Path(old_bundle).is_absolute(), "Previous release paths must be absolute")
    if not Path(old_root).is_dir() or not Path(old_bundle).is_dir():
        raise MissingEnvironment("Previous source checkout or previous bundle is unavailable")
    return verify_bundle(old_root, old_bundle, old_manifest, old_build, previous=True)


def output_paths(root, bundle, output, report):
    output = Path(os.path.abspath(output))
    report = Path(os.path.abspath(report)) if report else output/"report.json"
    checked_path(output.parent, directory=True)
    ensure(not output.exists() and not output.is_symlink(), "Installation evidence output must be a fresh directory")
    ensure(not output.is_relative_to(bundle) and not bundle.is_relative_to(output), "Evidence output overlaps the candidate")
    ensure(not output.is_relative_to(root) or output.is_relative_to(root/"target"), "Keep evidence outside the checkout or under its target directory")
    ensure(report.parent in (output, output.parent) and not report.exists() and not report.is_symlink() and report != output,
           "Receipt must be a new output file in the case evidence directory")
    ensure(not report.is_relative_to(bundle), "Receipt overlaps the candidate")
    output.mkdir()
    return output, report


def run(args):
    root = args.root.absolute()
    directory = args.manifest.absolute().parent
    output, receipt_path = output_paths(root, directory, args.output, args.report)
    report = {"schema_version": 1, "test_type": "frozen_release_install", "scenario": args.scenario,
              "run_id": os.environ.get("AI_TUTOR_ACCEPTANCE_RUN_ID", uuid.uuid4().hex),
              "case_id": os.environ.get("AI_TUTOR_ACCEPTANCE_CASE_ID", "manual_install_"+args.scenario),
              "freeze_sha256": os.environ.get("AI_TUTOR_ACCEPTANCE_FREEZE_SHA256"),
              "candidate_manifest_sha256": args.manifest_sha256, "build_report_sha256": args.build_report_sha256,
              "executable_sha256": None, "git": None, "status": "NOT_RUN", "reason": "EXECUTOR_ERROR",
              "scope": "same-host disposable project directory", "clean_machine_observed": False,
              "prior_source": {"fresh": "empty_directory", "upgrade": "separately_frozen_release",
                               "rollback": "synthetic_old_files"}[args.scenario],
              "fault": "second_installed_executable_open_without_delete_sharing" if args.scenario == "rollback" else None,
              "stages": [], "cleanup": {"confirmed": True, "fixture_created": False}}
    code = 3
    try:
        ensure(args.manifest.absolute() == directory/"candidate-manifest.json"
               and args.build_report.absolute() == directory/"release-build.json"
               and args.ui.absolute() == directory/"ui" and args.exe.absolute() == directory/"bin/ai-tutor.exe",
               "Expected the frozen release builder layout")
        current = verify_bundle(root, directory, args.manifest_sha256, args.build_report_sha256)
        report.update(executable_sha256=current.candidate["executable"]["sha256"], git=current.candidate["git"])
        if platform.system() != "Windows" or platform.machine().casefold() not in ("amd64", "x86_64"):
            raise MissingEnvironment("Formal installation acceptance requires Windows x64")
        powershell = args.powershell or shutil.which("powershell.exe")
        if not powershell or not Path(powershell).is_file():
            raise MissingEnvironment("Windows PowerShell is required")
        prior = previous_spec(args) if args.scenario == "upgrade" else None
        if prior:
            report["previous"] = {"git": prior.candidate["git"], "executable_sha256": prior.candidate["executable"]["sha256"],
                                  "candidate_manifest_sha256": prior.manifest_sha256, "build_report_sha256": prior.build_sha256}
        report["cleanup"] = {"confirmed": False}
        try:
            exercise(current, prior, args.scenario, report, powershell)
        finally:
            # A replaced input also invalidates a failing installation observation.
            verify_bundle(root, directory, args.manifest_sha256, args.build_report_sha256)
            if prior:
                verify_bundle(prior.root, prior.directory, prior.manifest_sha256, prior.build_sha256, previous=True)
        report.update(status="PASS", reason=None, observation="Observed installed hashes, real transaction receipts and retained SQLite state")
        code = 0
    except MissingEnvironment as error:
        report.update(status="NOT_RUN", reason="ENV_REQUIRED", observation=str(error))
        code = 2
    except InstallAssertion as error:
        report.update(status="FAIL", reason="PRODUCT_ASSERTION", observation=str(error))
        code = 1
    except (OSError, ValueError, KeyError, TypeError, sqlite3.Error, subprocess.SubprocessError) as error:
        report.update(status="NOT_RUN", reason="EXECUTOR_ERROR", observation=str(error))
    with receipt_path.open("x", encoding="utf-8") as out:
        json.dump(report, out, indent=2)
        out.write("\n")
    print(json.dumps({"status": report["status"], "reason": report["reason"], "report": str(receipt_path)}))
    return code


def parser():
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("root", "exe", "ui", "manifest", "build-report", "output"):
        cli.add_argument("--"+name, type=Path, required=True)
    for name in ("manifest-sha256", "build-report-sha256"):
        cli.add_argument("--"+name, required=True)
    cli.add_argument("--scenario", choices=("fresh", "upgrade", "rollback"), required=True)
    for name in ("report", "previous-spec", "previous-root", "previous-bundle", "powershell"):
        cli.add_argument("--"+name, type=Path)
    for name in ("previous-manifest-sha256", "previous-build-sha256"):
        cli.add_argument("--"+name)
    return cli


if __name__ == "__main__":
    try:
        raise SystemExit(run(parser().parse_args()))
    except (OSError, ValueError) as exc:
        print(json.dumps({"status": "NOT_RUN", "reason": "EXECUTOR_ERROR", "observation": str(exc)}))
        raise SystemExit(3)
