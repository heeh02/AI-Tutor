import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import release_artifacts as artifacts
import release_install_smoke as smoke


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
POWERSHELL = shutil.which("powershell") or shutil.which("pwsh")


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data if isinstance(data, bytes) else (json.dumps(data)+"\n").encode("utf-8"))


def synthetic_bundle(base, version, program_names, extra_ui=(), *, previous=False):
    root, bundle = base/"source checkout", base/"candidate bundle"
    if not previous:
        program_names = sorted(set(program_names) | smoke.TEACHING)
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
    if not previous:
        scripts.extend(["scripts/teaching-runtime-files.txt", *smoke.TEACHING])
    for name in scripts:
        target = root/name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT/name, target)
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
        data = (root/name).read_bytes() if name in smoke.TEACHING else b"synthetic managed program "+payload+name.encode("ascii")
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
            if len(programs) != 27:
                raise AssertionError("Expected the current production managed asset set")
        cls.current = synthetic_bundle(cls.base/"new", "v2", programs)
        cls.previous = synthetic_bundle(cls.base/"old", "v1", [*sorted(set(programs)-smoke.TEACHING), "bin/local-speech/previous-program.py"],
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

    def test_cold_teaching_assets_are_exact_complete_and_bound_to_source_and_staging(self):
        b = self.current
        self.assertEqual(len(smoke.TEACHING), 3)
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

    def test_product_failure_and_unsupported_child_are_distinct(self):
        def changed_policy(pwsh, root, fixture, nonce, label, locked):
            (fixture/"project with spaces/runtime/teaching-provider-policy.json").write_text("{}")
            return {"schema_version": 1, "install": {}, "process_start_attempts": 0, "fault_injected": False}
        report = {"stages": []}
        with self.assertRaisesRegex(smoke.InstallAssertion, "protected"):
            smoke.exercise(self.current, None, "fresh", report, "unused", driver=changed_policy)
        self.assertTrue(report["cleanup"]["confirmed"])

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
                return subprocess.CompletedProcess(args, 1, "", detail)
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
        def failed_install(*params):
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
        self.assertFalse((self.work/"project with spaces").exists())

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
