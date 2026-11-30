import contextlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch

import release_simulation as simulation
from release_artifacts import hash_file, read_json


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def git(root, *args):
    return subprocess.check_output(["git", "-C", str(root), "-c", "user.name=Engineering fixture",
        "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgsign=false", *args], stderr=subprocess.PIPE, text=True).strip()


class SimulationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        storage = tempfile.TemporaryDirectory(prefix="simulation source tests ")
        cls.addClassCleanup(storage.cleanup)
        cls.base = Path(storage.name)
        cls.root = cls.base/"frozen source"
        cases = simulation.catalog(ROOT)
        for name in {p for c in cases.values() for p in c["probe_files"] + c["input_files"]}:
            destination = cls.root/name
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT/name, destination)
        git(cls.root, "init", "-q")
        git(cls.root, "config", "core.autocrlf", "false")
        git(cls.root, "add", ".")
        git(cls.root, "commit", "-qm", "Pinned PM headless source fixture")
        cls.sha = git(cls.root, "rev-parse", "HEAD")

    def setUp(self):
        work = tempfile.TemporaryDirectory(dir=self.base)
        self.addCleanup(work.cleanup)
        self.work = Path(work.name)
        self.output = self.work/"evidence"

    def cli(self, *args, layer="headless", root=None):
        with contextlib.redirect_stdout(io.StringIO()):
            return simulation.main(["--root", str(root or self.root), "--output", str(self.output), "--layer", layer, *map(str, args)])

    def test_six_layers_one_real_software_run_and_five_owner_dependencies(self):
        self.assertEqual(self.cli("--expect-source", self.sha, layer="all"), 2)
        report, _ = read_json(self.output/"public-summary.json")
        rows = report["layers"]
        self.assertEqual(report["source_sha"], self.sha)
        self.assertEqual([r["layer"] for r in rows], list(simulation.LAYERS))
        self.assertEqual((rows[0]["status"], rows[0]["executed"]), ("PASS", True))
        self.assertEqual(rows[0]["observation"]["pm_tests"]["pass"], 20)
        self.assertEqual(len(rows[0]["observation"]["scenarios"]), 7)
        self.assertTrue(all((r["status"], r["reason"], r["executed"]) == ("NOT_RUN", "DEP_REQUIRED", False)
                            and r["missing_contracts"] for r in rows[1:]))
        self.assertFalse(report["candidate_executed"])
        self.assertFalse(report["release_admission"])
        self.assertIsNone(report["candidate"])
        self.assertEqual([command["operation"] for command in report["commands"]], ["pm-tests", "record", "replay"])
        for name, expected in report["evidence_sha256"].items():
            self.assertEqual(hash_file(self.output/name), expected)
        self.assertNotIn(str(self.root), (self.output/"public-summary.json").read_text())
        self.assertEqual(self.cli(layer="all"), 3)

    def test_pinned_source_and_missing_owner_modules_are_distinct_from_product_failure(self):
        self.assertEqual(self.cli("--expect-source", "0"*40), 3)
        self.assertFalse(self.output.exists())
        copy = self.work/"old checkout"
        shutil.copytree(self.root, copy)
        git(copy, "rm", "scripts/simulation-lab/world.mjs")
        git(copy, "commit", "-qm", "No world interface in this committed baseline")
        self.assertEqual(self.cli(root=copy), 2)
        report, _ = read_json(self.output/"public-summary.json")
        self.assertEqual(report["layers"][0]["reason"], "DEP_REQUIRED")
        self.assertFalse(report["layers"][0]["executed"])
        self.assertEqual(report["commands"], [])

    def test_recording_never_treats_source_only_or_the_scripted_gesture_as_a_model_run(self):
        for case in simulation.catalog(self.root).values():
            self.assertTrue(case["argv"])
            if case["level"] != "headless":
                self.assertTrue(case["requirements"]["dependencies"])
        self.assertEqual(self.cli(layer="scripted_model"), 2)
        report, _ = read_json(self.output/"public-summary.json")
        self.assertFalse(any(row["executed"] for row in report["layers"]))
        self.assertEqual(report["commands"], [])

    def test_missing_node_is_wait_env_and_incomplete_tap_is_rejected(self):
        locate = shutil.which
        with patch("release_simulation.shutil.which", side_effect=lambda name, **kw: None if name == "node" else locate(name, **kw)):
            self.assertEqual(self.cli(), 2)
        report, _ = read_json(self.output/"public-summary.json")
        self.assertEqual(report["layers"][0]["reason"], "ENV_REQUIRED")
        for raw, code in (("", 0), ("ok 1 - other\n# tests 1\n# pass 1\n", 0),
                          ("ok 1 - named # SKIP\n# tests 1\n# pass 0\n# skipped 1\n", 0)):
            with self.assertRaises(ValueError):
                simulation.check_tap(raw, code, {"named"})

    def test_candidate_fields_are_checked_against_verified_bundle_and_original_central_context(self):
        manifest = self.work/"candidate-manifest.json"
        build = self.work/"release-build.json"
        pin = "a"*64
        args = SimpleNamespace(root=self.root, manifest=manifest, manifest_sha256=pin,
                               build_report=build, build_report_sha256="b"*64, layer="headless", report=self.work/"private.json")
        source = {"git":{"sha": self.sha, "dirty":False}}
        frozen = SimpleNamespace(candidate={"git": source["git"], "executable":{"sha256": "c"*64},
                                 "ui_manifest_sha256":"d"*64}, manifest_sha256=pin, build_sha256="b"*64,
                                 source_input_attestation="MATCHED")
        env = {"case_id":"sim.headless", "source_sha":self.sha, "candidate_manifest_sha256":pin,
               "executable_sha256":"c"*64, "ui_manifest_sha256":"d"*64, "freeze_sha256":"e"*64,
               "case_snapshot_sha256":"f"*64, "run_id":"1"*32}
        with patch("release_install_smoke.verify_bundle", return_value=frozen), patch.dict(os.environ,
                {"AI_TUTOR_ACCEPTANCE_"+k.upper(): v for k, v in env.items()}):
            self.assertEqual(simulation.candidate_binding(args, source, env["run_id"])["freeze_sha256"], "e"*64)
            with patch.dict(os.environ, {"AI_TUTOR_ACCEPTANCE_EXECUTABLE_SHA256":"0"*64}), self.assertRaises(ValueError):
                simulation.candidate_binding(args, source, env["run_id"])
            args.manifest_sha256 = None
            with self.assertRaises(ValueError):
                simulation.candidate_binding(args, source, env["run_id"])

    def test_central_supplement_reopens_original_evidence_against_a_real_v2_freeze(self):
        import release_acceptance as central
        import test_release_ci_export as fixtures
        make = fixtures.synthetic_bundle
        def seed(*args, **kwargs):
            legacy = make(*args, **kwargs)
            cases = simulation.catalog(self.root)
            for name in {p for c in cases.values() for p in c["probe_files"] + c["input_files"]}:
                target = legacy.root/name
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(self.root/name, target)
            git(legacy.root, "add", ".")
            git(legacy.root, "commit", "-qm", "Bind registered simulation sources before building candidate")
            return legacy
        with patch.object(fixtures, "synthetic_bundle", side_effect=seed):
            bundle = fixtures.attested_bundle(self.work/"candidate")
        freeze, run = self.work/"freeze.json", self.work/"central-run"
        def invoke(*args):
            with contextlib.redirect_stdout(io.StringIO()) as output:
                code = central.main(list(map(str, args)))
            return code, json.loads(output.getvalue())
        base = bundle.directory
        code, saved = invoke("freeze", "--root", bundle.root, "--exe", base/"bin/ai-tutor.exe", "--ui", base/"ui",
                "--manifest", base/"candidate-manifest.json", "--manifest-sha256", bundle.manifest_sha256,
                "--build-report", base/"release-build.json", "--build-report-sha256", bundle.build_sha256,
                "--catalog", bundle.root/simulation.CATALOG, "--output", freeze)
        self.assertEqual(code, 0, saved)
        args = ["--freeze", freeze, "--freeze-sha256", saved["freeze_sha256"]]
        code, recorded = invoke("run", *args, "--output", run)
        self.assertEqual(code, 2, recorded)
        self.assertEqual([row["status"] for row in recorded["cases"]], ["PASS"] + ["NOT_RUN"]*5)
        code, checked = invoke("summarize", *args, "--run", run, "--run-sha256", recorded["run_sha256"])
        self.assertEqual((code, checked["integrity_errors"]), (2, []))
        receipt, _ = read_json(run/"cases/sim.headless/probe-report.json")
        self.assertEqual(receipt["candidate_manifest_sha256"], bundle.manifest_sha256)
        self.assertFalse(receipt["observation"]["candidate_executed"])
        (run/"cases/sim.headless/probe/trace.json").write_bytes(b"{}")
        code, _ = invoke("summarize", *args, "--run", run, "--run-sha256", recorded["run_sha256"])
        self.assertEqual(code, 3)

    def test_corrupted_returned_replay_is_not_published_as_passing(self):
        actual = simulation.launch
        def damage(argv, cwd, env, timeout, log):
            result = actual(argv, cwd, env, timeout, log)
            if "replay" in argv and result[0] == 0:
                Path(argv[argv.index("--output")+1]).write_bytes(b'{}')
            return result
        with patch("release_simulation.launch", side_effect=damage):
            self.assertEqual(self.cli(), 3)
        report, _ = read_json(self.output/"public-summary.json")
        self.assertEqual(report["layers"][0]["reason"], "EXECUTOR_ERROR")
        self.assertFalse(report["layers"][0]["executed"])


if __name__ == "__main__":
    unittest.main()
