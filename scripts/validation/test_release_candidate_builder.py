"""Check real candidate path guards and Windows checkout bytes without a build."""
import ctypes
import hashlib
import json
import os
from pathlib import Path
from runpy import run_path
import shutil
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
POWERSHELL = shutil.which("powershell") or shutil.which("pwsh")
SCRIPT = ROOT / "scripts/build-release-candidate.ps1"
SHELL_ASSETS = ("tts_gpu_lease.sh", "cuda_link_env.sh", "start_qwen_omni.sh", "start_cosy_omni.sh")


def command(argv, cwd, **kwargs):
    return subprocess.run(argv, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                          timeout=30, check=False, **kwargs)


def git(root, *argv):
    result = command(["git", *argv], root)
    if result.returncode:
        raise AssertionError(result.stdout.decode(errors="replace"))
    return result.stdout


def init_repository(root):
    git(root, "init", "-q")
    git(root, "config", "user.name", "Release fixture")
    git(root, "config", "user.email", "release-fixture@example.invalid")
    git(root, "config", "core.autocrlf", "false")
    git(root, "add", ".")
    git(root, "commit", "-q", "-m", "Synthetic release source")


def link_directory(source, destination):
    if os.name == "nt":
        result = command(["cmd.exe", "/d", "/c", "mklink", "/J", str(destination), str(source)], destination.parent)
        if result.returncode:
            raise AssertionError(result.stdout.decode(errors="replace"))
    else:
        destination.symlink_to(source, target_is_directory=True)


def short_path(path):
    convert = ctypes.WinDLL("kernel32", use_last_error=True).GetShortPathNameW
    convert.argtypes = [ctypes.c_wchar_p, ctypes.c_wchar_p, ctypes.c_uint32]
    convert.restype = ctypes.c_uint32
    buffer = ctypes.create_unicode_buffer(32768)
    length = convert(str(path), buffer, len(buffer))
    if not 0 < length < len(buffer):
        raise ctypes.WinError(ctypes.get_last_error())
    return Path(buffer.value)


