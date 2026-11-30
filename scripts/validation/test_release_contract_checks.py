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
