import assert from 'node:assert/strict';
import { test } from 'node:test';
import { CompanionExecutionBridge, PLAN_BUDGET_MS, RECEIPT_TIMEOUT_MS } from '../companion-execution-bridge.js';
import { MotionExecutionController } from '../companion-motion-controller.js';
import fixture from './fixtures/b-renderer-wave-v1.json' with { type: 'json' };
import upperFixture from './fixtures/b-renderer-upper-body-v2.json' with { type: 'json' };

// Actual controller, deterministic local clock, fake transport and renderer port.
// Actual Three.js node application is covered by robot-companion.test.mjs.
const IDENTITY = fixture.binding.identity;
const CONTRACT = { version: 'synthetic-adapter-test-only', commit_sha: '0'.repeat(40) };
const deferred = () => {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
};
const drain = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); };

test('extended named requests retain click action and use the same receipt path', async () => {
  for (const action of ['rest', 'nod', 'listen', 'think']) {
    const s = setup({}, 'xiaoyu_upper_body_v2');
    assert.equal((await s.bridge.requestMotion({ action })).status, 'accepted');
    assert.equal(s.calls.plan[0].action, action);
    assert.equal(s.calls.claim[0].action, action);
    assert.equal(Object.hasOwn(s.calls.claim[0], 'plan'), false);
    for (let i = 0; i < 12; i++) s.advance(100, true);
    await drain();
    assert.deepEqual(s.robot.receipts.map(value => value.status), ['started', 'completed']);
    assert.equal(s.bridge.snapshot().pending_receipts, 0);
    s.bridge.dispose();
  }
});

test('explicit keyframe request reaches the live preflight port only on the v2 profile', async () => {
  let s;
  s = setup({ claim: async request => ({ ...s.grant(request), plan: {
    ...structuredClone(upperFixture.plans[4]), plan_id: request.request_id,
  } }) }, 'xiaoyu_upper_body_v2');
  assert.equal((await s.bridge.requestMotion({ action: null })).status, 'accepted');
  assert.equal(s.calls.plan[0].action, null);
  for (let i = 0; i < 15; i++) s.advance(100, true);
  await drain();
  assert.equal(s.robot.receipts.at(-1).status, 'completed');
  s.bridge.dispose();
  const old = setup();
  for (const action of [null, 'rest', 'nod', 'listen', 'think', 'walk_to']) {
    assert.equal((await old.bridge.requestMotion({ action })).reason, 'unsupported_action');
  }
  assert.equal(old.calls.plan.length, 0);
  old.bridge.dispose();
});

test('wave convenience and explicit intent reject a differently authorized action', async () => {
  let s;
  s = setup({ claim: async request => {
    const grant = s.grant(request);
    grant.plan.action = 'nod';
    return grant;
  } }, 'xiaoyu_upper_body_v2');
  assert.equal((await s.bridge.requestWave({ action: 'nod' })).reason, 'invalid_authorization');
  assert.equal(s.calls.plan[0].action, 'wave');
  assert.equal(s.robot.executeCalls, 0);
  s.bridge.dispose();
});

test('reentrant bind cannot adopt a new coordinator after cancelling the old identity', () => {
  const s = setup();
  let replacement;
  const identity = { ...IDENTITY, generation: IDENTITY.generation + 1 };
  s.robot.addEventListener('motion-binding-change', () => {
    if (replacement) return;
    s.robot.binding.rig_version = 'xiaoyu_upper_body_v2';
    replacement = new CompanionExecutionBridge({ robot: s.robot, clock: s.clock });
    assert.equal(replacement.bind(identity).status, 'bound');
  }, { once: true });
  assert.equal(s.bridge.bind(identity).reason, 'binding_owned');
  const captured = replacement.snapshot().binding;
  s.bridge.dispose();
  assert.deepEqual(s.robot.getMotionBinding(), captured);
  replacement.dispose();
});

test('stale event detail cannot erase the coordinator bound by an earlier listener', () => {
  const robot = new RendererPort(() => 1000);
  let replacement;
  const attempts = [];
  robot.addEventListener('motion-binding-change', () => {
    attempts.push(replacement.bind(IDENTITY));
  });
  replacement = new CompanionExecutionBridge({ robot });
  robot.dispatchEvent(new CustomEvent('motion-binding-change', { detail: { binding: null, reason: 'visible' } }));
  assert.deepEqual(replacement.snapshot().binding, robot.controller.snapshot().binding);
  replacement.dispose();
  assert.deepEqual(attempts.map(result => result.ok ? result.status : result.reason), ['bound', 'disposed']);
  assert.equal(robot.controller.snapshot().binding, null, 'teardown cannot rebind in its synchronous event');
});

test('dispose cancels actual held execution even before the hidden renderer callback runs', async () => {
  const s = setup();
  await s.bridge.requestWave();
  s.advance(100, true);
  s.robot.getMotionSnapshot = () => s.robot.controller.snapshot();
  s.robot.getMotionBinding = () => null; // document.hidden made only readiness unavailable
  s.bridge.dispose();
  assert.equal(s.robot.controller.snapshot().active, null);
  assert.equal(s.robot.controller.snapshot().binding, null);
  assert.deepEqual(s.robot.receipts.map(receipt => receipt.status), ['started', 'interrupted']);
  await drain();
  assert.equal(s.bridge.snapshot().pending_receipts, 0);
});

