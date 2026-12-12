"""Install an externally pinned release bundle in an owned disposable project."""
import argparse
from contextlib import ExitStack, closing
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import uuid

from release_artifacts import (ArtifactError, check_hash, checked_path, checkout_git, hash_file,
                               read_json, safe_name, teaching_file_names, verify_candidate)
from release_acceptance import native_provenance


PROJECT_NAME = "project with spaces 学习"
OMNI_SERVICE = frozenset("bin/omni-service/"+name for name in ("server.py", "engine.py", "contract.py", "inference_lifecycle.py", "managed_owner.py"))
OMNI_VENDOR = frozenset("bin/omni-service/vendor/"+name for name in (
    "__init__.py", "modeling_qwen2_5_omni_low_VRAM_mode.py", "source.json", "QWEN_LICENSE"))
OMNI = OMNI_SERVICE | OMNI_VENDOR
NATIVE = {"ai-tutor.exe", "ptz-read-probe.exe", "tutorctl.exe", "ptz-calibrate-probe.exe"}
TEACHING = frozenset(teaching_file_names(Path(__file__).resolve().parents[2]))
SENIOR_OPERATOR = frozenset({"scripts/senior-teacher-session.py", "scripts/validation/c_teaching_permission.py"})
PROMPT_ASSETS = TEACHING - SENIOR_OPERATOR - {"Parent-Tutor.cmd"}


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


@dataclass(frozen=True)
class InstallFixture:
    path: Path
    nonce: str
    identity: os.stat_result
    marker_identity: os.stat_result
    handles: ExitStack

    @classmethod
    def create(cls, prefix):
        parent = Path(tempfile.gettempdir()).resolve(strict=True)
        path = Path(tempfile.mkdtemp(prefix=prefix, dir=parent))
        identity = path.stat()
        nonce = uuid.uuid4().hex
        marker_path = path/"owner.txt"
        with ExitStack() as handles:
            # POSIX can immediately reuse a deleted directory's inode. Keep it
            # pinned even if the fixture is renamed, removed or recreated.
            if os.name == "posix":
                directory = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
                handles.callback(os.close, directory)
                ensure(os.path.samestat(identity, os.fstat(directory)), "Installation fixture ownership changed")
            with marker_path.open("x", encoding="ascii") as writer:
                writer.write(nonce)
            # A read-only handle permits the Windows PowerShell driver's
            # ReadAllText, while retaining the original marker's file identity.
            marker = handles.enter_context(marker_path.open("rb"))
            return cls(path, nonce, identity, os.fstat(marker.fileno()), handles.pop_all())

    def remove(self):
        try:
            path = checked_path(self.path, directory=True)
            ensure(os.path.samestat(self.identity, path.stat()), "Installation fixture ownership changed")
            with checked_path(path/"owner.txt").open("rb") as marker:
                ensure(os.path.samestat(self.marker_identity, os.fstat(marker.fileno()))
                       and marker.read(len(self.nonce)+1) == self.nonce.encode("ascii"), "Installation fixture ownership changed")
        finally:
            self.handles.close()
        shutil.rmtree(path)
        ensure(not os.path.lexists(path), "Installation fixture removal was not confirmed")


def files_under(directory, *, prefix=""):
    directory = checked_path(directory, directory=True)
    result = {}
    for current, dirs, names in os.walk(directory, followlinks=False, onerror=raise_walk_error):
        for item in dirs:
            checked_path(Path(current) / item, directory=True)
        for item in names:
            path = checked_path(Path(current) / item)
            name = path.relative_to(directory).as_posix()
            safe_name((prefix + name).removeprefix("program-files/"))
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
    source_input_attestation: str


def program_source(name):
    if name in TEACHING:
        return name
    if name in OMNI_VENDOR:
        return "scripts/"+name.removeprefix("bin/")
    parts = safe_name(name).split("/")
    folders = {"local-speech": "speech-lab", "local-asr": "speech-service", "final-asr": "final-asr",
               "local-memory": "local-memory", "omni-service": "omni-service"}
    ensure(len(parts) == 3 and parts[0] == "bin" and parts[1] in folders, "Unexpected managed program destination")
    if name == "bin/final-asr/gpu_admission.py":
        return "scripts/speech-lab/gpu_admission.py"
    return "scripts/"+folders[parts[1]]+"/"+parts[2]


def source_requires_omni_vendor(root):
    path = root/"scripts/omni-service/requirements-win32.txt"
    if not os.path.lexists(path):
        return False
    marker = "# ai-tutor-managed-omni-bundle="
    declarations = [line for line in checked_path(path).read_text(encoding="utf-8-sig").splitlines() if line.startswith(marker)]
    ensure(not declarations or declarations == [marker+"2"], "Unknown or repeated source Omni bundle version")
    return bool(declarations)


def omni_bundle_version(programs):
    if OMNI_VENDOR.issubset(programs):
        return 2
    return 1 if OMNI_SERVICE.issubset(programs) else 0


