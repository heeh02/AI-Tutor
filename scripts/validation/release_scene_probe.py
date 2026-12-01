"""Exercise the pinned production Core and B's actual Yew scene driver on a disposable simulator."""
import math
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile
from types import SimpleNamespace

from c_probe_common import ProbeError as ProvenanceError
from c_release_provenance import verified_client
from release_acceptance import digest, launch, new_file
from release_artifacts import checked_path, hash_file, read_json, verify_candidate
from release_browser_smoke import ProbeIssue, owned_server
from release_evidence import captured_log, file_record
from release_http_smoke import HttpClient, SmokeFailure

FIXTURE = 'docs/workstreams/A_SIM_FIXTURES/s1_scenes_v1.json'
DRIVERS = tuple('frontend/tests/'+f for f in ('companion-scene-product.browser.mjs',
                'companion-v12-browser-evidence.mjs','companion-webgl-fixture.mjs'))
MODES = ('direct','moved','detour','blocked','stop')
FAILURE_CATEGORIES = {'scene_driver_setup_failed':'EXECUTOR_ERROR','scene_driver_runtime_unavailable':'ENV_REQUIRED',
                      'scene_driver_product_assertion':'PRODUCT_ASSERTION','scene_driver_unclassified_failure':'EXECUTOR_ERROR',
                      'scene_recheck_assertion':'PRODUCT_ASSERTION'}
# Reviewed B entry point with LF and CRLF working copies. Unknown revisions can still run and pass.
# A stack location alone cannot turn an unreviewed driver change into a product failure.
REVIEWED_MAIN = {'643ebafe96955d7ec80d568e87ba6ca32109b7aece024afd91988c9c56c93d1e',
                 '0f51c53bc477b8fcd958caff179b0f08fe7a591e0defebd43058a5df079d58fc'}
PRODUCT_WAITS = {48,49,51,55,58,90,92,93,95,141,142}
PRODUCT_ASSERTIONS = {70,71,102,103,108,109,111,116,125,126,127,128,130,131,132,133,135,137,140,143,
                      145,146,147,148,149,150,151,153,159,160}
DETOUR_ASSERTIONS = {108,109,111}
IMAGE_ERRORS = {'scene_image_receipt_missing','scene_image_digest_mismatch','scene_image_unreadable'}


def public_scene_failure(value):
    fields = {'schema_version','category','code','driver_exit_code','report_sha256','driver_lines','completed_cases','last_case'}
    if not isinstance(value,dict) or set(value) != fields:
        return None
    code, lines, completed, last = (value[k] for k in ('code','driver_lines','completed_cases','last_case'))
    if not (type(value['schema_version']) is int and value['schema_version'] == 1 and isinstance(code,str) and code in FAILURE_CATEGORIES
            and value['category'] == FAILURE_CATEGORIES[code] and type(value['driver_exit_code']) is int
            and isinstance(value['report_sha256'],str) and re.fullmatch(r'[0-9a-f]{64}',value['report_sha256'])
            and isinstance(lines,list) and len(lines) <= 8 and all(type(n) is int and 1 <= n <= 10000 for n in lines)
            and len(set(lines)) == len(lines) and isinstance(completed,list) and completed == [mode for mode in MODES if mode in completed]
            and (last is None or last in MODES) and (not completed or last is not None and MODES.index(last) >= MODES.index(completed[-1]))):
        return None
    if code == 'scene_driver_product_assertion' and (not lines or value['driver_exit_code'] == 0):
        return None
    if code == 'scene_recheck_assertion' and value['driver_exit_code'] != 0:
        return None
    return {**value,'driver_lines':list(lines),'completed_cases':list(completed)}


def scene_identity_matches(raw, source, candidate):
    assets, inputs = raw.get('assets'), raw.get('inputs')
    return (isinstance(assets,dict) and isinstance(inputs,dict) and assets.get('git') == source['git']
            and assets.get('mode') == 'pinned_dist' and assets.get('manifest_sha256') == candidate['ui_manifest_sha256']
            and inputs.get('driver_sha256') == {Path(n).name:source['inputs'][n]['sha256'] for n in DRIVERS})


