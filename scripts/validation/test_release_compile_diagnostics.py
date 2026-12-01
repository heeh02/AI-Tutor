"""Compile failures may expose fixed evidence labels and registered positions only."""
import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from release_assertions import COMPILER_LOG_LIMIT, compiler_failure
from release_acceptance import RunnerError, cargo_argv_digest
from release_compiler import compile_evidence


class CompilerDiagnosticTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.cwd = self.root/'rust'
        self.known = {'rust/src/lib.rs', 'rust/native/教学 模块.cpp', 'CMakeLists.txt'}

    def project(self, value):
        return compiler_failure(value,self.root,self.cwd,self.known)

    def test_cargo_json_primary_span_and_rust_header_keep_only_codes_and_registered_paths(self):
        secret = 'CANARY_Azure-Token_and_a_private_child_sentence'
        spans = [dict(file_name='src/lib.rs',line_start=9,column_start=5,is_primary=True,text=[{'text':secret}]),
                 dict(file_name=str(self.root.parent/(secret+'.rs')),line_start=17,column_start=2,is_primary=True),
                 dict(file_name='../../'+secret+'.rs',line_start=17,column_start=2,is_primary=True),
                 dict(file_name='src/lib.rs',line_start=18,column_start=7,is_primary=False)]
        message = dict(level='error',code={'code':'E0425','explanation':secret},message='cannot find '+secret,spans=spans,rendered=secret)
        diagnostic = json.dumps({'reason':'compiler-message','package_id':secret,'message':message})
        raw = '\n'.join([diagnostic, 'error[E0308]: received '+secret+' from error LNK1000: detail',
                         ' --> src/lib.rs:21:2','error: '+secret,'warning: error C1234 in compiler input',
                         '21 | let payload="fatal error LNK9999: '+secret+'";'])
        data = self.project(raw)
        self.assertEqual([r['code'] for r in data['diagnostics']],['E0425','E0308',None])
        self.assertEqual(data['diagnostics'][0]['locations'],[{'file':'rust/src/lib.rs','line':9,'column':5}])
        self.assertEqual(data['diagnostics'][1]['locations'],[{'file':'rust/src/lib.rs','line':21,'column':2}])
        self.assertEqual(data['unclassified_lines'],1)
        for item in (secret,self.root.as_posix(),'explanation','payload'):
            self.assertNotIn(item,json.dumps(data,ensure_ascii=False))

    def test_native_tools_and_unicode_paths_produce_only_approved_facts(self):
        sensitive = 'CANARY_私有_1234'
        raw = (f'1> native/教学 模块.cpp(12,7): fatal error C1083: No such file or directory: {sensitive}\n'
               f'LINK : fatal error LNK1104: cannot open file {sensitive}\n'
               f'C:\\{sensitive}\\temp.targets(32,7): error MSB6006: {sensitive}\n'
               f'TRACKER : error FTK1011: The filename or extension is too long. {sensitive}\n'
               f'TRACKER : error TRK0002: Access is denied. {sensitive}\n'
               f'CMake Error at CMakeLists.txt:23 (message): {sensitive}\n'
               f'native/教学 模块.cpp:8:4: error: out of memory {sensitive}\n'
               f'error: process did not exit successfully (signal: 9, SIGKILL): {sensitive}').encode()+b'\xff\n'
        result = self.project(raw)
        rows = result['diagnostics']
        self.assertEqual([r['code'] for r in rows],['C1083','LNK1104','MSB6006','FTK1011','TRK0002',None,None,None])
        self.assertEqual(rows[0]['locations'],[{'file':'rust/native/教学 模块.cpp','line':12,'column':7}])
        self.assertEqual(rows[2]['locations'],[])
        self.assertEqual(rows[5]['locations'],[{'file':'CMakeLists.txt','line':23,'column':None}])
        self.assertEqual(rows[6]['locations'],[{'file':'rust/native/教学 模块.cpp','line':8,'column':4}])
        self.assertEqual([r['classes'] for r in rows],[['missing_file'],['file_open_failed','linker_error'],[],['path_too_long'],
                          ['permission_denied'],['cmake_error'],['out_of_memory'],['signal_kill']])
        self.assertNotIn(sensitive,json.dumps(result,ensure_ascii=False))

    def test_bounded_input_and_rows_report_what_was_omitted(self):
        last = b'\nerror[E0133]: PRIVATE_CANARY\n'
        raw = b'x'*(COMPILER_LOG_LIMIT-len(last))+last
        result = self.project(raw)
        self.assertEqual((result['oversized_lines'],result['diagnostics'][0]['code'],result['diagnostics'][0]['log_line']),(1,'E0133',2))
        with self.assertRaisesRegex(ValueError,'16 MiB'):
            self.project(raw+b'x')
        with self.assertRaisesRegex(ValueError,'16 MiB'):
            self.project('🌿'*(COMPILER_LOG_LIMIT//4+1))
        self.assertEqual(self.project('error: \ud8ffPRIVATE_CANARY')['unclassified_lines'],1)
        raw = '\n'.join(f'LINK : error LNK{1000+i}: PRIVATE_CANARY' for i in range(40))+'\nLINK : error LNK1000: again'
        result = self.project(raw)
        self.assertEqual((len(result['diagnostics']),result['diagnostic_lines'],result['omitted_lines']),(32,41,9))
        self.assertNotIn('PRIVATE_CANARY',json.dumps(result))

    def test_multiline_cargo_cause_preserves_order_without_copying_os_messages(self):
        text = 'warning: no space left on device PRIVATE\nerror: failed to run custom build command for PRIVATE\n\nCaused by:\n  The system cannot find the path specified. (os error 3) PRIVATE\n'
        rows = self.project(text)['diagnostics']
        self.assertEqual([(r['log_line'],r['classes']) for r in rows],[(2,['custom_build_failure']),(5,['missing_file'])])
        self.assertNotIn('PRIVATE',json.dumps(rows))


class CompileExitTests(unittest.TestCase):
    def test_completed_and_supervisor_error_receipts_match_the_observed_exit(self):
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp)
            cargo = directory / 'cargo.exe'
            cargo.write_bytes(b'fixture cargo')
            receipt = directory / 'receipt.json'
            arguments = ['build', '--locked']
            env = {'AI_TUTOR_BUILD_CARGO': str(cargo)}
            value = {
                'schema_version': 1, 'kind': 'windows_compile_lifecycle', 'compile_kind': 'build',
                'invocation_id': '10000000000040008000000000000001', 'status': 'PASS', 'reason': None,
                'cargo_argv_sha256': cargo_argv_digest(arguments), 'cargo_exit_code': 0,
                'cargo_sha256': hashlib.sha256(cargo.read_bytes()).hexdigest(), 'linker_sha256': 'f' * 64,
                'active_at_cargo_exit': 0, 'active_after_cleanup': 0,
                'cleanup': {'confirmed': True, 'job_termination_requested': False},
                'helper': {'disposition': 'absent', 'pid': None, 'sha256': None, 'wait_ms': 0,
                           'termination_requested': False, 'exit_code': None},
            }
            for status, reason, cargo_code, wrapper_code, different_code in (
                ('PASS', None, 0, 0, 101), ('FAIL', 'CARGO_FAILED', 101, 101, 42),
                ('ERROR', 'JOB_QUERY_FAILED', 0, 3, 101),
            ):
                with self.subTest(status=status):
                    value.update(status=status, reason=reason, cargo_exit_code=cargo_code)
                    receipt.write_text(json.dumps(value), encoding='ascii')
                    self.assertEqual(compile_evidence(receipt, 'build', wrapper_code, env, arguments)['receipt'], value)
                    with self.assertRaises(RunnerError):
                        compile_evidence(receipt, 'build', different_code, env, arguments)


if __name__ == '__main__':
    unittest.main()
