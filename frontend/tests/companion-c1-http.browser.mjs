// Launched by the authenticated_http_c1_webgl_renderer Rust test. The test
// gives this process a disposable simulator and scripts only the model result.
import assert from 'node:assert/strict';
import { cp, copyFile, mkdir, readFile, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromiumLaunchOptions, finishInitialDraw, playwrightPackage, requestedWebglBackend } from './companion-webgl-fixture.mjs';
import { fixtureDpr, inspectDist, probeRequestedWebgl, requireRequestedWebgl, runnerInputs, saveBrowserEvidence, sha256, watchBrowser, webglInfo } from './companion-v12-browser-evidence.mjs';
import { faultCases, installFaultProbe, runFaultCase } from './companion-v12-c1-faults.mjs';
import { installRendererFrameDiagnostics } from './companion-frame-diagnostics.mjs';

const [origin, dist] = process.argv.slice(2);
assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
const frontend = fileURLToPath(new URL('../', import.meta.url));
const policy = JSON.parse(await readFile(join(frontend, 'release_assets.json'), 'utf8'));
const modules = [...new Set([...policy.static, ...policy.renderer_modules.files])].filter(name => name.endsWith('.js'));
const happy = ['wave', 'nod', 'left', 'right'];
const selected = process.env.B_C1_HTTP_CASES?.split(',') ?? happy;
assert.ok(selected.length && new Set(selected).size === selected.length && selected.every(name => [...happy, ...faultCases].includes(name)),
  'Unknown or duplicate B_C1_HTTP_CASES');
const report = { status: 'FAIL', requested_backend: requestedWebglBackend, selected, model: 'scripted', scope: 'Production Core HTTP and real renderer on a test page',
  cases: selected.map(name => ({ name, status: 'NOT_RUN' })) };
const recordCase = (name, result) => Object.assign(report.cases.find(c => c.name === name), result);
const sourceDist = process.env.AI_TUTOR_TEST_WEB_DIST;
await mkdir(dirname(dist), { recursive: true });
const shell = `<!doctype html><meta charset="utf-8"><title>C1 HTTP fixture</title>
<style>ai-tutor-robot { display: block; width: 300px; height: 280px }</style>
<ai-tutor-robot character="robot" mood="idle"></ai-tutor-robot>
<script type="module" src="/assets/robot-companion.js"></script>`;

