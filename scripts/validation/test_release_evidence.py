from datetime import timezone
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest

import release_evidence as evidence


class EvidenceTests(unittest.TestCase):
    def test_scene_projection_requires_reopened_failure_and_preserves_all_three_categories(self):
        pin = 'a'*64
        secret = 'PRIVATE_SCENE_TEXT_TOKEN_AND_PATH'
        cid = 'sim.webgl'
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            path = root/'cases'/cid/'result.json'
            path.parent.mkdir(parents=True)
            definition = {'result_format':'receipt_v1','argv':['scripts/validation/release_simulation.py']}
            freeze = {'catalog_sha256':pin,'ui_manifest_sha256':pin,'wasm_sha256':pin,
                      'cases':{cid:{'definition':definition}}}
            diagnostic = {'schema_version':1,'category':'PRODUCT_ASSERTION','code':'scene_driver_product_assertion',
                'driver_exit_code':1,'report_sha256':pin,'driver_lines':[147],
                'completed_cases':['direct'],'last_case':'moved'}
            observed = {'simulation_layer_rechecked':'webgl','scene_failure_rechecked':diagnostic,
                        'detail':{'candidate_executed':True,'scene_failure':diagnostic,'private':secret}}
            row = {'reason':'PRODUCT_ASSERTION','probe_started':True,'executed':True,'observed':observed,
                   'cleanup':{'confirmed':True},'binding':{'case_snapshot_sha256':pin},'evidence':{}}
            summary = {key:pin for key in ('run_id','run_sha256','freeze_sha256','source_sha',
                        'candidate_manifest_sha256','executable_sha256')}
            summary.update(integrity_errors=[],runner_errors=[])
            def export(status='FAIL', exit_code=1):
                path.write_text(json.dumps(row),encoding='utf-8')
                summary.update(outcome='PRODUCT_FAILED' if status=='FAIL' else 'INCOMPLETE',
                               exit_code=exit_code,counts={status:1})
                summary['cases'] = [{'case_id':cid,'status':status,'required':True,
                                    'receipt_sha256':hashlib.sha256(path.read_bytes()).hexdigest()}]
                result = evidence.public_index(root,freeze,summary)['cases'][0]
                self.assertNotIn(secret,json.dumps(result))
                return result
            for category,code,status,exit_code in (
                ('PRODUCT_ASSERTION','scene_driver_product_assertion','FAIL',1),
                ('ENV_REQUIRED','scene_driver_runtime_unavailable','NOT_RUN',2),
                ('EXECUTOR_ERROR','scene_driver_setup_failed','NOT_RUN',3)):
                with self.subTest(category=category):
                    diagnostic.update(category=category,code=code)
                    row.update(reason=category,executed=status=='FAIL')
                    public = export(status,exit_code)
                    self.assertEqual(public['scene_failure'],diagnostic)
                    self.assertEqual((public['status'],public['reason']),(status,category))
            # Raw producer data alone must not acquire a public classification proof.
            observed.pop('scene_failure_rechecked')
            self.assertNotIn('scene_failure',export('NOT_RUN',3))
            observed['scene_failure_rechecked'] = diagnostic
            diagnostic['category'] = 'PRODUCT_ASSERTION'
            self.assertNotIn('scene_failure',export('NOT_RUN',3))
            diagnostic['category'] = 'EXECUTOR_ERROR'
            diagnostic['driver_exit_code'] = True
            self.assertNotIn('scene_failure',export('NOT_RUN',3))
            diagnostic['driver_exit_code'] = 1
            definition['argv'] = ['unregistered_fixture.py']
            self.assertNotIn('scene_failure',export('NOT_RUN',3))

    def test_named_wave_projection_requires_rechecked_assertions_and_discards_private_fields(self):
        pin = "a"*64
        cid = "ab.m1.wave_stay"
        secret = "PRIVATE_CHILD_TEXT_AND_URL"
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            path = root/"cases"/cid/"result.json"
            path.parent.mkdir(parents=True)
            definition = {"result_format":"receipt_v1", "argv":["scripts/validation/release_contract_checks.py"]}
            freeze = {"catalog_sha256":pin,"ui_manifest_sha256":pin,"wasm_sha256":pin,
                      "cases":{cid:{"definition":definition}}}
            observed = {"named_assertions_rechecked":2,"named_test_log_sha256":pin,
                "detail":{"wave_failure":{"schema_version":1,"suites":[{"suite":"product_wave",
                    "stage":"renderer_frames","report_sha256":pin,"phase":secret,"url":secret,
                    "posts":{"plan":1,secret:5},"frame":{"frame_count":37,"max_gap_ms":276.5,"private":secret}}]}}}
            row = {"reason":"PRODUCT_ASSERTION","probe_started":True,"executed":True,"observed":observed,
                   "cleanup":{"confirmed":True},"binding":{"case_snapshot_sha256":pin},"evidence":{}}
            summary = {key:pin for key in ("run_id","run_sha256","freeze_sha256","source_sha",
                        "candidate_manifest_sha256","executable_sha256")}
            summary.update(outcome="PRODUCT_FAILED",exit_code=1,counts={"PASS":0,"FAIL":1,"NOT_RUN":0},
                           integrity_errors=[],runner_errors=[])
            def export():
                path.write_text(json.dumps(row))
                summary["cases"] = [{"case_id":cid,"status":"FAIL","required":True,
                                     "receipt_sha256":hashlib.sha256(path.read_bytes()).hexdigest()}]
                return evidence.public_index(root,freeze,summary)["cases"][0]
            public = export()
            self.assertEqual(public["status"], "FAIL")
            self.assertEqual(public["wave_failure"]["suites"][0]["frame"]["frame_count"],37)
            self.assertNotIn(secret,json.dumps(public))
            observed["named_assertions_rechecked"] = True
            self.assertNotIn("wave_failure",export())
            observed["named_assertions_rechecked"] = 2
            definition["argv"] = ["unregistered_fixture.py"]
            self.assertNotIn("named_assertions_rechecked",export())

    def test_webgl_projection_only_exports_known_codes_in_their_actual_receipt_channel(self):
        secret = 'PRIVATE_TOKEN_未公开网址_and_runtime_path'
        product = {'reason':'PRODUCT_ASSERTION','probe_started':True}
        executor = {'reason':'EXECUTOR_ERROR','probe_started':True}
        for base,status,field,examples in (
            (product,'FAIL','detail', [('required_browser_assets_not_loaded','required_browser_assets_not_loaded'),
                                       ('browser_asset_http_status:'+secret,'browser_asset_http_status'),
                                       ('browser_asset_http_status:'+secret*10000,'browser_asset_http_status'),
                                       ('required_browser_assets_not_loaded:'+secret,None), ('probe_exception:'+secret,None)]),
            (executor,'NOT_RUN','error_code', [('owned_cleanup_unconfirmed','owned_cleanup_unconfirmed'),
                                             ('probe_exception:'+secret,'probe_exception'),
                                             ('browser_asset_identity:'+secret,'browser_asset_identity'),
                                             ('probe_exception:',None), ('unrecognized:'+secret,None),
                                             ('a'*10000+':'+secret,None), ({'secret':secret},None)])):
            for raw,expected in examples:
                row = {**base,'observed':{field:raw}}
                with self.subTest(status=status,expected=expected):
                    public = evidence.public_webgl_failure(row,status)
                    self.assertEqual(public, {'browser_error_code':expected} if expected else {'browser_error_unclassified':True})
                    self.assertNotIn(secret,json.dumps(public))
        self.assertEqual(evidence.public_webgl_failure({**product,'observed':{'error_code':'robot_not_visible'}},'FAIL'),
                         {'browser_error_unclassified':True})
        self.assertEqual(evidence.public_webgl_failure({**executor,'probe_started':False,
                         'observed':{'browser_failure_stage':'owned_cleanup'}},'NOT_RUN'),{})
        self.assertEqual(evidence.public_webgl_failure({'reason':'ENV_REQUIRED','probe_started':False,
                         'observed':{'detail':'python_playwright_unavailable'}},'NOT_RUN'),{})
        self.assertEqual(evidence.public_webgl_failure({**product,'reason':None,
                         'observed':{'browser_failure_stage':'home_robot_visible'}},'PASS'),{})

    def test_pinned_public_index_projects_only_the_registered_webgl_row_and_preserves_failed_status(self):
        def make_index(root, cid, fmt, status, reason, observed):
            pin = 'a'*64
            report = root/'cases'/cid/'result.json'
            report.parent.mkdir(parents=True,exist_ok=True)
            row = {'reason':reason,'probe_started':True,'executed':status=='FAIL','observed':observed,
                   'cleanup':{'confirmed':True},'binding':{'case_snapshot_sha256':pin},'evidence':{}}
            report.write_text(json.dumps(row),encoding='utf-8')
            receipt_sha = hashlib.sha256(report.read_bytes()).hexdigest()
            item = {'case_id':cid,'status':status,'required':True,'receipt_sha256':receipt_sha}
            summary = {k:pin for k in ('run_id','run_sha256','freeze_sha256','source_sha','candidate_manifest_sha256','executable_sha256')}
            summary.update(outcome='ASSERTION_FAILED' if status=='FAIL' else 'EXECUTOR_ERROR', exit_code=1 if status=='FAIL' else 3,
                           counts={status:1},integrity_errors=[],runner_errors=[],cases=[item])
            freeze = {'catalog_sha256':pin,'ui_manifest_sha256':pin,'wasm_sha256':pin,'cases':{cid:{'definition':{'result_format':fmt,
                      'argv':['scripts/validation/release_browser_smoke.py']}}}}
            return freeze, summary, report

        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            cases = [('f.release.webgl','browser_v1','FAIL','PRODUCT_ASSERTION',{'detail':'robot_not_visible'},
                      'home_robot_visible','robot_not_visible','home_robot_visible'),
                     ('f.release.webgl','browser_v1','NOT_RUN','EXECUTOR_ERROR',{'detail':'SECRET','error_code':'probe_exception:SECRET'},
                      'owned_cleanup','probe_exception','owned_cleanup'),
                     ('f.release.webgl','browser_v1','NOT_RUN','ENV_REQUIRED',{'detail':'browser_did_not_hide_background_tab'},
                      'hidden_tab_observation','browser_did_not_hide_background_tab','hidden_tab_observation'),
                     ('f.release.webgl','browser_v1','NOT_RUN','ENV_REQUIRED',{'detail':'chromium_executable_unavailable:SECRET'},
                      'home_robot_visible:SECRET',False,None),
                     ('f.release.webgl','browser_v1','FAIL','PRODUCT_ASSERTION',{'detail':'unknown:SECRET'},
                      'SECRET'*1000,False,None),
                     ('f.release.webgl','browser_v1','FAIL','PRODUCT_ASSERTION',{'detail':'workbench_dom_or_render_timeout'},
                      None,'workbench_dom_or_render_timeout',None),
                     ('f.release.webgl','http_v1','FAIL','PRODUCT_ASSERTION',{'detail':'robot_not_visible'},
                      'activities_navigation',None,None),
                     ('ab.m1.wave_stay','browser_v1','FAIL','PRODUCT_ASSERTION',{'detail':'robot_not_visible'},
                      'activities_navigation',None,None)]
            for cid,fmt,status,reason,observed,supplied_stage,expected,expected_stage in cases:
                if supplied_stage is not None:
                    observed['browser_failure_stage'] = supplied_stage
                freeze,summary,report = make_index(root,cid,fmt,status,reason,observed)
                index = evidence.public_index(root,freeze,summary)
                row = index['cases'][0]
                self.assertEqual((row['status'],row['reason']),(status,reason))
                self.assertNotIn('SECRET',json.dumps(index))
                if expected_stage is None:
                    self.assertNotIn('browser_failure_stage', row)
                else:
                    self.assertEqual(row['browser_failure_stage'], expected_stage)
                if expected is False:
                    self.assertTrue(row['browser_error_unclassified'])
                    self.assertNotIn('browser_error_code',row)
                elif expected is None:
                    self.assertTrue({'browser_error_code','browser_error_unclassified'}.isdisjoint(row))
                else:
                    self.assertEqual(row['browser_error_code'],expected)
                report.write_text('{}',encoding='utf-8')
                with self.assertRaisesRegex(ValueError,'SHA-256 mismatch'):
                    evidence.public_index(root,freeze,summary)

    def test_output_limit_drains_original_and_keeps_diagnostic_tail(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "probe.log"
            data = os.urandom(evidence.LOG_LIMIT + 38029) + b"fixed final failure\n"
            with evidence.capture(path) as sink:
                sink.write(data)
            info = evidence.captured_log(path)
            self.assertEqual((info["kind"], info["source_bytes"], info["source_sha256"]),
                             ("head_tail", len(data), hashlib.sha256(data).hexdigest()))
            head = evidence.LOG_LIMIT // 2
            self.assertEqual(path.read_bytes(), data[:head] + data[-(evidence.LOG_LIMIT - head):])
            self.assertEqual(info["bytes"], evidence.LOG_LIMIT)
            self.assertNotEqual(info["sha256"], info["source_sha256"])
            path.write_bytes(b"replacement")
            with self.assertRaisesRegex(ValueError, "probe log digest"):
                evidence.captured_log(path)

    def test_silent_command_records_observed_eof_and_missing_capture_cannot_be_recreated(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "probe.log"
            with evidence.capture(path):
                pass
            info = evidence.captured_log(path)
            self.assertEqual((info["kind"], info["source_bytes"]), ("full", 0))
            self.assertEqual(info["source_sha256"], hashlib.sha256(b"").hexdigest())
            (path.parent / evidence.CAPTURE_RECEIPT).unlink()
            with self.assertRaises(ValueError):
                evidence.captured_log(path)

    def test_oversized_attachment_and_unzoned_timestamps_are_refused(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "attachment.log"
            with path.open("wb") as f:
                f.truncate(evidence.FILE_LIMIT + 1)
            with self.assertRaisesRegex(ValueError, "per-file"):
                evidence.file_record(path)
        self.assertEqual(evidence.timestamp("2026-11-30T08:00:00+08:00").hour, 0)
        self.assertEqual(evidence.timestamp("2026-11-30T00:00:00Z").tzinfo, timezone.utc)
        with self.assertRaisesRegex(ValueError, "timezone"):
            evidence.timestamp("2026-11-30T00:00:00")


if __name__ == "__main__":
    unittest.main()