def verify_bundle(root, directory, manifest_pin, build_pin, *, previous=False):
    root, directory = Path(root).absolute(), Path(directory).absolute()
    manifest = directory / "candidate-manifest.json"
    build_report = directory / "release-build.json"
    exe, ui = directory / "bin/ai-tutor.exe", directory / "ui"
    record = verify_candidate(root, exe, ui, manifest, expected_manifest_sha256=manifest_pin)
    ensure(not record["git"]["dirty"] and record["git"] == checkout_git(root), "Source checkout differs from the clean UI build")
    build, observed_build = read_json(build_report, expected_hash=build_pin)
    provenance = native_provenance(build_report, build_pin, record, manifest_pin, root, ui=ui)
    ensure(provenance.get("sha256") == observed_build, "Native build report changed during verification")
    natives = build.get("native_files")
    ensure(isinstance(natives, dict) and set(natives) == NATIVE, "Expected all four Windows native binaries")
    observed_native = files_under(directory / "bin")
    ensure(set(observed_native) == NATIVE, "Native bundle file set differs from release-build.json")
    for name, pin in natives.items():
        check_hash(name, pin, observed_native[name])
    programs = build.get("program_files")
    ensure(isinstance(programs, dict) and programs, "Missing frozen managed program inventory")
    # The pinned source defines its package generation. The installed helper
    # pair first appeared after the three prompt/schema assets.
    teaching = frozenset(teaching_file_names(root))
    supported = (PROMPT_ASSETS, PROMPT_ASSETS | SENIOR_OPERATOR, TEACHING)
    ensure(teaching in supported or (previous and not teaching), "Unknown frozen teaching runtime inventory")
    ensure(TEACHING.intersection(programs) == teaching, "Incomplete or unexpected frozen teaching runtime assets")
    omni_names = {name for name in programs if name.startswith("bin/omni-service/")}
    if source_requires_omni_vendor(root):
        ensure(omni_names == OMNI, "Incomplete current Omni service bundle or unexpected Omni file")
    else:
        ensure(OMNI_VENDOR.isdisjoint(programs), "Vendored Omni files are absent from the pinned source's packaging contract")
        if not previous or teaching or omni_names:
            ensure(omni_names == OMNI_SERVICE, "Incomplete historical five-file Omni service or unexpected Omni file")
    for name in programs:
        program_source(name)
    actual = files_under(directory / "program-files")
    ensure(set(actual) == set(programs), "Managed program bundle file set differs from release-build.json")
    for name, pin in programs.items():
        check_hash(name, pin, actual[name])
        check_hash(name+" in source checkout", pin, hash_file(root/program_source(name)))
    expected = {"bin/" + name: digest for name, digest in natives.items()}
    expected.update(programs)
    expected.update({"frontend/dist/" + name: digest for name, digest in record["files"].items()})
    expected["frontend/dist/build-manifest.json"] = record["ui_manifest_sha256"]
    return Bundle(root, directory, record, manifest_pin, observed_build, programs, expected, provenance["source_input_attestation"])


def copy_checked(source, destination, pin):
    source = checked_path(source)
    destination.parent.mkdir(parents=True, exist_ok=True)
    parent = checked_path(destination.parent, directory=True).stat()
    try:
        target = destination.open("xb")
    except FileExistsError as error:
        raise ArtifactError("Duplicate prepared input") from error
    identity = None
    try:
        with target:
            identity = os.fstat(target.fileno())
            with source.open("rb") as original:
                shutil.copyfileobj(original, target, length=1024*1024)
        check_hash(source.name, pin, hash_file(destination))
        ensure(os.path.samestat(identity, destination.lstat()), "Prepared input ownership changed")
    except BaseException:
        # A full volume or bad digest can leave a partial file. Only unlink the
        # entry created by this call, never an existing or subsequently replaced one.
        if (identity is not None and os.path.lexists(destination)
                and os.path.samestat(parent, destination.parent.stat())
                and os.path.samestat(identity, destination.lstat())):
            destination.unlink()
        raise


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
    plan = {"program_files": sorted(bundle.programs), "sha256": bundle.programs, "omni_bundle_version": omni_bundle_version(bundle.programs),
            "native_sha256": {name: bundle.expected["bin/"+name] for name in NATIVE},
            "ui_manifest_sha256": bundle.candidate["ui_manifest_sha256"]}
    (destination / "program.json").write_text(json.dumps(plan), encoding="utf-8")


def installed_files(project):
    files = {}
    for relative in ("bin", "frontend/dist"):
        directory = project / relative
        if directory.exists():
            files.update({relative+"/"+name: digest for name, digest in files_under(directory, prefix=relative+"/").items()})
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


