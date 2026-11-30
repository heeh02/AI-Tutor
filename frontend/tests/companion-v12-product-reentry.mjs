import assert from 'node:assert/strict';

// Fault injection at a synchronous production DOM event. Plan/claim, the App's
// own event handlers and its authenticated Core HTTP adapter remain intact.
export async function armReentry(robot, phase) {
  await robot.evaluate((node, phase) => {
    const observe = event => {
      if (event.detail.phase !== phase) return;
      node.removeEventListener('motion-owner-state', observe);
      const before = node.getMotionOwnerState();
      window.waveReentry = { phase, request: before.request_id, pre_execution: before.execution_id,
        original_binding: before.binding, at_ms: performance.now() };
      if (phase === 'planning') node.setMotionBarrier('privacy', true);
      else node.remove();
      window.waveReentry.after = { connected: node.isConnected, binding: node.getMotionBinding(),
        owner: node.getMotionOwnerState(), local_execution: node.getMotionSnapshot().active };
    };
    node.addEventListener('motion-owner-state', observe);
  }, phase);
}

export async function verifySuppressedPlanning(page, robot, trigger, requests) {
  await armReentry(robot, 'planning');
  await trigger();
  await page.waitForFunction(() => window.waveReentry?.after?.binding === null);
  const observed = await page.evaluate(async () => {
    // Let both the Yew future queue and an authenticated Core read settle, with
    // privacy still active. The first request remains identifiable after release.
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const world = await fetch('/api/companion/world').then(r => r.json());
    return { ...window.waveReentry, identity: world.identity, receipts: window.waveLocal.length };
  });
  assert.equal(observed.phase, 'planning');
  assert.equal(observed.after.owner.phase, 'retired');
  assert.equal(observed.after.local_execution, null);
  assert.equal(observed.receipts, 0);
  assert.deepEqual(observed.identity, observed.original_binding.identity);
  assert.ok(!requests.some(r => r.path.endsWith('/motion/plan') || r.path.endsWith('/motion/claim')));
  await robot.evaluate(node => node.setMotionBarrier('privacy', false));
  await page.waitForFunction(() => {
    const control = document.querySelector('main button[data-motion-start]');
    const node = document.querySelector('main ai-tutor-robot');
    return control && !control.disabled && node?.getMotionBinding?.();
  });
  return observed;
}

export async function verifySuppressedClaim(page, robot, trigger, requests) {
  await armReentry(robot, 'claimed');
  const cancelled = page.waitForResponse(response => new URL(response.url()).pathname === '/api/companion/motion/execution/cancel'
    && response.request().method() === 'POST' && typeof response.request().postDataJSON().request_id === 'string');
  const [cancelResponse] = await Promise.all([cancelled, trigger()]);
  await page.waitForFunction(() => window.waveReentry?.after?.connected === false);
  const observed = await page.evaluate(() => window.waveReentry);
  assert.equal(observed.after.owner.phase, 'retired');
  assert.equal(observed.after.local_execution, null);
  const plans = requests.filter(r => r.path.endsWith('/motion/plan'));
  const claims = requests.filter(r => r.path.endsWith('/motion/claim'));
  assert.equal(plans.length, 1); assert.equal(claims.length, 1);
  assert.equal(claims[0].body.request_id, observed.request);
  assert.equal(plans[0].body.request_id, observed.request);
  const scope = claims[0].body;
  const cancelledRecord = await cancelResponse.json();
  assert.equal(cancelResponse.status(), 200);
  assert.equal(cancelResponse.request().postDataJSON().request_id, observed.request);
  assert.equal(cancelledRecord.request_id, observed.request);
  assert.equal(cancelledRecord.execution_id, observed.pre_execution);
  assert.deepEqual(cancelledRecord.identity, scope.expected_identity);
  assert.deepEqual(cancelledRecord.renderer, scope.renderer);
  assert.ok(['revoked_unconfirmed', 'expired_unconfirmed'].includes(cancelledRecord.status));
  assert.equal(cancelledRecord.receipt_seq, 0); assert.equal(cancelledRecord.last_receipt, null);

  const snapshot = await page.waitForFunction(async scope => {
    const response = await fetch('/api/companion/motion/execution/status', { method: 'POST',
      headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(scope) });
    const reply = await response.json();
    if (response.ok) {
      return ['revoked_unconfirmed', 'expired_unconfirmed'].includes(reply.status)
        && { route: 'execution/status', http: response.status, record: reply };
    }
    // The frozen Core rejects status on an entirely retired mount. Its
    // authenticated world still projects that same mount's last execution.
    if (response.status !== 400 || reply.detail !== 'motion_renderer_mismatch') {
      throw Error('Unexpected Core status rejection: ' + response.status + ' ' + reply.detail);
    }
    const worldResponse = await fetch('/api/companion/world', { cache: 'no-store' });
    if (worldResponse.status !== 200) throw Error('Authenticated world unavailable: ' + worldResponse.status);
    const world = await worldResponse.json();
    if (world.virtual?.mount_state !== 'retired') return false;
    return { route: 'world', http: worldResponse.status, status_http: response.status, status_detail: reply.detail,
      identity: world.identity, renderer: world.virtual.renderer_binding, record: world.virtual.active_plan };
  }, scope, { polling: 200, timeout: 8000 });
  const readback = await snapshot.jsonValue();
  if (readback.route === 'world') {
    assert.deepEqual(readback.identity, scope.expected_identity);
    assert.deepEqual(readback.renderer, scope.renderer);
  }
  const core = readback.record;
  assert.ok(core && ['revoked_unconfirmed', 'expired_unconfirmed'].includes(core.status));
  assert.equal(core.request_id, observed.request);
  assert.equal(core.execution_id, observed.pre_execution);
  assert.deepEqual(core.identity, scope.expected_identity);
  assert.deepEqual(core.renderer, scope.renderer);
  assert.equal(core.receipt_seq, 0); assert.equal(core.last_receipt, null); assert.equal(core.actuator_execution, false);
  assert.deepEqual(await page.evaluate(() => window.waveLocal), []);
  assert.ok(!requests.some(r => r.path.endsWith('/motion/receipt')));
  return { phase: 'claimed', original_request: observed.request, callback_after: observed.after,
    core: { state: core.status, source: core.source, request_id: core.request_id, execution_id: core.execution_id,
      receipt_seq: core.receipt_seq, last_receipt: core.last_receipt, cancellation_http: cancelResponse.status(),
      read_route: readback.route, read_http: readback.http, status_http: readback.status_http, status_detail: readback.status_detail },
    plans: plans.length, claims: claims.length, receipts: [] };
}
