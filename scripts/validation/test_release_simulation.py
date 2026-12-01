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
import release_scene_probe as scene
from copy import deepcopy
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

    def test_six_layers_preserve_product_environment_and_three_owner_dependencies(self):
        self.assertEqual(self.cli("--expect-source", self.sha, layer="all"), 2)
        report, _ = read_json(self.output/"public-summary.json")
        rows = report["layers"]
        self.assertEqual(report["source_sha"], self.sha)
        self.assertEqual([r["layer"] for r in rows], list(simulation.LAYERS))
        self.assertEqual((rows[0]["status"], rows[0]["executed"]), ("PASS", True))
        self.assertEqual(rows[0]["observation"]["pm_tests"]["pass"], 20)
        self.assertEqual(len(rows[0]["observation"]["scenarios"]), 7)
        self.assertTrue(all((r["status"],r["reason"],r["detail"]) == ("NOT_RUN","ENV_REQUIRED","pinned_native_bundle_required")
                            for r in rows[1:3]))
        self.assertTrue(all((r["status"], r["reason"], r["executed"]) == ("NOT_RUN", "DEP_REQUIRED", False)
                            and r["missing_contracts"] for r in rows[3:]))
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
            if case["level"] in ("scripted_model","real_model","device"):
                self.assertTrue(case["requirements"]["dependencies"])
        self.assertEqual(self.cli(layer="scripted_model"), 2)
        report, _ = read_json(self.output/"public-summary.json")
        self.assertFalse(any(row["executed"] for row in report["layers"]))
        self.assertEqual(report["commands"], [])


    def scene_driver_fixture(self):
        sha = '2'*64
        source = {'git':{'sha':'a'*40,'dirty':False},'inputs':{n:{'sha256':sha} for n in scene.DRIVERS}}
        raw = {'status':'PASS','errors':[],'source':'authenticated_core_yew_webgl','inputs':{
            'driver_sha256':{Path(n).name:sha for n in scene.DRIVERS}}, 'assets':{'git':source['git'],'mode':'pinned_dist',
            'manifest_sha256':sha},'cases':[], 'responses':[], 'webgl':{'classification':'software'}}
        for mode in scene.MODES:
            moving = mode in ('direct','moved','detour')
            outcome = 'completed' if moving else 'blocked' if mode == 'blocked' else 'unknown'
            before = {'canvases':1,'world':'scene','radius':1.0135693293413723,'root':{'x':-2.0,'z':1.46},'progress':0}
            after = {**before, 'progress':1 if moving else 0, 'last_draw':{'source':'webgl_gpu_completed'}}
            if moving:
                after['root'] = {'x':2.0, 'z':0.32 if mode == 'moved' else 1.46}
            points = [before['root'], after['root']]
            if mode == 'detour':
                points[1:1] = [{'x':x, 'z':0.32} for x in (-1.3,0.0,1.3)]
            prefix = ([{'step_id':mode+'-first'},{'step_id':mode+'-last','source':'c1_renderer_completed',
                      'c1_receipt_seq':2,'c1_execution_id':mode}] if moving else [])
            core = {'status':outcome, 'reason':'scene_path_blocked' if mode == 'blocked' else None,
                    'virtual_only':True,'actuator_execution':False,'completed_prefix':prefix,'steps_issued':len(prefix),
                    'verified_effects':{'arrived':moving,'facing':moving}}
            raw['cases'].append({'mode':mode,'status':'PASS','outcome':outcome,'before':before,'after':after,
                                 'core':core,'root_frames':[{**p,'same':True} for p in points]})
            if moving:
                raw['responses'].extend({'path':'/api/companion/motion/receipt','code':200,'value':{'execution_id':mode,
                    'source':'browser_renderer_report','actuator_execution':False,'receipt_seq':n,'status':s}}
                    for n,s in ((1,'started'),(2,'completed')))
        candidate = {'ui_manifest_sha256':sha}
        return raw, source, candidate

    def test_actual_yew_scene_report_requires_all_modes_and_unbroken_core_and_gpu_evidence(self):
        raw,source,candidate = self.scene_driver_fixture()
        self.assertEqual(len(scene.scene_result(raw,source,candidate)['cases']),5)
        for fault in ('missing_step','reused_step','missing_case','missing_gpu','missing_receipt','wrong_execution','moved_while_blocked'):
            with self.subTest(fault=fault):
                bad = deepcopy(raw)
                if fault == 'missing_step':
                    bad['cases'][1]['core']['completed_prefix'].pop(0)
                elif fault == 'reused_step':
                    bad['cases'][0]['core']['completed_prefix'][0]['step_id']='direct-last'
                elif fault == 'missing_case':
                    bad['cases'].pop(1)
                elif fault == 'missing_gpu':
                    bad['cases'][0]['after']['last_draw']['source']='requestAnimationFrame'
                elif fault == 'missing_receipt':
                    bad['responses'].pop(0)
                elif fault == 'wrong_execution':
                    bad['responses'][0]['value']['execution_id']='stale-owner'
                else:
                    bad['cases'][3]['after']['progress']=1
                with self.assertRaises(scene.ProbeIssue) as error:
                    scene.scene_result(bad,source,candidate)
                self.assertEqual(error.exception.reason,'PRODUCT_ASSERTION')

    def test_replay_detour_geometry_and_moved_endpoint_from_actual_samples(self):
        raw, source, candidate = self.scene_driver_fixture()
        main = scene.DRIVERS[0]
        pin = hash_file(self.root/main)
        source['inputs'][main]['sha256'] = raw['inputs']['driver_sha256'][Path(main).name] = pin
        for line in (108,109,111,159):
            with self.subTest(line=line):
                bad = deepcopy(raw)
                detour = bad['cases'][2]
                if line == 108:
                    detour['root_frames'][2]['z'] = 1.46
                elif line == 109:
                    detour['root_frames'] = [{**detour['before']['root'],'same':True},
                                             {'x':1.5,'z':0.55,'same':True}, {**detour['after']['root'],'same':True}]
                elif line == 111:
                    detour['before']['root']['z'] = detour['after']['root']['z'] = 0.32
                else:
                    bad['cases'][0]['after']['root'] = {'x':0.0,'z':0.0}
                    bad['cases'][1]['after']['root'] = {'x':0.1,'z':0.0}
                with self.assertRaises(scene.ProbeIssue) as rejected:
                    scene.checked_scene_result(bad,source,candidate,0,'a'*64)
                self.assertEqual(rejected.exception.code,'scene_recheck_assertion')
                if line != 159:
                    bad['cases'] = bad['cases'][:3]
                    detour['status'] = 'FAIL'
                message = 'AssertionError [ERR_ASSERTION]: failed\n    at file:///frozen/'+main+':'+str(line)+':1'
                bad.update(status='FAIL',browser='145.0',error=message)
                with self.assertRaises(scene.ProbeIssue) as original:
                    scene.checked_scene_result(bad,source,candidate,1,'a'*64)
                self.assertEqual(original.exception.code,'scene_driver_product_assertion')
                # A stock stack line cannot prove a failure contradicted by the retained original.
                contradictory = deepcopy(raw)
                contradictory.update(status='FAIL',browser='145.0',error=message)
                if line != 159:
                    contradictory['cases'] = contradictory['cases'][:3]
                    contradictory['cases'][-1]['status'] = 'FAIL'
                with self.assertRaises(scene.ProbeIssue) as contradicted:
                    scene.checked_scene_result(contradictory,source,candidate,1,'a'*64)
                self.assertEqual(contradicted.exception.code,'scene_driver_unclassified_failure')
        for value in (None, True, '0.32', float('nan'), float('inf')):
            with self.subTest(invalid_z=value):
                bad = deepcopy(raw)
                bad['cases'][2]['root_frames'][2]['z'] = value
                with self.assertRaises(scene.ProbeIssue) as missing:
                    scene.checked_scene_result(bad,source,candidate,0,'a'*64)
                self.assertEqual(missing.exception.reason,'EXECUTOR_ERROR')

    def test_webgl_reaudit_reopens_the_driver_response_and_registered_terminal_png(self):
        from release_evidence import capture, captured_log
        from test_release_artifacts import png
        raw, source, candidate = self.scene_driver_fixture()
        candidate['executable_sha256'] = 'a'*64
        output = self.work/'probe'
        base = 'b-scene/driver/product-scene-2026-12-01T12-23-45.001Z-72/'
        report, shot = base+'report.json',base+'terminal.png'
        path = output/shot
        path.parent.mkdir(parents=True)
        path.write_bytes(png((7,8,9,255)))
        raw.update(screenshot='terminal.png',screenshot_sha256={'terminal.png':hash_file(path)})
        (output/report).write_text(json.dumps(raw))
        log = output/'b-scene/output.log'
        with capture(log) as stream:
            stream.write(b'unit Scene driver result\n')
        logs = captured_log(log)
        native = {'schema_version':1,'kind':'scene_native_lifecycle','layer':'webgl','candidate_sha256':candidate['executable_sha256'],
                  'descriptor_pid_port_matched':True,'peer_check':'established_server_socket_owner','verified_connections':1,
                  'server_started':True,'shutdown_accepted':True,'exit_code':0,'descriptor_removed':True,'port_released':True,'forced_stop':False}
        (output/'scene-native.json').write_text(json.dumps(native))
        pins = {report:hash_file(output/report),shot:hash_file(path),'scene-native.json':hash_file(output/'scene-native.json'),
                'b-scene/output.log':logs['stored_sha256'],'b-scene/probe-log-capture.json':logs['capture_receipt_sha256']}
        commands = [{'operation':'scene-browser','node_sha256':'e'*64,'chromium_sha256':'f'*64,'exit_code':0,'cleanup_confirmed':True},
                    {'operation':'scene-native-webgl','candidate_sha256':candidate['executable_sha256'],'exit_code':0,
                     'cleanup_confirmed':True,'process_image_verified':True}]
        row = {'layer':'webgl','observation':scene.scene_result(raw,source,candidate)}
        summary = {'candidate':candidate,'candidate_executed':True,'execution_scope':'candidate_scene_layers',
                   'evidence_sha256':pins,'exit_code':0,'commands':commands}
        def verify():
            simulation.recheck_native(self.root,output,lambda name:read_json(output/name,pins[name])[0],summary,row,source)
        verify()
        old = path.read_bytes()
        path.write_bytes(png((9,8,7,255)))
        self.assertEqual(len(old),path.stat().st_size)
        pins[shot] = hash_file(path)
        with self.assertRaisesRegex(ValueError,'image'):
            verify()
        path.write_bytes(old)
        pins[shot] = hash_file(path)
        raw['cases'].pop()
        (output/report).write_text(json.dumps(raw))
        pins[report] = hash_file(output/report)
        with self.assertRaisesRegex(ValueError,'assertions'):
            verify()

    def test_scene_failure_requires_a_reviewed_product_frame_and_matching_ui(self):
        original,source,candidate = self.scene_driver_fixture()
        main = scene.DRIVERS[0]
        main_pin = hash_file(self.root/main)
        source['inputs'][main]['sha256'] = original['inputs']['driver_sha256'][Path(main).name] = main_pin
        original.update(status='FAIL',browser='145.0',cases=[{'mode':'direct','status':'PASS'},{'mode':'moved','status':'FAIL'}])
        private = 'unreleased-synthetic-text'
        for message,line,mutate,reason,code in (
            ('Error: EEXIST: file already exists, cp',17,None,'EXECUTOR_ERROR','scene_driver_setup_failed'),
            ('AssertionError [ERR_ASSERTION]: Wrong UI build manifest digest',19,'ui','EXECUTOR_ERROR','scene_driver_setup_failed'),
            ('TargetClosedError: Target page, context or browser has been closed',55,None,'EXECUTOR_ERROR','scene_driver_setup_failed'),
            ('Error: Cannot load Playwright',20,'no_browser','EXECUTOR_ERROR','scene_driver_setup_failed'),
            ("browserType.launch: Executable doesn't exist",21,'no_browser','ENV_REQUIRED','scene_driver_runtime_unavailable'),
            ('AssertionError [ERR_ASSERTION]: '+private,145,None,'PRODUCT_ASSERTION','scene_driver_product_assertion'),
            ('locator.inputValue: Timeout 14000ms exceeded.',55,None,'PRODUCT_ASSERTION','scene_driver_product_assertion'),
            ('locator.inputValue: Timeout 14000ms exceeded.',55,'driver','EXECUTOR_ERROR','scene_driver_setup_failed'),
            ('locator.inputValue: Timeout 14000ms exceeded.',55,'cases','EXECUTOR_ERROR','scene_driver_unclassified_failure'),
            ('AssertionError [ERR_ASSERTION]: '+private,9999,None,'EXECUTOR_ERROR','scene_driver_unclassified_failure'),
            ('TypeError: '+private,145,None,'EXECUTOR_ERROR','scene_driver_unclassified_failure')):
            with self.subTest(message=message,line=line,mutate=mutate):
                raw = deepcopy(original)
                if mutate == 'ui':
                    raw['assets']['manifest_sha256'] = '0'*64
                elif mutate == 'driver':
                    raw['inputs']['driver_sha256'][Path(main).name] = '0'*64
                elif mutate == 'no_browser':
                    raw.pop('browser')
                elif mutate == 'cases':
                    raw['cases'].reverse()
                raw['error'] = message+'\n    at file:///host/'+main+':'+str(line)+':1\n    at file:///private:59:1'
                with self.assertRaises(scene.ProbeIssue) as caught:
                    scene.checked_scene_result(raw,source,candidate,1,'a'*64)
                fact = caught.exception.scene_failure
                self.assertEqual((caught.exception.reason,caught.exception.code),(reason,code))
                self.assertEqual(scene.public_scene_failure(fact),fact)
                self.assertEqual(fact['driver_lines'],[line])
                if mutate != 'cases':
                    self.assertEqual((fact['last_case'],fact['completed_cases']),('moved',['direct']))
                self.assertNotIn(private,json.dumps(fact))
                for change in ({'extra':private},{'driver_lines':[10001]},{'driver_lines':[True]},
                               {'completed_cases':['moved','direct']},{'completed_cases':['direct','direct']},
                               {'category':'unreviewed'},{'driver_exit_code':True},{'report_sha256':'unregistered'}):
                    self.assertIsNone(scene.public_scene_failure({**fact,**change}))

    def test_real_producer_and_reviewer_keep_scene_product_environment_and_executor_failures_separate(self):
        import hashlib
        import sys
        from release_evidence import capture
        from test_release_artifacts import png
        level,case = 'webgl',simulation.catalog(self.root)['webgl']
        candidate = {k:'a'*64 for k in ('executable_sha256','ui_manifest_sha256','build_report_sha256',
                     'candidate_manifest_sha256','case_snapshot_sha256','freeze_sha256')}
        exe = self.work/'bin/ai-tutor.exe'
        exe.parent.mkdir()
        exe.write_bytes(b'synthetic fixture, never executed')
        self.addCleanup(os.chdir,Path.cwd())
        os.chdir(self.work)
        @contextlib.contextmanager
        def owned(args,fixture,audit,on_ready):
            audit['owned_port'] = 4181
            audit['cleanup'].update(server_started=True,shutdown_accepted=True,server_exit_code=0,descriptor_removed=True,port_released=True)
            on_ready(None,None,4181)
            yield 'http://127.0.0.1:4181', '', {}
        def witness(descriptor,process,exe,pin,port,audit):
            audit['observed'] = {'workstation_provenance':{'candidate_sha256':pin,'descriptor_pid_port_matched':True,
                                  'verified_connections':1,'peer_check':'established_server_socket_owner'}}
            return SimpleNamespace(request=lambda *a:SimpleNamespace(ok=lambda:{'capabilities':{}}))
        for label,expected,line,error in (
              ('product',1,145,'AssertionError [ERR_ASSERTION]: wrong outcome'),
              ('runtime',2,21,"browserType.launch: Executable doesn't exist"),
              ('setup',3,17,'Error: EEXIST: file already exists, cp'),
              ('foreign',3,145,'TargetClosedError: Target page, context or browser has been closed'),
              ('detour',1,109,'AssertionError [ERR_ASSERTION]: actual root took the low side of the post'),
              ('image_missing',3,109,'AssertionError [ERR_ASSERTION]: actual root took the low side of the post'),
              ('image_changed',3,109,'AssertionError [ERR_ASSERTION]: actual root took the low side of the post'),
              ('recheck',1,0,None)):
            with self.subTest(label=label):
                work = self.work/label
                work.mkdir()
                output, report = work/'probe',work/'probe-report.json'
                raw,_,_ = self.scene_driver_fixture()
                main = scene.DRIVERS[0]
                raw['assets'].update(git={'sha':self.sha,'dirty':False},manifest_sha256=candidate['ui_manifest_sha256'])
                raw['inputs']['driver_sha256'] = {Path(n).name:hash_file(self.root/n) for n in scene.DRIVERS}
                if label == 'recheck':
                    raw['cases'].pop()
                else:
                    raw.update(status='FAIL',browser='145.0',error=error+'\n    at file:///frozen/'+main+':'+str(line)+':2')
                    if line == 109:
                        raw['cases'] = raw['cases'][:3]
                        detour = raw['cases'][-1]
                        detour['root_frames'] = [detour['root_frames'][0],detour['root_frames'][-1]]
                        detour['status'] = 'FAIL'
                    else:
                        raw['cases'] = [{'mode':'direct','status':'FAIL'}]
                    if label in ('runtime','setup'):
                        raw.pop('browser')
                def launch(argv,root,env,timeout,log):
                    self.assertEqual(argv[1], str(self.root/main))
                    self.assertEqual(argv[2], 'http://127.0.0.1:4181')
                    self.assertEqual(Path(argv[3]), self.work/'ui')
                    self.assertEqual(Path(argv[4]).parts[-2:], ('frontend','dist'))
                    self.assertEqual(env['B_RENDERER_CHROMIUM_EXECUTABLE'], str(Path(sys.executable).resolve()))
                    self.assertEqual(env['B_SCENE_PRODUCT_CASES'], ','.join(scene.MODES))
                    with capture(log) as sink:
                        sink.write(b'controlled driver result\n')
                    directory = Path(env['B_RENDERER_EVIDENCE_DIR'])/'product-scene-2026-11-30T21-00-00.000Z-123'
                    directory.mkdir(parents=True)
                    if label in ('product','detour','image_missing','image_changed','recheck'):
                        name = 'terminal.png' if raw['status'] == 'PASS' else 'failure.png'
                        original = png((8,7,6,255))
                        raw.update(screenshot=name,screenshot_sha256={name:hashlib.sha256(original).hexdigest()})
                        if label != 'image_missing':
                            (directory/name).write_bytes(png((6,7,8,255)) if label == 'image_changed' else original)
                    (directory/'report.json').write_text(json.dumps(raw))
                    return (0 if label == 'recheck' else 1),{'confirmed':True,'forced':False},None
                args = SimpleNamespace(root=self.root,output=output,report=report,manifest=Path('candidate-manifest.json'),
                                       chromium=Path(sys.executable),expect_source=self.sha,layer=level)
                with patch.object(scene,'os',SimpleNamespace(name='nt',environ=os.environ,path=os.path)), patch.object(scene,'owned_server',owned), \
                     patch.object(scene,'verified_client',witness), patch.object(scene,'launch',launch), \
                     patch.object(simulation,'candidate_binding',return_value=candidate), patch.dict(os.environ,{'AI_TUTOR_ACCEPTANCE_RUN_ID':'b'*32}):
                    self.assertEqual(simulation.run(args)['exit_code'],expected)
                receipt,_ = read_json(report)
                def review(r,code=expected):
                    return simulation.recheck_receipt(case,work,r,code,source_root=self.root)
                original = next(p for p in receipt['evidence_files'] if p.endswith('/report.json'))
                shot = original.removesuffix('report.json')+'failure.png'
                if label.startswith('image_'):
                    self.assertEqual(review(receipt), {'simulation_layer_rechecked':'webgl'})
                    self.assertEqual(receipt['reason'],'EXECUTOR_ERROR')
                    self.assertEqual(receipt['observation']['detail'], 'scene_image_receipt_missing' if label == 'image_missing'
                                     else 'scene_image_digest_mismatch')
                    saved = read_json(work/original,receipt['evidence_files'][original])[0]
                    self.assertEqual(saved['status'],'FAIL')
                    self.assertEqual(scene.detour_failure_line(saved['cases'][-1]),109)
                    self.assertEqual(read_json(output/'public-summary.json')[0]['commands'][0]['exit_code'],1)
                    if label == 'image_changed':
                        self.assertEqual(receipt['evidence_files'][shot],hash_file(work/shot))
                        self.assertNotEqual(receipt['evidence_files'][shot],saved['screenshot_sha256']['failure.png'])
                    else:
                        self.assertNotIn(shot,receipt['evidence_files'])
                    continue
                fact = receipt['observation']['scene_failure']
                self.assertEqual(review(receipt)['scene_failure_rechecked'],fact)
                self.assertEqual(fact['category'],receipt['reason'])
                self.assertEqual(fact['report_sha256'],receipt['evidence_files'][original])
                if label == 'detour':
                    self.assertEqual((fact['driver_lines'],fact['completed_cases'],fact['last_case']),([109],['direct','moved'],'detour'))
                    self.assertEqual(receipt['evidence_files'][shot],raw['screenshot_sha256']['failure.png'])
                    copied, copied_source = self.work/'retained batch', self.work/'retained source'
                    shutil.copytree(work,copied)
                    shutil.copytree(self.root,copied_source)
                    original_dir = work.rename(self.work/'original path unavailable')
                    try:
                        copy_receipt = read_json(copied/report.name)[0]
                        def replay_copy():
                            return simulation.recheck_receipt(case,copied,copy_receipt,expected,source_root=copied_source)
                        self.assertEqual(replay_copy()['scene_failure_rechecked'],fact)
                        new_image = png((3,4,5,255))
                        self.assertEqual(len(new_image),(copied/shot).stat().st_size)
                        (copied/shot).write_bytes(new_image)
                        copy_receipt['evidence_files'][shot] = hash_file(copied/shot)
                        summary = copied/'probe/public-summary.json'
                        copied_summary = read_json(summary)[0]
                        copied_summary['evidence_sha256'][shot.removeprefix('probe/')] = hash_file(copied/shot)
                        summary.write_text(json.dumps(copied_summary))
                        copy_receipt['evidence_files']['probe/public-summary.json'] = hash_file(summary)
                        with self.assertRaisesRegex(ValueError,'image integrity'):
                            replay_copy()
                    finally:
                        original_dir.rename(work)
                    # Removing both registrations cannot hide a declared failure image, even when its bytes remain on disk.
                    s = output/'public-summary.json'
                    before = s.read_bytes()
                    sub, _ = read_json(s)
                    del sub['evidence_sha256'][shot.removeprefix('probe/')]
                    s.write_text(json.dumps(sub))
                    drop = deepcopy(receipt)
                    drop['evidence_files']['probe/public-summary.json'] = hash_file(s)
                    del drop['evidence_files'][shot]
                    with self.assertRaisesRegex(ValueError,'image'):
                        review(drop)
                    shot_bytes = (work/shot).read_bytes()
                    (work/shot).unlink()
                    with self.assertRaisesRegex(ValueError,'image'):
                        review(drop)
                    s.write_bytes(before)
                    (work/shot).write_bytes(shot_bytes)
                forged = deepcopy(receipt)
                forged['observation']['scene_failure']['driver_lines'] = [88]
                with self.assertRaises(ValueError):
                    review(forged)
                if label == 'product':
                    del forged['evidence_files'][original]
                    with self.assertRaises(ValueError):
                        review(forged)
                if label == 'setup':
                    # Re-sign all attachment digests after changing the raw stack; the old projection must still fail.
                    raw['error'] = 'Error: EEXIST\n    at file:///frozen/'+main+':18:2'
                    path = work/original
                    path.write_text(json.dumps(raw))
                    psource = output/'public-summary.json'
                    saved,_ = read_json(psource)
                    saved['evidence_sha256'][path.relative_to(output).as_posix()] = hash_file(path)
                    psource.write_text(json.dumps(saved))
                    forged = deepcopy(receipt)
                    forged['evidence_files'][original] = hash_file(path)
                    forged['evidence_files']['probe/public-summary.json'] = hash_file(psource)
                    with self.assertRaises(ValueError):
                        review(forged)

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

    def test_empty_simulation_pass_and_reference_labeled_as_native_are_rejected(self):
        cases = simulation.catalog(self.root)
        for level in ('headless','core','webgl','scripted_model','real_model','device'):
            with self.subTest(layer=level):
                case = cases[level]
                blank = {'case_id':case['case_id'],'test_type':'release_simulation_supplement',
                         'status':'PASS','cleanup':{'confirmed':True}}
                with self.assertRaises(ValueError):
                    simulation.recheck_receipt(case,self.work,blank,0,source_root=self.root)
                self.assertEqual(simulation.recheck_receipt(case,self.work,blank,2,source_root=self.root),{})
        core = cases['core']
        with self.assertRaises(ValueError):
            simulation.recheck_receipt({**core,'argv':[s if s != 'core' else 'headless' for s in core['argv']]},
                                       self.work,{'case_id':'sim.core'},0)

    def test_native_lifecycle_without_product_originals_cannot_prove_pass_or_failure(self):
        pin = 'a'*64
        for level in ('core','webgl'):
            for count in (0,1):
                for code in (0,1):
                    with self.subTest(level=level,connections=count,code=code):
                        native = dict(schema_version=1,kind='scene_native_lifecycle',layer=level,candidate_sha256=pin,
                                      descriptor_pid_port_matched=bool(count),peer_check='established_server_socket_owner',
                                      verified_connections=count,server_started=True,shutdown_accepted=True,exit_code=0,
                                      descriptor_removed=True,port_released=True,forced_stop=False)
                        command = dict(operation='scene-native-'+level,candidate_sha256=pin,exit_code=0,
                                       cleanup_confirmed=True,process_image_verified=bool(count))
                        summary = dict(candidate={'executable_sha256':pin},commands=[command],evidence_sha256={'scene-native.json':pin},
                                       exit_code=code,candidate_executed=bool(count),
                                       execution_scope='candidate_scene_layers' if count else 'selected_layers')
                        row = dict(layer=level,detail='scene_product_response_incomplete',reason='PRODUCT_ASSERTION' if code else None)
                        with self.assertRaises(ValueError):
                            simulation.recheck_native(self.root,self.work,{'scene-native.json':native}.__getitem__,summary,row,{})

    def test_layer_setup_and_internal_exceptions_are_executor_errors(self):
        pin = '1'*64
        args = SimpleNamespace(root=self.root,manifest=self.work/'candidate-manifest.json')
        exe = self.work/'bin/ai-tutor.exe'
        exe.parent.mkdir()
        exe.write_bytes(b'fixture only')
        for name, error in [('no_peer',None), ('startup',None), ('key',KeyError('fixture')),
                            ('type',TypeError('fixture')), ('index',IndexError('fixture'))]:
            with self.subTest(name=name):
                output = self.work/name
                output.mkdir()
                @contextlib.contextmanager
                def owned(args,fixture,audit,on_ready):
                    audit['cleanup'].update(server_started=True,shutdown_accepted=True,server_exit_code=0,
                                            descriptor_removed=True,port_released=True)
                    audit['owned_port'] = 4181
                    on_ready(None,None,4181)
                    if name == 'startup':
                        raise scene.ProbeIssue('PRODUCT_ASSERTION','synthetic_session_unavailable')
                    yield '', '', {}
                def witness(descriptor,process,exe,pin,port,audit):
                    audit['observed'] = {'workstation_provenance':dict(candidate_sha256=pin,descriptor_pid_port_matched=True,
                                         verified_connections=0 if name == 'no_peer' else 1,peer_check='established_server_socket_owner')}
                    return SimpleNamespace(request=lambda *a:SimpleNamespace(ok=lambda:{'capabilities':{}}))
                with patch.object(scene,'os',SimpleNamespace(name='nt')), patch.object(scene,'owned_server',owned), \
                     patch.object(scene,'verified_client',witness), patch.object(scene,'core_contract',side_effect=error), \
                     self.assertRaises(scene.ProbeIssue) as rejected:
                    scene.run_scene_layer('core',args,output,{}, {'candidate':{'executable_sha256':pin}}, {}, [])
                self.assertEqual(rejected.exception.reason,'EXECUTOR_ERROR')
                self.assertEqual(rejected.exception.code,'scene_core_peer_unconfirmed' if name == 'no_peer'
                                 else 'invalid_or_incomplete_observation')
                self.assertFalse((output/'core-http.json').exists())
                self.assertTrue((output/'scene-native.json').exists())

    def test_core_reaudit_reopens_real_contract_sequence_peer_and_shutdown_witness(self):
        level, case = 'core', simulation.catalog(self.root)['core']
        candidate = {k:'1'*64 for k in ('executable_sha256','ui_manifest_sha256','build_report_sha256',
                     'candidate_manifest_sha256','case_snapshot_sha256','freeze_sha256')}
        identity = {'namespace':'simulator','generation':2,'session_id':'fixture-session','learner_id':'fixture-learner'}
        class Peer:
            def request(self, method, path, data=None):
                base = {'steps_issued':1,'completed_prefix':[],'step':{'step_id':'one','kind':'approach_entity'}}
                if path == '/api/state':
                    return 200,{'session':{'activity_id':'fixture-activity'},'capabilities':{'companion_scene':{
                        'available':True,'contract_version':'companion_scene_task_v1','backend_id':'kinematic_v1',
                        'snapshot_version':'companion_scene_snapshot_room_v1','virtual_only':True,'actuator_execution':False}}}
                op = path.removeprefix('/api/companion/')
                if op == 'renderer/register':
                    return 200,{'renderer':{'renderer_instance_id':data['renderer_instance_id']},'identity':identity}
                if op == 'scene/bind':
                    return 200,{'scope':data['scope'],'backend':data['backend']}
                if op == 'scene/create':
                    return 200,{'status':'queued','task_id':data['task_id']}
                if op == 'scene/claim' and data['expected_identity'] != identity:
                    return 409,{'detail':'motion_identity_mismatch'}
                if op == 'scene/claim' and data['scope']['activity_id'] != 'fixture-activity':
                    return 409,{'detail':'scene_activity_mismatch'}
                if op == 'scene/finish':
                    return 409,{'detail':'scene_task_terminal'}
                if op == 'scene/cancel':
                    self.stopped = True
                if getattr(self,'stopped',False):
                    return 200,{**base,'step':None,'status':'cancelled','unconfirmed_step':{'step_id':'one'},'actuator_execution':False}
                return 200,base
        @contextlib.contextmanager
        def owned(args,fixture,audit,on_ready):
            audit['owned_port'] = 4181
            audit['cleanup'].update(server_started=True,shutdown_accepted=True,server_exit_code=0,descriptor_removed=True,port_released=True)
            on_ready(None,None,4181)
            yield '', '', identity
        def witness(descriptor,process,exe,pin,port,audit):
            audit['observed'] = {'workstation_provenance':{'candidate_sha256':pin,'descriptor_pid_port_matched':True,
                                 'verified_connections':1,'peer_check':'established_server_socket_owner'}}
            return SimpleNamespace(request=lambda *a:SimpleNamespace(ok=lambda:{'capabilities':{}}))
        output, report = self.work/'probe',self.work/'probe-report.json'
        exe = self.work/'bin/ai-tutor.exe'
        exe.parent.mkdir()
        exe.write_bytes(b'unit fixture, never executed')
        env = {'AI_TUTOR_ACCEPTANCE_RUN_ID':'a'*32}
        args = SimpleNamespace(root=self.root,output=output,report=report,manifest=self.work/'candidate-manifest.json',
                               expect_source=self.sha,layer=level)
        with patch.object(scene,'os',SimpleNamespace(name='nt')), patch.object(scene,'owned_server',owned), \
             patch.object(scene,'verified_client',witness), patch.object(scene,'HttpClient',return_value=Peer()), \
             patch.object(simulation,'candidate_binding',return_value=candidate), patch.dict(os.environ,env):
            self.assertEqual(simulation.run(args)['exit_code'],0)
        receipt, _ = read_json(report)
        summary, _ = read_json(output/'public-summary.json')
        native, _ = read_json(output/'scene-native.json')
        history, _ = read_json(output/'core-http.json')
        self.assertEqual(len(history['requests']),13)
        self.assertNotIn('fixture-session',json.dumps(native))
        def verify(value=receipt,code=0):
            return simulation.recheck_receipt(case,self.work,value,code,source_root=self.root)
        self.assertEqual(verify(),{'simulation_layer_rechecked':'core'})
        def resign(name, doc, outcome=0, detail=None):
            value, saved = deepcopy(receipt),deepcopy(summary)
            path = output/name
            path.write_text(json.dumps(doc))
            pin = hash_file(path)
            value['evidence_files']['probe/'+name] = saved['evidence_sha256'][name] = pin
            if outcome:
                row = saved['layers'][1]
                row.pop('observation')
                value['status'] = saved['status'] = row['status'] = 'FAIL'
                value['reason'] = row['reason'] = 'PRODUCT_ASSERTION'
                value['observation']['detail'] = row['detail'] = detail
                saved['exit_code'] = outcome
            s = output/'public-summary.json'
            s.write_text(json.dumps(saved))
            value['evidence_files']['probe/public-summary.json'] = hash_file(s)
            return value
        risk = deepcopy(history)
        risk['requests'][4]['reply']['detail'] = 'unexpected_product_response'
        with self.assertRaises(ValueError):
            verify(resign('core-http.json',risk,1,'scene_wrong_owner_not_rejected'),1)
        risk['requests'] = risk['requests'][:5]
        failed = resign('core-http.json',risk,1,'scene_wrong_owner_not_rejected')
        self.assertEqual(verify(failed,1),{'simulation_layer_rechecked':'core'})
        missing = deepcopy(history)
        missing['requests'] = missing['requests'][:2]
        del missing['requests'][1]['reply']['renderer']
        failed = resign('core-http.json',missing,1,'scene_product_response_incomplete')
        self.assertEqual(verify(failed,1),{'simulation_layer_rechecked':'core'})
        for envelope in ({'http':True}, {'operation':'scene/create'}, {'missing_reply':True}):
            with self.subTest(changed_original=envelope):
                bad = deepcopy(missing)
                if 'missing_reply' in envelope:
                    del bad['requests'][1]['reply']
                else:
                    bad['requests'][1].update(envelope)
                with self.assertRaises(ValueError):
                    verify(resign('core-http.json',bad,1,'scene_product_response_incomplete'),1)
        for fault in ('omit_http','request_changed','same_length_wrong_bytes','fake_peer','forced_shutdown'):
            with self.subTest(fault=fault):
                # Rebuild each receipt from the original pair; all hashes may be rewritten by a faulty producer.
                (output/'core-http.json').write_text(json.dumps(history,ensure_ascii=True,sort_keys=True,indent=2)+'\n')
                (output/'scene-native.json').write_text(json.dumps(native,ensure_ascii=True,sort_keys=True,indent=2)+'\n')
                if fault in ('omit_http','request_changed','same_length_wrong_bytes'):
                    damaged = deepcopy(history)
                    if fault == 'omit_http':
                        damaged['requests'].pop(4)
                    elif fault == 'request_changed':
                        damaged['requests'][4]['request_sha256'] = '0'*64
                    else:
                        damaged['requests'][9]['reply']['step']['step_id'] = 'two'
                    forged = resign('core-http.json',damaged)
                else:
                    damaged = dict(native)
                    if fault == 'fake_peer':
                        damaged['peer_check'] = 'process_was_running'
                    else:
                        damaged['forced_stop'] = True
                    forged = resign('scene-native.json',damaged)
                with self.assertRaises(ValueError):
                    verify(forged)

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
        code, recorded = invoke("run", *args, "--case", "sim.headless", "--output", run)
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
