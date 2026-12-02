import ctypes
import hashlib
import os
import json
from pathlib import Path
import subprocess
import tempfile
import sys
import unittest
from unittest.mock import Mock, patch
from types import SimpleNamespace

from release_artifacts import ArtifactError
import release_portable as portable
from release_assertions import checked_locations, code_locations, harness_result
from release_contract_checks import CASES, D12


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
                def scenario(root, case, directory):
                    return {'scenario': D12[case], 'passed': True}

                def call(argv, label):
                    self.assertEqual(argv[argv.index('--ui-manifest-sha256')+1], 'a'*64)
                    observation = {}
                    if status in ('PASS', 'FAIL'):
                        observation['targets'] = [{'package':package, 'target':target, 'artifact_sha256':'a'*64,
                            'tests':{name: ('FAILED' if status == 'FAIL' and i == 0 else 'ok') for i,name in enumerate(names)}}
                            for (package,target),names in CASES[label].items()]
                    if label == 'ab.m1.wave_stay' and status == 'FAIL':
                        report = Path(argv[argv.index('--report')+1])
                        failed = [n for target in observation['targets'] for n,v in target['tests'].items() if v == 'FAILED']
                        observation['wave_failure'], _ = portable.collect_wave_failure(report,failed)
                    if label in D12 and status == 'PASS':
                        observation['browser_scenario'] = scenario(None, label, None)
                    Path(argv[argv.index('--report')+1]).write_text(json.dumps({
                        'case_id': label, 'status': status, 'reason': reason, 'observation':observation}))
                    return code, ''
                session = SimpleNamespace(root=Path(directory), output=Path(directory), call=call)
                with patch.object(portable, 'browser_inputs', return_value={'ui_manifest_sha256': 'a'*64}), \
                        patch('release_contract_checks.d12_evidence', side_effect=scenario):
                    result = portable.run_mode(session, 'browser', {}, Path(directory), 'chromium')
                self.assertEqual(result['status'], expected)
                self.assertEqual([row['case_id'] for row in result['cases']],
                                 ['ab.m1.wave_stay', 'ab.scene_activity', 'de.m1.story',
                                  'de.question_voice', 'de.turn_recovery', 'de.forget'])
                self.assertEqual(result['cases'][0]['exit_code'], code)
                self.assertEqual(result['cases'][0]['probe_status'], status)
                if status == 'FAIL':
                    self.assertEqual(result['cases'][0]['browser_failure']['suites'][0]['stage'],'driver_missing')
                else:
                    self.assertIsNone(result['cases'][0]['browser_failure'])
                voice = next(row for row in result['cases'] if row['case_id'] == 'de.question_voice')
                if status == 'FAIL':
                    self.assertEqual(voice['browser_failure']['stage'], 'not_recorded')
                else:
                    self.assertIsNone(voice['browser_failure'])

    def test_browser_groups_reject_a_replaced_native_test_executable(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            def call(argv, case):
                pin = ('a' if case == 'ab.m1.wave_stay' else 'b')*64
                observation = {'targets': [
                    {'package': package, 'target': target, 'artifact_sha256': pin, 'tests': dict.fromkeys(names, 'ok')}
                    for (package,target),names in CASES[case].items()]}
                Path(argv[argv.index('--report')+1]).write_text(json.dumps({
                    'case_id':case, 'status':'PASS', 'reason':None, 'observation':observation}))
                return 0, ''
            session = SimpleNamespace(root=root, output=root, call=call)
            with patch.object(portable, 'browser_inputs', return_value={'ui_manifest_sha256':'a'*64}):
                with self.assertRaisesRegex(ArtifactError, 'different native test executables'):
                    portable.run_mode(session,'browser',{},root,'chromium')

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

    def test_windows_asr_manifest_is_exactly_one_target_and_never_excuses_a_wrong_pin(self):
        repo = Path(__file__).resolve().parents[2]
        registry = 'scripts/validation/release_portable_prerequisites.json'
        spec = json.loads((repo/registry).read_bytes())
        row = spec['windows_asr_manifest']
        method = json.loads((repo/'scripts/validation/paraformer_owned_method_v1.json').read_bytes())
        asset = method['model']['asset_manifest']
        self.assertEqual(row['inputs'], [{'path': asset['path'], 'sha256': asset['sha256']}])
        self.assertEqual(row['owner'], 'C')
        self.assertEqual(row['source'], 'rust/ai-tutor/src/lib.rs')
        self.assertEqual(row['test'], 'audio::streaming_asr::ascend_asr_diagnostic::tests::'
                                     'paraformer_method_retains_population_scoring_and_fixed_asset_identity')
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root/registry).parent.mkdir(parents=True)
            body = b'synthetic fixture manifest'
            row['inputs'][0]['sha256'] = hashlib.sha256(body).hexdigest()
            (root/registry).write_text(json.dumps(spec), encoding='utf-8')
            target = root/asset['path']
            expected = lambda data: [r for r in data['exclusions'] if r['group'] == 'windows_asr_manifest']
            self.assertEqual(expected(portable.prerequisites(root, 'linux')), [])
            excluded, = expected(portable.prerequisites(root, 'win32'))
            self.assertEqual((excluded['source'], excluded['test'], excluded['status'], excluded['owner']),
                             (row['source'], row['test'], 'WAIT_ENV', 'C'))
            target.parent.mkdir(parents=True)
            target.write_bytes(b'wrong')
            wrong = portable.prerequisites(root, 'win32')
            self.assertEqual(expected(wrong), [])
            self.assertEqual([r['path'] for r in wrong['invalid_inputs']], [asset['path']])
            target.write_bytes(body)
            restored = portable.prerequisites(root, 'win32')
            self.assertEqual(expected(restored), [])
            self.assertFalse(restored['invalid_inputs'])

    def test_hash_pinned_checkout_files_keep_their_git_blob_bytes_on_windows(self):
        root = Path(__file__).resolve().parents[2]
        directory = 'rust/ai-tutor/tests/fixtures/diagnostic_postfreeze_v2'
        manifest = json.loads((root/directory/'manifest.json').read_bytes())
        paths = [directory+'/manifest.json', *(directory+'/'+name for name in manifest['files']),
                 'rust/ai-tutor/tests/fixtures/e5_education_recall_v2.json',
                 'rust/ai-tutor/tests/fixtures/lexical_shadow_method_v1.json',
                 'rust/ai-tutor/tests/fixtures/voice_endpoint_v1/method.json']
        paths += ['scripts/omni-service/vendor/'+name for name in (
            '__init__.py', 'modeling_qwen2_5_omni_low_VRAM_mode.py', 'source.json', 'QWEN_LICENSE')]
        for name in paths:
            with self.subTest(name=name):
                command = ['git', '-C', str(root), '-c', 'core.autocrlf=true']
                attr = subprocess.check_output(command+['check-attr', 'eol', '--', name], text=True)
                self.assertEqual(attr.strip(), name+': eol: lf')
                expected = subprocess.check_output(command+['cat-file', 'blob', 'HEAD:'+name])
                actual = subprocess.check_output(command+['cat-file', '--filters', '--path='+name, 'HEAD:'+name])
                self.assertEqual(hashlib.sha256(actual).digest(), hashlib.sha256(expected).digest())

    def test_omni_metadata_checkout_matches_the_runtime_and_upstream_pins_on_both_platforms(self):
        root = Path(__file__).resolve().parents[2]
        folder = root/'models/qwen-omni'
        manifest = {r['path']: r for r in json.loads((folder/'download-manifest.json').read_bytes())['files']}
        upstream = {r['Path']: r for r in json.loads((folder/'file-list.json').read_bytes())['Data']['Files']}
        files = ('LICENSE', 'README.md', 'added_tokens.json', 'chat_template.jinja', 'config.json',
                 'generation_config.json', 'merges.txt', 'model.safetensors.index.json', 'preprocessor_config.json',
                 'quant_log.csv', 'quantize_config.json', 'special_tokens_map.json', 'tokenizer_config.json')
        for name in files:
            path = 'models/qwen-omni/'+name
            expected = (manifest[name]['bytes'], manifest[name]['sha256'])
            self.assertEqual(expected, (upstream[name]['Size'], upstream[name]['Sha256']))
            for autocrlf in ('true', 'false'):
                with self.subTest(path=path, autocrlf=autocrlf):
                    raw = subprocess.check_output(['git', '-C', str(root), '-c', 'core.autocrlf='+autocrlf,
                            'cat-file', '--filters', '--path='+path, 'HEAD:'+path])
                    self.assertEqual((len(raw), hashlib.sha256(raw).hexdigest()), expected)

    def io_fixture_setup(self, directory, original_layout=False):
        root = Path(directory)
        session = SimpleNamespace(root=root, output=root/'evidence', commands=[
            {'compiler_lifecycle': {'receipt_sha256': 'f'*64}}])
        session.output.mkdir()
        crate = root/'rust/ai-tutor'
        (crate/'src/bin').mkdir(parents=True)
        (crate/'Cargo.toml').write_text('[package]\nname="ai-tutor"\n', encoding='utf-8')
        (crate/'src/bin/io-fixture.rs').write_text('fn main() {}', encoding='utf-8')
        harness = root/'target/debug'/('deps' if original_layout else 'build/package/fingerprint/out')/'libtest.exe'
        fixture = root/'target/debug/io-fixture.exe'
        harness.parent.mkdir(parents=True)
        fixture.write_bytes(b'ordinary fixture artifact')
        harness.write_bytes(b'original libtest harness')
        event = {'reason': 'compiler-artifact', 'manifest_path': str(root/'rust/ai-tutor/Cargo.toml'),
                 'profile': {'test': False}, 'target': {'name': 'io-fixture', 'kind': ['bin'],
                 'src_path': str(root/'rust/ai-tutor/src/bin/io-fixture.rs')}, 'executable': str(fixture)}
        session.call = Mock(return_value=(0, json.dumps(event)))
        programs = {str(harness): {'source': 'rust/ai-tutor/src/lib.rs', 'sha256': portable.hash_file(harness)}}
        return session, harness, fixture, programs, event

    def test_only_real_non_test_fixture_and_exact_harness_run_in_the_expected_layout(self):
        for original in (False, True):
            with self.subTest(original=original), tempfile.TemporaryDirectory() as directory:
                session, harness, fixture, programs, _ = self.io_fixture_setup(directory, original)
                with portable.windows_io_fixture(session, ['cargo'], harness, programs[str(harness)]) as receipt:
                    info = programs[str(harness)]
                    executed = Path(info['execution_executable'])
                    self.assertEqual(info['cargo_executable'], str(harness))
                    self.assertEqual(executed == harness, original)
                    self.assertEqual(portable.hash_file(executed), portable.hash_file(harness))
                    self.assertEqual(portable.hash_file(executed.parent.parent/'io-fixture.exe'), portable.hash_file(fixture))
                self.assertTrue(receipt['verified_after_execution'])
                self.assertEqual(receipt['execution_layout'], 'cargo' if original else 'private_copy')
                self.assertEqual(receipt['private_copy_removed'], None if original else True)
                self.assertEqual(receipt['compile_receipt_sha256'], 'f'*64)
                self.assertNotIn(str(session.root), json.dumps(receipt))
                self.assertEqual(list(session.output.iterdir()), [])
                session.call.assert_called_once_with(['cargo', 'build', '--locked', '--offline', '-p',
                    'ai-tutor', '--bin', 'io-fixture', '--message-format=json-render-diagnostics'],
                    'backend-io-fixture-build', compile_kind='build')

    def test_unknown_fixture_wrong_hash_or_interrupted_harness_cannot_leave_a_private_copy(self):
        with tempfile.TemporaryDirectory() as directory:
            session, harness, _, programs, event = self.io_fixture_setup(directory)
            (session.root/'another').mkdir()
            (session.root/'another/Cargo.toml').write_text('[package]', encoding='utf-8')
            (session.root/'foreign.rs').write_text('fn main() {}', encoding='utf-8')
            for change in ({'profile': {'test': True}},
                           {'manifest_path': str(session.root/'another/Cargo.toml')},
                           {'target': {**event['target'], 'src_path': str(session.root/'foreign.rs')}}):
                with self.subTest(change=change):
                    session.call.return_value = (0, json.dumps({**event, **change}))
                    with self.assertRaisesRegex(ArtifactError, 'one ordinary'):
                        with portable.windows_io_fixture(session, ['cargo'], harness, programs[str(harness)]):
                            self.fail('Unexpected executable was admitted')
            session.call.return_value = (0, json.dumps(event))
            with self.assertRaisesRegex(RuntimeError, 'fixture failure'):
                with portable.windows_io_fixture(session, ['cargo'], harness, programs[str(harness)]):
                    raise RuntimeError('fixture failure')
            self.assertEqual(list(session.output.iterdir()), [])
            with self.assertRaises(ArtifactError):
                with portable.windows_io_fixture(session, ['cargo'], harness, programs[str(harness)]):
                    run_harness = Path(programs[str(harness)]['execution_executable'])
                    (run_harness.parent.parent/'io-fixture.exe').write_bytes(b'changed')
            self.assertEqual(list(session.output.iterdir()), [])

    def test_windows_backend_lists_original_and_retains_a_failing_kimi_case_after_staging(self):
        with tempfile.TemporaryDirectory() as directory:
            self.assert_staged_kimi_failure(Path(directory))

    @unittest.skipUnless(os.name == 'nt', 'requires the Windows GetShortPathNameW API')
    def test_windows_short_root_matches_long_cargo_paths_and_cannot_write_into_source(self):
        with tempfile.TemporaryDirectory() as directory:
            long_root = Path(directory).resolve()/'Portable source directory with a long name'
            long_root.mkdir()
            short_name = ctypes.WinDLL('kernel32', use_last_error=True).GetShortPathNameW
            short_name.argtypes = [ctypes.c_wchar_p, ctypes.c_wchar_p, ctypes.c_uint32]
            short_name.restype = ctypes.c_uint32
            size = short_name(str(long_root), None, 0)
            if not size:
                raise ctypes.WinError(ctypes.get_last_error())
            buffer = ctypes.create_unicode_buffer(size)
            written = short_name(str(long_root), buffer, size)
            if not written:
                raise ctypes.WinError(ctypes.get_last_error())
            self.assertLess(written, size)
            alias = Path(buffer.value)
            if alias == long_root:
                self.skipTest('the Windows temporary volume supplies no distinct 8.3 name for this directory')
            self.assertTrue(alias.samefile(long_root))
            self.assert_staged_kimi_failure(alias)

            manifest = long_root/'rust/tutor-ui/Cargo.toml'
            manifest.parent.mkdir(parents=True)
            manifest.write_text('[package]', encoding='utf-8')
            wasm = long_root/'target/tutor-ui.wasm'
            wasm.write_bytes(b'\x00asm\x01\x00\x00\x00')
            info = {'reason': 'compiler-artifact', 'manifest_path': str(manifest), 'filenames': [str(wasm)]}
            session = SimpleNamespace(root=alias, call=Mock(return_value=(0, json.dumps(info))))
            with patch.object(portable, 'cargo_base', return_value=['cargo']):
                result = portable.run_mode(session, 'wasm', {}, None, None)
            self.assertEqual(result['artifact_sha256'], portable.hash_file(wasm))

            output = alias/'would-change-source'
            with self.assertRaisesRegex(ArtifactError, 'must not alter source inputs'):
                portable.run(SimpleNamespace(root=long_root, output=output))
            self.assertFalse(output.exists())

    def test_ambiguous_cargo_test_mapping_cannot_run_or_count_duplicate_harnesses(self):
        with tempfile.TemporaryDirectory() as directory:
            session, harness, _, _, event = self.io_fixture_setup(directory)
            source = session.root/'rust/ai-tutor/src/lib.rs'
            source.parent.mkdir(parents=True,exist_ok=True)
            source.write_text('// First source')
            other_source = source.with_name('other.rs')
            other_source.write_text('// Second source')
            other_harness = harness.with_name('second-test')
            other_harness.write_bytes(harness.read_bytes())
            self.assertFalse(other_harness.samefile(harness))
            def artifact(src, exe):
                return json.dumps({**event,'profile':{'test':True},'target':{'src_path':str(src)},'executable':str(exe)})
            a = artifact(source,harness)
            for b in (artifact(source,other_harness), artifact(other_source,harness)):
                session.call.return_value = (0,a+'\n'+b)
                with patch.object(portable,'cargo_base',return_value=['cargo']), self.assertRaisesRegex(ArtifactError,'multiple source'):
                    portable.run_rust(session,'backend',{'exclusions':[]})

    def test_cargo_source_outside_root_and_reparse_parent_are_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            parent = Path(directory).resolve()
            root = parent/'source'
            root.mkdir()
            session, harness, _, _, event = self.io_fixture_setup(root)
            outside = parent/'outside.rs'
            outside.write_text('fn main() {}', encoding='utf-8')
            real = root/'real'
            real.mkdir()
            (real/'inside.rs').write_text('fn main() {}', encoding='utf-8')
            alias = root/'linked-directory'
            if os.name == 'nt':
                env = {**os.environ, 'AI_TUTOR_TEST_JUNCTION': str(alias), 'AI_TUTOR_TEST_DIRECTORY': str(real)}
                subprocess.run('cmd.exe /d /v:off /c mklink /j "%AI_TUTOR_TEST_JUNCTION%" "%AI_TUTOR_TEST_DIRECTORY%"',
                               env=env, check=True, capture_output=True)
            else:
                alias.symlink_to(real, target_is_directory=True)
            for path, error in ((outside, 'outside the checked source root'),
                                (alias/'inside.rs', 'symlink or reparse point')):
                with self.subTest(path=path), patch.object(portable, 'cargo_base', return_value=['cargo']):
                    row = {**event, 'target': {'src_path': str(path)}, 'profile': {'test': True},
                           'executable': str(harness)}
                    session.call.return_value = (0, json.dumps(row))
                    with self.assertRaisesRegex(ArtifactError, error):
                        portable.run_rust(session, 'backend', {'exclusions': []})
            output = alias/'forbidden'
            with self.assertRaisesRegex(ArtifactError, 'symlink or reparse point'):
                portable.run(SimpleNamespace(root=root, output=output))
            self.assertFalse(output.exists())

    def assert_staged_kimi_failure(self, directory):
        session, harness, _, _, event = self.io_fixture_setup(directory)
        root = session.root
        source = root/'rust/ai-tutor/src/lib.rs'
        source.parent.mkdir(parents=True, exist_ok=True)
        source.write_text('// test harness source', encoding='utf-8')
        floating = 'server::companion_motion::tests::http_tests::measured_virtual_elbow_survives_authenticated_http_json_exactly'
        names = sorted(portable.KIMI_IO_TESTS | {floating})
        failed = names[0]
        listing = ''.join(f'{name}: test\n' for name in names)
        results = ''.join(f"test {name} ... {'FAILED' if name == failed else 'ok'}\n" for name in names)
        results += 'test result: FAILED. 4 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n'

        # Cargo may spell the manifest and source using resolved long names while
        # the caller supplied an NTFS short alias for the same checkout.
        event['manifest_path'] = str(Path(event['manifest_path']).resolve(strict=True))
        event['target']['src_path'] = str(Path(event['target']['src_path']).resolve(strict=True))

        def run(argv, label, cwd=None, compile_kind=None):
            if label == 'backend-build':
                self.assertEqual(compile_kind, 'test_no_run')
                row = {**event, 'target': {'src_path': str(source.resolve(strict=True))}, 'executable': str(harness),
                       'profile': {'test': True}}
                return 0, json.dumps(row)
            if label == 'backend-io-fixture-build':
                self.assertEqual(compile_kind, 'build')
                return 0, json.dumps(event)
            self.assertEqual(cwd, (root/'rust/ai-tutor').resolve(strict=True))
            if label.endswith('-list'):
                listed = Path(argv[0])
                self.assertEqual(listed, harness.resolve(strict=True))
                self.assertTrue(listed.samefile(harness))
                self.assertEqual(argv[1:], ['--list', '--format', 'terse'])
                return 0, listing
            self.assertEqual(label, 'backend-000-tests')
            self.assertEqual(argv[1:], ['--format', 'pretty', '--test-threads=2'])
            executed = Path(argv[0])
            self.assertFalse(executed.samefile(harness))
            self.assertEqual(portable.hash_file(executed), portable.hash_file(harness))
            self.assertTrue((executed.parent.parent/'io-fixture.exe').is_file())
            log = session.output/'commands'/label/'machine.log'
            log.parent.mkdir(parents=True)
            log.write_text(results, encoding='utf-8')
            return 101, results

        session.call = Mock(side_effect=run)
        with patch.object(portable, 'cargo_base', return_value=['cargo']), patch.object(sys, 'platform', 'win32'):
            result = portable.run_rust(session, 'backend', {'exclusions': []})
        self.assertEqual(result['status'], 'FAIL')
        self.assertEqual(result['counts'], {'passed': 4, 'failed': 1, 'ignored': 0, 'filtered': 0})
        self.assertEqual(result['groups'][0]['counts']['failed_tests'], [failed])
        self.assertTrue(result['windows_io_fixture']['private_copy_removed'])
        self.assertFalse(Path(result['groups'][0]['execution_executable']).exists())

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