def root_position(point):
    coords = (point.get('x'), point.get('z')) if isinstance(point, dict) else ()
    integrity(len(coords) == 2 and all(type(n) in (int, float) and abs(n) <= sys.float_info.max for n in coords),
              'scene_root_coordinates_missing')
    return tuple(float(n) for n in coords)


def scene_radius_matches(radius):
    return type(radius) in (float, int) and 0 < radius < 2 and abs(radius - 1.0135693293413723) < 1e-12


def detour_failure_line(row):
    """Replay the three ordered detour assertions from B's sampled roots, footprint and endpoints."""
    before, after, frames = row.get('before'), row.get('after'), row.get('root_frames')
    integrity(isinstance(before, dict) and isinstance(after, dict) and isinstance(frames, list)
              and 0 < len(frames) < 1800
              and all(isinstance(p, dict) and p.get('same') is True for p in frames), 'scene_detour_samples_missing')
    radius = before.get('radius')
    integrity(scene_radius_matches(radius), 'scene_detour_footprint_missing')
    points = [root_position(p) for p in frames]
    start_x, start_z = root_position(before.get('root'))
    end_x, end_z = root_position(after.get('root'))

    def post_distance(x, z):
        return math.hypot(max(0, abs(x) - 0.025), max(0, abs(z - 1.46) - 0.025))

    if min(post_distance(x, z) for x, z in points) <= radius:
        return 108
    if min(z for x, z in points) >= 0.55:
        return 109
    if all(post_distance(start_x + (end_x - start_x) * i / 100, start_z + (end_z - start_z) * i / 100) > radius
           for i in range(101)):
        return 111
    return None


def moved_target_displaced(cases):
    direct_x, direct_z = root_position(cases[0]['after']['root'])
    moved_x, moved_z = root_position(cases[1]['after']['root'])
    return math.hypot(direct_x - moved_x, direct_z - moved_z) > 0.1


def checked_scene_result(raw, source, candidate, driver_exit, pin):
    """Share the exact retained-report interpretation between production, audit and export."""
    integrity(isinstance(raw,dict) and raw.get('source') == 'authenticated_core_yew_webgl'
              and raw.get('status') == ('FAIL' if driver_exit else 'PASS'), 'scene_driver_report_mismatch')
    error = raw.get('error')
    error = error[:16384] if isinstance(error,str) else ''
    first = error.partition('\n')[0]
    # Only actual JS stack frames in the registered main file, excluding quoted messages and other files.
    lines = []
    for frame in error.replace('\\','/').splitlines()[1:]:
        found = re.fullmatch(r'\s+at [^\r\n]*/frontend/tests/companion-scene-product\.browser\.mjs:([0-9]{1,5}):[0-9]+\)?\s*',frame)
        if found and 1 <= (line := int(found.group(1))) <= 10000 and line not in lines and len(lines) < 8:
            lines.append(line)
    cases = raw.get('cases')
    modes, completed = [], []
    if isinstance(cases,list) and len(cases) <= len(MODES):
        for i, row in enumerate(cases):
            if (len(completed) != i or not isinstance(row,dict) or row.get('mode') != MODES[i]
                    or row.get('status') not in ('PASS','FAIL')):
                break
            modes.append(MODES[i])
            if row['status'] == 'PASS':
                completed.append(MODES[i])
    bound = scene_identity_matches(raw,source,candidate)
    if not driver_exit:
        try:
            return scene_result(raw,source,candidate)
        except ProbeIssue as exc:
            code = {'PRODUCT_ASSERTION':'scene_recheck_assertion','ENV_REQUIRED':'scene_driver_runtime_unavailable',
                    'EXECUTOR_ERROR':'scene_driver_setup_failed'}[exc.reason]
        except (KeyError,TypeError,IndexError,AttributeError):
            code = 'scene_driver_unclassified_failure'
    elif (bound and not raw.get('browser') and any(msg in error[:4096] for msg in (
            "Executable doesn't exist",'error while loading shared libraries','Missing X server'))):
        code = 'scene_driver_runtime_unavailable'
    elif (not bound or not raw.get('browser') or any(msg in first.lower() for msg in (
            'targetclosed','has been closed','target crashed','page crashed','eexist','enoent','eacces','err_module_not_found'))):
        code = 'scene_driver_setup_failed'
    else:
        reviewed = source['inputs'][DRIVERS[0]]['sha256'] in REVIEWED_MAIN
        product = (lines and ((lines[0] in PRODUCT_ASSERTIONS and first.startswith('AssertionError [ERR_ASSERTION]'))
                   or (lines[0] in PRODUCT_WAITS and re.match(r'^(?:locator|page)\.[A-Za-z]+: Timeout [0-9]+ms exceeded\.?$',first))))
        proved = (reviewed and product and isinstance(raw.get('browser'),str) and bool(raw['browser'])
                  and isinstance(raw.get('responses'),list) and isinstance(cases,list) and len(modes) == len(cases))
        if proved and lines[0] in DETOUR_ASSERTIONS | {159}:
            try:
                if lines[0] == 159:
                    proved = completed == list(MODES) and not moved_target_displaced(cases)
                else:
                    proved = (modes == ['direct','moved','detour'] and completed == ['direct','moved']
                              and detour_failure_line(cases[-1]) == lines[0])
            except (ProbeIssue, KeyError, TypeError, IndexError):
                proved = False
        code = 'scene_driver_product_assertion' if proved else 'scene_driver_unclassified_failure'
    fact = {'schema_version':1,'category':FAILURE_CATEGORIES[code],'code':code,'driver_exit_code':driver_exit,
            'report_sha256':pin,'driver_lines':lines,'completed_cases':completed,'last_case':modes[-1] if modes else None}
    integrity(public_scene_failure(fact) is not None,'scene_invalid_failure_projection')
    issue = ProbeIssue(fact['category'],code)
    issue.scene_failure = fact
    raise issue