test('actual lifecycle terminal is sent before server mount retirement, including idle registration', async () => {
  const order = [];
  const s = setup({ receipt: async receipt => { order.push(receipt.status); return { ...receipt, accepted: true }; },
    cancel: async request => { order.push(request.reason); return { cancelled: true }; } });
  await s.bridge.requestWave();
  s.advance(100, true);
  s.robot.cancelMotion('hidden');
  await drain();
  assert.deepEqual(order, ['started', 'interrupted', 'hidden']);
  assert.equal(s.calls.cancel.length, 1);
  assert.equal(s.calls.cancel[0].execution_epoch, 1);
  s.bridge.dispose();
  const idle = setup();
  idle.robot.cancelMotion('unmounted');
  await drain();
  assert.equal(idle.calls.cancel.length, 1);
  assert.equal(idle.calls.cancel[0].reason, 'unmounted');
  assert.match(idle.calls.cancel[0].request_id, /^retire-/);
  idle.bridge.dispose();
});

test('pending planning cancellation never waits on an unrelated hung old receipt', async () => {
  const oldReceipt = deferred(), laterPlan = deferred();
  let planned = 0;
  const s = setup({ receipt: () => oldReceipt.promise,
    plan: async request => ++planned === 1 ? { status: 'planned_only', request_id: request.request_id } : laterPlan.promise });
  await s.bridge.requestWave();
  for (let i = 0; i < 12; i++) s.advance(100, true);
  await drain();
  assert.equal(s.bridge.snapshot().pending_receipts, 2);
  const waiting = s.bridge.requestWave({ allow_remote_fallback: true });
  await drain();
  s.bridge.cancel('cancelled');
  await drain();
  assert.equal(s.calls.cancel.length, 1);
  assert.equal(s.calls.cancel[0].request_id, 'request-2');
  assert.equal((await waiting).ok, false);
  assert.equal(s.bridge.snapshot().pending_receipts, 2, 'old facts remain unconfirmed');
  s.advance(RECEIPT_TIMEOUT_MS);
  await drain();
  s.bridge.dispose();
});

test('definitively inadmissible old receipts remain unconfirmed and cannot block a new mount', async () => {
  const s = setup({ receipt: async receipt => ({ ...receipt, accepted: false,
    unconfirmable: true, reason: 'motion_renderer_mismatch' }) });
  await s.bridge.requestWave();
  s.advance(100, true);
  s.robot.cancelMotion('hidden');
  await drain();
  assert.equal(s.bridge.snapshot().pending_receipts, 0);
  assert.equal(s.events.filter(event => event.kind === 'receipt_delivery'
    && event.status === 'acknowledged').length, 0);
  assert.equal(s.events.filter(event => event.kind === 'receipt_delivery'
    && event.reason === 'motion_renderer_mismatch').length, 2);
  assert.equal(s.bridge.bind(IDENTITY).ok, true);
  assert.equal((await s.bridge.requestWave()).status, 'accepted');
  s.bridge.dispose();
});

test('Core rejecting a first-frame pose stops only the still-owned live execution', async () => {
  for (const reason of ['motion_start_pose_epoch', 'motion_start_pose_stale',
    'motion_execution_revoked', 'motion_execution_expired']) {
    const s = setup({ receipt: async receipt => receipt.status === 'started'
      ? { ...receipt, accepted: false, unconfirmable: true, reason }
      : { ...receipt, accepted: true } });
    await s.bridge.requestWave();
    s.advance(20, true);
    await drain();
    await s.bridge.flushReceipts();
    assert.equal(s.robot.controller.snapshot().active, null);
    assert.equal(s.bridge.snapshot().binding, null);
    assert.deepEqual(s.robot.receipts.map(receipt => receipt.status), ['started', 'interrupted']);
    assert.equal(s.robot.receipts.at(-1).reason, 'pose_guard_invalidated');
    assert.equal(s.events.some(event => event.kind === 'receipt_delivery'
      && event.receipt_seq === 1 && event.status === 'acknowledged'), false);
    assert.equal(s.events.some(event => event.kind === 'receipt_delivery'
      && event.receipt_seq === 1 && event.status === 'unconfirmed' && event.reason === reason), true);
    s.bridge.dispose();
  }
});

