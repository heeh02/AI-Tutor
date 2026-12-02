// Optional real Playwright/Chromium/WebGL evidence. Run from repository root:
// node frontend/tests/companion-motion.browser.mjs
// Optional PLAYWRIGHT_MODULE_PATH, B_RENDERER_CHROMIUM_EXECUTABLE, B_RENDERER_EVIDENCE_DIR.
// Set B_RENDERER_HEADFUL=1 on a desktop to exercise native tab visibility.
// No model, production HTTP route, camera or physical device is used.
import assert from 'node:assert/strict';
import http from 'node:http';
import { appendFile, readFile, mkdir, writeFile } from 'node:fs/promises';
import { resolve, extname, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromiumLaunchOptions, finishInitialDraw, playwrightPackage, requestedWebglBackend } from './companion-webgl-fixture.mjs';
import { fixtureDpr, inspectDist, probeRequestedWebgl, requireRequestedWebgl, sha256, webglInfo } from './companion-v12-browser-evidence.mjs';

const frontend = fileURLToPath(new URL('../', import.meta.url));
const sourceDist = process.env.AI_TUTOR_TEST_WEB_DIST ? resolve(process.env.AI_TUTOR_TEST_WEB_DIST) : null;
const evidenceDir = resolve(process.env.B_RENDERER_EVIDENCE_DIR ?? 'target/b-renderer-browser');
const runId = new Date().toISOString().replaceAll(':', '-') + '-' + process.pid;
const runPath = resolve(evidenceDir, runId);
const upperProfile = 'xiaoyu_upper_body_v2';
const actions = ['wave', 'v2-wave', 'rest', 'nod', 'listen', 'think', 'left-keyframes', 'right-keyframes',
  'guarded-left-keyframes', 'guarded-right-keyframes'];
const barriers = ['voice', 'offscreen', 'zero-area', 'css-visibility', 'css-opacity', 'hidden-tab', 'reduced-motion',
  'character', 'profile', 'remount', 'webgl-context-loss'];
const allCases = [...actions, ...barriers, 'late-claim', 'pending-pose-expiry', 'cold-ready', 'resource-cycles',
  'cold-disposal', 'resize', 'owner-reentry', 'webgl-unavailable'];
const requested = process.env.B_RENDERER_CASES?.split(',') ?? allCases;
assert.ok(requested.length && new Set(requested).size === requested.length && requested.every(name => allCases.includes(name)),
  'Unknown or duplicate B_RENDERER_CASES');
const report = { run_id: runId, requested_backend: requestedWebglBackend, scope: 'Actual Chromium and WebGL renderer, B-local synthetic in-page authorization and receipt adapter',
  node: process.version, browser: null, webgl: null, status: 'NOT_RUN', started_at: new Date().toISOString(),
  selected: requested, served_sha256: {}, source_changes: [], cases: requested.map(name => ({ name, status: 'NOT_RUN', screenshots: [] })) };
const unavailable = message => Object.assign(new Error(message), { category: 'ENV_REQUIRED' });
const errorText = error => String(error?.stack ?? error);


function fileServer() {
  const mime = { '.html': 'text/html', '.js': 'text/javascript', '.json': 'application/json',
    '.glb': 'model/gltf-binary', '.png': 'image/png' };
  return http.createServer(async (request, response) => {
    try {
      const uri = decodeURIComponent(new URL(request.url, 'http://localhost').pathname);
      const packaged = sourceDist && !uri.startsWith('/tests/');
      const base = packaged ? resolve(sourceDist, 'assets') : frontend;
      const name = packaged && uri.startsWith('/assets/') ? uri.slice('/assets'.length) : uri;
      const path = resolve(base, '.' + name);
      if (!path.startsWith(base.endsWith(sep) ? base : base + sep) || !mime[extname(path)]) {
        response.writeHead(404).end(); return;
      }
      const content = await readFile(path);
      const hash = sha256(content);
      if (packaged && report.assets.file_sha256['assets' + name] !== hash) {
        report.source_changes.push({ uri, expected: report.assets.file_sha256['assets' + name], actual: hash });
        response.writeHead(409).end(); return;
      }
      if (report.served_sha256[uri] && report.served_sha256[uri] !== hash) report.source_changes.push(uri);
      report.served_sha256[uri] = hash;
      response.writeHead(200, { 'Content-Type': mime[extname(path)], 'Cache-Control': 'no-store' });
      response.end(content);
    } catch { response.writeHead(404).end(); }
  });
}

