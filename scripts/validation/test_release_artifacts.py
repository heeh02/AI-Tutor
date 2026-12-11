"""Exercise the real packagers and evidence reader with synthetic, offline tool outputs."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import unittest
import zlib

import release_artifacts as release


ROOT = Path(__file__).resolve().parents[2]
POWERSHELL = shutil.which("powershell") or shutil.which("pwsh")
WASM = b"\0asm\x01\0\0\0"
PY_TOOL = '''import base64, os, sys, time
from pathlib import Path
args = (base64.b64decode(os.environ["F3_TEST_ARGV"]).decode().split("\\0")
        if "F3_TEST_ARGV" in os.environ else sys.argv)
if Path(args[0]).stem in ("cargo", "rustc") and args[1:] == ["--version"]:
    print(Path(args[0]).stem + " 1.100.1 (synthetic fixture)")
elif Path(args[0]).stem == "cargo":
    target = Path(args[6])
    assert args[1:] == ["build","--locked","-p","tutor-ui","--target-dir", str(target),
                        "--target","wasm32-unknown-unknown","--release"], args
    out = target / "wasm32-unknown-unknown/release/tutor-ui.wasm"
    out.parent.mkdir(parents=True, exist_ok=True)
    tag = os.environ.get("F3_TEST_TAG", "").encode("ascii")
    out.write_bytes(b"\\0asm\\x01\\0\\0\\0" + (b"\\0\\x02\\x01" + tag if tag else b""))
    if os.environ.get("F3_TEST_EDIT_DURING_BUILD"):
        Path("unexpected-source-edit.txt").write_text("changed during compilation")
elif args[1:] == ["--version"]:
    print("wasm-bindgen " + os.environ.get("F3_TEST_VERSION", "0.2.100"))
else:
    assert args[1:5] == ["--target","web","--no-typescript","--out-dir"], args
    assert args[6:8] == ["--out-name","tutor_ui"], args
    out = Path(args[5])
    if os.environ.get("F3_TEST_GATE"):
        gate = Path(os.environ["F3_TEST_GATE"])
        gate.with_suffix(".ready").touch()
        end = time.monotonic() + 20
        while not gate.exists() and time.monotonic() < end:
            time.sleep(.04)
        assert gate.is_file(), "test gate deadline"
    (out / "tutor_ui_bg.wasm").write_bytes(Path(args[8]).read_bytes())
    (out / "tutor_ui.js").write_text("export default async function init() {}", encoding="ascii")
    if os.environ.get("F3_TEST_EXTRA_BINDING"):
        (out / "unexpected.js").write_bytes(b"extra")
'''
# PowerShell on Windows launches a real PE tool. This small launcher forwards the
# native argv losslessly to the same synthetic Cargo/bindgen fixture used on Unix.
CS_TOOL = '''
using System;
using System.Diagnostics;
using System.Text;
class Tool {
    static int Main() {
        var start = new ProcessStartInfo(Environment.GetEnvironmentVariable("F3_TEST_PYTHON"));
        start.UseShellExecute = false;
        start.Arguments = "\\"" + Environment.GetEnvironmentVariable("F3_TEST_TOOL") + "\\"";
        var argv = string.Join("\\0", Environment.GetCommandLineArgs());
        start.EnvironmentVariables["F3_TEST_ARGV"] = Convert.ToBase64String(Encoding.UTF8.GetBytes(argv));
        using (var p = Process.Start(start)) { p.WaitForExit(); return p.ExitCode; }
    }
}
'''


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2), encoding="utf-8")


def png(color):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(b"\0" + bytes(color))) + chunk(b"IEND", b""))


def triangle_glb():
    vertices = struct.pack("<9f", 0, 0, 0, 1, 0, 0, 0, 1, 0)
    model = {"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
             "nodes": [{"mesh": 0}], "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
             "buffers": [{"byteLength": len(vertices)}],
             "bufferViews": [{"buffer": 0, "byteLength": len(vertices)}],
             "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                            "min": [0, 0, 0], "max": [1, 1, 0]}]}
    data = json.dumps(model, separators=(",", ":")).encode("ascii")
    data += b" " * (-len(data) % 4)
    chunks = struct.pack("<I4s", len(data), b"JSON") + data + struct.pack("<I4s", len(vertices), b"BIN\0") + vertices
    return struct.pack("<4sII", b"glTF", 2, 12 + len(chunks)) + chunks


def fixture_tools(directory, root):
    directory.mkdir()
    bindgen = root / "runtime/tools/wasm-bindgen/wasm-bindgen-0.2.100-x86_64-pc-windows-msvc/wasm-bindgen.exe"
    bindgen.parent.mkdir(parents=True)
    tool = directory / "fake_tool.py"
    tool.write_text(PY_TOOL, encoding="utf-8")
    if os.name == "nt":
        csc = Path(os.environ["WINDIR"]) / "Microsoft.NET/Framework64/v4.0.30319/csc.exe"
        launcher = directory / "Tool.cs"
        launcher.write_text(CS_TOOL, encoding="utf-8")
        cargo = directory / "cargo.exe"
        subprocess.run([str(csc), "/nologo", "/out:" + str(cargo), str(launcher)], check=True)
    else:
        cargo = directory / "cargo"
        cargo.write_text("#!" + sys.executable + "\n" + PY_TOOL, encoding="utf-8")
        cargo.chmod(0o755)
    shutil.copy2(cargo, bindgen)
    shutil.copy2(cargo, directory / ("rustc.exe" if os.name == "nt" else "rustc"))
    return {**os.environ, "PATH": str(directory) + os.pathsep + os.environ["PATH"],
            "F3_TEST_TOOL": str(tool), "F3_TEST_PYTHON": sys.executable}


def build_command(root, ui, powershell=False):
    if powershell:
        cmd = [POWERSHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
               str(root / "frontend/build.ps1")]
        if ui is not None:
            cmd += ["-OutputDirectory", str(ui)]
    else:
        cmd = [sys.executable, str(root / "frontend/build.py"), "--output", str(ui)]
    return cmd


def invoke_build(root, ui, env, powershell=False):
    return subprocess.run(build_command(root, ui, powershell), cwd=root, env=env, text=True, errors="replace",
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT)


class ReleaseArtifactsTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        storage = tempfile.TemporaryDirectory(prefix="release assets fixture ")
        cls.addClassCleanup(storage.cleanup)
        base = Path(storage.name).resolve()
        cls.template = base / "source with spaces"
        cls.built = base / "reference UI"
        policy = json.loads((ROOT / "frontend/release_assets.json").read_bytes())
        sources = ["frontend/" + name for name in policy["static"]]
        sources += [".gitignore", "frontend/build.ps1", "frontend/build.py", "frontend/release_assets.json",
                    "scripts/validation/release_artifacts.py", "scripts/validation/release_source.py", "scripts/validation/release_module_graph.mjs",
                    "scripts/vendor/es-module-lexer/lexer.mjs",
                    "models/companion/whale-child.json", "Cargo.toml", "Cargo.lock"]
        for name in sources:
            target = cls.template / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, target)
        # This base fixture represents an older release before the renderer group.
        (cls.template/"frontend/robot-companion.js").write_bytes(b"export default {};\n")
        local = cls.template / "models/companion/whale-child.json"
        companion = json.loads(local.read_bytes())
        bodies = {"whale-child.glb": triangle_glb(), "whale-full.png": png([0, 20, 40, 255]),
                  "whale-lips.png": png([80, 0, 50, 255])}
        for name, body in bodies.items():
            (local.parent / name).write_bytes(body)
        companion["file_sha256"] = hashlib.sha256(bodies["whale-child.glb"]).hexdigest()
        for item in companion["textures"]:
            item["sha256"] = hashlib.sha256(bodies[Path(item["file"]).name]).hexdigest()
        write_json(local, companion)
        cls.env = fixture_tools(base / "stub tools", cls.template)
        # Windows UI builds must call the real F1 entry. Its machine discovery
        # has a separate suite; this stand-in records the call and forwards all arguments.
        (cls.template / "scripts/build-rust.ps1").write_text(
            "[IO.File]::WriteAllText((Join-Path $PSScriptRoot '../runtime/cargo-wrapper-called'), 'yes')\n"
            "& cargo @args\nexit $LASTEXITCODE\n", encoding="ascii")
        # This is a disposable synthetic repository. The actual project checkout is only read.
        git = ["git", "-C", str(cls.template), "-c", "core.autocrlf=false", "-c", "commit.gpgsign=false",
               "-c", "user.name=Synthetic Fixture", "-c", "user.email=fixture@example.invalid"]
        for args in (["init", "-q"], ["config", "core.autocrlf", "false"],
                     ["add", "."], ["commit", "-qm", "synthetic fixture"]):
            subprocess.run(git + args, check=True)
        cls.head = subprocess.check_output(git + ["rev-parse", "HEAD"], text=True).strip()
        result = invoke_build(cls.template, cls.built, cls.env)
        if result.returncode:
            raise AssertionError(result.stdout)

    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="release evidence test ")
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name).resolve()
        self.root = self.work / "source"
        self.ui = self.work / "copied UI"
        self.exe = self.work / "ai-tutor.exe"
        self.record = self.work / "candidate.json"
        shutil.copytree(self.template, self.root)
        shutil.copytree(self.built, self.ui)
        self.exe.write_bytes(b"Synthetic hash fixture; never launched")
        self.args = (self.root, self.exe, self.ui, self.record)
        self.candidate = release.create_candidate(*self.args)

    def test_candidate_and_relocated_ui_match_exact_files_and_checkout(self):
        self.assertEqual(self.candidate["git"], {"sha": self.head, "dirty": False})
        self.assertEqual(self.candidate["executable"]["sha256"], hashlib.sha256(self.exe.read_bytes()).hexdigest())
        names = {p.relative_to(self.ui).as_posix() for p in self.ui.rglob("*") if p.is_file()}
        self.assertEqual(names, set(self.candidate["files"]) | {"build-manifest.json"})
        for model in self.root.glob("models/companion/*.glb"):
            model.unlink()
        digest = release.hash_file(self.record)
        self.assertEqual(self.candidate, release.verify_candidate(*self.args, expected_manifest_sha256=digest.upper()))

    def test_renderer_group_packs_v2_transport_and_pose_guard_with_identical_manifests(self):
        front = self.root / "frontend"
        group = json.loads((front / "release_assets.json").read_bytes())["renderer_modules"]
        names = {"companion-execution-bridge.js", "companion-motion-controller.js", "companion-motion-plan.js",
                 "companion-upper-body-rig.js", "companion-wave-rig.js", "companion-pose-guard.js",
                 "companion-c1-transport.js", "companion-scene-world.js", "companion-scene-controller.js",
                 "companion-scene-host.js", "companion-scene-pointing.js", "companion-scene-product.js",
                 "companion-presentation.js", "companion-scene-contract.js", "companion-scene-http.js",
                 "companion-scene-journal.js", "companion-scene-activity.js", "companion-whale-assets.js",
                 "xr-room.js", "xr-scene.js", "xr-companion.js", "xr-panel.js", "xr-environment.js"}
        self.assertEqual(set(group["files"]), names)
        self.assertEqual(len(self.candidate["files"]), 25)
        # Build the actual product entry and verify every registered renderer and scene module.
        for name in ["robot-companion.js", *sorted(names)]:
            shutil.copyfile(ROOT/"frontend"/name, front/name)
        private = front / "tests/companion-motion.browser.mjs"
        private.parent.mkdir()
        private.write_text("export default 'synthetic test fixture';", encoding="ascii")
        expected = set(self.candidate["files"]) | {"assets/" + n for n in names}
        first = None
        for ps in ([False, True] if POWERSHELL else [False]):
            with self.subTest(powershell=ps):
                output, record = self.work / ("ui-" + str(ps)), self.work / ("external-" + str(ps) + ".json")
                result = invoke_build(self.root, output, self.env, powershell=ps)
                self.assertEqual(result.returncode, 0, result.stdout)
                candidate = release.create_candidate(self.root, self.exe, output, record)
                self.assertEqual(set(candidate["files"]), expected)
                self.assertEqual(candidate, release.verify_candidate(self.root, self.exe, output, record, release.hash_file(record)))
                for name in names:
                    self.assertEqual(candidate["files"]["assets/" + name], release.hash_file(front / name))
                observed = (record.read_bytes(), (output / release.BUILD_MANIFEST).read_bytes())
                if first is not None:
                    self.assertEqual(observed, first)
                first = observed
                changed = output / "assets/companion-motion-plan.js"
                changed.write_bytes(b"export default 'edited asset';")
                with self.assertRaisesRegex(release.ArtifactError, "companion-motion-plan.js"):
                    release.verify_candidate(self.root, self.exe, output, record, release.hash_file(record))

    def test_renderer_partial_or_referenced_but_absent_fails_before_replacing_ui(self):
        front = self.root / "frontend"
        entry = front / "robot-companion.js"
        original = entry.read_bytes()
        before = release.hash_file(self.ui / release.BUILD_MANIFEST)
        first = front / "companion-execution-bridge.js"
        for partial in (False, True):
            if partial:
                entry.write_bytes(original)
                first.write_bytes(b"export default 'only one synthetic module';")
            else:
                entry.write_bytes(original + b"\nconst motion = import('./companion-motion-plan.js?v=1');\n")
            expected_missing = "companion-motion-controller.js" if partial else first.name
            for ps in ([False, True] if POWERSHELL else [False]):
                with self.subTest(partial=partial, powershell=ps):
                    result = invoke_build(self.root, self.ui, self.env, powershell=ps)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(expected_missing, result.stdout)
                    self.assertEqual(before, release.hash_file(self.ui / release.BUILD_MANIFEST))
            with self.assertRaisesRegex(release.ArtifactError, expected_missing):
                release.verify_candidate(*self.args)

    def test_packaged_renderer_reference_is_checked_even_if_inventory_hashes_were_rewritten(self):
        target = self.ui / "assets/robot-companion.js"
        target.write_bytes(target.read_bytes() + b"\nexport { plan } from './companion-motion-plan.js';\n")
        build_path = self.ui / release.BUILD_MANIFEST
        build = json.loads(build_path.read_bytes())
        build["files"]["assets/robot-companion.js"] = release.hash_file(target)
        write_json(build_path, build)
        forged = {**self.candidate, "files":build["files"], "ui_manifest_sha256":release.hash_file(build_path)}
        write_json(self.record, forged)
        with self.assertRaisesRegex(release.ArtifactError, "companion-execution-bridge.js"):
            release.verify_candidate(*self.args, expected_manifest_sha256=release.hash_file(self.record))

    def test_renderer_group_validation_also_applies_when_inactive(self):
        front = self.root / "frontend"
        policy = json.loads((front / "release_assets.json").read_bytes())
        (front / "robot-companion.js").write_bytes(b"// import('./companion-wave-rig.js')\n/* 'companion-motion-plan.js' */\n")
        self.assertEqual(release.renderer_module_files(policy, front), [])
        policy["renderer_modules"]["files"].append("../outside.js")
        write_json(front / "release_assets.json", policy)
        for ps in ([False, True] if POWERSHELL else [False]):
            with self.subTest(powershell=ps):
                result = invoke_build(self.root, self.ui, self.env, powershell=ps)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("outside.js", result.stdout)

    def test_changed_wasm_keeps_expected_and_observed_hashes(self):
        path = self.ui / "assets/tutor_ui_bg.wasm"
        path.write_bytes(WASM + b"\0\x02\x01x")
        with self.assertRaises(release.ArtifactError) as raised:
            release.verify_candidate(*self.args)
        self.assertIn("assets/tutor_ui_bg.wasm", str(raised.exception))
        self.assertIn(release.hash_file(path), str(raised.exception))
        self.assertIn(self.candidate["files"]["assets/tutor_ui_bg.wasm"], str(raised.exception))

    def test_cli_freezes_and_verifies_against_the_retained_digest(self):
        record = self.work / "cli-candidate.json"
        command = [sys.executable, str(self.root / "scripts/validation/release_artifacts.py")]
        inputs = ["--root", str(self.root), "--exe", str(self.exe), "--ui", str(self.ui), "--manifest", str(record)]
        result = subprocess.run(command + ["create"] + inputs, check=True, capture_output=True)
        created = json.loads(result.stdout)
        self.assertEqual(created["manifest_sha256"], release.hash_file(record))
        self.assertEqual(created["ui_files"], len(self.candidate["files"]))
        result = subprocess.run(command + ["verify", "--manifest-sha256", created["manifest_sha256"]] + inputs,
                                check=True, capture_output=True)
        self.assertEqual(json.loads(result.stdout), created)
        result = subprocess.run(command + ["verify", "--manifest-sha256", "0" * 64] + inputs, capture_output=True)
        self.assertEqual(result.returncode, 1)
        self.assertIn(b"SHA-256 mismatch", result.stderr)

    def test_missing_glb(self):
        (self.ui / "assets/whale-child.glb").unlink()
        with self.assertRaisesRegex(release.ArtifactError, "missing.*whale-child.glb"):
            release.verify_candidate(*self.args)

    def test_fixed_texture_pin_survives_rewritten_build_manifest(self):
        rel = "assets/whale-lips.png"
        (self.ui / rel).write_bytes(png([200, 200, 200, 255]))
        manifest = self.ui / release.BUILD_MANIFEST
        build = json.loads(manifest.read_bytes())
        build["files"][rel] = release.hash_file(self.ui / rel)
        write_json(manifest, build)
        with self.assertRaisesRegex(release.ArtifactError, "SHA-256 mismatch for assets/whale-lips.png"):
            release.create_candidate(self.root, self.exe, self.ui, self.work / "replaced.json")

    def test_extra_files_and_missing_inventory_entries(self):
        extra = self.ui / "assets/forgotten.js"
        extra.write_bytes(b"obsolete")
        with self.assertRaisesRegex(release.ArtifactError, "extra.*forgotten.js"):
            release.verify_candidate(*self.args)
        extra.unlink()
        self.candidate["files"].pop("assets/tutor_ui.js")
        write_json(self.record, self.candidate)
        with self.assertRaisesRegex(release.ArtifactError, "assets/tutor_ui.js"):
            release.verify_candidate(*self.args)

    def test_document_rejects_duplicate_and_unsafe_names(self):
        raw = self.record.read_text(encoding="utf-8")
        self.record.write_text(raw.replace('"index.html":', '"index.html":"unused","index.html":'), encoding="utf-8")
        with self.assertRaisesRegex(release.ArtifactError, "duplicate JSON key"):
            release.verify_candidate(*self.args)
        for name in ("../outside", "C:/outside", "assets\\outside", "assets/%2F",
                     "assets/NUL.txt", "assets/logo.", "ASSETS/tutor_ui.js"):
            with self.subTest(name=name):
                write_json(self.record, {**self.candidate, "files": {**self.candidate["files"], name: "0" * 64}})
                with self.assertRaisesRegex(release.ArtifactError, "unsafe asset path|duplicate asset path"):
                    release.verify_candidate(*self.args)

    def test_in_tree_manifests_and_old_format_rejected(self):
        with self.assertRaisesRegex(release.ArtifactError, "outside"):
            release.create_candidate(self.root, self.exe, self.ui, self.ui / "candidate.json")
        with self.assertRaisesRegex(release.ArtifactError, "fresh release manifest"):
            release.create_candidate(*self.args)
        write_json(self.ui / release.BUILD_MANIFEST, self.candidate["files"])
        with self.assertRaisesRegex(release.ArtifactError, "schema_version"):
            release.verify_candidate(*self.args)

    def test_manifest_tampering_is_rejected(self):
        original = release.hash_file(self.record)
        changed = {**self.candidate, "git": {"sha": "0" * 40, "dirty": False}}
        write_json(self.record, changed)
        with self.assertRaisesRegex(release.ArtifactError, "Git evidence"):
            release.verify_candidate(*self.args)
        with self.assertRaisesRegex(release.ArtifactError, "candidate.json: expected"):
            release.verify_candidate(*self.args, expected_manifest_sha256=original)

    def test_executable_from_other_candidate_fails(self):
        self.exe.write_bytes(b"different synthetic binary")
        with self.assertRaisesRegex(release.ArtifactError, "SHA-256 mismatch for ai-tutor.exe"):
            release.verify_candidate(*self.args)

    def test_dirty_and_no_git_cannot_claim_clean(self):
        (self.root / "changed-source.txt").write_text("untracked", encoding="ascii")
        with self.assertRaisesRegex(release.ArtifactError, "differs from checkout"):
            release.create_candidate(self.root, self.exe, self.ui, self.work / "dirty.json")
        rebuilt = invoke_build(self.root, self.ui, self.env)
        self.assertEqual(rebuilt.returncode, 0, rebuilt.stdout)
        dirty = release.create_candidate(self.root, self.exe, self.ui, self.work / "dirty.json")
        self.assertEqual(dirty["git"], {"sha": self.head, "dirty": True})
        self.assertEqual(release.verify_candidate(self.root, self.exe, self.ui, self.work / "dirty.json"), dirty)
        (self.root / ".git").rename(self.work / "private-fixture-git")
        rebuilt = invoke_build(self.root, self.ui, self.env)
        self.assertEqual(rebuilt.returncode, 0, rebuilt.stdout)
        self.assertIsNone(json.loads((self.ui / release.BUILD_MANIFEST).read_bytes())["git"])
        with self.assertRaisesRegex(release.ArtifactError, "Git checkout"):
            release.create_candidate(self.root, self.exe, self.ui, self.work / "archive.json")

    def test_symlink_to_external_ui_file_is_rejected(self):
        target = self.ui / "assets/style.css"
        outside = self.work / "external.css"
        target.rename(outside)
        try:
            target.symlink_to(outside)
        except OSError as error:
            self.skipTest("symlink unavailable: " + str(error))
        with self.assertRaisesRegex(release.ArtifactError, "symlink or reparse point"):
            release.verify_candidate(*self.args)

    def test_redirected_output_parent_cannot_create_external_directories(self):
        outside = self.work / "outside directory"
        outside.mkdir()
        link = self.work / "redirect"
        try:
            link.symlink_to(outside, target_is_directory=True)
        except OSError as error:
            if os.name != "nt":
                self.skipTest("symlink unavailable: " + str(error))
            subprocess.run(["cmd.exe", "/d", "/c", "mklink", "/J", str(link), str(outside)],
                           check=True, capture_output=True)
        for ps in ([False, True] if POWERSHELL else [False]):
            with self.subTest(powershell=ps):
                result = invoke_build(self.root, link / "new" / "ui", self.env, powershell=ps)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("reparse point", result.stdout)
                self.assertFalse((outside / "new").exists())

    def test_builds_reject_forged_asset_path_and_preserve_previous_ui(self):
        local = self.root / "models/companion/whale-child.json"
        source = json.loads(local.read_bytes())
        source["textures"][0]["file"] = "../outside.png"
        write_json(local, source)
        digest = release.hash_file(self.ui / release.BUILD_MANIFEST)
        for ps in ([False, True] if POWERSHELL else [False]):
            with self.subTest(powershell=ps):
                result = invoke_build(self.root, self.ui, self.env, powershell=ps)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("outside.png", result.stdout)
                self.assertEqual(digest, release.hash_file(self.ui / release.BUILD_MANIFEST))

    def test_vendor_pin_rejected_before_build_by_both_entries(self):
        (self.root / "frontend/vendor/three/GLTFLoader.js").write_bytes(b"changed")
        for ps in ([False, True] if POWERSHELL else [False]):
            with self.subTest(powershell=ps):
                result = invoke_build(self.root, self.ui, self.env, powershell=ps)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("GLTFLoader.js", result.stdout)
                self.assertIn("SHA-256", result.stdout)

    def test_both_builds_reject_missing_glb_and_changed_source_texture(self):
        model = self.root / "models/companion/whale-child.glb"
        texture = self.root / "models/companion/whale-full.png"
        for path, change in ((model, None), (texture, png([1, 1, 1, 255]))):
            original = path.read_bytes()
            if change is None:
                path.unlink()
            else:
                path.write_bytes(change)
            for ps in ([False, True] if POWERSHELL else [False]):
                with self.subTest(path=path.name, powershell=ps):
                    result = invoke_build(self.root, self.ui, self.env, powershell=ps)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(path.name, result.stdout)
                    self.assertEqual(release.verify_candidate(*self.args), self.candidate)
            path.write_bytes(original)

    def test_staging_rejects_unexpected_binding_tool_version_and_source_edits(self):
        before = release.hash_file(self.ui / release.BUILD_MANIFEST)
        for override, fragment in [({"F3_TEST_VERSION": "0.2.101"}, "0.2.101"),
                                   ({"F3_TEST_EXTRA_BINDING": "1"}, "unexpected.js"),
                                   ({"F3_TEST_EDIT_DURING_BUILD": "1"}, "checkout changed")]:
            for ps in ([False, True] if POWERSHELL else [False]):
                with self.subTest(override=override, powershell=ps):
                    result = invoke_build(self.root, self.ui, {**self.env, **override}, powershell=ps)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(fragment, result.stdout)
                    self.assertEqual(release.hash_file(self.ui / release.BUILD_MANIFEST), before)
                    self.assertEqual(release.verify_candidate(*self.args), self.candidate)
                    (self.root / "unexpected-source-edit.txt").unlink(missing_ok=True)

    @unittest.skipUnless(POWERSHELL, "PowerShell required for actual entry-point equivalence")
    def test_powershell_and_python_publish_identical_bytes_without_stale_files(self):
        for ps in (True, False):
            with self.subTest(powershell=ps):
                stale = self.ui / "assets/retired.js"
                stale.write_bytes(b"stale output from a prior build")
                marker = self.root / "runtime/cargo-wrapper-called"
                marker.unlink(missing_ok=True)
                result = invoke_build(self.root, self.ui, self.env, powershell=ps)
                self.assertEqual(result.returncode, 0, result.stdout)
                self.assertFalse(stale.exists())
                if os.name == "nt":
                    self.assertEqual(marker.read_text(encoding="ascii"), "yes")
                self.assertEqual(release.hash_file(self.ui / release.BUILD_MANIFEST),
                                 self.candidate["ui_manifest_sha256"])
                self.assertEqual(release.verify_candidate(*self.args), self.candidate)

    @unittest.skipUnless(POWERSHELL, "PowerShell required for module discovery regression")
    def test_native_packager_works_with_foreign_module_path_and_no_get_filehash(self):
        foreign = self.work / "other edition modules"
        foreign.mkdir()
        env = {**self.env, "F3_TEST_FOREIGN_MODULES": str(foreign),
               "F3_TEST_PACKAGER": str(self.root / "frontend/build.ps1"), "F3_TEST_OUTPUT": str(self.ui)}
        # Set the path INSIDE the child: some engines repair PSModulePath on
        # startup. The important case is an already-running host with no
        # discoverable Utility/Management modules and a missing hash command.
        script = """