test('a delayed first-frame pose rejection cannot cancel a newer bound action', async () => {
  const first = deferred();
  const s = setup({ receipt: async receipt => receipt.request_id === 'request-1' && receipt.status === 'started'
    ? first.promise : { ...receipt, accepted: true } });
  await s.bridge.requestWave();
  s.advance(20, true);
  await drain();
  const old = s.calls.receipt[0];
  s.robot.cancelMotion('hidden');
  assert.equal(s.bridge.bind({ ...IDENTITY, generation: IDENTITY.generation + 1 }).ok, true);
  assert.equal((await s.bridge.requestWave()).status, 'accepted');
  const current = s.robot.getMotionBinding();
  first.resolve({ ...old, accepted: false, unconfirmable: true, reason: 'motion_start_pose_stale' });
  await drain();
  await s.bridge.flushReceipts();
  assert.deepEqual(s.robot.getMotionBinding(), current);
  assert.equal(s.robot.controller.snapshot().active.request_id, 'request-2');
  assert.equal(s.robot.receipts.filter(receipt => receipt.reason === 'pose_guard_invalidated').length, 0);
  s.bridge.dispose();
});

test('a superseded mount or an acknowledged historical start ends only the local live grant', async () => {
  for (const ack of [
    { accepted: false, unconfirmable: true, reason: 'motion_renderer_mismatch' },
    { accepted: false, unconfirmable: true, reason: 'motion_identity_mismatch' },
    { accepted: true, authority_lost: 'motion_execution_revoked' },
    { accepted: true, authority_lost: 'motion_execution_expired' },
  ]) {
    const s = setup({ receipt: async r => ({ ...r, ...(r.status === 'started' ? ack : { accepted: true }) }) });
    await s.bridge.requestWave();
    s.advance(25, true);
    await drain();
    assert.equal(s.robot.controller.snapshot().active, null);
    assert.deepEqual(s.robot.receipts.map(r => [r.status, r.reason]), [['started', null], ['interrupted', 'preempted']]);
    assert.equal(s.events.find(e => e.kind === 'receipt_delivery' && e.receipt_seq === 1).status,
      ack.accepted ? 'acknowledged' : 'unconfirmed');
    s.bridge.dispose();
  }
});

class RendererPort extends EventTarget {
  constructor(clock, profile = 'xiaoyu_wave_v1') {
    super();
    this.clock = clock;
    this.binding = { identity: null, renderer_instance_id: 'synthetic-mount-1',
      execution_epoch: 1, rig_version: profile };
    this.executeCalls = 0;
    this.receipts = [];
    this.controller = new MotionExecutionController({ clock, onReceipt: receipt => {
      this.receipts.push(receipt);
      this.dispatchEvent(new CustomEvent('motion-receipt', { detail: receipt }));
    } });
  }
  getMotionBinding() { return structuredClone(this.binding); }
  bindMotion(binding) {
    if (binding.renderer_instance_id !== this.binding.renderer_instance_id
      || binding.execution_epoch !== this.binding.execution_epoch) return { ok: false };
    const result = this.controller.bind(binding);
    if (result.ok) this.binding = structuredClone(binding);
    return result;
  }
  executeMotion(grant) {
    this.executeCalls++;
    // This port exercises async routing, not real joint reachability. The
    // component suite checks actual Three.js first-pose/axis preflight.
    return this.controller.admit(grant, this.clock(), () => true);
  }
  present() { this.controller.advance(this.clock()); this.controller.presented(this.clock()); }
  cancelMotion(reason) {
    this.controller.invalidate(reason);
    this.binding.identity = null;
    this.binding.execution_epoch++;
    this.dispatchEvent(new CustomEvent('motion-binding-change', { detail: { binding: this.getMotionBinding(), reason } }));
  }
  invalidateMotion(reason) { this.cancelMotion(reason); }
}

function setup(overrides = {}, profile = 'xiaoyu_wave_v1', configure = () => {}) {
  let time = 1000, nextId = 0;
  const timers = new Map();
  let nextTimer = 0;
  const calls = { register: [], plan: [], claim: [], cancel: [], receipt: [] };
  const events = [];
  const clock = () => time;
  const robot = new RendererPort(clock, profile);
  configure(robot);
  const grant = request => ({
    bridge_version: 'b_renderer_v1', status: 'authorized', identity: request.identity,
    renderer_instance_id: request.renderer_instance_id, execution_epoch: request.execution_epoch,
    rig_version: request.rig_version, request_id: request.request_id,
    execution_id: `execution-${request.request_id}`, deadline_ms: time + 5000, source: 'explicit_user',
    plan: { protocol_version: 1, plan_id: request.request_id, duration_ms: 1200,
      action: Object.hasOwn(request, 'action') ? request.action : 'wave', root_motion: { kind: 'stay' }, keyframes: [] },
  });
  const implementations = {
    plan: async request => ({ status: 'planned_only', request_id: request.request_id }),
    claim: async request => grant(request),
    cancel: async () => ({ cancelled: true }),
    receipt: async receipt => ({ ...receipt, accepted: true }),
    ...overrides,
  };
  const transport = Object.fromEntries(Object.entries(implementations).map(([name, fn]) =>
    [name, async request => { calls[name].push(request); return fn(request); }]));
  const bridge = new CompanionExecutionBridge({ robot, transport, clock, contract: CONTRACT,
    onEvent: event => events.push(event), requestId: () => `request-${++nextId}`,
    schedule: (fn, delay) => { const id = ++nextTimer; timers.set(id, { fn, at: time + delay }); return id; },
    unschedule: id => timers.delete(id) });
  assert.equal(bridge.bind(IDENTITY).ok, true);
  const advance = (ms, present = false) => {
    time += ms;
    for (const [id, timer] of [...timers]) if (timer.at <= time) { timers.delete(id); timer.fn(); }
    if (present) robot.present();
  };
  return { bridge, robot, calls, events, clock, grant, advance, timers };
}