const waitForRig = page => page.waitForFunction(() => Boolean(window.rendererHarness?.robot.getMotionBinding()), null, { timeout: 15000 });
const twoFrames = page => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
const waitForRecentDraw = page => page.waitForFunction(() => Number.isFinite(rendererHarness.robot._lastRenderEnd)
  && performance.now() - rendererHarness.robot._lastRenderEnd < 100);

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

function checkReservation(trace, side) {
  const { reservation, held } = trace.guard;
  assert.equal(trace.guard.scope, 'real_renderer_reservation_synthetic_producer');
  assert.equal(trace.guard.side, side);
  assert.equal(reservation.guard_version, 'b_pose_guard_v1');
  assert.equal(reservation.request_id, trace.grant.request_id);
  for (const field of ['identity', 'renderer_instance_id', 'execution_epoch', 'rig_version']) {
    assert.deepEqual(reservation.binding[field], trace.grant[field]);
  }
  assert.ok(reservation.expires_at_ms > reservation.captured_at_ms
    && reservation.expires_at_ms - reservation.captured_at_ms <= 250);
  assert.equal(held.active, null);
  assert.equal(held.owners.root, 'explicit_user');
  assert.equal(held.owners[side + '_arm'], 'explicit_user');
  assert.notEqual(held.owners[(side === 'left' ? 'right' : 'left') + '_arm'], 'explicit_user');
  assert.notEqual(held.owners.expression_head, 'explicit_user');
  assert.deepEqual(held.scene.root, trace.before.root);
  assert.deepEqual(held.scene[side], trace.before[side]);
  const { joints, ownership_epoch } = reservation.joint_pose;
  assert.ok(Number.isSafeInteger(ownership_epoch) && ownership_epoch > 0);
  const coordinates = trace.guard.coordinates;
  assert.equal(coordinates.version, 'xiaoyu_joint_coordinates_v1');
  assert.equal(coordinates.side, side); assert.equal(coordinates.space, 'parent_local');
  assert.equal(coordinates.euler_order, 'XYZ'); assert.equal(coordinates.wire_angle_unit, 'degree');
  assert.ok(coordinates.path.length >= 3);
  for (const [i, node] of coordinates.path.entries()) {
    assert.equal(node.parent, i ? coordinates.path[i - 1].node : null);
    assert.ok([node.position, node.rotation_rad, node.scale].every(parts => parts.length === 3 && parts.every(Number.isFinite)));
  }
  const arm = trace.before[side], sign = side === 'left' ? -1 : 1;
  const measured = {
    ['shoulder_' + side]: { lift: sign * arm.shoulder_z, swing: arm.shoulder_x, twist: sign * arm.shoulder_y },
    ['elbow_' + side]: { bend: -arm.elbow_x },
    ['wrist_' + side]: { pitch: arm.wrist_x, yaw: sign * arm.wrist_z },
  };
  assert.deepEqual(Object.keys(joints).sort(), Object.keys(measured).sort());
  for (const [joint, axes] of Object.entries(measured)) {
    assert.equal(joints[joint].owner, 'motion');
    assert.deepEqual(Object.keys(joints[joint].axes).sort(), Object.keys(axes).sort());
    for (const [axis, degrees] of Object.entries(axes)) {
      assert.equal(joints[joint].axes[axis], coordinates.joints[joint][axis].degrees, 'coordinate descriptor must preserve the measured value');
      closeTo(joints[joint].axes[axis], degrees);
    }
  }
}