def assertion(ok, why):
    if not ok:
        raise ProbeIssue('PRODUCT_ASSERTION', why)


def integrity(ok, why):
    if not ok:
        raise ProbeIssue('EXECUTOR_ERROR', why)


def core_contract(client, identity, root, records):
    # This peer supplies one synthetic scene observation. It never presents a renderer completion.
    def response_field(reply, *keys):
        for key in keys:
            assertion(isinstance(reply, dict) and key in reply, 'scene_product_response_incomplete')
            reply = reply[key]
        return reply

    def call(op, data, *, reject=None):
        status, result = client.request('POST','/api/companion/'+op,data)
        records.append({'operation':op, 'request_sha256':digest(data), 'http':status, 'reply':result})
        if reject:
            assertion(status in (400,409) and isinstance(result, dict) and result.get('detail') == reject,
                      'scene_wrong_owner_not_rejected')
        else:
            assertion(status == 200 and isinstance(result, dict), 'scene_core_http_rejected')
        return result
    vectors = read_json(root/FIXTURE)[0]
    status, state = client.request('GET','/api/state')
    # Retain exactly the state fields consumed here, never the full session or provider state.
    state = state if isinstance(state,dict) else {}
    capabilities, session = state.get('capabilities'), state.get('session')
    capability = capabilities.get('companion_scene') if isinstance(capabilities,dict) else None
    expected_capability = {'available':True,'contract_version':'companion_scene_task_v1','backend_id':'kinematic_v1',
                           'snapshot_version':'companion_scene_snapshot_room_v1','virtual_only':True,'actuator_execution':False}
    state = {'capabilities':{'companion_scene':{k:capability.get(k) for k in expected_capability}
                             if isinstance(capability,dict) else None},
             'session':{'activity_id':session.get('activity_id') if isinstance(session,dict) else None}}
    records.append({'operation':'state','http':status,'reply':state,'expected_identity':identity})
    assertion(status == 200 and isinstance(state['capabilities']['companion_scene'],dict)
              and isinstance(state['session']['activity_id'],str), 'scene_capability_mismatch')
    capability = state['capabilities']['companion_scene']
    assertion(capability == expected_capability, 'scene_capability_mismatch')
    registered = call('renderer/register', {'contract_version':'companion_motion_c1_v2','expected_identity':identity,
          'renderer_instance_id':'release-scene-peer','rig':{'rig_id':'xiaoyu_lite','rig_version':'upper_limb_v1',
          'named_actions':['wave'],'keyframes':{'kind':'single_arm_v1','sides':['left']}}})
    assertion(registered.get('identity') == identity and response_field(registered,'renderer','renderer_instance_id') == 'release-scene-peer',
              'scene_renderer_mismatch')
    fixture = vectors['task']
    owner = {'protocol_version':fixture['protocol_version'], 'expected_identity':identity, 'renderer':registered['renderer'],
             'scope':{'activity_id':state['session']['activity_id']}, 'backend':fixture['backend']}
    task = {**owner,'task_id':'release-scene-step'}
    binding = call('scene/bind',owner)
    assertion(response_field(binding,'scope') == owner['scope'] and response_field(binding,'backend') == owner['backend'],
              'scene_binding_mismatch')
    proposal = {**task,'goal':fixture['goal']}
    queued = call('scene/create',proposal)
    assertion(response_field(queued,'status') == 'queued' and response_field(queued,'task_id') == task['task_id'],
              'scene_create_unconfirmed')
    # A stale generation and a foreign activity cannot acquire a valid task's step.
    call('scene/claim', {**task,'expected_identity':{**identity,'generation':identity['generation']+1}},
         reject='motion_identity_mismatch')
    call('scene/claim', {**task,'scope':{'activity_id':'different-activity'}}, reject='scene_activity_mismatch')
    call('scene/observe',{**owner,'snapshot':vectors['scenes']['clear']})
    first = call('scene/claim',task)
    same = call('scene/claim',task)
    read = call('scene/status',task)
    step = response_field(first,'step','step_id')
    assertion(isinstance(step,str) and step and response_field(first,'step','kind') == 'approach_entity'
              and all(response_field(v,'step','step_id') == step and response_field(v,'steps_issued') == 1
                      and response_field(v,'completed_prefix') == []
                      for v in (first,same,read)), 'scene_claim_replayed_as_another_step')
    stopped = call('scene/cancel',task)
    call('scene/finish',{**task,'step_id':step},reject='scene_task_terminal')
    final = call('scene/status',task)
    assertion(all(response_field(v,'status') == 'cancelled' and response_field(v,'steps_issued') == 1
                  and response_field(v,'step') is None and response_field(v,'completed_prefix') == []
                  and response_field(v,'unconfirmed_step','step_id') == step and response_field(v,'actuator_execution') is False
                  for v in (stopped,final)), 'scene_unconfirmed_step_revived')
    return {'substitution':'synthetic_renderer_observation','stale_generation_rejected':True,
            'foreign_activity_rejected':True,'late_step_rejected':True,'steps_issued':1,'completed_steps':0, 'final_status':'cancelled'}


