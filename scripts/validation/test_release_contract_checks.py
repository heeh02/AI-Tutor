"""Guard candidate attribution when the named product tests change or get skipped."""
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from contextlib import redirect_stdout
from unittest.mock import patch
import release_contract_checks as checks
from release_contract_checks import execute_named_tests, libtest_rows
from release_artifacts import ArtifactError
import release_wave_diagnostics as wave


class NamedChecks(unittest.TestCase):
    def test_d12_failure_only_exposes_owned_traceback_lines_and_http_status_counts(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            script = 'scripts/workstreams/d12-browser-cases.py'
            client = root/script
            client.parent.mkdir(parents=True)
            client.write_text('\n' * 40)
            report = root/'de.question_voice.json'
            evidence = checks.d12_directory(report)
            evidence.mkdir()
            failure = evidence/'failure.json'
            private = {'case': 'question-voice', 'error_type': 'AssertionError',
                       'http_status_counts': {'200': 8, '409': 1, '503': True, '609': 1, 'secret': 4},
                       'error': 'private ticket and learner text', 'posts': [{'private': 'token'}]}
            failure.write_text(json.dumps(private))
            log = report.with_suffix('.log')
            log.write_text(f'  File "{client}", line 2, in compile\nTraceback (most recent call last):\n'
                           f'  File "{root}/private.py", line 3, in secret\n'
                           f'  File "{client.parent}/../workstreams/{client.name}", line 17, in private_user_text\n'
                           f'  File "{client}", line 24, in private_user_text\n'
                           f'  File "{client}", line 12345, in secret\n'
                           'AssertionError: private response with token\n')
            row = checks.d12_failure_diagnostic(root, 'de.question_voice', report)
            self.assertEqual(row, {'stage': 'browser_client', 'error_type': 'AssertionError',
                                   'frames': [{'file': script, 'line': 17}, {'file': script, 'line': 24}],
                                   'http_status_counts': {'200': 8, '409': 1}})
            failure.write_text(json.dumps({**private, 'error_type': 'private_response'}))
            self.assertIsNone(checks.d12_failure_diagnostic(root, 'de.question_voice', report)['error_type'])
            failure.write_text(json.dumps({**private, 'case': 'turn-recovery'}))
            self.assertIsNone(checks.d12_failure_diagnostic(root, 'de.question_voice', report)['http_status_counts'])
            failure.unlink()
            log.unlink()
            (evidence/'browser.json').write_text(json.dumps({'case':'question-voice', 'status':'PASS'}))
            self.assertEqual(checks.d12_failure_diagnostic(root, 'de.question_voice', report),
                             {'stage':'core_after_browser', 'error_type':None, 'frames':[], 'http_status_counts':None})


    def test_cargo_cannot_overwrite_an_earlier_matching_test_executable(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            package = root/'rust/ai-tutor'
            first, second = root/'harness-one', root/'harness-two'
            for f in (first,second):
                f.write_text('synthetic, never executed')
            artifact = {'reason':'compiler-artifact','profile':{'test':True},'manifest_path':str(package/'Cargo.toml'),
                        'target':{'src_path':str(package/'src/lib.rs')}}
            with patch.object(checks.subprocess,'Popen') as launch, patch.object(checks.shutil,'which',return_value='shell'), \
                 patch.object(checks,'compile_environment',return_value={}), patch.object(checks,'compile_evidence'), \
                 (root/'build.log').open('wb') as log:
                proc = launch.return_value.__enter__.return_value
                proc.wait.return_value = 0
                for targets, valid in (([first,first],True),([first,second],False),([],False)):
                    proc.stdout = [(json.dumps({**artifact,'executable':str(path)})+'\n').encode() for path in targets]
                    if valid:
                        self.assertEqual(checks.build(root,'cargo','ai-tutor','lib',log),first)
                    else:
                        with self.assertRaisesRegex(ArtifactError,'unique'):
                            checks.build(root,'cargo','ai-tutor','lib',log)

    def test_private_wave_trace_projection_keeps_permission_and_frame_evidence_without_text_or_ids(self):
        with tempfile.TemporaryDirectory() as tmp:
            report = Path(tmp)/'probe-report.json'
            evidence = wave.directory_for(report)/'product-complete-2026-12-01T02-00-00.001Z-123'
            evidence.mkdir(parents=True)
            path = evidence/'report.json'
            private = 'secret learner message at https://example.invalid/private'
            diag = {'version':'b_renderer_diagnostics_v1','frame_count':25,'last_gap_ms':21.5,'max_gap_ms':265.5,
                    'gpu_completed_draws':24,'long_draw_gaps':1,'private':private}
            trace = {'requests':[[wave.ROUTES['claim'],private],[wave.ROUTES['receipt'],private],['/private',private]],
                     'responses':[[wave.ROUTES['claim'],200,'authorized',None,private,private],
                                  [wave.ROUTES['receipt'],200,'started'],[wave.ROUTES['receipt'],200,'interrupted','frame_gap']],
                     'state':{'phase':'started','disabled':False,'local':[[2,'interrupted','frame_gap',120]],
                              'detail':private,'current':diag}}
            path.write_text(json.dumps({'trace':trace,'status':'FAIL','error':private}))
            failed = [checks.C1 + wave.SUITES['product_wave'][0]]
            projected, originals = wave.collect_wave_failure(report,failed)
            suite, = projected['suites']
            self.assertEqual((suite['stage'],suite['posts'],suite['authorized'],suite['receipts']),
                             ('renderer_frames',{'claim':1,'receipt':1},True,['started','interrupted']))
            self.assertEqual((suite['frame']['max_gap_ms'],suite['control_disabled'],suite['phase']), (265.5,False,'started'))
            self.assertEqual(originals,{path.relative_to(report.parent).as_posix():checks.hash_file(path)})
            self.assertNotIn(private,json.dumps(projected))
            self.assertEqual(wave.public_wave_failure(projected),projected)
            row = wave.public_wave_failure({'schema_version':1,'suites':[{**suite,'bogus':private,'phase':private,
                  'posts':{private:1},'frame':{'max_gap_ms':float('nan')},'http':{'claim:666':1}}]})['suites'][0]
            self.assertNotIn(private,json.dumps(row))
            self.assertIsNone(row['frame'])
            self.assertIsNone(wave.public_wave_failure({'schema_version':1,'suites':[suite,suite]}))
            # Duplicate private evidence is ambiguous; a missing diagnostic cannot erase the named product failure.
            (evidence.parent/'product-complete-2026-12-01T02-00-00.001Z-124').mkdir()
            missing, files = wave.collect_wave_failure(report,failed)
            self.assertEqual((missing['suites'][0]['stage'],files),('driver_missing',{}))

    def test_b_pass_and_named_host_failure_preserve_the_original_without_blame_on_the_renderer(self):
        with tempfile.TemporaryDirectory() as temporary:
            report = Path(temporary)/'probe-report.json'
            root = wave.directory_for(report)/'product-complete-2026-12-01T02-00-00.001Z-123'
            root.mkdir(parents=True)
            result = root/'report.json'
            result.write_text(json.dumps({'status':'PASS','readiness':{'max_gap_ms':470},'terminal_feedback':'private'}))
            failure, files = wave.collect_wave_failure(report,[checks.C1 + wave.SUITES['product_wave'][0]])
            self.assertEqual(failure['suites'][0]['stage'],'host_after_browser')
            self.assertIsNone(failure['suites'][0]['frame'])
            self.assertEqual(failure['suites'][0]['report_sha256'],files[result.relative_to(report.parent).as_posix()])
            self.assertNotIn('private',json.dumps(failure))

    def test_wave_failure_distinguishes_missing_reply_rejected_claim_and_irrelevant_warmup_gap(self):
        route = wave.ROUTES['claim']
        trace = {'requests':[[route]],'responses':[],'state':{'phase':'claiming','disabled':True,
                 'measured':{'max_gap_ms':513,'long_draw_gaps':1}}}
        def observation():
            return wave.project_suite('product_wave',{'trace':trace},'a'*64)
        trace['requests'].append([wave.ROUTES['plan']])
        self.assertEqual(observation()['stage'],'request')
        trace['responses'] = [[route,409,'rejected']]
        self.assertEqual((observation()['stage'],observation()['authorized']),('permission',False))
        trace['responses'] = [[route,200,'authorized']]
        self.assertEqual(observation()['stage'],'receipt')
        trace['requests'], trace['responses'] = [], []
        self.assertEqual(observation()['stage'],'control')
        c1 = wave.project_suite('c1_http',{'running':'left','trace':{'calls':[['claim',400,'private','rejected','private']],
                  'diagnostics':{'last_gap_ms':250.01}}},'b'*64)
        self.assertEqual((c1['stage'],c1['phase'],c1.get('posts'),c1['authorized']),('permission','left',None,False))

    def test_d12_positive_receipts_require_both_json_records_and_durable_recovery(self):
        root = Path(__file__).resolve().parents[2]
        examples = {
            'de.question_voice': {'question_voice_recovery': {'replayed':True,'answer_writes':1,'status_reads':1},
                                  'answers':1,'ordinary_turns':0,'teaching_streams':0,'discarded_old_recording':True},
            'de.turn_recovery': {'durable_receipt_readback':'PASS','status_reads':1,'real_forwarded_posts':1,
                                 'automatic_resubmissions':0,'after_reload':'accepted'},
            'de.forget': {'durable_readback':'PASS','confirmation_status_reads':1,'original_target_missing_before_reload':True,
                          'extra_previews_after_reload':0,'automatically_repeated_commits':0},
        }
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            for case, observed in examples.items():
                scenario = checks.D12[case]
                captures = 2 if scenario == 'question-voice' else 0
                native = {'case':scenario,'teaching_model_requests':int(scenario=='turn-recovery'),
                          'motion_model_requests':0, 'capture_opens':captures,'capture_stops':captures,
                          'asr_requests':captures,'asr_finals':captures}
                browser = {'case':scenario,'status':'PASS',**observed}
                (directory/'rust.json').write_text(json.dumps(native))
                p = directory/'browser.json'
                p.write_text(json.dumps(browser))
                with self.subTest(case=case):
                    self.assertTrue(checks.d12_evidence(root,case,directory)['passed'])
                    p.write_text(json.dumps({'case':scenario,'status':'PASS'}))
                    self.assertFalse(checks.d12_evidence(root,case,directory)['passed'])
                    p.write_text(json.dumps(browser))
                    (directory/'rust.json').write_text(json.dumps({**native,'asr_finals':captures+1}))
                    with self.assertRaises(ValueError):
                        checks.d12_evidence(root,case,directory)

    def test_browser_checks_pass_the_verified_source_and_manifest_to_the_driver(self):
        with tempfile.TemporaryDirectory() as directory:
            ui = Path(directory)
            source = {'sha': 'a'*40, 'dirty': False}
            manifest = ui/checks.BUILD_MANIFEST
            manifest.write_text(json.dumps({'schema_version': 1, 'git': source, 'files': {},
                                            'wasm_bindgen_version': '0.2.100'}), encoding='utf-8')
            pin = checks.hash_file(manifest)
            args = SimpleNamespace(ui=ui, chromium='fixture', ui_manifest_sha256=pin)
            env = checks.browser_environment(args, source, False)
            self.assertEqual(env['B_RENDERER_CANDIDATE'], source['sha'])
            self.assertEqual(env['B_RENDERER_UI_MANIFEST_SHA256'], pin)
            with self.assertRaisesRegex(ArtifactError, 'source checkout'):
                checks.browser_environment(args, {**source, 'sha': 'b'*40}, False)
            with patch.dict(os.environ, {'AI_TUTOR_ACCEPTANCE_UI_MANIFEST_SHA256':'0'*64}):
                with self.assertRaisesRegex(ArtifactError, 'central freeze'):
                    checks.browser_environment(args, source, True)
            args.ui_manifest_sha256 = None
            with patch.dict(os.environ, {'AI_TUTOR_ACCEPTANCE_UI_MANIFEST_SHA256':pin}):
                self.assertEqual(checks.browser_environment(args, source, True), env)
                manifest.write_text(manifest.read_text()+'\n', encoding='utf-8')
                with self.assertRaisesRegex(ArtifactError, 'SHA-256 mismatch'):
                    checks.browser_environment(args, source, True)

    def test_d12_producer_registers_originals_for_pass_and_postcondition_failure(self):
        root = Path(__file__).resolve().parents[2]
        with tempfile.TemporaryDirectory() as tmp:
            executable = Path(tmp)/'synthetic-executable'
            executable.write_bytes(b'unit-test fixture')
            for case, rust_ok, recovery_ok, expected in (
                    ('complete', True, True, 0), ('postcondition', True, False, 1), ('rust-failure', False, False, 1)):
                with self.subTest(case=case):
                    work = Path(tmp)/case
                    work.mkdir()
                    report = work/'probe-report.json'
                    originals = checks.d12_directory(report)
                    if rust_ok:
                        originals.mkdir()
                        (originals/'browser.json').write_text(json.dumps({
                            'case':'forget','status':'PASS','durable_readback':'PASS','confirmation_status_reads':1,
                            'original_target_missing_before_reload':recovery_ok,'extra_previews_after_reload':0,
                            'automatically_repeated_commits':0}))
                        (originals/'rust.json').write_text(json.dumps({
                            'case':'forget','teaching_model_requests':0,'motion_model_requests':0,'capture_opens':0,
                            'capture_stops':0,'asr_requests':0,'asr_finals':0}))
                    name = checks.D12_TEST
                    outcome = ({name:'ok'}, []) if rust_ok else ({name:'FAILED'}, [name])
                    args = SimpleNamespace(root=root, report=report, case='de.forget')
                    with patch.dict(os.environ, {}, clear=True), redirect_stdout(io.StringIO()), \
                         patch.object(checks, 'checkout_git', return_value={'sha':'a'*40,'dirty':False}), \
                         patch.object(checks.shutil, 'which', return_value='cargo'), \
                         patch.object(checks, 'browser_environment', return_value={'D12_OUTPUT':str(originals)}), \
                         patch.object(checks, 'build', return_value=executable), \
                         patch.object(checks, 'execute_named_tests', return_value=outcome), \
                         patch.object(checks, 'indexed_files', return_value={}):
                        self.assertEqual(checks.run(args), expected)
                    registered = json.loads(report.read_text())['evidence_files']
                    self.assertEqual(registered.pop('probe-report.log'), checks.hashlib.sha256(b'').hexdigest())
                    self.assertEqual(registered, {p.relative_to(work).as_posix():checks.hash_file(p)
                                                  for p in originals.glob('*.json')})

    def test_failure_locations_exclude_the_successful_compiler_warning_output(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            executable = root/'fixture-executable'
            executable.write_bytes(b'controlled test artifact; never executed')
            report = root/'report.json'
            warning = 'rust/ai-tutor/src/warning.rs'
            failing = 'frontend/tests/failure.mjs'
            def build(repo, cargo, package, target, log, records):
                log.write(('warning: '+str(root/warning)+':7:9\n').encode())
                return executable
            def execute(program, names, cwd, env, browser, log):
                log.write(('Error: fixture\n at '+(root/failing).as_uri()+':52:39\n').encode())
                return {names[0]: 'FAILED'}, [names[0]]
            args = SimpleNamespace(root=root, report=report, case='c.capability_evidence')
            with patch.dict(os.environ, {}, clear=True), redirect_stdout(io.StringIO()), \
                 patch.object(checks, 'checkout_git', return_value={'sha': 'a'*40, 'dirty': False}), \
                 patch.object(checks.shutil, 'which', return_value='cargo'), \
                 patch.object(checks, 'indexed_files', return_value={warning: '100644', failing: '100644'}), \
                 patch.object(checks, 'build', side_effect=build), patch.object(checks, 'execute_named_tests', side_effect=execute):
                self.assertEqual(checks.run(args), 1)
            result = json.loads(report.read_text())
            self.assertEqual(result['observation']['failure_locations'], [{'file': failing, 'line': 52, 'column': 39}])
            self.assertIn('warning:', report.with_suffix('.log').read_text())

    def test_browser_children_are_serial_and_their_stdout_keeps_named_receipts(self):
        observed = []
        def noisy_child(argv, **kwargs):
            name = argv[-1]
            self.assertNotIn("--test-threads=1", argv)
            self.assertIn("--show-output", argv)
            self.assertEqual(set(argv) & {"web_a", "web_b"}, {name})
            observed.append(name)
            return subprocess.CompletedProcess(argv, 0, f"child stdout\ntest {name} ... ok\n".encode())
        log = io.BytesIO()
        with patch("release_contract_checks.subprocess.run", side_effect=noisy_child):
            rows, failures = execute_named_tests("libtest", ["web_a", "web_b"], ".", {}, True, log)
        self.assertEqual((observed, rows, failures), (["web_a", "web_b"], {"web_a":"ok", "web_b":"ok"}, []))
        self.assertEqual(log.getvalue().count(b"child stdout"), 2)

    def test_checks_exact_named_rows_including_real_failures(self):
        rows, failed = libtest_rows(["current", "stale"], "test current ... ok\ntest stale ... FAILED\n", 101)
        self.assertEqual(rows, {"current": "ok", "stale": "FAILED"})
        self.assertEqual(failed, ["stale"])

    def test_zero_ignored_duplicate_and_wrong_exit_never_supply_a_pass(self):
        for output, code in [("running 0 tests\n", 0), ("test expected ... ignored, needs hardware\n", 0),
                             ("test expected ... ok\ntest expected ... ok\n", 0), ("test other ... ok\n", 0),
                             ("test expected ... FAILED\n", 0), ("test expected ... ok\n", 101)]:
            with self.subTest(output=output), self.assertRaises(ArtifactError):
                libtest_rows(["expected"], output, code)


if __name__ == "__main__":
    unittest.main()
