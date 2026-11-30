import contextlib
import io
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import release_artifacts as assets
import release_ci_export as exporter
import release_install_smoke as install
import release_source as source
from test_release_install_smoke import synthetic_bundle, write


CANARY = "private-fixture-token-and-child-transcript"


class LiveRetirementTests(unittest.TestCase):
    def setUp(self):
        self.current = SimpleNamespace(
            programs={"bin/shared.py": "1"*64, "bin/omni-service/engine.py": "2"*64},
            expected={"bin/ai-tutor.exe": "3"*64, "bin/shared.py": "1"*64,
                      "bin/omni-service/engine.py": "2"*64, "frontend/dist/index.html": "4"*64,
                      "frontend/dist/assets/new.js": "5"*64, "frontend/dist/build-manifest.json": "6"*64})
        self.previous = SimpleNamespace(
            programs={"bin/shared.py": "7"*64, "bin/legacy-extension.py": "8"*64},
            expected={"bin/ai-tutor.exe": "9"*64, "bin/shared.py": "7"*64,
                      "bin/legacy-extension.py": "8"*64, "frontend/dist/index.html": "a"*64,
                      "frontend/dist/assets/old.js": "b"*64, "frontend/dist/build-manifest.json": "c"*64})
        self.rows = [
            {"old_executable_sha256": "3"*64, "new_executable_sha256": "9"*64,
             "managed_files_verified": 6,
             "retired_program_backup_sha256": {"bin/omni-service/engine.py": "2"*64},
             "retired_ui_backup_sha256": {"frontend/dist/assets/new.js": "5"*64}},
            {"old_executable_sha256": "9"*64, "new_executable_sha256": "3"*64,
             "managed_files_verified": 6, "retired_program_backup_sha256": {},
             "retired_ui_backup_sha256": {"frontend/dist/assets/old.js": "b"*64}}]

    def check(self):
        return exporter.live_retirement_counts(self.rows, self.current, self.previous)

    def test_two_ordered_replacements_count_only_registered_retirements(self):
        self.assertEqual(self.check(), {"retired_program_files": 1, "retired_ui_files": 2})
        self.assertNotIn(CANARY, json.dumps(self.check()))

    def test_missing_extra_or_changed_backup_cannot_certify_retirement(self):
        for field, invalid in (("retired_program_backup_sha256", {}),
                               ("retired_program_backup_sha256", {"bin/omni-service/engine.py": "0"*64}),
                               ("retired_ui_backup_sha256", {}),
                               ("retired_ui_backup_sha256", {"frontend/dist/assets/new.js": "0"*64})):
            with self.subTest(field=field, invalid=invalid):
                original = self.rows[0][field]
                self.rows[0][field] = invalid
                with self.assertRaises(exporter.ExportRejected):
                    self.check()
                self.rows[0][field] = original
        self.rows[1]["retired_program_backup_sha256"]["bin/legacy-extension.py"] = "8"*64
        with self.assertRaises(exporter.ExportRejected):
            self.check()

    def test_previous_receipts_wrong_counts_or_swapped_versions_do_not_gain_the_new_claim(self):
        for field, invalid in (("managed_files_verified", None), ("managed_files_verified", True),
                               ("managed_files_verified", 5), ("old_executable_sha256", "0"*64)):
            with self.subTest(field=field, invalid=invalid):
                original = self.rows[0][field]
                self.rows[0][field] = invalid
                with self.assertRaises(exporter.ExportRejected):
                    self.check()
                self.rows[0][field] = original
        self.rows.reverse()
        with self.assertRaises(exporter.ExportRejected):
            self.check()