function checkGuardedStart(trace, side) {
  checkReservation(trace, side);
  const { guard } = trace, { reservation, proof } = guard;
  assert.equal(guard.confirmed.ok, true);
  const expectedAngles = {};
  for (const frame of trace.grant.plan.keyframes) {
    for (const [joint, axes] of Object.entries(frame.joints)) {
      const expected = expectedAngles[joint] ??= {};
      for (const axis of Object.keys(axes)) expected[axis] = reservation.joint_pose.joints[joint].axes[axis];
    }
  }
  assert.deepEqual(proof.start_angles, expectedAngles);
  assert.deepEqual(proof.required_joints, Object.keys(expectedAngles).sort());
  assert.equal(proof.first_frame_ms, trace.grant.plan.keyframes[0].at_ms);
  assert.equal(proof.ownership_epoch, reservation.joint_pose.ownership_epoch);
  assert.equal(proof.side, side);
  assert.equal(proof.source, 'browser_renderer_report');
  assert.ok(Number.isSafeInteger(proof.observation_seq) && proof.observation_seq > 0);
  assert.ok(proof.sample_age_ms >= 0 && proof.start_window_remaining_ms > 0
    && proof.sample_age_ms + proof.start_window_remaining_ms <= 250);
  assert.ok(guard.start_deadline_ms <= reservation.expires_at_ms);
  const first = trace.local[0];
  assert.equal(first.receipt.status, 'started');
  assert.ok(Number.isFinite(first.rendered_at_ms) && first.rendered_at_ms >= reservation.captured_at_ms
    && first.rendered_at_ms < guard.start_deadline_ms, 'first positive draw must finish inside its original start window');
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
  if (key.startsWith('guarded-')) await waitForRecentDraw(page);
  const id = await request(page, key);
  await page.waitForFunction(id => rendererHarness.elapsed(id) >= 360 || rendererHarness.terminal(id), id);
  const midway = await page.evaluate(id => ({ elapsed_ms: rendererHarness.elapsed(id), active: rendererHarness.robot.getMotionSnapshot().active }), id);
  entry.at_midpoint = midway;
  // Screenshots issue a compositor capture and can stall a software GPU.
  // Actual presented joints and receipt times are recorded in-page throughout.
  await page.waitForFunction(id => rendererHarness.terminal(id), id);
  const trace = await page.evaluate(id => rendererHarness.trace(id), id);
  assert.equal(trace.grant.rig_version, entry.name === 'wave' ? 'xiaoyu_wave_v1' : upperProfile);
  checkMovement(key.replace(/^guarded-/, ''), trace);
  if (key.startsWith('guarded-')) checkGuardedStart(trace, key === 'guarded-left-keyframes' ? 'left' : 'right');
  assert.equal((await page.evaluate(id => rendererHarness.replay(id), id)).status, 'duplicate');
  if (key === 'rest') {
    const prime = (await page.evaluate(() => rendererHarness.traces())).find(r => r.key === 'prime-rest');
    checkTrace(prime, 'completed');
  }
  await screenshot(page, entry, 'completed');
}

async function interrupt(page, name) {
  switch (name) {
    case 'voice': await page.click('#voice'); return 'preempted_voice';
    case 'offscreen':
      await page.locator('#offscreen-target').evaluate(node => node.scrollIntoView({ block: 'start', behavior: 'instant' }));
      await page.waitForFunction(() => rendererHarness.robot.getBoundingClientRect().bottom <= 0);
      return 'offscreen';
    case 'zero-area':
      await page.locator('ai-tutor-robot').evaluate(node => {
        node.style.cssText = 'width:0!important;height:0!important;min-width:0!important;min-height:0!important';
        const rect = node.getBoundingClientRect();
        if (rect.width || rect.height) throw Error('Element still has area');
      });
      return 'offscreen';
    case 'css-visibility':
    case 'css-opacity':
      await page.locator('#robot-stage').evaluate((stage, name) => {
        const key = name === 'css-opacity' ? 'opacity' : 'visibility';
        const value = key === 'opacity' ? '0' : 'hidden';
        stage.style[key] = value;
        const rect = stage.getBoundingClientRect();
        if (getComputedStyle(stage)[key] !== value || rect.width === 0 || rect.height === 0) throw Error('CSS-hidden stage must retain its size');
      }, name);
      return 'offscreen';
    case 'reduced-motion': await page.emulateMedia({ reducedMotion: 'reduce' }); return 'reduced_motion';
    case 'character': await page.evaluate(() => rendererHarness.robot.setAttribute('character', 'whale')); return 'character_changed';
    case 'profile': await page.selectOption('#profile', 'xiaoyu_wave_v1'); return 'profile_changed';
    case 'remount': await page.evaluate(() => rendererHarness.robot.remove()); return 'unmounted';
  }
}

