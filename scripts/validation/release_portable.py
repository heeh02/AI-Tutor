"""Run portable software gates and preserve named environment exclusions and actual test counts.

This is source-level CI evidence, not acceptance of an installed Windows candidate.
Raw logs remain local. public-summary.json contains counts and hashes only.
"""
import argparse
from contextlib import contextmanager, nullcontext
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import traceback
import uuid

from release_artifacts import (ArtifactError, checked_path, hash_file, read_json, validate_ui_build,
                               asset_contract, collect_files, check_hash, BUILD_MANIFEST, WASM_PATH)
from release_source import (indexed_files, discovered_files, read_input, inventory_digest,
                            checkout_git, REQUIRED, capture_snapshot, check_unchanged)
from release_acceptance import launch
from release_assertions import checked_locations, code_locations, harness_result, compiler_failure
from release_wave_diagnostics import collect_wave_failure
from release_compiler import ordinary_environment, compile_environment, compile_evidence


MODES = ('backend', 'ui', 'wasm', 'node', 'python', 'browser', 'simulation')
KIMI_IO_TESTS = {'kimi::io_contract_tests::io_contract_' + name for name in (
    'concurrent_pipe_drain_and_nonzero_exit', 'fragmented_utf8_reassembles_before_json_decoding',
    'short_deadline_cleans_sleeping_child_and_directory', 'stdout_and_stderr_limits_stop_owned_children')}
SUMMARY = re.compile(r'test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out;.*')


def require(value, reason):
    if not value:
        raise ArtifactError(reason)


def now():
    return datetime.now(timezone.utc).isoformat()


def diagnostic(error, root):
    """Publish code locations, never exception values, user text or machine paths."""
    frames = []
    for frame in traceback.extract_tb(error.__traceback__)[-5:]:
        path = Path(frame.filename).absolute()
        name = path.relative_to(root).as_posix() if path.is_relative_to(root) else '<runtime>'
        frames.append({'file': name, 'line': frame.lineno, 'function': frame.name})
    return {'type': type(error).__name__, 'frames': frames,
            'private_message_sha256': hashlib.sha256(str(error).encode('utf-8')).hexdigest()}


def public_tree(tree):
    """Bounded compiler/runtime names help diagnose cleanup without command lines."""
    if not isinstance(tree, dict):
        return None
    result = {k: tree[k] for k in ('method', 'scope', 'settle_grace_ms', 'observed_wait_ms',
        'active_at_gate_exit', 'active_before_cleanup', 'live_at_grace_start', 'naturally_reaped',
        'sigkill_attempts', 'sigkill_reaped', 'samples_truncated', 'enumeration_error') if k in tree}
    known = {'git','git.exe','cargo','cargo.exe','rustc','rustc.exe','cl.exe','link.exe','cmake','cmake.exe',
             'ninja','ninja.exe','msbuild.exe','mspdbsrv.exe','vctip.exe','cmd.exe','conhost.exe',
             'powershell.exe','pwsh','pwsh.exe','node','node.exe'}
    result['samples'] = []
    for sample in tree.get('samples', [])[:16]:
        name = sample.get('name') or ''
        visible = name.lower() in known or re.fullmatch(r'python(?:[0-9]+(?:\.[0-9]+)?)?(?:\.exe)?', name.lower())
        result['samples'].append({'name': name if visible else 'unlisted_executable',
                                  'state': sample['state'], 'pid': sample['pid']})
    return result


