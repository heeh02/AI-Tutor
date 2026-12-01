// Formal Yew routes, a pinned UI, and the simulator-only native HTTP service.
// Runtime world edits and transport cuts are labeled interventions in each case.
import assert from 'node:assert/strict';
import { cp, mkdir, readFile, stat, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { chromiumLaunchOptions, playwrightPackage } from './companion-webgl-fixture.mjs';
import { inspectDist, runnerInputs, saveBrowserEvidence, webglInfo, requireRequestedWebgl } from './companion-v12-browser-evidence.mjs';
import { action, assertRelease, monitorBrowser, openScene, readTask, recordOwner, releasedOwner,
  sceneSnapshot, selector, watchRoot, wireTrace } from './fixtures/companion-v13-page.mjs';
import { materialRemount } from './fixtures/companion-v13-assets.mjs';

const [origin, sourceDist, targetDist] = process.argv.slice(2);
const cases = (process.env.B_SCENE_V13_CASES || 'home,voice,direct').split(',');
const allowed = ['home','voice','direct','dynamic-target','dynamic-remove','dynamic-obstacle','stop-reenter',
  'claim-lost','wave-claim-lost','context-loss','materials','intent','core-restart','core-restart-resident'];
assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
assert.ok(cases.length > 0 && cases.length <= allowed.length && cases.every(n => allowed.includes(n)));
assert.equal(new Set(cases).size, cases.length);
const report = { status: 'FAIL', source: 'formal_yew_native_simulator_core_webgl', cases: [], browser_events: [] };
const helpers = ['./fixtures/companion-v13-page.mjs', './fixtures/companion-v13-assets.mjs'];
let browser, page, monitor;

async function terminal(page) {
  await page.waitForFunction(() => {
    const el = document.querySelector('main.scene-view ai-tutor-scene-demo');
    return ['completed','blocked','cancelled','unknown'].includes(el?.dataset.scenePhase) && !el.activity?.active && !el.activity?.stopPending;
  }, undefined, { timeout: 22000 });
}

function lessonIntent(demo, key, wave) {
  return demo.evaluate((el, { key,wave }) => {
    const target = el.getSceneTargets().find(t => t.target_entity_id === 'red-block');
    return { version: 'b_scene_activity_intent_v1', identity: JSON.parse(el.getAttribute('identity')),
      activity_id: el.getAttribute('activity-id'), opportunity_key: key, opportunity_seq: 1,
      decision: 'preview', goal: { kind: 'approach_entity', ...target, wave } };
  }, { key,wave });
}

async function acceptedIntent(page, demo, result, wire) {
  result.input = 'synthetic_activity_prop_on_formal_yew_native_core';
  await page.evaluate(() => {
    window.__v13facts = [];
    document.addEventListener('companion-scene-fact', e => {
      if (window.__v13facts.length < 12) window.__v13facts.push(e.detail);
    });
  });
  const intent = await lessonIntent(demo, 'b13-demo-opportunity', true);
  const setIntent = i => demo.evaluate((el, value) => el.setAttribute('scene-intent', JSON.stringify(value)), i);
  await setIntent(intent);
  await page.waitForFunction(() => document.querySelector('ai-tutor-scene-demo')?.dataset.scenePhase === 'preview');
  assert.equal(wire.creates.length, 0);
  intent.decision = 'accepted';
  await setIntent(intent);
  await demo.evaluate((el, v) => {
    // Yew may deliver the same value as a new property object during polling.
    void el.applySceneIntent(structuredClone(v)).catch(() => {});
    el.setAttribute('scene-intent', JSON.stringify(v, null, 1));
  }, intent);
  await terminal(page);
  assert.equal(wire.creates.length, 1);
  const task = wire.creates[0];
  assert.equal(task.task_id, 'intent-' + intent.opportunity_key);
  result.verified = await readTask(page, origin, task);
  assert.equal(result.verified.status, 'completed', result.verified.reason);
  assert.ok(result.verified.effects?.arrived && result.verified.effects?.facing);
  assert.deepEqual(wire.events.filter(row => row.key === 'motion/receipt').map(row => [row.receipt_seq,row.receipt_status]),
    [[1,'started'],[2,'completed']]);
  const changes = wire.events.filter(row => row.key === 'scene/claim').length;
  await demo.evaluate((el, v) => el.applySceneIntent({ ...v, decision: 'readback' }), intent);
  assert.equal(wire.events.filter(row => row.key === 'scene/claim').length, changes);
  assert.equal(wire.creates.length, 1);
  await page.locator('[data-scene-close]').click();
  await page.locator('main.home-view [data-scene-open]').click();
  await demo.locator('[data-scene-layout]').waitFor();
  await setIntent({ ...intent, decision: 'readback' });
  await terminal(page);
  const recover = wire.events.filter(row => row.key === 'scene/recover');
  assert.equal(recover.length, 1);
  assert.equal(recover[0].id, task.task_id);
  assert.notEqual(recover[0].renderer, task.renderer.renderer_instance_id);
  assert.equal(wire.creates.length, 1);
  assert.equal(wire.events.filter(row => row.key === 'scene/claim').length, changes);
  result.facts = await page.evaluate(() => window.__v13facts);
  const final = result.facts.at(-1);
  assert.equal(final.outcome, 'completed');
  assert.equal(final.task_id, task.task_id);
  assert.deepEqual(final.renderer, task.renderer, 'recovered evidence belongs to the original authenticated owner');
  assert.ok(final.arrived && final.facing && final.pointing === null);
}

async function cutClaim(page, result, c1 = false) {
  const path = c1 ? 'motion/claim' : 'scene/claim';
  await page.route('**/api/companion/' + path, async route => {
    const actual = await route.fetch({ timeout: 5000 });
    const value = await actual.json();
    result.fault = { operation: path, upstream: actual.status(), id: c1 ? value.request_id : value.step?.step_id,
      lease_remaining_ms: c1 ? value.lease_remaining_ms : value.step?.lease_remaining_ms, status: value.status };
    if (c1) result.fault.root = await page.locator(selector).evaluate(el => el.activity.host.snapshot().actual_root);
    await actual.dispose();
    await route.abort('connectionreset');
  }, { times: 1 });
}

async function restartCore(page, demo, result, wire) {
  result.input = 'accepted_claim_cut_then_native_process_restart_same_store';
  assert.ok(process.env.B_SCENE_RESTART_REQUEST && process.env.B_SCENE_RESTART_OBSERVED, 'native restart launcher required');
  const intent = await lessonIntent(demo, 'b13-restart-opportunity', false);
  await cutClaim(page, result);
  await demo.evaluate((el, i) => el.applySceneIntent({ ...i, decision: 'accepted' }), intent);
  assert.equal(result.fault?.status, 'awaiting_result');
  assert.equal(result.fault?.upstream, 200);
  const create = wire.creates[0];
  result.before_restart = await readTask(page, origin, create);
  assert.equal(result.before_restart.prefix, 0);
  await restartNativeProcess(page, result);
  await page.reload({ waitUntil: 'domcontentloaded' });
  await demo.locator('[data-scene-layout]').waitFor();
  await readAfterRestart(page, demo, result, wire, intent);
}

async function restartNativeProcess(page, result) {
  await writeFile(process.env.B_SCENE_RESTART_REQUEST, 'restart', { flag: 'wx' });
  const deadline = Date.now() + 20000;
  while (Date.now() < deadline) {
    const bytes = await readFile(process.env.B_SCENE_RESTART_OBSERVED, 'utf8').catch(() => '');
    if (bytes) { result.restart = JSON.parse(bytes); break; }
    await delay(100);
  }
  assert.ok(result.restart?.same_root_and_port);
  assert.notEqual(result.restart.old_pid, result.restart.new_pid);
  assert.equal(result.restart.new_executable_sha256, process.env.B_SCENE_NATIVE_SHA256);
  const descriptor = JSON.parse(await readFile(process.env.AI_TUTOR_SCENE_TEST_SERVER_FILE, 'utf8'));
  assert.equal(String(descriptor.port), new URL(origin).port);
  await page.context().addCookies([{ name: 'ai_tutor_local', value: descriptor.token, url: origin, httpOnly: true, sameSite: 'Strict' }]);
}

async function readAfterRestart(page, demo, result, wire, intent) {
  const after = await lessonIntent(demo, intent.opportunity_key, false);
  const sameScope = Object.keys(intent.identity).every(k => intent.identity[k] === after.identity[k])
    && intent.activity_id === after.activity_id;
  const outcome = await demo.evaluate(async (el, i) => {
    try { const v = await el.applySceneIntent({ ...i, decision: 'readback' }); return { status: v.status, reason: v.reason }; }
    catch (e) { return { status: 'rejected', reason: e.reason }; }
  }, intent);
  result.after_restart = { same_scope: sameScope, ...outcome, scene: await demo.evaluate(sceneSnapshot) };
  if (sameScope) {
    assert.equal(outcome.status, 'unknown');
    assert.equal(wire.events.filter(r => r.key === 'scene/recover').length, 1);
  } else {
    assert.equal(outcome.reason, 'scene_intent_scope');
    assert.equal(wire.events.filter(r => r.key === 'scene/recover').length, 0);
  }
  assert.equal(result.after_restart.scene.tick, 0);
  assert.equal(wire.creates.length, 1);
  assert.equal(wire.events.filter(r => r.key === 'scene/claim').length, 1);
  assert.equal(wire.events.filter(r => r.key === 'scene/finish').length, 0);
}

async function residentRestart(page, demo, result, wire) {
  result.input = 'same_formal_scene_two_distinct_opportunities_across_native_restart';
  await demo.locator('[data-scene-layout]').selectOption('blocked');
  const previous = await lessonIntent(demo, 'b13-before-native-restart', false);
  const apply = (intent, decision) => demo.evaluate(async (el, { intent,decision }) => {
    try { const v = await el.applySceneIntent({ ...intent, decision }); return { status: v.status, reason: v.reason }; }
    catch (e) { return { status: 'rejected', reason: e.reason }; }
  }, { intent,decision });
  assert.equal((await apply(previous, 'accepted')).status, 'blocked');
  const [old] = wire.creates;
  result.old = await readTask(page, origin, old);
  assert.equal(result.old.status, 'blocked');
  await demo.evaluate(el => {
    const robot = el.nodes.robot;
    window.__v13resident = { el, host: el.activity.host, robot, root: robot._scene.getObjectByName('xiaoyu_root') };
    if (!window.__v13resident.root) throw Error('missing original Three root');
  });
  await restartNativeProcess(page, result);
  const response = await page.request.get(origin + '/api/companion/world', { timeout: 5000 });
  assert.equal(response.status(), 200);
  const world = await response.json();
  result.restarted_world = { identity_matches: Object.keys(previous.identity).every(k => previous.identity[k] === world.identity?.[k]),
    has_competing_renderer: Boolean(world.virtual?.renderer_binding), authority: world.virtual?.authority,
    note: world.virtual?.note, world_revision_scope: world.world_revision_scope };
  assert.ok(result.restarted_world.identity_matches, 'Core must resume the same simulator identity to exercise a resident renderer');
  assert.equal(result.restarted_world.has_competing_renderer, false);
  assert.equal(result.restarted_world.note, 'virtual_pose_not_yet_shared_with_core');
  const start = wire.events.length;
  const fresh = { ...previous, opportunity_key: 'b13-after-native-restart', opportunity_seq: previous.opportunity_seq + 1 };
  result.new_opportunity = await apply(fresh, 'accepted');
  await wire.finish();
  const recovery = wire.events.slice(start);
  const oldObserve = recovery.findIndex(r => r.key === 'scene/observe' && r.renderer === old.renderer.renderer_instance_id
    && [400,409].includes(r.http) && r.result === 'motion_renderer_unregistered');
  const registration = recovery.findIndex(r => r.key === 'renderer/register');
  assert.ok(oldObserve >= 0 && registration > oldObserve);
  assert.ok(recovery.slice(oldObserve + 1,registration).some(r => r.key === 'world' && r.http === 200 && r.empty_renderer));
  assert.deepEqual(recovery.filter(r => ['renderer/register','scene/bind','scene/create'].includes(r.key)).map(r => r.key),
    ['renderer/register','scene/bind','scene/create']);
  assert.equal(result.new_opportunity.status, 'blocked', result.new_opportunity.reason);
  assert.equal(wire.creates.length, 2);
  const successor = wire.creates[1];
  assert.equal(successor.task_id, 'intent-' + fresh.opportunity_key);
  assert.equal(successor.backend.instance_id, old.backend.instance_id);
  assert.notEqual(successor.renderer.renderer_instance_id, old.renderer.renderer_instance_id);
  result.successor = await readTask(page, origin, successor);
  assert.equal(result.successor.status, 'blocked');
  result.same_owners = await demo.evaluate(el => {
    const p = window.__v13resident;
    return { element: el === p.el, host: el.activity.host === p.host, robot: el.nodes.robot === p.robot,
      root: el.nodes.robot._scene.getObjectByName('xiaoyu_root') === p.root };
  });
  assert.ok(Object.values(result.same_owners).every(Boolean));
  const beforeRead = wire.events.length;
  result.original_readback = await apply(previous, 'readback');
  assert.equal(result.original_readback.status, 'unknown');
  const reads = wire.events.slice(beforeRead).filter(r => r.key.startsWith('scene/'));
  assert.deepEqual(reads.map(r => [r.key,r.id]), [['scene/recover',old.task_id]]);
  assert.equal(wire.creates.length, 2);
}

async function trial(page, name, result, wire, pins, sizes) {
  if (name === 'materials') return materialRemount(page, origin, pins, sizes, result);
  const entry = ['home','voice','direct'].includes(name) ? name : 'direct';
  const demo = await openScene(page, origin, entry, result);
  result.webgl = await webglInfo(page);
  requireRequestedWebgl(result.webgl);
  assert.ok(result.webgl?.backend);
  if (name === 'intent') return acceptedIntent(page, demo, result, wire);
  if (name === 'core-restart') return restartCore(page, demo, result, wire);
  if (name === 'core-restart-resident') return residentRestart(page, demo, result, wire);
  if (['home','voice','direct'].includes(name)) {
    await page.evaluate(recordOwner);
    await page.locator('[data-scene-close]').click();
    await page.locator('main.home-view').waitFor();
    result.scene_release = await page.evaluate(releasedOwner);
    assertRelease(result.scene_release);
    assert.equal(wire.creates.length, 0);
    return;
  }
  if (name === 'context-loss') {
    await page.waitForFunction(() => !!document.querySelector('ai-tutor-scene-demo')?.nodes.robot.getMotionBinding());
    result.context = await demo.evaluate(el => {
      const robot = el.nodes.robot, gl = robot._renderer.getContext();
      const ext = gl.getExtension('WEBGL_lose_context');
      if (!ext) throw Error('WEBGL_lose_context unavailable');
      const host = el.activity.host, old = robot.getMotionBinding();
      window.__v13ctx = { restore: () => ext.restoreContext(), events: [] };
      for (const type of ['webglcontextlost','webglcontextrestored']) gl.canvas.addEventListener(type, event => {
        const row = { type, trusted: event.isTrusted, at: performance.now(), readback: null };
        try { host.coreSnapshot(1); row.readback = 'available'; }
        catch (error) { row.readback = error.reason ?? error.message; }
        window.__v13ctx.events.push(row);
      }, { once: true });
      ext.loseContext();
      return { injected: 'WEBGL_lose_context', previous_epoch: old.execution_epoch, renderer: old.renderer_instance_id };
    });
    await page.waitForFunction(() => window.__v13ctx.events.some(e => e.type === 'webglcontextlost'));
    result.lost = await demo.evaluate(sceneSnapshot);
    assert.equal(result.lost.graphics.state, 'unavailable');
    assert.equal(result.lost.graphics.resources.raf_pending, 0);
    assert.equal(result.lost.last_draw, null);
    await page.evaluate(() => window.__v13ctx.restore());
    await page.waitForFunction(() => window.__v13ctx.events.some(e => e.type === 'webglcontextrestored'));
    await page.waitForFunction(() => document.querySelector('ai-tutor-scene-demo')?.nodes?.start.disabled === false);
    result.restored = await demo.evaluate(sceneSnapshot);
    result.context.current = await demo.evaluate(el => {
      const { renderer_instance_id, execution_epoch } = el.nodes.robot.getMotionBinding();
      const snapshot = el.activity.host.coreSnapshot(1);
      return { renderer_instance_id, execution_epoch, scene_instance_id: snapshot.scene_instance_id };
    });
    result.context.events = await page.evaluate(() => window.__v13ctx.events);
    assert.ok(result.context.events.every(e => e.trusted));
    assert.deepEqual(result.context.events.map(e => [e.type, e.readback]), [
      ['webglcontextlost', 'scene_presentation_required'], ['webglcontextrestored', 'scene_presentation_required'],
    ]);
    const restoredAt = result.context.events[1].at;
    assert.equal(result.context.current.renderer_instance_id, result.context.renderer);
    assert.ok(result.context.current.execution_epoch > result.context.previous_epoch);
    assert.equal(result.context.current.scene_instance_id, result.initial.bound);
    assert.ok(result.restored.last_draw?.meshes_match_world && result.restored.last_draw.submitted_at_ms >= restoredAt);
    assert.ok(result.restored.graphics.gpu_completed_draws > result.lost.graphics.gpu_completed_draws);
    assert.equal(wire.creates.length, 0);
    return;
  }
  if (name === 'dynamic-obstacle') await demo.locator('[data-scene-layout]').selectOption('detour');
  if (name === 'wave-claim-lost') {
    await cutClaim(page, result, true);
    await demo.evaluate(el => {
      window.__v13waveReceipts = [];
      el.nodes.robot.addEventListener('motion-receipt', e => {
        if (window.__v13waveReceipts.length < 6) window.__v13waveReceipts.push([e.detail.request_id,e.detail.receipt_seq,e.detail.status]);
      });
    });
  } else await demo.locator('input[type=checkbox]').uncheck();
  const dynamic = name.startsWith('dynamic-');
  await demo.evaluate(watchRoot, dynamic ? name : null);
  if (name === 'claim-lost') await cutClaim(page, result);
  await demo.locator(action).click();
  if (name === 'stop-reenter') {
    await page.waitForFunction(() => document.querySelector('ai-tutor-scene-demo')?.activity.host.snapshot().world.tick > 0);
    await demo.locator('[data-scene-stop]').click();
  }
  await terminal(page);
  result.end = await demo.evaluate(sceneSnapshot);
  result.sample = await page.evaluate(() => {
    const p = window.__v13frames; p.stopped = true; return { frames: p.frames, edit: p.edit, overflow: p.overflow };
  });
  assert.ok(result.sample.frames.length > 0 && !result.sample.overflow && result.sample.frames.every(p => p.agree));
  assert.equal(wire.creates.length, 1);
  result.core = await readTask(page, origin, wire.creates[0]);
  await wire.finish();
  if (dynamic) {
    const e = result.sample.edit;
    assert.ok(e?.changed && e.root_moved_before_edit && e.released_synchronously && e.after > e.before,
      'the edit occurs after real motion and synchronously retires its grant');
    const index = wire.events.findIndex(row => row.key === 'scene/observe' && row.layout === e.after);
    assert.ok(index >= 0, 'the edited world reaches Core before dependent work');
    const old = wire.claims.find(c => c.layout === e.before);
    assert.ok(old, 'observed original Core step');
    assert.ok(!wire.events.some(row => row.key === 'scene/finish' && row.step === old.id),
      'the invalidated original grant received no finish');
    assert.ok(wire.events.slice(index + 1).some(row => row.key === 'scene/status'), 'original task reconciled');
    assert.ok(['completed','blocked','cancelled','unknown'].includes(result.core.status));
    if (name === 'dynamic-remove') assert.notEqual(result.core.status, 'completed');
  } else if (name === 'wave-claim-lost') {
    assert.equal(result.fault?.upstream, 200);
    assert.equal(result.fault.status, 'authorized');
    assert.equal(wire.events.filter(r => r.key === 'motion/claim').length, 1);
    assert.equal(wire.events.filter(r => r.key === 'motion/receipt' || r.key === 'scene/cancel').length, 0);
    assert.deepEqual(await page.evaluate(() => window.__v13waveReceipts), []);
    assert.deepEqual(result.end.root, result.fault.root);
    assert.ok(!result.core.confirmed.some(row => row[0] === result.fault.id || row[1] === 'wave'));
    assert.ok(wire.events.some(r => r.key === 'motion/execution/status'));
    assert.ok(wire.events.some(r => r.key === 'scene/status'));
  } else if (name === 'claim-lost') {
    assert.equal(result.fault?.status, 'awaiting_result');
    assert.equal(result.fault.upstream, 200);
    assert.equal(wire.events.filter(row => row.key === 'scene/claim').length, 1);
    assert.deepEqual(result.end.root, result.initial.root);
    assert.equal(result.core.prefix, 0);
    assert.ok(['unknown','awaiting_result','cancelled'].includes(result.core.status));
    assert.ok(wire.events.some(row => row.key === 'scene/status'), 'read-only reconciliation on the original ID');
  } else {
    assert.ok(['cancelled','unknown'].includes(result.core.status));
    const pending = result.core.unconfirmed?.remaining ?? 0;
    if (pending > 500) assert.equal(await demo.locator(action).isDisabled(), true);
    await page.waitForTimeout(300);
    assert.deepEqual((await demo.evaluate(sceneSnapshot)).root, result.end.root);
    result.stopped = await page.evaluate(recordOwner);
    await page.locator('[data-scene-close]').click();
    await page.locator('main.home-view').waitFor();
    result.stopped_release = await page.evaluate(releasedOwner);
    assertRelease(result.stopped_release);
    await page.locator('main.home-view [data-scene-open]').click();
    await demo.locator('[data-scene-layout]').waitFor();
    await demo.locator('input[type=checkbox]').uncheck();
    result.reentry = await demo.evaluate(sceneSnapshot);
    assert.notEqual(result.reentry.renderer, result.stopped.id);
    assert.notEqual(result.reentry.bound, result.end.bound);
    await demo.locator(action).click();
    await terminal(page);
    assert.equal(wire.creates.length, 2);
    assert.notEqual(wire.creates[0].task_id, wire.creates[1].task_id);
    result.successor = await readTask(page, origin, wire.creates[1]);
    assert.equal(result.successor.status, 'completed', result.successor.reason);
    assert.ok(result.successor.effects?.arrived && result.successor.effects?.facing);
  }
}

try {
  assert.match(process.env.B_RENDERER_CANDIDATE ?? '', /^[a-f0-9]{40}$/);
  assert.match(process.env.B_RENDERER_UI_MANIFEST_SHA256 ?? '', /^[a-f0-9]{64}$/);
  report.inputs = await runnerInputs(import.meta.url, helpers);
  assert.equal(report.inputs.driver_sha256['companion-scene-v13.browser.mjs'], process.env.B_RENDERER_DRIVER_SHA256);
  await mkdir(dirname(targetDist), { recursive: true });
  await cp(sourceDist, targetDist, { recursive: true, errorOnExist: true, force: false });
  report.assets = await inspectDist(targetDist, { includeHashes: true });
  assert.equal(report.assets.files, 37);
  const names = ['whale-child.glb','whale-full.png','whale-lips.png'];
  const pins = Object.fromEntries(names.map(n => [n, report.assets.file_sha256['assets/' + n]]));
  const sizes = Object.fromEntries(await Promise.all(names.map(async n => [n,(await stat(join(targetDist,'assets',n))).size])));
  const desc = JSON.parse(await readFile(process.env.AI_TUTOR_SCENE_TEST_SERVER_FILE, 'utf8'));
  assert.equal(String(desc.port), new URL(origin).port);
  const { chromium } = await playwrightPackage();
  browser = await chromium.launch(chromiumLaunchOptions);
  browser.on('disconnected', () => { if (report.browser_events.length < 16) report.browser_events.push('disconnected'); });
  report.browser = browser.version();
  report.launch = { viewport: [1024, 1000], dpr: 0.65, headless: chromiumLaunchOptions.headless, args: chromiumLaunchOptions.args };
  monitor = await monitorBrowser(browser);
  for (const name of cases) {
    const result = { name, status: 'FAIL', errors: [], input: name.endsWith('claim-lost') ? 'upstream_accepted_response_cut'
      : name.startsWith('dynamic-') ? 'visible_manual_start_then_host_entity_edit' : 'formal_product_controls' };
    report.cases.push(result);
    const context = await browser.newContext({ viewport: { width: 1024, height: 1000 }, deviceScaleFactor: 0.65, reducedMotion: 'no-preference' });
    await context.addCookies([{ name: 'ai_tutor_local', value: desc.token, url: origin, httpOnly: true, sameSite: 'Strict' }]);
    const world = await context.request.get(origin + '/api/companion/world');
    assert.equal((await world.json()).identity?.namespace, 'simulator');
    page = await context.newPage();
    page.setDefaultTimeout(14000);
    page.on('crash', () => { result.crashed = true; });
    page.on('pageerror', e => { if (result.errors.length < 10) result.errors.push(String(e.message).slice(0, 240)); });
    const wire = wireTrace(page);
    try {
      await trial(page, name, result, wire, pins, sizes);
      assert.deepEqual(result.errors, []);
      result.status = 'PASS';
    } catch (cause) {
      result.failure = String(cause.stack || cause).slice(0, 1600);
      result.last = await page.locator(selector).evaluate(sceneSnapshot, undefined, { timeout: 1100 }).catch(() => null);
      console.error(name, result.failure);
    } finally { result.http = await wire.finish(); }
    if (result.status !== 'PASS' || name === cases.at(-1)) break;
    await context.close();
    page = null;
  }
  if (report.cases.length === cases.length && report.cases.every(c => c.status === 'PASS')) report.status = 'PASS';
  else { report.not_run = cases.slice(report.cases.length); process.exitCode = 1; }
} catch (e) { report.failure = String(e.stack || e).slice(0, 1800); process.exitCode = 1; }
finally {
  if (monitor) report.system_resources = await monitor();
  try { await saveBrowserEvidence('product-scene-v13', report, page, { captureTerminal: true }); }
  finally { await browser?.close(); }
}
