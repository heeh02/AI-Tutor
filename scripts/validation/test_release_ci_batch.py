import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

import release_ci_batch as batch
from release_preflight import MODEL_DEVICE_SCOPES
from test_release_acceptance import PROBE, case, write
from test_release_ci_export import attested_bundle


HERE = Path(__file__).resolve().parent
CANARY = "private-test-child-command-output"


def fixture(path, mode, catalog="central"):
    # The real central runner and both real admission processes execute against
    # a Git-pinned synthetic catalog. Only its tiny Python probe may run.
    root = path/"source checkout"
    modules = ("release_acceptance.py", "release_admission.py", "release_artifacts.py", "release_evidence.py",
               "release_field_observation.py", "release_source.py", "release_preflight.py", "release_module_graph.mjs")
    for name in modules:
        write(root/"scripts/validation"/name, (HERE/name).read_bytes())
    target = root/"scripts/vendor/es-module-lexer/lexer.mjs"
    target.parent.mkdir(parents=True)
    shutil.copyfile(HERE.parent/"vendor/es-module-lexer/lexer.mjs", target)
    write(root/"probe.py", 'print("'+CANARY+'")\n'+PROBE)
    write(root/"sample.txt", "controlled synthetic input")
    filename = "release_cases_v1.json" if catalog == "central" else "release_simulation_cases_v1.json"
    canonical = json.loads((HERE/filename).read_bytes())
    rows = []
    frozen_files = set()
    for i, row in enumerate(canonical["cases"]):
        if row["case_id"] in MODEL_DEVICE_SCOPES:
            row["requirements"].setdefault("dependencies", []).append("missing_fixture_input")
            frozen_files.update(row["probe_files"] + row["input_files"])
            rows.append(row)
        else:
            requirements = {"tools": ["python"]} if i == 0 else {"dependencies": ["missing_fixture_input"]}
            rows.append(case(row["case_id"], mode, requirements=requirements))
    for name in sorted(frozen_files):
        write(root/name, (HERE.parents[1]/name).read_bytes())
    write(root/"scripts/validation"/filename,
          {"schema_version": 1, "catalog_version": "ci.batch.fixture", "cases": rows})
    return attested_bundle(path)


class BatchTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.work = tempfile.TemporaryDirectory(prefix="batch fixture ")
        cls.addClassCleanup(cls.work.cleanup)
        cls.base = Path(cls.work.name)
        cls.bundles = {mode: fixture(cls.base/mode, mode) for mode in ("pass", "fail")}

    def execute(self, where, mode="pass"):
        b = self.bundles[mode]
        return batch.run(b.root, b.directory, b.manifest_sha256, b.build_sha256, where)

    def test_real_missing_inputs_and_audited_bounded_public_files(self):
        out = self.base/"incomplete"
        result = self.execute(out)
        self.assertEqual(result["exit_code"], 2, (out/"private/error.json").read_text() if (out/"private/error.json").exists() else result)
        self.assertEqual(result["counts"], {"PASS": 1, "FAIL": 0, "NOT_RUN": 30})
        self.assertEqual(set(result["decisions"].values()), {"BLOCKED_INCOMPLETE"})
        self.assertEqual({p.name for p in (out/"public").iterdir()},
                         {"status.json", "index.json", "full-release.json", "internal-software-trial.json"})
        public = b"".join(p.read_bytes() for p in (out/"public").iterdir())
        self.assertNotIn(CANARY.encode(), public)
        self.assertNotIn(b"source checkout", public)
        self.assertIn(CANARY.encode(), (out/"private/run/cases/f.toolchain.fixtures/probe.log").read_bytes())
        index = json.loads((out/"public/index.json").read_bytes())
        self.assertEqual(index["run_sha256"], result["run_sha256"])
        device_rows = {row["case_id"]:row for row in index["cases"] if row["case_id"] in MODEL_DEVICE_SCOPES}
        self.assertEqual(set(device_rows), set(MODEL_DEVICE_SCOPES))
        for row in device_rows.values():
            self.assertEqual((row["status"], row["reason"], row["probe_started"], row["executed"], row["measured_checks"]),
                             ("NOT_RUN", "NOT_AUTHORIZED", False, False, []))
        raw, pin = batch.read_json(out/"private/full-release.json")
        for invalid in ({"PASS": True, "NOT_RUN": 30}, {"PASS": 1, "NOT_RUN": 30, "UNKNOWN": 0}, {"PASS": -1}):
            with self.subTest(counts=invalid), self.assertRaises(ValueError):
                batch.public_admission({**raw, "counts": invalid}, pin, 2, "full-release", index, HERE/"release_admission.py")

    def test_real_product_failure_stays_failed_after_export_and_both_policies(self):
        out = self.base/"assertion"
        result = self.execute(out, "fail")
        self.assertEqual(result["exit_code"], 1, result)
        self.assertEqual(result["counts"], {"PASS": 0, "FAIL": 1, "NOT_RUN": 30})
        self.assertEqual(set(result["decisions"].values()), {"BLOCKED_ASSERTION_FAILURE"})
        self.assertEqual(json.loads((out/"public/full-release.json").read_bytes())["failed_cases"], ["f.toolchain.fixtures"])

    def test_pin_drift_before_audit_withholds_unverified_derivatives(self):
        invoke = batch.invoke
        for altered in ("run", "index", "extra"):
            def drift(entry, args, log):
                if args[0] == "export" and altered == "run":
                    run_json = Path(args[args.index("--run")+1])/"run.json"
                    run_json.write_bytes(run_json.read_bytes()+b" ")
                code = invoke(entry, args, log)
                if args[0] == "export" and altered == "index":
                    path = Path(args[args.index("--output")+1])
                    write(path, {**json.loads(path.read_bytes()), "private_text": CANARY})
                if args[0] == "export" and altered == "extra":
                    Path(args[args.index("--output")+1]).with_name("private.txt").write_text(CANARY)
                return code
            out = self.base/("changed-"+altered)
            with self.subTest(altered=altered), patch.object(batch, "invoke", side_effect=drift):
                result = self.execute(out)
                self.assertEqual((result["exit_code"], result["stage"]), (3, "final_identity" if altered == "extra" else "audit_export"))
                self.assertEqual([p.name for p in (out/"public").iterdir()], ["status.json"])

    def test_successful_exit_cannot_override_a_failed_matrix_receipt(self):
        invoke = batch.invoke
        def disagree(entry, args, log):
            original = invoke(entry, args, log)
            return 0 if args[0] == "export" else original
        out = self.base/"wrong-exit"
        with patch.object(batch, "invoke", side_effect=disagree):
            result = self.execute(out, "fail")
        self.assertEqual((result["exit_code"], result["stage"]), (3, "audit_export"))
        self.assertEqual(json.loads((out/"private/run/summary.json").read_bytes())["exit_code"], 1)
        self.assertEqual([p.name for p in (out/"public").iterdir()], ["status.json"])

    def test_supplemental_scene_catalog_reuses_frozen_audit_without_central_admission(self):
        for mode, code in (("pass", 2), ("fail", 1)):
            with self.subTest(mode=mode):
                b = fixture(self.base/("scene-"+mode), mode, catalog="simulation")
                out = self.base/("scene-result-"+mode)
                result = batch.run(b.root, b.directory, b.manifest_sha256, b.build_sha256,
                                   out, catalog="simulation")
                self.assertEqual(result["exit_code"], code,
                    (out/"private/error.json").read_text() if (out/"private/error.json").exists() else result)
                self.assertEqual((result["catalog"], result["case_count"], result["decisions"]),
                                 ("simulation", 6, {}))
                self.assertEqual(result["counts"], {"PASS": int(mode=="pass"), "FAIL": int(mode=="fail"), "NOT_RUN": 5})
                self.assertEqual({p.name for p in (out/"public").iterdir()}, {"status.json", "index.json"})
                index = json.loads((out/"public/index.json").read_text())
                self.assertEqual([r["case_id"] for r in index["cases"]],
                    ["sim.headless", "sim.core", "sim.webgl", "sim.scripted_model", "sim.real_model", "sim.device"])
                self.assertNotIn(CANARY, json.dumps(index))

    def test_preserves_existing_output_and_rejects_output_inside_candidate(self):
        out = self.base/"existing"
        out.mkdir()
        (out/"owner.txt").write_bytes(b"prior evidence")
        with self.assertRaises(FileExistsError):
            self.execute(out)
        self.assertEqual((out/"owner.txt").read_bytes(), b"prior evidence")
        inside = self.bundles["pass"].directory/"batch"
        with self.assertRaisesRegex(ValueError, "overlaps"):
            self.execute(inside)
        self.assertFalse(inside.exists())


if __name__ == "__main__":
    unittest.main()