def pin(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def physical_path(path, *, directory=False):
    # Reject every symlink/junction before resolving Windows 8.3 aliases.
    return checked_path(path, directory=directory).resolve(strict=True)


def write(path, value):
    with Path(path).open('x', encoding='utf-8', newline='\n') as f:
        json.dump(value, f, indent=2, sort_keys=True)
        f.write('\n')


def source_snapshot(root):
    """Tracked/source text only: external model/scene assets are a separate gate."""
    tracked = indexed_files(root, False)
    rows = [read_input(checked_path((root/name).parent, directory=True)/(root/name).name, name, tracked.get(name))
            for name in sorted(set(tracked) | set(discovered_files(root)) | REQUIRED)]
    return {'scope': 'tracked_and_discovered_source', 'git': checkout_git(root),
            'files': rows, 'sha256': inventory_digest(rows)}


def prerequisites(root, platform=None):
    spec, spec_pin = read_json(root/'scripts/validation/release_portable_prerequisites.json')
    require(spec.get('schema_version') == 1, 'unknown portable prerequisite schema')
    exclusions, invalid = [], []
    platform = platform or sys.platform
    for group in ('historical', 'native_face', 'windows_asr_manifest'):
        if group == 'windows_asr_manifest' and group not in spec:
            continue  # Earlier schema-1 registries predate this Windows-only test.
        item = spec[group]
        if item.get('target_platform') == 'windows' and platform != 'win32':
            continue  # This test is not compiled into a non-Windows harness.
        missing = []
        if item.get('platform') == 'windows' and platform != 'win32':
            missing.append({'platform': 'windows', 'observed': platform})
        for file in item['inputs']:
            path = root/file['path']
            if not os.path.lexists(path):
                missing.append({'path': file['path'], 'expected_sha256': file['sha256']})
            else:
                observed = hash_file(path)
                if observed != file['sha256']:
                    invalid.append({'path': file['path'], 'expected_sha256': file['sha256'], 'observed_sha256': observed})
        tests = item['tests'] if 'tests' in item else [{'source': item['source'], 'test': item['test']}]
        for row in tests:
            needed = item.get('source_inputs', {}).get(row['source'], [x['path'] for x in item['inputs']])
            absent = [x for x in missing if 'platform' in x or x['path'] in needed]
            if absent:
                exclusions.append({**row, 'status': 'WAIT_ENV', 'owner': item['owner'], 'group': group, 'missing': absent})
    return {'registry_sha256': spec_pin, 'exclusions': exclusions, 'invalid_inputs': invalid}


def parse_libtest(text, code, listed, excluded):
    names = re.findall(r'(?m)^test (\S+) \.\.\. (ok|FAILED|ignored)(?:, [^\r\n]*)?\r?$', text)
    sums = [SUMMARY.fullmatch(line.strip()) for line in text.splitlines()]
    sums = [s for s in sums if s]
    require(len(sums) == 1, 'expected one complete libtest summary')
    s = sums[0]
    counts = dict(zip(('passed', 'failed', 'ignored', 'measured', 'filtered'), map(int, s.groups()[1:])))
    require(len(names) == len({n for n, _ in names}), 'duplicate test receipts')
    expected = set(listed)-set(excluded)
    require({n for n, _ in names} == expected, 'executed test names differ from the declared inventory/exclusions')
    for outcome, field in [('ok', 'passed'), ('FAILED', 'failed'), ('ignored', 'ignored')]:
        require(sum(o == outcome for _, o in names) == counts[field], 'named outcomes differ from summary counts')
    require(counts['filtered'] == len(excluded) and counts['measured'] == 0, 'unexpected test filtering or benchmark execution')
    require((code == 0) == (counts['failed'] == 0) and (s[1] == 'ok') == (code == 0), 'libtest exit and assertions disagree')
    return {**counts, 'failed_tests': [n for n, o in names if o == 'FAILED'],
            'ignored_tests': [n for n, o in names if o == 'ignored']}


def external_counts(mode, text, code):
    if mode == 'node':
        fields = {key: re.findall(r'(?m)^# '+key+r' (\d+)\s*$', text) for key in ('tests', 'pass', 'fail', 'skipped', 'cancelled', 'todo')}
        require(all(len(v) == 1 for v in fields.values()), 'missing or repeated Node TAP totals')
        fields = {k: int(v[0]) for k, v in fields.items()}
        require(fields['tests'] > 0 and fields['tests'] == sum(fields[k] for k in ('pass', 'fail', 'skipped', 'cancelled', 'todo')), 'empty or inconsistent Node execution')
        require((code == 0) == (fields['fail'] == fields['cancelled'] == 0), 'Node exit disagrees with results')
        require(fields['pass']+fields['fail'] > 0, 'Node executed zero non-skipped tests')
        return {'passed': fields['pass'], 'failed': fields['fail'], 'ignored': fields['skipped'],
                'unknown': fields['cancelled']+fields['todo'], 'filtered': 0}
    matches = re.findall(r'(?m)^Ran (\d+) tests? in [^\r\n]+$', text)
    require(len(matches) == 1 and int(matches[0]) > 0, 'missing or empty Python unittest summary')
    totals = dict((k, int(v)) for k, v in re.findall(r'(failures|errors|skipped)=(\d+)', text.splitlines()[-1]))
    failed = totals.get('failures', 0)+totals.get('errors', 0)
    require((code == 0) == (failed == 0) and (('OK' in text.splitlines()[-1]) if code == 0 else 'FAILED' in text.splitlines()[-1]), 'Python exit disagrees with results')
    skipped = totals.get('skipped', 0)
    require(int(matches[0])-skipped > 0, 'Python executed zero non-skipped tests')
    return {'passed': int(matches[0])-failed-skipped, 'failed': failed, 'ignored': skipped, 'unknown': 0, 'filtered': 0}


def child_capture(directory, argv):
    """Machine data is retained completely up to a hard bound, never head/tail parsed.

    The outer runner job/subreaper owns this wrapper and every descendant. On
    timeout, cancellation or overflow that owner performs bounded tree cleanup.
    """
    path = Path(directory)/'machine.log'
    size, digest = 0, hashlib.sha256()
    with path.open('xb') as log:
        child = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        while chunk := child.stdout.read(65536):
            size += len(chunk)
            if size > 16*1024*1024:
                child.terminate()
                raise ArtifactError('complete machine log exceeds 16 MiB; result remains incomplete')
            log.write(chunk)
            digest.update(chunk)
        code = child.wait()
    write(Path(directory)/'machine-result.json', {'exit_code': code, 'bytes': size, 'sha256': digest.hexdigest()})
    print(json.dumps({'child_exit_code': code, 'machine_log_bytes': size, 'machine_log_sha256': digest.hexdigest()}))
    return code


class Session:
    def __init__(self, root, output, timeout):
        self.root, self.output, self.timeout = root, output, timeout
        self.commands = []
        self.env = {**os.environ, 'CARGO_TERM_COLOR': 'never', 'CARGO_NET_OFFLINE': 'true', 'RUST_TEST_NOCAPTURE': '0',
                    'CARGO_PROFILE_DEV_DEBUG': '0', 'CARGO_PROFILE_TEST_DEBUG': '0', 'CARGO_INCREMENTAL': '0'}

    def call(self, argv, label, cwd=None, compile_kind=None):
        directory = self.output/'commands'/label
        directory.mkdir(parents=True, exist_ok=False)
        console = directory/'probe.log'
        log = directory/'machine.log'
        started = now()
        wrapper = [sys.executable, '-B', str(Path(__file__).resolve()), '_capture', str(directory), *argv]
        env = ordinary_environment(self.env)
        compiler_receipt = None
        if os.name == 'nt' and compile_kind:
            require(compile_kind in ('build', 'test_no_run'), 'unsupported compiler lifecycle kind')
            compiler_receipt = directory/'compiler-lifecycle.json'
            env = compile_environment(self.root, compiler_receipt, env)
        launched_code, cleanup, error = launch(wrapper, cwd or self.root, env, self.timeout, console)
        code = launched_code
        size = log.stat().st_size if log.exists() else 0
        result = None
        if (directory/'machine-result.json').is_file():
            result = read_json(directory/'machine-result.json')[0]
            code = result['exit_code']
        self.commands.append({'argv': argv, 'cwd': str(cwd or self.root), 'started_at': started, 'finished_at': now(),
                              'exit_code': code, 'wrapper_exit_code': launched_code, 'cleanup': cleanup, 'error': error,
                              'log': log.relative_to(self.output).as_posix(), 'log_sha256': pin(log) if log.exists() else None,
                              'log_bytes': size, 'process_log_sha256': pin(console)})
        if compile_kind and code != 0 and log.is_file() and size <= 16*1024*1024:
            self.commands[-1]['compiler_failure'] = compiler_failure(
                log.read_bytes(), self.root, cwd or self.root, getattr(self, 'source_files', ()))
        if compiler_receipt is not None:
            evidence = compile_evidence(compiler_receipt, compile_kind, code, env, argv[argv.index('-File')+2:])
            self.commands[-1]['compiler_lifecycle'] = {'receipt_sha256':evidence['sha256'], **evidence['receipt']}
        require(not error and cleanup.get('confirmed') is True and not cleanup.get('forced'), 'process cleanup/timeout failure: '+str(error))
        require(result is not None and code >= 0 and launched_code == code and result['bytes'] == size
                and result['sha256'] == pin(log), 'missing, truncated or inconsistent complete command output')
        require(size <= 16*1024*1024, 'log exceeds private evidence reading limit')
        return code, log.read_text(encoding='utf-8', errors='replace')


def cargo_base(root, package):
    cargo = shutil.which('cargo')
    if not cargo:
        raise FileNotFoundError('Cargo is unavailable')
    if os.name == 'nt':
        shell = shutil.which('powershell') or shutil.which('pwsh')
        if not shell:
            raise FileNotFoundError('Windows Cargo needs PowerShell')
        return [shell, '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', str(root/'scripts/build-rust.ps1')]
    return [cargo]


@contextmanager
def windows_io_fixture(session, cargo, harness, info):
    # Kimi's Windows pipe tests resolve the ordinary fixture from the parent of
    # the libtest executable's directory. Cargo 1.100 may put libtest in a
    # fingerprint-specific out/ directory instead of debug/deps/.
    lib_source = 'rust/ai-tutor/src/lib.rs'
    fixture_source = 'rust/ai-tutor/src/bin/io-fixture.rs'
    root = physical_path(session.root, directory=True)
    require(info['source'] == lib_source, 'Windows I/O fixture requires the actual backend library harness')
    harness = checked_path(harness)
    command = cargo + ['build', '--locked', '--offline', '-p', 'ai-tutor', '--bin', 'io-fixture',
                       '--message-format=json-render-diagnostics']
    code, output = session.call(command, 'backend-io-fixture-build', compile_kind='build')
    require(code == 0, 'Cargo failed to build the ordinary Windows I/O fixture')
    executables = []
    for line in output.splitlines():
        if line.startswith('{"reason":'):
            event = json.loads(line)
            target = event.get('target', {})
            if (event.get('reason') == 'compiler-artifact' and event.get('profile', {}).get('test') is False
                    and target.get('kind') == ['bin'] and target.get('name') == 'io-fixture'
                    and physical_path(target['src_path']) == root/fixture_source
                    and physical_path(event['manifest_path']) == root/'rust/ai-tutor/Cargo.toml'
                    and event.get('executable')):
                executables.append(checked_path(event['executable']))
    require(len(executables) == 1 and executables[0].name == 'io-fixture.exe',
            'expected one ordinary Windows I/O fixture executable from the registered source')
    fixture = executables[0]
    fixture_pin = hash_file(fixture)
    check_hash(lib_source, info['sha256'], hash_file(harness))
    original_layout = fixture.resolve(strict=True) == harness.parent.parent.resolve(strict=True)/'io-fixture.exe'
    evidence = {'source': fixture_source, 'sha256': fixture_pin, 'bytes': fixture.stat().st_size,
                'harness_source': lib_source, 'harness_sha256': info['sha256'],
                'compile_receipt_sha256': session.commands[-1]['compiler_lifecycle']['receipt_sha256'],
                'execution_layout': 'cargo' if original_layout else 'private_copy',
                'verified_after_execution': False, 'private_copy_removed': None}
    with (nullcontext(None) if original_layout else
          tempfile.TemporaryDirectory(prefix='io-fixture-', dir=session.output)) as directory:
        run_harness, run_fixture = harness, fixture
        if directory is not None:
            layout = Path(directory)
            (layout/'harness').mkdir()
            run_harness = layout/'harness'/harness.name
            run_fixture = layout/'io-fixture.exe'
            shutil.copy2(harness, run_harness)
            shutil.copy2(fixture, run_fixture)
            check_hash(lib_source, info['sha256'], hash_file(run_harness))
            check_hash(fixture_source, fixture_pin, hash_file(run_fixture))
        # The private report retains the original Cargo location. Only this
        # library runs from the verified copy. Its working directory is unchanged.
        info.update(cargo_executable=str(harness), execution_executable=str(run_harness))
        try:
            yield evidence
        finally:
            for path in {harness, run_harness}:
                check_hash(lib_source, info['sha256'], hash_file(path))
            for path in {fixture, run_fixture}:
                check_hash(fixture_source, fixture_pin, hash_file(path))
            evidence['verified_after_execution'] = True
    if directory is not None:
        require(not os.path.lexists(directory), 'private Windows I/O fixture layout survived cleanup')
        evidence['private_copy_removed'] = True


def run_rust(session, mode, pre):
    root = physical_path(session.root, directory=True)
    package = 'ai-tutor' if mode == 'backend' else 'tutor-ui'
    cargo = cargo_base(root, package)
    command = cargo+['test', '--locked', '--offline', '-p', package, '--tests', '--no-run', '--message-format=json-render-diagnostics']
    code, build = session.call(command, mode+'-build', compile_kind='test_no_run')
    require(code == 0, 'Cargo failed to build '+mode+' tests; original exit is retained in commands')
    programs, by_source = {}, {}
    for line in build.splitlines():
        if line.startswith('{"reason":'):
            event = json.loads(line)
            if (event.get('reason') == 'compiler-artifact' and event.get('profile', {}).get('test') is True
                    and event.get('executable') and physical_path(event['manifest_path']) == root/'rust'/package/'Cargo.toml'):
                executable = physical_path(event['executable'])
                src = physical_path(event['target']['src_path'])
                require(src.is_relative_to(root), 'Cargo test source is outside the checked source root')
                source = src.relative_to(root).as_posix()
                require(by_source.setdefault(source, executable) == executable and
                        (str(executable) not in programs or programs[str(executable)]['source'] == source),
                        'Cargo attributed multiple source targets or executables to one test harness')
                programs[str(executable)] = {'source': source, 'sha256': hash_file(executable), 'cargo_fresh': event.get('fresh')}
    required_source = 'rust/ai-tutor/src/lib.rs' if mode == 'backend' else 'rust/tutor-ui/src/main.rs'
    require(required_source in by_source, 'Cargo did not produce the required package test harness')
    groups = []
    fixture = None
    observed_exclusions = set()
    for index, (program, info) in enumerate(sorted(programs.items())):
        code, listing = session.call([program, '--list', '--format', 'terse'], f'{mode}-{index:03d}-list', root/'rust'/package)
        require(code == 0, 'libtest inventory failed')
        listed = re.findall(r'(?m)^(\S+): test\r?$', listing)
        require(len(listed) == len(set(listed)), 'duplicate libtest inventory')
        exclusions = [r['test'] for r in pre['exclusions'] if r['source'] == info['source']]
        require(set(exclusions) <= set(listed), 'registered environment-excluded test has changed or disappeared')
        # libtest skip is substring-based. Check the exact effect before running.
        actually_filtered = {name for name in listed if any(skip in name for skip in exclusions)}
        require(actually_filtered == set(exclusions), 'environment exclusion would hide another test')
        observed_exclusions.update((info['source'], n) for n in exclusions)
        argv = ['--format', 'pretty', '--test-threads=2']
        for name in exclusions:
            argv += ['--skip', name]
        support = nullcontext()
        if sys.platform == 'win32' and mode == 'backend' and info['source'] == 'rust/ai-tutor/src/lib.rs':
            require(KIMI_IO_TESTS.issubset(listed) and KIMI_IO_TESTS.isdisjoint(exclusions),
                    'Windows backend library must execute all four Kimi I/O contracts')
            require(fixture is None, 'duplicate backend library for the Windows I/O fixture')
            support = windows_io_fixture(session, cargo, program, info)
        with support as prepared:
            binary = info.get('execution_executable', program)
            code, text = session.call([binary, *argv], f'{mode}-{index:03d}-tests', root/'rust'/package)
        counts = parse_libtest(text, code, listed, exclusions)
        if prepared is not None:
            require(KIMI_IO_TESTS.isdisjoint(counts['ignored_tests']), 'a required Kimi I/O contract was ignored')
            fixture = prepared
        require(hash_file(program) == info['sha256'], 'test executable changed during run')
        if '/tests/' in info['source'] or info['source'].endswith(('/src/lib.rs', '/src/main.rs')):
            require(counts['passed']+counts['failed'] > 0, 'required library/UI/Store harness executed zero tests')
        locations = code_locations(text, root, root/'rust'/package, getattr(session, 'source_files', ())) if counts['failed'] else []
        groups.append({**info, 'counts': counts, 'excluded': exclusions, 'failure_locations': locations})
    if mode == 'backend':
        require(observed_exclusions == {(r['source'], r['test']) for r in pre['exclusions']}, 'an excluded source target was not compiled/inventoried')
        expected = {p.relative_to(root).as_posix() for p in (root/'rust/ai-tutor/tests').glob('*.rs')}
        require(expected <= {g['source'] for g in groups}, 'one or more Store/integration targets were not built')
        roundtrip = 'server::companion_motion::tests::http_tests::measured_virtual_elbow_survives_authenticated_http_json_exactly'
        require(any(re.search(r'(?m)^test '+re.escape(roundtrip)+r' \.\.\. ok\r?$',
                             session.output.joinpath('commands', f'{mode}-{i:03d}-tests', 'machine.log').read_text(errors='replace'))
                    for i in range(len(groups))), 'required floating-point HTTP regression did not pass')
    totals = {k: sum(g['counts'][k] for g in groups) for k in ('passed', 'failed', 'ignored', 'filtered')}
    result = {'groups': groups, 'counts': totals, 'status': 'FAIL' if totals['failed'] else 'PASS'}
    if fixture is not None:
        result['windows_io_fixture'] = fixture
    return result


def browser_inputs(root, ui, browser):
    selected = Path(shutil.which(browser) or browser).absolute()
    if not selected.is_file():
        raise FileNotFoundError('Chromium executable is unavailable')
    ui = checked_path(Path(ui).absolute(), directory=True)
    build, digest = read_json(ui/BUILD_MANIFEST)
    validate_ui_build(build)
    require(build['schema_version'] == 2 and build['build_mode'] == 'release',
            'browser gate requires a content-identified release UI')
    check_unchanged(build['source_inputs'], capture_snapshot(root, require_clean=True))
    assets = asset_contract(root, ui)
    files = collect_files(ui, assets, has_manifest=True, recorded=build['files'])
    for name, asset in assets.items():
        if asset.source and not asset.pin:
            check_hash(name, hash_file(root/asset.source), files[name])
    executable = checked_path(selected.resolve())
    return {'ui_manifest_sha256': digest, 'ui_wasm_sha256': files[WASM_PATH],
            'ui_source_inputs_sha256': build['source_inputs']['sha256'],
            'browser_executable_sha256': hash_file(executable)}


def run_mode(session, mode, pre, ui, browser):
    if mode in ('backend', 'ui'):
        return run_rust(session, mode, pre)
    if mode == 'simulation':
        directory = session.output/'simulation'
        source = checkout_git(session.root)['sha']
        argv = [sys.executable, '-B', 'scripts/validation/release_simulation.py', '--root', str(session.root),
                '--layer', 'headless', '--expect-source', source, '--output', str(directory)]
        code, _ = session.call(argv, 'simulation-replay')
        value, digest = read_json(directory/'public-summary.json')
        require(value.get('kind') == 'simulation_engineering_evidence' and value.get('source_sha') == source
                and value.get('exit_code') == code and value.get('release_admission') is False
                and value.get('candidate_executed') is False and value.get('selected_layers') == ['headless'],
                'simulation report differs from the requested source or layer')
        row = value['layers'][0]
        require(row['layer'] == 'headless' and row['case_id'] == 'sim.headless', 'simulation layer identity mismatch')
        status = {0:'PASS', 1:'FAIL', 2:'WAIT_ENV' if row['reason'] == 'ENV_REQUIRED' else 'WAIT_DEP', 3:'ERROR'}[code]
        result = {'status': status, 'execution_layer': 'headless_reference_lab', 'report_sha256': digest}
        if code == 0:
            require(row['status'] == 'PASS' and row['executed'] is True, 'headless scene assertions did not run')
            observed = row['observation']
            require(observed['pm_tests']['pass'] == 20 and len(observed['scenarios']) == 7, 'incomplete headless scenario coverage')
            result.update(counts={'passed':20,'failed':0,'ignored':0,'filtered':0},
                          replay={k: observed[k] for k in ('trace_sha256','replay_sha256','node_sha256','fixtures_sha256')},
                          scenarios=len(observed['scenarios']))
        return result
    if mode == 'wasm':
        root = physical_path(session.root, directory=True)
        argv = cargo_base(root, 'tutor-ui')+['build', '--locked', '--offline', '-p', 'tutor-ui', '--target', 'wasm32-unknown-unknown', '--message-format=json-render-diagnostics']
        code, text = session.call(argv, 'wasm-build', compile_kind='build')
        require(code == 0, 'WASM build failed')
        artifacts = []
        for line in text.splitlines():
            if line.startswith('{"reason":'):
                event = json.loads(line)
                if event.get('reason') == 'compiler-artifact':
                    wasm_files = [p for p in event['filenames'] if p.endswith('.wasm')]
                    if wasm_files and physical_path(event['manifest_path']) == root/'rust/tutor-ui/Cargo.toml':
                        artifacts.extend(wasm_files)
        require(len(artifacts) == 1, 'expected a real tutor-ui WASM artifact')
        return {'status': 'PASS', 'execution_layer': 'wasm_compile', 'artifact_sha256': hash_file(Path(artifacts[0]))}
    if mode in ('node', 'python'):
        if mode == 'node':
            node = shutil.which('node')
            if not node:
                raise FileNotFoundError('Node unavailable')
            argv = [node, '--test', '--test-reporter=tap']+[str(p) for p in sorted((session.root/'frontend/tests').glob('*.test.mjs'))]
        else:
            argv = [sys.executable, '-B', '-m', 'unittest', 'discover', '-s', 'scripts/validation', '-p', 'test_release*.py', '-v']
        code, text = session.call(argv, mode+'-tests')
        counts = external_counts(mode, text.rstrip(), code)
        return {'status': 'FAIL' if counts['failed'] or counts['unknown'] else 'PASS', 'counts': counts}
    if not ui or not browser:
        raise FileNotFoundError('browser gate needs --ui and a working --chromium')
    inputs = browser_inputs(session.root, ui, browser)
    rows = []
    from release_contract_checks import BROWSER, BROWSER_SUBSTITUTIONS, CASES, D12, d12_directory, d12_evidence, d12_failure_diagnostic
    harness_pins = {}
    for case in BROWSER:
        report = session.output/(case+'.json')
        argv = [sys.executable, '-B', 'scripts/validation/release_contract_checks.py', '--root', str(session.root),
                '--case', case, '--report', str(report), '--ui', str(ui), '--chromium', browser,
                '--ui-manifest-sha256', inputs['ui_manifest_sha256']]
        code, _ = session.call(argv, case)
        value, digest = read_json(report)
        observed = (value.get('status'), value.get('reason'), code)
        states = {('PASS', None, 0): 'PASS', ('FAIL', 'PRODUCT_ASSERTION', 1): 'FAIL',
                  ('NOT_RUN', 'ENV_REQUIRED', 2): 'WAIT_ENV', ('NOT_RUN', 'EXECUTOR_ERROR', 3): 'ERROR'}
        require(value['case_id'] == case and observed in states, 'browser receipt disagrees with command')
        test_results = []
        scenario = None
        failure_diagnostic = None
        if observed[0] in ('PASS', 'FAIL'):
            for target in value.get('observation', {}).get('targets', []):
                declared = CASES[case].get((target.get('package'), target.get('target')))
                outcomes = target.get('tests', {})
                require(declared and set(outcomes) == set(declared) and set(outcomes.values()) <= {'ok', 'FAILED'},
                        'browser named outcomes differ from the registered tests')
                pin = target.get('artifact_sha256', '')
                require(re.fullmatch('[a-f0-9]{64}', pin), 'invalid browser test artifact digest')
                key = (target['package'], target['target'])
                require(harness_pins.setdefault(key, pin) == pin, 'browser cases used different native test executables')
                test_results.append({'package': target['package'], 'target': target['target'],
                                     'artifact_sha256': target['artifact_sha256'], 'tests': outcomes})
            named_failure = any('FAILED' in target['tests'].values() for target in test_results)
            if case in D12 and not named_failure:
                scenario = d12_evidence(session.root, case, d12_directory(report))
                require(value.get('observation', {}).get('browser_scenario') == scenario,
                        'browser or Core scenario evidence changed')
            require(len(test_results) == len(CASES[case])
                    and (named_failure or (scenario is not None and not scenario['passed'])) == (observed[0] == 'FAIL'),
                    'browser status lacks complete named assertions')
            if case == 'ab.m1.wave_stay' and named_failure:
                failed = [name for target in test_results for name, state in target['tests'].items() if state == 'FAILED']
                failure_diagnostic, _ = collect_wave_failure(report, failed)
                require(value.get('observation', {}).get('wave_failure') == failure_diagnostic,
                        'wave failure differs from the retained browser evidence')
            if case in D12 and observed[0] == 'FAIL':
                failure_diagnostic = (d12_failure_diagnostic(session.root, case, report) if named_failure
                                      else {'stage': 'scenario_receipts', 'error_type': None,
                                            'frames': [], 'http_status_counts': None})
        rows.append({'case_id': case, 'status': states[observed], 'probe_status': value['status'],
                     'reason': value.get('reason'), 'exit_code': code, 'report_sha256': digest,
                     'execution_layer': value.get('execution_layer'), 'test_results': test_results, 'browser_scenario': scenario,
                     'browser_failure': failure_diagnostic,
                     'failure_locations': checked_locations(value.get('observation', {}).get('failure_locations', []),
                                                             getattr(session, 'source_files', ())),
                     'substitution': BROWSER_SUBSTITUTIONS.get(case, 'scripted model; real Core, SQLite and browser')})
    require(browser_inputs(session.root, ui, browser) == inputs, 'browser or UI changed while the product paths ran')
    return {'status': next((s for s in ('ERROR', 'FAIL', 'WAIT_ENV') if any(r['status'] == s for r in rows)), 'PASS'),
            'inputs': inputs, 'cases': rows}


def run(args):
    root = physical_path(args.root, directory=True)
    out = Path(os.path.abspath(args.output))
    out = physical_path(out.parent, directory=True)/out.name
    require(not os.path.lexists(out), 'use a new portable evidence directory')
    require(not out.is_relative_to(root) or out.is_relative_to(root/'target'), 'portable evidence must not alter source inputs')
    out.mkdir()
    data = {'schema_version': 1, 'kind': 'portable_software_gate', 'run_id': uuid.uuid4().hex, 'started_at': now(),
            'source_sha': None, 'status': 'NOT_RUN', 'release_acceptance': False, 'results': {}, 'commands': []}
    session = Session(root, out, args.timeout)
    before = None
    code = 3
    try:
        before = source_snapshot(root)
        session.source_files = {row['path'] for row in before['files']}
        write(out/'source-inputs.json', before)
        data.update(source_sha=before['git']['sha'], source_input_sha256=before['sha256'], source_dirty=before['git']['dirty'])
        pre = prerequisites(root)
        data['prerequisites'] = pre
        require(not pre['invalid_inputs'], 'present historical/model input has wrong pinned bytes; not an environment exclusion')
        for mode in args.mode:
            try:
                data['results'][mode] = run_mode(session, mode, pre, args.ui, args.chromium)
            except FileNotFoundError as error:
                data['results'][mode] = {'status': 'WAIT_ENV', 'reason': str(error), 'diagnostic': diagnostic(error, root)}
            except (ArtifactError, OSError, subprocess.SubprocessError, ValueError) as error:
                data['results'][mode] = {'status': 'ERROR', 'reason': str(error), 'diagnostic': diagnostic(error, root)}
        states = {r['status'] for r in data['results'].values()}
        code = 3 if 'ERROR' in states else 1 if 'FAIL' in states else 2 if states.intersection({'WAIT_ENV','WAIT_DEP'}) else 0
        data['status'] = {0: 'SOFTWARE_PASS', 1: 'FAIL', 2: 'WAIT_ENV', 3: 'ERROR'}[code]
        if code == 0 and 'backend' in args.mode and pre['exclusions']:
            data['status'] = 'SOFTWARE_PASS_WITH_EXCLUSIONS'
    except (ArtifactError, OSError, KeyError, ValueError) as error:
        data['error'] = str(error)
        data['diagnostic'] = diagnostic(error, root)
        data['status'] = 'ERROR'
    finally:
        if before is not None:
            try:
                require(before == source_snapshot(root), 'source inputs changed while portable checks ran')
            except (ArtifactError, OSError) as error:
                code = 3
                data.update(status='ERROR', error=str(error))
                data['diagnostic'] = diagnostic(error, root)
        data.update(finished_at=now(), exit_code=code, commands=session.commands)
        write(out/'report.json', data)
        public = {k: data.get(k) for k in ('schema_version', 'kind', 'run_id', 'source_sha', 'source_input_sha256', 'source_dirty', 'started_at', 'finished_at', 'status', 'exit_code', 'release_acceptance')}
        public['report_sha256'] = pin(out/'report.json')
        public['results'] = {mode: {k: row[k] for k in ('status', 'counts', 'execution_layer', 'artifact_sha256', 'windows_io_fixture',
            'report_sha256', 'replay', 'scenarios', 'diagnostic') if k in row} for mode, row in data['results'].items()}
        if 'diagnostic' in data:
            public['diagnostic'] = data['diagnostic']
        for mode in ('backend', 'ui'):
            if 'groups' in data['results'].get(mode, {}):
                public['results'][mode]['groups'] = [harness_result(group) for group in data['results'][mode]['groups']]
        browser_result = data['results'].get('browser', {})
        if 'inputs' in browser_result:
            public['results']['browser']['inputs'] = browser_result['inputs']
            public['results']['browser']['cases'] = [{k: r[k] for k in
                ('case_id', 'status', 'probe_status', 'reason', 'exit_code', 'report_sha256', 'test_results', 'failure_locations',
                 'browser_scenario', 'browser_failure', 'substitution')} for r in browser_result['cases']]
        public['environment_excluded_tests'] = [{k: r[k] for k in ('source', 'test', 'status', 'owner', 'group')} for r in data.get('prerequisites', {}).get('exclusions', [])]
        public['logs'] = [{k: r[k] for k in ('log', 'log_sha256', 'log_bytes', 'exit_code')} for r in session.commands]
        for recorded, original in zip(public['logs'], session.commands):
            recorded['cleanup'] = {k: original['cleanup'].get(k) for k in ('confirmed', 'forced')}
            recorded['cleanup']['owned_tree'] = public_tree(original['cleanup'].get('owned_tree'))
            recorded['supervisor_error'] = original['error'].partition(':')[0] if original.get('error') else None
            if 'compiler_lifecycle' in original:
                recorded['compiler_lifecycle'] = original['compiler_lifecycle']
            if 'compiler_failure' in original:
                recorded['compiler_failure'] = original['compiler_failure']
        write(out/'public-summary.json', public)
    print(json.dumps({'status': data['status'], 'exit_code': code, 'results': public['results'],
                      'report': str(out/'report.json'), 'public_summary': str(out/'public-summary.json')}))
    return code


if __name__ == '__main__':
    if sys.argv[1:2] == ['_capture']:
        sys.exit(child_capture(Path(sys.argv[2]), sys.argv[3:]))
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--root', type=Path, default=Path.cwd())
    p.add_argument('--output', type=Path, required=True)
    p.add_argument('--mode', action='append', choices=MODES)
    p.add_argument('--ui', type=Path)
    p.add_argument('--chromium', default=shutil.which('chromium') or shutil.which('google-chrome'))
    p.add_argument('--timeout', type=int, default=1800)
    a = p.parse_args()
    a.mode = a.mode or ['backend', 'ui', 'wasm', 'node', 'python', 'simulation']
    if len(a.mode) != len(set(a.mode)) or not 1 <= a.timeout <= 7200:
        p.error('unique modes and timeout 1..7200 required')
    sys.exit(run(a))