test('saved candidate is claimed by ID; only rendered execution produces receipts', async () => {
  const s = setup();
  const result = await s.bridge.requestWave();
  assert.equal(result.status, 'accepted');
  assert.equal(s.calls.plan.length, 1);
  assert.equal(s.calls.claim.length, 1);
  assert.equal('plan' in s.calls.claim[0], false, 'client must not resubmit a plan body to claim');
  assert.equal(s.calls.plan[0].allow_remote_fallback, false);
  assert.equal(s.calls.plan[0].deadline_ms - s.calls.plan[0].started_at_ms, PLAN_BUDGET_MS);
  assert.equal(s.robot.receipts.length, 0, 'scheduling is not presentation');
  s.robot.present();
  for (let i = 0; i < 72; i++) s.advance(1000 / 60, true);
  await drain();
  assert.deepEqual(s.robot.receipts.map(value => value.status), ['started', 'completed']);
  assert.deepEqual(s.calls.receipt.map(value => value.receipt_seq), [1, 2]);
  assert.equal(s.bridge.snapshot().pending_receipts, 0);
  assert.equal(s.bridge.snapshot().active_executions, 0);
  s.bridge.dispose();
});

test('planned_only is never execution authorization', async () => {
  const s = setup({ claim: async request => ({ request_id: request.request_id, status: 'planned_only' }) });
  const result = await s.bridge.requestWave();
  await drain();
  assert.equal(result.reason, 'invalid_authorization');
  assert.equal(s.robot.executeCalls, 0);
  assert.equal(s.calls.cancel.length, 1);
  s.bridge.dispose();
});

test('cancel before adapter dispatch sends no planning or claim operation', async () => {
  const s = setup();
  const waiting = s.bridge.requestWave();
  s.bridge.cancel('cancelled');
  assert.equal((await waiting).reason, 'cancelled');
  assert.equal(s.calls.plan.length, 0);
  assert.equal(s.calls.claim.length, 0);
  assert.equal(s.robot.executeCalls, 0);
  s.bridge.dispose();
});

test('planning timeout explicitly cancels; adapter ignoring abort cannot revive request', async () => {
  const later = deferred();
  const s = setup({ plan: () => later.promise });
  const waiting = s.bridge.requestWave();
  await drain();
  const request = s.calls.plan[0];
  s.advance(PLAN_BUDGET_MS);
  assert.equal((await waiting).reason, 'planning_timeout');
  assert.equal(request.signal.aborted, true);
  later.resolve({ status: 'planned_only', request_id: request.request_id });
  await drain();
  assert.equal(s.calls.cancel[0].reason, 'planning_timeout');
  assert.equal(s.calls.claim.length, 0);
  assert.equal(s.robot.executeCalls, 0);
  s.bridge.dispose();
});

test('same learner new activity and old mount reject late claim without a second wave', async () => {
  const later = deferred();
  const s = setup({ claim: () => later.promise });
  const originalBinding = s.bridge.snapshot().binding;
  const waiting = s.bridge.requestWave({ binding: originalBinding });
  await drain();
  const oldGrant = s.grant(s.calls.claim[0]);
  s.bridge.bind({ ...IDENTITY, session_id: 'synthetic-new-session', generation: 2 });
  assert.equal((await waiting).reason, 'identity_changed');
  later.resolve(oldGrant);
  await drain();
  assert.equal(s.robot.executeCalls, 0);
  assert.equal((await s.bridge.requestWave({ binding: originalBinding })).reason, 'stale_binding');
  s.bridge.dispose();
});

test('receipt outage retains ordered facts; retry does not replay rendering', async () => {
  let reachable = false;
  const s = setup({ receipt: async receipt => {
    if (!reachable) throw new Error('synthetic outage');
    return { ...receipt, accepted: true };
  } });
  await s.bridge.requestWave();
  s.advance(1000 / 60, true);
  await drain();
  s.bridge.cancel('voice');
  await drain();
  assert.equal(s.bridge.snapshot().pending_receipts, 2);
  assert.deepEqual(s.robot.receipts.map(value => value.status), ['started', 'interrupted']);
  assert.equal(s.events.some(value => value.kind === 'receipt_delivery' && value.status === 'acknowledged'), false);
  reachable = true;
  assert.deepEqual(await s.bridge.flushReceipts(), { pending: 0 });
  assert.deepEqual(s.calls.receipt.slice(-2).map(value => value.receipt_seq), [1, 2]);
  assert.equal(s.robot.executeCalls, 1);
  s.bridge.dispose();
});

test('mismatched acknowledgement cannot erase an undelivered receipt', async () => {
  const s = setup({ receipt: async receipt => ({ ...receipt, accepted: true, execution_epoch: 999 }) });
  await s.bridge.requestWave();
  s.advance(1000 / 60, true);
  await drain();
  assert.equal(s.bridge.snapshot().pending_receipts, 1);
  assert.equal(s.events.some(value => value.status === 'acknowledged'), false);
  s.bridge.dispose();
});

