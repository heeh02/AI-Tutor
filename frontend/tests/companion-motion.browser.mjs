// Optional real Chromium/WebGL check; not part of the fake-renderer Node suite.
// Run from repo root: node frontend/tests/companion-motion.browser.mjs
// Supply PLAYWRIGHT_MODULE_PATH if Playwright is not resolvable in this runtime.
import assert from 'node:assert/strict';
import http from 'node:http';
import { readFile, mkdir, writeFile } from 'node:fs/promises';
import { resolve, extname, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
let playwright;
try { playwright = require('playwright'); }
catch {
  const location = process.env.PLAYWRIGHT_MODULE_PATH
    ?? (process.env.CODEX_PRIMARY_RUNTIME_NODE_MODULES && resolve(process.env.CODEX_PRIMARY_RUNTIME_NODE_MODULES, 'playwright/index.mjs'));
  if (!location) throw new Error('WAIT_ENV: Playwright package required; set PLAYWRIGHT_MODULE_PATH.');
  playwright = await import(pathToFileURL(location));
}

const root = fileURLToPath(new URL('../', import.meta.url));
const evidenceDir = resolve(process.env.B_RENDERER_EVIDENCE_DIR ?? 'target/b-renderer-browser');
const types = { '.html': 'text/html', '.js': 'text/javascript', '.json': 'application/json' };
const server = http.createServer(async (request, response) => {
  try {
    const path = resolve(root, '.' + decodeURIComponent(new URL(request.url, 'http://localhost').pathname));
    if (!path.startsWith(root.endsWith(sep) ? root : root + sep) || !types[extname(path)]) {
      response.writeHead(404).end(); return;
    }
    const content = await readFile(path);
    response.writeHead(200, { 'Content-Type': types[extname(path)], 'Cache-Control': 'no-store' });
    response.end(content);
  } catch { response.writeHead(404).end(); }
});
await new Promise(resolveReady => server.listen(0, '127.0.0.1', resolveReady));
let browser;
try {
  browser = await playwright.chromium.launch({ headless: true,
    args: ['--use-gl=angle', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
  const page = await browser.newPage({ viewport: { width: 1024, height: 800 }, reducedMotion: 'no-preference' });
  const errors = [], apiRequests = [];
  page.on('pageerror', error => errors.push(String(error)));
  page.on('request', request => { if (new URL(request.url()).pathname.startsWith('/api/')) apiRequests.push(request.url()); });
  await page.goto(`http://127.0.0.1:${server.address().port}/tests/companion-motion-browser.html`);
  await page.waitForFunction(() => window.rendererHarness?.robot.getMotionBinding() !== null
    && window.rendererHarness?.robot.getMotionBinding() !== undefined);
  // Warm the actual procedural scene before measuring the short animation.
  await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
  const before = await page.evaluate(() => rendererHarness.snapshot());
  assert.equal((await page.evaluate(() => rendererHarness.start())).ok, true);
  await page.waitForFunction(() => rendererHarness.robot.getMotionSnapshot().active?.elapsed_ms >= 400);
  const during = await page.evaluate(() => rendererHarness.snapshot());
  assert.notEqual(during.motion.rig.shoulder_z_deg, before.motion.rig.shoulder_z_deg);
  assert.deepEqual(during.motion.rig.root, before.motion.rig.root);
  await mkdir(evidenceDir, { recursive: true });
  await page.screenshot({ path: resolve(evidenceDir, 'wave.png') });
  await page.waitForFunction(() => rendererHarness.receipts.some(value => value.status === 'completed'));
  const completed = await page.evaluate(() => rendererHarness.snapshot());
  assert.deepEqual(completed.receipts.map(value => value.status), ['started', 'completed']);
  assert.equal(completed.receipts[1].elapsed_ms, 1200);
  assert.deepEqual(completed.motion.rig.root, before.motion.rig.root);
  assert.equal((await page.evaluate(() => rendererHarness.robot.executeMotion(rendererHarness.grants[0]))).status, 'duplicate');

  assert.equal((await page.evaluate(() => rendererHarness.start())).ok, true);
  await page.waitForFunction(() => rendererHarness.receipts.filter(value => value.status === 'started').length === 2);
  await page.evaluate(() => rendererHarness.robot.setAttribute('mood', 'speaking'));
  await page.waitForFunction(() => rendererHarness.receipts.some(value => value.status === 'interrupted'));
  const interrupted = await page.evaluate(() => rendererHarness.snapshot());
  assert.deepEqual(interrupted.receipts.map(value => value.status), ['started', 'completed', 'started', 'interrupted']);
  assert.equal(interrupted.motion.active, null);
  await page.evaluate(() => rendererHarness.robot.setAttribute('mood', 'idle'));
  assert.equal((await page.evaluate(() => rendererHarness.robot.executeMotion(rendererHarness.grants[1]))).ok, false);
  assert.deepEqual(errors, []);
  assert.deepEqual(apiRequests, [], 'the virtual execution path must not call PTZ/device APIs');
  const report = { scope: 'real Chromium + actual renderer + synthetic local adapter; no production HTTP/model',
    browser: browser.version(), passed: ['actual_wave', 'root_hold', 'completed_after_presentation',
      'duplicate_no_replay', 'voice_interruption', 'old_epoch_rejected', 'no_device_api'],
    before, during, completed, interrupted, apiRequests, errors };
  await writeFile(resolve(evidenceDir, 'report.json'), JSON.stringify(report, null, 2));
  console.log(JSON.stringify({ status: 'passed', scope: report.scope, browser: report.browser,
    passed: report.passed, evidenceDir }));
} finally {
  await browser?.close();
  await new Promise(done => server.close(done));
}