@unittest.skipUnless(POWERSHELL, "PowerShell is required to execute the candidate path guard")
class CandidatePathTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="candidate guard ")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def guard(self, location):
        # Execute the actual function extracted by PowerShell's parser. Linux
        # exercises its filesystem semantics; the Windows test below also uses
        # the complete production entry point before any native compilation.
        source = r"""
$ErrorActionPreference = 'Stop'
foreach ($name in @('Microsoft.PowerShell.Management','Microsoft.PowerShell.Utility')) {
    Import-Module ([IO.Path]::Combine($PSHOME,'Modules',$name,($name+'.psd1'))) -Scope Local
}
$tokens = $null; $errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($env:F_RELEASE_BUILDER,[ref]$tokens,[ref]$errors)
if ($errors.Count) { throw 'The candidate builder does not parse.' }
$function = $ast.Find({param($node)
    $node -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $node.Name -eq 'Assert-CandidateDirectoryPath'
}, $true)
if (-not $function) { throw 'Candidate directory guard is absent.' }
Invoke-Expression $function.Extent.Text
Assert-CandidateDirectoryPath $env:F_RELEASE_DIRECTORY
"""
        return command([POWERSHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", source], self.root,
                       env={**os.environ, "F_RELEASE_BUILDER": str(SCRIPT), "F_RELEASE_DIRECTORY": str(location)},
                       text=True, errors="replace")

    def test_new_directory_guard_does_not_create_output(self):
        destination = self.root / "new parent" / "release"
        result = self.guard(destination)
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertFalse(destination.parent.exists())

    def test_existing_file_ancestor_is_rejected(self):
        leaf = self.root / "existing file"
        leaf.write_bytes(b"retained")
        result = self.guard(leaf / "release")
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("non-directory path", result.stdout)
        self.assertEqual(leaf.read_bytes(), b"retained")

    def test_redirected_ancestor_is_rejected_before_creation(self):
        external = self.root / "another project"
        external.mkdir()
        marker = external / "retained.txt"
        marker.write_bytes(b"not a release destination")
        alias = self.root / "alias"
        link_directory(external, alias)
        result = self.guard(alias / "missing" / "release")
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("redirected", result.stdout)
        self.assertEqual(list(external.iterdir()), [marker])
        self.assertEqual(marker.read_bytes(), b"not a release destination")

    @unittest.skipUnless(os.name == "nt", "The complete candidate build entry requires Windows")
    def test_windows_entry_rejects_junction_before_compiling_or_writing_reports(self):
        repository = self.root / "clean checkout"
        (repository / "scripts").mkdir(parents=True)
        shutil.copyfile(SCRIPT, repository / "scripts/build-release-candidate.ps1")
        (repository / ".gitignore").write_text("target/\n", encoding="ascii")
        init_repository(repository)
        target = repository / "target"
        target.mkdir()
        external = self.root / "unrelated project"
        external.mkdir()
        marker = external / "retained.txt"
        marker.write_bytes(b"preserved")
        link_directory(external, target / "alias")
        result = command([POWERSHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
                          str(repository / "scripts/build-release-candidate.ps1"),
                          "-OutputDirectory", str(target / "alias/new")], repository, text=True, errors="replace")
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("redirected", result.stdout)
        self.assertEqual(list(external.iterdir()), [marker])
        self.assertEqual(git(repository, "status", "--porcelain"), b"")

    @unittest.skipUnless(os.name == "nt", "requires real Windows 8.3 aliases")
    def test_windows_output_alias_cannot_put_candidate_inside_source(self):
        repository = self.root / "long source directory with spaces"
        scripts = repository / "scripts"
        scripts.mkdir(parents=True)
        for name in ("build-release-candidate.ps1", "install-rust.ps1"):
            shutil.copyfile(ROOT / "scripts" / name, scripts / name)
        init_repository(repository)
        alias = short_path(repository)
        if alias == repository:
            self.skipTest("the temporary volume does not expose a distinct DOS alias")
        result = command([POWERSHELL, "-NoProfile", "-File", str(scripts / SCRIPT.name),
                          "-OutputDirectory", str(alias / "not under target")], repository,
                         text=True, errors="replace")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("below target", result.stdout)
        self.assertEqual(git(repository, "status", "--porcelain"), b"")


@unittest.skipUnless(POWERSHELL, "PowerShell is required to execute candidate orchestration")
class CandidateBuildTransaction(unittest.TestCase):
    def setUp(self):
        from test_release_artifacts import fixture_tools
        from test_release_source import prepare_checkout, put
        temp = tempfile.TemporaryDirectory(prefix="candidate transaction ")
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.root = self.work / "课程 代码"
        prepare_checkout(self.root)
        self.builder = self.root / "scripts/build-release-candidate.ps1"
        script = SCRIPT.read_text(encoding="utf-8")
        if os.name != "nt":
            # Run the production orchestration and file operations on Unix. Only
            # the Windows admission check and native executables are substituted.
            guard = "if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {"
            self.assertEqual(script.count(guard), 1)
            script = script.replace(guard, "if ($false) {")
        put(self.root, "scripts/build-release-candidate.ps1", script)
        self.tools = self.work / "替代 工具"
        self.env = fixture_tools(self.tools, self.root)
        scratch = tempfile.TemporaryDirectory(prefix="f1-test-", dir=os.environ.get("RUNNER_TEMP"))
        self.addCleanup(scratch.cleanup)
        self.native_parent = Path(scratch.name)
        self.retained = self.native_parent / "other build"
        self.retained.write_bytes(b"retained")
        self.native_receipt = self.work / "observed-native-target.txt"
        self.env.update(RUNNER_TEMP=str(self.native_parent), F_CANDIDATE_NATIVE_TARGET=str(self.native_receipt))
        for key in ("AI_TUTOR_BUILD_CARGO", "AI_TUTOR_WASM_BINDGEN", "RUSTC"):
            self.env.pop(key, None)
        if os.name != "nt":
            shim = self.tools / "powershell.exe"
            shim.symlink_to(POWERSHELL)
            frontend = self.root / "frontend/build.py"
            entry = 'if os.name == "nt":\n        cargo = ["powershell.exe"'
            code = frontend.read_text(encoding="utf-8")
            self.assertEqual(code.count(entry), 1)
            frontend.write_text(code.replace(entry, 'if True:\n        cargo = ["powershell.exe"'), encoding="utf-8")
        for module in ("release_acceptance.py", "release_preflight.py", "release_field_observation.py"):
            put(self.root, "scripts/validation/" + module, (ROOT / "scripts/validation" / module).read_bytes())
        self.env["F_CANDIDATE_RECEIPT_WRITER"] = str(put(self.tools, "write-receipt.py", """
import hashlib
import json
import os
from pathlib import Path
import sys
import uuid

def digest(data):
    return hashlib.sha256(data).hexdigest()

file = Path(os.environ["AI_TUTOR_COMPILE_RECEIPT"])
receipt = {
    "schema_version": 1, "kind": "windows_compile_lifecycle", "compile_kind": "build",
    "invocation_id": uuid.uuid4().hex,
    "cargo_argv_sha256": digest(json.dumps(sys.argv[1:], ensure_ascii=True, separators=(",", ":")).encode()),
    "status": "PASS", "reason": None,
    "cargo_sha256": digest(Path(os.environ["AI_TUTOR_BUILD_CARGO"]).read_bytes()),
    "linker_sha256": digest(Path(os.environ["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER"]).read_bytes()),
    "cargo_exit_code": 0, "active_at_cargo_exit": 0, "active_after_cleanup": 0,
    "cleanup": {"confirmed": True, "job_termination_requested": False},
    "helper": {"disposition": "absent", "pid": None, "sha256": None, "wait_ms": 0,
               "termination_requested": False, "exit_code": None}
}
if file.stem == "ui" and os.environ.get("F_CANDIDATE_BAD_RECEIPT"):
    receipt["linker_sha256"] = "0" * 64
if file.stem == "ui" and os.environ.get("F_CANDIDATE_REUSE_RECEIPT"):
    receipt = json.loads(file.with_name("native.json").read_bytes())
if file.stem == "ui" and os.environ.get("F_CANDIDATE_OTHER_UI_ARGUMENTS"):
    other = ["build", "--locked", "-p", "another-package"]
    receipt["cargo_argv_sha256"] = digest(json.dumps(other, separators=(",", ":")).encode())
file.write_text(json.dumps(receipt), encoding="ascii")
"""))
        put(self.root, "scripts/build-rust.ps1", r"""
$ErrorActionPreference='Stop'
$target=$args[[Array]::IndexOf($args,'--target-dir')+1]
if ($args -contains 'wasm32-unknown-unknown') {
    if ($env:F_CANDIDATE_REPLACE_CORE) {
        $native = [IO.File]::ReadAllText($env:F_CANDIDATE_NATIVE_TARGET)
        $core = Join-Path $native 'x86_64-pc-windows-msvc/release/ai-tutor.exe'
        $bytes = [IO.File]::ReadAllBytes($core)
        $bytes[-1] = $bytes[-1] -bxor 1
        [IO.File]::WriteAllBytes($core,$bytes)
    }
    & $env:AI_TUTOR_BUILD_CARGO @args
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & $env:AI_TUTOR_COMPILE_PYTHON $env:F_CANDIDATE_RECEIPT_WRITER @args
    exit $LASTEXITCODE
}
if ($args -notcontains 'x86_64-pc-windows-msvc' -or $args -notcontains '--locked') { exit 7 }
[IO.File]::WriteAllText($env:F_CANDIDATE_NATIVE_TARGET,$target)
if ($target -cmatch '[^\x20-\x7E]') { throw 'MSBuild FileTracker cannot write tracking logs in this native target.' }
$bin=Join-Path $target 'x86_64-pc-windows-msvc/release'
[void][IO.Directory]::CreateDirectory($bin)
foreach ($name in 'ai-tutor.exe','ptz-read-probe.exe','tutorctl.exe','ptz-calibrate-probe.exe') {
    [IO.File]::WriteAllText((Join-Path $bin $name), 'synthetic '+$name)
}
if ($env:F_CANDIDATE_CHANGE_INPUT) {
    [IO.File]::AppendAllText((Join-Path (Split-Path -Parent $PSScriptRoot) 'Cargo.lock'), "`n")
}
& $env:AI_TUTOR_COMPILE_PYTHON $env:F_CANDIDATE_RECEIPT_WRITER @args
exit $LASTEXITCODE
""")
        put(self.root, "scripts/fixture-installer.ps1", (ROOT / "scripts/install-rust.ps1").read_bytes())
        put(self.root, "scripts/install-rust.ps1", r"""
param([switch]$FunctionsOnly)
. (Join-Path $PSScriptRoot 'fixture-installer.ps1') -FunctionsOnly
function Test-ManagedProgramDestination([string]$Relative) { return $Relative -ceq 'bin/omni-service/engine.py' }
function Get-ManagedProgramFiles { [PSCustomObject]@{Source='scripts/omni-service/engine.py'; Relative='bin/omni-service/engine.py'} }
""")
        put(self.root, "scripts/omni-service/engine.py", "# Synthetic bundled service")
        put(self.root, "scripts/windows-toolchain.ps1", r"""
function Get-WindowsNativeBuildTools([hashtable]$Environment) { return @{fixture='synthetic selected Windows tools'} }
""")
        helper = self.root / "scripts/validation/release_source.py"
        contents = helper.read_text(encoding="utf-8")
        # The production helper hashes and rechecks the real Git inputs, Rust
        # tools and WASM assets. No MSVC/SDK/clang installation exists in this fixture.
        fixture_observation = '''def observe_windows_tools(root, description):
    assert description == {"fixture":"synthetic selected Windows tools"}
    binary = selected_binary("cargo", root)
    return ({name: {"version":"1.0 synthetic", "sha256":hash_file(binary)} for name in WINDOWS_TOOLS},
            {name:binary for name in WINDOWS_TOOLS})

'''
        main_guard = 'if __name__ == "__main__":'
        self.assertEqual(contents.count(main_guard), 1)
        helper.write_text(contents.replace(main_guard,fixture_observation+main_guard), encoding="utf-8")
        init_repository(self.root)

    def run_candidate(self, destination, *extra_arguments, http=False, **env):
        return subprocess.run([POWERSHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(self.builder),
                               "-OutputDirectory", str(destination), "-PythonExecutable", sys.executable,
                               *([] if http else ["-NoHttpSmoke"]), *extra_arguments],
                              cwd=self.work, env={**self.env, **env}, capture_output=True, timeout=100)

    def test_unicode_candidate_is_published_only_after_both_source_checks(self):
        destination = self.work / "已构建 候选"
        completed = self.run_candidate(destination)
        self.assertEqual(completed.returncode, 0, (completed.stdout,completed.stderr))
        record = json.loads((destination / "release-build.json").read_bytes())
        manifest = json.loads((destination / "candidate-manifest.json").read_bytes())
        self.assertEqual(record["status"], "built_http_not_run")
        self.assertEqual(record["source_inputs"]["sha256"], manifest["ui_build"]["source_inputs_sha256"])
        self.assertEqual(record["schema_version"], 2)
        target = Path(self.native_receipt.read_text(encoding="utf-8-sig"))
        self.assertEqual(target.parent, self.native_parent)
        self.assertFalse(target.exists())
        self.assertEqual(self.retained.read_bytes(), b"retained")
        native, = [row["arguments"] for row in record["commands"] if "--target-dir" in row["arguments"]]
        self.assertEqual(native[native.index("--target-dir")+1], "{native-target}")
        for role in ("native", "ui"):
            raw = (destination / "compiler-receipts" / (role + ".json")).read_bytes()
            self.assertEqual(record["compiler_receipts"][role],
                             {"sha256": hashlib.sha256(raw).hexdigest(), "receipt": json.loads(raw)})
        first, second = (record["compiler_receipts"][role]["receipt"] for role in ("native", "ui"))
        self.assertNotEqual(first["invocation_id"], second["invocation_id"])
        self.assertNotEqual(first["cargo_argv_sha256"], second["cargo_argv_sha256"])
        self.assertFalse((destination / ".source-check").exists())
        self.assertEqual(len(record["native_files"]), 4)
        for name, digest in record["program_files"].items():
            self.assertEqual(hashlib.sha256((destination / "program-files" / name).read_bytes()).hexdigest(), digest)
        self.assertEqual(len(record["program_files"]), 1)
        commands = [row["arguments"] for row in record["commands"]]
        self.assertEqual(sum("check" in cmd for cmd in commands), 2)
        self.assertIn("--check-compile-arguments", commands[-1])
        self.assertIn("--manifest-sha256", commands[-2])
        self.assertIn("verify", commands[-2])
        public = json.dumps(record, ensure_ascii=False)
        self.assertNotIn(str(self.work), public)
        self.assertEqual(git(self.root, "status", "--porcelain"), b"")
        saved = (destination / "release-build.json").read_bytes()
        repeated = self.run_candidate(destination)
        self.assertNotEqual(repeated.returncode, 0)
        self.assertEqual((destination / "release-build.json").read_bytes(), saved)

    def test_changed_compile_input_leaves_failed_evidence_without_publishing(self):
        old = self.work / "旧 候选"
        old.mkdir()
        saved = b"previous release retained"
        (old / "previous").write_bytes(saved)
        destination = self.work / "未完成 候选"
        result = self.run_candidate(destination,F_CANDIDATE_CHANGE_INPUT="1")
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertFalse(destination.exists())
        self.assertEqual((old / "previous").read_bytes(), saved)
        stages = list(self.work.glob("." + destination.name + ".build-*"))
        self.assertEqual(len(stages), 1, (result.stdout,result.stderr))
        failure = json.loads((stages[0]/"release-build.json").read_bytes())
        self.assertEqual(failure["status"], "failed")
        self.assertEqual(failure["failed_phase"], "building_ui")
        target = Path(self.native_receipt.read_text(encoding="utf-8-sig"))
        self.assertEqual(target.parent, self.native_parent)
        self.assertFalse(target.exists())
        self.assertEqual(self.retained.read_bytes(), b"retained")
        self.assertFalse((stages[0]/".source-check").exists())

    def test_same_length_core_replaced_during_ui_build_cannot_become_the_candidate(self):
        destination = self.work / "replaced core"
        result = self.run_candidate(destination, F_CANDIDATE_REPLACE_CORE="1")
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertFalse(destination.exists())
        stage, = self.work.glob(".replaced core.build-*")
        report = json.loads((stage / "release-build.json").read_bytes())
        self.assertEqual(report["failed_phase"], "copying_native_outputs")
        self.assertIn("Native compiler output changed before packaging: ai-tutor.exe", report["error"])
        self.assertEqual(report["native_files"]["ai-tutor.exe"], hashlib.sha256(b"synthetic ai-tutor.exe").hexdigest())
        self.assertFalse((stage / "candidate-manifest.json").exists())
        self.assertEqual(list(self.native_parent.iterdir()), [self.retained])

    def test_changed_auxiliary_after_manifest_is_rejected_before_publication(self):
        from test_release_source import put
        put(self.root, "scripts/validation/release_http_smoke.py", """
from pathlib import Path
import sys
binary = Path(sys.argv[sys.argv.index('--exe') + 1]).with_name('tutorctl.exe')
data = binary.read_bytes()
binary.write_bytes(data[:-1] + bytes([data[-1] ^ 1]))
""")
        init_repository(self.root)
        destination = self.work / "changed probe"
        result = self.run_candidate(destination, http=True)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertFalse(destination.exists())
        stage, = self.work.glob(".changed probe.build-*")
        report = json.loads((stage / "release-build.json").read_bytes())
        self.assertEqual(report["failed_phase"], "verifying_native_outputs")
        self.assertIn("Native file changed before candidate publication: tutorctl.exe", report["error"])
        self.assertNotEqual(report["native_files"]["tutorctl.exe"], hashlib.sha256((stage / "bin/tutorctl.exe").read_bytes()).hexdigest())
        self.assertTrue((stage / "candidate-manifest.json").is_file())
        self.assertEqual(list(self.native_parent.iterdir()), [self.retained])

    def test_ui_compiler_receipt_must_match_the_selected_linker(self):
        destination = self.work / "bad receipt"
        result = self.run_candidate(destination, F_CANDIDATE_BAD_RECEIPT="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(destination.exists())
        stage, = self.work.glob(".bad receipt.build-*")
        self.assertEqual(json.loads((stage / "release-build.json").read_bytes())["status"], "failed")
        self.assertIn(b"invalid ui Windows compiler receipt", result.stdout + result.stderr)
        self.assertTrue((stage / "compiler-receipts/native.json").is_file())
        self.assertTrue((stage / "compiler-receipts/ui.json").is_file())
        self.assertEqual(list(self.native_parent.iterdir()), [self.retained])

    def test_native_compiler_receipt_cannot_be_reused_for_the_ui(self):
        destination = self.work / "replayed receipt"
        result = self.run_candidate(destination, "-NativeTempRoot", str(self.native_parent), F_CANDIDATE_REUSE_RECEIPT="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(destination.exists())
        self.assertIn(b"reused the same compiler invocation", result.stdout + result.stderr)
        self.assertEqual(list(self.native_parent.iterdir()), [self.retained])

    def test_valid_receipt_with_unrelated_ui_arguments_cannot_publish(self):
        destination = self.work / "other UI invocation"
        result = self.run_candidate(destination, F_CANDIDATE_OTHER_UI_ARGUMENTS="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(destination.exists())
        self.assertIn(b"ui Windows compiler receipt cargo_argv_sha256", result.stdout + result.stderr)
        self.assertEqual(list(self.native_parent.iterdir()), [self.retained])

    def test_explicit_long_native_work_directory_is_rejected_before_cargo(self):
        long_root = self.native_parent / ("a" * 81)
        long_root.mkdir()
        destination = self.work / "candidate"
        result = self.run_candidate(destination, "-NativeTempRoot", str(long_root))
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(destination.exists())
        self.assertFalse(self.native_receipt.exists())
        self.assertFalse(list(long_root.iterdir()))
        stage, = self.work.glob(".candidate.build-*")
        self.assertIn("80 characters", json.loads((stage / "release-build.json").read_bytes())["error"])

    def test_occupied_native_target_is_never_adopted_or_removed(self):
        script = self.builder.read_text(encoding="utf-8")
        token = "[IO.Path]::GetRandomFileName()"
        self.assertEqual(script.count(token), 1)
        self.builder.write_text(script.replace(token, "'occupied'"), encoding="utf-8")
        init_repository(self.root)
        occupied = self.native_parent / "f1-occupied"
        occupied.mkdir()
        marker = occupied / "other-build"
        marker.write_bytes(b"untouched")
        destination = self.work / "new candidate"
        result = self.run_candidate(destination, "-NativeTempRoot", str(self.native_parent))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"reserve the native compilation directory", result.stdout + result.stderr)
        self.assertFalse(self.native_receipt.exists())
        self.assertEqual(list(occupied.iterdir()), [marker])
        self.assertEqual(marker.read_bytes(), b"untouched")

    @unittest.skipUnless(os.name == "nt", "requires real Windows 8.3 aliases")
    def test_short_alias_cannot_hide_an_overlong_native_target(self):
        parent = self.native_parent / ("p" * 81)
        parent.mkdir()
        alias = short_path(parent)
        if alias == parent or len(str(alias)) + 16 > 80:
            self.skipTest("this volume has no suitable short spelling for the overlong parent")
        result = self.run_candidate(self.work / "candidate", "-NativeTempRoot", str(alias))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"80 characters", result.stdout + result.stderr)
        self.assertFalse(self.native_receipt.exists())
        self.assertEqual(list(parent.iterdir()), [])


class CandidateCheckoutBytes(unittest.TestCase):
    def test_bundled_shell_scripts_keep_lf_even_with_windows_autocrlf(self):
        with tempfile.TemporaryDirectory(prefix="release line endings ") as temporary:
            root = Path(temporary)
            assets = root / "scripts/speech-lab"
            assets.mkdir(parents=True)
            shutil.copyfile(ROOT / ".gitattributes", root / ".gitattributes")
            for name in SHELL_ASSETS:
                shutil.copyfile(ROOT / "scripts/speech-lab" / name, assets / name)
            profile = "qwen3_tts_12gb.yaml"
            shutil.copyfile(ROOT / "scripts/speech-lab" / profile, assets / profile)
            init_repository(root)
            profile_hash = run_path(str(ROOT / "scripts/speech-lab/gpu_admission.py"))["PROFILE_SHA256"]
            pinned = git(root, "-c", "core.autocrlf=true", "cat-file", "--filters", "HEAD:scripts/speech-lab/" + profile)
            self.assertEqual(hashlib.sha256(pinned).hexdigest(), profile_hash)
            for name in SHELL_ASSETS:
                relative = "scripts/speech-lab/" + name
                filtered = git(root, "-c", "core.autocrlf=true", "cat-file", "--filters", "HEAD:" + relative)
                with self.subTest(asset=name):
                    self.assertNotIn(b"\r\n", filtered)
                    self.assertEqual(filtered, (assets / name).read_bytes())
                    if os.name != "nt" and shutil.which("bash"):
                        checked = subprocess.run(["bash", "-n"], input=filtered, capture_output=True, timeout=10)
                        self.assertEqual(checked.returncode, 0, checked.stderr.decode(errors="replace"))
            # The control proves the fixture would detect the original Windows
            # packaging regression rather than merely testing a host default.
            (root / ".gitattributes").write_bytes(b"")
            control = git(root, "-c", "core.autocrlf=true", "cat-file", "--filters",
                          "HEAD:scripts/speech-lab/tts_gpu_lease.sh")
            self.assertIn(b"\r\n", control)


if __name__ == "__main__":
    unittest.main()
