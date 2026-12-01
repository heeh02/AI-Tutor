"""Project the two reviewed B driver failure traces without exporting request bodies or identifiers."""
import itertools
import math
import re

from release_artifacts import ArtifactError, checked_path, read_json

SUITES = {
    'c1_http': ('http_tests::authenticated_http_c1_webgl_renderer', 'c1-http'),
    'product_wave': ('product_voice_wave_reaches_the_core_and_the_visible_renderer', 'product-complete'),
}
ROUTES = {op: '/api/companion/'+suffix for op, suffix in {
    'register':'renderer/register', 'observe':'renderer/observe', 'plan':'motion/plan',
    'claim':'motion/claim', 'receipt':'motion/receipt', 'status':'motion/execution/status',
    'cancel':'motion/execution/cancel'}.items()}
PHASES = set('idle planning planned_only claiming authorized started completed interrupted cancelling '
             'expired_unconfirmed revoked_unconfirmed unconfirmed wave nod left right'.split())
STAGES = set('driver_missing control request permission receipt renderer_frames driver_assertion host_after_browser'.split())
OUTCOMES = {'started', 'completed', 'interrupted', 'rejected'}
COUNTS = ('frame_count', 'gpu_completed_draws', 'long_draw_gaps')
TIMES = ('max_gap_ms', 'last_gap_ms')


def enum(value, allowed):
    return value if isinstance(value, str) and value in allowed else None


def count(value, limit):
    return type(value) is int and 0 <= value <= limit


def frame_projection(value):
    if not isinstance(value, dict):
        return None
    frame = {k: value[k] for k in COUNTS if count(value.get(k), 1000000)}
    for key in TIMES:
        ms = value.get(key)
        if type(ms) in (int, float) and 0 <= ms <= 120000 and math.isfinite(ms):
            frame[key] = ms
    return frame or None


def public_wave_failure(value):
    """Reapply the same value/size allowlist at public export; no raw strings, paths or IDs."""
    if not isinstance(value, dict) or type(value.get('schema_version')) is not int or value['schema_version'] != 1:
        return None
    suites = value.get('suites')
    if not isinstance(suites, list) or not 1 <= len(suites) <= len(SUITES):
        return None
    rows, seen = [], set()
    for item in suites:
        if not isinstance(item, dict):
            return None
        suite, stage = enum(item.get('suite'), SUITES), enum(item.get('stage'), STAGES)
        pin = item.get('report_sha256')
        if not suite or suite in seen or not stage or (pin is not None and
                not (isinstance(pin, str) and re.fullmatch('[0-9a-f]{64}', pin))):
            return None
        seen.add(suite)
        row = {'suite': suite, 'stage': stage, 'report_sha256': pin}
        for key in ('authorized', 'control_disabled'):
            row[key] = item.get(key) if type(item.get(key)) is bool else None
        row['phase'] = enum(item.get('phase'), PHASES)
        for key in ('posts', 'http'):
            data = item.get(key)
            row[key] = None
            if isinstance(data, dict) and len(data) <= 256:
                row[key] = {k:v for k,v in data.items() if isinstance(k, str)
                            and (k in ROUTES if key == 'posts' else
                                 len(k) <= 12 and re.fullmatch(r'(?:register|observe|plan|claim|receipt|status|cancel):[1-5][0-9]{2}', k))
                            and count(v, 256) and v > 0}
        receipts = item.get('receipts')
        row['receipts'] = ([r for r in receipts if enum(r, OUTCOMES)] if
                           isinstance(receipts, list) and len(receipts) <= 64 else None)
        row['frame'] = frame_projection(item.get('frame'))
        rows.append(row)
    return {'schema_version': 1, 'suites': rows}


def directory_for(report):
    return report.parent/(report.stem+'-wave-evidence')


def report_for(directory, suite):
    # Fresh, dedicated suite root only. Do not choose between duplicates or walk a symlink.
    try:
        checked_path(directory, directory=True)
        children = list(itertools.islice(directory.iterdir(), len(SUITES)+1))
        if len(children) > len(SUITES):
            return None
        pattern = re.escape(SUITES[suite][1])+r'-[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}-[0-9]{2}-[0-9]{2}\.[0-9]{3}Z-[0-9]{1,12}'
        matches = [p/'report.json' for p in children if re.fullmatch(pattern, p.name)]
        if len(matches) != 1:
            return None
        path = checked_path(matches[0])
        if path.stat().st_size > 2 * 1024 * 1024:
            return None
        value, pin = read_json(path)
        return path, pin, value
    except (OSError, ArtifactError, RecursionError):
        return None


