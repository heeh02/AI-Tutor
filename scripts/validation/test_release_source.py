"""Check source and packaging provenance, including actual Rustup selection across crate directories."""
import copy
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

import release_source as source
from release_artifacts import create_candidate, verify_candidate
from test_release_artifacts import ROOT, build_command, fixture_tools
from test_release_candidate_builder import git, init_repository, link_directory, short_path


def put(root, name, data):
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data if isinstance(data, bytes) else data.encode("utf-8"))
    return path


def prepare_checkout(root):
    put(root, ".gitignore", "target/\nruntime/\n__pycache__/\nmodels/companion/*.glb\n*.local.rs\nfrontend/dist/\n")
    put(root, "Cargo.toml", "[workspace]\nmembers = []\n")
    put(root, "Cargo.lock", "version = 3\n")
    put(root, "rust/tutor-ui/src/main.rs", "fn main() {}\n")
    put(root, "scripts/validation/teaching.json", "{}\n")
    put(root, "prompts/中文 prompt.md", "学习\n")
    put(root, "scripts/omni-service/vendor/__init__.py", b"")
    put(root, "frontend/index.html", '<script type="module" src="/assets/bootstrap.js"></script>')
    put(root, "frontend/bootstrap.js", "import './tutor_ui.js';\n")
    put(root, "frontend/release_assets.json", json.dumps({"schema_version": 1,
        "static": ["index.html", "bootstrap.js"], "vendor_sha256": {}, "companion": ["whale.glb"],
        "generated": ["tutor_ui.js", "tutor_ui_bg.wasm"]}))
    model = put(root, "models/companion/whale.glb", b"pinned ignored model")
    put(root, "models/companion/whale-child.json", json.dumps({"schema_version": 1,
        "file": "models/companion/whale.glb", "file_sha256": hashlib.sha256(model.read_bytes()).hexdigest(), "textures": []}))
    for name in ("frontend/build.py", "frontend/build.ps1", "scripts/validation/release_artifacts.py", "scripts/validation/release_source.py",
                 "scripts/validation/release_module_graph.mjs", "scripts/vendor/es-module-lexer/lexer.mjs"):
        put(root, name, (ROOT / name).read_bytes())
    put(root, "scripts/build-rust.ps1", "& cargo @args\nexit $LASTEXITCODE\n")
    init_repository(root)


class SourceInventoryTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="release source ")
        self.addCleanup(temporary.cleanup)
        self.work = Path(temporary.name)
        self.root = self.work / "学习 工作区"
        self.ui = self.work / "内测 UI"
        self.main = "rust/tutor-ui/src/main.rs"
        self.json_input = "scripts/validation/teaching.json"
        prepare_checkout(self.root)

    def test_exact_clean_snapshot_relocates_and_excludes_generated_outputs(self):
        before = source.capture_snapshot(self.root, require_clean=True)
        rows = {record["path"]: record for record in before["files"]}
        self.assertIn("models/companion/whale.glb", rows)
        self.assertEqual(rows["scripts/omni-service/vendor/__init__.py"]["size"], 0)
        self.assertEqual(rows["prompts/中文 prompt.md"]["sha256"], hashlib.sha256("学习\n".encode()).hexdigest())
        relocated = self.work / "第二位置"
        shutil.copytree(self.root, relocated)
        put(relocated, "target/local.o", b"target product")
        put(relocated, "frontend/dist/bootstrap.js", "previous UI")
        put(relocated, "runtime/private.env", "private local value")
        self.assertEqual(before, source.capture_snapshot(relocated, require_clean=True))
        self.assertEqual(before, source.validate_snapshot(before, git=before["git"], require_clean=True))
        self.assertNotIn(str(self.work), json.dumps(before, ensure_ascii=False))

    def test_relocated_release_rechecks_inputs_drivers_ui_and_core_at_equal_length(self):
        names = ("scripts/validation/scenario.json", "scripts/validation/driver.py")
        put(self.root, ".gitattributes", "*.json text\n*.py text\n")
        # Both spellings encode identical Git text. Only the actual captured
        # checkout bytes distinguish these same-length inputs after relocation.
        original, replacement = b"1\r\n2\n", b"1\n2\r\n"
        for name in names:
            put(self.root, name, original)
        init_repository(self.root)
        env = fixture_tools(self.work / "synthetic tools", self.root)
        bundle = self.work / "original bundle"
        ui = bundle / "ui"
        built = subprocess.run(build_command(self.root, ui) + ["--release"], env=env, cwd=self.root,
                               capture_output=True, timeout=60)
        self.assertEqual(built.returncode, 0, built.stderr)
        exe = put(bundle, "bin/ai-tutor.exe", b"core candidate A")
        manifest = bundle / "candidate-manifest.json"
        expected = create_candidate(self.root, exe, ui, manifest)
        pin = source.hash_file(manifest)
        root = self.root.rename(self.work / "第二位置 源码")
        bundle = bundle.rename(self.work / "第二位置 包")
        args = (root, bundle / "bin/ai-tutor.exe", bundle / "ui", bundle / manifest.name, pin)
        self.assertEqual(verify_candidate(*args, recheck_source_inputs=True), expected)
        for name in names:
            with self.subTest(source=name):
                put(root, name, replacement)
                self.assertFalse(source.checkout_git(root)["dirty"])
                self.assertEqual(verify_candidate(*args), expected)
                with self.assertRaisesRegex(source.ArtifactError, name):
                    verify_candidate(*args, recheck_source_inputs=True)
                put(root, name, original)
        for path in (bundle / "ui/assets/bootstrap.js", bundle / "bin/ai-tutor.exe"):
            with self.subTest(artifact=path.name):
                before = path.read_bytes()
                path.write_bytes(before[:-1] + b"B")
                with self.assertRaisesRegex(source.ArtifactError, path.name):
                    verify_candidate(*args, recheck_source_inputs=True)
                path.write_bytes(before)

    def test_dirty_to_dirty_content_changes_identified_by_file(self):
        put(self.root, "unclean-note.txt", "ordinary developer edit")
        before = source.capture_snapshot(self.root)
        for name in (self.main, "frontend/bootstrap.js", "frontend/release_assets.json", "Cargo.lock", self.json_input):
            path = self.root / name
            original = path.read_bytes()
            with self.subTest(name=name):
                path.write_bytes(original + (b"import './child.js';\n" if name.endswith(".js") else b"\n"))
                after = source.capture_snapshot(self.root)
                self.assertEqual(after["git"], before["git"])
                self.assertTrue(after["git"]["dirty"])
                with self.assertRaisesRegex(source.ArtifactError, name):
                    source.check_unchanged(before, after)
                path.write_bytes(original)
        with self.assertRaisesRegex(source.ArtifactError, "clean Git"):
            source.capture_snapshot(self.root, require_clean=True)

    def test_ignored_rust_source_and_hidden_index_entry_cannot_claim_release(self):
        extra = put(self.root, "rust/tutor-ui/src/addition.local.rs", "fn ignored() {}")
        self.assertEqual(git(self.root, "status", "--porcelain"), b"")
        self.assertIn("rust/tutor-ui/src/addition.local.rs", [row["path"] for row in source.capture_snapshot(self.root)["files"]])
        with self.assertRaisesRegex(source.ArtifactError, "lack a committed pin"):
            source.capture_snapshot(self.root, require_clean=True)
        extra.unlink()
        git(self.root, "update-index", "--assume-unchanged", self.main)
        put(self.root, self.main, "fn changed() {}")
        self.assertEqual(git(self.root, "status", "--porcelain"), b"")
        with self.assertRaisesRegex(source.ArtifactError, "hidden from normal Git status"):
            source.capture_snapshot(self.root, require_clean=True)

    def test_release_rechecks_git_content_when_size_and_mtime_match_the_index(self):
        name = "scripts/validation/场景 输入.json"
        put(self.root, ".gitattributes", "scripts/validation/*.json text eol=crlf\n")
        original = b'{"scenario":1}\r\n'
        path = put(self.root, name, original)
        legacy = "docs/legacy-evidence.txt"
        legacy_bytes = b"an original CRLF receipt\r\n"
        put(self.root, legacy, legacy_bytes)
        # Exercise Git's stat cache even on systems with high-resolution ctime.
        git(self.root, "config", "core.trustctime", "false")
        git(self.root, "config", "core.checkStat", "minimal")
        earlier = time.time() - 60
        os.utime(path, (earlier, earlier))
        init_repository(self.root)
        git(self.root, "config", "core.autocrlf", "true")
        self.assertEqual(git(self.root, "cat-file", "blob", "HEAD:" + name), original.replace(b"\r\n", b"\n"))
        self.assertEqual(git(self.root, "cat-file", "blob", "HEAD:" + legacy), legacy_bytes)
        snapshot = source.capture_snapshot(self.root, require_clean=True)
        records = {row["path"]: row["sha256"] for row in snapshot["files"]}
        self.assertEqual(records[name], hashlib.sha256(original).hexdigest())
        self.assertEqual(records[legacy], hashlib.sha256(legacy_bytes).hexdigest())

        previous = path.stat()
        path.write_bytes(original.replace(b"1", b"2"))
        os.utime(path, ns=(previous.st_atime_ns, previous.st_mtime_ns))
        self.assertEqual(path.stat().st_size, previous.st_size)
        self.assertEqual(git(self.root, "status", "--porcelain"), b"")
        result = subprocess.run(build_command(self.root, self.ui) + ["--release"], cwd=self.root,
                                env={**os.environ, "PYTHONIOENCODING": "utf-8"}, capture_output=True, timeout=30)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(f"committed Git blob: {name}".encode(), result.stderr)
        self.assertFalse(self.ui.exists())

    def test_release_detects_tracked_file_replaced_between_git_and_raw_reads(self):
        path = self.root / self.json_input
        committed = path.read_bytes()
        run = subprocess.run

        def replace_after_git_read(argv, **kwargs):
            result = run(argv, **kwargs)
            if argv[-2:] == ["hash-object", "--stdin-paths"]:
                path.write_bytes(b"[]\n")
            return result

        self.assertEqual(len(committed), len(b"[]\n"))
        with mock.patch.object(subprocess, "run", side_effect=replace_after_git_read):
            with self.assertRaisesRegex(source.ArtifactError, "changed during Git blob verification: " + self.json_input):
                source.capture_snapshot(self.root, require_clean=True)

    def test_missing_tracked_file_and_replaced_ignored_pin_are_errors(self):
        path = self.root / "models/companion/whale.glb"
        original = path.read_bytes()
        path.write_bytes(b"different")
        with self.assertRaisesRegex(source.ArtifactError, "SHA-256 mismatch.*whale.glb"):
            source.capture_snapshot(self.root, require_clean=True)
        path.write_bytes(original)
        (self.root / self.main).unlink()
        with self.assertRaisesRegex(source.ArtifactError, self.main):
            source.capture_snapshot(self.root)

    def test_redirected_source_rejected(self):
        path = self.root / self.main
        external = self.work / "external.rs"
        path.rename(external)
        try:
            path.symlink_to(external)
        except OSError as exc:
            self.skipTest(f"cannot create file symlink: {exc}")
        with self.assertRaisesRegex(source.ArtifactError, "symlink|redirected"):
            source.capture_snapshot(self.root)

    @unittest.skipUnless(os.name == "nt", "requires real Windows junctions")
    def test_explicit_windows_tool_must_not_traverse_a_junction(self):
        binary = put(self.work, "编译 工具/wasm-bindgen.exe", b"tool bytes")
        redirected = self.work / "alternate tools"
        link_directory(binary.parent, redirected)
        with self.assertRaisesRegex(source.ArtifactError, "reparse point"):
            source.selected_binary(str(redirected / binary.name), self.root)

    @unittest.skipUnless(os.name == "nt", "requires real Windows 8.3 aliases")
    def test_explicit_short_windows_tool_resolves_to_the_same_regular_file(self):
        binary = put(self.work, "编译 工具/wasm-bindgen.exe", b"tool bytes")
        alias = short_path(binary)
        if alias == binary:
            self.skipTest("the temporary volume does not expose a distinct DOS alias")
        self.assertEqual(source.selected_binary(str(alias), self.root), binary.resolve(strict=True))

    def test_record_checks_digest_order_modes_duplicate_and_portable_paths(self):
        snapshot = source.capture_snapshot(self.root)
        for path in ("../wrong", "C:/leak", "\\\\shared/file", "src/NUL.rs", "src/a. ", "src/x%2Fz", "src/CHILDR~1.RS", "src/e\u0301.rs"):
            with self.subTest(path=path), self.assertRaises(source.ArtifactError):
                source.check_paths([path])
        for names in (["src/a", "src/a"], ["SRC/a.rs", "src/b.rs"], ["src/a.rs", "src/a.rs/child"]):
            with self.subTest(names=names), self.assertRaises(source.ArtifactError):
                source.check_paths(names)
        for mutation in (lambda s: s["files"].reverse(), lambda s: s["files"][0].update(size=True),
                         lambda s: s["files"][0].update(mode="120000"), lambda s: s.update(sha256="0"*64),
                         lambda s: s["files"].pop(next(i for i,row in enumerate(s["files"]) if row["path"] == "Cargo.lock"))):
            variant = copy.deepcopy(snapshot)
            mutation(variant)
            with self.assertRaises(source.ArtifactError):
                source.validate_snapshot(variant)

    def test_selected_tool_versions_and_hashes_validate_without_paths(self):
        rows = {k: {"version": k + " 1.0", "sha256": "a"*64} for k in source.UI_TOOLS | source.WINDOWS_TOOLS}
        rows["wasm_bindgen"]["version"] = "wasm-bindgen 0.2.100"
        rows["node"]["version"] = "v22.8.0"
        source.validate_tools(rows, windows=True)
        for change in (lambda: rows["msvc_cl"].update(version="C:/build/cl.exe"), lambda: rows.pop("windows_sdk")):
            change()
            with self.assertRaises(source.ArtifactError):
                source.validate_tools(rows, windows=True)
            rows["msvc_cl"]["version"] = "19.0"

    def test_release_pin_rejects_swapped_bindgen_before_running_it(self):
        selected = {key: put(self.work, key, b"unapproved executable") for key in source.UI_TOOLS}
        host = "windows" if os.name == "nt" else "linux"
        put(self.root, "scripts/validation/release_tools_v1.json", json.dumps({"schema_version":1, "rust":"1.100.1",
            "wasm_bindgen":"0.2.100", "platforms":{host:{"binary_sha256":"0" * 64}}}))
        with mock.patch.object(source,"version_line",side_effect=AssertionError("unapproved tool was run")):
            with self.assertRaisesRegex(source.ArtifactError,"SHA-256 mismatch for pinned wasm-bindgen"):
                source.observe_tools(self.root, selected, release=True)

    def test_actual_builder_checks_dirty_rust_bytes_before_publishing(self):
        env = fixture_tools(self.work / "synthetic tools", self.root)
        for key in ("AI_TUTOR_BUILD_CARGO", "AI_TUTOR_WASM_BINDGEN", "RUSTC"):
            env.pop(key, None)
        args = build_command(self.root, self.ui)
        clean = subprocess.run(args + ["--release"], cwd=self.root, env=env, capture_output=True, timeout=60)
        self.assertEqual(clean.returncode, 0, clean.stderr)
        manifest_path = self.ui / "build-manifest.json"
        saved = manifest_path.read_bytes()
        manifest = json.loads(saved)
        self.assertEqual(manifest["build_mode"], "release")
        source.validate_snapshot(manifest["source_inputs"], require_clean=True)
        source.validate_tools(manifest["tools"])
        put(self.root, "unclean-note.txt", "already dirty")
        refused = subprocess.run(args + ["--release"], cwd=self.root, env=env, capture_output=True, timeout=30)
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn(b"clean Git", refused.stderr)
        gate = self.work / "finish"
        with subprocess.Popen(args, cwd=self.root, env={**env,"F3_TEST_GATE":str(gate)},
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as process:
            try:
                deadline = time.monotonic() + 18
                while not gate.with_suffix(".ready").exists() and time.monotonic() < deadline and process.poll() is None:
                    time.sleep(.03)
                self.assertTrue(gate.with_suffix(".ready").exists(), "real packager did not reach the bindgen fixture")
                put(self.root, self.main, "fn replacement() { }\n")
            finally:
                gate.touch()
                output, _ = process.communicate(timeout=35)
        self.assertNotEqual(process.returncode, 0, output)
        self.assertIn(self.main.encode(), output)
        self.assertEqual(manifest_path.read_bytes(), saved)

    @unittest.skipUnless(shutil.which("powershell") or shutil.which("pwsh"), "PowerShell required for development fallback")
    def test_native_development_fallback_tracks_changes_without_python(self):
        env = fixture_tools(self.work / "offline tool bin", self.root)
        command = build_command(self.root, self.ui, powershell=True) + ["-NativeDevelopment"]
        first = subprocess.run(command, cwd=self.root, env=env, capture_output=True, timeout=50)
        self.assertEqual(first.returncode, 0, (first.stdout,first.stderr))
        manifest = self.ui / "build-manifest.json"
        original = manifest.read_bytes()
        self.assertEqual(json.loads(original)["schema_version"], 1)
        put(self.root, "unclean.txt", "already dirty")
        gate = self.work / "continue-fallback"
        with subprocess.Popen(command, cwd=self.root, env={**env, "F3_TEST_GATE": str(gate)},
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as process:
            try:
                deadline = time.monotonic() + 18
                while not gate.with_suffix(".ready").exists() and time.monotonic() < deadline and process.poll() is None:
                    time.sleep(.03)
                self.assertTrue(gate.with_suffix(".ready").exists(), "PowerShell did not reach the bindgen fixture")
                put(self.root, self.main, "fn changed_after_compile() {}")
            finally:
                gate.touch()
                output, _ = process.communicate(timeout=30)
        self.assertNotEqual(process.returncode, 0, output)
        self.assertIn(self.main.encode(), output)
        self.assertEqual(manifest.read_bytes(), original)

    @unittest.skipIf(os.name == "nt", "Unix hardlink dispatch fixture")
    def test_rustup_proxy_evidence_hashes_the_selected_real_compiler(self):
        tool_dir = self.work / "tool chain"
        actual = put(tool_dir, "toolchain/rustc", "#!/bin/sh\necho 'rustc 1.100.1'\n")
        actual.chmod(0o755)
        proxy = put(tool_dir, "rustup", "#!/bin/sh\n[ \"$1\" = which ] && [ \"$2\" = rustc ] || exit 3\nprintf '%s\\n' \"$ACTUAL_COMPILER\"\n")
        proxy.chmod(0o755)
        os.link(proxy, tool_dir / "rustc")
        with mock.patch.dict(os.environ, {"PATH":str(tool_dir),"ACTUAL_COMPILER":str(actual)}):
            program = source.selected_binary("rustc", self.root)
        self.assertEqual(program, actual)
        self.assertNotEqual(source.hash_file(program), source.hash_file(proxy))


class CargoChildCompilerTests(unittest.TestCase):
    def test_explicit_compiler_and_wrapper_survive_child_environment_selection(self):
        with mock.patch.dict(os.environ, {"RUSTC": sys.executable, "RUSTC_WRAPPER": "explicit-wrapper"}):
            env = source.cargo_rustc_environment(ROOT)
            self.assertEqual(env["RUSTC"], str(Path(sys.executable).resolve()))
            self.assertEqual(env["RUSTC_WRAPPER"], "explicit-wrapper")
            self.assertEqual(os.environ["RUSTC"], sys.executable)

    @unittest.skipUnless(shutil.which("rustup"), "requires installed Rustup and a Rust toolchain")
    def test_cargo_keeps_project_rustc_in_a_dependency_with_an_older_toolchain(self):
        with tempfile.TemporaryDirectory(prefix="release cargo compiler ") as temporary:
            directory = Path(temporary)
            rustup = Path(shutil.which("rustup"))
            installed = {}
            for tool in ("cargo", "rustc"):
                result = subprocess.run([rustup, "which", tool], cwd=directory, capture_output=True, text=True,
                                        env={**os.environ, "RUSTUP_AUTO_INSTALL": "0"}, timeout=15)
                if result.returncode:
                    self.skipTest(f"Rustup has no installed {tool} for this test")
                installed[tool] = Path(result.stdout.strip()).resolve(strict=True)
            project, dependency = directory/"project", directory/"locked-dependency"
            toolchain_path = json.dumps(str(installed["rustc"].parent.parent), ensure_ascii=False)
            put(project, "rust-toolchain.toml", f"[toolchain]\npath = {toolchain_path}\n")
            put(dependency, "rust-toolchain.toml", "[toolchain]\nchannel = '1.78.0'\n")
            put(project, "Cargo.toml", '[package]\nname="project"\nversion="0.1.0"\nedition="2021"\n'
                '[dependencies]\noldpin = {path="../locked-dependency"}\n')
            put(project, "src/lib.rs", "pub fn value() -> u8 { oldpin::value() }\n")
            put(dependency, "Cargo.toml", '[package]\nname="oldpin"\nversion="0.1.0"\nedition="2021"\n')
            put(dependency, "src/lib.rs", "pub fn value() -> u8 { 7 }\n")

            # A private Rustup home excludes 1.78.0 even if installed on the host.
            # The path-only dependency and disabled installs keep this regression offline.
            env = {**os.environ, "PATH": str(rustup.parent)+os.pathsep+os.environ["PATH"],
                   "CARGO_HOME": str(directory/"cargo-home"), "RUSTUP_HOME": str(directory/"rustup-home"),
                   "RUSTUP_AUTO_INSTALL": "0", "RUSTUP_DIST_SERVER": "http://127.0.0.1:9"}
            for name in ("RUSTC", "RUSTUP_TOOLCHAIN", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER",
                         "CARGO_BUILD_RUSTC", "CARGO_TARGET_DIR"):
                env.pop(name, None)
            with mock.patch.dict(os.environ, env, clear=True):
                subprocess.run([installed["cargo"], "generate-lockfile", "--offline"], cwd=project,
                               check=True, capture_output=True, timeout=20)
                command = [installed["cargo"], "check", "--locked", "--offline"]
                control = subprocess.run(command, cwd=project, capture_output=True, timeout=30)
                self.assertEqual(control.returncode, 101, control.stderr)
                self.assertIn(b"1.78.0", control.stderr)
                child_env = source.cargo_rustc_environment(project)
                self.assertEqual(Path(child_env["RUSTC"]), installed["rustc"])
                checked = subprocess.run(command, cwd=project, env=child_env, capture_output=True, timeout=30)
                self.assertEqual(checked.returncode, 0, checked.stderr)
                self.assertNotIn("RUSTC", os.environ)


if __name__ == "__main__":
    unittest.main()