async function restore(page, name) {
  switch (name) {
    case 'voice': await page.click('#voice'); break;
    case 'offscreen': await page.locator('#robot-stage').evaluate(node => node.scrollIntoView({ block: 'center', behavior: 'instant' })); break;
    case 'zero-area': await page.locator('ai-tutor-robot').evaluate(node => node.removeAttribute('style')); break;
    case 'css-visibility':
    case 'css-opacity': await page.locator('#robot-stage').evaluate(node => node.removeAttribute('style')); break;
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
      const robot = rendererHarness.robot;
      const extension = robot.shadowRoot.querySelector('canvas').getContext('webgl2').getExtension('WEBGL_lose_context');
      if (!extension) return false;
      window.fixtureContextLossExtension = extension;
      // Trigger the native lost-context event after the real first frame. A
      // host round-trip can otherwise miss the active interval on a busy GPU.
      const loseAfterStart = event => {
        if (event.detail.status === 'started') {
          robot.removeEventListener('motion-receipt', loseAfterStart);
          queueMicrotask(() => extension.loseContext());
        }
      };
      robot.addEventListener('motion-receipt', loseAfterStart);
      return true;
    });
    if (!supported) throw unavailable('WEBGL_lose_context extension unavailable on the chosen browser/driver.');
  }
  const id = await request(page, name === 'voice' ? 'wave' : 'think');
  if (name !== 'webgl-context-loss') {
    await page.waitForFunction(id => rendererHarness.elapsed(id) >= 200 || rendererHarness.terminal(id), id);
    assert.equal(await page.evaluate(id => rendererHarness.terminal(id), id), null, 'preemption must occur during the action');
  }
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
    } else reason = name === 'webgl-context-loss' ? 'context_lost' : await interrupt(page, name);
    await page.waitForFunction(id => rendererHarness.terminal(id), id, { polling: 50 });
    entry.document_visibility_at_interruption = await page.evaluate(() => document.visibilityState);
  } finally {
    if (cover) { await cover.close(); await page.bringToFront(); }
  }
  const trace = await page.evaluate(id => rendererHarness.trace(id), id);
  checkTrace(trace, 'interrupted', reason);
  const retired = await page.evaluate(grant => rendererHarness.events.filter(e => e.kind === 'owner_state' && e.phase === 'retired'
    && e.binding?.renderer_instance_id === grant.renderer_instance_id && e.binding.execution_epoch === grant.execution_epoch), trace.grant);
  assert.equal(retired.length, 1, 'each invalidation must retire its owner exactly once');
  entry.retired_owner = { epoch: retired[0].binding.execution_epoch, reason: retired[0].reason };
  if (name === 'character') assert.equal(await page.evaluate(() => rendererHarness.robot.getMotionCapabilities()), null);
  assert.equal(await page.evaluate(() => rendererHarness.robot.getMotionSnapshot().active), null);
  if (['zero-area', 'offscreen', 'css-visibility', 'css-opacity', 'reduced-motion', 'webgl-context-loss', 'remount'].includes(name)) {
    const before = await diagnostics(page);
    await twoFrames(page);
    const after = await diagnostics(page);
    assert.equal(after.frame_count, before.frame_count, 'blocked renderer must stop drawing');
    assert.equal(Number(after.resources.raf_pending), 0);
    if (name.startsWith('css-')) assert.equal(after.reason, 'element_hidden');
    entry.blocked = { state: after.state, reason: after.reason, frames: after.frame_count };
  }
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
  const fresh = await request(page, 'wave');
  await page.waitForFunction(id => rendererHarness.terminal(id), fresh);
  checkTrace(await page.evaluate(id => rendererHarness.trace(id), fresh), 'completed');
  assert.equal((await page.evaluate(id => rendererHarness.trace(id).local.length, id)), 2);
  entry.restored_execution = fresh;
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

