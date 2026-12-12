"""Evidence/ownership tests using only temporary synthetic artifacts and controlled adapters."""
import argparse
from contextlib import contextmanager, redirect_stdout
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import MagicMock, Mock, PropertyMock, call, patch

import release_artifacts as artifacts
import release_browser_smoke as probe
import release_graphics_diagnostics as graphics
from test_release_artifacts import png, triangle_glb, WASM


def digest(data):
    return hashlib.sha256(data).hexdigest()


def json_file(path, value):
    path.write_text(json.dumps(value), encoding="utf-8")


class BrowserEvidence(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="browser evidence ")
        self.addCleanup(temp.cleanup)
        work = Path(temp.name).resolve()
        self.root, self.ui = work / "source", work / "ui"
        front, models = self.root / "frontend", self.root / "models/companion"
        front.mkdir(parents=True)
        models.mkdir(parents=True)
        policy = {"schema_version": 1, "static": ["index.html"], "vendor_sha256": {},
                  "companion": ["whale-child.glb","whale-full.png","whale-lips.png"],
                  "generated": ["tutor_ui.js","tutor_ui_bg.wasm"]}
        json_file(front / "release_assets.json", policy)
        (front / "index.html").write_text("<!doctype html><title>Fixture</title>", encoding="ascii")
        model = triangle_glb()
        textures = [("whale-full.png", png([10,20,30,255])), ("whale-lips.png", png([40,50,60,255]))]
        md = {"schema_version":1, "file":"models/companion/whale-child.glb", "file_sha256":digest(model),
              "textures":[{"file":"models/companion/" + name,"sha256":digest(data)} for name, data in textures]}
        json_file(models / "whale-child.json", md)
        git_cmd = ["git","-C",str(self.root),"-c","user.name=Synthetic","-c","user.email=fixture@example.invalid",
                   "-c","commit.gpgsign=false","-c","core.autocrlf=false"]
        for args in (["init","-q"],["config","core.autocrlf","false"],["add","."],["commit","-qm","synthetic"]):
            subprocess.run(git_cmd + args, check=True)
        (self.ui / "assets").mkdir(parents=True)
        self.bodies = {"index.html":(front / "index.html").read_bytes(), "assets/tutor_ui.js": b"export default () => {};",
                       artifacts.WASM_PATH: WASM, "assets/whale-child.glb":model,
                       **{"assets/"+name:data for name,data in textures}}
        for name, data in self.bodies.items():
            (self.ui / name).write_bytes(data)
        json_file(self.ui / artifacts.BUILD_MANIFEST, {"schema_version":1, "wasm_bindgen_version":"0.2.100",
                  "git":artifacts.checkout_git(self.root), "files":{k:digest(v) for k,v in self.bodies.items()}})
        exe = work / "ai-tutor.exe"
        exe.write_bytes(b"Hash fixture; never executed.")
        manifest = work / "candidate.json"
        self.candidate = artifacts.create_candidate(self.root, exe, self.ui, manifest)
        self.args = argparse.Namespace(root=self.root, exe=exe, ui=self.ui, manifest=manifest,
            manifest_sha256=artifacts.hash_file(manifest), output=work / "probe", report=work / "receipt.json",
            headless=True, browser_executable=work/"absent-browser", http_report=None, allow_device_enumeration=False)

    @contextmanager
    def browser(self, args, report):
        report["cleanup"]["browser_started"] = True
        report["browser"] = {"engine":"test_adapter","version":"synthetic"}
        try:
            yield object()
        finally:
            report["cleanup"]["browser_closed"] = True

    @contextmanager
    def server(self, args, fixture, report):
        self.assertEqual((fixture / "frontend/dist" / artifacts.WASM_PATH).read_bytes(), WASM)
        report["cleanup"]["server_started"] = True
        try:
            yield ("http://127.0.0.1:1", "fixture-secret-not-for-publication",
                   {"namespace": "simulator", "learner_id": "fixture-learner", "session_id": "fixture-session"})
        finally:
            report["cleanup"].update(server_exit_code=0, shutdown_accepted=True, descriptor_removed=True, port_released=True)

    def drive(self, browser, session, candidate, args, report):
        for key in probe.CHECKS:
            report["checks"][key] = {"status":"PASS"}
        seq = 0
        for name, body in self.bodies.items():
            for visit in (probe.MEDIA_VISITS if name in probe.WHALE_MEDIA else (None,)):
                item = probe.asset_receipt(report, name, candidate["files"][name], 200, body)
                if visit:
                    seq += 1
                    item.update(visit=visit, request_sequence=seq)
        maps = {"shown":True, "imported":True, "drawn":{"full":1, "lips":1},
                "full":[candidate["files"][probe.WHALE_MEDIA[1]]], "lips":[candidate["files"][probe.WHALE_MEDIA[2]]]}
        report["checks"]["release_whale"]["material_texture_sha256"] = maps
        report["checks"]["character_remount"]["reloaded_materials"] = dict(maps)
        for i, name in enumerate(probe.SCREENSHOTS):
            shot = args.output / name
            shot.write_bytes(png([10,10,10+i,255]))
            report["screenshots"].append({"file":name, "sha256":artifacts.hash_file(shot)})

    def run_probe(self, drive=None, browser=None, server=None):
        with patch.dict(os.environ, {"AI_TUTOR_ACCEPTANCE_RUN_ID":"batch-123","AI_TUTOR_ACCEPTANCE_CASE_ID":"f.release.browser"}), redirect_stdout(io.StringIO()):
            code = probe.run(self.args, browser or self.browser, server or self.server, drive or self.drive)
        raw = self.args.report.read_text(encoding="utf-8")
        self.assertNotIn("fixture-secret", raw)
        return code, json.loads(raw)

    def test_bound_handoff_preserves_every_receipt_without_calling_software_a_real_browser(self):
        code, row = self.run_probe()
        self.assertEqual(code,0)
        self.assertEqual((row["run_id"],row["case_id"]),("batch-123","f.release.browser"))
        self.assertEqual(row["candidate_manifest_sha256"],self.args.manifest_sha256)
        self.assertEqual(row["execution_layer"],"adapter_fixture")
        self.assertEqual(row["browser_diagnostic_version"], 1)
        self.assertNotIn("failure_stage", row)
        self.assertNotIn("_browser_stage", row)
        self.assertFalse(row["candidate_attributed"])
        self.assertTrue(row["candidate_unchanged_after_run"] and row["cleanup"]["confirmed"])
        self.assertEqual(set(row["observed_assets"]),set(self.bodies))
        self.assertEqual(row["artifacts_directory"],"probe")
        self.assertEqual(row["evidence_files"], {
            "probe/" + name: artifacts.hash_file(self.args.output / name) for name in probe.SCREENSHOTS
        })
        self.assertFalse(any(p.name.startswith("isolated-") for p in self.args.output.iterdir()))

    def test_missing_browser_is_not_run_on_a_verified_candidate(self):
        server = Mock(side_effect=AssertionError("must not start a server"))
        code, row = self.run_probe(browser=probe.open_browser, server=server)
        self.assertEqual((code,row["status"],row["reason"]),(2,"NOT_RUN","ENV_REQUIRED"))
        self.assertTrue(row["candidate_verified"])
        self.assertEqual(row["failure_stage"], "browser_launch")
        self.assertTrue(row["cleanup"]["confirmed"])
        server.assert_not_called()

    def test_cli_emits_environment_receipt_for_the_bound_run_without_launching(self):
        args = self.args
        command = [sys.executable, str(Path(__file__).with_name("release_browser_smoke.py")),
                   "--root",str(args.root),"--exe",str(args.exe),"--ui",str(args.ui),
                   "--manifest",str(args.manifest),"--manifest-sha256",args.manifest_sha256,
                   "--output",str(args.output),"--report",str(args.report),
                   "--browser-executable",str(args.browser_executable)]
        env = {**os.environ,"AI_TUTOR_ACCEPTANCE_RUN_ID":"from-executor","AI_TUTOR_ACCEPTANCE_CASE_ID":"f.release.browser"}
        result = subprocess.run(command, env=env, capture_output=True)
        self.assertEqual(result.returncode,2,result.stderr)
        receipt = json.loads(args.report.read_bytes())
        self.assertEqual((receipt["status"],receipt["reason"],receipt["run_id"]),("NOT_RUN","ENV_REQUIRED","from-executor"))
        self.assertEqual(receipt["candidate_manifest_sha256"],args.manifest_sha256)
        self.assertEqual(receipt["execution_layer"],"release_webgl")
        self.assertFalse(receipt["cleanup"]["server_started"] or receipt["cleanup"]["browser_started"])
        self.assertTrue(receipt["cleanup"]["confirmed"])

    def test_served_hash_mismatch_retains_both_hashes_and_revokes_attribution(self):
        def changed(browser, session, candidate, args, report):
            name = artifacts.WASM_PATH
            probe.asset_receipt(report,name,candidate["files"][name],200,b"other")
        code, row = self.run_probe(changed)
        self.assertEqual((code,row["reason"]),(3,"EXECUTOR_ERROR"))
        entry = row["observed_assets"][artifacts.WASM_PATH]
        self.assertEqual(entry["expected_sha256"],digest(WASM))
        self.assertEqual(entry["responses"][0]["sha256"],digest(b"other"))
        self.assertFalse(row["candidate_attributed"])

    def test_render_assertion_keeps_its_own_check_and_cleanup(self):
        def broken(browser, session, candidate, args, report):
            report["active_check"] = "footsteps_shadow"
            probe.require(False,"footsteps_not_alternating")
        code, row = self.run_probe(broken)
        self.assertEqual((code,row["status"],row["reason"]),(1,"FAIL","PRODUCT_ASSERTION"))
        self.assertEqual(row["checks"]["footsteps_shadow"]["error_code"],"footsteps_not_alternating")
        self.assertTrue(row["cleanup"]["confirmed"])

    def test_separate_playwright_waits_retain_their_actual_stage_in_the_original_receipt(self):
        for stage in ("home_navigation", "home_robot_visible", "desktop_pose_api"):
            with self.subTest(stage=stage):
                self.args.output = self.args.output.parent / stage
                self.args.report = self.args.report.parent / (stage + ".json")
                browser = MagicMock()
                page = browser.new_context.return_value.__enter__.return_value.new_page.return_value
                target = {"home_navigation": page.goto,
                          "home_robot_visible": page.locator.return_value.first.wait_for,
                          "desktop_pose_api": page.wait_for_function}[stage]
                target.side_effect = TimeoutError("PRIVATE_SELECTOR_and_runtime_URL")
                def drive(unused_browser, *args):
                    return probe.drive_browser(browser, *args)
                with patch.dict(sys.modules, {"playwright.sync_api": argparse.Namespace(TimeoutError=TimeoutError)}):
                    code, row = self.run_probe(drive)
                target.assert_called_once()
                self.assertEqual((code, row["status"], row["reason"], row["error_code"]),
                                 (1, "FAIL", "PRODUCT_ASSERTION", "workbench_dom_or_render_timeout"))
                self.assertEqual((row["browser_diagnostic_version"], row["failure_stage"]), (1, stage))
                self.assertTrue(row["cleanup"]["confirmed"])
                self.assertNotIn("PRIVATE_SELECTOR", json.dumps(row))
                self.assertNotIn("_browser_stage", row)


    def test_each_mount_needs_its_own_natural_glb_response_and_actual_drawn_pngs(self):
        for fault in ("wrong_lips", "undrawn_body", "same_length_glb", "missing_reload", "duplicate_request", "manual_fetch"):
            with self.subTest(fault=fault):
                self.args.output = self.args.output.parent/fault
                self.args.report = self.args.report.parent/(fault+".json")
                def damage(*args):
                    self.drive(*args)
                    report = args[-1]
                    mesh = report["checks"]["character_remount"]["reloaded_materials"]
                    responses = report["observed_assets"][probe.WHALE_MEDIA[0]]["responses"]
                    if fault == "wrong_lips":
                        mesh["lips"] = mesh["full"]
                    elif fault == "undrawn_body":
                        mesh["drawn"] = {"full":0, "lips":1}
                    elif fault == "same_length_glb":
                        original = self.bodies[probe.WHALE_MEDIA[0]]
                        changed = original[:-1] + bytes([original[-1]^1])
                        probe.asset_receipt(report, probe.WHALE_MEDIA[0], digest(original), 200, changed)
                    elif fault == "missing_reload":
                        responses.pop(1)
                    elif fault == "duplicate_request":
                        responses[1]["request_sequence"] = responses[0]["request_sequence"]
                    elif fault == "manual_fetch":
                        responses[1]["request_source"] = "distribution_probe"
                code, row = self.run_probe(damage)
                self.assertEqual(code, 1 if fault in ("wrong_lips","undrawn_body","missing_reload") else 3)
                self.assertFalse(row["passed"])

    def test_media_visit_is_bound_at_request_start_even_if_completion_arrives_later(self):
        name = probe.WHALE_MEDIA[0]
        origin = "http://127.0.0.1:1"
        report = {"observed_assets":{}}
        watch, request, page = probe.BrowserResponses(origin, self.candidate["files"], report), Mock(), Mock()
        request.method, request.url, request.frame = "GET", origin+"/"+name, page.main_frame
        request.response.return_value.status = 200
        request.response.return_value.body.return_value = self.bodies[name]
        watch.visit = probe.MEDIA_VISITS[0]
        watch.requested(request, page)
        watch.visit = probe.MEDIA_VISITS[1]
        watch.finished(request)
        observed = report["observed_assets"][name]["responses"][0]
        self.assertEqual((observed["visit"],observed["request_sequence"]),(probe.MEDIA_VISITS[0],1))
        request.url += "?release_probe=distribution"
        watch.requested(request, page)
        watch.finished(request)
        self.assertNotIn("visit",report["observed_assets"][name]["responses"][1])

    def test_native_window_uses_browser_window_controls_and_restores_after_a_failure(self):
        context, page = Mock(), Mock()
        session = context.new_cdp_session.return_value
        session.send.side_effect = lambda method, *rest: {'windowId':5,'bounds':{'windowState':'maximized'}} if method.endswith('ForTarget') else {}
        with self.assertRaisesRegex(RuntimeError,'synthetic test only'):
            with graphics.background_window(context,page,'native_window'):
                raise RuntimeError('synthetic test only')
        self.assertEqual([r.args for r in session.send.call_args_list], [
            ('Browser.getWindowForTarget',), ('Browser.setWindowBounds',{'windowId':5,'bounds':{'windowState':'minimized'}}),
            ('Browser.setWindowBounds',{'windowId':5,'bounds':{'windowState':'normal'}}),
            ('Browser.setWindowBounds',{'windowId':5,'bounds':{'windowState':'maximized'}})])
        page.bring_to_front.assert_called_once_with()
        page.evaluate.assert_not_called()
        session.detach.assert_called_once()
        self.assertFalse(graphics.visibility_preflight(Mock(),'native_window',True)['available'])

    def test_hardware_requires_an_identifiable_unmasked_renderer_and_oom_counts_are_bounded(self):
        for renderer, expected in [('ANGLE (Google SwiftShader)','software'),('Intel(R) UHD Graphics','hardware'),
                                   ('VMware NVIDIA virtual GPU','unverified'),('ANGLE','unverified')]:
            self.assertEqual(graphics.backend({'unmasked':True,'renderer':renderer}),expected)
            self.assertEqual(graphics.backend({'unmasked':False,'renderer':renderer}),'unverified')
        path = self.args.report.parent/'memory.events'
        # The Linux kernel emits LF-delimited bytes on every reader's host.
        path.write_bytes(b'oom 4\noom_kill 2\noom_group_kill 0\nprivate 7\n')
        self.assertEqual(graphics.oom_counts(path),{'oom':4,'oom_kill':2,'oom_group_kill':0})
        path.write_bytes(b'oom_kill 2\n')
        self.assertIsNone(graphics.oom_counts(path))
        path.write_bytes(b'oom 1\noom_kill 0\n'+b'x'*2049)
        self.assertIsNone(graphics.oom_counts(path))

    def test_absent_host_cgroup_counters_remain_unavailable(self):
        if os.name == 'nt':
            self.assertIsNone(graphics.oom_counts())
        else:
            with patch.object(Path,'read_text',side_effect=FileNotFoundError):
                self.assertIsNone(graphics.oom_counts())

    def test_stale_http_receipt_prevents_launch(self):
        self.args.http_report = self.args.report.with_name("old-http.json")
        json_file(self.args.http_report,{"passed":True,"candidate_manifest_sha256":"0"*64})
        browser = Mock(side_effect=AssertionError("browser must not start"))
        code, row = self.run_probe(browser=browser)
        self.assertEqual((code,row["error_code"]),(3,"http_evidence_mismatch"))
        self.assertEqual(row["failure_stage"], "prior_http_evidence")
        browser.assert_not_called()

    def test_prior_http_binds_this_run_every_http_body_and_normal_shutdown(self):
        args, candidate = self.args, self.candidate
        path = args.report.with_name("preceding-http.json")
        receipt = {"schema_version":1, "test_type":"release_process_http_fixture", "passed":True,
                   "checks_passed":True, "candidate_verified":True, "candidate_unchanged_after_run":True,
                   "candidate_manifest_sha256":args.manifest_sha256, "executable":candidate["executable"],
                   "ui_manifest_sha256":candidate["ui_manifest_sha256"], "ui_build_git":candidate["git"],
                   "expected_files":candidate["files"], "process_exit_code":0, "descriptor_removed_by_process":True,
                   "shutdown_http_accepted":True, "acceptance_run_id":"this-run", "acceptance_case_id":"f.release.http",
                   "http_assets":{k:{"sha256":v, "expected_sha256":v, "http_status":200, "bytes":len(self.bodies[k])}
                                  for k,v in candidate["files"].items()}}
        with patch.dict(os.environ, {"AI_TUTOR_ACCEPTANCE_RUN_ID":"this-run","AI_TUTOR_ACCEPTANCE_CASE_ID":"f.release.webgl"}):
            json_file(path,receipt)
            self.assertEqual(probe.verify_http(path,args.manifest_sha256,candidate),artifacts.hash_file(path))
            for change, error in (({"acceptance_run_id":"old-run"},"another_run"),
                                  ({"http_assets":{}},"incomplete"),
                                  ({"http_assets":{**receipt["http_assets"], "index.html":{}}},"invalid_response"),
                                  ({"forced_owned_process_stop":True},"mismatch")):
                with self.subTest(error=error):
                    json_file(path,{**receipt,**change})
                    with self.assertRaisesRegex(probe.ProbeIssue,error):
                        probe.verify_http(path,args.manifest_sha256,candidate)

    def test_wrong_executable_prevents_browser_and_original_digests_are_recorded(self):
        self.args.exe.write_bytes(b"wrong candidate")
        browser = Mock(side_effect=AssertionError("browser must not start"))
        code, row = self.run_probe(browser=browser)
        self.assertEqual((code,row["reason"]),(3,"EXECUTOR_ERROR"))
        self.assertIn(self.candidate["executable"]["sha256"],row["integrity_detail"])
        self.assertIn(digest(b"wrong candidate"),row["integrity_detail"])
        browser.assert_not_called()

    def test_artifacts_swapped_during_the_session_fail_postflight(self):
        def swap(*args):
            self.drive(*args)
            (self.ui / artifacts.WASM_PATH).write_bytes(WASM + b"\0\x02\x01x")
        code, row = self.run_probe(swap)
        self.assertEqual((code,row["reason"]),(3,"EXECUTOR_ERROR"))
        self.assertFalse(row["candidate_unchanged_after_run"])

    def test_zero_real_observations_cannot_pass(self):
        def missing_receipts(*args):
            self.drive(*args)
            args[-1]["observed_assets"][artifacts.WASM_PATH]["responses"].clear()
        code, row = self.run_probe(missing_receipts)
        self.assertEqual(code,3)
        self.assertIn("invalid_network_receipt",row["error_code"])

    def test_identical_support_screenshots_cannot_pass_as_visible_motion(self):
        def same_pixels(browser,session,candidate,args,report):
            self.drive(browser,session,candidate,args,report)
            replacement = args.output / "right-support.png"
            replacement.write_bytes((args.output / "left-support.png").read_bytes())
            next(s for s in report["screenshots"] if s["file"] == replacement.name)["sha256"] = artifacts.hash_file(replacement)
        code, row = self.run_probe(same_pixels)
        self.assertEqual((code,row["error_code"]),(1,"rendered_footsteps_visually_identical"))

    def test_browser_request_finished_callback_hashes_actual_body_and_records_csp(self):
        origin = "http://127.0.0.1:4321"
        report = {"observed_assets":{}}
        watch = probe.BrowserResponses(origin,self.candidate["files"],report)
        req = Mock()
        req.url = origin + "/"
        response = req.response.return_value
        response.status = 200
        response.header_value.return_value = "script-src 'self' 'wasm-unsafe-eval'"
        response.body.return_value = self.bodies["index.html"]
        watch.finished(req)
        watch.check()
        self.assertEqual(report["document_csp"],response.header_value.return_value)
        self.assertEqual(report["observed_assets"]["index.html"]["responses"][0]["sha256"],digest(response.body.return_value))
        response.body.return_value = b"changed"
        watch.finished(req)
        with self.assertRaisesRegex(probe.ProbeIssue,"browser_asset_identity"):
            watch.check()
        self.assertEqual(len(report["observed_assets"]["index.html"]["responses"]),2)

    def test_optional_adapters_and_lazy_xr_use_independent_browser_receipts(self):
        origin = "http://127.0.0.1:4321"
        bridge = "assets/companion-execution-bridge.js"
        transport = "assets/companion-c1-transport.js"
        bodies = {bridge: b"export default 'bridge';", transport: b"export default 'transport';"}
        xr_files = ("xr-scene.js", "xr-companion.js", "xr-panel.js", "xr-environment.js")
        bodies.update({"assets/" + name: name.encode() for name in xr_files})
        files = {name: digest(body) for name, body in bodies.items()}
        for natural in (None, *bodies):
            with self.subTest(natural=natural):
                report = {"observed_assets": {}}
                watch = probe.BrowserResponses(origin, files, report)
                page = MagicMock()

                def complete(url):
                    req = Mock()
                    req.url = url
                    name = probe.urlsplit(url).path.lstrip("/")
                    req.response.return_value.status = 200
                    req.response.return_value.body.return_value = bodies[name]
                    watch.finished(req)

                if natural:
                    complete(origin + "/" + natural)
                page.evaluate.side_effect = lambda script, url: complete(url)
                watch.check_distributed_adapters(page)
                watch.check(complete=True)
                watch.check_distributed_adapters(page)
                self.assertEqual(page.evaluate.call_count, len(files) - int(natural is not None))
                for name in files:
                    receipt, = report["observed_assets"][name]["responses"]
                    self.assertEqual(receipt["sha256"], files[name])
                    source = "application" if name == natural else "distribution_probe"
                    self.assertEqual(receipt["request_source"], source)

        report = {"observed_assets": {}}
        watch = probe.BrowserResponses(origin, files, report)
        req = Mock()
        req.url = origin + "/" + transport + "?release_probe=distribution"
        req.response.return_value.status = 200
        req.response.return_value.body.return_value = b"different"
        page = MagicMock()
        page.evaluate.side_effect = lambda script, url: watch.finished(req) if url == req.url else None
        watch.check_distributed_adapters(page)
        report["_browser_stage"] = "network_receipts"
        with self.assertRaisesRegex(probe.ProbeIssue, "browser_asset_identity:" + transport) as caught:
            watch.check(complete=True)
        self.assertEqual(caught.exception.stage, "distributed_c1_transport")

    def test_xr_room_entry_still_needs_an_application_load(self):
        files = {"assets/xr-room.js": digest(b"room")}
        watch = probe.BrowserResponses("http://127.0.0.1:4321", files, {"observed_assets": {}})
        page = MagicMock()
        watch.check_distributed_adapters(page)
        page.evaluate.assert_not_called()
        with self.assertRaisesRegex(probe.ProbeIssue, "required_browser_assets_not_loaded"):
            watch.check(complete=True)

    def test_nonoptional_asset_cannot_use_a_distribution_receipt(self):
        def mislabeled(*args):
            self.drive(*args)
            receipt, = args[-1]["observed_assets"][artifacts.WASM_PATH]["responses"]
            receipt["request_source"] = "distribution_probe"
        code, row = self.run_probe(mislabeled)
        self.assertEqual((code, row["error_code"]), (3, "invalid_network_receipt:" + artifacts.WASM_PATH))

    def test_incomplete_visibility_is_environment_required_even_if_other_scenes_pass(self):
        def no_background(*args):
            self.drive(*args)
            args[-1]["checks"]["hidden_restore"] = {"status":"NOT_RUN","reason":"ENV_REQUIRED",
                                                   "error_code":"browser_did_not_hide_background_tab"}
        code, row = self.run_probe(no_background)
        self.assertEqual((code,row["status"],row["error_code"]),(2,"NOT_RUN","browser_did_not_hide_background_tab"))
        self.assertEqual(row["failure_stage"], "hidden_tab_observation")
        self.assertEqual(row["checks"]["narrow_viewport"]["status"],"PASS")

    def test_failed_owned_cleanup_takes_precedence_over_otherwise_good_receipts(self):
        @contextmanager
        def unclean(args, fixture, report):
            with self.server(args,fixture,report) as session:
                yield session
            report["cleanup"]["forced_stop"] = True
        code, row = self.run_probe(server=unclean)
        self.assertEqual((code,row["reason"]),(3,"EXECUTOR_ERROR"))
        self.assertEqual(row["failure_stage"], "owned_cleanup")
        self.assertFalse(row["cleanup"]["confirmed"])
        self.assertFalse(row["passed"])

    def test_foreign_pid_cannot_supply_token_or_receive_shutdown(self):
        fake = Mock(pid=1234, returncode=0)
        fake.poll.return_value = None
        original_popen = subprocess.Popen
        def launch(*args, **kwargs):
            if args[0][0] != str(self.args.exe):
                return original_popen(*args, **kwargs)
            descriptor = kwargs["cwd"] / "runtime/server.json"
            descriptor.parent.mkdir(exist_ok=True)
            json_file(descriptor,{"pid":4321,"port":1,"token":"fixture-secret"})
            return fake
        with patch.object(probe.subprocess,"Popen",side_effect=launch), patch.object(probe,"HttpClient") as client:
            code, row = self.run_probe(server=probe.owned_server)
            client.assert_not_called()
        self.assertEqual(code,3)
        self.assertEqual(row["outcome_before_cleanup"]["error_code"],"owned_server_descriptor_mismatch")
        self.assertTrue(fake.wait.called)

    def test_private_renderer_identity_comes_from_the_owned_simulator_session(self):
        learner_id, session_id = "private-fixture-learner", "private-fixture-session"
        identity = {"namespace": "simulator", "learner_id": learner_id, "session_id": session_id,
                    "learner_epoch": 1, "generation": 2}
        for change in ({}, {"namespace": "real"}, {"learner_id": "another"}, {"session_id": "stale"}):
            with self.subTest(change=change):
                client = Mock()
                client.api.side_effect = [{"learner_id": learner_id}, {"session_id": session_id},
                                          {"identity": {**identity, **change}}]
                if change:
                    with self.assertRaisesRegex(probe.ProbeIssue, "synthetic_session_unavailable"):
                        probe.synthetic_session_identity(client)
                else:
                    self.assertEqual(probe.synthetic_session_identity(client), identity)
                self.assertEqual(client.api.call_args_list, [
                    call("POST", "/api/learners", {"name": "Synthetic WebGL", "namespace": "simulator"}),
                    call("POST", "/api/sessions", {"learner_id": learner_id, "resume": True}),
                    call("GET", "/api/companion/world")])

    def test_only_owned_passive_renderer_posts_are_forwarded(self):
        origin = "http://127.0.0.1:123"
        identity = {"namespace": "simulator", "learner_id": "private-learner", "session_id": "private-session",
                    "learner_epoch": 1, "generation": 2}
        report = {"renderer_lifecycle_forwarded": {}, "transport_modified": False}
        watch = probe.BrowserResponses(origin, {}, report, identity)
        common = {"contract_version": "companion_motion_c1_v1", "expected_identity": identity}
        register = {**common, "renderer_instance_id": "private-mount", "rig": {}}
        retire = {**common, "request_id": "private-retirement", "renderer": {"renderer_instance_id": "private-mount"},
                  "reason": "unmounted"}

        def request(url, body, method="POST"):
            route = Mock()
            route.request.url, route.request.method = url, method
            if isinstance(body, Exception):
                type(route.request).post_data_json = PropertyMock(side_effect=body)
            else:
                route.request.post_data_json = body
            watch.route(route)
            return route

        for body in (register, {**register, "replaces_renderer": retire["renderer"]}):
            request(origin + probe.REGISTER_RENDERER, body).continue_.assert_called_once()
        for reason in ("hidden", "unmounted", "reduced_motion", "context_lost", "character_changed"):
            request(origin + probe.RETIRE_RENDERER, {**retire, "reason": reason}).continue_.assert_called_once()
        self.assertEqual(report["renderer_lifecycle_forwarded"], {probe.REGISTER_RENDERER: 2, probe.RETIRE_RENDERER: 5})
        self.assertFalse(report["transport_modified"])
        watch.check()
        for url, body, method in (
            (origin + probe.REGISTER_RENDERER + "?other=1", register, "POST"),
            ("https://example.invalid" + probe.REGISTER_RENDERER, register, "POST"),
            (origin + probe.REGISTER_RENDERER, register, "PUT"),
            (origin + probe.REGISTER_RENDERER, ValueError("invalid fixture JSON"), "POST"),
            (origin + probe.REGISTER_RENDERER, {**register, "expected_identity": {**identity, "session_id":"other"}}, "POST"),
            (origin + probe.REGISTER_RENDERER, {**register, "expected_identity": {**identity, "learner_epoch": True}}, "POST"),
            (origin + probe.RETIRE_RENDERER, {**retire, "execution_id": "active"}, "POST"),
            (origin + probe.RETIRE_RENDERER, {**retire, "reason": "explicit_cancel"}, "POST"),
            (origin + "/api/companion/renderer/observe", register, "POST"),
            (origin + "/api/companion/motion/plan", register, "POST"),
            (origin + "/api/companion/motion/execution/claim", register, "POST"),
            (origin + "/api/audio/record/start", register, "POST"),
        ):
            with self.subTest(url=url, method=method):
                route = request(url, body, method)
                route.abort.assert_called_once()
                route.continue_.assert_not_called()
        self.assertTrue(report["transport_modified"])
        self.assertNotIn("private-", json.dumps(report))
        with self.assertRaisesRegex(probe.ProbeIssue, "unexpected_network_operation"):
            watch.check()

    def test_enumeration_and_external_network_policies_are_observable(self):
        origin = "http://127.0.0.1:123"
        for allow in (False,True):
            with self.subTest(allow=allow):
                report={"input":{"allow_device_enumeration":allow},"transport_modified":False,
                        "device_enumeration_blocked":{},"device_enumeration_allowed":{}}
                watch = probe.BrowserResponses(origin,{},report)
                for path in probe.ENUMERATION:
                    route = Mock()
                    route.request.url, route.request.method = origin + path,"GET"
                    watch.route(route)
                    if allow:
                        route.continue_.assert_called_once()
                    else:
                        route.fulfill.assert_called_once()
                        self.assertEqual(route.fulfill.call_args.kwargs["status"],403)
                self.assertEqual(report["transport_modified"],not allow)
                self.assertEqual(len(report["device_enumeration_allowed" if allow else "device_enumeration_blocked"]),2)
                for url,method in [(origin+"/api/audio/record/start","POST"),("https://example.invalid/","GET")]:
                    route = Mock()
                    route.request.url,route.request.method = url,method
                    watch.route(route)
                    route.abort.assert_called_once()
                    route.continue_.assert_not_called()
                with self.assertRaisesRegex(probe.ProbeIssue,"unexpected_network_operation"):
                    watch.check()

    def test_navigation_may_only_stop_playback_on_the_owned_core_and_must_receive_200(self):
        origin = "http://127.0.0.1:123"
        url = origin + probe.PLAYBACK_STOP
        identity = {"namespace": "simulator"}
        for case_url, method, body, owner, accepted in (
            (url, "POST", {}, identity, True),
            (url, "POST", {}, None, False),
            (url + "?other=1", "POST", {}, identity, False),
            ("https://example.invalid" + probe.PLAYBACK_STOP, "POST", {}, identity, False),
            (url + "/", "POST", {}, identity, False),
            (url.replace("/stop", "/start"), "POST", {}, identity, False),
            (url, "PUT", {}, identity, False),
            (url, "POST", {"source": "synthetic"}, identity, False),
            (url, "POST", [], identity, False),
            (url, "POST", None, identity, False),
            (url, "POST", ValueError(), identity, False),
        ):
            with self.subTest(url=case_url, method=method, body=body, owner=owner):
                report = {"playback_stops_forwarded": 0, "playback_stops_accepted": 0, "observed_assets": {}}
                watch = probe.BrowserResponses(origin, {}, report, owner)
                route = Mock()
                route.request.url, route.request.method = case_url, method
                if isinstance(body, Exception):
                    type(route.request).post_data_json = PropertyMock(side_effect=body)
                else:
                    route.request.post_data_json = body
                watch.route(route)
                if accepted:
                    route.continue_.assert_called_once()
                    route.fulfill.assert_not_called()
                    self.assertEqual(report["playback_stops_forwarded"], 1)
                    with self.assertRaisesRegex(probe.ProbeIssue, "navigation_playback_stop_receipt_missing"):
                        watch.check(complete=True)
                    route.request.response.return_value.status = 200
                    watch.finished(route.request)
                    self.assertEqual(report["playback_stops_accepted"], 1)
                    watch.check(complete=True)
                    route.request.response.return_value.status = 403
                    watch.finished(route.request)
                    with self.assertRaisesRegex(probe.ProbeIssue, "navigation_playback_stop_failed"):
                        watch.check()
                else:
                    route.abort.assert_called_once()
                    route.continue_.assert_not_called()
                    self.assertEqual(report["playback_stops_forwarded"], 0)
                    with self.assertRaisesRegex(probe.ProbeIssue, "unexpected_network_operation"):
                        watch.check()

    def test_enumeration_modes_have_different_input_digests(self):
        _, blocked = self.run_probe()
        self.args.output = self.args.output.with_name("authorized-probe")
        self.args.report = self.args.report.with_name("authorized-receipt.json")
        self.args.allow_device_enumeration = True
        _, allowed = self.run_probe()
        self.assertNotEqual(allowed["input_sha256"],blocked["input_sha256"])

    def test_foot_evidence_rejects_frozen_shadow_and_same_side_steps(self):
        def sample(x,left):
            return {"route":{"activity":"walking","x":x,"z":0}, "webgl":True,"draws":3,"triangles":10,
                    "shadowVisible":True,"root":[x,0,0],"shadow":[x,0,0],"frame":1 if left else 2,
                    "shadowMapEnabled":False,"shadowDrawFrame":1 if left else 2,
                    "feet":[[0,.025,.04],[0,0,-.04]] if left else [[0,0,-.04],[0,.025,.04]]}
        self.assertIsNotNone(probe.gait_evidence([sample(0,True),sample(.06,False)]))
        self.assertIsNone(probe.gait_evidence([sample(0,True),sample(.06,True)]))
        self.assertIsNone(probe.gait_evidence([sample(0,True),{**sample(.06,False),"shadow":[0,0,0]}]))
        self.assertIsNone(probe.gait_evidence([sample(0,True),{**sample(.06,False),"shadowDrawFrame":1}]))
        self.assertIsNone(probe.gait_evidence([sample(0,True),{**sample(.06,False),"shadowVisible":False}]))

    @unittest.skipUnless(shutil.which("node"),"Node needed for browser observer syntax check")
    def test_injected_observers_and_readers_parse_as_javascript(self):
        for script in (probe.texture_observers(self.ui),probe.SNAPSHOT,probe.TEXTURES):
            result = subprocess.run(["node","--check"],input=script,text=True,capture_output=True)
            self.assertEqual(result.returncode,0,result.stderr)

    @unittest.skipUnless(shutil.which("node"), "Node is needed for native Blob and Web Crypto")
    def test_texture_observation_binds_real_blob_bytes_to_displayed_images_with_bounded_reads(self):
        script = """
        const assert = require('node:assert/strict'), input = JSON.parse(require('node:fs').readFileSync(0,'utf8'));
        globalThis.crypto ??= require('node:crypto').webcrypto;
        globalThis.window = globalThis; globalThis.document = {addEventListener() {}};
        eval(input.observer);
        const readMaterials = eval(input.reader), urls = window.__releaseProbe.urls;
        let total = 0;
        class Counted extends Blob {
          slice(a,b) { assert.equal(a,0); assert.equal(b,8); this.headers = (this.headers || 0)+1; return super.slice(a,b); }
          arrayBuffer() { this.full = (this.full || 0)+1; total += this.size; return super.arrayBuffer(); }
        }
        async function observe(bytes,type) {
          const blob = new Counted([Buffer.from(bytes)],{type}), url = URL.createObjectURL(blob);
          const digest = await urls.get(url);
          URL.revokeObjectURL(url);
          return {blob,url,digest};
        }
        (async () => {
          const full = await observe(input.full,'application/octet-stream'), lips = await observe(input.lips,'image/png');
          assert.equal(full.digest,input.fullPin); assert.equal(lips.digest,input.lipsPin);
          assert.equal(full.blob.headers,1); assert.equal(full.blob.full,1);
          const image = src => ({width:1,height:1,src});
          const material = (name,src) => ({name,map:{image:image(src)}});
          const mats = [material('GLTF_MAT_C02_Skin_Full',full.url), material('GLTF_MAT_C02_Projected_Lips',lips.url)];
          const mesh = {isMesh:true,material:mats,onAfterRender(){}}, renderer = {info:{render:{frame:8}}};
          const el = {_renderer:renderer, _characters:{whale:{root:{visible:true,traverse(fn){fn(mesh);}}},robot:{root:{visible:false}}}};
          window.__releaseProbe.loaded.add(el);
          assert.deepEqual(await readMaterials(el), {full:[input.fullPin],lips:[input.lipsPin],drawn:{full:0,lips:0},shown:true,imported:true});
          mats.forEach(m => {m.visible = true; mesh.onAfterRender(renderer,null,null,{},m);});
          assert.deepEqual((await readMaterials(el)).drawn, {full:1,lips:1});
          renderer.info.render.frame++;
          assert.deepEqual((await readMaterials(el)).drawn, {full:0,lips:0});
          mats[0].map.image.src = lips.url;
          assert.deepEqual((await readMaterials(el)).full,[input.lipsPin]);
          mats[0].map.image.src = 'blob:unobserved';
          assert.equal((await readMaterials(el)).full[0], undefined);

          const badHeader = input.full.slice(); badHeader[7] ^= 1;
          const disguised = await observe(badHeader,'image/png');
          assert.equal(disguised.digest,null); assert.equal(disguised.blob.headers,1); assert.equal(disguised.blob.full,undefined);
          const wrongSize = await observe([...input.full,1,2,3,4,5,6,7,8,9],'application/octet-stream');
          assert.equal(wrongSize.digest,undefined); assert.equal(wrongSize.blob.headers,undefined); assert.equal(wrongSize.blob.full,undefined);
          const altered = input.full.slice(); altered[altered.length-1] ^= 1;
          assert.notEqual((await observe(altered,'application/octet-stream')).digest,input.fullPin);
          for (let i=0; i<140; ++i) await observe(input.full,'application/octet-stream');
          assert.ok(total <= 8*(input.full.length+input.lips.length)); assert.ok(urls.size<=128);
        })().catch(error => { console.error(error); process.exitCode=1; });
        """
        full, lips = (self.bodies["assets/whale-"+name+".png"] for name in ("full", "lips"))
        data = {"observer":probe.texture_observers(self.ui), "reader":probe.TEXTURES, "full":list(full), "lips":list(lips),
                "fullPin":digest(full), "lipsPin":digest(lips)}
        result = subprocess.run(["node", "-e", script], input=json.dumps(data), text=True, capture_output=True, timeout=20)
        self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == "__main__":
    unittest.main()
