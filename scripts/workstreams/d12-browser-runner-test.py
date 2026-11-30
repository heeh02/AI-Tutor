"""Check that product evidence cannot pass on a successful but empty Rust invocation."""
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

path = Path(__file__).with_name("d12-product-browser.py")
spec = importlib.util.spec_from_file_location("d12_runner", path)
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)


class EvidenceTests(unittest.TestCase):
    def case(self, ui=None, rust=None):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)

            def fixture(argv, *, env, **unused):
                folder = Path(env["D12_OUTPUT"])
                for filename, record in (("browser.json", ui), ("rust.json", rust)):
                    if record is not None:
                        (folder/filename).write_text(json.dumps(record), encoding="utf-8")
                return subprocess.CompletedProcess(argv, 0)

            with patch.object(runner.subprocess, "run", fixture):
                return runner.run_case("question-voice", root/"test-runner", root, {}, root)

    def test_empty_successful_runner_has_no_product_evidence(self):
        self.assertEqual(self.case(), "FAIL")

    def test_ui_result_alone_has_no_backend_evidence(self):
        self.assertEqual(self.case({"case":"question-voice", "status":"PASS"}), "FAIL")

    def test_another_workflows_backend_cannot_certify_this_one(self):
        self.assertEqual(self.case({"case":"question-voice", "status":"PASS"}, {"case":"question"}), "FAIL")

    def test_realistic_legacy_disabled_outcome_stays_wait_dep(self):
        ui = {"case":"question-voice", "status":"WAIT_DEP", "disabled_button_verified":True}
        core = {"case":"question-voice", "teaching_model_requests":0, "motion_model_requests":0,
                "capture_opens":0, "capture_stops":0, "asr_requests":0, "asr_finals":0}
        self.assertEqual(self.case(ui, core), "WAIT_DEP")

    def test_positive_voice_requires_two_captures_and_no_teaching(self):
        ui = {"case":"question-voice", "status":"PASS"}
        core = {"case":"question-voice", "teaching_model_requests":0, "motion_model_requests":0,
                "capture_opens":2, "capture_stops":2, "asr_requests":2, "asr_finals":2}
        self.assertEqual(self.case(ui, core), "PASS")
        for key, wrong in (("capture_opens",1), ("asr_finals",0), ("teaching_model_requests",True)):
            self.assertEqual(self.case(ui, {**core, key:wrong}), "FAIL")

    def test_unverified_missing_capability_cannot_be_downgraded(self):
        self.assertEqual(self.case({"case":"question-voice", "status":"WAIT_DEP"},
                                   {"case":"question-voice"}), "FAIL")

    def test_background_visibility_is_never_an_implicit_case(self):
        self.assertEqual(len(runner.CASES), 9)
        self.assertNotIn("background-visibility", runner.CASES)

    def test_no_trusted_tab_transition_requires_zero_teaching(self):
        name = "background-visibility"
        ui = {"case":name, "status":"WAIT_ENV", "environment_check":"trusted_tab_visibility",
              "learner_submissions":0, "visibility":{"state":"visible", "hidden":False, "events":[]}}
        core = dict(case=name,teaching_model_requests=0,motion_model_requests=0,capture_opens=0,
                    capture_stops=0,asr_requests=0,asr_finals=0)
        self.assertEqual(runner.verify_result(name, ui, core), "WAIT_ENV")
        with self.assertRaises(ValueError):
            runner.verify_result(name, ui, {**core,"teaching_model_requests":1})

    def test_background_visibility_requires_native_events_and_distinct_receipts(self):
        name = "background-visibility"
        hidden = {"trusted":True, "hidden":True, "state":"hidden"}
        visible = {"trusted":True, "hidden":False, "state":"visible"}
        ui = {"case":name, "status":"PASS", "hidden_display_posts":0, "visible_display_posts":1,
              "hidden":{"hidden":True, "state":"hidden", "events":[hidden]},
              "foreground":{"hidden":False, "state":"visible", "events":[hidden,visible]}}
        core = dict(case=name,teaching_model_requests=1,motion_model_requests=0,capture_opens=0,
                    capture_stops=0,asr_requests=0,asr_finals=0)
        self.assertEqual(runner.verify_result(name, ui, core), "PASS")
        for amended in ({"hidden_display_posts":1}, {"visible_display_posts":0},
                        {"foreground":{"hidden":False, "state":"visible", "events":[{**visible,"trusted":False}]}}):
            with self.assertRaises(ValueError):
                runner.verify_result(name, {**ui,**amended}, core)

    def test_missing_web_distribution_is_an_environment_result(self):
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(runner.MissingEnvironment):
                runner.verify_dist(Path(tmp), Path(tmp)/"missing")


if __name__ == "__main__":
    unittest.main()