async function pendingPoseExpiryCase(page, entry) {
  await page.selectOption('#profile', upperProfile);
  await waitForRecentDraw(page);
  const id = await page.evaluate(() => rendererHarness.reserveUnsealed());
  // The page reads the real arbiter on RAF. Its production timer/frame path
  // releases custody; the fixture does not confirm, cancel or expire it.
  await page.waitForFunction(id => rendererHarness.holdReleased(id), id, { timeout: 5000 });
  const trace = await page.evaluate(id => rendererHarness.trace(id), id);
  checkReservation(trace, 'left');
  const { reservation, held_draws, released } = trace.guard;
  assert.equal(trace.guard.confirmed, undefined);
  assert.ok(held_draws.some(s => s.rendered_at_ms > reservation.captured_at_ms),
    'requires a genuine later draw while the root and arm were reserved');
  for (const reading of held_draws) {
    assert.equal(reading.active, null);
    assert.equal(reading.owners.root, 'explicit_user');
    assert.equal(reading.owners.left_arm, 'explicit_user');
    assert.deepEqual(reading.scene.root, trace.before.root);
    assert.deepEqual(reading.scene.left, trace.before.left);
  }
  assert.ok(released.at_ms >= reservation.expires_at_ms);
  assert.notEqual(released.owners.root, 'explicit_user');
  assert.notEqual(released.owners.left_arm, 'explicit_user');
  assert.equal(released.active, null);
  entry.late_unsealed_grant = await page.evaluate(id => rendererHarness.replay(id), id);
  assert.equal(entry.late_unsealed_grant.ok, false);
  assert.equal(entry.late_unsealed_grant.reason, 'pose_start_expired');
  await waitForRecentDraw(page);
  const freshId = await request(page, 'guarded-left-keyframes');
  await page.waitForFunction(id => rendererHarness.terminal(id), freshId);
  const fresh = await page.evaluate(id => rendererHarness.trace(id), freshId);
  assert.notEqual(fresh.grant.request_id, trace.grant.request_id);
  assert.deepEqual(fresh.guard.reservation.binding, reservation.binding);
  assert.ok(fresh.guard.reservation.joint_pose.ownership_epoch > reservation.joint_pose.ownership_epoch);
  checkMovement('left-keyframes', fresh);
  checkGuardedStart(fresh, 'left');
  const old = await page.evaluate(id => rendererHarness.trace(id), id);
  assert.deepEqual(old.local, []);
  assert.deepEqual(old.delivered, []);
  await screenshot(page, entry, 'fresh-request-completed');
}

const diagnostics = page => page.evaluate(() => rendererHarness.robot.getRendererDiagnostics());

async function disposeMountedRenderer(page) {
  await page.evaluate(() => rendererHarness.robot.remove());
  await twoFrames(page);
  const detached = await diagnostics(page);
  assert.deepEqual(detached.last_release, { geometries: 0, textures: 0, programs: 0, context_lost: true },
    'disposal must release the actual Three.js renderer and lose its context');
  for (const key of ['geometries', 'textures', 'programs', 'draw_calls', 'listeners', 'observers', 'timers', 'raf_pending', 'gpu_fences']) {
    assert.equal(Number(detached.resources[key]), 0, 'detached renderer resource: ' + key);
  }
  assert.equal(await page.evaluate(() => rendererHarness.robot.shadowRoot.querySelectorAll('canvas').length), 0);
  return detached;
}

