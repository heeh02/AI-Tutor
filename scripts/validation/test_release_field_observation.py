"""Offline protocol fixtures. No observation in this module is field acceptance evidence."""
from contextlib import redirect_stdout
from copy import deepcopy
import hashlib
import io
import json
from pathlib import Path
import tempfile
import unittest

import release_acceptance as runner
import release_artifacts as assets
import release_field_observation as field
import test_release_acceptance as fixtures


def sha(label):
    return hashlib.sha256(label.encode()).hexdigest()


def complete_sample(blank, native=None):
    data = deepcopy(blank)
    cid = data["request"]["case_id"]
    rule = field.RULES[cid]
    data.update(source_run_id="fixture-field-session-001", observed_at="2025-01-15T12:00:00Z",
                operator_id="fixture-operator", authorization_record_sha256=sha("fixture authorization"))
    data["site"] = {"host_id": "fixture-host", "platform": rule["platforms"][0], "method": rule["methods"][0],
                    **{key: "fixture-alias" for key in rule["site_details"]}}
    for row in (*data["checks"].values(), *data["cleanup"]["checks"].values()):
        row["observed"] = True
    data["evidence_sha256"] = {k: sha("fixture " + k) for k in rule["evidence"]}
    data["cleanup"]["evidence_sha256"] = sha("fixture cleanup record")
    if cid == "f.field_touch":
        data["viewport_css_px"] = {"width": 640, "height": 480}
    if cid == "f.windows.clean_system":
        data["installed_sha256"] = {**native, "ui_manifest": data["request"]["candidate"]["ui_manifest_sha256"]}
    return data


class FieldProtocolTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="field protocol fixtures ")
        self.addCleanup(temp.cleanup)
        self.build = Path(temp.name) / "synthetic-release-build.json"
        self.native = {name: sha("fixture binary " + name) for name in field.NATIVE_FILES}
        self.candidate = {"source_sha": hashlib.sha1(b"fixture source").hexdigest(),
                          "executable_sha256": self.native["ai-tutor.exe"],
                          "candidate_manifest_sha256": sha("fixture manifest"), "ui_manifest_sha256": sha("fixture ui")}
        fixtures.write(self.build, {"candidate_manifest_sha256": self.candidate["candidate_manifest_sha256"],
                       "git": {"sha": self.candidate["source_sha"], "dirty": False}, "native_files": self.native})
        self.build_pin = assets.hash_file(self.build)
        self.snapshot = sha("fixture case")

    def blank(self, cid):
        return field.template(cid, self.snapshot, self.candidate, sha("fixture fixed input"))

    def data(self, cid):
        return complete_sample(self.blank(cid), self.native)

    def evaluate(self, data, cid):
        return field.evaluate(data, cid, self.candidate, self.snapshot, self.build, self.build_pin)

    def test_four_case_protocols_and_independent_evidence_identity(self):
        for cid in field.RULES:
            with self.subTest(cid=cid):
                ok, result = self.evaluate(self.data(cid), cid)
                self.assertTrue(ok)
                self.assertEqual(result["source"], "operator_observation")
                self.assertEqual(result["original_evidence_verification"], "digests_recorded_by_observer")
                self.assertTrue(result["site_cleanup_confirmed"])
                self.assertEqual(result["fixed_input"]["sha256"], sha("fixture fixed input"))
                self.assertEqual(set(result["original_evidence_sha256"]), set(field.RULES[cid]["evidence"]))

    def test_each_blank_form_and_nonphysical_observation_method_rejected(self):
        methods = {"f.windows.clean_system": "empty_install_directory", "f.field_touch": "emulated_touch",
                   "c.field_listening": "playback_callback", "f.field_ptz": "register_readback"}
        for cid, wrong in methods.items():
            with self.subTest(cid=cid):
                with self.assertRaises(ValueError):
                    self.evaluate(self.blank(cid), cid)
                data = self.data(cid)
                data["site"]["method"] = wrong
                with self.assertRaisesRegex(ValueError, "independent observation method"):
                    self.evaluate(data, cid)

    def test_old_source_executable_ui_manifest_or_case_snapshot_rejected(self):
        cid = "f.field_touch"
        data = self.data(cid)
        for key in field.CANDIDATE_KEYS:
            other = {**self.candidate, key: ("a" * 40 if key == "source_sha" else sha("other"))}
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "wrong candidate"):
                field.evaluate(data, cid, other, self.snapshot)
        with self.assertRaisesRegex(ValueError, "wrong candidate"):
            field.evaluate(data, cid, self.candidate, sha("different case"))
        data["request"]["fixed_input"]["sha256"] = sha("replaced plan")
        with self.assertRaisesRegex(ValueError, "wrong candidate"):
            self.evaluate(data, cid)

    def test_spec_rejects_relative_network_or_device_locations(self):
        cid = "f.field_touch"
        spec = self.build.parent / "bad-paths.json"
        for path in ("relative.json", "https://example.invalid/observation", "//host/share/record.json",
                     r"\\host\share\record.json", r"\\.\PhysicalDrive0"):
            fixtures.write(spec, {"schema_version": 1, "observations": {cid: {"path": path, "sha256": sha("record")}}})
            with self.subTest(path=path), self.assertRaises(ValueError):
                field.load_spec(spec, [cid])

    def test_boolean_authorization_time_and_cleanup_evidence_are_required(self):
        cid = "f.field_ptz"
        wrong = [(("cleanup", "evidence_sha256"), None), (("authorization_record_sha256",), None),
                 (("observed_at",), "2025-01-15T12:00:00"), (("observed_at",), "2999-01-15T12:00:00Z"),
                 (("evidence_sha256", "calibration_and_bounded_plan"), "unverified"),
                 (("checks", "physical_stop_observed", "observed"), "true"),
                 (("checks", "physical_stop_observed", "expected"), False),
                 (("site", "host_id"), "geographic coordinates / private input")]
        for path, value in wrong:
            data = self.data(cid)
            dest = data
            for key in path[:-1]:
                dest = dest[key]
            dest[path[-1]] = value
            with self.subTest(path=path), self.assertRaises(ValueError):
                self.evaluate(data, cid)

    def test_actual_installed_hashes_control_clean_install_assertion(self):
        cid = "f.windows.clean_system"
        record = self.data(cid)
        record["installed_sha256"]["tutorctl.exe"] = "ABSENT"
        with self.assertRaisesRegex(ValueError, "disagrees"):
            self.evaluate(record, cid)
        record["checks"]["installed_files_match_candidate"]["observed"] = False
        ok, result = self.evaluate(record, cid)
        self.assertFalse(ok)
        self.assertEqual(result["failed_checks"], ["installed_files_match_candidate"])
        self.assertEqual(result["installed_sha256"]["observed"]["tutorctl.exe"], "ABSENT")
        with self.assertRaisesRegex(ValueError, "build report is required"):
            field.evaluate(record, cid, self.candidate, self.snapshot)
        with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
            field.evaluate(record, cid, self.candidate, self.snapshot, self.build, sha("different release build"))