def project_suite(suite, record, pin):
    if record.get('status') == 'PASS':
        return {'suite':suite, 'stage':'host_after_browser', 'report_sha256':pin}
    trace = record.get('trace')
    row = {'suite': suite, 'stage': 'driver_assertion', 'report_sha256': pin}
    if not isinstance(trace, dict):
        return row
    product = suite == 'product_wave'
    state = trace.get('state') if product else {}
    state = state if isinstance(state, dict) else {}
    row.update(control_disabled=state.get('disabled'), phase=state.get('phase') if product else record.get('running'))
    diagnostics = (state.get('measured') or state.get('current')) if product else trace.get('diagnostics')
    row['frame'] = frame_projection(diagnostics)
    reverse = {v:k for k,v in ROUTES.items()}
    posts = trace.get('requests') if product else None  # c1.calls contains replies, not all POST attempts.
    if isinstance(posts, list) and len(posts) <= 256:
        row['posts'] = {}
        for request in posts:
            if isinstance(request, list) and request and isinstance(request[0], str) and request[0] in reverse:
                op = reverse[request[0]]
                row['posts'][op] = row['posts'].get(op, 0)+1
    replies = trace.get('responses' if product else 'calls')
    gap_interruption = False
    if isinstance(replies, list) and len(replies) <= 256:
        row.update(http={}, receipts=[])
        if not product:
            # Only the latest C1 request can explain this suite's current action; an earlier
            # completed wave must not make a rejected subsequent arm claim look authorized.
            latest = next((r[2] for r in reversed(replies) if isinstance(r,list) and len(r) >= 4
                           and r[0] in ('plan','claim','receipt') and isinstance(r[2],str)), None)
            if latest:
                replies = [r for r in replies if isinstance(r,list) and len(r) >= 4 and
                           (r[0] not in ('plan','claim','receipt','cancel','status') or r[2] == latest)]
        for reply in replies:
            if not isinstance(reply, list) or len(reply) < (3 if product else 4) or not isinstance(reply[0], str):
                continue
            op = reverse.get(reply[0]) if product else enum(reply[0], ROUTES)
            status = reply[1]
            if not op or not count(status, 599) or status < 100:
                continue
            key = op+':'+str(status)
            row['http'][key] = row['http'].get(key, 0)+1
            outcome = reply[2 if product else 3]
            if op == 'claim':
                row['authorized'] = bool(row.get('authorized') or (200 <= status < 300 and outcome == 'authorized'))
            if op == 'receipt' and 200 <= status < 300 and enum(outcome, OUTCOMES):
                row['receipts'].append(outcome)
                gap_interruption |= outcome == 'interrupted' and 'frame_gap' in reply[3:5] and product
    local = state.get('local') if product else trace.get('events')
    if isinstance(local, list) and len(local) <= 64:
        gap_interruption |= any(isinstance(r, list) and len(r) >= 3 and r[1:3] == ['interrupted','frame_gap'] for r in local)
    if gap_interruption:
        row['stage'] = 'renderer_frames'
    elif row.get('authorized') is False:
        row['stage'] = 'permission'
    elif row.get('authorized') is True and (not row.get('receipts') or row['receipts'][-1] != 'completed'):
        row['stage'] = 'receipt'
    elif product and row['control_disabled'] is True and not (row.get('posts') or {}).get('plan'):
        row['stage'] = 'control'
    elif product and 'posts' in row and ((row['posts'].get('plan', 0) == 0) or
            any(row['posts'].get(op, 0) and not any(k.startswith(op+':') for k in row.get('http', {}))
                for op in ('plan','claim','receipt'))):
        row['stage'] = 'request'
    return row


def collect_wave_failure(report, failed):
    """Return a diagnostic and hashes of the private originals. No reruns or result reclassification."""
    results, artifacts = [], {}
    directory = directory_for(report)
    for suite, (suffix, _) in SUITES.items():
        if not any(name == 'server::companion_motion::tests::'+suffix for name in failed):
            continue
        found = report_for(directory, suite)
        row = {'suite': suite, 'stage': 'driver_missing'}
        if found:
            path, pin, record = found
            artifacts[path.relative_to(report.parent).as_posix()] = pin
            if record.get('status') in ('PASS','FAIL','NOT_RUN'):
                row = project_suite(suite, record, pin)
        results.append(row)
    return public_wave_failure({'schema_version':1, 'suites':results}), artifacts