def attested_bundle(base):
    legacy = synthetic_bundle(base, "export fixture", [])
    root, directory = legacy.root, legacy.directory
    # Build v2 records around the synthetic installation fixture. No mock native executable is run.
    for name in ("Cargo.lock", "Cargo.toml"):
        write(root/name, b"# synthetic source\n")
    git = ["git", "-C", str(root), "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
           "-c", "commit.gpgsign=false"]
    subprocess.run(git + ["add", "Cargo.lock", "Cargo.toml"], check=True, capture_output=True)
    subprocess.run(git + ["commit", "-qm", "Synthetic v2 inputs"], check=True, capture_output=True)
    snapshot = source.capture_snapshot(root, require_clean=True)
    versions = {"cargo": "cargo 1.0", "rustc": "rustc 1.0", "wasm_bindgen": "wasm-bindgen "+assets.BINDGEN_VERSION,
                "node": "v22.8.0"}
    tools = {key: {"version": versions.get(key, "1.0"), "sha256": "9"*64}
             for key in source.UI_TOOLS | source.WINDOWS_TOOLS}
    ui = directory/"ui"
    ui_report, _ = assets.read_json(ui/"build-manifest.json")
    ui_report.update(schema_version=2, git=snapshot["git"], build_mode="release", source_inputs=snapshot,
                     tools={name: tools[name] for name in source.UI_TOOLS})
    write(ui/"build-manifest.json", ui_report)
    manifest = directory/"candidate-manifest.json"
    manifest.unlink()
    assets.create_candidate(root, directory/"bin/ai-tutor.exe", ui, manifest)
    pin = assets.hash_file(manifest)
    build_path = directory/"release-build.json"
    build, _ = assets.read_json(build_path)
    build.update(schema_version=2, git=snapshot["git"], source_inputs=snapshot, tools=tools,
                 candidate_manifest_sha256=pin)
    native, frontend, freeze = build["commands"]
    frontend["arguments"].extend(["-Release", "-PythonExecutable", "{python}"])
    def step(operation):
        args = [str(root/"scripts/validation/release_source.py"), operation, "--root", "{root}", "--record", "source.json",
                "--native-tools", "native.json"]
        if operation == "capture":
            args.extend(["--tool-paths", "paths.json"])
        return {"exit_code": 0, "arguments": args}
    build["commands"] = [step("capture"), native, frontend, step("check"), freeze, step("check")]
    write(build_path, build)
    return install.verify_bundle(root, directory, pin, assets.hash_file(build_path))


def install_receipt(bundle):
    retained = {"sqlite_integrity": "ok", "synthetic_rows": 1,
                "sha256": {key: "a"*64 for key in ("database", "policy", "credential")}}
    served = {name: {"http_status": 200, "expected_sha256": digest, "sha256": digest,
                     "bytes": (bundle.directory/"ui"/name).stat().st_size}
              for name, digest in bundle.candidate["files"].items()}
    boot = {"label": "installed_current", "candidate_manifest_sha256": bundle.manifest_sha256,
            "executable_sha256": bundle.candidate["executable"]["sha256"], "served_files": served,
            "stages": [{"stage": "installed_process", "checks_passed": True, "descriptor_bound": True,
                        "shutdown_http_accepted": True, "owned_process_reaped": True, "forced_owned_process_stop": False,
                        "exit_code": 0}]}
    return {"schema_version": 1, "test_type": "frozen_release_install", "status": "PASS", "reason": None,
            "scenario": "fresh", "run_id": "0123456789abcdef"*2, "case_id": "manual_install_fresh",
            "candidate_manifest_sha256": bundle.manifest_sha256, "build_report_sha256": bundle.build_sha256,
            "git": bundle.candidate["git"], "source_input_attestation": "MATCHED",
            "executable_sha256": bundle.candidate["executable"]["sha256"], "prior_source": "empty_directory", "fault": None,
            "scope": "same-host disposable project directory", "clean_machine_observed": False,
            "cleanup": {"confirmed": True, "fixture_removed": True, "owned_product_processes_reaped": True},
            "installed_before": {}, "installed_after": bundle.expected, "prior_programs_retained_in_place": {},
            "protected_before": retained, "protected_after": retained,
            "stages": [{"bundle": "current", "operation": "install", "fault_injected": False, "process_start_attempts": 0,
                        "install": {"exit_code": 0, "installation": {"status": "published", "backup": None}},
                        "protected": retained, "local_diagnostic": CANARY}], "post_install_smokes": [boot],
            "observation": CANARY}


class ExportTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temps = tempfile.TemporaryDirectory(prefix="verified export fixtures ")
        cls.addClassCleanup(cls.temps.cleanup)
        cls.base = Path(cls.temps.name)
        cls.bundle = attested_bundle(cls.base/"v2")

    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=self.base)
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.location = self.work/"bundle"
        shutil.copytree(self.bundle.directory, self.location)
        self.receipt = self.work/"private receipt.json"
        write(self.receipt, install_receipt(self.bundle))
        self.output = self.work/"public"

    def export(self, **changes):
        options = dict(root=self.bundle.root, directory=self.location, manifest_pin=self.bundle.manifest_sha256,
                       build_pin=self.bundle.build_sha256, install_report=self.receipt, output=self.output)
        options.update(changes)
        return exporter.export(**options)

    def test_exports_only_verified_bytes_generates_sidecars_and_projects_private_receipt(self):
        for name in ("http/requests.json", ".source-check/paths.json", "runtime/children.raw",
                     "candidate-manifest.sha256", "release-build.sha256", "public-install.json"):
            write(self.location/name, CANARY.encode("ascii"))
        with contextlib.redirect_stdout(io.StringIO()) as stdout:
            code = exporter.main(["--root", str(self.bundle.root), "--bundle", str(self.location),
                                  "--manifest-sha256", self.bundle.manifest_sha256,
                                  "--build-report-sha256", self.bundle.build_sha256,
                                  "--install-report", str(self.receipt), "--output", str(self.output)])
        self.assertEqual(code, 0)
        self.assertNotIn(CANARY, stdout.getvalue())
        self.assertEqual({p.name for p in self.output.iterdir()}, {"distributable", "public-install.json"})
        distribution = self.output/"distributable"
        expected = exporter.distribution_pins(self.bundle)
        for name in exporter.FORMAL_MANIFESTS:
            side = Path(name).with_suffix(".sha256").name
            self.assertEqual((distribution/side).read_bytes(), (expected[name]+"  "+name+"\n").encode("ascii"))
            expected[side] = assets.hash_file(distribution/side)
        self.assertEqual(install.files_under(distribution), expected)
        exported = install.verify_bundle(self.bundle.root, distribution, self.bundle.manifest_sha256, self.bundle.build_sha256)
        self.assertEqual((exported.expected, exported.source_input_attestation), (self.bundle.expected, "MATCHED"))
        public, _ = assets.read_json(self.output/"public-install.json")
        self.assertEqual(public["install_report_sha256"], assets.hash_file(self.receipt))
        self.assertEqual(public["source_inputs_sha256"], self.bundle.candidate["ui_build"]["source_inputs_sha256"])
        self.assertEqual(public["stages"][1]["verified_ui_files"], len(self.bundle.candidate["files"]))
        for name in ("protected_before", "process_start_attempts", "local_diagnostic", CANARY):
            self.assertNotIn(name, json.dumps(public))
        self.assertTrue(all(CANARY.encode() not in p.read_bytes() for p in self.output.rglob("*") if p.is_file()))

    def test_rejects_failed_incomplete_unbound_receipt_before_creating_output(self):
        for changes in ({"status": "FAIL"}, {"scenario": "rollback"}, {"cleanup": {"confirmed": True}},
                        {"executable_sha256": "1"*64}, {"candidate_manifest_sha256": "3"*64},
                        {"build_report_sha256": "e"*64}, {"git": {"sha": "a"*40, "dirty": False}},
                        {"source_input_attestation": "LEGACY_BYTES_ONLY"}, {"installed_after": {}},
                        {"post_install_smokes": []}, {"stages": []}, {"case_id": CANARY}):
            with self.subTest(fields=changes):
                evidence = install_receipt(self.bundle)
                evidence.update(changes)
                # The bundle and receipt are verified independently. Exercise every receipt binding without re-parsing JS.
                with self.assertRaises(exporter.ExportRejected):
                    exporter.public_receipt(evidence, "a"*64, self.bundle)
        failed = install_receipt(self.bundle)
        failed["post_install_smokes"][0]["served_files"]["index.html"]["sha256"] = "1"*64
        write(self.receipt, failed)
        with self.assertRaisesRegex(exporter.ExportRejected, "HTTP"):
            self.export()
        self.assertFalse(self.output.exists())

    def test_wrong_pins_and_unknown_files_inside_managed_trees_are_rejected(self):
        for pins in ({"manifest_pin": "1"*64}, {"build_pin": "2"*64}):
            with self.subTest(pins=pins), self.assertRaises(exporter.ExportRejected):
                self.export(**pins)
        for name in ("bin/stray.exe", "program-files/private.txt", "ui/assets/private.txt"):
            with self.subTest(name=name):
                write(self.location/name, CANARY.encode("ascii"))
                with self.assertRaises(exporter.ExportRejected):
                    self.export()
                self.assertFalse(self.output.exists())
                (self.location/name).unlink()

    def test_byte_only_v1_provenance_cannot_be_exported(self):
        legacy = synthetic_bundle(self.work/"legacy", "legacy", [])
        with self.assertRaisesRegex(exporter.ExportRejected, "attestations"):
            self.export(root=legacy.root, directory=legacy.directory, manifest_pin=legacy.manifest_sha256, build_pin=legacy.build_sha256)
        self.assertFalse(self.output.exists())

    def test_compile_receipts_survive_relocation_and_reject_replaced_bytes(self):
        build_path = self.location/'release-build.json'
        build, _ = assets.read_json(build_path)
        records = {}
        for role, nonce in [('native', 'a'), ('ui', 'b')]:
            receipt = {'schema_version': 1, 'kind': 'windows_compile_lifecycle', 'compile_kind': 'build',
                       'status': 'PASS', 'reason': None, 'cargo_sha256': '9'*64, 'linker_sha256': '9'*64,
                       'cargo_exit_code': 0, 'active_at_cargo_exit': 0, 'active_after_cleanup': 0,
                       'invocation_id': nonce*12+'4'+nonce*3+'8'+nonce*15, 'cargo_argv_sha256': nonce*64,
                       'cleanup': {'confirmed': True, 'job_termination_requested': False},
                       'helper': {'disposition': 'absent', 'pid': None, 'sha256': None, 'wait_ms': 0,
                                  'termination_requested': False, 'exit_code': None}}
            side = self.location/'compiler-receipts'/(role+'.json')
            write(side, receipt)
            records[role] = {'receipt': receipt, 'sha256': assets.hash_file(side)}
        build['compiler_receipts'] = records
        write(build_path, build)
        build_pin = assets.hash_file(build_path)
        receipt = install_receipt(self.bundle)
        receipt['build_report_sha256'] = build_pin
        write(self.receipt, receipt)
        self.export(build_pin=build_pin)
        relocated = self.output/'distributable'
        verified = install.verify_bundle(self.bundle.root, relocated, self.bundle.manifest_sha256, build_pin)
        self.assertEqual(verified.expected, self.bundle.expected)
        for role in records:
            side = 'compiler-receipts/'+role+'.json'
            self.assertEqual(assets.hash_file(relocated/side), records[role]['sha256'])
            self.assertNotIn(side, verified.expected)  # Proofs never become installed program files.
        (relocated/'compiler-receipts/native.json').write_bytes(b'{}')
        with self.assertRaises(ValueError):
            install.verify_bundle(self.bundle.root, relocated, self.bundle.manifest_sha256, build_pin)

    def test_late_changes_and_concurrent_output_reservation_cannot_publish(self):
        verified_stage = exporter.files_under
        for change in ("bundle", "receipt", "reserve"):
            with self.subTest(change=change):
                def inspect_dist(directory):
                    inventory = verified_stage(directory)
                    if change == "bundle":
                        write(self.location/"bin/tutorctl.exe", b"replaced after copy")
                    elif change == "receipt":
                        with self.receipt.open("ab") as handle:
                            handle.write(b" ")
                    else:
                        self.output.mkdir()
                        write(self.output/"keep.txt", b"original")
                    return inventory
                with patch.object(exporter, "files_under", side_effect=inspect_dist):
                    with self.assertRaises((ValueError, FileExistsError)):
                        self.export()
                if change == "reserve":
                    self.assertEqual({p.name for p in self.output.iterdir()}, {"keep.txt"})
                else:
                    self.assertFalse(self.output.exists())
                shutil.copyfile(self.bundle.directory/"bin/tutorctl.exe", self.location/"bin/tutorctl.exe")
                write(self.receipt, install_receipt(self.bundle))

    def test_existing_output_and_private_diagnostics_are_never_overwritten_or_printed(self):
        self.output.mkdir()
        write(self.output/"keep", b"existing")
        with self.assertRaisesRegex(exporter.ExportRejected, "already exists"):
            self.export()
        self.assertEqual((self.output/"keep").read_bytes(), b"existing")
        (self.output/"keep").unlink()
        self.output.rmdir()
        write(self.receipt, b'{"schema_version":1,"'+CANARY.encode()+b'":1,"'+CANARY.encode()+b'":2}')
        with contextlib.redirect_stderr(io.StringIO()) as error:
            result = exporter.main(["--root", str(self.bundle.root), "--bundle", str(self.location),
                                    "--manifest-sha256", self.bundle.manifest_sha256,
                                    "--build-report-sha256", self.bundle.build_sha256,
                                    "--install-report", str(self.receipt), "--output", str(self.output)])
        self.assertNotEqual(result, 0)
        self.assertNotIn(CANARY, error.getvalue())
        self.assertNotIn(str(self.work), error.getvalue())
        self.assertFalse(self.output.exists())


if __name__ == "__main__":
    unittest.main()