def replay_core(root, records):
    """Consume the actual recorded HTTP replies using the live contract's same requests and assertions."""
    integrity(isinstance(records,list) and 0 < len(records) <= 13, 'scene_core_originals_missing')
    consumed = []
    class RecordedPeer:
        def request(self, method, path, data=None):
            position = len(consumed)
            integrity(position < len(records), 'scene_core_operation_missing')
            row = records[position]
            integrity(isinstance(row,dict) and type(row.get('http')) is int and 100 <= row['http'] <= 599
                      and 'reply' in row, 'scene_core_originals_missing')
            op = 'state' if (method,path) == ('GET','/api/state') else path.removeprefix('/api/companion/')
            integrity(row.get('operation') == op and (op == 'state' or
                      (method == 'POST' and row.get('request_sha256') == digest(data))), 'scene_core_operation_changed')
            return row['http'],row['reply']
    try:
        observed = core_contract(RecordedPeer(),records[0]['expected_identity'],root,consumed)
    finally:
        integrity(consumed == records,'scene_core_originals_differ')
    return observed


def scene_result(raw, source, candidate):
    """Independently check the retained B report before a zero process exit can earn this layer."""
    integrity(raw.get('source') == 'authenticated_core_yew_webgl' and scene_identity_matches(raw,source,candidate),
              'scene_driver_or_ui_mismatch')
    cases = raw.get('cases')
    assertion(raw.get('status') == 'PASS' and raw.get('errors') == [] and isinstance(cases,list)
              and [row.get('mode') for row in cases] == list(MODES), 'scene_five_cases_missing')
    replies = raw.get('responses')
    assertion(isinstance(replies,list) and 0 < len(replies) <= 2048, 'scene_http_receipts_missing')
    summaries = []
    for row in cases:
        mode = row['mode']
        core, before, after, frames = row['core'], row['before'], row['after'], row['root_frames']
        assertion(row['status'] == 'PASS' and before['canvases'] == after['canvases'] == 1 and before['world'] == after['world']
                  and scene_radius_matches(before['radius'])
                  and 0 < len(frames) < 1800 and all(f['same'] is True for f in frames)
                  and core['virtual_only'] is True and core['actuator_execution'] is False, 'scene_renderer_or_frame_evidence')
        prefix = core['completed_prefix']
        if mode in ('direct','moved','detour'):
            if mode == 'detour':
                assertion(detour_failure_line(row) is None, 'scene_detour_path_unconfirmed')
            assertion(row['outcome'] == core['status'] == 'completed' and before['progress'] < after['progress']
                      and after['last_draw']['source'] == 'webgl_gpu_completed' and core['verified_effects']['arrived'] is True
                      and core['verified_effects']['facing'] is True and len(prefix) >= 2
                      and len({p['step_id'] for p in prefix}) == len(prefix) == core['steps_issued']
                      and prefix[-1]['source'] == 'c1_renderer_completed' and prefix[-1]['c1_receipt_seq'] == 2,
                      'scene_confirmed_step_missing')
            execution = prefix[-1]['c1_execution_id']
            receipts = [r['value'] for r in replies if r.get('path') == '/api/companion/motion/receipt'
                        and r.get('code') == 200 and isinstance(r.get('value'),dict) and r['value'].get('execution_id') == execution]
            assertion([(r.get('receipt_seq'),r.get('status')) for r in receipts] == [(1,'started'),(2,'completed')]
                      and all(r.get('source') == 'browser_renderer_report' and r.get('actuator_execution') is False for r in receipts),
                      'scene_c1_receipt_pair_missing')
        elif mode == 'blocked':
            assertion(row['outcome'] == core['status'] == 'blocked' and core['reason'] == 'scene_path_blocked'
                      and before['root'] == after['root'] and before['progress'] == after['progress'] and prefix == [],
                      'blocked_scene_advanced')
        else:
            assertion(row['outcome'] in ('cancelled','unknown') and core['status'] in ('cancelled','unknown')
                      and prefix == [], 'stopped_scene_incorrect')
        summaries.append({'mode':mode,'outcome':row['outcome'],'frame_count':len(frames),'completed_steps':len(prefix)})
    assertion(moved_target_displaced(cases), 'scene_moved_target_endpoint_unchanged')
    if raw.get('webgl',{}).get('classification') != 'software':
        raise ProbeIssue('ENV_REQUIRED','scene_requested_software_renderer_unavailable')
    return {'substitution':'none','cases':summaries,'backend':'software'}