def read_install_receipt(stdout):
    # The public installer and the isolated driver end with one ASCII JSON line.
    # Human-readable console output before it can use a different code page.
    try:
        receipt = json.loads(stdout.rstrip().splitlines()[-1].decode("ascii"))
    except (IndexError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ArtifactError("Missing or malformed ASCII installation receipt") from exc
    ensure(isinstance(receipt, dict), "Expected an installation receipt object")
    return receipt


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
    if locked is True:
        args.append("-LockSecond")
    elif locked:
        args.extend(["-Fault", locked])
    env = {**os.environ, "TMPDIR": str(temp_root), "TEMP": str(temp_root), "TMP": str(temp_root),
           "LOCALAPPDATA": str((fixture / "synthetic local profile").resolve(strict=True))}
    if isinstance(locked, str) and locked.startswith("crash_"):
        return interrupt_driver(args, env, fixture, nonce, locked)
    result = subprocess.run(args, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=180, check=False)
    if result.returncode != 0:
        detail = diagnostic_excerpt((result.stderr or result.stdout).decode("utf-8", "backslashreplace"), root, fixture, nonce)
        raise ArtifactError(f"Isolated PowerShell driver exited {result.returncode} before returning a receipt. {detail}")
    data = read_install_receipt(result.stdout)
    ensure(data.get("schema_version") == 1 and isinstance(data.get("install"), dict)
           and data["install"].get("install_result_version") == 1 and data.get("fault_injected") is bool(locked and locked != "recover"),
           "Unexpected installation driver contract")
    return data


def interrupt_driver(args, env, fixture, nonce, fault):
    points = {"crash_staging": "copied_first_payload", "crash_backup": "old_second_executable_moved_to_backup",
              "crash_omni": "new_omni_engine_installed", "crash_restore": "old_second_executable_restored",
              "crash_committed": "committed_before_cleanup", "uninstall_replacing": "first_uninstall_file_backed_up",
              "uninstall_committed": "uninstall_committed_before_cleanup"}
    marker = fixture / ("paused-"+fault+".json")
    ensure(not marker.exists(), "Reused interruption marker")
    with subprocess.Popen(args, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
        try:
            deadline = time.monotonic()+120
            while not marker.exists():
                if process.poll() is not None or time.monotonic() >= deadline:
                    raise ArtifactError("Owned installer did not reach "+points[fault])
                time.sleep(.025)
            signal, _ = read_json(marker)
            ensure(signal == {"schema_version": 1, "nonce": nonce, "pid": process.pid, "point": points[fault],
                              "process_start_attempts": 0} and process.poll() is None,
                   "Interruption marker does not identify the paused child and transaction boundary")
            process.kill()
            process.communicate(timeout=15)
            ensure(process.returncode != 0, "Interrupted installer returned success")
            return {"schema_version": 1, "fault_injected": True, "process_start_attempts": signal["process_start_attempts"],
                    "interruption": {"point": points[fault], "owned_driver_pid": process.pid,
                                     "exit_code": process.returncode, "owned_driver_reaped": True}}
        finally:
            if process.poll() is None:
                process.kill()
                process.communicate(timeout=15)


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


def exercise(current, previous, scenario, report, powershell, driver=invoke_driver, launch_installed=False):
    owned = InstallFixture.create("ai-tutor-release-install-")
    fixture, nonce = owned.path, owned.nonce
    project = fixture / PROJECT_NAME
    account = fixture / "synthetic local profile"
    try:
        protected = seed_protected(project, account)
        initial = retained_snapshot(protected)
        report["protected_before"] = initial
        stage_bundle(fixture, "current", current)

        def perform(label, fault=False):
            raw = driver(powershell, current.root, fixture, nonce, label, fault)
            row = {"bundle": label, "operation": fault or "install", **raw}
            report["stages"].append(row)
            product(raw.get("process_start_attempts") == 0, "Installation attempted to activate another process")
            row["protected"] = retained_snapshot(protected)
            product(row["protected"] == initial, "Installation changed protected synthetic files")
            if "interruption" in raw:
                return None
            return raw["install"]

        def check_published(install, expected):
            product(install["installation"]["status"] == "published" and install["exit_code"] == 0,
                    "Production installer did not publish the candidate")
            product(install["selected_provider"] == "deepseek_flash" and install["verification"]["status"] == "pending"
                    and "credential_file_present" in install["verification"]["completed"]
                    and "deepseek_remote_inference" in install["verification"]["pending"],
                    "Unexpected provider selection or verification evidence")
            product(installed_files(project) == expected, "Installed bytes differ from the frozen release or retained prior program inventory")

        def start_installed(bundle, label):
            nonlocal initial
            if launch_installed:
                run_installed(project, bundle, report, label)
                after_boot = retained_snapshot(protected)
                product(all(after_boot["sha256"][n] == initial["sha256"][n] for n in ("credential", "policy")),
                        "Starting the installed program changed the fixture credential or policy")
                report["post_install_smokes"][-1]["protected_after_shutdown"] = after_boot
                # The product opens/migrates its SQLite database on startup. The next
                # installation transaction must preserve this new database byte-for-byte.
                initial = after_boot

        if scenario in ("upgrade", "recovery"):
            if not previous or previous.manifest_sha256 == current.manifest_sha256 or (
                    previous.candidate["executable"]["sha256"] == current.candidate["executable"]["sha256"] or
                    previous.candidate["git"]["sha"] == current.candidate["git"]["sha"]):
                raise MissingEnvironment("A distinct previous source revision and executable are required")
            stage_bundle(fixture, "previous", previous)
            check_published(perform("previous"), previous.expected)
            if scenario == "upgrade":
                start_installed(previous, "previous_before_upgrade")
                report["protected_before_update"] = initial
        if scenario == "rollback":
            # Deliberately recognizable local fixture bytes are the old installation.
            # This scenario proves rollback of an injected lock, not a past-version upgrade.
            for name in [*current.expected, "frontend/dist/retired-fixture.js"]:
                path = project / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(("synthetic prior file "+name).encode("ascii"))
        before = installed_files(project)
        if scenario == "recovery":
            exercise_recovery(perform, project, before, current, previous, report, start_installed)
            if launch_installed:
                check_live_upgrade(project, fixture, account, previous, current, report, powershell)
                final = retained_snapshot(protected)
                product(all(final["sha256"][name] == initial["sha256"][name] for name in ("policy", "credential")),
                        "Live upgrade changed fixture policy or credential bytes")
            report["installed_before"] = before
            report["installed_after"] = installed_files(project)
            report["protected_after"] = retained_snapshot(protected)
            return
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
        if scenario in ("fresh", "upgrade"):
            start_installed(current, "installed_current")
    finally:
        with owned.handles:
            processes = [stage for smoke in report.get("post_install_smokes", []) for stage in smoke["stages"]]
            if "live_upgrade" in report:
                processes += [report["live_upgrade"]["other_installation"], *report["live_upgrade"]["replacements"]]
            reaped = all(stage.get("owned_process_reaped") is True for stage in processes if "pid" in stage)
            report["cleanup"] = {"confirmed": False, "fixture_removed": False, "owned_product_processes_reaped": reaped}
            ensure(reaped, "Owned product process cleanup was not confirmed")
            owned.remove()
            report["cleanup"].update(confirmed=True, fixture_removed=True)


def run_installed(project, bundle, report, label):
    from database_compatibility_smoke import SmokeFailure as StartupFailure, isolated_environment, workstation
    from release_http_smoke import HttpClient, SmokeFailure as HttpFailure, verify_served_files

    exe = checked_path(project/"bin/ai-tutor.exe")
    expected = bundle.candidate["executable"]["sha256"]
    check_hash("installed executable before startup", expected, hash_file(exe))
    scripts = project/"scripts"
    approved = {name.removeprefix("scripts/"): pin for name, pin in bundle.programs.items() if name.startswith("scripts/")}
    ensure(not (project/"inputs").exists(), "Source checkout leaked into installed root")
    if approved:
        ensure(files_under(scripts, prefix="scripts/") == approved, "Unexpected or altered scripts in installed root")
    else:
        ensure(not scripts.exists(), "Source checkout leaked into installed root")
    observation = {"label": label, "executable_sha256": expected, "candidate_manifest_sha256": bundle.manifest_sha256,
                   "served_files": {}, "stages": []}
    report.setdefault("post_install_smokes", []).append(observation)
    try:
        with workstation(exe, project, isolated_environment(project), observation, "installed_process") as (owner, _, stage):
            verify_served_files(HttpClient(owner.port, owner.token), bundle.candidate["files"], observation["served_files"])
        product(not (project/"runtime/server.json").exists(), "Installed process retained its shutdown descriptor")
        check_hash("installed executable after shutdown", expected, hash_file(exe))
    except (StartupFailure, HttpFailure) as exc:
        raise InstallAssertion("Installed process smoke failed: "+str(exc)) from exc


def backup_names(project):
    parent = project/"runtime/program-backups"
    return {entry.name for entry in checked_path(parent, directory=True).iterdir()} if os.path.lexists(parent) else set()


def observed_managed(project, bundle):
    return {name: hash_file(checked_path(project/name)) for name in bundle.expected if os.path.lexists(project/name)}


def public_program_command(powershell, control, account, project, bundle, operation):
    command = [str(powershell), "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File",
               str(checked_path(control/"scripts/install-rust.ps1")), "-ProjectRoot", str(project)]
    if operation == "recover":
        command.append("-RecoverOnly")
    else:
        command += ["-SourceCheckout", str(bundle.root), "-BundleDirectory", str(bundle.directory),
                    "-CandidateManifestSha256", bundle.manifest_sha256, "-BuildReportSha256", bundle.build_sha256,
                    "-PythonExecutable", sys.executable]
        if operation == "uninstall":
            command.append("-UninstallProgram")
    result = subprocess.run(command, env={**os.environ, "LOCALAPPDATA": str(account)}, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=180, check=False)
    receipt = read_install_receipt(result.stdout)
    product(receipt.get("exit_code") == result.returncode, "Public program command returned inconsistent exit codes")
    return receipt


def removal_backup(project, before, value, expected):
    backup = checked_path(Path(value), directory=True).resolve(strict=True)
    parent = checked_path(project/"runtime/program-backups", directory=True).resolve(strict=True)
    product(backup.parent == parent and re.fullmatch(r"[0-9]{8}-[0-9]{6}-[0-9a-f]{32}", backup.name)
            and backup_names(project)-before == {backup.name}, "Uninstall backup is outside its own new transaction")
    observed = files_under(backup)
    product(observed == expected, "Uninstall backup differs from the complete candidate")
    return observed


def check_live_uninstall(bundle, control, fixture, account, powershell, live):
    from database_compatibility_smoke import OwnedWorkstation, SmokeFailure, isolated_environment

    project, witness_root = fixture/"live project", fixture/"other live project"
    for root in (project, witness_root):
        receipt = public_program_command(powershell, control, account, root, bundle, "install")
        product(receipt["exit_code"] == 0 and observed_managed(root, bundle) == bundle.expected, "Live fixture installation failed")
    exe = "bin/ai-tutor.exe"
    live["witness"] = {"executable_sha256": hash_file(witness_root/exe)}
    live["owner"] = {"executable_sha256": hash_file(project/exe)}
    witness = OwnedWorkstation(witness_root/exe, witness_root, isolated_environment(witness_root), live["witness"])
    try:
        witness.ready()
        owner = OwnedWorkstation(project/exe, project, isolated_environment(project), live["owner"])
        try:
            owner.ready()
            before = backup_names(project)
            receipt = public_program_command(powershell, control, account, project, bundle, "uninstall")
            action = receipt["uninstallation"]
            live["receipt"] = receipt
            product(receipt["exit_code"] == 0 and action["status"] == "removed" and action["removed_files"] == len(bundle.expected),
                    "Live uninstall did not remove the pinned release")
            product(owner.process.poll() == 0 and not owner.descriptor.exists(), "Uninstaller did not normally stop its own target")
            live["owner"].update(exited_during_uninstall=True, descriptor_removed_before_cleanup=True)
            live["remaining"] = observed_managed(project, bundle)
            product(not live["remaining"], "A managed file remains in the live project")
            live["backup"] = removal_backup(project, before, action["backup"], bundle.expected)
            witness.call("GET", "/api/state")
            info = json.loads(witness.descriptor.read_bytes())
            product(witness.process.poll() is None and info["pid"] == witness.process.pid != owner.process.pid
                    and info["port"] == witness.port != owner.port, "Uninstall affected the independent running instance")
            live["witness"].update(responded_after_uninstall=True, serving_pid_after_uninstall=info["pid"],
                                   serving_port_after_uninstall=info["port"])
        finally:
            owner.stop()
    except SmokeFailure as exc:
        raise InstallAssertion("Live uninstall process check failed: "+str(exc)) from exc
    finally:
        witness.stop()
    product(all(s["owned_process_reaped"] and not s["forced_owned_process_stop"] and s["exit_code"] == 0
                for s in (live["witness"], live["owner"])) and live["witness"]["shutdown_http_accepted"],
            "Live uninstall process cleanup was incomplete")


REFUSAL_TARGET = "bin/tutorctl.exe"
MODIFIED_PROGRAM = b"changed synthetic managed program\n"
REMOVAL_PROTECTED = {"database", "policy", "credential", "unknown_bin", "unknown_ui", "model", "log", "prior_backup"}
TRANSACTION_ID = re.compile(r"[0-9]{8}-[0-9]{6}-[0-9a-f]{32}")


def matches_protected(snapshot, baseline):
    return (isinstance(snapshot, dict) and type(snapshot.get("synthetic_rows")) is int
            and snapshot == baseline)


def check_refusal(row, expected, bundle, protected):
    ensure(isinstance(row, dict) and row.get("target") == REFUSAL_TARGET and row.get("before") == row.get("after") == expected,
           "Inventory refusal did not preserve the measured managed files")
    receipt = row.get("receipt")
    ensure(isinstance(receipt, dict) and type(receipt.get("exit_code")) is int and receipt["exit_code"] == 1
           and type(receipt.get("uninstall_result_version")) is int and receipt["uninstall_result_version"] == 1,
           "Inventory refusal lacks the failed public uninstall receipt")
    pins, action, recovery = (receipt.get(key) for key in ("bundle", "uninstallation", "recovery"))
    ensure(isinstance(pins, dict) and pins.get("candidate_manifest_sha256") == bundle.manifest_sha256
           and pins.get("build_report_sha256") == bundle.build_sha256
           and isinstance(action, dict) and action.get("status") == "not_removed" and action.get("phase") == "preflight"
           and action.get("reason") == "inventory_mismatch" and type(action.get("removed_files")) is int
           and action["removed_files"] == 0 and "backup" in action and action["backup"] is None
           and isinstance(recovery, dict) and type(recovery.get("schema_version")) is int and recovery["schema_version"] == 1
           and recovery.get("status") == "none" and "transaction_id" in recovery and recovery["transaction_id"] is None,
           "Inventory refusal did not reject the selected program before removal")
    ensure(row.get("backup_names_before") == row.get("backup_names_after") == ["older-backup"]
           and row.get("active_journals") == [] and matches_protected(row.get("protected"), protected),
           "Inventory refusal changed a backup, journal, or protected fixture")


def verify_inventory_refusals(data, bundle):
    """Validate the additional v1.3 private evidence before granting coverage."""
    ensure(isinstance(data, dict), "Missing uninstall evidence")
    protected = data.get("protected_before")
    ensure(isinstance(protected, dict) and protected.get("sqlite_integrity") == "ok"
           and type(protected.get("synthetic_rows")) is int and protected["synthetic_rows"] == 1
           and matches_protected(data.get("protected_after"), protected), "Unverified protected SQLite state")
    hashes = protected.get("sha256")
    ensure(isinstance(hashes, dict) and hashes.keys() == REMOVAL_PROTECTED and
           all(isinstance(pin, str) and re.fullmatch("[0-9a-f]{64}", pin) for pin in hashes.values()),
           "Missing protected file digests")
    refusals = data.get("inventory_refusals")
    ensure(isinstance(refusals, dict) and set(refusals) == {"missing", "modified"}, "Missing inventory refusal cases")
    missing = dict(bundle.expected)
    original = missing.pop(REFUSAL_TARGET)
    modified_pin = hashlib.sha256(MODIFIED_PROGRAM).hexdigest()
    ensure(original != modified_pin, "Modified program matches the frozen candidate")
    check_refusal(refusals["missing"], missing, bundle, protected)
    check_refusal(refusals["modified"], {**missing, REFUSAL_TARGET: modified_pin}, bundle, protected)
    first_file = "bin/ai-tutor.exe"
    ids = set()
    for label in ("precommit", "committed"):
        row = data.get(label)
        ensure(isinstance(row, dict) and matches_protected(row.get("protected_at_interruption"), protected)
               and matches_protected(row.get("protected_after_recovery"), protected),
               "Missing or changed protected files at an interruption checkpoint")
        recovery = row.get("recovery")
        tid = row.get("transaction_id")
        ensure(isinstance(recovery, dict) and isinstance(tid, str) and TRANSACTION_ID.fullmatch(tid)
               and tid == recovery.get("transaction_id") and tid not in ids, "Removal journal and recovery identities differ")
        ids.add(tid)
        is_precommit = label == "precommit"
        backup = {first_file: bundle.expected[first_file]} if is_precommit else bundle.expected
        remaining = {name: pin for name, pin in bundle.expected.items() if name not in backup}
        ensure(row.get("backup_at_interruption") == backup and row.get("backup") == ({} if is_precommit else bundle.expected)
               and row.get("remaining") == remaining and recovery.get("status") == ("rolled_back" if is_precommit else "committed") and
               row.get("restored" if is_precommit else "backup") == bundle.expected, "Removal interruption file maps differ")
    return {"inventory_refusals_verified": 2, "interruption_backups_verified": 2,
            "protected_checkpoints_verified": 6, "protected_files_per_checkpoint": len(hashes)}


def exercise_inventory_refusals(project, account, bundle, powershell, control, protected, obs):
    target = checked_path(project/REFUSAL_TARGET)
    source = checked_path(bundle.directory/REFUSAL_TARGET)
    cases = obs["inventory_refusals"] = {}
    for damage in ("missing", "modified"):
        if damage == "missing":
            target.unlink()
        else:
            target.write_bytes(MODIFIED_PROGRAM)
        row = cases[damage] = {"target": REFUSAL_TARGET, "before": observed_managed(project, bundle),
                               "backup_names_before": sorted(backup_names(project))}
        row["receipt"] = public_program_command(powershell, control, account, project, bundle, "uninstall")
        row.update(after=observed_managed(project, bundle), backup_names_after=sorted(backup_names(project)),
                   active_journals=sorted(path.name for path in (project/"runtime/program-install-journals").iterdir()),
                   protected=retained_snapshot(protected))
        expected = dict(bundle.expected)
        if damage == "missing":
            del expected[REFUSAL_TARGET]
        else:
            expected[REFUSAL_TARGET] = hashlib.sha256(MODIFIED_PROGRAM).hexdigest()
        try:
            check_refusal(row, expected, bundle, obs["protected_before"])
        except ArtifactError as error:
            raise InstallAssertion(str(error)) from error
        # Restore only the fixture-owned target and re-check the original package.
        shutil.copyfile(source, target)
        product(observed_managed(project, bundle) == bundle.expected, "Could not restore the candidate between refusal cases")


def interrupted_removal_backup(project, phase, bundle):
    journals = list(checked_path(project/"runtime/program-install-journals", directory=True).iterdir())
    product(len(journals) == 1, "Interrupted removal did not leave one active journal")
    journal = checked_path(journals[0], directory=True)
    match = re.fullmatch(r"v1-(.+)[.]"+phase, journal.name)
    product(match is not None and TRANSACTION_ID.fullmatch(match[1]), "Uninstall journal has the wrong transaction phase")
    plan, _ = read_json(journal/"plan.json")
    entries = plan.get("entries")
    product(plan.get("transaction_id") == match[1] and isinstance(entries, list) and len(entries) == len(bundle.expected)
            and all(isinstance(entry, dict) and entry.get("remove") is True and entry.get("ui_tree") is False
                    and "new" in entry and entry["new"] is None for entry in entries)
            and {e.get("relative"): e.get("old") for e in entries} == bundle.expected,
            "Interrupted removal journal does not match the frozen per-file inventory")
    return match[1], files_under(project/"runtime/program-backups"/match[1])


def exercise_uninstall(bundle, report, powershell, *, control=None, launch_installed=True):
    control = control or bundle.root
    owned = InstallFixture.create("ai-tutor-release-uninstall-")
    fixture, nonce = owned.path, owned.nonce
    project, account = fixture/"cold project", fixture/"synthetic profile"
    sequence = []
    obs = report["uninstall"] = {"sequence": sequence}
    try:
        protected = seed_protected(project, account)
        installed = public_program_command(powershell, control, account, project, bundle, "install")
        obs["managed_before"] = observed_managed(project, bundle)
        product(installed["exit_code"] == 0 and obs["managed_before"] == bundle.expected, "Uninstall fixture installation failed")
        sequence.append("installed")
        for label, name in {"unknown_bin": "bin/local-speech/user-extension.py", "unknown_ui": "frontend/dist/user-note.txt",
                            "model": "models/user-local/weights.bin", "log": "runtime/logs/user.log",
                            "prior_backup": "runtime/program-backups/older-backup/user-file"}.items():
            dest = project/name
            dest.parent.mkdir(parents=True, exist_ok=True)
            with dest.open("xb") as handle:
                handle.write(("retained synthetic "+label).encode("ascii"))
            protected[label] = dest
        obs["protected_before"] = retained_snapshot(protected)
        exercise_inventory_refusals(project, account, bundle, powershell, control, protected, obs)
        (fixture/"uninstall-input.json").write_text(json.dumps({"bundle": str(bundle.directory), "checkout": str(bundle.root),
            "manifest": bundle.manifest_sha256, "build": bundle.build_sha256, "python": sys.executable}), encoding="utf-8")
        env = {**os.environ, "LOCALAPPDATA": str(account), "TMP": str(fixture.parent), "TEMP": str(fixture.parent), "TMPDIR": str(fixture.parent)}
        for label, fault, phase, recovered in (("precommit", "uninstall_replacing", "replacing", "rolled_back"),
                                              ("committed", "uninstall_committed", "committed", "committed")):
            before = backup_names(project)
            command = [str(powershell), "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File",
                       str(checked_path(control/"scripts/test-install-rust.ps1")), "-Fixture", str(fixture), "-Nonce", nonce,
                       "-PauseUninstall", fault]
            row = obs[label] = {"interruption": interrupt_driver(command, env, fixture, nonce, fault)["interruption"],
                                "remaining": observed_managed(project, bundle)}
            expected = {k: v for k, v in bundle.expected.items() if k != "bin/ai-tutor.exe"} if phase == "replacing" else {}
            row["transaction_id"], row["backup_at_interruption"] = interrupted_removal_backup(project, phase, bundle)
            row["protected_at_interruption"] = retained_snapshot(protected)
            expected_backup = {name: pin for name, pin in bundle.expected.items() if name not in expected}
            product(row["remaining"] == expected and row["backup_at_interruption"] == expected_backup
                    and row["protected_at_interruption"] == obs["protected_before"], "Uninstall stopped outside its declared file boundary")
            sequence.append("interrupted_"+phase)
            receipt = public_program_command(powershell, control, account, project, bundle, "recover")
            row["recovery"] = receipt["recovery"]
            tid = row["recovery"]["transaction_id"]
            product(receipt["exit_code"] == 0 and row["recovery"]["status"] == recovered and tid == row["transaction_id"],
                    "Uninstall recovery decision or transaction identity differs")
            product(not any((project/"runtime/program-install-journals").iterdir()),
                    "Uninstall recovery left an active transaction")
            if phase == "replacing":
                row["restored"] = observed_managed(project, bundle)
                backup = project/"runtime/program-backups"/tid
                row["backup"] = files_under(backup) if os.path.lexists(backup) else {}
                product(row["restored"] == bundle.expected and row["backup"] == {},
                        "Interrupted removal did not return every backed-up file to the installation")
                sequence.append("recovered_rollback")
            else:
                row["backup"] = removal_backup(project, before, project/"runtime/program-backups"/tid, bundle.expected)
                product(not observed_managed(project, bundle), "Committed removal restored a released program")
                sequence.append("recovered_commit")
            row["protected_after_recovery"] = retained_snapshot(protected)
            product(row["protected_after_recovery"] == obs["protected_before"], "Uninstall recovery changed protected data")
        before = backup_names(project)
        obs["repeated"] = public_program_command(powershell, control, account, project, bundle, "uninstall")
        repeated = obs["repeated"]["uninstallation"]
        product(obs["repeated"]["exit_code"] == 0 and repeated["status"] == "already_absent" and
                repeated["removed_files"] == 0 and repeated["backup"] is None and before == backup_names(project),
                "Repeated removal did not leave the existing backups untouched")
        sequence.append("already_absent")
        obs["protected_after"] = retained_snapshot(protected)
        product(obs["protected_before"] == obs["protected_after"], "Removal changed protected files")
        verify_inventory_refusals(obs, bundle)
        if launch_installed:
            obs["live"] = {}
            check_live_uninstall(bundle, control, fixture, account, powershell, obs["live"])
            sequence.append("live_removed")
    finally:
        with owned.handles:
            live = obs.get("live", {})
            reaped = all(stage.get("owned_process_reaped") is True for key in ("owner", "witness")
                         if (stage := live.get(key, {})) and "pid" in stage)
            report["cleanup"] = {"confirmed": False, "fixture_removed": False, "owned_product_processes_reaped": reaped}
            ensure(reaped, "Uninstall process cleanup was not confirmed")
            owned.remove()
            report["cleanup"].update(confirmed=True, fixture_removed=True)


def verify_live_install_files(project, current, outgoing, incoming, receipt, backups_before):
    """Verify published programs, the complete UI, and the outgoing bytes retired into this backup."""
    plan = receipt["bundle"]
    product(plan["candidate_manifest_sha256"] == incoming.manifest_sha256 and plan["build_report_sha256"] == incoming.build_sha256
            and plan["git"] == incoming.candidate["git"], "Live installation receipt identifies a different release")
    retired_programs = current.programs.keys() - incoming.programs.keys()
    declared = plan.get("retired_managed_destinations")
    product(isinstance(declared, list) and all(isinstance(name, str) for name in declared)
            and sorted(declared) == sorted(retired_programs), "Installer declared an incorrect set of retired programs")

    ui = "frontend/dist/"
    incoming_ui = {name[len(ui):]: pin for name, pin in incoming.expected.items() if name.startswith(ui)}
    product(files_under(project/"frontend/dist") == incoming_ui, "Live installation has an incorrect UI inventory or digest")
    for name, pin in incoming.expected.items():
        if not name.startswith(ui):
            product(hash_file(project/name) == pin, "Live update published incorrect bytes for "+name)
    retired_ui = {name for name in outgoing.expected.keys() - incoming.expected.keys() if name.startswith(ui)}

    value = receipt["installation"]["backup"]
    product(isinstance(value, str) and Path(value).is_absolute(), "Live installation did not identify its backup")
    backup = checked_path(Path(value), directory=True).resolve(strict=True)
    parent = checked_path(project/"runtime/program-backups", directory=True).resolve(strict=True)
    product(backup.parent == parent and re.fullmatch(r"[0-9]{8}-[0-9]{6}-[0-9a-f]{32}", backup.name),
            "Live installation backup is outside this project's transaction backups")
    product(backup_names(project) - backups_before == {backup.name}, "Receipt does not identify this replacement's new backup")
    retired_pins = {}
    for name in sorted(retired_programs | retired_ui):
        product(not os.path.lexists(project/name), "Retired file remains installed: "+name)
        product(name in outgoing.expected and (backup/name).is_file(), "Outgoing file is missing from its transaction backup: "+name)
        observed = hash_file(backup/name)
        product(observed == outgoing.expected[name], "Retired backup differs from the outgoing release: "+name)
        retired_pins[name] = observed
    return {"managed_files_verified": len(incoming.expected),
            "retired_program_backup_sha256": {name: retired_pins[name] for name in sorted(retired_programs)},
            "retired_ui_backup_sha256": {name: retired_pins[name] for name in sorted(retired_ui)}}


def check_live_upgrade(project, fixture, account, previous, current, report, powershell):
    from database_compatibility_smoke import OwnedWorkstation, SmokeFailure, isolated_environment

    # A second, genuinely running installation has the same exe name and its
    # own descriptor. Keep this witness alive through both public transactions.
    other_root = fixture/"separate running installation"
    for name, pin in current.expected.items():
        copy_checked(project/name, other_root/name, pin)
    witness = {"executable_sha256": current.candidate["executable"]["sha256"]}
    report["live_upgrade"] = {"other_installation": witness, "replacements": []}
    other = OwnedWorkstation(other_root/"bin/ai-tutor.exe", other_root, isolated_environment(other_root), witness)
    try:
        other.ready()
        for outgoing, incoming in ((current, previous), (previous, current)):
            exe = project/"bin/ai-tutor.exe"
            check_hash("running installation", outgoing.expected["bin/ai-tutor.exe"], hash_file(exe))
            observation = {"old_executable_sha256": outgoing.expected["bin/ai-tutor.exe"],
                           "new_executable_sha256": incoming.expected["bin/ai-tutor.exe"]}
            report["live_upgrade"]["replacements"].append(observation)
            owner = OwnedWorkstation(exe, project, isolated_environment(project), observation)
            try:
                owner.ready()
                argv = [str(powershell), "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File",
                        str(current.root/"scripts/install-rust.ps1"), "-ProjectRoot", str(project), "-SourceCheckout", str(incoming.root),
                        "-BundleDirectory", str(incoming.directory), "-CandidateManifestSha256", incoming.manifest_sha256,
                        "-BuildReportSha256", incoming.build_sha256, "-PythonExecutable", sys.executable]
                backups_before = backup_names(project)
                child = subprocess.run(argv, env={**os.environ, "LOCALAPPDATA": str(account)}, stdin=subprocess.DEVNULL,
                                       capture_output=True, timeout=180, check=False)
                receipt = read_install_receipt(child.stdout)
                phase = receipt["installation"]["phase"]
                observation["installation"] = {"phase": phase, "status": receipt["installation"]["status"], "exit_code": child.returncode}
                product(child.returncode == receipt["exit_code"] == 0 and receipt["installation"]["status"] == "published",
                        "The live public bundle installation failed at "+phase)
                product(owner.process.poll() == 0 and not owner.descriptor.exists(), "Previous installation did not finish a normal stop")
                observation["exited_during_install"] = True
                observation.update(verify_live_install_files(project, current, outgoing, incoming, receipt, backups_before))
                other.call("GET", "/api/state")
                descriptor = json.loads(other.descriptor.read_bytes())
                product(other.process.poll() is None and descriptor["pid"] == other.process.pid and other.process.pid != owner.process.pid,
                        "Installer stopped or replaced the other running instance")
                observation["other_pid_still_serving"] = other.process.pid
            finally:
                owner.stop()
    except SmokeFailure as exc:
        raise InstallAssertion("Live installed process check failed: "+str(exc)) from exc
    finally:
        other.stop()
    product(witness.get("shutdown_http_accepted") and witness.get("exit_code") == 0 and not witness.get("forced_owned_process_stop"),
            "The independent witness did not close normally after the test")


def exercise_recovery(perform, project, before, current, previous, report, start_installed):
    for fault, phase, status in (("install_lease", "lock", "not_published"), ("service_lease", "normal_stop", "not_published"),
                                 ("checksum", "staging", "not_published"), ("disk_full", "staging", "not_published"),
                                 ("disk_replace", "replace", "rolled_back")):
        result = perform("current", fault)
        product(result["exit_code"] == 1 and result["installation"]["phase"] == phase
                and result["installation"]["status"] == status and result["verification"]["status"] == "not_run",
                "Unexpected failure boundary for "+fault)
        if fault in ("checksum", "disk_full"):
            product(("checksum" if fault == "checksum" else "disk full") in result["installation"]["detail"].lower(),
                    "Installer did not observe the requested staging fault")
        product(installed_files(project) == before, "Prior program changed after "+fault)

    def recover(expected):
        result = perform("current", "recover")
        event = result["recovery"]
        product(result["exit_code"] == 0 and result["installation"]["status"] == "recovered" and
                event["schema_version"] == 1 and event["status"] == expected and result["verification"]["status"] == "not_run",
                "Unexpected recovery receipt for "+expected)
        return event["transaction_id"]

    perform("current", "crash_staging")
    recover("staging_discarded")
    product(installed_files(project) == before, "Interrupted staging modified the old installation")

    perform("current", "crash_backup")
    partial = installed_files(project)
    product("bin/ptz-read-probe.exe" not in partial and partial.get("bin/ai-tutor.exe") == current.expected["bin/ai-tutor.exe"],
            "Interruption did not occur between real native target renames")
    blocked = perform("current", "recover_locked")
    product(blocked["exit_code"] == 1 and blocked["recovery"]["status"] == "blocked" and
            blocked["installation"]["phase"] == "recovery" and installed_files(project) == partial,
            "Recovery crossed a live project service lease")
    perform("current", "crash_restore")
    recover("rolled_back")
    product(installed_files(project) == before, "Restarted rollback did not restore every earlier installed byte")

    perform("current", "crash_omni")
    product(hash_file(project/"bin/omni-service/engine.py") == current.programs["bin/omni-service/engine.py"],
            "New Omni program bytes were not present at the interruption")
    recover("rolled_back")
    product(installed_files(project) == before, "Recovery from an interrupted Omni update left mixed program bytes")
    product(recover("none") is None, "Repeated recovery found a second transaction")
    start_installed(previous, "recovered_previous")
    perform("current", "crash_committed")
    committed_id = recover("committed")
    product(isinstance(committed_id, str) and re.fullmatch(r"[0-9]{8}-[0-9]{6}-[0-9a-f]{32}", committed_id),
            "Missing committed transaction identity")
    retained = {name: before[name] for name in previous.programs.keys()-current.programs.keys()}
    report["prior_programs_retained_in_place"] = retained
    old_backup = files_under(project/"runtime/program-backups"/committed_id)
    product(old_backup == {name: pin for name, pin in before.items() if name not in retained},
            "Commit recovery lost previous-version backup bytes")
    product(installed_files(project) == {**retained, **current.expected}, "Commit recovery rolled back a completed candidate")
    product(not any((project/"runtime/program-install-journals").iterdir()), "Recovery left an active transaction")
    report["committed_backup"] = old_backup
    report["managed_programs_installed"] = len(current.programs)
    report["omni_installed"] = {name: hash_file(project/name) for name in sorted(OMNI)}
    report["teaching_installed"] = {name: hash_file(project/name) for name in sorted(TEACHING.intersection(current.programs))}
    start_installed(current, "committed_current")


def canonical_project_path(path):
    """Resolve a real, checked ancestor before appending an as-yet missing directory."""
    path = Path(os.path.abspath(path))
    ancestor = path
    while not os.path.lexists(ancestor) and ancestor != ancestor.parent:
        ancestor = ancestor.parent
    verified = checked_path(ancestor, directory=True).resolve(strict=True)
    return verified/path.relative_to(ancestor)


def bundle_install_plan(argv):
    cli = argparse.ArgumentParser(description="Validate independent bundle pins and emit a program-only install plan.")
    for name in ("root", "bundle", "install-root"):
        cli.add_argument("--"+name, type=Path, required=True)
    for name in ("manifest-sha256", "build-report-sha256"):
        cli.add_argument("--"+name, required=True)
    args = cli.parse_args(argv)
    root = checked_path(args.root, directory=True).resolve(strict=True)
    bundle = checked_path(args.bundle, directory=True).resolve(strict=True)
    target = canonical_project_path(args.install_root)
    for source in (root, bundle):
        ensure(not target.is_relative_to(source) and not source.is_relative_to(target),
               "Installation root must be independent of the bundle and source checkout")
    historical = not (root/"scripts/teaching-runtime-files.txt").exists()
    release = verify_bundle(root, bundle, args.manifest_sha256, args.build_report_sha256, previous=historical)
    files = [{"Source": "bin/"+name, "Relative": "bin/"+name, "Hash": release.expected["bin/"+name]}
             for name in sorted(NATIVE)]
    files.extend({"Source": "program-files/"+name, "Relative": name, "Hash": pin}
                 for name, pin in sorted(release.programs.items()))
    files.append({"Source": "ui", "Relative": "frontend/dist", "UiTree": True, "Hash": release.candidate["ui_manifest_sha256"]})
    return {"schema_version": 1, "manifest_sha256": release.manifest_sha256, "build_sha256": release.build_sha256,
            "source_input_attestation": release.source_input_attestation, "git": release.candidate["git"],
            "historical_inventory": historical, "omni_bundle_version": omni_bundle_version(release.programs),
            "programs": sorted(release.programs), "files": files}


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
    root = checked_path(root, directory=True).resolve(strict=True)
    bundle = checked_path(bundle, directory=True).resolve(strict=True)
    output = Path(os.path.abspath(output))
    ensure(not os.path.lexists(output), "Installation evidence output must be a fresh directory")
    output = checked_path(output.parent, directory=True).resolve(strict=True)/output.name
    report = Path(os.path.abspath(report)) if report else output/"report.json"
    ensure(not os.path.lexists(report), "Receipt must be a new output file in the case evidence directory")
    report = canonical_project_path(report.parent)/report.name
    ensure(not output.is_relative_to(bundle) and not bundle.is_relative_to(output), "Evidence output overlaps the candidate")
    ensure(not output.is_relative_to(root) or output.is_relative_to(root/"target"), "Keep evidence outside the checkout or under its target directory")
    ensure(report.parent in (output, output.parent) and report != output,
           "Receipt must be a new output file in the case evidence directory")
    ensure(not report.is_relative_to(bundle), "Receipt overlaps the candidate")
    ensure(not report.is_relative_to(root) or report.is_relative_to(root/"target"), "Keep the receipt outside the checkout or under its target directory")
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
                               "rollback": "synthetic_old_files", "recovery": "separately_frozen_release",
                               "uninstall": "installed_current_release"}[args.scenario],
              "fault": "second_installed_executable_open_without_delete_sharing" if args.scenario == "rollback" else None,
              "stages": [], "cleanup": {"confirmed": True, "fixture_created": False}}
    code = 3
    try:
        ensure(args.manifest.absolute() == directory/"candidate-manifest.json"
               and args.build_report.absolute() == directory/"release-build.json"
               and args.ui.absolute() == directory/"ui" and args.exe.absolute() == directory/"bin/ai-tutor.exe",
               "Expected the frozen release builder layout")
        current = verify_bundle(root, directory, args.manifest_sha256, args.build_report_sha256)
        report.update(executable_sha256=current.candidate["executable"]["sha256"], git=current.candidate["git"],
                      source_input_attestation=current.source_input_attestation)
        if platform.system() != "Windows" or platform.machine().casefold() not in ("amd64", "x86_64"):
            raise MissingEnvironment("Formal installation acceptance requires Windows x64")
        powershell = args.powershell or shutil.which("powershell.exe")
        if not powershell or not Path(powershell).is_file():
            raise MissingEnvironment("Windows PowerShell is required")
        prior = previous_spec(args) if args.scenario in ("upgrade", "recovery") else None
        if prior:
            report["previous"] = {"git": prior.candidate["git"], "executable_sha256": prior.candidate["executable"]["sha256"],
                                  "candidate_manifest_sha256": prior.manifest_sha256, "build_report_sha256": prior.build_sha256}
        report["cleanup"] = {"confirmed": False}
        try:
            if args.scenario == "uninstall":
                exercise_uninstall(current, report, powershell)
            else:
                exercise(current, prior, args.scenario, report, powershell, launch_installed=args.scenario != "rollback")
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
    cli.add_argument("--scenario", choices=("fresh", "upgrade", "rollback", "recovery", "uninstall"), required=True)
    for name in ("report", "previous-spec", "previous-root", "previous-bundle", "powershell"):
        cli.add_argument("--"+name, type=Path)
    for name in ("previous-manifest-sha256", "previous-build-sha256"):
        cli.add_argument("--"+name)
    return cli


if __name__ == "__main__":
    try:
        if sys.argv[1:2] == ["plan"]:
            print(json.dumps(bundle_install_plan(sys.argv[2:])))
            raise SystemExit(0)
        raise SystemExit(run(parser().parse_args()))
    except (OSError, ValueError) as exc:
        print(json.dumps({"status": "NOT_RUN", "reason": "EXECUTOR_ERROR", "observation": str(exc)}))
        raise SystemExit(3)