test('dispose terminates local execution and rejects any late authorization', async () => {
  const later = deferred();
  const s = setup({ claim: () => later.promise });
  const waiting = s.bridge.requestWave();
  await drain();
  const oldGrant = s.grant(s.calls.claim[0]);
  s.bridge.dispose();
  assert.equal((await waiting).reason, 'disposed');
  later.resolve(oldGrant);
  await drain();
  assert.equal(s.robot.executeCalls, 0);
  assert.equal((await s.bridge.requestWave()).reason, 'disposed');
});

test('missing frozen-contract adapter fails closed while local greet remains independent', async () => {
  const s = setup();
  s.bridge.contract = null;
  assert.equal((await s.bridge.requestWave()).reason, 'contract_unavailable');
  assert.equal(s.calls.plan.length, 0);
  assert.equal(s.robot.executeCalls, 0);
  s.bridge.dispose();
});

test('malformed input and invalid candidate cannot silently enable remote fallback', async () => {
  const s = setup({ plan: async () => ({ status: 'planned_only', request_id: 'wrong' }) });
  assert.equal((await s.bridge.requestWave({ allow_remote_fallback: 'true' })).reason, 'invalid_request');
  assert.equal((await s.bridge.requestWave({ instruction: ' ' })).reason, 'invalid_request');
  assert.equal((await s.bridge.requestWave()).reason, 'invalid_candidate');
  assert.equal(s.calls.claim.length, 0);
  assert.equal(s.calls.plan[0].allow_remote_fallback, false);
  s.bridge.dispose();
});

test('disposing an unused or retired coordinator cannot stop a newer owner', async () => {
  const s = setup();
  const unused = new CompanionExecutionBridge({ robot: s.robot, clock: s.clock });
  await s.bridge.requestWave();
  s.advance(20, true);
  const before = s.robot.getMotionBinding();
  unused.dispose();
  assert.deepEqual(s.robot.getMotionBinding(), before);
  assert.notEqual(s.robot.controller.snapshot().active, null);
  s.robot.cancelMotion('identity_changed');
  const newer = new CompanionExecutionBridge({ robot: s.robot, clock: s.clock });
  assert.equal(newer.bind({ ...IDENTITY, generation: 2 }).ok, true);
  const current = s.robot.getMotionBinding();
  s.bridge.dispose();
  assert.deepEqual(s.robot.getMotionBinding(), current);
  newer.dispose();
});

test('renderer admission throw releases reservation without forging a terminal or duplicate cancel', async () => {
  const s = setup();
  const execute = s.robot.executeMotion.bind(s.robot);
  let first = true;
  s.robot.executeMotion = grant => {
    if (first) { first = false; throw new Error('synthetic renderer admission failure'); }
    return execute(grant);
  };
  assert.equal((await s.bridge.requestWave()).reason, 'transport_error');
  await drain();
  assert.equal(s.calls.cancel.length, 1);
  assert.equal(s.robot.receipts.length, 0);
  assert.equal(s.bridge.snapshot().active_executions, 0);
  assert.equal(s.events.some(value => value.kind === 'execution_status' && value.status === 'unconfirmed'), true);
  assert.equal(s.bridge.bind(IDENTITY).ok, true);
  assert.equal((await s.bridge.requestWave()).status, 'accepted');
  s.bridge.dispose();
});

test('reentrant cancellation during receipt upload preserves the unacknowledged terminal', async () => {
  let s;
  s = setup({ receipt: receipt => {
    if (receipt.status === 'started') {
      s.bridge.cancel('voice');
      return { ...receipt, accepted: true };
    }
    throw new Error('synthetic terminal delivery loss');
  } });
  await s.bridge.requestWave();
  s.advance(20, true);
  await drain();
  assert.deepEqual(s.calls.receipt.map(value => value.status), ['started', 'interrupted']);
  assert.equal(s.bridge.snapshot().pending_receipts, 1);
  assert.deepEqual(s.events.filter(value => value.kind === 'receipt_delivery' && value.status === 'acknowledged')
    .map(value => value.receipt_seq), [1]);
  s.bridge.dispose();
});

test('hung receipt attempt times out; late ACK cannot consume a retried head', async () => {
  const hung = deferred();
  let attempts = 0;
  const s = setup({ receipt: receipt => ++attempts === 1 ? hung.promise : { ...receipt, accepted: true } });
  await s.bridge.requestWave();
  s.advance(20, true);
  await drain();
  const old = s.calls.receipt[0];
  s.bridge.cancel('voice');
  s.advance(RECEIPT_TIMEOUT_MS);
  await drain();
  assert.equal(old.signal.aborted, true);
  assert.equal(s.bridge.snapshot().pending_receipts, 2);
  assert.deepEqual(await s.bridge.flushReceipts(), { pending: 0 });
  hung.resolve({ ...old, accepted: true });
  await drain();
  assert.deepEqual(s.events.filter(value => value.kind === 'receipt_delivery' && value.status === 'acknowledged')
    .map(value => value.receipt_seq), [1, 2]);
  s.bridge.dispose();
});