async function coldDisposal(page, entry) {
  entry.cycles = [];
  for (let i = 0; i < 6; i++) {
    await page.waitForFunction(() => {
      const d = rendererHarness.robot.getRendererDiagnostics();
      return d.frame_count > 0 && d.resources.geometries > 0 && d.resources.draw_calls > 0;
    });
    const mounted = await diagnostics(page);
    const detached = await disposeMountedRenderer(page);
    entry.cycles.push({ mount: i + 1, state_at_disposal: mounted.state, allocated: mounted.resources,
      released: detached.last_release, detached: detached.resources });
    if (i < 5) await page.evaluate(() => document.querySelector('#robot-stage').append(rendererHarness.robot));
  }
  assert.deepEqual(await page.evaluate(() => rendererHarness.traces()), []);
}

async function coldReadyCase(page, entry) {
  const first = await page.evaluate(() => window.fixtureReadiness);
  assert.ok(first.some(row => row.state === 'warming' && !row.can_bind), 'cold mount must withhold the executable descriptor');
  assert.ok(first.some(row => row.state === 'ready' && row.can_bind), 'renderer did not expose its stable descriptor');
  // Reconnect the same real element. Invoke the coordinator synchronously in the
  // warming event, before the browser can present any more frames.
  const cold = await page.evaluate(() => {
    const { robot } = rendererHarness;
    robot.remove();
    let attempt;
    const probe = event => {
      if (event.detail.state !== 'warming' || attempt) return;
      attempt = { result: rendererHarness.bindCurrent(), descriptor: robot.getMotionBinding(), frames: robot.getRendererDiagnostics().frame_count };
    };
    robot.addEventListener('renderer-readiness', probe);
    document.querySelector('#robot-stage').append(robot);
    robot.removeEventListener('renderer-readiness', probe);
    return attempt;
  });
  assert.equal(cold?.descriptor, null);
  assert.equal(cold.result.status, 'rejected');
  assert.deepEqual(await page.evaluate(() => rendererHarness.traces()), []);
  await waitForRig(page);
  const ready = await diagnostics(page);
  entry.cold = { readiness: first, attempt: cold, ready };
  assert.equal(ready.state, 'ready');
  assert.ok(Number.isFinite(ready.first_draw_ms) && ready.first_ready_ms >= ready.first_draw_ms);
  assert.ok(ready.stable_draws >= 2 && ready.stable_ms > 0);
  const id = await request(page, 'wave');
  await page.waitForFunction(id => rendererHarness.terminal(id), id);
  checkTrace(await page.evaluate(id => rendererHarness.trace(id), id), 'completed');
  entry.cold.execution = id;
}

async function ownerReentry(page, entry) {
  const state = await page.evaluate(() => rendererHarness.reenterOnClaim());
  entry.handoff = state;
  assert.equal(state.old.status, 'bound');
  assert.equal(state.competing.status, 'rejected');
  assert.equal(state.replacement.status, 'bound');
  assert.ok(state.replacement.binding.execution_epoch > state.old.binding.execution_epoch);
  assert.equal(state.staleControl?.ok ?? state.staleControl, false);
  assert.equal(state.interrupted.status, 'rejected');
  assert.equal(state.fresh.status, 'accepted');
  const traces = await page.evaluate(() => rendererHarness.traces());
  assert.equal(traces.length, 2);
  assert.deepEqual(traces[0].local, []);
  assert.deepEqual(traces[0].delivered, []);
  checkTrace(traces[1], 'completed');
  const events = await page.evaluate(() => rendererHarness.events);
  assert.equal(events.filter(e => e.kind === 'owner_state' && e.phase === 'retired').length, 1);
  assert.ok(!events.some(e => e.kind === 'authorized' && e.request_id === traces[0].grant.request_id));
}

async function resizeCase(page, entry) {
  const id = await request(page, 'wave');
  await page.waitForFunction(id => rendererHarness.elapsed(id) > 0, id);
  const before = await page.evaluate(() => rendererHarness.robot.getMotionBinding());
  await page.locator('#robot-stage').evaluate(node => { node.style.width = '440px'; node.style.height = '300px'; });
  await page.waitForFunction(() => rendererHarness.robot.getBoundingClientRect().width === 440);
  await page.waitForFunction(id => rendererHarness.terminal(id), id);
  checkTrace(await page.evaluate(id => rendererHarness.trace(id), id), 'completed');
  assert.deepEqual(await page.evaluate(() => rendererHarness.robot.getMotionBinding()), before);
  entry.same_binding = before;
}

