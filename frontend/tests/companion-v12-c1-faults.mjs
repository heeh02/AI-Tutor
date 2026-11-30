import assert from 'node:assert/strict';

export const faultCases = ['register-drop', 'observe-drop', 'claim-drop', 'terminal-drop', 'cancel-drop', 'started-revoked', 'register-401',
  'claim-409', 'claim-503', 'offline', 'late-cancel', 'wrong-rig', 'pose-delay', 'pose-one-ulp'];

// Installs at the transport's HTTP boundary on the disposable simulator page.
// post-commit faults keep the real Core result for an independent audit. The
// coordinator only receives the injected result and cannot read the audit.
export function installFaultProbe() {
  const raw = c1.send;
  c1.raw = raw;
  c1.attempts = [];
  c1.inflight = 0;
  c1.send = async (op, body, context) => {
    if (c1.attempts.length >= 256) throw Error('HTTP attempt trace exceeded its bound');
    const started = performance.now();
    const row = { op, body: structuredClone(body) };
    c1.attempts.push(row);
    c1.inflight++;
    try {
      const f = c1.fault;
      const matches = f && op === f.op && (!f.seq || body.receipt_seq === f.seq) && f.remaining > 0;
      if (matches) {
        f.remaining--;
        row.injected = f.mode;
        if (f.mode === 'status') {
          row.injected_http_status = f.status;
          return { status: f.status, body: { detail: f.detail } };
        }
        if (f.mode === 'hold-request') await new Promise(resolve => { c1.releaseFault = resolve; });
        if (f.mode === 'no-cookie') context = { ...context, credentials: 'omit' };
      }
      const reply = await raw(op, body, context);
      row.core_status = reply.status;
      row.core_execution = reply.body.execution_id;
      row.core_phase = reply.body.status;
      row.core_replay = reply.body.replay;
      row.core_seq = reply.body.receipt_seq;
      if (matches && ['drop-reply', 'revoke-after-start', 'one-ulp', 'delay-reply'].includes(f.mode)
          && reply.status !== 200) throw Error('Required upstream success was not observed');
      if (matches && f.mode === 'revoke-after-start') {
        const { contract_version, expected_identity, renderer } = body;
        const cancellation = await raw('cancel', { contract_version, expected_identity, renderer,
          request_id: reply.body.request_id, reason: 'explicit_cancel' });
        row.core_revocation = cancellation.body.status;
        throw TypeError('Started response lost after independent Core revocation');
      }
      if (matches && f.mode === 'drop-reply') throw TypeError('Response lost after the simulator committed');
      if (matches && f.mode === 'delay-reply') await new Promise(resolve => setTimeout(resolve, 350));
      if (matches && f.mode === 'one-ulp') {
        const changed = structuredClone(reply);
        const axis = Object.values(changed.body.pose_binding.start_angles)[0];
        const key = Object.keys(axis)[0];
        const value = new DataView(new ArrayBuffer(8));
        value.setFloat64(0, axis[key]);
        value.setBigUint64(0, value.getBigUint64(0) + 1n);
        row.original_angle = axis[key];
        axis[key] = value.getFloat64(0);
        row.changed_angle = axis[key];
        return changed;
      }
      return reply;
    } finally { row.elapsed_ms = performance.now() - started; c1.inflight--; }
  };
}

const spec = {
  'register-drop': { op: 'register', mode: 'drop-reply' },
  'observe-drop': { op: 'observe', mode: 'drop-reply' },
  'claim-drop': { op: 'claim', mode: 'drop-reply' },
  'terminal-drop': { op: 'receipt', seq: 2, mode: 'drop-reply' },
  'cancel-drop': { op: 'cancel', mode: 'drop-reply' },
  'started-revoked': { op: 'receipt', seq: 1, mode: 'revoke-after-start' },
  'register-401': { op: 'register', mode: 'no-cookie' },
  'claim-409': { op: 'claim', mode: 'status', status: 409, detail: 'motion_renderer_mismatch' },
  'claim-503': { op: 'claim', mode: 'status', status: 503, detail: 'service_unavailable', remaining: 3 },
  'pose-delay': { op: 'observe', mode: 'delay-reply' },
  'pose-one-ulp': { op: 'claim', mode: 'one-ulp' },
  'late-cancel': { op: 'cancel', mode: 'hold-request' },
};