def check_scene_image(raw, report_path, output, pins, *, register=False):
    """Only the fixed B filename for the reported outcome can supply a screenshot."""
    failed = raw.get('status') == 'FAIL'
    name = 'failure.png' if failed else 'terminal.png'
    path = report_path.with_name(name)
    key = path.relative_to(output).as_posix()
    if failed and 'screenshot' not in raw and 'screenshot_sha256' not in raw and not os.path.lexists(path):
        # B cannot capture a page that was never opened or has already crashed.
        integrity(key not in pins, 'scene_image_receipt_missing')
        return
    try:
        image = file_record(path)
    except FileNotFoundError as error:
        raise ProbeIssue('EXECUTOR_ERROR', 'scene_image_receipt_missing') from error
    except (OSError, ValueError) as error:
        raise ProbeIssue('EXECUTOR_ERROR', 'scene_image_unreadable') from error
    if register:
        # Preserve the bytes actually read even when they contradict B's receipt.
        pins[key] = image['sha256']
    elif pins.get(key) != image['sha256']:
        raise ValueError('Scene image differs from its registered original')
    declared = raw.get('screenshot_sha256')
    integrity(raw.get('screenshot') == name and isinstance(declared, dict) and set(declared) == {name}
              and isinstance(declared[name], str) and re.fullmatch(r'[a-f0-9]{64}', declared[name]),
              'scene_image_receipt_missing')
    integrity(image['bytes'] > 0 and image['sha256'] == declared[name], 'scene_image_digest_mismatch')