class CentralFieldImportTests(unittest.TestCase):
    cid = "f.field_touch"

    def setUp(self):
        self.fixture = t = fixtures.AcceptanceRunnerTests()
        t.setUp()
        self.addCleanup(t.doCleanups)
        live = Path(field.__file__).parent
        for module in (field, runner, assets, runner.preflight):
            name = Path(module.__file__).name
            fixtures.write(t.root / "scripts/validation" / name, (live / name).read_bytes())
        fixtures.write(t.root / ".gitignore", "__pycache__/\n")
        catalog = assets.read_json(live / "release_cases_v1.json")[0]
        actual = next(c for c in catalog["cases"] if c["case_id"] == self.cid)
        rc, start = t.prepare([actual, fixtures.case("local-touch-slot", resources=["touch_device"]),
                               fixtures.case("independent")])
        self.assertEqual(rc, 0, start)
        self.base_freeze = t.freeze
        self.context = t.temp / "selection.json"
        fixtures.write(self.context, {"authorizations": [field.RULES[self.cid]["scope"]], "occupancy": {"touch_device": "free"}})
        self.receipt = t.temp / "redacted field receipt.json"
        output = io.StringIO()
        with redirect_stdout(output):
            status = field.main(["template", "--freeze", str(t.freeze), "--freeze-sha256", start["freeze_sha256"],
                                 "--case", self.cid, "--input-sha256", sha("agreed synthetic taps"), "--output", str(self.receipt)])
        self.assertEqual(status, 0)
        self.assertEqual(json.loads(output.getvalue())["status"], "TEMPLATE_NOT_OBSERVED")
        self.blank = assets.read_json(self.receipt)[0]

    def freeze_observation(self, tag, pin):
        t = self.fixture
        spec = t.temp / (tag + "-spec.json")
        fixtures.write(spec, {"schema_version": 1, "observations": {self.cid: {"path": str(self.receipt), "sha256": pin}}})
        t.freeze = t.temp / (tag + "-freeze.json")
        return t.call(["freeze", "--root", t.root, "--catalog", t.catalog, "--exe", t.exe, "--ui", t.ui,
                       "--manifest", t.manifest, "--manifest-sha256", assets.hash_file(t.manifest),
                       "--observations", spec, "--output", t.freeze])

    def test_freeze_run_audit_retain_redacted_source_but_separate_real_observation(self):
        t = self.fixture
        fixtures.write(self.receipt, complete_sample(self.blank))
        pin = assets.hash_file(self.receipt)
        code, frozen = self.freeze_observation("recorded", pin)
        self.assertEqual(code, 0, frozen)
        code, result = t.run_cases("--context", self.context)
        self.assertEqual(code, 0, result)
        case = result["cases"][0]
        self.assertEqual((case["source"], case["execution_mode"], case["source_run_id"]),
                         ("operator_observation", "offline_observation_import", "fixture-field-session-001"))
        self.assertNotEqual(result["run_id"], case["source_run_id"])
        self.assertFalse(case["physical_action_executed_by_runner"])
        archived = t.temp / "run/cases" / self.cid / "field-source.json"
        self.assertEqual(assets.hash_file(archived), pin)
        self.receipt.unlink()
        self.assertEqual(t.audit()[0], 0)
        archived.write_bytes(b"replaced archive")
        code, audit = t.audit()
        self.assertEqual((code, audit["cases"][0]["reason"]), (3, "EXECUTOR_ERROR"))

    def test_missing_receipt_or_authorization_is_specific_and_independent(self):
        t = self.fixture
        pin = assets.hash_file(self.receipt)
        self.receipt.unlink()
        self.assertEqual(self.freeze_observation("missing", pin)[0], 0)
        code, result = t.run_cases("--context", self.context)
        self.assertEqual((code, result["cases"][0]["reason"], result["cases"][-1]["status"]), (2, "ENV_REQUIRED", "PASS"))
        t.freeze = self.base_freeze
        code, result = t.run_cases(name="no-authorization")
        self.assertEqual((code, result["cases"][0]["reason"]), (2, "NOT_AUTHORIZED"), result)

    def test_four_production_catalog_bindings_with_synthetic_records(self):
        t = self.fixture
        live_catalog = assets.read_json(Path(field.__file__).with_name("release_cases_v1.json"))[0]
        cases = [c for c in live_catalog["cases"] if c["case_id"] in field.RULES]
        self.assertEqual(len(cases), 4)
        self.assertEqual(t.prepare(cases)[0], 0)
        frozen, _ = assets.read_json(t.freeze)
        native = {n: sha("fixture binary " + n) for n in field.NATIVE_FILES}
        native["ai-tutor.exe"] = assets.hash_file(t.exe)
        build = t.temp / "release-build.json"
        fixtures.write(build, t.synthetic_build_report(native))
        entries = {}
        for cid in field.RULES:
            form = field.template(cid, runner.digest(frozen["cases"][cid]), frozen, sha("fixture plan " + cid))
            observed = complete_sample(form, native)
            path = t.temp / (cid + "-observation.json")
            fixtures.write(path, observed)
            entries[cid] = {"path": str(path), "sha256": assets.hash_file(path)}
        spec = t.temp / "four-forms.json"
        fixtures.write(spec, {"schema_version": 1, "observations": entries})
        fixtures.write(self.context, {"authorizations": [r["scope"] for r in field.RULES.values()]})
        base = ["freeze", "--root", t.root, "--catalog", t.catalog, "--exe", t.exe, "--ui", t.ui,
                "--manifest", t.manifest, "--manifest-sha256", assets.hash_file(t.manifest), "--observations", spec]
        t.freeze = t.temp / "missing-native-freeze.json"
        self.assertEqual(t.call([*base, "--output", t.freeze])[0], 0)
        code, partial = t.run_cases("--context", self.context, name="without-native")
        self.assertEqual((code, partial["counts"]["PASS"], partial["counts"]["NOT_RUN"]), (2, 3, 1), partial)
        t.freeze = t.temp / "four-forms-freeze.json"
        self.assertEqual(t.call([*base, "--build-report", build, "--build-report-sha256", assets.hash_file(build),
                                 "--output", t.freeze])[0], 0)
        code, result = t.run_cases("--context", self.context)
        self.assertEqual((code, result["counts"]["PASS"]), (0, 4), result)
        self.assertTrue(all(c["source"] == "operator_observation" and c["physical_action_executed_by_runner"] is False
                            for c in result["cases"]))
        self.assertEqual(t.audit()[1], result)

    def test_damaged_changed_and_unfilled_records_are_executor_errors(self):
        t = self.fixture
        self.assertEqual(self.freeze_observation("blank", assets.hash_file(self.receipt))[0], 3)
        self.assertFalse(t.freeze.exists())
        fixtures.write(self.receipt, b"{BROKEN")
        self.assertEqual(self.freeze_observation("invalid", assets.hash_file(self.receipt))[0], 3)
        fixtures.write(self.receipt, complete_sample(self.blank))
        self.assertEqual(self.freeze_observation("wrong-pin", sha("not this record"))[0], 3)
        self.assertEqual(self.freeze_observation("valid", assets.hash_file(self.receipt))[0], 0)
        fixtures.write(self.receipt, b"substituted field record")
        code, result = t.run_cases("--context", self.context)
        self.assertEqual((code, result["cases"][0]["reason"], result["cases"][-1]["status"]), (3, "EXECUTOR_ERROR", "PASS"))

    def test_failed_observation_is_a_product_failure_and_unrestored_site_blocks_its_resource(self):
        t = self.fixture
        data = complete_sample(self.blank)
        data["checks"]["expected_controls_reached"]["observed"] = False
        data["cleanup"]["checks"]["test_state_restored"]["observed"] = False
        fixtures.write(self.receipt, data)
        self.assertEqual(self.freeze_observation("failure", assets.hash_file(self.receipt))[0], 0)
        code, result = t.run_cases("--context", self.context)
        self.assertEqual((code, result["cases"][0]["status"], result["cases"][0]["reason"]), (1, "FAIL", "PRODUCT_ASSERTION"), result)
        self.assertFalse(result["cases"][0]["site_cleanup_confirmed"])
        self.assertEqual(result["cases"][1]["reason"], "CLEANUP_UNCONFIRMED")
        self.assertEqual(result["cases"][2]["status"], "PASS")


if __name__ == "__main__":
    unittest.main()