test('wrong request ACK remains unconfirmed even with matching execution and sequence', async () => {
  const s = setup({ receipt: receipt => ({ ...receipt, request_id: 'wrong', accepted: true }) });
  await s.bridge.requestWave();
  s.advance(20, true);
  await drain();
  assert.equal(s.bridge.snapshot().pending_receipts, 1);
  s.bridge.dispose();
});

test('lost local terminal releases retired owner as unknown; new activity may still run', async () => {
  const s = setup();
  await s.bridge.requestWave();
  s.advance(20, true);
  await drain();
  s.robot.removeEventListener('motion-receipt', s.bridge._onReceipt);
  s.robot.cancelMotion('hidden');
  assert.equal(s.bridge.snapshot().active_executions, 0);
  assert.equal(s.events.some(value => value.kind === 'execution_status' && value.status === 'unconfirmed'), true);
  assert.equal(s.calls.receipt.some(value => value.status === 'completed' || value.status === 'interrupted'), false);
  s.robot.addEventListener('motion-receipt', s.bridge._onReceipt);
  assert.equal(s.bridge.bind({ ...IDENTITY, session_id: 'new-session' }).ok, true);
  assert.equal((await s.bridge.requestWave()).status, 'accepted');
  s.bridge.dispose();
});

test('premature or backwards terminal is rejected and receipt payload is normalized', async () => {
  const s = setup({ receipt: async () => { throw new Error('retain synthetic queue'); } });
  await s.bridge.requestWave();
  s.advance(20, true);
  await drain();
  const started = s.robot.receipts[0];
  for (const elapsed_ms of [0, 1199, 1201]) s.robot.dispatchEvent(new CustomEvent('motion-receipt', {
    detail: { ...started, receipt_seq: 2, status: 'completed', elapsed_ms } }));
  assert.equal(s.bridge.snapshot().pending_receipts, 1);
  assert.equal(s.bridge.snapshot().active_executions, 1);
  s.robot.dispatchEvent(new CustomEvent('motion-receipt', { detail: {
    ...started, receipt_seq: 2, status: 'interrupted', reason: 'voice', private_prompt: 'must not forward',
  } }));
  assert.equal(s.bridge.snapshot().pending_receipts, 2);
  assert.equal('private_prompt' in s.bridge.outbox[1], false);
  s.bridge.dispose();
});

test('explicit user intent cannot be silently relabeled as an AI motion', async () => {
  const s = setup();
  const claim = s.bridge.transport.claim;
  s.bridge.transport.claim = async request => ({ ...(await claim(request)), source: 'ai' });
  assert.equal((await s.bridge.requestWave()).reason, 'invalid_authorization');
  assert.equal(s.robot.executeCalls, 0);
  s.bridge.dispose();
});

test('an already bound descriptor cannot be co-owned by a second coordinator', async () => {
  const s = setup();
  const other = new CompanionExecutionBridge({ robot: s.robot, clock: s.clock });
  assert.equal(other.bind(IDENTITY).reason, 'binding_owned');
  await s.bridge.requestWave();
  s.advance(20, true);
  const current = s.robot.getMotionBinding();
  other.dispose();
  assert.deepEqual(s.robot.getMotionBinding(), current);
  assert.notEqual(s.robot.controller.snapshot().active, null);
  s.bridge.dispose();
});

test('a synchronously interrupted admission retains its terminal until matching ACK', async () => {
  const ack = deferred();
  const s = setup({ receipt: () => ack.promise });
  const original = s.robot.executeMotion.bind(s.robot);
  let first = true;
  s.robot.executeMotion = grant => {
    const result = original(grant);
    if (first && result.ok) {
      first = false;
      s.robot.controller.cancel('voice');
      return { ok: false, status: 'rejected', reason: 'interrupted' };
    }
    return result;
  };
  assert.equal((await s.bridge.requestWave()).reason, 'renderer_rejected');
  await drain();
  const receipt = s.calls.receipt[0];
  assert.equal(receipt.status, 'interrupted');
  assert.equal(s.bridge.snapshot().pending_receipts, 1);
  assert.equal(s.bridge.bind(IDENTITY).ok, true);
  const claim = s.bridge.transport.claim;
  s.bridge.transport.claim = async request => ({ ...(await claim(request)), execution_id: receipt.execution_id });
  assert.equal((await s.bridge.requestWave()).reason, 'duplicate_execution_id');
  ack.resolve({ ...receipt, accepted: true });
  await drain();
  assert.equal(s.bridge.snapshot().pending_receipts, 0);
  assert.equal(s.bridge.bind(IDENTITY).ok, true);
  assert.equal((await s.bridge.requestWave()).status, 'accepted');
  s.bridge.dispose();
});

