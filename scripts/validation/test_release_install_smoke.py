import contextlib
import copy
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
import uuid
from unittest.mock import patch

import release_artifacts as artifacts
import release_install_smoke as smoke


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
POWERSHELL = shutil.which("powershell") or shutil.which("pwsh")


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data if isinstance(data, bytes) else (json.dumps(data)+"\n").encode("utf-8"))


def synthetic_bundle(base, version, program_names, extra_ui=(), *, previous=False, legacy_five=False, prior_teaching=False):
    root, bundle = base/"source checkout", base/"candidate bundle"
    if not previous:
        program_names = sorted(set(program_names) | smoke.TEACHING | (smoke.OMNI_SERVICE if legacy_five else smoke.OMNI))
    if prior_teaching:
        teaching = smoke.PROMPT_ASSETS
        program_names = sorted(set(program_names) | teaching | smoke.OMNI_SERVICE)
    payload = version.encode("ascii")
    whale = b"synthetic companion "+payload
    write(root/"models/companion/whale-child.glb", whale)
    write(root/"models/companion/whale-child.json", {
        "schema_version": 1, "file": "models/companion/whale-child.glb",
        "file_sha256": hashlib.sha256(whale).hexdigest(), "textures": []})
    write(root/"frontend/index.html", b"synthetic candidate "+payload)
    for name in extra_ui:
        write(root/"frontend"/name, b"synthetic previous UI "+payload)
    write(root/"frontend/release_assets.json", {"schema_version": 1, "static": ["index.html", *extra_ui],
          "vendor_sha256": {}, "generated": ["tutor_ui.js", "tutor_ui_bg.wasm"], "companion": ["whale-child.glb"]})
    scripts = ["scripts/install-rust.ps1", "scripts/validation/release_install_driver.ps1", "scripts/build-release-candidate.ps1"]
    if prior_teaching:
        write(root/"scripts/teaching-runtime-files.txt", ("\n".join(sorted(teaching))+"\n").encode("utf-8"))
        scripts.extend(teaching)
    if not previous:
        scripts.extend(["scripts/teaching-runtime-files.txt", *smoke.TEACHING])
        if not legacy_five:
            scripts.append("scripts/omni-service/requirements-win32.txt")
        else:
            write(root/"scripts/omni-service/requirements-win32.txt", b"torch==2.7.1+cu128\n")
    for name in scripts:
        target = root/name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT/name, target)
    for name in program_names:
        if name in smoke.OMNI_VENDOR:
            source = smoke.program_source(name)
            write(root/source, (ROOT/source).read_bytes())
        elif name not in smoke.TEACHING:
            source = smoke.program_source(name)
            write(root/source, b"synthetic managed program "+payload+source.encode("ascii"))
    git = ["git", "-C", str(root), "-c", "user.name=Synthetic fixture", "-c", "user.email=fixture@example.invalid",
           "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"]
    for command in (["init", "-q"], ["config", "core.autocrlf", "false"], ["add", "."], ["commit", "-qm", version]):
        subprocess.run(git+command, check=True, capture_output=True)
    source = artifacts.checkout_git(root)
    ui = bundle/"ui"
    for name, spec in artifacts.asset_contract(root).items():
        data = ((root/spec.source).read_bytes() if spec.source else
                artifacts.WASM_HEADER if name.endswith(".wasm") else b"// synthetic bindings")
        write(ui/name, data)
    write(ui/"build-manifest.json", {"schema_version": 1, "git": source, "wasm_bindgen_version": artifacts.BINDGEN_VERSION,
                                    "files": smoke.files_under(ui)})
    for name in smoke.NATIVE:
        write(bundle/"bin"/name, b"MZ synthetic file, never executable "+payload+name.encode("ascii"))
    for name in program_names:
        data = (root/smoke.program_source(name)).read_bytes()
        write(bundle/"program-files"/name, data)
    manifest = bundle/"candidate-manifest.json"
    artifacts.create_candidate(root, bundle/"bin/ai-tutor.exe", ui, manifest)
    manifest_pin = artifacts.hash_file(manifest)
    build = bundle/"release-build.json"
    write(build, {"schema_version": 1, "git": source, "status": "built_http_not_run",
                  "candidate_manifest_sha256": manifest_pin, "build_script_sha256": artifacts.hash_file(root/"scripts/build-release-candidate.ps1"),
                  "native_files": smoke.files_under(bundle/"bin"), "program_files": smoke.files_under(bundle/"program-files"),
                  "commands": [{"exit_code": 0, "arguments": [str(root/"scripts/build-rust.ps1"),
                                "build", "--release", "--locked", "--target-dir", str(bundle/"native-build"),
                                "--target", "x86_64-pc-windows-msvc", "--features", "windows-diagnostics", "--bin", "ai-tutor",
                                "--bin", "ptz-read-probe", "--bin", "tutorctl", "--bin", "ptz-calibrate-probe"]},
                               {"exit_code": 0, "arguments": [str(root/"frontend/build.ps1"), "-OutputDirectory", str(ui)]},
                               {"exit_code": 0, "arguments": [str(root/"scripts/validation/release_artifacts.py"),
                                "create", "--exe", str(bundle/"bin/ai-tutor.exe"), "--ui", str(ui), "--manifest", str(manifest)]}]})
    return smoke.verify_bundle(root, bundle, manifest_pin, artifacts.hash_file(build), previous=previous)


class InstallSmokeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.storage = tempfile.TemporaryDirectory(prefix="frozen install fixtures ")
        cls.addClassCleanup(cls.storage.cleanup)
        cls.base = Path(cls.storage.name)
        programs = ["bin/local-speech/managed_tts.py", *sorted(smoke.TEACHING)]
        if POWERSHELL:
            expression = """. $env:AI_TUTOR_FIXTURE_INSTALL_SOURCE -FunctionsOnly
$items = @(Get-ManagedProgramFiles)
foreach ($entry in $items) { $entry.Relative.Replace('\\','/') }
"""
            result = subprocess.run([POWERSHELL, "-NoProfile", "-NonInteractive", "-Command", expression],
                                    env={**os.environ, "AI_TUTOR_FIXTURE_INSTALL_SOURCE": str(ROOT/"scripts/install-rust.ps1")},
                                    capture_output=True, text=True, check=True)
            programs = result.stdout.strip().splitlines()
            if len(programs) != 28 + len(smoke.TEACHING):
                raise AssertionError("Expected the current production managed asset set")
        cls.current = synthetic_bundle(cls.base/"new", "v2", programs, extra_ui=["current-ui.js"])
        cls.previous = synthetic_bundle(cls.base/"old", "v1", [*sorted(set(programs)-smoke.TEACHING-smoke.OMNI), "bin/local-speech/previous-program.py"],
                                        extra_ui=["previous-ui.js"], previous=True)

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=self.base)
        self.addCleanup(self.temp.cleanup)
        self.work = Path(self.temp.name)

    def args(self, mode="fresh"):
        b = self.current
        return smoke.parser().parse_args(["--root", str(b.root), "--exe", str(b.directory/"bin/ai-tutor.exe"),
            "--ui", str(b.directory/"ui"), "--manifest", str(b.directory/"candidate-manifest.json"),
            "--manifest-sha256", b.manifest_sha256, "--build-report", str(b.directory/"release-build.json"),
            "--build-report-sha256", b.build_sha256, "--output", str(self.work/"new result"),
            "--report", str(self.work/"receipt.json"), "--scenario", mode])

    def test_relative_unicode_transfer_root_has_the_same_bounded_inventory(self):
        self.addCleanup(os.chdir, Path.cwd())
        os.chdir(self.work)
        root = Path("工坊 A")/"transfer/distributable"
        contents = {"candidate-manifest.json": b"{}", "ui/notes.txt": "课堂资产".encode("utf-8")}
        for name, data in contents.items():
            write(root/name, data)
        write(root.parent/"outside.txt", b"sibling")
        expected = {name: hashlib.sha256(data).hexdigest() for name, data in contents.items()}
        self.assertEqual(smoke.files_under(root), expected)
        self.assertEqual(smoke.files_under(root.absolute()), expected)
        write(root/"ui/课堂.txt", b"unregistered filename")
        with self.assertRaisesRegex(artifacts.ArtifactError, "unsafe asset path"):
            smoke.files_under(root)

    def test_tampered_auxiliary_program_and_extra_native_file_rejected(self):
        b = self.current
        location = self.work/"copied bundle"
        shutil.copytree(b.directory, location)
        managed = next(iter(b.programs))
        (location/"program-files"/managed).write_bytes(b"tampered")
        with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
            smoke.verify_bundle(b.root, location, b.manifest_sha256, b.build_sha256)
        shutil.copyfile(b.directory/"program-files"/managed, location/"program-files"/managed)
        (location/"bin/extra.exe").write_bytes(b"extra")
        with self.assertRaisesRegex(ValueError, "Native bundle file set"):
            smoke.verify_bundle(b.root, location, b.manifest_sha256, b.build_sha256)

    def test_vendor_bytes_and_destinations_are_source_bound_even_for_a_previous_bundle(self):
        b = self.current
        self.assertEqual(len(smoke.OMNI), 9)
        for name in smoke.OMNI_VENDOR:
            source = ROOT/smoke.program_source(name)
            self.assertEqual((b.directory/"program-files"/name).read_bytes(), source.read_bytes())
        provenance = json.loads((b.directory/"program-files/bin/omni-service/vendor/source.json").read_bytes())
        self.assertEqual(provenance["repository"], "https://github.com/QwenLM/Qwen2.5-Omni")
        self.assertEqual(provenance["revision"], "d8a31ca56c0456b6edfcbcbf4bdbb6ae2200ef42")
        self.assertIn("LICENSE", provenance["files"])
        for name in ("bin/omni-service/vendor/other.py", "bin/omni-service/vendor/__other__.py",
                     "bin/omni-service/vendor/../engine.py", "bin/local-asr/vendor/source.json"):
            with self.subTest(name=name), self.assertRaises(artifacts.ArtifactError):
                smoke.program_source(name)
        location = self.work/"truncated previous"
        shutil.copytree(b.directory, location)
        build = location/"release-build.json"
        record = json.loads(build.read_bytes())
        for name in smoke.OMNI_VENDOR:
            del record["program_files"][name]
            (location/"program-files"/name).unlink()
        write(build, record)
        with self.assertRaisesRegex(artifacts.ArtifactError, "Incomplete current Omni"):
            smoke.verify_bundle(b.root, location, b.manifest_sha256, artifacts.hash_file(build), previous=True)

        origin = self.work/"rewritten license"
        shutil.copytree(b.directory, origin)
        license_name = "bin/omni-service/vendor/QWEN_LICENSE"
        write(origin/"program-files"/license_name, b"different license")
        build = origin/"release-build.json"
        record = json.loads(build.read_bytes())
        record["program_files"][license_name] = artifacts.hash_file(origin/"program-files"/license_name)
        write(build, record)
        with self.assertRaisesRegex(artifacts.ArtifactError, "in source checkout"):
            smoke.verify_bundle(b.root, origin, b.manifest_sha256, artifacts.hash_file(build))

    @unittest.skipUnless(POWERSHELL, "PowerShell required for sealed five- and nine-file installations")
    def test_pinned_five_file_release_upgrades_and_retires_all_four_vendor_assets(self):
        old = synthetic_bundle(self.work/"five", "five", sorted(self.current.programs.keys()-smoke.OMNI_VENDOR), legacy_five=True)
        self.assertEqual(set(old.programs), self.current.programs.keys() - smoke.OMNI_VENDOR)
        self.assertEqual(smoke.omni_bundle_version(old.programs), 1)
        self.assertEqual(smoke.omni_bundle_version(self.current.programs), 2)
        project, account = self.work/"programs only", self.work/"synthetic profile"
        protected = smoke.seed_protected(project, account)
        before = smoke.retained_snapshot(protected)
        for destination in (old, self.current, old):
            backups = smoke.backup_names(project)
            result = subprocess.run([POWERSHELL, "-NoProfile", "-NonInteractive", "-File", str(ROOT/"scripts/install-rust.ps1"),
                "-ProjectRoot", str(project), "-SourceCheckout", str(destination.root), "-BundleDirectory", str(destination.directory),
                "-CandidateManifestSha256", destination.manifest_sha256, "-BuildReportSha256", destination.build_sha256,
                "-PythonExecutable", sys.executable], env={**os.environ, "LOCALAPPDATA": str(account)}, capture_output=True)
            receipt = smoke.read_install_receipt(result.stdout)
            self.assertEqual(result.returncode, 0, receipt)
            self.assertEqual(smoke.installed_files(project), destination.expected)
            self.assertEqual(smoke.retained_snapshot(protected), before)
        observed = smoke.verify_live_install_files(project, self.current, self.current, old, receipt, backups)
        self.assertEqual(observed["retired_program_backup_sha256"], {n: self.current.programs[n] for n in smoke.OMNI_VENDOR})

    def test_rewritten_build_cannot_substitute_managed_source_bytes(self):
        b = self.current
        copy = self.work/"copied"
        shutil.copytree(b.directory, copy)
        name = "bin/omni-service/engine.py"
        write(copy/"program-files"/name, b"wrong source revision")
        build = copy/"release-build.json"
        record = json.loads(build.read_bytes())
        record["program_files"][name] = artifacts.hash_file(copy/"program-files"/name)
        write(build, record)
        with self.assertRaisesRegex(artifacts.ArtifactError, "in source checkout"):
            smoke.verify_bundle(b.root, copy, b.manifest_sha256, artifacts.hash_file(build))

    @unittest.skipUnless(POWERSHELL, "PowerShell required for the normal-stop socket")
    def test_shutdown_cookie_only_reaches_the_verified_established_socket(self):
        posts = []
        class Receiver(BaseHTTPRequestHandler):
            def do_POST(self):
                posts.append((self.path, self.headers.get("Cookie"), self.rfile.read(int(self.headers["Content-Length"]))))
                self.send_response(200)
                self.end_headers()
            def log_message(self, *args):
                pass
        with ThreadingHTTPServer(("127.0.0.1", 0), Receiver) as endpoint:
            actor = threading.Thread(target=endpoint.serve_forever, daemon=True)
            actor.start()
            try:
                env = {**os.environ, "F2_ENTRY": str(ROOT/"scripts/install-rust.ps1"), "F2_PORT": str(endpoint.server_port)}
                command = """
. $env:F2_ENTRY -FunctionsOnly
function Get-NetTCPConnection($State, $LocalAddress, $LocalPort, $RemoteAddress, $RemotePort) {
    if ($State -eq 'Established' -and ($RemotePort -lt 1 -or $RemoteAddress -ne '127.0.0.1')) { throw 'Missing peer binding.' }
    $id = if ($State -eq 'Established') { [int]$env:F2_PEER_OWNER } else { 990 }
    [PSCustomObject]@{LocalAddress='127.0.0.1'; OwningProcess=$id}
}
Send-InstallShutdown ([PSCustomObject]@{port=[int]$env:F2_PORT; token='test-owner-token'}) 990 ([DateTime]::UtcNow.AddSeconds(5))
"""
                for pid, wanted in (("991", 1), ("990", 0)):
                    result = subprocess.run([POWERSHELL, "-NoProfile", "-NonInteractive", "-Command", command],
                                            capture_output=True, text=True, env={**env, "F2_PEER_OWNER": pid}, timeout=15)
                    self.assertEqual(result.returncode, wanted, result.stderr)
                    if pid == "991":
                        self.assertEqual(posts, [])
                self.assertEqual(posts, [("/api/shutdown", "ai_tutor_local=test-owner-token", b"{}")])
            finally:
                endpoint.shutdown()
                actor.join(5)

    @unittest.skipUnless(POWERSHELL, "PowerShell required for the console wire-format check")
    def test_receipt_round_trips_unicode_through_an_ascii_console(self):
        original = '工位 𠮷 "e\u0301" \\u5de5'
        command = """
. $env:F2_INSTALL_ENTRY -FunctionsOnly
[Console]::OutputEncoding = [Text.Encoding]::ASCII
ConvertTo-InstallReceiptJson ([PSCustomObject]@{installation=[PSCustomObject]@{backup=$env:F2_TEST_PATH}})
"""
        result = subprocess.run([POWERSHELL, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", command],
                                env={**os.environ, "F2_INSTALL_ENTRY": str(ROOT/"scripts/install-rust.ps1"), "F2_TEST_PATH": original},
                                capture_output=True, check=True)
        self.assertTrue(result.stdout.isascii())
        self.assertEqual(smoke.read_install_receipt(b"\xff console text\n"+result.stdout)["installation"]["backup"], original)
        with self.assertRaisesRegex(artifacts.ArtifactError, "ASCII installation receipt"):
            smoke.read_install_receipt(b'{"backup":"\xff"}\n')

    @unittest.skipUnless(POWERSHELL, "PowerShell required for the public installer")
    def test_public_frozen_install_and_pinned_version_rollback(self):
        destination = self.work/"工位 A restored"
        profile = self.work/"test profile"
        protected = smoke.seed_protected(destination, profile)
        baseline = smoke.retained_snapshot(protected)
        user_prompt = destination/"prompts/owner-notes.md"
        write(user_prompt, b"operator material")
        def apply(bundle, **pins):
            result = subprocess.run([POWERSHELL, "-NoProfile", "-NonInteractive", "-File",
                str(ROOT/"scripts/install-rust.ps1"), "-BundleDirectory", str(bundle.directory),
                "-ProjectRoot", str(destination), "-SourceCheckout", str(pins.get("checkout", bundle.root)),
                "-CandidateManifestSha256", pins.get("manifest", bundle.manifest_sha256),
                "-BuildReportSha256", pins.get("build", bundle.build_sha256), "-PythonExecutable", sys.executable],
                env={**os.environ, "LOCALAPPDATA": str(profile)}, capture_output=True)
            receipt = smoke.read_install_receipt(result.stdout)
            self.assertEqual(result.returncode, receipt["exit_code"], result.stderr)
            self.assertEqual(smoke.retained_snapshot(protected), baseline)
            return receipt
        for bad in ({"manifest": "0"*64}, {"build": "0"*64}, {"checkout": self.previous.root}):
            receipt = apply(self.current, **bad)
            self.assertEqual((receipt["exit_code"], receipt["installation"]["phase"]), (1, "candidate_validation"))
            self.assertFalse((destination/"runtime/program-install.lock").exists())
        old = apply(self.previous)
        self.assertEqual(old["exit_code"], 0, old)
        self.assertEqual(smoke.installed_files(destination), self.previous.expected)
        old_backups = smoke.backup_names(destination)
        updated = apply(self.current)
        self.assertEqual(updated["exit_code"], 0, updated)
        self.assertEqual(updated["bundle"]["source_input_attestation"], "LEGACY_BYTES_ONLY")
        up = smoke.verify_live_install_files(destination, self.current, self.previous, self.current, updated, old_backups)
        self.assertEqual(up["managed_files_verified"], len(self.current.expected))
        self.assertEqual(up["retired_program_backup_sha256"], {})
        old_ui = "frontend/dist/assets/previous-ui.js"
        self.assertEqual(up["retired_ui_backup_sha256"], {old_ui: self.previous.expected[old_ui]})
        extension = "bin/local-speech/previous-program.py"
        self.assertEqual(artifacts.hash_file(destination/extension), self.previous.programs[extension])
        old_backups = smoke.backup_names(destination)
        reverted = apply(self.previous)
        self.assertEqual(reverted["exit_code"], 0, reverted)
        self.assertEqual(smoke.installed_files(destination), self.previous.expected)
        down = smoke.verify_live_install_files(destination, self.current, self.current, self.previous, reverted, old_backups)
        retired = smoke.TEACHING | smoke.OMNI
        self.assertEqual(down["managed_files_verified"], len(self.previous.expected))
        self.assertEqual(down["retired_program_backup_sha256"], {n: self.current.programs[n] for n in retired})
        new_ui = "frontend/dist/assets/current-ui.js"
        self.assertEqual(down["retired_ui_backup_sha256"], {new_ui: self.current.expected[new_ui]})
        self.assertEqual(set(reverted["bundle"]["retired_managed_destinations"]), retired)
        backup = Path(reverted["installation"]["backup"]).resolve(strict=True)
        # tempfile can retain an 8.3 spelling of a Windows directory. Check both
        # existing paths in the same canonical form before comparing ancestry.
        install_root = destination.resolve(strict=True)
        self.assertTrue(backup.is_relative_to(install_root),
                        f"Receipt backup {backup} is outside resolved install root {install_root} (supplied as {destination})")
        self.assertEqual(backup.parent, (install_root/"runtime/program-backups").resolve(strict=True),
                         f"Receipt backup {backup} is outside this installation's transaction backup directory")
        for relative in retired:
            self.assertEqual(artifacts.hash_file(backup/relative), self.current.programs[relative])
        self.assertEqual(user_prompt.read_bytes(), b"operator material")

    def test_live_downgrade_rejects_lingering_omni_and_missing_or_substituted_backup(self):
        project = self.work/"isolated project"
        old = self.previous
        new = self.current
        shutil.copytree(old.directory/"bin", project/"bin")
        shutil.copytree(old.directory/"program-files", project, dirs_exist_ok=True)
        shutil.copytree(old.directory/"ui", project/"frontend/dist")
        tx = "20261130-120000-"+"a"*32
        backup = project/"runtime/program-backups"/tx
        retired = smoke.OMNI | smoke.TEACHING
        for name in retired:
            write(backup/name, (new.directory/"program-files"/name).read_bytes())
        new_ui = "frontend/dist/assets/current-ui.js"
        write(backup/new_ui, (new.directory/"ui/assets/current-ui.js").read_bytes())
        receipt = {"installation": {"backup": str(backup)}, "bundle": {"candidate_manifest_sha256": old.manifest_sha256,
                   "build_report_sha256": old.build_sha256, "git": old.candidate["git"], "retired_managed_destinations": sorted(retired)}}

        def verify(prior=frozenset()):
            return smoke.verify_live_install_files(project, new, new, old, receipt, prior)

        write(project/"prompts/operator-owned.md", b"outside the managed resource list")
        self.assertEqual(set(verify()["retired_program_backup_sha256"]), retired)
        foreign = project/"runtime/data"/tx
        foreign.mkdir(parents=True)
        receipt["installation"]["backup"] = str(foreign)
        with self.assertRaisesRegex(smoke.InstallAssertion, "outside this project's transaction backups"):
            verify()
        receipt["installation"]["backup"] = str(backup)
        stray_ui = project/"frontend/dist/assets/retired-ui.js"
        write(stray_ui, b"stale UI")
        with self.assertRaisesRegex(smoke.InstallAssertion, "incorrect UI inventory"):
            verify()
        stray_ui.unlink()
        name = "bin/omni-service/engine.py"
        write(project/name, (backup/name).read_bytes())
        with self.assertRaisesRegex(smoke.InstallAssertion, "remains installed"):
            verify()
        (project/name).unlink()
        with self.assertRaisesRegex(smoke.InstallAssertion, "new backup"):
            verify({tx})
        receipt["bundle"]["retired_managed_destinations"].remove(name)
        with self.assertRaisesRegex(smoke.InstallAssertion, "set of retired programs"):
            verify()
        receipt["bundle"]["retired_managed_destinations"].append(name)
        write(backup/name, b"incorrect outgoing bytes")
        with self.assertRaisesRegex(smoke.InstallAssertion, "backup differs"):
            verify()
        (backup/name).unlink()
        with self.assertRaisesRegex(smoke.InstallAssertion, "missing from its transaction backup"):
            verify()

    @unittest.skipUnless(POWERSHELL, "PowerShell required for on-disk recovery")
    def test_damaged_backup_and_retargeted_journal_block_then_normal_install_recovers(self):
        temp = Path(tempfile.gettempdir()).resolve(strict=True)
        with tempfile.TemporaryDirectory(dir=temp, prefix="ai-tutor-release-install-") as directory:
            fixture = Path(directory)
            project = fixture/smoke.PROJECT_NAME
            account = fixture/"synthetic local profile"
            protected = smoke.seed_protected(project, account)
            baseline = smoke.retained_snapshot(protected)
            nonce = uuid.uuid4().hex
            (fixture/"owner.txt").write_text(nonce, encoding="ascii")
            for label, bundle in (("previous", self.previous), ("current", self.current)):
                smoke.stage_bundle(fixture, label, bundle)
            def run(label, fault=False):
                return smoke.invoke_driver(POWERSHELL, self.current.root, fixture, nonce, label, fault)
            self.assertEqual(run("previous")["install"]["exit_code"], 0)
            run("current", "crash_backup")
            partial = smoke.installed_files(project)
            journal, = (project/"runtime/program-install-journals").iterdir()
            plan = journal/"plan.json"
            original_plan = plan.read_bytes()
            parsed = json.loads(original_plan)
            backup = project/"runtime/program-backups"/parsed["transaction_id"]/"bin/ptz-read-probe.exe"
            original_backup = backup.read_bytes()
            for damage in ("backup", "name"):
                if damage == "backup":
                    backup.write_bytes(b"unexpected backup bytes")
                else:
                    parsed["entries"][0]["relative"] = "runtime/data/simulator.sqlite3"
                    write(plan, parsed)
                result = run("current", "recover")["install"]
                self.assertEqual((result["exit_code"], result["recovery"]["status"]), (1, "blocked"))
                self.assertEqual(smoke.installed_files(project), partial)
                self.assertTrue(journal.exists() and backup.exists())
                self.assertEqual(smoke.retained_snapshot(protected), baseline)
                backup.write_bytes(original_backup)
                plan.write_bytes(original_plan)
            result = run("current")["install"]
            self.assertEqual((result["exit_code"], result["recovery"]["status"]), (0, "rolled_back"))
            for name, pin in self.current.expected.items():
                self.assertEqual(artifacts.hash_file(project/name), pin)
            self.assertEqual(smoke.retained_snapshot(protected), baseline)

    def test_independent_build_pin_blocks_rewritten_auxiliary_manifest(self):
        b = self.current
        location = self.work/"substitution"
        shutil.copytree(b.directory, location)
        member = location/"bin/tutorctl.exe"
        member.write_bytes(b"unreviewed binary")
        build = location/"release-build.json"
        value = json.loads(build.read_bytes())
        value["native_files"][member.name] = artifacts.hash_file(member)
        write(build, value)
        with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
            smoke.verify_bundle(b.root, location, b.manifest_sha256, b.build_sha256)

    def test_prior_source_and_bundle_with_teaching_but_no_senior_tools_can_upgrade(self):
        old = synthetic_bundle(self.work/"prior teaching", "v1.5", [], previous=True, prior_teaching=True)
        self.assertEqual(set(old.candidate["teaching_runtime_files"]), smoke.PROMPT_ASSETS)
        self.assertTrue(smoke.SENIOR_OPERATOR.isdisjoint(old.programs))

    @unittest.skipUnless(POWERSHELL, "PowerShell needed for public downgrade and restoration")
    def test_public_downgrade_retires_senior_tools_for_the_three_prompt_generation(self):
        native_helpers = self.current.programs.keys() - smoke.TEACHING - smoke.OMNI
        old = synthetic_bundle(self.work/"prior teaching", "v1.5", native_helpers, previous=True, prior_teaching=True)
        project, account = self.work/"isolated install", self.work/"profile"
        protected = smoke.seed_protected(project, account)
        before = smoke.retained_snapshot(protected)
        for bundle in (self.current, old, self.current):
            argv = [POWERSHELL, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                    "-File", str(ROOT/"scripts/install-rust.ps1"), "-ProjectRoot", str(project),
                    "-SourceCheckout", str(bundle.root), "-BundleDirectory", str(bundle.directory),
                    "-CandidateManifestSha256", bundle.manifest_sha256, "-BuildReportSha256", bundle.build_sha256,
                    "-PythonExecutable", sys.executable]
            child = subprocess.run(argv, env={**os.environ, "LOCALAPPDATA": str(account)}, capture_output=True)
            receipt = smoke.read_install_receipt(child.stdout)
            self.assertEqual(child.returncode, 0, receipt)
            self.assertEqual(smoke.installed_files(project), bundle.expected)
            self.assertEqual(smoke.retained_snapshot(protected), before)

    def test_installed_boot_refuses_unregistered_scripts_next_to_operator_tools(self):
        project = self.work/"published"
        executable = self.current.directory/"bin/ai-tutor.exe"
        write(project/"bin/ai-tutor.exe", executable.read_bytes())
        for name in smoke.SENIOR_OPERATOR:
            write(project/name, (self.current.directory/"program-files"/name).read_bytes())
        write(project/"scripts/unregistered.py", b"not part of the candidate")
        with self.assertRaisesRegex(artifacts.ArtifactError, "Unexpected or altered scripts"):
            smoke.run_installed(project, self.current, {}, "installed_current")

    def test_cold_teaching_assets_are_exact_complete_and_bound_to_source_and_staging(self):
        b = self.current
        self.assertEqual(smoke.PROMPT_ASSETS, {
            "prompts/tutor-agent.md", "prompts/tutor_core.md",
            "implementation-package/AI_Tutor_Codex_Implementation_Package/schemas/tutor_reply.schema.json"})
        self.assertTrue(smoke.SENIOR_OPERATOR.issubset(smoke.TEACHING))
        self.assertEqual(set(b.candidate["teaching_runtime_files"]), smoke.TEACHING)
        self.assertNotIn("teaching_runtime_files", self.previous.candidate)
        smoke.stage_bundle(self.work, "current", b)
        staging = self.work/"inputs/current"
        pins = json.loads((staging/"program.json").read_bytes())["sha256"]
        for name in smoke.TEACHING:
            self.assertEqual((staging/"program-files"/name).read_bytes(), (ROOT/name).read_bytes())
            self.assertEqual(pins[name], artifacts.hash_file(ROOT/name))
        for scenario in ("omitted", "different_file", "unknown_destination"):
            location = self.work/scenario
            shutil.copytree(b.directory, location)
            build = location/"release-build.json"
            report = json.loads(build.read_bytes())
            name = "prompts/tutor_core.md"
            asset = location/"program-files"/name
            if scenario == "omitted":
                del report["program_files"][name]
                asset.unlink()
            elif scenario == "different_file":
                asset.write_bytes(b"other policy")
                report["program_files"][name] = artifacts.hash_file(asset)
            else:
                other = "prompts/private-policy.md"
                write(location/"program-files"/other, b"unmanaged")
                report["program_files"][other] = artifacts.hash_file(location/"program-files"/other)
            write(build, report)
            with self.subTest(scenario=scenario), self.assertRaises(artifacts.ArtifactError):
                smoke.verify_bundle(b.root, location, b.manifest_sha256, artifacts.hash_file(build))

    def test_nonwindows_receipt_is_not_a_pass_and_starts_no_driver(self):
        args = self.args()
        with patch.object(smoke.platform, "system", return_value="Linux"), patch.object(smoke, "invoke_driver", side_effect=AssertionError), contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(smoke.run(args), 2)
        result = json.loads(args.report.read_bytes())
        self.assertEqual((result["status"], result["reason"], result["stages"]), ("NOT_RUN", "ENV_REQUIRED", []))
        self.assertFalse(result["clean_machine_observed"])

    def test_missing_or_identical_previous_is_not_real_upgrade_evidence(self):
        args = self.args("upgrade")
        with self.assertRaises(smoke.MissingEnvironment):
            smoke.previous_spec(args)
        report = {"stages": []}
        with self.assertRaises(smoke.MissingEnvironment), patch.object(smoke, "invoke_driver", side_effect=AssertionError):
            smoke.exercise(self.current, self.current, "upgrade", report, "unused")
        self.assertTrue(report["cleanup"]["confirmed"])
        spec = self.work/"previous.json"
        write(spec, {"root": str(self.previous.root), "bundle": str(self.previous.directory),
                     "manifest_sha256": self.previous.manifest_sha256, "build_sha256": self.previous.build_sha256})
        args.previous_spec = spec
        self.assertEqual(smoke.previous_spec(args).build_sha256, self.previous.build_sha256)

    def test_reject_reused_output_and_bundle_overlapping_evidence(self):
        args = self.args()
        args.output.mkdir()
        with self.assertRaisesRegex(ValueError, "fresh"):
            smoke.run(args)
        b = self.current
        with self.assertRaisesRegex(ValueError, "overlaps"):
            smoke.output_paths(b.root, b.directory, b.directory/"logs", None)
        self.assertFalse((b.directory/"logs").exists())

    def test_independent_missing_project_and_evidence_paths_are_checked_before_creation(self):
        bundle = self.current
        def plan(target):
            return smoke.bundle_install_plan(["--root", str(bundle.root), "--bundle", str(bundle.directory),
                "--install-root", str(target), "--manifest-sha256", bundle.manifest_sha256, "--build-report-sha256", bundle.build_sha256])
        for unsafe in (bundle.root/"still missing"/"install", bundle.directory/"not created", bundle.root.parent):
            with self.subTest(path=unsafe), self.assertRaisesRegex(ValueError, "independent"):
                plan(unsafe)
        fresh = self.work/"absent parent"/"new workstation"
        self.assertEqual(plan(fresh)["manifest_sha256"], bundle.manifest_sha256)
        self.assertFalse(fresh.parent.exists())
        self.assertEqual(smoke.canonical_project_path(fresh), self.work.resolve()/"absent parent"/"new workstation")
        with self.assertRaisesRegex(ValueError, "receipt outside"):
            smoke.output_paths(bundle.root, bundle.directory, bundle.root/"target", bundle.root/"would-touch-source.json")
        self.assertFalse((bundle.root/"would-touch-source.json").exists())

    @unittest.skipUnless(os.name == "nt", "An actual Windows drive with distinct short names is required")
    def test_windows_short_paths_cannot_overlap_frozen_install_and_evidence_roots(self):
        import ctypes
        from ctypes import wintypes
        short = ctypes.windll.kernel32.GetShortPathNameW
        short.argtypes = [wintypes.LPCWSTR, wintypes.LPWSTR, wintypes.DWORD]
        short.restype = wintypes.DWORD
        def alias(path):
            full = path.resolve(strict=True)
            buf = ctypes.create_unicode_buffer(32768)
            length = short(str(full), buf, len(buf))
            if not 0 < length < len(buf) or Path(buf.value) == full:
                self.skipTest("Volume did not provide a distinct short pathname")
            self.assertTrue(os.path.samefile(full, buf.value))
            return Path(buf.value)
        bundle = self.current
        for actual in (bundle.root, bundle.directory):
            short_root = alias(actual)
            for target in (short_root, short_root/"not created"/"new installation", alias(actual.parent)):
                with self.subTest(target=target), self.assertRaisesRegex(ValueError, "independent"):
                    smoke.bundle_install_plan(["--root", str(bundle.root.resolve()), "--bundle", str(bundle.directory.resolve()),
                        "--install-root", str(target), "--manifest-sha256", bundle.manifest_sha256, "--build-report-sha256", bundle.build_sha256])
            with self.assertRaisesRegex(ValueError, "overlaps|outside the checkout"):
                smoke.output_paths(bundle.root.resolve(), bundle.directory.resolve(), short_root/"would-report", None)
            self.assertFalse((actual/"would-report").exists())
        output, receipt = smoke.output_paths(bundle.root, bundle.directory, alias(self.work)/"new audit", self.work/"receipt.json")
        self.assertEqual(output, self.work.resolve()/"new audit")
        self.assertEqual(receipt, self.work.resolve()/"receipt.json")
        if not POWERSHELL:
            self.skipTest("Windows PowerShell required for the interpreter boundary")
        destination = self.work/"target workstation long name"
        destination.mkdir()
        for base in (destination, bundle.directory, bundle.root):
            fake = base/"inside interpreter.exe"
            fake.write_bytes(b"fixture marker, never an executable")
            try:
                command = [POWERSHELL, "-NoProfile", "-NonInteractive", "-File", str(ROOT/"scripts/install-rust.ps1"),
                           "-UninstallProgram", "-ProjectRoot", str(destination), "-SourceCheckout", str(bundle.root),
                           "-BundleDirectory", str(bundle.directory), "-CandidateManifestSha256", bundle.manifest_sha256,
                           "-BuildReportSha256", bundle.build_sha256, "-PythonExecutable", str(alias(fake))]
                call = subprocess.run(command, capture_output=True, timeout=45)
                result = smoke.read_install_receipt(call.stdout)
                self.assertEqual(call.returncode, 1)
                self.assertEqual(result["uninstallation"]["reason"], "invalid_bundle")
                self.assertIn("trusted Python interpreter outside", result["uninstallation"]["detail"])
                self.assertFalse((destination/"runtime").exists())
            finally:
                fake.unlink()
        success = smoke.public_program_command(POWERSHELL, ROOT, self.work/"account", alias(destination), bundle, "uninstall")
        self.assertEqual((success["exit_code"], success["uninstallation"]["status"]), (0, "already_absent"))

    def test_product_failure_and_unsupported_child_are_distinct(self):
        def changed_policy(pwsh, root, fixture, nonce, label, locked):
            (fixture/smoke.PROJECT_NAME/"runtime/teaching-provider-policy.json").write_text("{}")
            return {"schema_version": 1, "install": {}, "process_start_attempts": 0, "fault_injected": False}
        report = {"stages": []}
        with self.assertRaisesRegex(smoke.InstallAssertion, "protected"):
            smoke.exercise(self.current, None, "fresh", report, "unused", driver=changed_policy)
        self.assertTrue(report["cleanup"]["confirmed"])

    def test_cleanup_preserves_fixture_when_ownership_changes(self):
        for change in ("replaced_directory", "removed_directory", "recreated_marker", "changed_marker"):
            with self.subTest(change=change), tempfile.TemporaryDirectory(dir=self.work) as test_root:
                witness = None
                replacement_blocked = False

                def replace(pwsh, root, fixture, nonce, label, fault):
                    nonlocal witness, replacement_blocked
                    marker = fixture/"owner.txt"
                    try:
                        if change in ("replaced_directory", "removed_directory"):
                            if change == "removed_directory":
                                shutil.rmtree(fixture)
                            else:
                                fixture.rename(Path(test_root)/"original")
                            fixture.mkdir()
                            marker.write_text(nonce, encoding="ascii")
                        elif change == "recreated_marker":
                            marker.unlink()
                            marker.write_text(nonce, encoding="ascii")
                        else:
                            marker.write_text("different owner", encoding="ascii")
                    except PermissionError:
                        if os.name != "nt":
                            raise
                        # Windows may prevent replacing an open owner marker or
                        # its containing directory in the first place.
                        replacement_blocked = True
                        raise smoke.ArtifactError("filesystem kept the original fixture")
                    witness = fixture/"other-owner.txt"
                    witness.write_bytes(b"preserve this file")
                    raise smoke.ArtifactError("stop fixture")

                report = {"stages": []}
                with patch.object(tempfile, "gettempdir", return_value=test_root), self.assertRaisesRegex(
                        smoke.ArtifactError, "ownership changed|filesystem kept the original fixture"):
                    smoke.exercise(self.current, None, "fresh", report, "unused", driver=replace)
                if replacement_blocked:
                    self.assertTrue(report["cleanup"]["confirmed"])
                    self.assertTrue(report["cleanup"]["fixture_removed"])
                else:
                    self.assertEqual(witness.read_bytes(), b"preserve this file")
                    self.assertFalse(report["cleanup"]["confirmed"])
                    self.assertFalse(report["cleanup"]["fixture_removed"])

    def test_failed_staging_preserves_existing_files_and_removes_only_its_own_copy(self):
        source, staged = self.work/"incoming", self.work/"staged"
        source.write_bytes(b"candidate")
        pin = artifacts.hash_file(source)
        with self.assertRaisesRegex(smoke.ArtifactError, "SHA-256 mismatch"):
            smoke.copy_checked(source, staged, "0"*64)
        self.assertFalse(staged.exists())
        staged.write_bytes(b"other owner")
        with self.assertRaisesRegex(smoke.ArtifactError, "Duplicate prepared input"):
            smoke.copy_checked(source, staged, pin)
        self.assertEqual(staged.read_bytes(), b"other owner")

    @unittest.skipUnless(sys.platform == "linux" and shutil.which("unshare") and shutil.which("mount"),
                         "Requires a private Linux mount namespace and tmpfs")
    def test_real_enospc_discards_partial_staged_file_on_private_tmpfs(self):
        # The mount exists only in this child's namespace. Its entire capacity is
        # 1 MiB; never exercise exhaustion on the runner's existing filesystems.
        mountpoint, source = self.work/"bounded", self.work/"payload"
        mountpoint.mkdir()
        source.write_bytes(b"x"*(2*1024*1024))
        namespace = ["unshare", "--user", "--map-root-user", "--mount", "--propagation", "private"]
        probe = subprocess.run([*namespace, "mount", "-t", "tmpfs", "-o", "size=1m,nodev,nosuid,noexec",
                                "tmpfs", str(mountpoint)], capture_output=True, text=True, timeout=10)
        if probe.returncode:
            self.skipTest("Private 1 MiB tmpfs unavailable: "+probe.stderr.strip())
        prepare = 'mount -t tmpfs -o size=1m,nodev,nosuid,noexec tmpfs "$1" && shift && exec "$@"'
        child = """import errno, os, sys
from pathlib import Path
from release_artifacts import hash_file
from release_install_smoke import copy_checked
volume, source = map(Path, sys.argv[1:])
stats = os.statvfs(volume)
assert stats.f_blocks * stats.f_frsize == 1024*1024 and os.path.ismount(volume)
installed = volume/"previous-program"
installed.write_bytes(b"previous release")
staged = volume/"incoming"
try:
    copy_checked(source, staged, hash_file(source))
except OSError as error:
    assert error.errno == errno.ENOSPC, error
else:
    raise AssertionError("A 2 MiB copy unexpectedly fit")
assert not staged.exists() and installed.read_bytes() == b"previous release"
assert set(volume.iterdir()) == {installed}
copy_checked(installed, volume/"retry", hash_file(installed))
assert (volume/"retry").read_bytes() == installed.read_bytes()
"""
        command = [*namespace, "sh", "-ec", prepare, "bounded-volume", str(mountpoint), sys.executable,
                   "-B", "-c", child, str(mountpoint), str(source)]
        run = subprocess.run(command, cwd=HERE, capture_output=True, text=True, timeout=30)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(list(mountpoint.iterdir()), [])

    def test_child_uses_the_same_system_temp_and_retains_redacted_bounded_errors(self):
        temp_root = Path(tempfile.gettempdir()).resolve(strict=True)
        with tempfile.TemporaryDirectory(prefix="ai-tutor-release-install-", dir=temp_root) as directory:
            fixture = Path(directory)
            (fixture/"synthetic local profile").mkdir()
            nonce = "b"*32
            def failing(args, *, env, **kwargs):
                self.assertEqual({env[k] for k in ("TMP", "TEMP", "TMPDIR")}, {str(temp_root)})
                self.assertEqual(env["LOCALAPPDATA"], str(fixture/"synthetic local profile"))
                detail = f"Lock check failed at {fixture} and {self.current.root} {nonce}. " + "x"*2400 + " OwnedPathCheck"
                return subprocess.CompletedProcess(args, 1, b"", detail.encode("utf-8"))
            with patch.dict(os.environ, {"TMP": str(self.work/"other temp"), "TEMP": str(self.work/"another temp")}), \
                 patch.object(subprocess, "run", side_effect=failing), self.assertRaises(smoke.ArtifactError) as error:
                smoke.invoke_driver("unused", self.current.root, fixture, nonce, "current", False)
            message = str(error.exception)
            self.assertIn("Lock check failed at <fixture>", message)
            self.assertIn("OwnedPathCheck", message)
            self.assertNotIn(str(fixture), message)
            self.assertNotIn(nonce, message)
            self.assertLess(len(message), 1750)

    def test_candidate_change_during_failed_install_is_an_executor_error(self):
        args = self.args()
        def failed_install(*params, **kwargs):
            params[3]["cleanup"] = {"confirmed": True}
            raise smoke.InstallAssertion("Installation failed")
        args.powershell = Path(__file__)
        with patch.object(smoke.platform, "system", return_value="Windows"), \
             patch.object(smoke.platform, "machine", return_value="AMD64"), \
             patch.object(smoke, "exercise", side_effect=failed_install), \
             patch.object(smoke, "verify_bundle", side_effect=[self.current, artifacts.ArtifactError("Input changed")]), \
             contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(smoke.run(args), 3)
        result = json.loads(args.report.read_bytes())
        self.assertEqual((result["status"], result["reason"]), ("NOT_RUN", "EXECUTOR_ERROR"))

    @unittest.skipUnless(POWERSHELL, "PowerShell needed for the production transaction")
    def test_real_production_driver_fresh_and_distinct_upgrade(self):
        for scenario, previous, count in (("fresh", None, 1), ("upgrade", self.previous, 2)):
            with self.subTest(scenario=scenario):
                report = {"stages": []}
                smoke.exercise(self.current, previous, scenario, report, POWERSHELL)
                self.assertEqual(len(report["stages"]), count)
                retained = {"bin/local-speech/previous-program.py": previous.programs["bin/local-speech/previous-program.py"]} if previous else {}
                self.assertEqual(report["prior_programs_retained_in_place"], retained)
                self.assertEqual(report["installed_after"], {**retained, **self.current.expected})
                if previous:
                    self.assertIn("frontend/dist/assets/previous-ui.js", report["installed_before"])
                    self.assertNotIn("frontend/dist/assets/previous-ui.js", report["installed_after"])
                self.assertEqual(report["protected_before"], report["protected_after"])
                self.assertTrue(report["cleanup"]["confirmed"])
                self.assertTrue(all(row["process_start_attempts"] == 0 for row in report["stages"]))

    @unittest.skipUnless(POWERSHELL, "PowerShell needed for boot-after-install dispatch")
    def test_fresh_and_upgrade_route_exact_installed_bytes_to_each_boot(self):
        def observe(project, bundle, report, label):
            self.assertEqual(artifacts.hash_file(project/"bin/ai-tutor.exe"), bundle.expected["bin/ai-tutor.exe"])
            self.assertFalse((project/"inputs").exists())
            report.setdefault("post_install_smokes", []).append({"label": label, "stages": []})
        for scenario, prior, labels in (("fresh", None, ["installed_current"]),
                                        ("upgrade", self.previous, ["previous_before_upgrade", "installed_current"])):
            receipt = {"stages": []}
            with self.subTest(scenario=scenario), patch.object(smoke, "run_installed", side_effect=observe):
                smoke.exercise(self.current, prior, scenario, receipt, POWERSHELL, launch_installed=True)
                self.assertEqual([row["label"] for row in receipt["post_install_smokes"]], labels)

    @unittest.skipUnless(POWERSHELL, "PowerShell needed for process-kill recovery")
    def test_uninstall_recovers_real_renames_and_preserves_unregistered_files(self):
        report = {}
        smoke.exercise_uninstall(self.current, report, POWERSHELL, control=ROOT, launch_installed=False)
        observed = report["uninstall"]
        self.assertEqual(observed["precommit"]["restored"], self.current.expected)
        self.assertEqual(observed["precommit"]["backup"], {})
        self.assertEqual(observed["committed"]["backup"], self.current.expected)
        self.assertEqual(observed["committed"]["remaining"], {})
        self.assertEqual(observed["protected_before"], observed["protected_after"])
        self.assertEqual(len(observed["protected_after"]["sha256"]), 8)
        self.assertEqual(observed["repeated"]["uninstallation"]["status"], "already_absent")
        self.assertEqual(report["cleanup"]["confirmed"], True)
        self.assertNotIn("live", observed)

        coverage = smoke.verify_inventory_refusals(observed, self.current)
        self.assertEqual(coverage, {"inventory_refusals_verified": 2, "interruption_backups_verified": 2,
                                   "protected_files_per_checkpoint": 8, "protected_checkpoints_verified": 6})
        for section, key in (("missing", "before"), ("modified", "protected"), ("modified", "active_journals"),
                             ("precommit", "backup_at_interruption"), ("committed", "transaction_id"),
                             ("committed", "protected_after_recovery")):
            damaged = copy.deepcopy(observed)
            row = damaged["inventory_refusals"][section] if section in ("missing", "modified") else damaged[section]
            del row[key]
            with self.subTest(section=section, key=key), self.assertRaises(artifacts.ArtifactError):
                smoke.verify_inventory_refusals(damaged, self.current)
        for mutate in (lambda d: d["inventory_refusals"]["modified"]["before"].update(self.current.expected),
                       lambda d: d["inventory_refusals"]["missing"]["receipt"].update(exit_code=0),
                       lambda d: d["inventory_refusals"]["missing"].update(backup_names_after=["added"]),
                       lambda d: d["precommit"].update(transaction_id=d["committed"]["transaction_id"]),
                       lambda d: d["precommit"].update(backup=d["precommit"]["backup_at_interruption"]),
                       lambda d: d["inventory_refusals"]["missing"]["protected"].update(synthetic_rows=True),
                       lambda d: d["precommit"]["protected_at_interruption"].update(synthetic_rows=True),
                       lambda d: d["protected_after"].update(synthetic_rows=True),
                       lambda d: d["committed"]["protected_at_interruption"]["sha256"].update(unknown_ui="0"*64)):
            damaged = copy.deepcopy(observed)
            mutate(damaged)
            with self.assertRaises(artifacts.ArtifactError):
                smoke.verify_inventory_refusals(damaged, self.current)

    @unittest.skipUnless(POWERSHELL, "PowerShell required for frozen uninstall")
    def test_public_uninstall_is_bound_to_all_pins_and_refuses_partial_or_modified_program(self):
        bundle = self.current
        root, account = self.work/"工坊 A released", self.work/"private account"
        private = smoke.seed_protected(root, account)
        def call(operation):
            return smoke.public_program_command(POWERSHELL, ROOT, account, root, bundle, operation)
        self.assertEqual(call("install")["exit_code"], 0)
        sentinel = root/"frontend/dist"/"user-notes.txt"
        sentinel.write_bytes(b"keep")
        protected = smoke.retained_snapshot(private)
        fake = root/"bin/foreign interpreter.exe"
        fake.write_bytes(b"untrusted fixture marker, never executable")
        spellings = [fake]
        if os.name != "nt":
            outside_link = self.work/"external-looking interpreter"
            outside_link.symlink_to(fake)
            spellings.append(outside_link)
        for spelling in spellings:
            with self.subTest(interpreter=spelling), patch.object(smoke.sys, "executable", str(spelling)):
                blocked = call("uninstall")
                self.assertEqual(blocked["uninstallation"]["reason"], "invalid_bundle")
                self.assertIn("trusted Python interpreter outside", blocked["uninstallation"]["detail"])
                self.assertEqual(smoke.observed_managed(root, bundle), bundle.expected)
        for field in ("manifest_sha256", "build_sha256"):
            with self.subTest(pin=field), patch.object(bundle, field, "0"*64):
                result = call("uninstall")
                self.assertEqual((result["exit_code"], result["uninstallation"]["reason"]), (1, "invalid_bundle"))
                self.assertEqual(smoke.observed_managed(root, bundle), bundle.expected)
        target = root/"bin/tutorctl.exe"
        original = target.read_bytes()
        for damage in ("missing", "modified"):
            with self.subTest(damage=damage):
                if damage == "missing":
                    target.unlink()
                else:
                    target.write_bytes(b"not candidate")
                before = smoke.observed_managed(root, bundle)
                result = call("uninstall")
                self.assertEqual((result["exit_code"], result["uninstallation"]["status"], result["uninstallation"]["reason"]),
                                 (1, "not_removed", "inventory_mismatch"))
                self.assertEqual(smoke.observed_managed(root, bundle), before)
                target.write_bytes(original)
        # Redirect a complete managed subtree to exact bytes outside the root.
        # Windows directory junctions are available on the hosted test account.
        vendor = root/"bin/omni-service/vendor"
        external = self.work/"external vendor"
        vendor.rename(external)
        if os.name == "nt":
            subprocess.run(["cmd.exe", "/d", "/c", "mklink", "/J", str(vendor), str(external)],
                           capture_output=True, check=True)
        else:
            vendor.symlink_to(external, target_is_directory=True)
        try:
            rejected = call("uninstall")
            self.assertEqual((rejected["exit_code"], rejected["uninstallation"]["reason"]), (1, "inventory_mismatch"))
            self.assertEqual((root/"bin/tutorctl.exe").read_bytes(), original)
            self.assertEqual({f.name: hashlib.sha256(f.read_bytes()).hexdigest() for f in external.iterdir()},
                             {Path(n).name: bundle.programs[n] for n in smoke.OMNI_VENDOR})
        finally:
            if os.name == "nt":
                vendor.rmdir()
            else:
                vendor.unlink()
            external.rename(vendor)
        backups = smoke.backup_names(root)
        receipt = call("uninstall")
        action = receipt["uninstallation"]
        self.assertEqual((receipt["exit_code"], action["status"], action["removed_files"]), (0, "removed", len(bundle.expected)))
        self.assertEqual(smoke.removal_backup(root, backups, action["backup"], bundle.expected), bundle.expected)
        self.assertEqual(smoke.observed_managed(root, bundle), {})
        self.assertEqual(fake.read_bytes(), b"untrusted fixture marker, never executable")
        self.assertEqual(sentinel.read_bytes(), b"keep")
        self.assertEqual(smoke.retained_snapshot(private), protected)

    @unittest.skipUnless(os.name == "nt" and POWERSHELL, "Actual NTFS delete-sharing lock required for removal")
    def test_public_uninstall_rolls_back_on_real_locked_executable(self):
        import ctypes
        from ctypes import wintypes

        bundle = self.current
        project, profile = self.work/"locked uninstall", self.work/"private synthetic account"
        protected = smoke.seed_protected(project, profile)
        before = smoke.retained_snapshot(protected)
        self.assertEqual(smoke.public_program_command(POWERSHELL, ROOT, profile, project, bundle, "install")["exit_code"], 0)
        native = ctypes.WinDLL("kernel32", use_last_error=True)
        native.CreateFileW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID,
                                       wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
        native.CreateFileW.restype = wintypes.HANDLE
        native.CloseHandle.argtypes = [wintypes.HANDLE]
        native.CloseHandle.restype = wintypes.BOOL
        # Open for read, share reads only and deny the rename of this later target.
        held = native.CreateFileW(str(project/"bin/ptz-read-probe.exe"), 0x80000000, 1, None, 3, 0x80, None)
        self.assertNotEqual(held, ctypes.c_void_p(-1).value, ctypes.get_last_error())
        try:
            failed = smoke.public_program_command(POWERSHELL, ROOT, profile, project, bundle, "uninstall")
        finally:
            self.assertTrue(native.CloseHandle(held), ctypes.get_last_error())
        self.assertEqual((failed["exit_code"], failed["uninstallation"]["status"], failed["uninstallation"]["reason"]),
                         (1, "rolled_back", "replace_failed"))
        self.assertEqual(smoke.observed_managed(project, bundle), bundle.expected)
        self.assertEqual(smoke.retained_snapshot(protected), before)

    @unittest.skipUnless(POWERSHELL, "PowerShell needed for process-kill recovery")
    def test_actual_installer_process_death_across_commit_and_rollback(self):
        report = {"stages": []}
        smoke.exercise(self.current, self.previous, "recovery", report, POWERSHELL)
        interruptions = [row["interruption"] for row in report["stages"] if "interruption" in row]
        self.assertEqual(len(interruptions), 5)
        self.assertTrue(all(row["owned_driver_reaped"] for row in interruptions))
        self.assertEqual(report["managed_programs_installed"], len(self.current.programs))
        self.assertEqual(set(report["omni_installed"]), smoke.OMNI)
        self.assertEqual(set(report["teaching_installed"]), smoke.TEACHING)
        self.assertEqual(report["protected_before"], report["protected_after"])
        self.assertNotIn("post_install_smokes", report)  # synthetic EXEs never execute
        self.assertTrue(report["cleanup"]["confirmed"])

    @unittest.skipUnless(POWERSHELL, "PowerShell needed for interrupted publication")
    def test_rollback_preserves_an_unregistered_file_added_to_a_new_program_directory(self):
        temp = Path(tempfile.gettempdir()).resolve(strict=True)
        with tempfile.TemporaryDirectory(dir=temp, prefix="ai-tutor-release-install-") as directory:
            fixture = Path(directory)
            nonce = uuid.uuid4().hex
            (fixture/"owner.txt").write_text(nonce, encoding="ascii")
            project = fixture/smoke.PROJECT_NAME
            protected = smoke.seed_protected(project, fixture/"synthetic local profile")
            for role, bundle in (("previous", self.previous), ("current", self.current)):
                smoke.stage_bundle(fixture, role, bundle)
            def run(role, fault=False):
                return smoke.invoke_driver(POWERSHELL, self.current.root, fixture, nonce, role, fault)
            self.assertEqual(run("previous")["install"]["exit_code"], 0)
            self.assertFalse((project/"bin/omni-service").exists())
            run("current", "crash_omni")
            extra = "bin/omni-service/operator-extension.py"
            (project/extra).write_bytes(b"synthetic independent extension")
            protected["extension"] = project/extra
            before = smoke.retained_snapshot(protected)
            result = run("current", "recover")["install"]
            self.assertEqual((result["exit_code"], result["recovery"]["status"]), (0, "rolled_back"), result["installation"])
            self.assertEqual(smoke.installed_files(project), {**self.previous.expected, extra: before["sha256"]["extension"]})
            self.assertEqual(smoke.retained_snapshot(protected), before)
            self.assertEqual(run("current", "recover")["install"]["recovery"]["status"], "none")

    @unittest.skipUnless(os.name == "nt" and POWERSHELL, "Actual Windows file-sharing semantics required")
    def test_real_second_target_lock_restores_every_byte(self):
        report = {"stages": []}
        smoke.exercise(self.current, None, "rollback", report, POWERSHELL)
        self.assertTrue(report["stages"][0]["fault_injected"])
        self.assertEqual(report["stages"][0]["install"]["installation"]["status"], "rolled_back")
        self.assertEqual(report["installed_before"], report["installed_after"])

    @unittest.skipUnless(POWERSHELL, "PowerShell needed to exercise its path guard")
    def test_driver_refuses_an_unowned_path(self):
        result = subprocess.run([POWERSHELL, "-NoProfile", "-NonInteractive", "-File",
                                 str(HERE/"release_install_driver.ps1"), "-Fixture", str(self.work),
                                 "-Nonce", "0"*32, "-Bundle", "current"], capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.work/smoke.PROJECT_NAME).exists())

    @unittest.skipUnless(POWERSHELL, "PowerShell required for edition-local module regression")
    def test_driver_and_installer_load_edition_local_modules(self):
        foreign = self.work/"another edition modules"
        foreign.mkdir()
        environment = {**os.environ, "F2_FOREIGN_MODULES": str(foreign), "F2_INSTALL_DRIVER": str(HERE/"release_install_driver.ps1"),
                       "F2_INSTALL_ENTRY": str(ROOT/"scripts/install-rust.ps1"), "F2_UNOWNED": str(self.work)}
        script = """
$ErrorActionPreference = 'Stop'
$env:PSModulePath = $env:F2_FOREIGN_MODULES
$PSModuleAutoLoadingPreference = 'None'
Remove-Module Microsoft.PowerShell.Management,Microsoft.PowerShell.Utility -Force -ErrorAction SilentlyContinue
if (Get-Command Get-FileHash -ErrorAction SilentlyContinue) { throw 'The host fixture did not hide Get-FileHash.' }
try {
    & $env:F2_INSTALL_DRIVER -Fixture $env:F2_UNOWNED -Nonce ('0'*32) -Bundle current
    throw 'An unowned fixture was accepted.'
} catch {
    if ($_.Exception.Message -notlike '*Refusing to operate outside the owned temporary fixture*') { throw }
}
. $env:F2_INSTALL_ENTRY -FunctionsOnly
if ((Get-FileHash -LiteralPath $env:F2_INSTALL_ENTRY -Algorithm SHA256).Hash -cnotmatch '^[A-Fa-f0-9]{64}$') { throw 'Hash unavailable.' }
if ($env:PSModulePath -cne $env:F2_FOREIGN_MODULES) { throw 'The caller module search path changed.' }
"""
        result = subprocess.run([POWERSHELL, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script],
                                env=environment, capture_output=True, text=True, errors="replace")
        self.assertEqual(result.returncode, 0, result.stdout+result.stderr)


if __name__ == "__main__":
    unittest.main()