async function idleNetwork(page) {
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(resolve)));
  await page.waitForFunction(() => c1.inflight === 0);
}

async function reports(page, id) {
  return page.evaluate(id => c1.events.filter(e => e.kind === 'receipt' && e.receipt.request_id === id)
    .map(e => [e.receipt.receipt_seq, e.receipt.status, e.receipt.elapsed_ms]), id);
}

async function lateCancel(page) {
  const old = await page.evaluate(() => c1.bridge.requestMotion({ action: 'wave', instruction: 'wave' }));
  assert.equal(old.status, 'accepted');
  await page.waitForFunction(id => c1.calls.some(c => c.op === 'receipt' && c.reply.request_id === id && c.reply.status === 'started'), old.request_id);
  await page.evaluate(() => { c1.old = c1.bridge; c1.old.cancel('explicit_cancel'); });
  await page.waitForFunction(() => Boolean(c1.releaseFault));
  await page.evaluate(() => c1.connect('companion_motion_c1_v1', 'xiaoyu_wave_v1'));
  const fresh = await page.evaluate(() => c1.bridge.requestMotion({ action: 'wave', instruction: 'wave' }));
  assert.equal(fresh.status, 'accepted');
  assert.notEqual(fresh.request_id, old.request_id);
  await page.waitForFunction(id => c1.calls.some(c => c.op === 'receipt' && c.reply.request_id === id && c.reply.status === 'started'), fresh.request_id);
  await page.evaluate(() => { c1.releaseFault(); c1.releaseFault = null; c1.old.dispose(); });
  await page.waitForFunction(id => c1.calls.some(c => c.op === 'receipt' && c.reply.request_id === id && c.reply.status === 'completed'), fresh.request_id);
  const freshReceipts = await reports(page, fresh.request_id);
  assert.deepEqual(freshReceipts.map(r => r.slice(0, 2)), [[1, 'started'], [2, 'completed']]);
  const oldReceipts = await reports(page, old.request_id);
  assert.deepEqual(oldReceipts.map(r => r.slice(0, 2)), [[1, 'started'], [2, 'interrupted']]);
  const audit = await page.evaluate(async ([oldId, freshId]) => {
    const oldCancel = c1.calls.find(c => c.op === 'cancel' && c.body.request_id === oldId);
    const freshClaim = c1.calls.find(c => c.op === 'claim' && c.body.request_id === freshId);
    const current = await c1.raw('status', freshClaim.body);
    return { old_cancel_http: oldCancel.status, old_renderer: oldCancel.body.renderer, fresh_renderer: freshClaim.body.renderer,
      fresh_status: current.body.status, execution: current.body.execution_id, fresh_grant: freshClaim.reply.execution_id };
  }, [old.request_id, fresh.request_id]);
  assert.notDeepEqual(audit.old_renderer, audit.fresh_renderer);
  assert.equal(audit.fresh_status, 'completed'); assert.equal(audit.execution, audit.fresh_grant);
  return { old: old.request_id, fresh: fresh.request_id, old_receipts: oldReceipts, fresh_receipts: freshReceipts, audit };
}