async function resourceCycles(page, entry) {
  entry.cycles = [];
  const baseline = new Map();
  for (let i = 0; i < 6; i++) {
    await waitForRig(page);
    const idle = await diagnostics(page);
    const mountMood = await page.evaluate(() => rendererHarness.robot.getPoseSnapshot().mood);
    assert.equal(mountMood, 'idle');
    const counts = ['geometries', 'textures', 'programs', 'listeners', 'observers'].map(key => idle.resources[key]);
    // The speaking indicator allocates additional geometry on its first draw.
    // Compare each ready idle mount before the action, then record its actual
    // terminal state and require zero resources from the disposed renderer.
    const key = (idle.graphics_quality ?? 'standard') + '/' + mountMood;
    if (baseline.has(key)) assert.deepEqual(counts, baseline.get(key), 'ready idle mounts drifted at the same quality');
    else baseline.set(key, counts);
    const id = await request(page, 'wave');
    const interrupt = i % 2 === 1;
    if (interrupt) {
      await page.waitForFunction(id => rendererHarness.elapsed(id) > 0, id);
      await page.click('#voice');
    }
    await page.waitForFunction(id => rendererHarness.terminal(id), id);
    checkTrace(await page.evaluate(id => rendererHarness.trace(id), id), interrupt ? 'interrupted' : 'completed',
      interrupt ? 'preempted_voice' : null);
    const active = await diagnostics(page);
    assert.ok(active.frame_count > 1 && active.frame_gaps_ms.length > 0 && active.frame_gaps_ms.length <= 120);
    assert.ok(active.resources.geometries > 0 && active.resources.draw_calls > 0 && active.resources.observers > 0);
    const quality = active.graphics_quality ?? 'standard';
    const mood = await page.evaluate(() => rendererHarness.robot.getPoseSnapshot().mood);
    assert.equal(mood, interrupt ? 'speaking' : 'idle');
    if (interrupt) await page.click('#voice');
    const detached = await disposeMountedRenderer(page);
    const times = [...active.frame_gaps_ms].sort((a, b) => a - b);
    entry.cycles.push({ index: i + 1, outcome: interrupt ? 'interrupted' : 'completed', execution: id,
      first_ready_ms: active.first_ready_ms, frames: active.frame_count, samples: times.length,
      p50_ms: times[Math.floor((times.length - 1) * 0.5)], p95_ms: times[Math.floor((times.length - 1) * 0.95)],
      max_ms: active.max_gap_ms, quality, mood, pixel_ratio: active.pixel_ratio, target_hz: active.motion_target_hz,
      ready_idle: { quality: idle.graphics_quality, resources: idle.resources },
      mounted: active.resources, detached: detached.resources, disposed_renderer: detached.last_release });
    if (i < 5) await page.evaluate(() => document.querySelector('#robot-stage').append(rendererHarness.robot));
  }
  assert.equal(new Set(entry.cycles.map(cycle => cycle.execution)).size, 6);
}

