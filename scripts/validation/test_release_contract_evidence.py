import copy
import hashlib
import json
from pathlib import Path
import tempfile
import unittest

import release_contract_evidence as evidence


class ContractEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="contract original ")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.case = {"case_id": "owned.case", "argv": ["{python}", evidence.ENTRY, "--case", "owned.case"]}
        self.definitions = {"owned.case": {("ai-tutor", "lib"): ["first", "second"],
                                           ("ai-tutor", "store"): ["persisted"]}}

    def report(self, failure=False):
        rows = [("first", "ok"), ("second", "FAILED" if failure else "ok")]
        targets = [{"package": "ai-tutor", "target": "lib", "artifact_sha256": "a" * 64, "tests": dict(rows)}]
        if not failure:
            rows.append(("persisted", "ok"))
            targets.append({"package": "ai-tutor", "target": "store", "artifact_sha256": "b" * 64,
                            "tests": {"persisted": "ok"}})
        path = self.root / "probe-report.log"
        path.write_text("compiler output\n" + "".join(f"test {name} ... {status}\n" for name, status in rows))
        return {"test_type": "named_source_tests", "execution_layer": "source_libtest",
                "status": "FAIL" if failure else "PASS", "reason": "PRODUCT_ASSERTION" if failure else None,
                "observation": {"targets": targets}, "evidence_files": {path.name: hashlib.sha256(path.read_bytes()).hexdigest()}}

    def check(self, report, code=0):
        return evidence.recheck(self.case, self.root, report, code, self.definitions)

    def test_complete_real_log_and_failed_prefix_have_distinct_results(self):
        self.assertEqual(self.check(self.report())["named_assertions_rechecked"], 3)
        self.assertEqual(self.check(self.report(True), 1)["named_assertions_rechecked"], 2)

    def test_aggregate_success_cannot_replace_missing_or_skipped_assertions(self):
        original = self.report()
        for change in ("zero", "omitted", "duplicate", "ignored", "different", "unknown_binary"):
            report = copy.deepcopy(original)
            targets = report["observation"]["targets"]
            if change == "zero": targets.clear()
            elif change == "omitted": targets.pop()
            elif change == "duplicate": targets[1] = copy.deepcopy(targets[0])
            elif change == "ignored": targets[0]["tests"]["first"] = "ignored"
            elif change == "different": targets[0]["tests"]["third"] = targets[0]["tests"].pop("first")
            else: targets[0]["artifact_sha256"] = "not a content identity"
            with self.subTest(change=change), self.assertRaises(ValueError): self.check(report)

    def test_original_log_is_reopened_even_if_receipt_has_successful_counts(self):
        for payload in (b"Ran 0 tests\nOK\n", b"test first ... ok\n", b"test first ... ok\n" * 3,
                        b"test first ... ok\ntest second ... FAILED\ntest persisted ... ok\n"):
            report = self.report()
            path = self.root / "probe-report.log"
            path.write_bytes(payload)
            # Even a correctly registered replacement cannot invent the declared results.
            report["evidence_files"][path.name] = hashlib.sha256(payload).hexdigest()
            with self.subTest(payload=payload), self.assertRaises(ValueError): self.check(report)

    def test_wrong_case_and_exit_and_unregistered_log_are_rejected(self):
        report = self.report()
        with self.assertRaises(ValueError): self.check(report, 1)
        report["evidence_files"].clear()
        with self.assertRaises(ValueError): self.check(report)
        report = self.report()
        self.case["argv"][-1] = "other.case"
        with self.assertRaises(ValueError): self.check(report)

    def test_independent_browser_postcondition_failure_is_not_an_executor_error(self):
        from release_contract_checks import CASES, D12_TEST, d12_directory, d12_evidence
        root = Path(__file__).resolve().parents[2]
        case = {"case_id": "de.forget", "argv": ["{python}", evidence.ENTRY, "--case", "de.forget"]}
        folder = d12_directory(self.root/"probe-report.json")
        folder.mkdir()
        browser = {"case": "forget", "status": "PASS", "durable_readback": "FAIL"}
        core = {"case": "forget", **{k:0 for k in ("teaching_model_requests", "motion_model_requests",
                "capture_opens", "capture_stops", "asr_requests", "asr_finals")}}
        for name, value in (("browser.json", browser), ("rust.json", core)):
            (folder/name).write_text(json.dumps(value))
        log = self.root/"probe-report.log"
        log.write_text(f"test {D12_TEST} ... ok\n")
        record = {"test_type":"named_source_tests", "execution_layer":"source_libtest", "status":"FAIL",
                  "reason":"PRODUCT_ASSERTION", "evidence_files":{log.name:hashlib.sha256(log.read_bytes()).hexdigest()},
                  "observation":{"targets":[{"package":"ai-tutor", "target":"lib", "artifact_sha256":"a"*64,
                     "tests":{D12_TEST:"ok"}}], "browser_scenario":d12_evidence(root,"de.forget",folder)}}
        record["evidence_files"].update({(folder/name).relative_to(self.root).as_posix():hashlib.sha256((folder/name).read_bytes()).hexdigest()
                                           for name in ("browser.json", "rust.json")})
        actual = evidence.recheck(case,self.root,record,1,CASES,source_root=root)
        self.assertEqual(actual["named_assertions_rechecked"], 1)
        # Replacing a browser original, even without changing libtest output, invalidates the old receipt.
        browser["durable_readback"] = "different"
        (folder/"browser.json").write_text(json.dumps(browser))
        with self.assertRaises(ValueError):
            evidence.recheck(case,self.root,record,1,CASES,source_root=root)
        browser.update(durable_readback="PASS", confirmation_status_reads=1,
                       original_target_missing_before_reload=True, extra_previews_after_reload=0,
                       automatically_repeated_commits=0)
        (folder/"browser.json").write_text(json.dumps(browser))
        record.update(status="PASS",reason=None)
        record["observation"]["browser_scenario"] = d12_evidence(root,"de.forget",folder)
        relative = (folder/"browser.json").relative_to(self.root).as_posix()
        record["evidence_files"][relative] = hashlib.sha256((folder/"browser.json").read_bytes()).hexdigest()
        self.assertEqual(evidence.recheck(case,self.root,record,0,CASES,source_root=root)["named_assertions_rechecked"],1)
        record["evidence_files"].pop(relative)
        with self.assertRaises(ValueError):
            evidence.recheck(case,self.root,record,0,CASES,source_root=root)

    def test_failed_target_cannot_be_followed_by_another_executed_target(self):
        report = self.report()
        report["observation"]["targets"][0]["tests"]["first"] = "FAILED"
        report.update(status="FAIL",reason="PRODUCT_ASSERTION")
        path = self.root/"probe-report.log"
        path.write_text(path.read_text().replace("test first ... ok", "test first ... FAILED"))
        report["evidence_files"][path.name] = hashlib.sha256(path.read_bytes()).hexdigest()
        with self.assertRaises(ValueError): self.check(report,1)

    def test_infrastructure_fixture_does_not_claim_named_production_verification(self):
        self.assertEqual(evidence.recheck({"argv": ["{python}", "probe.py"]}, self.root, {}, 0), {})
        self.assertEqual(evidence.recheck(self.case, self.root, {}, 3, self.definitions), {})


if __name__ == "__main__":
    unittest.main()