export async function runFaultCase(page, name) {
  const arm = name.startsWith('pose-');
  await idleNetwork(page);
  await page.evaluate(async ({ arm, fault }) => {
    c1.calls.length = 0; c1.events.length = 0; c1.attempts.length = 0;
    c1.fault = fault && { remaining: 1, ...fault };
    await c1.connect(arm ? 'companion_motion_c1_v2' : 'companion_motion_c1_v1', arm ? 'xiaoyu_upper_body_v2' : 'xiaoyu_wave_v1');
  }, { arm, fault: spec[name] ?? null });
  let outcome;
  try {
    if (name === 'late-cancel') outcome = await lateCancel(page);
    else if (name === 'wrong-rig') {
      outcome = await page.evaluate(async () => {
        const world = await c1.getWorld();
        const prior = world.virtual.renderer_binding;
        const res = await c1.raw('register', { contract_version: c1.contract.version, expected_identity: world.identity,
          renderer_instance_id: 'invalid-rig-browser-case', rig: { rig_id: 'xiaoyu_lite', rig_version: 'upper_limb_v1',
            named_actions: ['wave'], keyframes: { kind: 'none' } }, ...(prior ? { replaces_renderer: prior } : {}) });
        const after = await c1.getWorld();
        return { http_status: res.status, reason: res.body.detail, before: prior, after: after.virtual.renderer_binding };
      });
      assert.equal(outcome.http_status, 400);
      assert.match(outcome.reason, /rig/);
      assert.deepEqual(outcome.before, outcome.after);
    } else {
      if (name === 'offline') await page.context().setOffline(true);
      let result, delivery;
      try {
        result = await page.evaluate(arm => c1.bridge.requestMotion({ action: arm ? null : 'wave', instruction: arm ? 'left' : 'wave',
          allow_remote_fallback: false }), arm);
      } finally {
        if (name === 'offline') await page.context().setOffline(false);
      }
      const interrupts = name === 'cancel-drop' || name === 'started-revoked';
      if (name.endsWith('-drop') || interrupts) {
        assert.equal(result.status, 'accepted', JSON.stringify(result));
        if (name === 'cancel-drop') {
          await page.waitForFunction(id => c1.calls.some(c => c.op === 'receipt' && c.reply.request_id === id && c.reply.status === 'started'), result.request_id);
          await page.evaluate(() => c1.bridge.cancel('explicit_cancel'));
          await page.waitForFunction(id => c1.events.some(e => e.kind === 'cancel_delivery' && e.request_id === id), result.request_id);
        }
        await page.waitForFunction(id => c1.events.some(e => e.kind === 'receipt' && e.receipt.request_id === id
          && ['completed', 'interrupted'].includes(e.receipt.status)), result.request_id);
        await page.waitForFunction(id => c1.events.some(e => e.kind === 'receipt_delivery' && e.request_id === id && e.receipt_seq === 2),
          result.request_id);
        await idleNetwork(page);
        delivery = await page.evaluate(id => ({ terminal: c1.events.find(e => e.kind === 'receipt_delivery' && e.request_id === id && e.receipt_seq === 2),
          cancel: c1.events.find(e => e.kind === 'cancel_delivery' && e.request_id === id),
          pending: c1.bridge.snapshot().pending_receipts, owner: c1.robot.getMotionOwnerState() }), result.request_id);
        assert.equal(delivery.terminal.execution_id, result.execution_id);
        assert.equal(delivery.terminal.status, 'acknowledged');
        assert.equal(delivery.pending, 0);
      } else if (['claim-503', 'offline', 'pose-delay'].includes(name)) {
        assert.equal(result.status, 'unconfirmed', JSON.stringify(result));
      } else assert.equal(result.status, 'rejected', JSON.stringify(result));
      // Reconnection by itself is not a user gesture. Observe for longer than
      // the renderer start window and include the number of HTTP plans/claims.
      if (name === 'offline') await page.evaluate(() => new Promise(resolve => setTimeout(resolve, 400)));
      await idleNetwork(page);
      const actual = await reports(page, result.request_id);
      const calls = await page.evaluate(() => c1.attempts);
      const attempts = op => calls.filter(c => c.op === op);
      const claims = attempts('claim');
      assert.ok(attempts('plan').length <= 1);
      assert.ok(claims.length <= 2);
      assert.ok(attempts('plan').every(c => c.body.allow_remote_fallback === false));
      assert.ok(new Set(claims.map(c => JSON.stringify(c.body))).size <= 1);
      assert.ok(new Set(claims.map(c => c.core_execution).filter(Boolean)).size <= 1);
      const injected = calls.filter(c => c.injected);
      if (name !== 'offline') assert.ok(injected.length > 0, 'Fault was not exercised: ' + name);
      if (name === 'register-401') {
        assert.deepEqual(injected.map(c => c.core_status), [401]);
        assert.equal(result.reason, 'authentication_required');
      }
      if (name === 'claim-409') { assert.equal(claims.length, 1); assert.equal(result.reason, 'request_rejected'); }
      if (name === 'offline' || name === 'register-401') assert.equal(attempts('plan').length, 0);
      if (name === 'pose-delay') { assert.equal(claims.length, 0); assert.ok(injected[0].elapsed_ms > 250); }
      if (name === 'pose-one-ulp') assert.notEqual(injected[0].original_angle, injected[0].changed_angle);
      if (name === 'register-drop' || name === 'observe-drop') {
        const retried = attempts(spec[name].op);
        assert.equal(retried.length, 2); assert.deepEqual(retried[0].body, retried[1].body);
        assert.deepEqual(retried.map(c => [c.core_status, c.core_replay]), [[200, false], [200, true]]);
      }
      if (name === 'claim-drop') {
        assert.equal(claims.length, 2); assert.ok(attempts('status').length >= 1);
        assert.deepEqual(claims.map(c => [c.core_status, c.core_phase, c.core_replay]), [[200, 'authorized', false], [200, 'authorized', true]]);
      }
      if (name === 'terminal-drop') {
        assert.ok(attempts('status').length >= 1);
        assert.ok(attempts('receipt').filter(c => c.body.receipt_seq === 2).length <= 2);
        assert.equal(injected[0].core_phase, 'completed'); assert.equal(injected[0].core_seq, 2);
        assert.equal(delivery.owner.phase, 'terminal'); assert.equal(delivery.owner.outcome, 'completed');
      }
      if (name === 'cancel-drop') {
        assert.ok(attempts('cancel').length >= 1 && attempts('cancel').length <= 2);
        assert.equal(new Set(attempts('cancel').map(c => JSON.stringify(c.body))).size, 1);
        assert.equal(injected[0].core_status, 200); assert.equal(delivery.cancel?.status, 'sent');
      }
      if (name === 'started-revoked') {
        assert.equal(injected[0].core_revocation, 'revoked_unconfirmed');
        assert.ok(attempts('status').length >= 1);
      }
      if (result.status === 'accepted') {
        const expected = interrupts ? 'interrupted' : 'completed';
        assert.deepEqual(actual.map(r => r.slice(0, 2)), [[1, 'started'], [2, expected]]);
        const status = await page.evaluate(async body => (await c1.raw('status', body)).body, claims[0].body);
        assert.equal(status.status, expected); assert.equal(status.execution_id, claims.at(-1).core_execution);
        assert.equal(status.source, 'browser_renderer_report'); assert.equal(status.actuator_execution, false);
      } else {
        assert.deepEqual(actual, []);
        assert.equal(await page.evaluate(() => c1.robot.getMotionSnapshot().active), null);
      }
      let declinedLease;
      if (name === 'pose-one-ulp') {
        // Core granted a lease but the local pose seal refused it. A revoked,
        // unreported execution still blocks another claim until its original
        // deadline. Do not synthesize a terminal to free it for the next case.
        declinedLease = await page.evaluate(async body => {
          const response = await c1.raw('status', body);
          const lease = response.body.lease_remaining_ms;
          if (response.status !== 200 || response.body.status !== 'revoked_unconfirmed' || response.body.last_receipt !== null
              || !Number.isSafeInteger(lease) || lease < 0 || lease > 3200) throw Error('Unexpected Core unconfirmed lease');
          await new Promise(resolve => setTimeout(resolve, lease + 1));
          return { status: response.body.status, lease_remaining_ms: lease, last_receipt: response.body.last_receipt };
        }, claims[0].body);
      }
      outcome = { result, receipts: actual, delivery, calls: calls.map(c => ({ op: c.op, injected: c.injected,
        status: c.core_status, injected_http_status: c.injected_http_status, core_phase: c.core_phase, core_revocation: c.core_revocation,
        execution: c.core_execution, replay: c.core_replay, seq: c.body.receipt_seq, elapsed_ms: c.elapsed_ms })),
        ...(name === 'pose-one-ulp' ? { before: injected[0].original_angle, after: injected[0].changed_angle,
          core_lease: declinedLease } : {}) };
    }
    return outcome;
  } finally {
    await page.context().setOffline(false);
    await page.evaluate(() => { c1.releaseFault?.(); c1.fault = null; c1.bridge?.dispose(); });
  }
}