let browser, page;
try {
  report.stage = 'candidate';
  report.inputs = await runnerInputs(import.meta.url, ['./companion-v12-c1-faults.mjs', './companion-frame-diagnostics.mjs']);
  if (sourceDist) {
    await cp(sourceDist, dist, { recursive: true, force: false, errorOnExist: true });
    report.assets = await inspectDist(dist);
  } else {
    assert.ok(!process.env.B_RENDERER_CANDIDATE && !process.env.B_RENDERER_UI_MANIFEST_SHA256, 'Pinned runs require AI_TUTOR_TEST_WEB_DIST');
    await mkdir(dist);
    const hashes = {};
    for (const name of modules) {
      const dest = join(dist, 'assets', name);
      await mkdir(dirname(dest), { recursive: true });
      await copyFile(join(frontend, name), dest);
      hashes[name] = sha256(await readFile(dest));
    }
    await writeFile(join(dist, 'index.html'), shell);
    report.assets = { mode: 'source_modules', files: modules.length, sha256: hashes };
  }
  const { chromium } = await playwrightPackage();
  try { browser = await chromium.launch(chromiumLaunchOptions); }
  catch (error) { throw Object.assign(Error('Chromium launch unavailable: ' + error), { category: 'ENV_REQUIRED' }); }
  report.browser = browser.version();
  await probeRequestedWebgl(browser, report);
  page = await browser.newPage({ viewport: { width: 500, height: 410 }, deviceScaleFactor: fixtureDpr, reducedMotion: 'no-preference' });
  page.setDefaultTimeout(9000);
  report.network = watchBrowser(page);
  await page.addInitScript(installRendererFrameDiagnostics);
  if (sourceDist) {
    // Authenticate the isolated browser context against Core, then supply only
    // the test document. Every module byte and all API calls use its real HTTP.
    assert.ok((await page.request.get(origin + '/?token=synthetic-motion-token')).ok());
    await page.route(origin + '/__b_c1_test__', route => route.fulfill({ contentType: 'text/html', body: shell }));
    await page.goto(origin + '/__b_c1_test__');
  } else await page.goto(origin + '/?token=synthetic-motion-token');
  report.stage = 'renderer_binding';
  await page.waitForFunction(() => document.querySelector('ai-tutor-robot')?.getMotionBinding?.());
  report.webgl = await webglInfo(page);
  requireRequestedWebgl(report.webgl);
  report.readiness = await page.evaluate(() => document.querySelector('ai-tutor-robot').getRendererDiagnostics?.() ?? null);
  if (!report.readiness) report.legacy_fixture_prewarm = await finishInitialDraw(page);
  await page.evaluate(async () => {
    const { CompanionC1Transport } = await import('/assets/companion-c1-transport.js');
    const { CompanionExecutionBridge } = await import('/assets/companion-execution-bridge.js');
    const robot = document.querySelector('ai-tutor-robot');
    const routes = { register: 'renderer/register', observe: 'renderer/observe', plan: 'motion/plan',
      claim: 'motion/claim', receipt: 'motion/receipt', cancel: 'motion/execution/cancel', status: 'motion/execution/status' };
    const getWorld = async () => {
      const response = await fetch('/api/companion/world');
      if (!response.ok) throw Error('Missing authenticated world');
      return response.json();
    };
    const send = async (op, body, { signal, credentials = 'same-origin' } = {}) => {
      const response = await fetch('/api/companion/' + routes[op], { method: 'POST',
        credentials, cache: 'no-store', signal, headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body) });
      const value = await response.json();
      if (window.c1.calls.length >= 256) throw Error('C1 test call trace exceeded its bound');
      window.c1.calls.push({ op, body, status: response.status, reply: value });
      return { status: response.status, body: value };
    };
    const c1 = window.c1 = { calls: [], events: [], robot, getWorld, send };
    c1.connect = async (version, profile) => {
      const world = await getWorld();
      if (world.identity?.namespace !== 'simulator') throw Error('Requires isolated simulator');
      const predecessor = world.virtual.renderer_binding;
      if (!robot.setMotionProfile(profile)) throw Error('Required rig unavailable');
      const start = performance.now();
      while (!robot.getMotionBinding()) {
        if (performance.now() - start > 12000) throw Error('Selected profile failed to become ready');
        await new Promise(resolve => requestAnimationFrame(resolve));
      }
      // v1 is the frozen advertised wire document. v2 is explicitly selected
      // for interoperability with this reviewed producer, outside the App.
      const contract = version === 'companion_motion_c1_v1'
        ? { version, contract_revision: '1bc9998b301e8b92f8dd75f3c5e967f8395df936' }
        : { version, commit_sha: 'c1280654ff54930105dab51ba35b0c650a84c5ae' };
      c1.contract = contract;
      c1.transport = new CompanionC1Transport({ robot, contract, send: (...args) => c1.send(...args), getPredecessor: () => predecessor });
      c1.bridge = new CompanionExecutionBridge({ robot, contract, transport: c1.transport,
        onEvent: event => c1.events.push(event) });
      const result = c1.bridge.bind(world.identity);
      if (result.status !== 'bound') throw Error('Binding rejected: ' + JSON.stringify(result));
    };
  });
  await page.evaluate(installFaultProbe);
  for (const [version, profile, instructions] of [
    ['companion_motion_c1_v1', 'xiaoyu_wave_v1', ['wave']],
    ['companion_motion_c1_v2', 'xiaoyu_upper_body_v2', ['nod', 'left', 'right']],
  ]) {
    if (!instructions.some(instruction => selected.includes(instruction))) continue;
    report.running = instructions.find(instruction => selected.includes(instruction));
    report.stage = 'renderer_binding';
    await page.evaluate(([v, p]) => c1.connect(v, p), [version, profile]);
    for (const instruction of instructions.filter(name => selected.includes(name))) {
      report.running = instruction;
      const arm = ['left', 'right'].includes(instruction);
      const interrupt = instruction === 'right';
      report.stage = 'gesture_admission';
      const result = await page.evaluate(async ([action, instruction]) => {
        globalThis.__bRendererFrameTrace?.mark('gesture_' + instruction);
        const index = c1.calls.length;
        const result = await c1.bridge.requestMotion({ action, instruction });
        return { ...result, operations: c1.calls.slice(index).map(call => [call.op, call.status, call.reply.detail]) };
      }, [arm ? null : instruction, instruction]);
      assert.equal(result.status, 'accepted', JSON.stringify(result));
      const id = result.request_id;
      report.stage = 'gesture_receipt';
      await page.waitForFunction(id => c1.calls.some(c => c.op === 'receipt'
        && c.reply.request_id === id && c.reply.status === 'started'), id);
      if (interrupt) await page.evaluate(() => c1.bridge.cancel('explicit_cancel'));
      const outcome = interrupt ? 'interrupted' : 'completed';
      await page.waitForFunction(id => c1.calls.some(c => c.op === 'receipt'
        && c.reply.request_id === id && ['completed', 'interrupted'].includes(c.reply.status)), id);
      report.stage = 'core_readback';
      const trace = await page.evaluate(async id => {
        const grant = c1.calls.find(c => c.op === 'claim' && c.body.request_id === id);
        const observation = c1.calls.slice(0, c1.calls.indexOf(grant)).findLast(c => c.op === 'observe');
        const status = await c1.send('status', grant.body);
        const reports = c1.events.filter(e => e.kind === 'receipt' && e.receipt.request_id === id)
          .map(e => [e.receipt.receipt_seq, e.receipt.status, e.receipt.elapsed_ms]);
        return { grant: grant.reply, status, observation, reports, current: c1.robot.getMotionSnapshot().active };
      }, id);
      assert.equal(trace.status.status, 200);
      assert.equal(trace.status.body.status, outcome, JSON.stringify({ instruction, outcome: trace.status.body.status,
        reason: trace.status.body.reason, reports: trace.reports }));
      assert.equal(trace.status.body.source, 'browser_renderer_report');
      assert.equal(trace.status.body.actuator_execution, false);
      assert.equal(trace.current, null);
      assert.deepEqual(trace.reports.map(row => row.slice(0, 2)), [[1, 'started'], [2, outcome]]);
      assert.ok(trace.reports[0][2] > 0);
      if (arm) {
        const measured = trace.observation.body.joint_pose;
        const proof = trace.grant.pose_binding;
        assert.deepEqual(trace.observation.reply.observation.joint_pose, measured);
        assert.equal(proof.side, instruction);
        assert.equal(proof.ownership_epoch, measured.ownership_epoch);
        for (const [joint, angles] of Object.entries(proof.start_angles)) {
          for (const [axis, angle] of Object.entries(angles)) assert.equal(angle, measured.joints[joint].axes[axis]);
        }
      }
      if (interrupt) {
        await page.waitForFunction(id => c1.calls.some(c => c.op === 'cancel' && c.body.request_id === id), id);
        const retry = await page.evaluate(id => c1.send('claim', c1.calls.find(c => c.op === 'claim' && c.body.request_id === id).body), id);
        assert.ok(retry.status >= 400 || retry.body.status !== 'authorized', JSON.stringify(retry));
      }
      recordCase(instruction, { status: 'PASS', version, instruction, outcome, receipt_sequences: trace.reports.map(r => r[0]),
        observation_seq: trace.observation.body.observation_seq, measured_start: arm });
    }
    await page.evaluate(() => c1.bridge.dispose());
    if (version.endsWith('_v1')) {
      await page.waitForFunction(() => c1.calls.some(c => c.op === 'cancel' && c.reply.renderer_retired === true));
    }
  }
  for (const name of selected.filter(name => faultCases.includes(name))) {
    report.running = name;
    recordCase(name, { ...await runFaultCase(page, name), status: 'PASS' });
  }
  delete report.running;
  assert.ok(report.cases.every(row => row.status === 'PASS'));
  assert.deepEqual(report.network.page_errors, []);
  assert.deepEqual(report.network.failed_assets, []);
  for (const name of ['robot-companion.js', 'companion-execution-bridge.js', 'companion-c1-transport.js', 'companion-pose-guard.js']) {
    assert.equal(report.network.assets['/assets/' + name], 200, 'Required real HTTP module missing: ' + name);
  }
  report.status = 'PASS';
  console.log(JSON.stringify({ browser: report.browser, model: report.model, cases: report.cases }));
} catch (error) {
  report.error = String(error.stack ?? error);
  if (error.category === 'ENV_REQUIRED') { report.status = 'NOT_RUN'; report.reason = 'ENV_REQUIRED'; }
  if (report.running) recordCase(report.running, { status: 'FAIL', error: report.error.split('\n')[0] });
  for (const c of report.cases) if (c.status === 'NOT_RUN') c.reason = report.reason || (report.running ? 'PREVIOUS_CASE_FAILED' : 'SETUP_FAILED');
  if (page && !page.isClosed()) report.trace = await page.evaluate(() => window.c1 ? {
    calls: c1.calls.slice(-64).map(c => [c.op, c.status, c.body.request_id, c.reply.status, c.reply.detail]),
    counts: Object.fromEntries(['register','claim','receipt'].map(op => [op,c1.calls.filter(c => c.op === op).length])),
    owner: c1.bridge?.snapshot(), events: c1.events.slice(-16).map(e => [e.kind, e.status, e.reason, e.request_id]),
    diagnostics: c1.robot.getRendererDiagnostics?.() } : null).catch(() => null);
  const counts = report.trace?.counts, graphics = report.trace?.diagnostics;
  report.wave_diagnostic = { surface: 'renderer_fixture', stage: report.stage,
    register: counts?.register ?? null, claim: counts?.claim ?? null,
    receipts: counts?.receipt ?? null, gpu_completed: graphics?.gpu_completed_draws ?? null,
    max_gap_ms: graphics?.max_gap_ms ?? null };
  console.error('B_WAVE_STAGE ' + JSON.stringify(report.wave_diagnostic));
  throw error;
} finally {
  if (page && !page.isClosed()) report.frame_trace = await page.evaluate(() => {
    const trace = globalThis.__bRendererFrameTrace?.snapshot();
    globalThis.__bRendererFrameTrace?.release();
    return trace;
  }).catch(() => null);
  try { await saveBrowserEvidence('c1-http', report, page); } finally { await browser?.close(); }
}
