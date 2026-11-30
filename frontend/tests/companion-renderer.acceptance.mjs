// Run from any directory with Node. Repository sources, Cargo config and lockfiles are read-only.
import { spawnSync } from 'node:child_process';
import { closeSync, existsSync, mkdirSync, openSync, readdirSync, readFileSync, writeFileSync, appendFileSync, renameSync } from 'node:fs';
import { arch, homedir, platform, release } from 'node:os';
import { delimiter, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const root = fileURLToPath(new URL('../../', import.meta.url));
const usage = 'node frontend/tests/companion-renderer.acceptance.mjs --candidate <40-hex-git-SHA> [--suite local|browser|http|product|all] [--dist directory --ui-manifest-sha256 SHA256] [--output directory]';
let options;
try {
  ({ values: options } = parseArgs({ options: { candidate: { type: 'string' }, suite: { type: 'string', default: 'local' },
    dist: { type: 'string' }, 'ui-manifest-sha256': { type: 'string' },
    output: { type: 'string', default: join(root, 'target', 'b-renderer-acceptance') }, help: { type: 'boolean' } } }));
  if (options.help) { console.log(usage); process.exit(0); }
  if (!/^[a-fA-F0-9]{40}$/.test(options.candidate ?? '') || !['local', 'browser', 'http', 'product', 'all'].includes(options.suite) || !options.output
      || Boolean(options.dist) !== Boolean(options['ui-manifest-sha256'])
      || (options.dist && !/^[0-9a-f]{64}$/.test(options['ui-manifest-sha256']))) {
    throw new Error('Invalid candidate SHA, suite or output directory.');
  }
} catch (error) { console.error(error.message + '\n' + usage); process.exit(2); }

function probe(command, args, env = process.env) {
  return spawnSync(command, args, { cwd: root, env, encoding: 'utf8', timeout: 10000, windowsHide: true, killSignal: 'SIGKILL' });
}
const sha = options.candidate.toLowerCase();
const head = probe('git', ['rev-parse', '--verify', 'HEAD']);
const tracked = probe('git', ['status', '--porcelain=v1', '--untracked-files=normal']);
let gate = null;
if (head.status !== 0 || tracked.status !== 0) gate = 'GIT_VERIFICATION_FAILED';
else if (head.stdout.trim() !== sha) gate = 'CANDIDATE_MISMATCH';
else if (tracked.stdout.trim()) gate = 'DIRTY_WORKTREE';

const out = resolve(options.output);
const runId = new Date().toISOString().replaceAll(':', '-') + '-' + process.pid;
const runDir = join(out, runId);
mkdirSync(runDir, { recursive: true });
const env = { ...process.env, CARGO_INCREMENTAL: process.env.CARGO_INCREMENTAL ?? '0',
  CARGO_PROFILE_TEST_DEBUG: process.env.CARGO_PROFILE_TEST_DEBUG ?? '0', CARGO_PROFILE_DEV_DEBUG: process.env.CARGO_PROFILE_DEV_DEBUG ?? '0' };
const targetDir = resolve(process.env.B_RENDERER_CARGO_TARGET || process.env.CARGO_TARGET_DIR || join(root, 'target', 'b-renderer-cargo'));
const report = { run_id: runId, candidate_sha: sha, actual_head: head.stdout?.trim() || null, suite: options.suite,
  preflight: { status: gate ? 'FAIL' : 'PASS', reason: gate, worktree_clean: tracked.status === 0 ? !tracked.stdout.trim() : null,
    changes: tracked.stdout?.trimEnd() || null }, platform: { os: platform(), release: release(), arch: arch(),
    node: process.version, git: probe('git', ['--version']).stdout?.trim() || null, cargo: null, rustc: null },
  cargo_target: targetDir, cases: [], release_acceptance: 'INCOMPLETE',
  dist: options.dist ? { path: resolve(options.dist), manifest_sha256: options['ui-manifest-sha256'] } : null,
  production_route: { status: 'NOT_RUN', reason: 'NOT_SELECTED' },
  windows_release: { status: 'NOT_RUN', reason: 'ENV_REQUIRED', requires: 'Windows release candidate and a configured authorized Omni/DeepSeek provider' } };

let cargo = process.platform === 'win32' ? 'cargo.exe' : 'cargo';
let missingCargo = false;
if (!gate && options.suite !== 'browser') {
  let version = probe(cargo, ['--version']);
  if (version.error?.code === 'ENOENT') {
    const homes = [process.env.CARGO_HOME, join(homedir(), '.cargo')].filter(Boolean);
    const installed = homes.map(home => join(home, 'bin', cargo)).find(path => existsSync(path));
    if (installed) {
      cargo = installed;
      const key = Object.keys(env).find(key => key.toLowerCase() === 'path') ?? 'PATH';
      env[key] = dirname(cargo) + delimiter + (env[key] ?? '');
      version = probe(cargo, ['--version'], env);
    }
  }
  missingCargo = version.error?.code === 'ENOENT';
  report.platform.cargo = version.status === 0 ? version.stdout.trim() : null;
  const rustc = probe(env.RUSTC || 'rustc', ['--version'], env);
  report.platform.rustc = rustc.status === 0 ? rustc.stdout.trim() : null;
}

const node = process.execPath;
const commands = [];
for (const file of readdirSync(join(root, 'frontend/tests')).filter(n => /^(companion-.*|robot-companion)\.test\.mjs$/.test(n)).sort()) {
  commands.push({ id: file.replace('.test.mjs', ''), kind: 'node_test', command: [node, '--test', '--test-reporter=tap', 'frontend/tests/' + file] });
}
commands.push({ id: 'tutor-ui-native', kind: 'cargo_test', command: [cargo, 'test', '--locked', '--offline', '-p', 'tutor-ui', '--target-dir', targetDir] },
  { id: 'tutor-ui-wasm', kind: 'cargo_check', command: [cargo, 'check', '--locked', '--offline', '-p', 'tutor-ui',
    '--target', 'wasm32-unknown-unknown', '--target-dir', targetDir] });
for (const script of ['companion-motion.browser.mjs', 'companion-motion-browser-fixture.js', 'companion-c1-http.browser.mjs',
  'companion-product-wave.browser.mjs', 'companion-webgl-fixture.mjs', 'companion-v12-browser-evidence.mjs', 'companion-v12-c1-faults.mjs', 'companion-v12-product-reentry.mjs']) {
  commands.push({ id: 'syntax-' + script, kind: 'syntax', command: [node, '--check', 'frontend/tests/' + script] });
}
commands.push({ id: 'chromium-synthetic-renderer', kind: 'browser',
  scope: 'Production JS renderer in real Chromium with synthetic local grants and receipts',
  command: [node, 'frontend/tests/companion-motion.browser.mjs'] });
const coreTest = name => [cargo, 'test', '--locked', '--offline', '-p', 'ai-tutor', '--lib', '--target-dir', targetDir,
  name, '--', '--ignored', '--nocapture'];
for (const [suffix, cases] of Object.entries({ actions: 'wave,nod,left,right', recovery: 'register-drop,observe-drop,claim-drop,terminal-drop',
  retirement: 'cancel-drop,started-revoked',
  refusals: 'register-401,claim-409,claim-503,offline,wrong-rig', guard: 'pose-delay,pose-one-ulp,late-cancel' })) {
  commands.push({ id: 'c1-http-' + suffix, group: 'http', kind: 'cargo_test', env: { B_C1_HTTP_CASES: cases },
    command: coreTest('authenticated_http_c1_webgl_renderer') });
}
for (const [key, surface, input, scenario, stale] of [
  ['voice-pointer', 'voice', 'pointer', 'complete', '0'], ['home-keyboard', 'home', 'keyboard', 'complete', '0'],
  ['voice-stale', 'voice', 'keyboard', 'complete', '1'], ['reduced-motion', 'voice', 'keyboard', 'reduced-motion', '0'],
  ['activity-change', 'home', 'pointer', 'activity-change', '0'], ['record-start', 'voice', 'keyboard', 'record-start', '0'],
  ['reenter-planning', 'home', 'keyboard', 'reenter-planning', '0'], ['reenter-claimed', 'voice', 'keyboard', 'reenter-claimed', '0'],
]) commands.push({ id: 'product-' + key, group: 'product', kind: 'cargo_test', env: { B_PRODUCT_WAVE_PAGE: surface,
  B_PRODUCT_WAVE_INPUT: input, B_PRODUCT_WAVE_SCENARIO: scenario, B_PRODUCT_WAVE_STALE_STATE: stale },
  command: coreTest('product_voice_wave_reaches_the_core_and_the_visible_renderer') });

function testCounts(type, output) {
  if (type === 'node_test') {
    const counts = Object.fromEntries([...output.matchAll(/^# (tests|pass|fail|skipped|cancelled|todo) (\d+)\s*$/gm)].map(m => [m[1], Number(m[2])]));
    return Object.hasOwn(counts, 'tests') ? counts : null;
  }
  if (type === 'cargo_test') {
    const summaries = [...output.matchAll(/^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out/gm)];
    if (!summaries.length) return null;
    const counts = { pass: 0, fail: 0, ignored: 0, measured: 0, filtered: 0 };
    for (const summary of summaries) Object.keys(counts).forEach((key, i) => { counts[key] += Number(summary[i + 1]); });
    return counts;
  }
  return null;
}

function missingBuildInput(kind, output) {
  if (kind === 'cargo_check' && /can't find crate for `(?:core|std)`/.test(output)
      && /wasm32-unknown-unknown.+target may not be installed/.test(output)) return 'Missing wasm32-unknown-unknown standard library';
  if (/attempting to make an HTTP request, but --offline was specified/.test(output)) return 'Cargo offline cache lacks a required dependency';
  if (/no default is configured|no default toolchain configured|toolchain '[^']+' is not installed/.test(output)) return 'Rust toolchain unavailable';
  if (/error: linker `[^`]+` not found/.test(output)) return 'Configured native linker unavailable';
  return null;
}

for (const item of commands) {
  const group = item.group ?? (item.kind === 'browser' ? 'browser' : 'local');
  const needsDist = group === 'http' || group === 'product';
  const selected = options.suite === 'all' || options.suite === group;
  const isCargo = item.kind.startsWith('cargo_');
  const log = item.id + '.log';
  const logPath = join(runDir, log);
  const c = { ...item, group, selected, log, status: 'NOT_RUN', reason: null, executed: false, exit_code: null, signal: null };
  report.cases.push(c);
  writeFileSync(logPath, JSON.stringify({ cwd: root, command: item.command, candidate_sha: sha }) + '\n');
  if (!selected) c.reason = 'NOT_SELECTED';
  else if (gate) c.reason = gate;
  else if (needsDist && !report.dist) { c.reason = 'WAIT_DEP'; c.detail = 'Pass --dist and --ui-manifest-sha256 for this build'; }
  else if (isCargo && missingCargo) { c.reason = 'ENV_REQUIRED'; c.detail = 'Cargo executable was absent from PATH and user Cargo locations'; }
  else {
    c.timeout_ms = item.kind === 'browser' ? 600000 : isCargo ? 180000 : 60000;
    const started = Date.now();
    const fd = openSync(logPath, 'a');
    let child;
    const browserDir = join(runDir, 'browser');
    try {
      const childEnv = { ...env, ...item.env };
      if (group === 'browser') {
        delete childEnv.B_RENDERER_CASES;
        childEnv.B_RENDERER_EVIDENCE_DIR = browserDir;
        delete childEnv.AI_TUTOR_TEST_WEB_DIST; delete childEnv.B_RENDERER_CANDIDATE; delete childEnv.B_RENDERER_UI_MANIFEST_SHA256;
      }
      if (needsDist || (group === 'browser' && report.dist)) Object.assign(childEnv, { AI_TUTOR_TEST_WEB_DIST: report.dist.path,
        B_RENDERER_CANDIDATE: sha, B_RENDERER_UI_MANIFEST_SHA256: report.dist.manifest_sha256 });
      if (needsDist) childEnv.B_RENDERER_EVIDENCE_DIR = join(runDir, item.id);
      child = spawnSync(item.command[0], item.command.slice(1), { cwd: root, env: childEnv, stdio: ['ignore', fd, fd],
        timeout: c.timeout_ms, windowsHide: true, killSignal: 'SIGKILL' });
    } finally { closeSync(fd); }
    c.duration_ms = Date.now() - started;
    c.executed = Boolean(child.pid);
    c.exit_code = child.status;
    c.signal = child.signal;
    c.status = child.status === 0 && !child.error ? 'PASS' : 'FAIL';
    if (c.status === 'FAIL') c.reason = child.error?.code ?? (child.signal ? 'SIGNAL' : 'NONZERO_EXIT');
    if (child.error) c.detail = child.error.message;
    const output = readFileSync(logPath, 'utf8');
    if (isCargo && c.status === 'FAIL' && child.status !== null) {
      const required = missingBuildInput(item.kind, output);
      if (required) { c.status = 'NOT_RUN'; c.reason = 'ENV_REQUIRED'; c.detail = required; }
    }
    if (item.kind === 'node_test' || item.kind === 'cargo_test') {
      c.tests = testCounts(item.kind, output);
      if (c.status === 'PASS' && (!c.tests || !c.tests.pass)) { c.status = 'FAIL'; c.reason = 'NO_PASSING_TESTS_REPORTED'; }
    }
    if (needsDist && c.executed) {
      try {
        const dir = join(runDir, item.id);
        const runs = readdirSync(dir);
        if (runs.length !== 1) throw Error('Expected exactly one child browser report');
        c.browser_report = join(item.id, runs[0], 'report.json');
        const b = JSON.parse(readFileSync(join(runDir, c.browser_report), 'utf8'));
        c.scenarios = group === 'http' ? b.cases.map(({ name, status, reason, error }) => ({ name, status, reason, error }))
          : [{ name: b.scenario, status: b.status, error: b.error?.split('\n')[0] }];
        if (group === 'http' && JSON.stringify(b.cases.map(s => s.name)) !== JSON.stringify(item.env.B_C1_HTTP_CASES.split(','))) {
          throw Error('Incorrect C1 case set');
        }
        if (b.status === 'NOT_RUN' && b.reason === 'ENV_REQUIRED' && c.scenarios.every(s => s.status === 'NOT_RUN')) {
          c.status = 'NOT_RUN'; c.reason = 'ENV_REQUIRED'; c.detail = b.error?.split('\n')[0];
        }
        if (c.status === 'PASS' && (b.status !== 'PASS' || b.assets?.mode !== 'pinned_dist' || b.assets.git.sha !== sha
            || b.assets.manifest_sha256 !== report.dist.manifest_sha256 || !b.webgl?.version || c.scenarios.some(s => s.status !== 'PASS'))) {
          throw Error('Missing candidate browser evidence');
        }
      } catch (error) {
        c.evidence_error = error.message;
        if (c.status === 'PASS') { c.status = 'FAIL'; c.reason = 'INVALID_CANDIDATE_BROWSER_EVIDENCE'; }
      }
    }
    if (group === 'browser') {
      c.browser_report = 'browser/report.json';
      try {
        const b = JSON.parse(readFileSync(join(browserDir, 'report.json'), 'utf8'));
        c.scenarios = b.cases.map(({ name, status, reason }) => ({ name, status, reason: reason ?? null }));
        if (child.status === 0 && b.status !== 'PASS') { c.status = 'FAIL'; c.reason = 'BROWSER_REPORT_MISMATCH'; }
        if (child.status !== null && child.status !== 0 && ['INCOMPLETE', 'NOT_RUN'].includes(b.status)
            && c.scenarios.some(s => s.status === 'NOT_RUN')
            && c.scenarios.every(s => s.status === 'PASS' || (s.status === 'NOT_RUN' && s.reason === 'ENV_REQUIRED'))) {
          c.status = 'NOT_RUN'; c.reason = 'ENV_REQUIRED';
        }
      } catch { c.status = 'FAIL'; c.reason = 'MISSING_OR_INVALID_BROWSER_REPORT'; }
    }
  }
  appendFileSync(logPath, '\n' + JSON.stringify({ status: c.status, reason: c.reason, exit_code: c.exit_code, signal: c.signal }) + '\n');
  console.log(c.status, c.id, c.reason ?? '');
}
const selected = report.cases.filter(c => c.selected);
const product = selected.filter(c => c.group === 'product');
if (product.length) report.production_route = { status: product.every(c => c.status === 'PASS') ? 'PASS'
  : product.some(c => c.status === 'FAIL') ? 'FAIL' : 'INCOMPLETE', cases: product.map(c => [c.id, c.status, c.reason]) };
report.test_totals = {};
for (const kind of ['node_test', 'cargo_test']) {
  const totals = {};
  for (const c of selected.filter(c => c.kind === kind && c.tests)) {
    for (const [key, count] of Object.entries(c.tests)) totals[key] = (totals[key] ?? 0) + count;
  }
  report.test_totals[kind] = Object.keys(totals).length ? totals : null;
}
report.status = gate || selected.some(c => c.status === 'FAIL') ? 'FAIL'
  : selected.every(c => c.status === 'PASS') ? 'PASS' : 'INCOMPLETE';
report.finished_at = new Date().toISOString();
const json = JSON.stringify(report, null, 2) + '\n';
writeFileSync(join(runDir, 'report.json'), json);
const latest = join(out, runId + '.latest.json');
writeFileSync(latest, json);
renameSync(latest, join(out, 'report.json'));
console.log(JSON.stringify({ status: report.status, release_acceptance: report.release_acceptance, candidate_sha: sha,
  test_totals: report.test_totals, report: join(runDir, 'report.json') }));
if (report.status !== 'PASS') process.exitCode = gate ? 2 : 1;