let server, browser, context;
await mkdir(runPath, { recursive: true });
try {
  if (sourceDist) report.assets = await inspectDist(sourceDist, { includeHashes: true });
  else {
    assert.ok(!process.env.B_RENDERER_CANDIDATE && !process.env.B_RENDERER_UI_MANIFEST_SHA256, 'Pinned runs require AI_TUTOR_TEST_WEB_DIST');
    report.assets = { mode: 'source_modules' };
  }
  const playwright = await playwrightPackage();
  server = fileServer();
  await new Promise((ok, fail) => { server.once('error', fail); server.listen(0, '127.0.0.1', ok); });
  try {
    browser = await playwright.chromium.launch(chromiumLaunchOptions);
  } catch (error) { throw unavailable('A compatible Chromium executable and its runtime libraries are required: ' + error); }
  report.browser = browser.version();
  await probeRequestedWebgl(browser, report);
  context = await browser.newContext({ viewport: { width: 920, height: 760 }, deviceScaleFactor: fixtureDpr, reducedMotion: 'no-preference' });
  const url = 'http://127.0.0.1:' + server.address().port + '/tests/companion-motion-browser.html';
  for (const entry of report.cases) {
    const disabled = entry.name === 'webgl-unavailable'
      ? await playwright.chromium.launch({ ...chromiumLaunchOptions, args: [...chromiumLaunchOptions.args, '--disable-webgl'] }) : null;
    const page = disabled ? await disabled.newPage() : await context.newPage();
    page.setDefaultTimeout(12000);
    entry.api_requests = []; entry.page_errors = [];
    await page.addInitScript(() => {
      window.fixtureRendererErrors = [];
      window.fixtureReadiness = [];
      document.addEventListener('renderer-readiness', event => {
        if (window.fixtureReadiness.length < 128) window.fixtureReadiness.push({ ...event.detail, at_ms: performance.now(),
          can_bind: Boolean(event.target.getMotionBinding?.()) });
      }, true);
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
      if (disabled) {
        const fallback = await page.evaluate(() => {
          const robot = rendererHarness.robot;
          const status = robot.shadowRoot.querySelector('[role=status]');
          return { state: robot.dataset.renderState, binding: robot.getMotionBinding(), diagnostics: robot.getRendererDiagnostics(),
            message: status?.innerText.trim(), visible: Boolean(status?.getClientRects().length) && !status?.hidden };
        });
        assert.equal(fallback.state, 'error');
        assert.equal(fallback.binding, null);
        assert.equal(fallback.diagnostics.state, 'unavailable');
        assert.ok(fallback.visible && fallback.message);
        assert.deepEqual(entry.api_requests, []);
        assert.deepEqual(entry.page_errors, []);
        entry.fallback = fallback; entry.status = 'PASS';
        continue;
      }
      if (await page.evaluate(() => rendererHarness.robot.dataset.renderState === 'error')) {
        const hasWebgl = await page.evaluate(() => {
          const gl = document.createElement('canvas').getContext('webgl2');
          gl?.getExtension('WEBGL_lose_context')?.loseContext();
          return Boolean(gl);
        });
        if (!hasWebgl) throw unavailable('The browser/driver cannot create a WebGL2 context.');
        throw new Error('The production renderer failed to initialize on a WebGL2-capable browser. See renderer_errors.');
      }
      if (entry.name !== 'cold-disposal') await waitForRig(page);
      entry.initial_scene = await page.evaluate(() => rendererHarness.robot.getRendererDiagnostics?.() ?? null);
      if (!entry.initial_scene) entry.legacy_fixture_prewarm = await finishInitialDraw(page);
      if (!report.webgl) {
        report.webgl = await webglInfo(page);
        requireRequestedWebgl(report.webgl);
      }
      if (actions.includes(entry.name)) await completedCase(page, entry);
      else if (barriers.includes(entry.name)) await interruptedCase(page, entry);
      else if (entry.name === 'pending-pose-expiry') await pendingPoseExpiryCase(page, entry);
      else if (entry.name === 'cold-ready') await coldReadyCase(page, entry);
      else if (entry.name === 'resource-cycles') await resourceCycles(page, entry);
      else if (entry.name === 'cold-disposal') await coldDisposal(page, entry);
      else if (entry.name === 'resize') await resizeCase(page, entry);
      else if (entry.name === 'owner-reentry') await ownerReentry(page, entry);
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
        entry.final_diagnostics = await page.evaluate(() => window.rendererHarness?.robot.getRendererDiagnostics?.() ?? null);
      } catch { /* failed pages may have no live renderer */ }
      await page.close();
      await disabled?.close();
      const result = { name: entry.name, status: entry.status, reason: entry.reason, error: entry.error?.split('\n')[0],
        first_ready_ms: entry.initial_scene?.first_ready_ms, last_gap_ms: entry.final_diagnostics?.last_gap_ms };
      await appendFile(resolve(runPath, 'progress.ndjson'), JSON.stringify(result) + '\n');
      console.log(JSON.stringify(result));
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
  if (failed || report.cleanup_error || report.source_changes.length) report.status = 'FAIL';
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
