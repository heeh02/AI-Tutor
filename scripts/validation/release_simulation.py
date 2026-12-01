"""Run the supplemental SIM layers and publish bounded, source-bound engineering evidence."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import uuid

from release_acceptance import launch, new_file
from release_artifacts import checked_path, checkout_git, hash_file, read_json, safe_name
from release_evidence import captured_log, file_record
from release_preflight import validate_catalog

CATALOG = "scripts/validation/release_simulation_cases_v1.json"
HOST = "scripts/validation/release_simulation_replay.mjs"
LAB = "scripts/simulation-lab/"
PM_TESTS = [LAB + name + ".test.mjs" for name in ("world", "task", "acceptance")]
LAYERS = ("headless", "core", "webgl", "scripted_model", "real_model", "device")
SHA = re.compile("[0-9a-f]{64}")
# These frozen producers only registered screenshots for a passing B process.
# Pinned historical receipts keep their original coverage.
UNCLASSIFIED_SCENE_PROBES = {
    "91c87acff56bd55d5be5898af89882b2515319103d04c22eee1132eab59d716b",
    "7e552ad215c31980042b7c671f0a97e0b10b391125b37288ca3df5292f8dff9c",
}
SCENE_PROBES_WITHOUT_FAILURE_IMAGE = UNCLASSIFIED_SCENE_PROBES | {
    "8bdf8a64ed68cfa94f251bd120cd607b9556e898d671452ec0e53d0e6e9b7475",
}
EXPECTED_SCENARIOS = {"moved_target": "completed", "detour": "completed", "closed_route": "blocked",
                      "removed_target": "target_missing", "stopped": "stopped", "stale_gesture": "completed",
                      "missing_gesture": "budget_exhausted"}


class Observation(Exception):
    def __init__(self, status, reason, code, detail):
        super().__init__(detail)
        self.status, self.reason, self.code, self.detail = status, reason, code, detail


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(value):
    return hashlib.sha256(json.dumps(value, ensure_ascii=True, sort_keys=True,
                                     separators=(",", ":")).encode("ascii")).hexdigest()


def catalog(root):
    record, _ = read_json(root / CATALOG)
    cases = validate_catalog(record)
    require(record["catalog_version"] == "f-simulation-v1" and [c["level"] for c in cases] == list(LAYERS)
            and all(c["case_id"] == "sim."+c["level"] and c["argv"] and c["required"] for c in cases),
            "invalid simulation catalog")
    return {case["level"]: case for case in cases}


def source_state(root, cases, selected, expected):
    git = checkout_git(root)
    require(git and not git["dirty"] and (not expected or git["sha"] == expected),
            "a clean source checkout matching the requested revision is required")
    names = sorted({name for level in selected for field in ("input_files", "probe_files") for name in cases[level][field]})
    listing = subprocess.check_output(["git", "-C", str(root), "ls-files", "-v", "--stage", "-z", "--", *names])
    indexed = {}
    for raw in listing.split(b"\0"):
        if raw:
            header, relative = raw.split(b"\t", 1)
            flag, mode, oid, stage = header.decode("ascii").split()
            require(flag == "H" and stage == "0" and mode in ("100644", "100755"), "hidden or ambiguous source input")
            indexed[relative.decode("utf-8")] = oid
    observed, missing = {}, []
    for name in names:
        path = root/name
        if name not in indexed and not os.path.lexists(path):
            missing.append(name)
            continue
        require(name in indexed, "uncommitted simulation dependency")
        checked_path(path)
        actual_blob = subprocess.check_output(["git", "-C", str(root), "hash-object", "--path="+name, "--", name],
                                              text=True).strip()
        require(actual_blob == indexed[name], "worktree input differs from the committed Git blob")
        observed[name] = {"git_blob": actual_blob, "sha256": hash_file(path)}
    # An externally invoked controller must match the implementation registered in the selected checkout.
    require(observed["scripts/validation/release_simulation.py"]["sha256"] == hash_file(Path(__file__)),
            "simulation controller source mismatch")
    return {"git": git, "inputs": observed, "inputs_sha256": digest(observed), "missing": missing}


def candidate_binding(args, source, run_id):
    provided = [args.manifest, args.manifest_sha256, args.build_report, args.build_report_sha256]
    if not any(provided):
        require(not args.report, "a central receipt requires a pinned candidate")
        return None
    require(all(provided) and args.manifest.name == "candidate-manifest.json"
            and args.build_report.absolute() == args.manifest.absolute().with_name("release-build.json"),
            "candidate verification requires both formal manifests and independent SHA-256 values")
    from release_install_smoke import verify_bundle
    bundle = verify_bundle(args.root, args.manifest.parent, args.manifest_sha256, args.build_report_sha256)
    require(bundle.source_input_attestation == "MATCHED" and bundle.candidate["git"] == source["git"],
            "candidate source attestation differs from the simulation checkout")
    identity = {"candidate_manifest_sha256": bundle.manifest_sha256, "build_report_sha256": bundle.build_sha256,
                "executable_sha256": bundle.candidate["executable"]["sha256"], "ui_manifest_sha256": bundle.candidate["ui_manifest_sha256"]}
    if args.report:
        require(args.layer in LAYERS, "a central receipt must identify one layer")
        def bound(name):
            return os.environ.get("AI_TUTOR_ACCEPTANCE_"+name.upper())
        same = {key: value for key, value in identity.items() if key != "build_report_sha256"}
        require(all(bound(key) == value for key, value in same.items()) and bound("source_sha") == source["git"]["sha"]
                and bound("run_id") == run_id and bound("case_id") == "sim."+args.layer, "foreign central candidate binding")
        for key in ("freeze_sha256", "case_snapshot_sha256"):
            require(SHA.fullmatch(bound(key) or ""), "incomplete central freeze binding")
            identity[key] = bound(key)
    return identity


def tap_inventory(root):
    names = []
    for name in PM_TESTS:
        names += re.findall(r"(?m)^test\('([^'\r\n]+)',", (root/name).read_text(encoding="utf-8"))
    require(len(names) == len(set(names)) and len(names) >= 20, "PM tests lack their named S1 assertions")
    return set(names)


def check_tap(raw, code, expected):
    counts = dict((name, int(value)) for name, value in re.findall(
        r"(?m)^# (tests|pass|fail|cancelled|skipped|todo) (\d+)\s*$", raw))
    rows = re.findall(r"(?m)^(ok|not ok) \d+ - ([^\r\n]+?)\s*$", raw)
    failing = {name for result, name in rows if result == "not ok"}
    if code and failing.intersection(expected):
        raise Observation("FAIL", "PRODUCT_ASSERTION", 1, "headless_named_test_failed")
    require(code == 0 and set(counts) == {"tests", "pass", "fail", "cancelled", "skipped", "todo"}
            and counts["tests"] == counts["pass"] == len(expected) == len(rows) and not failing
            and {name for _, name in rows} == expected and all(counts[k] == 0 for k in ("fail", "cancelled", "skipped", "todo")),
            "missing, skipped or unexpected PM assertions")
    return counts


def headless(root, output, source, binding, artifacts, commands):
    if binding["missing"]:
        raise Observation("NOT_RUN", "DEP_REQUIRED", 2, "pm_lab_or_registered_input_missing")
    located = shutil.which("node")
    if not located:
        raise Observation("NOT_RUN", "ENV_REQUIRED", 2, "node_unavailable")
    node = checked_path(Path(located).resolve())
    node_pin = hash_file(node)
    env = {key: value for key, value in os.environ.items() if key not in
           {"NODE_OPTIONS", "NODE_PATH", "NODE_V8_COVERAGE", "NODE_COMPILE_CACHE", "NODE_TEST_CONTEXT"}}
    env.update(NO_COLOR="1", NODE_DISABLE_COLORS="1")
    def call(name, argv):
        work = output/name
        work.mkdir()
        log = work/"output.log"
        code, cleanup, error = launch([str(node), *map(str, argv)], root, env, 40, log)
        command = {"operation": name, "argv_sha256": digest(list(map(str, argv))), "node_sha256": node_pin,
                   "exit_code": code, "cleanup_confirmed": cleanup["confirmed"]}
        commands.append(command)
        detail = captured_log(log)
        artifacts[name+"/output.log"] = detail["stored_sha256"]
        artifacts[name+"/probe-log-capture.json"] = detail["capture_receipt_sha256"]
        command.update(source_bytes=detail["source_bytes"], log_sha256=detail["source_sha256"])
        require(not error and cleanup["confirmed"] and not cleanup["forced"] and detail["kind"] == "full"
                and detail["source_bytes"] > 0, "incomplete owned Node execution")
        return code, log.read_text(encoding="utf-8")

    binding_path = output/"binding.json"
    new_file(binding_path, binding)
    artifacts["binding.json"] = hash_file(binding_path)
    code, raw = call("pm-tests", ["--test", "--test-reporter=tap", *PM_TESTS])
    counts = check_tap(raw, code, tap_inventory(root))
    host = root/HOST
    trace = output/"trace.json"
    replay = output/"replay.json"
    def measurement(name, argv, path):
        code, raw = call(name, [host, name, "--binding", binding_path, "--output", path, *argv])
        result = json.loads(raw)
        if code == 1 and result == {"status":"FAIL", "reason":"PRODUCT_ASSERTION"}:
            raise Observation("FAIL", "PRODUCT_ASSERTION", 1, "headless_reference_or_replay_assertion")
        if code == 2 and result == {"status":"NOT_RUN", "reason":"DEP_REQUIRED"}:
            raise Observation("NOT_RUN", "DEP_REQUIRED", 2, "reference_dependency_unavailable")
        require(code == 0 and result.get("status") == "PASS" and result.get("layer") == "headless"
                and result.get("operation") == name, "invalid fresh process result")
        observed = file_record(path)
        require(0 < observed["bytes"] <= 4*1024*1024 and observed["sha256"] == result.get("output_sha256"),
                "trace or replay output hash differs from the process receipt")
        artifacts[path.name] = observed["sha256"]
        return result["scenarios"]
    original = measurement("record", [], trace)
    repeated = measurement("replay", ["--trace", trace, "--trace-sha256", artifacts["trace.json"]], replay)
    proof, _ = read_json(replay, artifacts["replay.json"])
    require(original == repeated == proof.get("scenarios") and proof.get("trace_sha256") == artifacts["trace.json"]
            and proof.get("kind") == "pm_kinematic_lab_replay" and proof["provenance"]["binding_sha256"] == artifacts["binding.json"],
            "record and replay refer to different observations")
    provenance = proof["provenance"]
    require(isinstance(provenance["node_version"], str) and re.fullmatch(r"v[0-9]+(?:\.[0-9]+){2}", provenance["node_version"])
            and provenance["engine_sha256"] == [source["inputs"][LAB+n]["sha256"] for n in ("world.mjs", "task.mjs")]
            and provenance["host_sha256"] == source["inputs"][HOST]["sha256"]
            and isinstance(provenance["fixtures_sha256"], str) and SHA.fullmatch(provenance["fixtures_sha256"]),
            "replay engine, runtime or host identity differs from the inspected source")
    require(len(repeated) == len(EXPECTED_SCENARIOS) and {s["id"]:s["status"] for s in repeated} == EXPECTED_SCENARIOS
            and all(set(row) == {"id", "status", "task_ticks", "world_ticks", "frames", "world_calls", "replans"} for row in repeated)
            and all(type(row.get(k)) is int and row[k] >= 0 for row in repeated
                    for k in ("task_ticks", "world_ticks", "frames", "world_calls", "replans"))
            and all(row["frames"] > 0 for row in repeated), "incomplete scenario observations")
    require(hash_file(node) == node_pin, "Node changed during replay")
    return {"pm_tests": counts, "node_version": proof["provenance"]["node_version"], "node_sha256": node_pin,
            "engine_sha256": proof["provenance"]["engine_sha256"], "fixtures_sha256": proof["provenance"]["fixtures_sha256"],
            "trace_sha256": artifacts["trace.json"], "replay_sha256": artifacts["replay.json"], "scenarios": repeated}


def recheck_headless(root, output, read, summary, row, source):
    commands, pins = summary['commands'], summary['evidence_sha256']
    operations = [command['operation'] for command in commands]
    require(0 < len(commands) <= 3 and operations == ['pm-tests','record','replay'][:len(commands)]
            and summary['candidate_executed'] is False and summary['execution_scope'] == 'pm_reference_lab',
            'invalid reference execution inventory')
    expected_binding = {'schema_version':1,'run_id':summary['run_id'],'source_sha':summary['source_sha'],
                        'inputs_sha256':summary['inputs_sha256'],'missing':[],'candidate':summary['candidate']}
    require(read('binding.json') == expected_binding, 'foreign reference trace binding')
    results = {}
    for command in commands:
        op = command['operation']
        capture = captured_log(output/op/'output.log')
        require(command['cleanup_confirmed'] is True and type(command['exit_code']) is int
                and SHA.fullmatch(command['node_sha256']) and command['node_sha256'] == commands[0]['node_sha256']
                and capture['kind'] == 'full' and command['source_bytes'] == capture['source_bytes'] > 0
                and pins[op+'/output.log'] == command['log_sha256'] == capture['source_sha256']
                and pins[op+'/probe-log-capture.json'] == capture['capture_receipt_sha256'], 'incomplete reference command')
        raw = (output/op/'output.log').read_text(encoding='utf-8')
        if op == 'pm-tests':
            try:
                results[op] = check_tap(raw, command['exit_code'], tap_inventory(root))
            except Observation as error:
                require(command is commands[-1] and summary['exit_code'] == 1 and row['detail'] == error.detail,
                        'reference failure differs from the original TAP log')
                return
        else:
            reply = json.loads(raw)
            if command['exit_code'] == 1:
                require(command is commands[-1] and summary['exit_code'] == 1
                        and row['detail'] == 'headless_reference_or_replay_assertion'
                        and reply == {'status':'FAIL','reason':'PRODUCT_ASSERTION'}, 'unwitnessed reference assertion')
                return
            name = 'trace.json' if op == 'record' else 'replay.json'
            require(command['exit_code'] == 0 and reply.get('operation') == op and reply.get('status') == 'PASS'
                    and reply.get('layer') == 'headless' and reply.get('output_sha256') == pins[name],
                    'reference command has no matching original')
            results[op] = reply['scenarios']
    require(summary['exit_code'] == 0 and len(commands) == 3, 'missing reference command or failure')
    trace, replay = read('trace.json'), read('replay.json')
    provenance = replay['provenance']
    require(replay['kind'] == 'pm_kinematic_lab_replay' and replay['trace_sha256'] == pins['trace.json']
            and trace['provenance'] == provenance and provenance['kind'] == 'pm_kinematic_lab_trace'
            and provenance['binding_sha256'] == pins['binding.json'] and re.fullmatch(r'v[0-9]+\.[0-9]+\.[0-9]+',provenance['node_version'])
            and provenance['host_sha256'] == source['inputs'][HOST]['sha256'] and SHA.fullmatch(provenance['fixtures_sha256'])
            and provenance['engine_sha256'] == [source['inputs'][LAB+n]['sha256'] for n in ('world.mjs','task.mjs')],
            'reference engine or trace provenance differs')
    scenarios = []
    for entry in trace['scenarios']:
        frames, terminal = entry['frames'], entry['terminal']
        require(frames and all(f['sequence'] == i for i,f in enumerate(frames)), 'missing or reordered reference frame')
        scenarios.append({'id':entry['id'],'status':terminal['status'],'task_ticks':terminal['ticks'],'replans':terminal['replans'],
                          'world_ticks':frames[-1]['after']['world']['tick'],'frames':len(frames),
                          'world_calls':sum(len(f['calls']) for f in frames)})
    require(len(scenarios) == len(EXPECTED_SCENARIOS) and {s['id']:s['status'] for s in scenarios} == EXPECTED_SCENARIOS
            and results['record'] == results['replay'] == replay['scenarios'] == scenarios,
            'reference replay differs from the original seven scenarios')
    require(row['observation'] == {'pm_tests':results['pm-tests'],'node_version':provenance['node_version'],
            'node_sha256':commands[0]['node_sha256'],'engine_sha256':provenance['engine_sha256'],
            'fixtures_sha256':provenance['fixtures_sha256'],'trace_sha256':pins['trace.json'],
            'replay_sha256':pins['replay.json'],'scenarios':scenarios}, 'reference summary differs from original assertions')


def recheck_native(root, output, read, summary, row, source):
    import release_scene_probe as scene
    level, candidate, commands = row['layer'], summary['candidate'], summary['commands']
    pins, code = summary['evidence_sha256'], summary['exit_code']
    native = read('scene-native.json')
    require(isinstance(commands,list) and 0 < len(commands) <= 2, 'missing candidate lifecycle command')
    command = commands[-1]
    require(native['kind'] == 'scene_native_lifecycle' and native['schema_version'] == 1 and native['layer'] == level
            and native['candidate_sha256'] == command['candidate_sha256'] == candidate['executable_sha256']
            and command['operation'] == 'scene-native-'+level and command['exit_code'] == native['exit_code']
            and command['cleanup_confirmed'] is True and native['server_started'] is True
            and native['shutdown_accepted'] is True and native['forced_stop'] is False
            and type(native['exit_code']) is int and native['exit_code'] == 0 and native['port_released'] is True
            and native['descriptor_removed'] is True, 'candidate process or clean exit differs from the native witness')
    count = native['verified_connections']
    require(type(count) is int and count >= 0 and (count > 0) is command['process_image_verified']
            and (count > 0) is summary['candidate_executed']
            and summary['execution_scope'] == ('candidate_scene_layers' if count else 'selected_layers')
            and (not count or (native['descriptor_pid_port_matched'] is True and native['peer_check'] == 'established_server_socket_owner'))
            and (count or code == 1), 'candidate image and owned socket were not verified')
    # A product authentication or simulator setup assertion can precede the first layer action.
    startup_errors = ('unauthenticated_state','owned_server_unreachable','synthetic_session_unavailable',
                      'owned_server_exited_before_ready','owned_server_descriptor_timeout','scene_product_response_incomplete')
    if (code == 1 and row.get('detail') in startup_errors and len(commands) == 1
            and 'core-http.json' not in pins and not any(k.startswith('b-scene/') for k in pins)):
        return
    try:
        if level == 'core':
            require(len(commands) == 1 and count, 'unexpected Core command inventory')
            result = scene.replay_core(root, read('core-http.json')['requests'])
        else:
            require(len(commands) == 2 and count and commands[0]['operation'] == 'scene-browser', 'missing real Scene driver')
            browser = commands[0]
            require(browser['cleanup_confirmed'] is True and SHA.fullmatch(browser['node_sha256'])
                    and SHA.fullmatch(browser['chromium_sha256']) and type(browser['exit_code']) is int, 'unbound Scene browser')
            capture = captured_log(output/'b-scene/output.log')
            require(pins['b-scene/output.log'] == capture['stored_sha256']
                    and pins['b-scene/probe-log-capture.json'] == capture['capture_receipt_sha256'], 'missing Scene driver log')
            reports = [p for p in pins if re.fullmatch(r'b-scene/driver/product-scene-[0-9]{4}-[0-9]{2}-[0-9]{2}T'
                       r'[0-9]{2}-[0-9]{2}-[0-9]{2}\.[0-9]{3}Z-[0-9]{1,12}/report\.json',p)]
            require(len(reports) == 1, 'missing or ambiguous original B Scene report')
            raw = read(reports[0])
            producer = source['inputs'].get('scripts/validation/release_scene_probe.py', {}).get('sha256')
            legacy_image = (producer in SCENE_PROBES_WITHOUT_FAILURE_IMAGE and raw.get('status') == 'FAIL'
                            and reports[0].removesuffix('report.json')+'failure.png' not in pins)
            if not legacy_image:
                try:
                    scene.check_scene_image(raw, output/reports[0], output, pins)
                except scene.ProbeIssue as issue:
                    require(code == 3 and row.get('reason') == 'EXECUTOR_ERROR' and row.get('detail') == issue.code
                            and issue.code in scene.IMAGE_ERRORS and 'scene_failure' not in row
                            and raw.get('source') == 'authenticated_core_yew_webgl'
                            and raw.get('status') == ('FAIL' if browser['exit_code'] else 'PASS'),
                            'Scene image integrity differs from the recorded outcome')
                    return
            if 'scene_failure' in row:
                try:
                    scene.checked_scene_result(raw,source,candidate,browser['exit_code'],pins[reports[0]])
                except scene.ProbeIssue as exc:
                    fact = getattr(exc,'scene_failure',None)
                    require(fact is not None and scene.public_scene_failure(row['scene_failure']) == fact
                            and row['scene_failure'] == fact and row['detail'] == exc.code and row['reason'] == exc.reason
                            and code == {'PRODUCT_ASSERTION':1,'ENV_REQUIRED':2,'EXECUTOR_ERROR':3}[exc.reason],
                            'original Scene failure differs from the receipt or exit')
                    return fact
                raise ValueError('claimed Scene failure has a passing original')
            if browser['exit_code'] != 0:
                require(producer in UNCLASSIFIED_SCENE_PROBES and code == 1
                        and row['detail'] == 'scene_product_driver_failed' and raw.get('status') == 'FAIL'
                        and raw.get('source') == 'authenticated_core_yew_webgl' and bool(raw.get('error')),
                        'Scene browser exit differs from its original')
                return
            result = scene.scene_result(raw, source, candidate)
    except scene.ProbeIssue as error:
        require(code == 1 and error.reason == 'PRODUCT_ASSERTION' and row.get('detail') == error.code,
                'Scene assertions differ from the recorded outcome')
        return
    except (KeyError, TypeError, IndexError) as error:
        if code == 1 and row.get('detail') == 'scene_product_response_incomplete':
            return
        raise ValueError('missing original Scene product response or renderer record') from error
    require(code == 0 and result == row.get('observation'), 'Scene observations differ from the original product receipts')


def recheck_receipt(case, work, report, code, *, source_root=None):
    """Re-open a completed official simulation assertion without starting a new process or product action."""
    argv = case['argv']
    key = 'scripts/validation/release_simulation.py'
    if not any(arg in (key,'{root}/'+key) for arg in argv):
        return {}
    level = case['level']
    detail = report.get('observation')
    marked = isinstance(detail,dict) and 'scene_failure' in detail
    from release_scene_probe import IMAGE_ERRORS, public_scene_failure
    image_error = (level == 'webgl' and code == 3 and isinstance(detail,dict)
                   and isinstance(detail.get('detail'),str) and detail['detail'] in IMAGE_ERRORS)
    if not marked and code not in (0,1) and not image_error:
        return {}
    if marked:
        require(level == 'webgl' and type(code) is int and code in (1,2,3)
                and public_scene_failure(detail['scene_failure']) is not None, 'invalid Scene failure marker')
    require(level in ('headless','core','webgl') and case['case_id'] == report.get('case_id') == 'sim.'+level
            and argv.count('--layer') == 1 and argv.index('--layer') + 1 < len(argv) and argv[argv.index('--layer')+1] == level
            and report.get('test_type') == 'release_simulation_supplement', 'wrong simulation layer or report type')
    output = Path(work)/'probe'
    root = Path(source_root) if source_root else Path(__file__).resolve().parents[2]
    files = report.get('evidence_files')
    require(isinstance(files,dict) and 2 <= len(files) <= 16, 'missing registered simulation originals')
    def read(name):
        pin = files.get('probe/'+safe_name(name))
        require(isinstance(pin,str) and SHA.fullmatch(pin), 'unregistered simulation original')
        require(file_record(output/name)['sha256'] == pin, 'simulation original digest mismatch')
        return read_json(output/name,pin)[0]
    summary, source = read('public-summary.json'), read('source-inputs.json')
    pins = summary['evidence_sha256']
    require(isinstance(pins,dict) and 'public-summary.json' not in pins
            and files == {'probe/public-summary.json':files['probe/public-summary.json'],
                          **{'probe/'+safe_name(name):pin for name,pin in pins.items()}}
            and all(file_record(output/name)['sha256'] == pin for name,pin in pins.items()), 'simulation evidence inventory mismatch')
    expected_status, reason = (('PASS',None),('FAIL','PRODUCT_ASSERTION'),('NOT_RUN','ENV_REQUIRED'),
                               ('NOT_RUN','EXECUTOR_ERROR'))[code]
    candidate = summary['candidate']
    identity_keys = {'candidate_manifest_sha256','build_report_sha256','executable_sha256','ui_manifest_sha256',
                     'freeze_sha256','case_snapshot_sha256'}
    require(summary.get('schema_version') == 1 and summary.get('kind') == 'simulation_engineering_evidence'
            and summary['run_id'] == report['run_id'] and re.fullmatch(r'[0-9a-f]{32}',summary['run_id'])
            and summary['selected_layers'] == [level] and summary['exit_code'] == code and summary['release_admission'] is False
            and summary['status'] == ('PASS','FAIL','INCOMPLETE','EXECUTOR_ERROR')[code]
            and report['status'] == expected_status and report['reason'] == reason
            and report['cleanup']['confirmed'] is True and set(candidate) == identity_keys
            and all(candidate[k] == report[k] and SHA.fullmatch(candidate[k]) for k in identity_keys), 'unbound simulation summary')
    require(source['git'] == report['git'] and source['git']['dirty'] is False and source['git']['sha'] == summary['source_sha']
            and source['missing'] == [] and digest(source['inputs']) == source['inputs_sha256'] == summary['inputs_sha256']
            and set(source['inputs']) == set(case['input_files']+case['probe_files'])
            and all(hash_file(checked_path(root/name)) == record['sha256'] for name,record in source['inputs'].items()),
            'simulation originals belong to another checkout or input inventory')
    rows = summary['layers']
    require([r['layer'] for r in rows] == list(LAYERS) and all(r['case_id'] == 'sim.'+r['layer'] for r in rows)
            and all(r['status'] == 'NOT_RUN' and r['reason'] == 'NOT_SELECTED' and r['executed'] is False
                    for r in rows if r['layer'] != level), 'invalid simulation six-layer selection')
    row = rows[LAYERS.index(level)]
    expected_observation = {'layer':level,'detail':row.get('detail'),'candidate_executed':summary['candidate_executed'],
                            'release_admission':False}
    if 'scene_failure' in row:
        expected_observation['scene_failure'] = row['scene_failure']
    require(row['executed'] is (code in (0,1)) and (row['status'], row['reason']) == (expected_status,reason)
            and type(summary['candidate_executed']) is bool and detail == expected_observation, 'unwitnessed simulation layer')
    facts = {'simulation_layer_rechecked':level}
    if level == 'headless':
        recheck_headless(root, output, read, summary, row, source)
    else:
        diagnostic = recheck_native(root, output, read, summary, row, source)
        if marked:
            require(diagnostic is not None, 'Scene failure evidence was not rechecked')
            facts['scene_failure_rechecked'] = diagnostic
    return facts


def run(args):
    root, output = args.root.absolute(), Path(os.path.abspath(args.output))
    args.root = root
    checked_path(output.parent, directory=True)
    require(not output.is_relative_to(root) or output.is_relative_to(root/"target"), "keep run output outside source or under target")
    require(not os.path.lexists(output) and not root.is_relative_to(output), "simulation run output must be new")
    if args.report:
        args.report = Path(os.path.abspath(args.report))
        require(args.report.parent == output.parent and not os.path.lexists(args.report) and args.report != output,
                "central report must be a new sibling of the case evidence directory")
    cases = catalog(root)
    selected = list(LAYERS) if args.layer == "all" else [args.layer]
    source = source_state(root, cases, selected, args.expect_source)
    run_id = os.environ.get("AI_TUTOR_ACCEPTANCE_RUN_ID", "") if args.report else uuid.uuid4().hex
    require(re.fullmatch("[0-9a-f]{32}", run_id), "invalid simulation run identity")
    candidate = candidate_binding(args, source, run_id)
    binding = {"schema_version": 1, "run_id": run_id, "source_sha": source["git"]["sha"], "inputs_sha256": source["inputs_sha256"],
               "missing": source["missing"], "candidate": candidate}
    output.mkdir(mode=0o700)
    artifacts, commands, results = {}, [], []
    new_file(output/"source-inputs.json", source)
    artifacts["source-inputs.json"] = hash_file(output/"source-inputs.json")
    for level, case in cases.items():
        entry = {"case_id": case["case_id"], "layer": level, "owner": case["owner"], "status": "NOT_RUN", "reason": "NOT_SELECTED",
                 "executed": False, "missing_contracts": case["requirements"].get("dependencies", [])}
        if level in selected:
            if level not in ("headless","core","webgl"):
                entry.update(reason="DEP_REQUIRED", detail="production_probe_contract_unavailable")
            else:
                try:
                    local_missing = sorted(set(source["missing"]).intersection(case["probe_files"]+case["input_files"]))
                    if local_missing:
                        raise Observation("NOT_RUN", "DEP_REQUIRED", 2, "registered_layer_input_missing")
                    if level == "headless":
                        observed = headless(root, output, source, {**binding, "missing":[]}, artifacts, commands)
                    else:
                        from release_scene_probe import ProbeIssue, run_scene_layer
                        try:
                            observed = run_scene_layer(level, args, output, source, binding, artifacts, commands)
                        except ProbeIssue as issue:
                            if getattr(issue,'scene_failure',None) is not None:
                                entry['scene_failure'] = issue.scene_failure
                            status = "FAIL" if issue.reason == "PRODUCT_ASSERTION" else "NOT_RUN"
                            code = {"PRODUCT_ASSERTION":1, "ENV_REQUIRED":2, "EXECUTOR_ERROR":3}[issue.reason]
                            raise Observation(status, issue.reason, code, issue.code) from issue
                    entry.update(status="PASS", reason=None, executed=True, observation=observed)
                except Observation as caught:
                    entry.update(status=caught.status, reason=caught.reason, executed=caught.status == "FAIL", detail=caught.detail)
                except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
                    entry.update(reason="EXECUTOR_ERROR", detail="invalid_or_incomplete_observation")
        results.append(entry)
    require(source_state(root, cases, selected, args.expect_source) == source
            and candidate_binding(args, source, run_id) == candidate, "source or candidate changed during replay")
    require(all(file_record(output/path)["sha256"] == pin for path, pin in artifacts.items()), "run evidence changed before publication")
    chosen = [row for row in results if row["layer"] in selected]
    code = (3 if any(r["reason"] == "EXECUTOR_ERROR" for r in chosen) else 1 if any(r["status"] == "FAIL" for r in chosen)
            else 2 if any(r["status"] == "NOT_RUN" for r in chosen) else 0)
    ran_candidate = any(c.get("process_image_verified") is True for c in commands)
    scope = "candidate_scene_layers" if ran_candidate else "pm_reference_lab" if selected == ["headless"] else "selected_layers"
    summary = {"schema_version": 1, "kind": "simulation_engineering_evidence", "execution_scope": scope,
               "run_id": run_id, "source_sha": binding["source_sha"], "inputs_sha256": source["inputs_sha256"], "candidate": candidate,
               "candidate_executed": ran_candidate, "release_admission": False, "status": ("PASS", "FAIL", "INCOMPLETE", "EXECUTOR_ERROR")[code],
               "exit_code": code, "selected_layers": selected, "layers": results, "commands": commands, "evidence_sha256": artifacts}
    new_file(output/"public-summary.json", summary)
    if args.report:
        row = chosen[0]
        observed = {"layer":row["layer"], "detail":row.get("detail"), "candidate_executed":ran_candidate, "release_admission":False}
        if "scene_failure" in row:
            observed["scene_failure"] = row["scene_failure"]
        new_file(args.report, {"schema_version": 1, "test_type": "release_simulation_supplement",
                 "run_id": run_id, "case_id": row["case_id"], **candidate, "git": source["git"], "status": row["status"],
                 "reason": row["reason"], "observation": observed,
                 "cleanup": {"confirmed": all(c["cleanup_confirmed"] for c in commands)},
                 "evidence_files": {output.name+"/"+key: pin for key, pin in
                                    {**artifacts, "public-summary.json":hash_file(output/"public-summary.json")}.items()}})
    return summary


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--root", required=True, type=Path)
    cli.add_argument("--output", required=True, type=Path)
    cli.add_argument("--layer", choices=("all", *LAYERS), default="headless")
    cli.add_argument("--expect-source")
    cli.add_argument("--chromium", type=Path, help="Chromium executable for the production Scene webgl layer")
    for arg in ("manifest", "build-report", "report"):
        cli.add_argument("--"+arg, type=Path)
    for arg in ("manifest-sha256", "build-report-sha256"):
        cli.add_argument("--"+arg)
    try:
        result = run(cli.parse_args(argv))
        print(json.dumps({"status": result["status"], "source_sha": result["source_sha"], "exit_code": result["exit_code"]}))
        return result["exit_code"]
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
        print(json.dumps({"status":"NOT_RUN", "reason":"EXECUTOR_ERROR", "exit_code":3}))
        return 3


if __name__ == "__main__":
    sys.exit(main())
