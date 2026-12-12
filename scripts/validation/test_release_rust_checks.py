"""Exercise Cargo's real evidence shapes without starting the project backend."""
import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import unittest
from unittest.mock import patch

import release_rust_checks as rust
from release_artifacts import ArtifactError, hash_file


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def artifact(root, package, output, kind="lib", testing=True, source=None, fresh=False):
    source = source or ("src/lib.rs" if kind == "lib" else "src/main.rs")
    executable = output/"debug/probe"
    return json.dumps({"reason": "compiler-artifact", "fresh": fresh, "manifest_path": str(root/"rust"/package/"Cargo.toml"),
                       "filenames": [str(executable)], "profile": {"test": testing},
                       "target": {"kind": [kind], "src_path": str(root/"rust"/package/source)}, "executable": str(executable) if testing else None})


def wasm_event(root, target):
    package = root/"rust/tutor-ui"
    path = str(target/"debug/tutor-ui.wasm")
    return {"reason": "compiler-artifact", "fresh": False, "manifest_path": str(package/"Cargo.toml"),
            "profile": {"test": False}, "target": {"kind": ["bin"], "name": "tutor-ui", "src_path": str(package/"src/main.rs")},
            "executable": path, "filenames": [path]}


def harness(source, rows=(), filtered=0, executable="target/debug/fixture"):
    counts = {outcome: sum(result == outcome for name, result in rows) for outcome in ("ok", "FAILED", "ignored")}
    status = "FAILED" if counts["FAILED"] else "ok"
    return [f"    Running {source} ({executable})", f"running {len(rows)} tests",
            *[f"test {name} ... {result}" for name, result in rows],
            f"test result: {status}. {counts['ok']} passed; {counts['FAILED']} failed; {counts['ignored']} ignored; 0 measured; {filtered} filtered out; finished in 0.01s"]


DONE = json.dumps({"reason": "build-finished", "success": True})


class RustEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="cargo receipt fixtures ")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.target = self.root/"target/fixture"

    def analyze(self, mode, lines, code=0):
        package = "tutor-ui" if mode in ("ui", "wasm") else "ai-tutor"
        return rust.parse_log(lines, mode, self.root, package, self.target, code)

    def test_exact_named_onnx_empty_wrong_ignored_and_wrong_harness_are_distinct(self):
        compiled = [artifact(self.root, "ai-tutor", self.target), DONE]
        for source, rows, outcome in [("unittests src/lib.rs", [(rust.FACE, "ok")], 0),
                    ("unittests src/lib.rs", [], 3), ("unittests src/lib.rs", [(rust.FACE, "ignored")], 3),
                    ("unittests src/lib.rs", [("unrelated", "ok")], 3),
                    ("tests/different.rs", [(rust.FACE, "ok")], 3)]:
            with self.subTest(source=source, rows=rows):
                observed = self.analyze("face", [*compiled, *harness(source, rows, 80)])
                self.assertEqual(observed[2], outcome)
                self.assertEqual(observed[3]["counts"]["filtered_out"], 80)
                self.assertEqual(observed[3]["counts"]["ignored"], sum(r == "ignored" for _, r in rows))

    def test_backend_needs_each_actual_integration_harness_and_records_partial_failures(self):
        tests = self.root/"rust/ai-tutor/tests"
        tests.mkdir(parents=True)
        for name in ("archive.rs", "startup.rs"):
            (tests/name).touch()
        compiled = [artifact(self.root, "ai-tutor", self.target), artifact(self.root, "ai-tutor", self.target, "test"), DONE]
        units = harness("unittests src/lib.rs", [("synthetic::unit", "ok"), ("hardware_opt_in", "ignored")])
        first = harness("rust\\ai-tutor\\tests\\archive.rs", [("store", "ok")])
        second = harness("tests/startup.rs", [("starts", "ok")])
        status, _, _, observation = self.analyze("backend", [*compiled, *units, *first, *second])
        self.assertEqual(status, "PASS")
        self.assertEqual(observation["executed_tests"], 3)
        self.assertEqual(observation["counts"]["ignored"], 1)
        self.assertEqual(self.analyze("backend", [*compiled, *units, *first])[2], 3)
        for rows in ([], [("only_ignored", "ignored")]):
            self.assertEqual(self.analyze("backend", [*compiled, *units, *first, *harness("tests/startup.rs", rows)])[2], 3)
        failed = harness("tests/startup.rs", [("starts", "FAILED")])
        outcome = self.analyze("backend", [*compiled, *units, *failed], code=101)
        self.assertEqual(outcome[:3], ("FAIL", "PRODUCT_ASSERTION", 1))
        self.assertEqual(outcome[3]["failed_test_names"], ["starts"])

    def test_claimed_summary_without_assertions_is_not_a_product_result(self):
        lines = [artifact(self.root, "tutor-ui", self.target, "bin"), DONE,
                 *harness("unittests src/main.rs", [("synthetic", "ok")])]
        lines.pop(-2)
        with self.assertRaisesRegex(ArtifactError, "row count"):
            self.analyze("ui", lines)
        lines = [artifact(self.root, "ai-tutor", self.target), DONE,
                 *harness("unittests src/lib.rs", [("other", "FAILED")])]
        self.assertEqual(self.analyze("face", lines, 101)[2], 3)

    def test_full_suites_reject_any_filtered_tests(self):
        for mode, package, kind, source in (("ui", "tutor-ui", "bin", "unittests src/main.rs"),
                                            ("backend", "ai-tutor", "lib", "unittests src/lib.rs")):
            lines = [artifact(self.root, package, self.target, kind), DONE, *harness(source, [("one", "ok")], filtered=50)]
            result = self.analyze(mode, lines)
            self.assertEqual(result[:3], ("NOT_RUN", "EXECUTOR_ERROR", 3))
            self.assertEqual(result[3]["counts"]["filtered_out"], 50)

    def test_dependency_and_toolchain_gaps_are_different_from_build_errors(self):
        cases = [(["error: no matching package named `crate` found", "As a reminder, you're using offline mode (--offline)"], 2),
                 (["Caused by:", "  attempting to make an HTTP request, but --offline was specified"], 2),
                 (["error: failed to get library", "can't checkout from 'https://example.invalid' in offline mode"], 2),
                 (["No usable x64 MSVC toolchain. Install ..."], 2), (["error: Unable to find libclang"], 2),
                 (["error: no matching package named `crate` found"], 3),
                 (["error[E0000]: compilation failed", json.dumps({"reason": "build-finished", "success": False})], 3),
                 (["the lock file requires changes but --locked was passed"], 3)]
        for lines, expected in cases:
            with self.subTest(lines=lines):
                result = self.analyze("ui", lines, 101)
                self.assertEqual(result[2], expected)

    def test_wasm_requires_current_package_and_target_compile_evidence_without_test_counts(self):
        target = self.root/"target/wasm32-unknown-unknown"
        event = wasm_event(self.root, target)
        path = Path(event["executable"])
        path.parent.mkdir(parents=True)
        module = rust.WASM_HEADER + b"\x00\x05\x04meta"
        path.write_bytes(module)

        def check(events):
            lines = [json.dumps(e) for e in events] + [DONE]
            wasm = rust.WasmArtifact(self.root, target)
            for line in lines:
                wasm.observe(line.encode())
            return rust.parse_log(lines, "wasm", self.root, "tutor-ui", target, 0, wasm_artifact=wasm)

        result = check([event])
        self.assertEqual(result[:3], ("PASS", None, 0))
        self.assertEqual(result[3]["executed_tests"], 0)
        sha = hashlib.sha256(module).hexdigest()
        self.assertEqual(result[3]["wasm_artifact"], {"file_under_target": "debug/tutor-ui.wasm", "bytes": len(module),
                                                     "compiler_artifact_sha256": sha, "after_build_sha256": sha})
        metadata = str(path.with_suffix(".rmeta"))
        for changes in ({"manifest_path": str(self.root/"other/Cargo.toml")}, {"fresh": True}, {"profile": {"test": True}},
                        {"target": {**event["target"], "src_path": str(self.root/"other.rs")}},
                        {"target": {**event["target"], "name": "other"}}, {"target": {**event["target"], "kind": ["lib"]}},
                        {"executable": None}, {"executable": metadata, "filenames": [metadata]},
                        {"filenames": [event["executable"], metadata]}, {"filenames": [event["executable"]]*2},
                        {"executable": str(target/"release/tutor-ui.wasm"), "filenames": [str(target/"release/tutor-ui.wasm")]}):
            with self.subTest(changes=changes):
                self.assertEqual(check([{**event, **changes}])[:3], ("NOT_RUN", "EXECUTOR_ERROR", 3))
        self.assertEqual(check([event, event])[2], 3)
        for bad in (b"", b"\x00asm", b"\x00asm\x02\x00\x00\x00", b"abcdefgh"):
            with self.subTest(wasm=bad):
                path.write_bytes(bad)
                self.assertEqual(check([event])[2], 3)
        path.unlink()
        self.assertEqual(check([event])[2], 3)
        path.mkdir()
        self.assertEqual(check([event])[2], 3)

    def test_command_fixes_feature_filter_no_network_and_target(self):
        for mode in rust.MODES:
            argv, _, target, directory = rust.command(mode, self.root, Path("powershell"), self.root/"owned target")
            self.assertIn("--offline", argv)
            self.assertIn("--locked", argv)
            self.assertEqual(directory.name, target)
            self.assertEqual(argv[argv.index("--target-dir")+1], str(self.root/"owned target"))
            self.assertEqual("windows-diagnostics" in argv, mode == "backend")
            self.assertEqual(rust.FACE in argv, mode == "face")
            self.assertEqual("--exact" in argv, mode == "face")
        self.assertIn("fn native_face_model_contract_and_blank_inference()", (ROOT/"rust/ai-tutor/src/vision.rs").read_text(encoding="utf-8"))

    def test_compiler_phase_cannot_execute_tests_or_inherit_test_filters(self):
        for mode in rust.MODES:
            argv, _, _, _ = rust.command(mode, self.root, Path('powershell'), self.root/'owned target')
            compiled, kind = rust.compile_command(argv)
            self.assertNotIn('--', compiled)
            self.assertNotIn(rust.FACE, compiled)
            self.assertNotIn('--exact', compiled)
            self.assertEqual('--no-run' in compiled, mode != 'wasm')
            self.assertEqual(kind, 'build' if mode == 'wasm' else 'test_no_run')
            self.assertEqual(compiled[compiled.index('--target-dir')+1], str(self.root/'owned target'))

    def test_real_test_child_cannot_inherit_compile_cleanup_permission(self):
        log = self.root/'child.log'
        code = "import os,json; print(json.dumps([os.environ.get(k) for k in ('AI_TUTOR_COMPILE_RECEIPT','AI_TUTOR_COMPILE_PYTHON')]))"
        with patch.dict(os.environ, AI_TUTOR_COMPILE_RECEIPT='forbidden', AI_TUTOR_COMPILE_PYTHON='forbidden'):
            result = rust.invoke([sys.executable, '-I', '-c', code], self.root, log, lambda row: None)
        self.assertEqual(result, 0)
        self.assertEqual(json.loads(log.read_text()), [None, None])

    def test_running_test_must_match_observed_compiler_executable_and_source(self):
        executable = self.target/"debug/probe"
        executable.parent.mkdir(parents=True)
        executable.write_bytes(b"initial fixture binary")
        tracker = rust.TestPrograms(self.root, "tutor-ui", self.target)
        tracker.observe(artifact(self.root, "tutor-ui", self.target, "bin").encode())
        for source, path, detail in (("src/main.rs", self.target/"debug/stale", "no recorded"),
                                     ("tests/unrelated.rs", executable, "source differs")):
            with self.subTest(source=source, path=path), self.assertRaisesRegex(ArtifactError, detail):
                tracker.verify([{"harness": source, "cargo_program": str(path)}])
        before = hash_file(executable)
        executable.write_bytes(b"changed after Cargo announced this binary")
        with self.assertRaisesRegex(ArtifactError, before):
            tracker.verify([{"harness": "src/main.rs", "cargo_program": str(executable)}])

    def test_compiler_artifact_outside_requested_target_is_not_hashed(self):
        tracker = rust.TestPrograms(self.root, "tutor-ui", self.target)
        with patch.object(rust, "hash_file", side_effect=AssertionError):
            tracker.observe(artifact(self.root, "tutor-ui", self.root/"outside", "bin").encode())
        with self.assertRaisesRegex(ArtifactError, "outside"):
            tracker.verify([])

    def test_old_cache_artifact_cannot_supply_the_first_observed_build(self):
        tracker = rust.TestPrograms(self.root, "tutor-ui", self.target)
        with patch.object(rust, "hash_file", side_effect=AssertionError):
            tracker.observe(artifact(self.root, "tutor-ui", self.target, "bin", fresh=True).encode())
        with self.assertRaisesRegex(ArtifactError, "cached"):
            tracker.verify([])


class RustDispatchTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="cargo dispatch fixtures ")
        self.addCleanup(self.temp.cleanup)
        self.work = Path(self.temp.name)
        self.checkout = self.work/"source"
        catalog = self.checkout/"scripts/validation/release_cases_v1.json"
        catalog.parent.mkdir(parents=True)
        shutil.copyfile(HERE/"release_cases_v1.json", catalog)
        self.args = rust.parser().parse_args(["--root", str(self.checkout), "--exe", str(self.work/"ai-tutor.exe"),
              "--ui", str(self.work/"ui"), "--manifest", str(self.work/"manifest.json"), "--manifest-sha256", "9"*64,
              "--powershell", sys.executable, "--mode", "ui", "--output", str(self.work/"probe"), "--report", str(self.work/"receipt.json")])
        self.record = {"git": {"sha": "a"*40, "dirty": False}, "executable": {"sha256": "b"*64}}
        self.stack = contextlib.ExitStack()
        self.addCleanup(self.stack.close)
        self.stack.enter_context(contextlib.redirect_stdout(io.StringIO()))

    def report(self):
        return json.loads(self.args.report.read_bytes())

    def test_windows_preflight_gate_does_not_launch(self):
        with patch.object(rust, "verified", return_value=self.record), \
             patch.object(rust, "check_requirements", return_value=[{"reason": "ENV_REQUIRED", "detail": "Windows x64 required"}]):
            self.assertEqual(rust.run(self.args, launcher=lambda *args: self.fail("Cargo launch")), 2)
        self.assertFalse(self.report()["cleanup"]["cargo_started"])

    def test_actual_synthetic_child_output_is_pinned_and_failed_assertion_is_retained(self):
        target = rust.command("ui", self.checkout, Path(sys.executable), self.args.output/"cargo-build")[3]
        executable = target/"debug/probe"
        lines = [artifact(self.checkout, "tutor-ui", target, "bin"), DONE,
                 *harness("unittests src/main.rs", [("title", "FAILED")], executable=executable)]
        def launch(argv, root, log, observe):
            build_dir = Path(argv[argv.index("--target-dir")+1])
            self.assertEqual(build_dir, self.args.output/"cargo-build")
            self.assertEqual(list(build_dir.iterdir()), [])
            executable.parent.mkdir(parents=True)
            executable.write_bytes(b"synthetic test program")
            return rust.invoke([sys.executable, "-I", "-c", "import sys; print(sys.argv[1]); sys.exit(101)", "\n".join(lines)], root, log, observe)
        with patch.object(rust, "verified", return_value=self.record), patch.object(rust, "check_requirements", return_value=[]):
            self.assertEqual(rust.run(self.args, launcher=launch), 1)
        receipt = self.report()
        self.assertEqual(receipt["observation"]["failed_test_names"], ["title"])
        programs = receipt["observation"]["native_test_executables"]
        self.assertEqual(programs, [{"harness": "src/main.rs", "file_under_target": "debug/probe", "libtest_started": True,
                                    "compiler_artifact_sha256": hashlib.sha256(b"synthetic test program").hexdigest(),
                                    "after_run_sha256": hashlib.sha256(b"synthetic test program").hexdigest()}])
        self.assertEqual(receipt["evidence_files"], {"probe/cargo-output.log": hash_file(self.args.output/"cargo-output.log")})
        self.assertTrue(receipt["cleanup"]["target_directory_removed"])
        self.assertFalse((self.args.output/"cargo-build").exists())

    def test_empty_stdout_is_a_recorded_executor_error_even_with_zero_exit(self):
        def empty(argv, root, path, observe):
            path.touch()
            return 0
        with patch.object(rust, "verified", return_value=self.record), patch.object(rust, "check_requirements", return_value=[]):
            self.assertEqual(rust.run(self.args, launcher=empty), 3)
        receipt = self.report()
        self.assertEqual(receipt["evidence_files"], {"probe/cargo-output.log": hashlib.sha256(b"").hexdigest()})
        self.assertEqual(receipt["cargo_output_bytes"], 0)
        self.assertTrue(receipt["cleanup"]["confirmed"])

    def test_wasm_dispatch_rechecks_all_bytes_after_live_event_before_removing_target(self):
        # A valid custom section spans the hash reader boundary. Only its final byte changes.
        original = rust.WASM_HEADER + b"\x00\x82\x80\x40\x01x" + b"a"*(1024*1024)
        self.args.mode = "wasm"
        for scenario in ("stable", "changed", "deleted", "late", "unobserved", "duplicate-log"):
            with self.subTest(scenario=scenario):
                self.args.output, self.args.report = self.work/scenario, self.work/(scenario+".json")
                target = self.args.output/"cargo-build/wasm32-unknown-unknown"
                event = json.dumps(wasm_event(self.checkout, target))
                wasm = target/"debug/tutor-ui.wasm"

                def launch(argv, root, log, observe):
                    self.assertEqual(argv[argv.index("--target-dir")+1], str(self.args.output/"cargo-build"))
                    wasm.parent.mkdir(parents=True)
                    if scenario != "late":
                        wasm.write_bytes(original)
                    if scenario != "unobserved":
                        observe(event.encode())
                    if scenario == "changed":
                        with wasm.open("r+b") as stream:
                            stream.seek(-1, os.SEEK_END)
                            stream.write(b"b")
                    elif scenario == "deleted":
                        wasm.unlink()
                    elif scenario == "late":
                        wasm.write_bytes(original)
                    log.write_text("\n".join(([event]*2 if scenario == "duplicate-log" else [event])+[DONE]), encoding="utf-8")
                    return 0

                with patch.object(rust, "verified", return_value=self.record), patch.object(rust, "check_requirements", return_value=[]):
                    self.assertEqual(rust.run(self.args, launcher=launch), 0 if scenario == "stable" else 3)
                receipt = self.report()
                self.assertTrue(receipt["cleanup"]["target_directory_removed"])
                self.assertFalse(target.exists())
                if scenario == "stable":
                    recorded = receipt["observation"]["wasm_artifact"]
                    self.assertEqual(recorded["bytes"], len(original))
                    self.assertEqual(recorded["compiler_artifact_sha256"], hashlib.sha256(original).hexdigest())
                    self.assertEqual(recorded["after_build_sha256"], recorded["compiler_artifact_sha256"])
                    self.assertEqual(receipt["observation"]["executed_tests"], 0)
                else:
                    self.assertEqual(receipt["reason"], "EXECUTOR_ERROR")
                    self.assertNotIn("wasm_artifact", receipt["observation"])

    def test_source_drift_after_positive_child_stays_executor_error(self):
        target = rust.command("ui", self.checkout, Path(sys.executable), self.args.output/"cargo-build")[3]
        executable = target/"debug/probe"
        def positive(argv, root, path, observe):
            executable.parent.mkdir(parents=True)
            executable.write_bytes(b"synthetic test program")
            lines = [artifact(root, "tutor-ui", target, "bin"), DONE, *harness("unittests src/main.rs", [("title", "ok")], executable=executable)]
            for line in lines:
                observe(line.encode())
            path.write_text("\n".join(lines), encoding="utf-8")
            return 0
        with patch.object(rust, "verified", side_effect=[self.record, ArtifactError("change of source")]), \
             patch.object(rust, "check_requirements", return_value=[]):
            self.assertEqual(rust.run(self.args, launcher=positive), 3)
        self.assertEqual(self.report()["reason"], "EXECUTOR_ERROR")


if __name__ == "__main__":
    unittest.main()
