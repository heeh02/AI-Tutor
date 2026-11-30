import hashlib
import json
from pathlib import Path
import tempfile
import sys
import unittest
from unittest.mock import patch
from types import SimpleNamespace

from release_artifacts import ArtifactError
import release_portable as portable
from release_assertions import checked_locations, code_locations, harness_result
from release_contract_checks import CASES


class PortableResults(unittest.TestCase):
    def test_failure_diagnostics_publish_only_declared_symbols_and_code_locations(self):
        root = Path(__file__).resolve().parents[2]
        source = 'rust/ai-tutor/tests/launcher_cli.rs'
        browser = 'frontend/tests/companion-product-wave.browser.mjs'
        raw = ('thread synthetic panicked at tests/launcher_cli.rs:238:5:\n'
               'private-child-text actual=canary token=private\n'
               f'    at {root.as_uri()}/{browser}:91:7\n'
               '    at /home/private-account/secret.py:14:1\n')
        locations = code_locations(raw, root, root/'rust/ai-tutor', {source, browser})
        self.assertEqual(locations, [{'file':source,'line':238,'column':5}, {'file':browser,'line':91,'column':7}])
        result = harness_result({'source':source, 'sha256':'a'*64, 'failure_locations':locations,
            'counts': {'passed':4, 'failed':2, 'ignored':0, 'filtered':0,
                       'failed_tests':['tests::declared_test', 'private-child-text actual=canary']}})
        self.assertEqual(result['failed_tests'], ['tests::declared_test'])
        self.assertEqual(result['unpublished_failure_names'], 1)
        self.assertNotIn('canary', json.dumps(result))
        self.assertNotIn('private-account', json.dumps(result))
        self.assertEqual(checked_locations(locations, {source,browser}), locations)
        for invalid in [locations*9, [{'file':source,'line':True,'column':1}],
                        [{'file':'private-child-text','line':1,'column':1}],
                        [{**locations[0], 'detail':'private-child-text'}]]:
            with self.assertRaises(ValueError):
                checked_locations(invalid, {source,browser})

    def test_public_diagnostic_preserves_code_location_without_exception_values(self):
        root = Path(__file__).resolve().parents[2]
        try:
            portable.require(False, 'private-child-text /home/private-account/secret token=canary')
        except ArtifactError as error:
            public = portable.diagnostic(error, root)
        self.assertEqual(public['type'], 'ArtifactError')
        self.assertEqual(public['frames'][-1]['file'], 'scripts/validation/release_portable.py')
        text = json.dumps(public)
        self.assertNotIn('canary', text)
        self.assertNotIn('private-child', text)
        self.assertNotIn(str(root), text)
        tree = portable.public_tree({'method':'windows_job', 'active_before_cleanup':2, 'samples':[
            {'pid':1,'name':'mspdbsrv.exe','state':'alive'}, {'pid':2,'name':'private-child-text','state':'alive'}]})
        self.assertEqual(tree['samples'][0]['name'], 'mspdbsrv.exe')
        self.assertNotIn('private-child', json.dumps(tree))

    def test_browser_missing_environment_and_runner_error_are_not_assertion_failures(self):
        with tempfile.TemporaryDirectory() as directory:
            for status, reason, code, expected in [('PASS', None, 0, 'PASS'),
                    ('FAIL', 'PRODUCT_ASSERTION', 1, 'FAIL'),
                    ('NOT_RUN', 'ENV_REQUIRED', 2, 'WAIT_ENV'),
                    ('NOT_RUN', 'EXECUTOR_ERROR', 3, 'ERROR')]:
                def call(argv, label):
                    observation = {}
                    if status in ('PASS', 'FAIL'):
                        observation['targets'] = [{'package':package, 'target':target, 'artifact_sha256':'a'*64,
                            'tests':{name: ('FAILED' if status == 'FAIL' and i == 0 else 'ok') for i,name in enumerate(names)}}
                            for (package,target),names in CASES[label].items()]
                    Path(argv[argv.index('--report')+1]).write_text(json.dumps({
                        'case_id': label, 'status': status, 'reason': reason, 'observation':observation}))
                    return code, ''
                session = SimpleNamespace(root=Path(directory), output=Path(directory), call=call)
                with patch.object(portable, 'browser_inputs', return_value={'ui_manifest_sha256': 'a'*64}):
                    result = portable.run_mode(session, 'browser', {}, Path(directory), 'chromium')
                self.assertEqual(result['status'], expected)
                self.assertEqual(result['cases'][0]['exit_code'], code)
                self.assertEqual(result['cases'][0]['probe_status'], status)

    def test_browser_rejects_an_old_ui_before_running_product_checks(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'build-manifest.json').write_text(json.dumps({'schema_version': 2, 'build_mode': 'release',
                'source_inputs': {'sha256': 'old', 'files': []}}))
            with patch.object(portable, 'validate_ui_build'), patch.object(portable, 'capture_snapshot', return_value={'sha256': 'current', 'files': []}):
                with self.assertRaises(ArtifactError):
                    portable.browser_inputs(root, root, sys.executable)

    def test_exact_exclusion_keeps_pass_fail_and_ignored_counts(self):
        text = 'running 3 tests\ntest a ... ok\ntest b ... ignored, field device\ntest c ... FAILED\ntest result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured; 1 filtered out; finished in 0s\n'
        row = portable.parse_libtest(text, 101, ['a', 'b', 'c', 'history'], ['history'])
        self.assertEqual(row['failed_tests'], ['c'])
        self.assertEqual(row['ignored_tests'], ['b'])
        self.assertEqual(row['filtered'], 1)

    def test_missing_duplicate_filtered_or_false_success_is_rejected(self):
        good = 'test a ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0s\n'
        for text, code, names, excluded in [
            (good, 1, ['a'], []),
            (good, 0, ['a', 'b'], []),
            ('test a ... ok\n'+good, 0, ['a'], []),
            (good.replace('0 filtered', '1 filtered'), 0, ['a'], []),
            (good+good, 0, ['a'], []),
        ]:
            with self.subTest(text=text), self.assertRaises(ArtifactError):
                portable.parse_libtest(text, code, names, excluded)

    def test_node_zero_or_cancelled_cannot_be_software_pass(self):
        text = '# tests 2\n# pass 1\n# fail 0\n# skipped 0\n# cancelled 1\n# todo 0\n'
        row = portable.external_counts('node', text, 1)
        self.assertEqual(row['unknown'], 1)
        with self.assertRaises(ArtifactError):
            portable.external_counts('node', text, 0)
        with self.assertRaises(ArtifactError):
            portable.external_counts('node', text.replace('2', '0'), 1)

    def test_python_failures_and_environment_skip_are_not_conflated(self):
        text = 'Ran 4 tests in 0.4s\n\nFAILED (failures=1, errors=1, skipped=1)'
        self.assertEqual(portable.external_counts('python', text, 1),
                         {'passed': 1, 'failed': 2, 'ignored': 1, 'unknown': 0, 'filtered': 0})
        self.assertEqual(portable.external_counts('python', 'Ran 4 tests in 1s\n\nOK (skipped=1)', 0)['passed'], 3)
        with self.assertRaises(ArtifactError):
            portable.external_counts('python', 'Ran 0 tests in 0s\n\nOK', 0)
        with self.assertRaises(ArtifactError):
            portable.external_counts('python', 'Ran 1 test in 0s\n\nOK (skipped=1)', 0)

    def test_multiple_real_commands_keep_complete_outputs_and_independent_ownership(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            session = portable.Session(root, root, 15)
            for number in (1, 2):
                code, text = session.call([sys.executable, '-c', 'import sys; sys.stdout.buffer.write(b"x"*1100000+b"\\n")'], 'command-'+str(number))
                self.assertEqual(code, 0)
                self.assertEqual(len(text), 1100001)
                self.assertEqual(session.commands[-1]['log_bytes'], 1100001)
            self.assertNotEqual(session.commands[0]['log'], session.commands[1]['log'])

    def test_partial_historical_restoration_runs_available_target(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'scripts/validation').mkdir(parents=True)
            (root/'available.json').write_bytes(b'restored')
            digest = hashlib.sha256(b'restored').hexdigest()
            spec = {'schema_version': 1, 'historical': {'owner': 'E',
                    'inputs': [{'path': 'available.json', 'sha256': digest}, {'path': 'missing.json', 'sha256': digest}],
                    'source_inputs': {'available.rs': ['available.json'], 'missing.rs': ['missing.json']},
                    'tests': [{'source': 'available.rs', 'test': 'restored'}, {'source': 'missing.rs', 'test': 'blocked'}]},
                    'native_face': {'owner': 'F', 'platform': 'windows', 'source': 'src/lib.rs', 'test': 'face', 'inputs': []}}
            (root/'scripts/validation/release_portable_prerequisites.json').write_text(json.dumps(spec))
            result = portable.prerequisites(root)
            self.assertEqual([r['test'] for r in result['exclusions'] if r['group'] == 'historical'], ['blocked'])

    def test_present_wrong_frozen_original_is_invalid_not_missing(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'scripts/validation').mkdir(parents=True)
            (root/'record.json').write_bytes(b'changed')
            pin = hashlib.sha256(b'original').hexdigest()
            spec = {'schema_version': 1, 'historical': {'owner': 'E', 'inputs': [{'path': 'record.json', 'sha256': pin}],
                    'tests': [{'source': 'historical.rs', 'test': 'tests::history'}]},
                    'native_face': {'owner': 'F', 'platform': 'windows', 'source': 'src/lib.rs', 'test': 'face', 'inputs': []}}
            (root/'scripts/validation/release_portable_prerequisites.json').write_text(json.dumps(spec))
            result = portable.prerequisites(root)
            self.assertEqual(result['invalid_inputs'][0]['path'], 'record.json')
            self.assertFalse(any(r['group'] == 'historical' for r in result['exclusions']))

    def test_fixed_baseline_exclusions_name_all_thirteen_original_failures(self):
        root = Path(__file__).resolve().parents[2]
        spec = json.loads((root/'scripts/validation/release_portable_prerequisites.json').read_text())
        self.assertEqual(len(spec['historical']['tests']), 13)
        self.assertEqual(len({(r['source'], r['test']) for r in spec['historical']['tests']}), 13)
        self.assertEqual(len(spec['historical']['inputs']), 7)
        for row in spec['historical']['tests']:
            # Some tests live in a separate #[path] module, so source inclusion
            # belongs to Cargo's actual --list check instead of a text heuristic.
            self.assertTrue((root/row['source']).is_file())


if __name__ == '__main__':
    unittest.main()