test('returning from a retired admission cannot authorize it or erase a replacement click', async () => {
  const s = setup();
  const execute = s.robot.executeMotion.bind(s.robot);
  let replacement;
  s.robot.executeMotion = grant => {
    const result = execute(grant);
    if (grant.request_id === 'request-1') {
      s.robot.cancelMotion('profile_changed');
      assert.equal(s.bridge.bind(IDENTITY).ok, true);
      replacement = s.bridge.requestWave();
    }
    return result;
  };
  const retired = await s.bridge.requestWave();
  assert.equal(retired.ok, false);
  assert.equal((await replacement).status, 'accepted');
  assert.equal(s.robot.controller.snapshot().active.request_id, 'request-2');
  assert.deepEqual(s.events.filter(e => e.kind === 'authorized').map(e => e.request_id), ['request-2']);
  s.bridge.dispose();
});

// Instrument the element contract around the real motion controller. The
// component and Chromium suites exercise its production implementation.
function managedPort(robot) {
  let held = null, state = null, sequence = 0;
  const update = change => {
    state = { ...state, ...structuredClone(change) };
    robot.dispatchEvent(new CustomEvent('motion-owner-state', { detail: structuredClone(state) }));
  };
  robot.getMotionOwnerState = () => structuredClone(state);
  robot.ownsMotionOwner = token => held !== null && held === token;
  robot.acquireMotionOwner = input => {
    if (held || robot.getMotionBinding().identity !== null) return { ok: false, reason: 'binding_owned' };
    assert.equal(input.owner_version, 'b_motion_owner_v1');
    assert.equal(input.rig_version, input.binding.rig_version);
    assert.equal(robot.bindMotion(input.binding).ok, true);
    const token = held = `test-capability-${++sequence}`;
    update({ owner_version: input.owner_version, contract_version: input.contract_version, binding: input.binding,
      rig_version: input.rig_version, phase: 'registering', request_id: null, execution_id: null, outcome: null, reason: null });
    return { ok: true, status: 'bound', token };
  };
  robot.updateMotionOwner = (token, change) => {
    if (!robot.ownsMotionOwner(token)) return false;
    update(change);
    return robot.ownsMotionOwner(token);
  };
  robot.releaseMotionOwner = (token, reason) => {
    if (!robot.ownsMotionOwner(token)) return false;
    held = null;
    update({ phase: 'retired', reason });
    robot.cancelMotion(reason);
    return true;
  };
  const execute = robot.executeMotion.bind(robot);
  robot.executeMotion = (grant, token) => robot.ownsMotionOwner(token)
    ? execute(grant) : { ok: false, status: 'rejected', reason: 'binding_owned' };
}

test('managed owner phases distinguish Core registration, claim, actual draw and confirmed terminal', async () => {
  const s = setup({ register: async request => ({ status: 'registered', binding: request }) }, 'xiaoyu_wave_v1', managedPort);
  const tuple = s.bridge.snapshot().binding;
  const other = new CompanionExecutionBridge({ robot: s.robot });
  assert.equal(other.bind(IDENTITY).reason, 'binding_owned');
  assert.equal(s.bridge.bind(IDENTITY).status, 'bound');
  assert.equal(s.calls.register.length, 0, 'passive binding cannot displace a remote mount');
  const result = await s.bridge.requestWave();
  assert.equal(result.status, 'accepted');
  assert.equal(s.bridge.bind(IDENTITY).status, 'bound');
  assert.equal((await s.bridge.requestWave()).reason, 'busy');
  assert.deepEqual([s.calls.register.length, s.calls.plan.length, s.calls.claim.length, s.robot.executeCalls], [1, 1, 1, 1]);
  const capability = s.calls.claim[0].owner_token;
  assert.equal(s.robot.ownsMotionOwner(capability), true);
  assert.equal(s.bridge.snapshot().owner_state.phase, 'claimed');
  s.robot.present();
  assert.equal(s.bridge.snapshot().owner_state.phase, 'claimed', 'zero progress is not started');
  for (let i = 0; i < 12; i++) s.advance(100, true);
  await s.bridge.flushReceipts();
  const states = s.events.filter(event => event.kind === 'owner_state');
  assert.deepEqual(states.map(e => e.phase), ['registering', 'ready', 'planning', 'claimed', 'executing', 'terminal', 'terminal']);
  assert.deepEqual(states.slice(-2).map(e => e.outcome), ['unknown', 'completed']);
  assert.ok(states.every(e => JSON.stringify(e.binding) === JSON.stringify(tuple)));
  assert.ok(!JSON.stringify([s.bridge.snapshot(), s.events]).includes(capability));
  other.dispose();
  assert.equal(s.robot.ownsMotionOwner(capability), true);
  s.bridge.dispose();
  assert.equal(s.bridge.snapshot().owner_state.phase, 'retired');
  assert.equal(s.robot.ownsMotionOwner(capability), false);
});

