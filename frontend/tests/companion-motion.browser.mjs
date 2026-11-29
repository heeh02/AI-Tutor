// Optional real Playwright/Chromium/WebGL evidence. Run from repository root:
// node frontend/tests/companion-motion.browser.mjs
// Optional PLAYWRIGHT_MODULE_PATH, B_RENDERER_CHROMIUM_EXECUTABLE, B_RENDERER_EVIDENCE_DIR.
// Set B_RENDERER_HEADFUL=1 on a desktop to exercise native tab visibility.
// No model, production HTTP route, camera or physical device is used.
import assert from 'node:assert/strict';
import http from 'node:http';
import { readFile, mkdir, writeFile } from 'node:fs/promises';
import { resolve, extname, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const frontend = fileURLToPath(new URL('../', import.meta.url));
const evidenceDir = resolve(process.env.B_RENDERER_EVIDENCE_DIR ?? 'target/b-renderer-browser');
const runId = new Date().toISOString().replaceAll(':', '-') + '-' + process.pid;
const runPath = resolve(evidenceDir, runId);
const upperProfile = 'xiaoyu_upper_body_v2';
const actions = ['wave', 'v2-wave', 'rest', 'nod', 'listen', 'think', 'left-keyframes', 'right-keyframes'];
const barriers = ['voice', 'offscreen', 'hidden-tab', 'reduced-motion', 'character', 'profile', 'remount', 'webgl-context-loss'];
const report = { run_id: runId, scope: 'Actual Chromium and WebGL renderer, B-local synthetic in-page authorization and receipt adapter',
  node: process.version, browser: null, webgl: null, status: 'NOT_RUN', started_at: new Date().toISOString(),
  cases: [...actions, ...barriers, 'late-claim'].map(name => ({ name, status: 'NOT_RUN', screenshots: [] })) };
const unavailable = message => Object.assign(new Error(message), { category: 'ENV_REQUIRED' });
const errorText = error => String(error?.stack ?? error);

async function playwrightPackage() {
  try { return require('playwright'); } catch {
    const path = process.env.PLAYWRIGHT_MODULE_PATH
      ?? (process.env.CODEX_PRIMARY_RUNTIME_NODE_MODULES && resolve(process.env.CODEX_PRIMARY_RUNTIME_NODE_MODULES, 'playwright/index.mjs'));
    if (path) {
      try { return await import(pathToFileURL(path)); } catch (error) { throw unavailable('Cannot load Playwright: ' + error); }
    }
    throw unavailable('Playwright is required. Set PLAYWRIGHT_MODULE_PATH to an installed module.');
  }
}

function fileServer() {
  const mime = { '.html': 'text/html', '.js': 'text/javascript', '.json': 'application/json',
    '.glb': 'model/gltf-binary', '.png': 'image/png' };
  return http.createServer(async (request, response) => {
    try {
      const path = resolve(frontend, '.' + decodeURIComponent(new URL(request.url, 'http://localhost').pathname));
      if (!path.startsWith(frontend.endsWith(sep) ? frontend : frontend + sep) || !mime[extname(path)]) {
        response.writeHead(404).end(); return;
      }
      const content = await readFile(path);
      response.writeHead(200, { 'Content-Type': mime[extname(path)], 'Cache-Control': 'no-store' });
      response.end(content);
    } catch { response.writeHead(404).end(); }
  });
}

const waitForRig = page => page.waitForFunction(() => Boolean(window.rendererHarness?.robot.getMotionBinding()), null, { timeout: 15000 });
const twoFrames = page => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
const closeTo = (actual, target, tolerance = 1e-6) => assert.ok(Math.abs(actual - target) <= tolerance, actual + ' vs ' + target);

async function screenshot(page, entry, suffix) {
  const file = entry.name + '-' + suffix + '.png';
  const active = () => page.evaluate(() => window.rendererHarness?.robot.getMotionSnapshot().active ?? null);
  const before = await active();
  await page.screenshot({ path: resolve(runPath, file), timeout: 10000 });
  entry.screenshots.push({ file, before, after: await active() });
}

function checkTrace(trace, ending, reason) {
  assert.ok(trace.before, 'missing actual scene before claim');
  const { grant } = trace, local = trace.local.map(e => e.receipt);
  assert.deepEqual(local.map(e => [e.status, e.receipt_seq]), [['started', 1], [ending, 2]]);
  assert.deepEqual(trace.delivered, local, 'the local adapter must receive both actual render receipts unchanged');
  for (const receipt of local) {
    for (const key of ['execution_id', 'request_id', 'renderer_instance_id', 'execution_epoch', 'rig_version']) {
      assert.equal(receipt[key], grant[key]);
    }
    assert.deepEqual(receipt.identity, grant.identity);
    assert.equal(receipt.source, 'browser_renderer');
  }
  assert.ok(local[0].elapsed_ms > 0);
  assert.ok(local[1].elapsed_ms >= local[0].elapsed_ms);
  if (ending === 'completed') assert.equal(local[1].elapsed_ms, grant.plan.duration_ms);
  assert.equal(local[1].reason, reason ?? null);
  for (const { scene } of [...trace.samples, ...trace.local]) {
    assert.ok(scene);
    assert.deepEqual(scene.root, trace.before.root, 'root position and yaw must stay fixed until the actual terminal');
    closeTo(scene.device.yaw, 17); closeTo(scene.device.local_pitch, 8);
  }
  return trace.local[1].scene;
}

function checkMovement(key, trace) {
  const end = checkTrace(trace, 'completed');
  assert.ok(trace.samples.length > 1, 'requires multiple distinct, presented poses');
  const before = trace.before;
  assert.ok(trace.samples.every(s => s.scene.mood === 'idle'));
  const moved = predicate => assert.ok(trace.samples.some(({ scene }) => predicate(scene)), key + ' produced no expected actual joint movement');
  switch (key) {
    case 'wave':
      moved(s => s.right.shoulder_z > before.right.shoulder_z + 15 && Math.abs(s.right.wrist_z - before.right.wrist_z) > 2);
      closeTo(end.right.shoulder_z, before.right.shoulder_z); closeTo(end.right.wrist_z, before.right.wrist_z);
      break;
    case 'rest':
      assert.ok(before.right.shoulder_z > 35, 'rest starts on the actual raised arm from the priming execution');
      moved(s => s.right.shoulder_z < before.right.shoulder_z - 10);
      closeTo(end.right.shoulder_z, 0.09 * 180 / Math.PI); break;
    case 'nod':
      moved(s => s.expression.pitch > before.expression.pitch + 7);
      closeTo(end.expression.pitch, before.expression.pitch); break;
    case 'listen':
      moved(s => s.right.elbow_x < -15 && s.expression.pitch < -3);
      closeTo(end.right.elbow_x, before.right.elbow_x); closeTo(end.expression.pitch, before.expression.pitch); break;
    case 'think':
      moved(s => s.left.elbow_x < -25 && s.expression.yaw < -4);
      closeTo(end.left.elbow_x, before.left.elbow_x); closeTo(end.expression.yaw, before.expression.yaw); break;
    case 'left-keyframes':
      moved(s => s.left.shoulder_z < -18 && s.left.shoulder_y < -6);
      closeTo(end.left.shoulder_z, -10); closeTo(end.left.shoulder_y, 0); closeTo(end.left.elbow_x, -5); break;
    case 'right-keyframes':
      moved(s => s.right.shoulder_z > 18 && s.right.wrist_z > 5);
      closeTo(end.right.shoulder_z, 10); closeTo(end.right.shoulder_x, -10); closeTo(end.right.elbow_x, -5);
      closeTo(end.right.wrist_x, 0); closeTo(end.right.wrist_z, 0); break;
  }
}

async function request(page, key) {
  const result = await page.evaluate(k => k === 'rest'
    ? rendererHarness.startRestFromRaisedArm() : rendererHarness.start(k), key);
  assert.equal(result?.status, 'accepted', JSON.stringify(result));
  return result.execution_id;
}

async function completedCase(page, entry) {
  const key = entry.name === 'v2-wave' ? 'wave' : entry.name;
  if (entry.name === 'wave') {
    // Let the actual room route move before adopting its current root.
    await page.evaluate(() => rendererHarness.setHardware(false));
    await page.waitForFunction(() => Math.abs(rendererHarness.scenePose().root.x) > 0.02
      && rendererHarness.robot.getPoseSnapshot().roaming?.moving, null, { timeout: 25000 });
  } else await page.selectOption('#profile', upperProfile);
  const id = await request(page, key);
  await page.waitForFunction(id => rendererHarness.elapsed(id) >= 360 || rendererHarness.terminal(id), id);
  const midway = await page.evaluate(id => ({ elapsed_ms: rendererHarness.elapsed(id), active: rendererHarness.robot.getMotionSnapshot().active }), id);
  entry.at_midpoint = midway;
  // The screenshot may span more than one draw. Record its bordering actual
  // timestamps; numerical assertions use separately recorded presented poses.
  await screenshot(page, entry, 'motion');
  await page.waitForFunction(id => rendererHarness.terminal(id), id);
  const trace = await page.evaluate(id => rendererHarness.trace(id), id);
  assert.equal(trace.grant.rig_version, entry.name === 'wave' ? 'xiaoyu_wave_v1' : upperProfile);
  checkMovement(key, trace);
  assert.equal((await page.evaluate(id => rendererHarness.replay(id), id)).status, 'duplicate');
  if (key === 'rest') {
    const prime = (await page.evaluate(() => rendererHarness.traces())).find(r => r.key === 'prime-rest');
    checkTrace(prime, 'completed');
  }
}

async function interrupt(page, name) {
  switch (name) {
    case 'voice': await page.click('#voice'); return 'preempted_voice';
    case 'offscreen':
      await page.locator('#offscreen-target').evaluate(node => node.scrollIntoView({ block: 'start', behavior: 'instant' }));
      await page.waitForFunction(() => rendererHarness.robot.getBoundingClientRect().bottom <= 0);
      return 'offscreen';
    case 'reduced-motion': await page.emulateMedia({ reducedMotion: 'reduce' }); return 'reduced_motion';
    case 'character': await page.evaluate(() => rendererHarness.robot.setAttribute('character', 'whale')); return 'character_changed';
    case 'profile': await page.selectOption('#profile', 'xiaoyu_wave_v1'); return 'profile_changed';
    case 'remount': await page.evaluate(() => rendererHarness.robot.remove()); return 'unmounted';
    case 'webgl-context-loss':
      await page.evaluate(() => window.fixtureContextLossExtension.loseContext());
      return 'context_lost';
  }
}

async function restore(page, name) {
  switch (name) {
    case 'voice': await page.click('#voice'); break;
    case 'offscreen': await page.locator('#robot-stage').evaluate(node => node.scrollIntoView({ block: 'center', behavior: 'instant' })); break;
    case 'reduced-motion': await page.emulateMedia({ reducedMotion: 'no-preference' }); break;
    case 'character': await page.evaluate(() => rendererHarness.robot.setAttribute('character', 'robot')); break;
    case 'remount': await page.evaluate(() => document.querySelector('#robot-stage').append(rendererHarness.robot)); break;
    case 'webgl-context-loss': await page.evaluate(() => window.fixtureContextLossExtension.restoreContext()); break;
  }
  await waitForRig(page);
}

async function interruptedCase(page, entry) {
  const name = entry.name;
  // Preserve the original explicit wave + voice interruption scenario.
  if (name !== 'voice') await page.selectOption('#profile', upperProfile);
  if (name === 'webgl-context-loss') {
    const supported = await page.evaluate(() => {
      window.fixtureContextLossExtension = rendererHarness.robot.shadowRoot.querySelector('canvas').getContext('webgl2')
        .getExtension('WEBGL_lose_context');
      return Boolean(window.fixtureContextLossExtension);
    });
    if (!supported) throw unavailable('WEBGL_lose_context extension unavailable on the chosen browser/driver.');
  }
  const id = await request(page, name === 'voice' ? 'wave' : 'think');
  await page.waitForFunction(id => rendererHarness.elapsed(id) >= 200 || rendererHarness.terminal(id), id);
  assert.equal(await page.evaluate(id => rendererHarness.terminal(id), id), null, 'preemption must occur during the action');
  let cover;
  let reason;
  try {
    if (name === 'hidden-tab') {
      cover = await page.context().newPage();
      await cover.bringToFront();
      try {
        await page.waitForFunction(() => document.hidden, null, { polling: 100, timeout: 1500 });
      } catch {
        throw unavailable('This browser did not mark a background tab hidden. Rerun with B_RENDERER_HEADFUL=1 on a desktop.');
      }
      reason = 'hidden';
    } else reason = await interrupt(page, name);
    await page.waitForFunction(id => rendererHarness.terminal(id), id, { polling: 50 });
    entry.document_visibility_at_interruption = await page.evaluate(() => document.visibilityState);
  } finally {
    if (cover) { await cover.close(); await page.bringToFront(); }
  }
  const trace = await page.evaluate(id => rendererHarness.trace(id), id);
  checkTrace(trace, 'interrupted', reason);
  if (name === 'character') assert.equal(await page.evaluate(() => rendererHarness.robot.getMotionCapabilities()), null);
  assert.equal(await page.evaluate(() => rendererHarness.robot.getMotionSnapshot().active), null);
  await screenshot(page, entry, 'interrupted');
  await restore(page, name);
  const rebound = await page.evaluate(() => rendererHarness.bindCurrent());
  assert.equal(rebound.status, 'bound');
  assert.ok(rebound.binding.execution_epoch > trace.grant.execution_epoch);
  if (['character', 'remount'].includes(name)) assert.notEqual(rebound.binding.renderer_instance_id, trace.grant.renderer_instance_id);
  if (name === 'profile') assert.equal(rebound.binding.rig_version, 'xiaoyu_wave_v1');
  assert.equal((await page.evaluate(id => rendererHarness.replay(id), id)).reason, 'stale_binding');
  await twoFrames(page);
  assert.equal((await page.evaluate(id => rendererHarness.trace(id).local.length, id)), 2);
  entry.restored_binding = rebound.binding;
}

async function lateClaimCase(page, entry) {
  await page.evaluate(() => rendererHarness.startPausedClaim());
  await page.waitForFunction(() => rendererHarness.pausedExecution());
  const id = await page.evaluate(() => rendererHarness.pausedExecution());
  assert.equal(await page.evaluate(() => rendererHarness.robot.getMotionSnapshot().active), null);
  await page.selectOption('#profile', upperProfile);
  await page.evaluate(() => rendererHarness.releaseClaim());
  await page.waitForFunction(() => rendererHarness.pendingResult());
  entry.request_outcome = await page.evaluate(() => rendererHarness.pendingResult());
  assert.equal(entry.request_outcome.status, 'rejected');
  assert.equal((await page.evaluate(() => rendererHarness.bindCurrent())).status, 'bound');
  assert.equal((await page.evaluate(id => rendererHarness.replay(id), id)).reason, 'stale_binding');
  await twoFrames(page);
  const trace = await page.evaluate(id => rendererHarness.trace(id), id);
  assert.deepEqual(trace.local, []); assert.deepEqual(trace.delivered, []);
  assert.equal(await page.evaluate(() => rendererHarness.robot.getMotionSnapshot().active), null);
}

let server, browser, context;
await mkdir(runPath, { recursive: true });
try {
  const playwright = await playwrightPackage();
  server = fileServer();
  await new Promise((ok, fail) => { server.once('error', fail); server.listen(0, '127.0.0.1', ok); });
  try {
    browser = await playwright.chromium.launch({ headless: process.env.B_RENDERER_HEADFUL !== '1', executablePath: process.env.B_RENDERER_CHROMIUM_EXECUTABLE,
      args: ['--use-gl=angle', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
  } catch (error) { throw unavailable('A compatible Chromium executable and its runtime libraries are required: ' + error); }
  report.browser = browser.version();
  context = await browser.newContext({ viewport: { width: 920, height: 760 }, deviceScaleFactor: 1, reducedMotion: 'no-preference' });
  const url = 'http://127.0.0.1:' + server.address().port + '/tests/companion-motion-browser.html';
  for (const entry of report.cases) {
    const page = await context.newPage();
    page.setDefaultTimeout(12000);
    entry.api_requests = []; entry.page_errors = [];
    await page.addInitScript(() => {
      window.fixtureRendererErrors = [];
      document.addEventListener('error', e => {
        if (e.detail?.code) window.fixtureRendererErrors.push({ code: e.detail.code, fatal: e.detail.fatal, message: e.detail.message });
      }, true);
    });
    page.on('pageerror', error => entry.page_errors.push(String(error)));
    page.on('request', request => {
      if (new URL(request.url()).pathname.startsWith('/api/')) entry.api_requests.push(request.url());
    });
    try {
      await page.goto(url);
      await page.waitForFunction(() => window.rendererHarness && ['ready', 'error'].includes(rendererHarness.robot.dataset.renderState));
      if (await page.evaluate(() => rendererHarness.robot.dataset.renderState === 'error')) {
        const hasWebgl = await page.evaluate(() => {
          const gl = document.createElement('canvas').getContext('webgl2');
          gl?.getExtension('WEBGL_lose_context')?.loseContext();
          return Boolean(gl);
        });
        if (!hasWebgl) throw unavailable('The browser/driver cannot create a WebGL2 context.');
        throw new Error('The production renderer failed to initialize on a WebGL2-capable browser. See renderer_errors.');
      }
      await waitForRig(page);
      await twoFrames(page);
      if (!report.webgl) report.webgl = await page.evaluate(() => {
        const gl = rendererHarness.robot.shadowRoot.querySelector('canvas').getContext('webgl2');
        return { version: gl.getParameter(gl.VERSION), renderer: gl.getParameter(gl.RENDERER) };
      });
      if (actions.includes(entry.name)) await completedCase(page, entry);
      else if (barriers.includes(entry.name)) await interruptedCase(page, entry);
      else await lateClaimCase(page, entry);
      assert.deepEqual(entry.page_errors, []);
      assert.deepEqual(entry.api_requests, [], 'virtual execution must not send PTZ or other product API requests');
      entry.status = 'PASS';
    } catch (error) {
      entry.status = error.category === 'ENV_REQUIRED' ? 'NOT_RUN' : 'FAIL';
      entry.reason = error.category ?? 'ASSERTION_OR_RUNTIME_FAILURE';
      entry.error = errorText(error);
      if (entry.status === 'FAIL') {
        try { await screenshot(page, entry, 'failure'); } catch { /* keep the primary failure */ }
      }
    } finally {
      try {
        entry.traces = await page.evaluate(() => window.rendererHarness?.traces() ?? []);
        entry.bridge_events = await page.evaluate(() => window.rendererHarness?.events ?? []);
        entry.renderer_errors = await page.evaluate(() => window.fixtureRendererErrors ?? []);
      } catch { /* failed pages may have no live renderer */ }
      await page.close();
    }
    if (entry.status === 'NOT_RUN' && !report.webgl) break;
  }
} catch (error) {
  report.reason = error.category ?? 'HARNESS_FAILURE';
  report.error = errorText(error);
} finally {
  for (const cleanup of [() => context?.close(), () => browser?.close(),
    () => server?.listening && new Promise(done => server.close(done))]) {
    try { await cleanup(); } catch (error) { report.cleanup_error = errorText(error); }
  }
  const blocker = report.reason ?? report.cases.find(e => e.status === 'NOT_RUN' && e.reason)?.reason;
  for (const entry of report.cases) {
    if (entry.status === 'NOT_RUN' && !entry.reason) entry.reason = blocker ?? 'SETUP_INCOMPLETE';
  }
  const failed = report.cases.some(e => e.status === 'FAIL') || (report.error && report.reason !== 'ENV_REQUIRED');
  if (failed || report.cleanup_error) report.status = 'FAIL';
  else if (report.cases.every(e => e.status === 'PASS')) report.status = 'PASS';
  else if (report.cases.some(e => e.status === 'PASS')) report.status = 'INCOMPLETE';
  report.finished_at = new Date().toISOString();
  const json = JSON.stringify(report, null, 2);
  await writeFile(resolve(runPath, 'report.json'), json);
  await writeFile(resolve(evidenceDir, 'report.json'), json);
  console.log(JSON.stringify({ status: report.status, browser: report.browser,
    cases: report.cases.map(({ name, status }) => ({ name, status })), report: resolve(runPath, 'report.json') }));
  if (report.status !== 'PASS') process.exitCode = 1;
}