def scene_browser(args, fixture, output, source, candidate, origin, artifacts, commands):
    node = checked_path(Path(shutil.which('node')).resolve())
    binary = checked_path(Path(args.chromium).resolve())
    node_pin, browser_pin = hash_file(node), hash_file(binary)
    evidence = output/'b-scene'
    evidence.mkdir()
    report_root = evidence/'driver'
    log = evidence/'output.log'
    # The manifest is resolved in the invoking process. Node runs in the source checkout.
    ui = args.manifest.absolute().parent/'ui'
    env = {k:v for k,v in os.environ.items() if not k.startswith(('B_RENDERER_','B_SCENE_','NODE_','AI_TUTOR_'))}
    env.update(AI_TUTOR_SCENE_TEST_SERVER_FILE=str(fixture/'runtime/server.json'),
               B_RENDERER_CANDIDATE=source['git']['sha'],B_RENDERER_UI_MANIFEST_SHA256=candidate['ui_manifest_sha256'],
               B_SCENE_PRODUCT_CASES=','.join(MODES),B_RENDERER_EVIDENCE_DIR=str(report_root),
               B_RENDERER_WEBGL_BACKEND='software',B_RENDERER_CHROMIUM_EXECUTABLE=str(binary))
    code, cleanup, error = launch([str(node),str(args.root/DRIVERS[0]),origin,str(ui),str(fixture/'frontend/dist')],
                                  args.root, env, 180, log)
    capture = captured_log(log)
    artifacts['b-scene/output.log'] = capture['stored_sha256']
    artifacts['b-scene/probe-log-capture.json'] = capture['capture_receipt_sha256']
    commands.append({'operation':'scene-browser','node_sha256':node_pin,'chromium_sha256':browser_pin,'exit_code':code,
                     'cleanup_confirmed':cleanup['confirmed'] and not cleanup['forced']})
    integrity(not error and commands[-1]['cleanup_confirmed'] and hash_file(node) == node_pin and hash_file(binary) == browser_pin,
              'scene_driver_cleanup_or_binary_changed')
    files = list(report_root.glob('product-scene-*/report.json'))
    integrity(len(files) == 1 and 0 < file_record(files[0])['bytes'] <= 8*1024*1024,'scene_driver_report_missing')
    raw, pin = read_json(files[0])
    artifacts[files[0].relative_to(output).as_posix()] = pin
    try:
        result = checked_scene_result(raw,source,candidate,code,pin)
    finally:
        # The report and driver exit are already retained if image integrity also fails.
        check_scene_image(raw, files[0], output, artifacts, register=True)
    verify_candidate(args.root,args.manifest.parent/'bin/ai-tutor.exe',fixture/'frontend/dist',args.manifest,
                     expected_manifest_sha256=args.manifest_sha256)
    return result