test('disposal during atomic acquisition or a claimed-state event cannot leak ownership or admit a grant', async () => {
  const robot = new RendererPort(() => 1000);
  managedPort(robot);
  const bridge = new CompanionExecutionBridge({ robot });
  robot.addEventListener('motion-owner-state', () => bridge.dispose(), { once: true });
  assert.equal(bridge.bind(IDENTITY).reason, 'disposed');
  assert.equal(robot.controller.snapshot().binding, null);
  assert.equal(robot.getMotionOwnerState().phase, 'retired');

  const s = setup({}, 'xiaoyu_wave_v1', managedPort);
  s.robot.addEventListener('motion-owner-state', event => {
    if (event.detail.phase === 'claimed') s.bridge.dispose();
  });
  assert.equal((await s.bridge.requestWave()).reason, 'disposed');
  assert.equal(s.robot.executeCalls, 0);
  assert.equal(s.robot.controller.snapshot().binding, null);
  assert.equal(s.bridge.snapshot().owner_state.phase, 'retired');
});

test('delayed terminal ACK for an older click cannot rewrite a new claim on the same live owner', async () => {
  const terminal = deferred();
  const s = setup({ receipt: async value => value.request_id === 'request-1' && value.status === 'completed'
    ? terminal.promise : { ...value, accepted: true } }, 'xiaoyu_wave_v1', managedPort);
  await s.bridge.requestWave();
  for (let i = 0; i < 12; i++) s.advance(100, true);
  await drain();
  const oldReceipt = s.calls.receipt.at(-1);
  assert.equal(oldReceipt.status, 'completed');
  assert.equal(s.bridge.snapshot().owner_state.outcome, 'unknown');
  assert.equal((await s.bridge.requestWave()).request_id, 'request-2');
  terminal.resolve({ ...oldReceipt, accepted: true });
  await s.bridge.flushReceipts();
  assert.deepEqual([s.bridge.snapshot().owner_state.phase, s.bridge.snapshot().owner_state.request_id], ['claimed', 'request-2']);
  assert.equal(s.events.some(event => event.kind === 'receipt_delivery' && event.request_id === 'request-1'
    && event.receipt_seq === 2 && event.status === 'acknowledged'), true);
  s.bridge.dispose();
});

test('a synchronous terminal state listener may start a new click on the same capability', async () => {
  const s = setup({}, 'xiaoyu_wave_v1', managedPort);
  let next;
  s.robot.addEventListener('motion-owner-state', event => {
    if (!next && event.detail.phase === 'terminal') next = s.bridge.requestWave();
  });
  await s.bridge.requestWave();
  for (let i = 0; i < 12; i++) s.advance(100, true);
  // The older updateMotionOwner has now returned; the listener's planning
  // state must still agree with the current element before either HTTP await.
  assert.equal(s.bridge.snapshot().owner_state.request_id, 'request-2');
  assert.equal(s.bridge.snapshot().owner_state.phase, 'planning');
  assert.equal((await next).status, 'accepted');
  assert.equal(s.robot.controller.snapshot().active.request_id, 'request-2');
  s.bridge.dispose();
});

test('disposing after a real terminal waits for that specific outstanding report before retiring its mount', async () => {
  const ack = deferred();
  const s = setup({ receipt: async report => report.status === 'completed' ? ack.promise : { ...report, accepted: true } });
  await s.bridge.requestWave();
  for (let i = 0; i < 12; i++) s.advance(100, true);
  await drain();
  const terminal = s.calls.receipt.at(-1);
  assert.equal(terminal.status, 'completed');
  s.bridge.dispose();
  await drain();
  assert.equal(s.calls.cancel.length, 0);
  ack.resolve({ ...terminal, accepted: true });
  await s.bridge.flushReceipts(); await drain();
  assert.equal(s.calls.cancel.length, 1);
  assert.equal(s.calls.cancel[0].request_id, terminal.request_id);
});

test('a terminal queued just after the last acknowledged upload cannot become stranded on a completed flush', async () => {
  const s = setup();
  const original = s.bridge.onEvent;
  s.bridge.onEvent = event => {
    original(event);
    if (event.kind === 'receipt_delivery' && event.receipt_seq === 1) {
      queueMicrotask(() => { for (let i = 0; i < 11; i++) s.advance(100, true); });
    }
  };
  await s.bridge.requestWave();
  s.advance(100, true);
  await drain(); await drain();
  assert.deepEqual(s.calls.receipt.map(report => report.status), ['started', 'completed']);
  assert.equal(s.bridge.snapshot().pending_receipts, 0);
  s.bridge.dispose();
});

test('a hung local cancel port has one deadline and its eventual success cannot clear the unknown result', async () => {
  const hung = deferred();
  const s = setup({ cancel: () => hung.promise });
  await s.bridge.requestWave();
  s.bridge.cancel('explicit_cancel');
  await drain();
  const cancel = s.calls.cancel[0];
  assert.equal(s.robot.controller.snapshot().active, null);
  s.advance(RECEIPT_TIMEOUT_MS);
  await drain();
  assert.equal(cancel.signal.aborted, true);
  assert.deepEqual(s.events.filter(e => e.kind === 'cancel_delivery').map(e => e.status), ['unconfirmed']);
  hung.resolve({ cancelled: true }); await drain();
  assert.equal(s.events.filter(e => e.kind === 'cancel_delivery').length, 1);
  s.bridge.dispose();
});
