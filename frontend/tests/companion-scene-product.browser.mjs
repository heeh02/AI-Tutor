// Normal Yew navigation, visible product controls, authenticated simulator Core
// and the actual WebGL renderer. No model, microphone or hardware is involved.
import assert from 'node:assert/strict';
import { cp, mkdir, readFile } from 'node:fs/promises';
import { dirname } from 'node:path';
import { chromiumLaunchOptions, playwrightPackage } from './companion-webgl-fixture.mjs';
import { inspectDist, runnerInputs, saveBrowserEvidence, webglInfo, requireRequestedWebgl } from './companion-v12-browser-evidence.mjs';

const [origin, sourceDist, targetDist] = process.argv.slice(2);
assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
const cases = (process.env.B_SCENE_PRODUCT_CASES || 'direct,moved,detour,blocked,stop').split(',');
assert.ok(cases.length && cases.every(mode => ['direct', 'moved', 'detour', 'blocked', 'stop'].includes(mode)));
const report = { status: 'FAIL', source: 'authenticated_core_yew_webgl', cases: [], errors: [] };
let browser, page;
try {
  await mkdir(dirname(targetDist), { recursive: true });
  await cp(sourceDist, targetDist, { recursive: true, force: false, errorOnExist: true });
  report.inputs = await runnerInputs(import.meta.url);
  report.assets = await inspectDist(targetDist);
  const { chromium } = await playwrightPackage();
  browser = await chromium.launch(chromiumLaunchOptions);
  report.browser = browser.version();
  page = await browser.newPage({ viewport: { width: 1024, height: 1000 }, deviceScaleFactor: 0.65, reducedMotion: 'no-preference' });
  page.setDefaultTimeout(14000);
  page.on('pageerror', err => report.errors.push(err.message));
  const calls = [], answers = [];
  page.on('request', req => {
    const path = new URL(req.url()).pathname;
    if (path.startsWith('/api/companion/') && req.method() === 'POST') calls.push({ path, data: req.postDataJSON() });
  });
  page.on('response', async res => {
    const path = new URL(res.url()).pathname;
    if (path.startsWith('/api/companion/') && res.request().method() === 'POST') {
      const value = await res.json().catch(() => null);
      answers.push({ path, code: res.status(), value });
    }
  });
  report.responses = answers;
  const descriptor = process.env.AI_TUTOR_SCENE_TEST_SERVER_FILE
    ? JSON.parse(await readFile(process.env.AI_TUTOR_SCENE_TEST_SERVER_FILE, 'utf8')) : null;
  if (descriptor) assert.equal(String(descriptor.port), new URL(origin).port);
  await page.context().addCookies([{ name: 'ai_tutor_local', value: descriptor?.token ?? 'synthetic-motion-token',
    url: origin, httpOnly: true, sameSite: 'Strict' }]);
  const world = await page.request.get(origin + '/api/companion/world');
  assert.equal((await world.json()).identity?.namespace, 'simulator', 'isolated synthetic learner required');
  await page.goto(origin + '/#/home');
  const home = page.locator('main.home-view');
  await home.locator('[data-scene-open]').click();
  await page.waitForURL(url => url.hash === '#/scene');
  for (const mode of cases) {
    if (mode === 'stop' && !page.url().endsWith('#/scene')) await home.locator('[data-scene-open]').click();
    const demo = page.locator('main.scene-view ai-tutor-scene-demo');
    const layout = demo.locator('[data-scene-layout]');
    const choice = mode === 'stop' ? 'direct' : mode;
    if (await layout.inputValue() !== choice) await layout.selectOption(choice);
    const result = { mode, status: 'FAIL' };
    report.cases.push(result);
    await page.waitForFunction(() => document.querySelector('main.scene-view [data-scene-start]')?.disabled === false);
    const stage = async () => demo.evaluate(el => {
      const rt = el.querySelector('ai-tutor-robot');
      const state = el.activity.host.snapshot();
      function canvases(node) {
        return [...node.children].reduce((n, e) => n + Number(e.tagName === 'CANVAS') + canvases(e) + (e.shadowRoot ? canvases(e.shadowRoot) : 0), 0);
      }
      return { canvases: canvases(document), physical_rug: state.world.walkable_bounds, radius: state.world.footprint.radius,
        root: state.actual_root, progress: state.world.tick, world: state.world.runtime_id, last_draw: state.last_presentation,
        graphics: rt.getRendererDiagnostics(), mesh_count: state.resources.entity_meshes };
    });
    result.before = await stage();
    assert.equal(result.before.canvases, 1);
    assert.ok(Math.abs(result.before.radius - 1.0135693293413723) < 1e-12);
    report.webgl = await webglInfo(page);
    requireRequestedWebgl(report.webgl);
    await demo.evaluate(el => {
      const points = [], world = el.activity.host;
      const robot = el.querySelector('ai-tutor-robot'), root = robot._scene.getObjectByName('xiaoyu_root');
      const record = window.sceneTestFrames = { points, stopped: false };
      const sample = () => {
        if (record.stopped || window.sceneTestFrames !== record || !el.isConnected) return;
        root.updateWorldMatrix(true, false);
        const matrix = root.matrixWorld.elements, s = world.snapshot();
        if (points.length < 1800) points.push({ x: matrix[12], z: matrix[14], yaw: Math.atan2(matrix[8], matrix[10]),
          tick: s.world.tick, same: matrix[12] === s.world.robot.x && matrix[14] === s.world.robot.z
            && Math.abs(Math.atan2(Math.sin(root.rotation.y - s.world.robot.yaw), Math.cos(root.rotation.y - s.world.robot.yaw))) < 1e-12 });
        requestAnimationFrame(sample);
      };
      sample();
    });
    const start = calls.length;
    await demo.locator('[data-scene-start]').click();
    if (mode === 'stop') {
      await page.waitForFunction(() => document.querySelector('ai-tutor-scene-demo')?.activity.host.snapshot().world.tick > 0);
      await demo.locator('[data-scene-stop]').click();
    }
    await page.waitForFunction(() => {
      return ['completed','blocked','cancelled','unknown'].includes(document.querySelector('ai-tutor-scene-demo')?.dataset.scenePhase);
    }, undefined, { timeout: 20000 });
    result.outcome = await demo.getAttribute('data-scene-phase');
    result.reason = await demo.getAttribute('data-scene-reason');
    result.after = await stage();
    const frames = await page.evaluate(() => { window.sceneTestFrames.stopped = true; return window.sceneTestFrames.points; });
    assert.ok(frames.length > 0 && frames.length < 1800);
    assert.ok(frames.every(f => f.same), 'rendered root and single world agree on each sampled frame');
    result.root_frames = frames;
    if (mode === 'detour') {
      const nearPost = p => Math.hypot(Math.max(0, Math.abs(p.x) - 0.025), Math.max(0, Math.abs(p.z - 1.46) - 0.025));
      const around = Math.min(...frames.map(nearPost));
      assert.ok(around > result.before.radius, 'actual root footprint clears the low post');
      assert.ok(Math.min(...frames.map(p => p.z)) < 0.55, 'actual root took the low side of the post');
      const [a,b] = [result.before.root,result.after.root];
      assert.ok(Array.from({ length: 101 }, (_, i) => nearPost({ x:a.x+(b.x-a.x)*i/100, z:a.z+(b.z-a.z)*i/100 }))
        .some(distance => distance <= result.before.radius), 'the direct segment would hit the post');
    }
    const batch = calls.slice(start);
    const create = batch.find(r => r.path.endsWith('/scene/create'));
    assert.ok(create, 'actual Core create');
    result.core = await page.evaluate(async ({ data }) => {
      const { goal, ...key } = data;
      const response = await fetch('/api/companion/scene/status', { method: 'POST', credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(key) });
      if (!response.ok) throw new Error('Core status ' + response.status);
      return response.json();
    }, create);
    if (mode === 'stop' && result.core.unconfirmed_step) {
      assert.equal(result.outcome, 'unknown');
      assert.ok(['unknown','cancelled'].includes(result.core.status));
    } else assert.equal(result.core.status, result.outcome, result.core.reason);
    assert.ok(!batch.some(c => c.path.endsWith('/motion/plan')), 'scene wave uses a Core-prepared candidate');
    if (mode === 'blocked') {
      assert.equal(result.outcome, 'blocked');
      assert.equal(result.core.reason, 'scene_path_blocked');
      assert.deepEqual(result.after.root, result.before.root);
      assert.equal(result.after.progress, result.before.progress);
    } else if (mode === 'stop') {
      assert.ok(['cancelled','unknown'].includes(result.outcome));
      if (result.core.unconfirmed_step?.lease_remaining_ms > 500) {
        assert.equal(await demo.locator('[data-scene-start]').isDisabled(), true, 'no new click during the original lease');
      }
      await page.waitForTimeout(300);
      assert.deepEqual((await stage()).root, result.after.root, 'stopped visible root');
      await page.locator('[data-scene-close]').click();
      await page.waitForURL(url => url.hash === '#/home');
      assert.equal(await page.locator('ai-tutor-scene-demo').count(), 0);
    } else {
      assert.equal(result.outcome, 'completed', result.reason);
      assert.ok(result.after.progress > result.before.progress);
      assert.ok(result.after.last_draw?.source === 'webgl_gpu_completed');
      assert.equal(result.core.verified_effects.arrived, true);
      assert.equal(result.core.verified_effects.facing, true);
      assert.equal(result.core.completed_prefix.at(-1).source, 'c1_renderer_completed');
      assert.equal(result.core.completed_prefix.at(-1).c1_receipt_seq, 2);
      const receipts = batch.filter(c => c.path.endsWith('/motion/receipt')).map(c => [c.data.receipt_seq,c.data.status]);
      assert.deepEqual(receipts, [[1,'started'],[2,'completed']]);
      result.trajectory = batch.filter(c => c.path.endsWith('/scene/observe')).map(c => c.data.snapshot.robot);
    }
    result.status = 'PASS';
  }
  const direct = report.cases.find(c => c.mode === 'direct'), moved = report.cases.find(c => c.mode === 'moved');
  if (direct && moved) assert.ok(Math.hypot(direct.after.root.x - moved.after.root.x, direct.after.root.z - moved.after.root.z) > 0.1);
  assert.deepEqual(report.errors, []);
  report.status = 'PASS';
} catch (cause) {
  report.error = String(cause.stack || cause);
  if (page) report.last = await page.evaluate(() => {
    const e = document.querySelector('ai-tutor-scene-demo'), robot = e?.querySelector('ai-tutor-robot');
    return { component: e?.constructor.name, owner: e?.getAttribute('identity'), child_count: e?.childElementCount, phase: e?.dataset.scenePhase, reason: e?.dataset.sceneReason, scope: e?.getAttribute('activity-id'),
      message: document.querySelector('main')?.innerText, graphics: robot?.getRendererDiagnostics?.(), error: robot?.dataset.renderError };
  }).catch(() => null);
  throw cause;
} finally {
  try { await saveBrowserEvidence('product-scene', report, page, { captureTerminal: true }); }
  finally { await browser?.close(); }
}
