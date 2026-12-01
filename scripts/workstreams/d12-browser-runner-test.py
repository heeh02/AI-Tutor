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

    def test_combined_learning_journey_requires_distinct_receipts_questions_sources_and_call_counts(self):
        name = "learning-journey"
        ui = dict(case=name, status="PASS", typed_submission="typed", voice_submission="voice",
                  teaching_submission="turn", closed_attempts_verified=2, source_rows_verified=2,
                  answer_writes=2, ordinary_turn_writes=1, teaching_jobs=1,
                  closed_question={"event_id":"first","event_version":1},
                  replacement_question={"event_id":"second","event_version":1})
        core = dict(case=name, teaching_model_requests=1, motion_model_requests=0,
                    capture_opens=1, capture_stops=1, asr_requests=1, asr_finals=1)
        self.assertEqual(runner.verify_result(name, ui, core), "PASS")
        for changed in [{"voice_submission":"typed"}, {"closed_attempts_verified":0}, {"ordinary_turn_writes":True},
                        {"replacement_question":ui["closed_question"]}, {"source_rows_verified":0}]:
            with self.assertRaises(ValueError):
                runner.verify_result(name, {**ui, **changed}, core)
        for changed in [{"teaching_model_requests":2}, {"asr_finals":0}]:
            with self.assertRaises(ValueError):
                runner.verify_result(name, ui, {**core, **changed})

    def test_late_activity_keeps_committed_answer_in_previous_activity(self):
        name = "late-activity"
        ui = dict(case=name, status="PASS", old_session="a", new_session="b", new_draft_preserved=True,
                  old_receipt_visible_in_new_activity=False, old_answer_writes=1, new_answer_writes=0,
                  old_question={"event_id":"same","event_version":1}, new_question={"event_id":"same","event_version":2})
        core = dict(case=name, teaching_model_requests=0, motion_model_requests=0,
                    capture_opens=0, capture_stops=0, asr_requests=0, asr_finals=0)
        self.assertEqual(runner.verify_result(name, ui, core), "PASS")
        for changed in [{"new_session":"a"}, {"new_question":ui["old_question"]},{"new_draft_preserved":False},
                        {"old_receipt_visible_in_new_activity":True},{"new_answer_writes":1}]:
            with self.assertRaises(ValueError):
                runner.verify_result(name, {**ui, **changed}, core)

    def test_scene_keyboard_stop_is_an_independent_case_without_teaching_or_capture(self):
        name = "scene-navigation"
        retired = [dict(view=v, connected=False, buffer_width=0, buffer_height=0,
                        resources=dict(listeners=0,observers=0,timers=0,raf_pending=0,geometries=0,textures=0,programs=0,gpu_fences=0))
                   for v in ("scene","voice","returned_scene")]
        readbacks = [dict(trigger=v, endpoint="status", task_id="task", status="unknown",
                          runtime_id="next-room", evidence_scope="earlier-task") for v in ("remount","keyboard")]
        early = dict(runtime_id="original-room", binds=1, create=0, claim=0, cancel=0,
                     focus="layout", trusted_repeat=True, aborted=True)
        ui = dict(case=name, status="PASS", task_id="task", single_renderer=True, keyboard_stop=True,
                  core_cancel="unknown", page_after_stop="unknown", creates=1, automatic_new_tasks=0,
                  granted_step="step",granted_lease_ms=1000,claims_before_remount=1,claims_after_remount=1,
                  original_runtime_id="original-room", focused_after_stop=True, focused_after_check=True, before_create_stop=early,
                  released_renderers=retired, ui_readbacks=readbacks,
                  terminal_admission=dict(remaining_ms=400,start_disabled=True,renderer_blocked=True,lease_message=True))
        core = dict(case=name, teaching_model_requests=0, motion_model_requests=0,
                    capture_opens=0, capture_stops=0, asr_requests=0, asr_finals=0)
        self.assertEqual(runner.verify_result(name, ui, core), "PASS")
        for changed in [{"keyboard_stop":False},{"core_cancel":"completed"},{"automatic_new_tasks":1},
                        {"granted_lease_ms":0}, {"claims_after_remount":2}, {"ui_readbacks":readbacks[:1]},
                        {"ui_readbacks":[readbacks[0],{**readbacks[1],"task_id":"other"}]},
                        {"original_runtime_id":"next-room"}, {"focused_after_stop":False}, {"focused_after_check":0},
                        {"ui_readbacks":[readbacks[0],{**readbacks[1],"evidence_scope":"current"}]},
                        {"before_create_stop":{**early,"create":1}}, {"before_create_stop":{**early,"focus":"start"}},
                        {"before_create_stop":{**early,"trusted_repeat":False}}, {"before_create_stop":{**early,"binds":True}},
                        {"released_renderers":[*retired[:2],{**retired[2],"buffer_width":512}]},
                        {"terminal_admission":{**ui["terminal_admission"],"renderer_blocked":False}}]:
            with self.assertRaises(ValueError):
                runner.verify_result(name, {**ui, **changed}, core)

    def test_copied_tab_requires_manual_selection_but_original_reload_can_read(self):
        name = "popup-recovery"
        ui = dict(case=name,status="PASS",popup_copied_pointer=True,popup_automatic_reads_before_choice=0,
                  original_still_pending=True,popup_explicit_receipt="receipt",durable_submission_id="receipt",
                  durable_receipt_readback="PASS",after_reload="accepted",real_forwarded_posts=1,automatic_resubmissions=0)
        core = dict(case=name,teaching_model_requests=1,motion_model_requests=0,
                    capture_opens=0,capture_stops=0,asr_requests=0,asr_finals=0)
        self.assertEqual(runner.verify_result(name,ui,core),"PASS")
        for changed in [{"popup_copied_pointer":False},{"popup_automatic_reads_before_choice":1},
                        {"real_forwarded_posts":2},{"popup_explicit_receipt":"other"},{"original_still_pending":False}]:
            with self.assertRaises(ValueError):
                runner.verify_result(name, {**ui, **changed}, core)

    def test_public_forget_reload_exposes_only_named_counters_and_dom_flags(self):
        private = {
            "stage": "connected_indicator", "new_document": True, "lost_commit_observed": True,
            "page_errors": 2, "error": "private text",
            "document": {"ready": "interactive", "root": True, "mounted": False, "hidden": False,
                         "connectionNodes": 0, "connectedNodes": True, "html": "private text"},
            "requests": {"bindings": {"started": 1, "finished": 1, "failed": 0, "ok": 1,
                                      "last_status": 200, "url": "private URL"},
                         "wasm": {"started": 1, "failed": -1, "ok": True, "finished": 100001, "last_status": 999},
                         "secret-resource": {"started": 1}},
        }
        record = {"case": "forget", "observed": {"forget_reload": private}, "posts": ["private body"]}
        self.assertEqual(runner.public_forget_reload(record), {
            "stage": "connected_indicator", "new_document": True, "lost_commit_observed": True, "page_errors": 2,
            "document": {"ready": "interactive", "root": True, "mounted": False, "hidden": False, "connectionNodes": 0},
            "requests": {"bindings": {"started": 1, "finished": 1, "failed": 0, "ok": 1, "last_status": 200},
                         "wasm": {"started": 1}},
        })
        for malformed in (None, [], {"case": "forget", "observed": []}, {**record, "case": "question-voice"},
                          {**record, "observed": {"forget_reload": {**private, "stage": "private text"}}}):
            self.assertIsNone(runner.public_forget_reload(malformed))

    @unittest.skipUnless(importlib.util.find_spec("playwright"), "Only the client import requires Playwright")
    def test_connection_timeout_distinguishes_missing_mount_or_state_without_retrying(self):
        client_path = Path(__file__).with_name("d12-browser-cases.py")
        spec = importlib.util.spec_from_file_location("d12_forget_client_test", client_path)
        client = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(client)
        resources = {key: {"started": 1, "ok": 1, "finished": 1} for key in
                     ("document", "bootstrap", "bindings", "wasm", "state")}
        probe = {"new_document": True, "document": {"root": True, "mounted": True},
                 "requests": resources, "page_errors": 0}
        # All prerequisites observed still leaves the original connected-indicator timeout in force.
        self.assertIsNone(client.check_forget_bootstrap_after_timeout(probe))
        cases = [
            ({"new_document": False}, "main document navigation"),
            ({"document": {}}, "application root"),
            ({"document": {"root": True}, "requests": {**resources, "module_dependencies": {"http_errors": 1}}},
             "imported JS module"),
            ({"document": {"root": True}, "requests": {**resources, "wasm": {}}}, "successful WASM response"),
            ({"document": {"root": True}}, "shell did not mount"),
            ({"requests": {**resources, "state": {"started": 1, "last_status": 400}}}, "successful state response"),
            ({"requests": {**resources, "state": {"started": 1, "ok": 1}}}, "state response.*did not finish"),
            ({"page_errors": 1}, "after the app shell mounted"),
        ]
        for changed, reason in cases:
            with self.subTest(reason=reason), self.assertRaisesRegex(AssertionError, reason):
                client.check_forget_bootstrap_after_timeout({**probe, **changed})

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