$ErrorActionPreference = 'Stop'
$env:PSModulePath = $env:F3_TEST_FOREIGN_MODULES
$PSModuleAutoLoadingPreference = 'None'
Remove-Module Microsoft.PowerShell.Utility,Microsoft.PowerShell.Management -Force -ErrorAction SilentlyContinue
function global:Get-FileHash { throw 'Get-FileHash unavailable in this host' }
& $env:F3_TEST_PACKAGER -OutputDirectory $env:F3_TEST_OUTPUT
"""
        result = subprocess.run([POWERSHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script],
                                cwd=self.root, env=env, text=True, errors="replace",
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertEqual(release.verify_candidate(*self.args), self.candidate)

    def test_default_dist_does_not_mark_its_own_build_dirty(self):
        destination = self.root / "frontend/dist"
        for ps in ([False, True] if POWERSHELL else [False]):
            with self.subTest(powershell=ps):
                result = invoke_build(self.root, None if ps else destination, self.env, powershell=ps)
                self.assertEqual(result.returncode, 0, result.stdout)
                observed = release.verify_candidate(self.root, self.exe, destination, self.record)
                self.assertEqual(observed["git"], {"sha": self.head, "dirty": False})

    @unittest.skipUnless(POWERSHELL, "PowerShell required for concurrent entry points")
    def test_concurrent_python_and_powershell_do_not_read_each_others_wasm(self):
        gate = self.work / "continue"
        first_ui, other_ui = self.work / "first", self.work / "second"
        env = {**self.env, "F3_TEST_TAG": "A", "F3_TEST_GATE": str(gate)}
        with subprocess.Popen(build_command(self.root, first_ui), cwd=self.root, env=env,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as first:
            try:
                deadline = time.monotonic() + 15
                while not gate.with_suffix(".ready").exists() and first.poll() is None and time.monotonic() < deadline:
                    time.sleep(.04)
                self.assertTrue(gate.with_suffix(".ready").exists(), "first bindgen did not reach the gate")
                other = invoke_build(self.root, other_ui, {**self.env, "F3_TEST_TAG": "B"}, powershell=True)
                self.assertEqual(other.returncode, 0, other.stdout)
            finally:
                gate.touch()
                log, _ = first.communicate(timeout=20)
            self.assertEqual(first.returncode, 0, log)
        for ui, tag in ((first_ui, b"A"), (other_ui, b"B")):
            self.assertEqual((ui / release.WASM_PATH).read_bytes(), WASM + b"\0\x02\x01" + tag)
            release.create_candidate(self.root, self.exe, ui, self.work / (ui.name + ".json"))

    def test_build_cannot_replace_source_even_if_it_resembles_old_ui(self):
        target = self.root / "frontend"
        marker = target / release.WASM_PATH
        marker.parent.mkdir()
        marker.write_bytes(WASM)
        for ps in ([False, True] if POWERSHELL else [False]):
            with self.subTest(powershell=ps):
                result = invoke_build(self.root, target, self.env, powershell=ps)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("overlaps build inputs", result.stdout)
                self.assertTrue((target / "build.ps1").is_file())
                self.assertEqual(marker.read_bytes(), WASM)


class ManagedOmniPathTests(unittest.TestCase):
    def test_only_the_registered_initializer_can_be_empty_or_start_with_underscores(self):
        name = "bin/omni-service/vendor/__init__.py"
        self.assertEqual(release.safe_name(name), name)
        for other in ("other/__init__.py", "bin/omni-service/vendor/__other__.py", name+".", "bin/omni-service/vendor/../engine.py"):
            with self.subTest(other=other), self.assertRaises(release.ArtifactError):
                release.safe_name(other)
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            for relative in (name, "scripts/omni-service/vendor/__init__.py", "other/vendor/__init__.py", "bin/omni-service/vendor/source.json"):
                path = root/relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch()
                if relative.endswith("omni-service/vendor/__init__.py"):
                    self.assertEqual(release.hash_file(path), hashlib.sha256(b"").hexdigest())
                else:
                    with self.assertRaises(release.ArtifactError):
                        release.hash_file(path)


if __name__ == "__main__":
    unittest.main()
