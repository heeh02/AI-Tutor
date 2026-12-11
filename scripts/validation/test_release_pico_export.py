"""Exercise the export CLI against an isolated source repository and a small pinned asset."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
EXPORTER = Path("scripts/export_pico_release.py")


class PicoExportTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.directory = Path(self.temp.name)
        self.repo = self.directory / "source"
        self.assets = self.repo / "models/companion"
        self.assets.mkdir(parents=True)
        self.project = self.repo / "apps/pico"
        self.project.mkdir(parents=True)
        (self.repo / "scripts").mkdir()
        shutil.copyfile(ROOT / EXPORTER, self.repo / EXPORTER)
        shutil.copyfile(ROOT / ".gitattributes", self.repo / ".gitattributes")
        (self.repo / "LICENSE").write_text("source license")
        (self.project / "settings.gradle.kts").write_text('include(":app")')
        (self.project / "gradlew").write_bytes(b"#!/bin/sh\n")
        (self.project / "gradlew").chmod(0o755)
        self.model = self.assets / "whale-child.glb"
        data = b"pinned fixture"
        (self.assets / "whale-child.json").write_text(json.dumps({
            "file": "models/companion/whale-child.glb", "file_sha256": hashlib.sha256(data).hexdigest(),
        }))
        (self.assets / "ATTRIBUTION.md").write_text("fixture author")
        self.git("init", "-q")
        self.git("add", ".")
        self.git("update-index", "--chmod=+x", "apps/pico/gradlew")
        self.git("commit", "-qm", "source")
        self.commit = self.git("rev-parse", "HEAD").strip()
        self.model.write_bytes(data)

    def git(self, *args):
        return subprocess.check_output(["git", "-c", "user.name=Test", "-c",
                                        "user.email=test@example.invalid", "-C", self.repo, *args], text=True)

    def run_cli(self, destination, success=True, source="HEAD"):
        result = subprocess.run([sys.executable, self.repo / EXPORTER, destination, "--source", source],
                                capture_output=True, text=True)
        self.assertEqual(result.returncode == 0, success, result.stderr)
        return result.stderr

    def test_fixed_commit_exports_identical_bytes_from_dirty_worktree(self):
        (self.project / "settings.gradle.kts").write_text("new revision")
        (self.project / "local.properties").write_text("machine settings")
        self.git("add", self.project / "settings.gradle.kts")
        self.git("commit", "-qm", "newer source")
        (self.project / "settings.gradle.kts").write_text("dirty")
        a, b = self.directory / "a", self.directory / "b"
        self.run_cli(a, source=self.commit)
        self.run_cli(b, source=self.commit)
        manifest_bytes = (a / "release-provenance.json").read_bytes()
        self.assertEqual(manifest_bytes, (b / "release-provenance.json").read_bytes())
        provenance = json.loads(manifest_bytes)
        self.assertEqual(provenance["source_commit"], self.commit)
        self.assertEqual((a / "settings.gradle.kts").read_text(), 'include(":app")')
        self.assertFalse((a / "local.properties").exists())
        self.assertEqual(provenance["files"]["gradlew"]["mode"], "100755")
        self.assertTrue(os.access(a / "gradlew", os.X_OK))
        paths = {p.relative_to(a).as_posix() for p in a.rglob("*") if p.is_file()}
        self.assertEqual(paths - {"release-provenance.json"}, set(provenance["files"]))
        for name, entry in provenance["files"].items():
            self.assertEqual((a / name).read_bytes(), (b / name).read_bytes())
            self.assertEqual(hashlib.sha256((a / name).read_bytes()).hexdigest(), entry["sha256"])

    def test_clean_autocrlf_checkout_keeps_the_pinned_exporter(self):
        self.git("config", "core.autocrlf", "true")
        exporter = self.repo / EXPORTER
        exporter.unlink()
        self.git("checkout", "HEAD", "--", EXPORTER)
        self.assertEqual(self.git("diff", "--", EXPORTER), "")
        self.run_cli(self.directory / "clean")
        with exporter.open("ab") as out:
            out.write(b"\n# local edit\n")
        self.assertIn("run the exporter from source commit",
                      self.run_cli(self.directory / "edited", False))

    def test_corrupt_model_leaves_no_output(self):
        destination = self.directory / "bad"
        self.model.write_bytes(b"corrupt")
        self.assertIn("SHA-256 mismatch", self.run_cli(destination, False))
        self.assertFalse(destination.exists())

    def test_existing_destination_is_preserved(self):
        destination = self.directory / "delivery"
        destination.mkdir()
        sentinel = destination / "mine"
        sentinel.write_text("mine")
        self.assertIn("already exists", self.run_cli(destination, False))
        self.assertEqual(sentinel.read_text(), "mine")

    def test_committed_machine_input_rejected_without_partial_export(self):
        local = self.project / "local.properties"
        local.write_text("sdk.dir=local")
        self.git("add", local)
        self.git("commit", "-qm", "bad project")
        destination = self.directory / "delivery"
        self.assertIn("unexpected Gradle delivery input", self.run_cli(destination, False))
        self.assertFalse(destination.exists())


if __name__ == "__main__":
    unittest.main()
