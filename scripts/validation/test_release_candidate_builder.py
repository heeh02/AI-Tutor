"""Check real candidate path guards and Windows checkout bytes without a build."""
import os
from pathlib import Path
import shutil
import subprocess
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


class CandidateCheckoutBytes(unittest.TestCase):
    def test_bundled_shell_scripts_keep_lf_even_with_windows_autocrlf(self):
        with tempfile.TemporaryDirectory(prefix="release line endings ") as temporary:
            root = Path(temporary)
            assets = root / "scripts/speech-lab"
            assets.mkdir(parents=True)
            shutil.copyfile(ROOT / ".gitattributes", root / ".gitattributes")
            for name in SHELL_ASSETS:
                shutil.copyfile(ROOT / "scripts/speech-lab" / name, assets / name)
            init_repository(root)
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
