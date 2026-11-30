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
  await trigger();
  await page.waitForFunction(() => window.waveReentry?.after?.connected === false);
  const observed = await page.evaluate(() => window.waveReentry);
  assert.equal(observed.after.owner.phase, 'retired');
  assert.equal(observed.after.local_execution, null);
  const plans = requests.filter(r => r.path.endsWith('/motion/plan'));
  const claims = requests.filter(r => r.path.endsWith('/motion/claim'));
  assert.equal(plans.length, 1); assert.equal(claims.length, 1);
  assert.equal(claims[0].body.request_id, observed.request);
  assert.equal(plans[0].body.request_id, observed.request);
  const status = await page.waitForFunction(async body => {
    const r = await fetch('/api/companion/motion/execution/status', { method: 'POST',
      headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
    if (!r.ok) throw Error('Core could not identify the claimed execution: ' + r.status);
    const state = await r.json();
    return ['revoked_unconfirmed', 'expired_unconfirmed'].includes(state.status) && state;
  }, claims[0].body, { polling: 200, timeout: 8000 });
  const core = await status.jsonValue();
  assert.equal(core.request_id, observed.request);
  assert.equal(core.execution_id, observed.pre_execution);
  assert.equal(core.last_receipt, null); assert.equal(core.receipt_seq, 0); assert.equal(core.actuator_execution, false);
  assert.deepEqual(await page.evaluate(() => window.waveLocal), []);
  assert.ok(!requests.some(r => r.path.endsWith('/motion/receipt')));
  return { phase: 'claimed', original_request: observed.request, callback_after: observed.after,
    core: { state: core.status, source: core.source }, plans: plans.length, claims: claims.length, receipts: [] };
}