def run_scene_layer(level, args, output, source, binding, artifacts, commands):
    candidate = binding['candidate']
    if not candidate:
        raise ProbeIssue('ENV_REQUIRED','pinned_native_bundle_required')
    if os.name != 'nt':
        raise ProbeIssue('ENV_REQUIRED','windows_x64_candidate_host_required')
    if level == 'webgl' and (not shutil.which('node') or not args.chromium or not Path(args.chromium).is_file()):
        raise ProbeIssue('ENV_REQUIRED','node_and_chromium_executable_required')
    exe = checked_path(args.manifest.parent/'bin/ai-tutor.exe')
    expected = candidate['executable_sha256']
    audit = {'cleanup':{}, 'http_samples':[]}
    peer_verified = False
    def matches_peer(record):
        count = record.get('verified_connections')
        return (record.get('candidate_sha256') == expected and record.get('descriptor_pid_port_matched') is True
                and record.get('peer_check') == 'established_server_socket_owner' and type(count) is int and count > 0)

    def witness(process, descriptor, port):
        nonlocal peer_verified
        try:
            bound = verified_client(descriptor,process,exe,expected,port,audit)
            reply = bound.request('scene_owner','/api/state').ok()
            identity = audit.get('observed',{}).get('workstation_provenance',{})
            integrity(isinstance(reply,dict) and isinstance(reply.get('capabilities'),dict) and matches_peer(identity),
                      'scene_core_peer_unconfirmed')
            peer_verified = True
        except ProvenanceError as error:
            raise ProbeIssue('EXECUTOR_ERROR','scene_core_peer_unconfirmed') from error
    records = []
    result = None
    try:
        with tempfile.TemporaryDirectory(prefix='f-release-scene-') as temporary:
            fixture = Path(temporary)
            with owned_server(SimpleNamespace(exe=exe),fixture,audit,on_ready=witness) as (origin,token,identity):
                integrity(peer_verified,'scene_core_peer_unconfirmed')
                if level == 'core':
                    client = HttpClient(audit['owned_port'],token)
                    result = core_contract(client,identity,args.root,records)
                else:
                    result = scene_browser(args,fixture,output,source,candidate,origin,artifacts,commands)
    except ProbeIssue as issue:
        if issue.reason == 'PRODUCT_ASSERTION':
            integrity(peer_verified,'scene_core_peer_unconfirmed')
            integrity(bool(records) if level == 'core' else getattr(issue,'scene_failure',None) is not None,
                      'invalid_or_incomplete_observation')
        raise
    except (SmokeFailure, KeyError, TypeError, IndexError, AttributeError) as error:
        raise ProbeIssue('EXECUTOR_ERROR','invalid_or_incomplete_observation') from error
    finally:
        cleanup = audit['cleanup']
        clean = (not cleanup.get('server_started') or
                 (cleanup.get('shutdown_accepted') is True and cleanup.get('server_exit_code') == 0
                  and cleanup.get('descriptor_removed') and cleanup.get('port_released') and not cleanup.get('forced_stop')))
        witness = audit.get('observed',{}).get('workstation_provenance',{})
        original = {'schema_version':1,'kind':'scene_native_lifecycle','layer':level,'candidate_sha256':expected,
                    'descriptor_pid_port_matched':witness.get('descriptor_pid_port_matched') is True,
                    'peer_check':witness.get('peer_check'),'verified_connections':witness.get('verified_connections',0),
                    'server_started':cleanup.get('server_started') is True,'shutdown_accepted':cleanup.get('shutdown_accepted') is True,
                    'exit_code':cleanup.get('server_exit_code'),'descriptor_removed':cleanup.get('descriptor_removed') is True,
                    'port_released':cleanup.get('port_released') is True,'forced_stop':cleanup.get('forced_stop') is True}
        path = output/'scene-native.json'
        new_file(path,original)
        artifacts[path.name] = hash_file(path)
        commands.append({'operation':'scene-native-'+level,'candidate_sha256':expected,
                         'process_image_verified':matches_peer(witness),
                         'exit_code':cleanup.get('server_exit_code'),'cleanup_confirmed':bool(clean)})
        if records:
            path = output/'core-http.json'
            new_file(path,{'requests':records})
            artifacts[path.name] = hash_file(path)
        integrity(clean,'scene_native_cleanup_unconfirmed')
    return result
