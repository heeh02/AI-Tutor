import assert from 'node:assert/strict';
import { test } from 'node:test';
import { advertisedC1Contract, CompanionC1Transport, C1_VERSION, C1_V1_CONTRACT_REVISION, c1InterruptionReason } from '../companion-c1-transport.js';
import { CompanionExecutionBridge } from '../companion-execution-bridge.js';
import { MotionExecutionController } from '../companion-motion-controller.js';
import examples from './fixtures/b-c1-proposal-wave-v1.json' with { type: 'json' };

// Actual C1 adapter, coordinator and controller; synthetic HTTP-shaped responses,
// monotonic clock and renderer port. Actual joints are covered in the node suite.
const CONTRACT = { version: C1_VERSION, commit_sha: examples.producer_commit };
const clone = value => structuredClone(value);
const drain = async () => { for (let i = 0; i < 80; i++) await Promise.resolve(); };
const deferred = () => {
  let resolve, reject;
  const promise = new Promise((a, b) => { resolve = a; reject = b; });
  return { promise, resolve, reject };
};

function setup(overrides = {}, { unbound = false, sceneReadbackOnly = false } = {}) {
  let now = 1000, wireCounter = 0, epoch = 4_000_000_000_000_000, timerCounter = 0;
  const calls = [], timers = new Map(), roots = { x: 0.2, y: 0, z: 0.5, yaw_deg: 370 };
  const identity = examples.register.expected_identity;
  let local = { identity: unbound ? null : clone(identity), renderer_instance_id: 'local-dom-1',
    execution_epoch: 7, rig_version: 'xiaoyu_wave_v1' };
  const robot = new EventTarget();
  const receipts = [];
  const controller = new MotionExecutionController({ clock: () => now, onReceipt: receipt => {
    receipts.push(receipt);
    robot.dispatchEvent(new CustomEvent('motion-receipt', { detail: receipt }));
  } });
  if (!unbound) controller.bind(local);
  robot.getMotionBinding = () => clone(local);
  robot.getMotionSnapshot = () => ({ ...controller.snapshot(), rig: { root: clone(roots) } });
  robot.bindMotion = value => { const result = controller.bind(value); if (result.ok) local = clone(value); return result; };
  robot.executeMotion = grant => controller.admit(grant, now, () => true);
  robot.cancelMotion = reason => {
    controller.invalidate(reason); local.identity = null; local.execution_epoch++;
    robot.dispatchEvent(new CustomEvent('motion-binding-change', { detail: { binding: clone(local), reason } }));
  };
  robot.invalidateMotion = robot.cancelMotion;
  const schedule = (fn, delay) => { const id = ++timerCounter; timers.set(id, { fn, at: now + delay }); return id; };
  const unschedule = id => timers.delete(id);
  const advance = ms => {
    now += ms;
    for (const [id, timer] of [...timers]) if (timer.at <= now) { timers.delete(id); timer.fn(); }
  };
  const present = () => { controller.advance(now); controller.presented(now); };
  const wireById = new Map();
  function success(operation, body) {
    const envelope = { contract_version: C1_VERSION, identity: body.expected_identity,
      renderer: body.renderer, virtual_only: true, actuator_execution: false };
    const plan = { ...clone(examples.claim_response.plan), plan_id: body.request_id };
    if (operation === 'register') {
      let renderer = wireById.get(body.renderer_instance_id);
      if (!renderer) { renderer = { renderer_instance_id: body.renderer_instance_id,
        execution_epoch: ++epoch, rig_version: 'wave_stay_v1' }; wireById.set(body.renderer_instance_id, renderer); }
      return { ...clone(examples.register_response), identity: body.expected_identity, renderer };
    }
    if (operation === 'plan') return { request_id: body.request_id, identity: body.expected_identity, rig_version: 'lite_motion_v1', plan,
      world_revision: 'synthetic-world', execution: { ...clone(examples.candidate_execution_response),
        ...envelope, request_id: body.request_id } };
    if (operation === 'observe') return { ...envelope, replay: false, observation: {
      source: 'browser_renderer_report', coordinate_space: 'virtual_scene_root', renderer: body.renderer,
      observation_seq: body.observation_seq, position: body.position, yaw_deg: body.yaw_deg, age_ms: 0, fresh: true } };
    if (operation === 'claim') return { ...clone(examples.claim_response), ...envelope,
      request_id: body.request_id, execution_id: `wave-${body.renderer.execution_epoch}-${body.request_id}`, plan };
    if (operation === 'status') return { ...envelope, request_id: body.request_id,
      status: 'candidate_ready', executed: false, candidate_remaining_ms: 1000 };
    if (operation === 'receipt') {
      const id = body.execution_id.slice(`wave-${body.renderer.execution_epoch}-`.length);
      return { ...clone(examples.completed_response), ...envelope, request_id: id,
        execution_id: body.execution_id, status: body.status, receipt_seq: body.receipt_seq,
        reason: body.reason ?? null, last_receipt: { source: 'browser_renderer_report',
          receipt_seq: body.receipt_seq, status: body.status, reason: body.reason ?? null, age_ms: 0, fresh: true } };
    }
    if (operation === 'cancel') return { ...clone(examples.lifecycle_cancel_response), ...envelope,
      execution_id: `wave-${body.renderer.execution_epoch}-${body.request_id}`,
      request_id: body.request_id, reason: body.reason,
      renderer_retired: ['hidden', 'unmounted', 'reduced_motion', 'context_lost', 'character_changed'].includes(body.reason) };
    throw new Error(`unexpected operation: ${operation}`);
  }
  const transport = new CompanionC1Transport({ robot, contract: CONTRACT, clock: () => now, sceneReadbackOnly,
    wireId: () => `wire-mount-${++wireCounter}`, schedule, unschedule,
    send: async (operation, body, meta) => {
      calls.push({ operation, body: clone(body), meta });
      const response = success(operation, body);
      return overrides[operation] ? overrides[operation](body, meta, response) : { status: 200, body: response };
    } });
  const context = (id = 'wave-test') => ({ ...clone(local), action: 'wave', request_id: id,
    instruction: '原地轻轻挥手，1200毫秒', allow_remote_fallback: false,
    contract: CONTRACT, started_at_ms: now, deadline_ms: now + 90_000, signal: new AbortController().signal });
  const receipt = (grant, status, seq, reason = null) => ({ ...clone(local), ...grant,
    source: 'browser_renderer', status, receipt_seq: seq, reason, elapsed_ms: status === 'completed' ? 1200 : 100,
    contract: CONTRACT });
  return { robot, transport, context, receipt, calls, timers, advance, present, controller, receipts,
    roots, clock: () => now, schedule, unschedule, identity,
    replace: patch => { local = { ...local, ...clone(patch) }; } };
}

test('producer examples adapt register/plan/fresh observation/claim without crossing epochs', async () => {
  let s;
  s = setup({ claim: async (body, meta, response) => {
    s.advance(220); return { status: 200, body: response };
  } });
  const context = s.context();
  assert.equal((await s.transport.plan(context)).status, 'planned_only');
  const sent = s.clock();
  const grant = await s.transport.claim(context);
  assert.deepEqual(s.calls.map(call => call.operation), ['register', 'plan', 'observe', 'claim']);
  assert.equal(grant.execution_epoch, 7);
  assert.equal(grant.renderer_instance_id, 'local-dom-1');
  assert.equal(grant.deadline_ms, sent + 5000);
  assert.equal(grant.deadline_ms - s.clock(), 4780);
  const claim = s.calls.at(-1).body;
  assert.equal(claim.renderer.execution_epoch, 4_000_000_000_000_001);
  assert.equal(claim.renderer.renderer_instance_id, 'wire-mount-1');
  assert.deepEqual(Object.keys(claim).sort(), ['contract_version', 'expected_identity', 'renderer', 'request_id']);
  assert.equal(s.calls[2].body.yaw_deg, 10);
  assert.equal(s.calls[1].body.allow_remote_fallback, false);
  assert.equal(Object.hasOwn(s.calls[1].body, 'action'), false);
});

test('claim duplicates retain earliest lease, same execution and a new observation sequence', async () => {
  const s = setup(), ctx = s.context();
  await s.transport.plan(ctx);
  const first = await s.transport.claim(ctx);
  s.advance(400);
  const second = await s.transport.claim(ctx);
  assert.equal(second.deadline_ms, first.deadline_ms);
  assert.equal(second.execution_id, first.execution_id);
  assert.deepEqual(s.calls.filter(call => call.operation === 'observe').map(call => call.body.observation_seq), [1, 2]);
});

test('late, started, foreign, wrong-source or wider claim cannot authorize rendering', async () => {
  for (const mutate of [response => { response.status = 'started'; }, response => { response.receipt_seq = 1; },
    response => { response.renderer.execution_epoch++; }, response => { response.identity.generation++; },
    response => { response.source = 'browser_renderer_report'; }, response => { response.actuator_execution = true; },
    response => { response.execution_id = `wave-${response.renderer.execution_epoch}-another-request`; },
    response => { response.plan.duration_ms = 1400; }, response => { response.plan.action = 'nod'; },
    response => { response.lease_remaining_ms = 5001; }]) {
    const s = setup({ claim: async (body, meta, response) => {
      mutate(response); return { status: 200, body: response };
    } }), ctx = s.context();
    await s.transport.plan(ctx);
    await assert.rejects(s.transport.claim(ctx));
  }
  let s;
  s = setup({ claim: async (body, meta, response) => { s.advance(3900); return { status: 200, body: response }; } });
  const ctx = s.context(); await s.transport.plan(ctx);
  await assert.rejects(s.transport.claim(ctx), /lease_too_short/);
});

test('legacy planning and stale candidate binding never select executable C1', async () => {
  for (const mutate of [response => { response.execution = { status: 'planned_only', executed: false }; },
    response => { response.execution.renderer.renderer_instance_id = 'other'; },
    response => { response.execution.candidate_remaining_ms = 0; },
    response => { response.rig_version = 'wave_stay_v1'; }, response => { response.request_id = 'wrong-request'; }]) {
    const s = setup({ plan: async (body, meta, response) => { mutate(response); return { status: 200, body: response }; } });
    await assert.rejects(s.transport.plan(s.context()));
    assert.equal(s.calls.some(call => call.operation === 'claim'), false);
  }
});

test('local profile, pin and request ID limits fail before any remote call', async () => {
  const s = setup();
  for (const context of [{ ...s.context(), rig_version: 'xiaoyu_upper_body_v2' },
    { ...s.context(), contract: { ...CONTRACT, commit_sha: '0'.repeat(40) } },
    s.context('a'.repeat(97)), { ...s.context(), action: 'nod' }]) await assert.rejects(s.transport.plan(context));
  assert.equal(s.calls.length, 0);
  const longest = s.context('a'.repeat(96));
  await s.transport.plan(longest);
  const grant = await s.transport.claim(longest);
  assert.match(grant.execution_id, /^c1-/);
  assert.ok(grant.execution_id.length <= 96);
  assert.equal((await s.transport.claim(longest)).execution_id, grant.execution_id);
  const ack = await s.transport.receipt(s.receipt(grant, 'started', 1));
  assert.equal(ack.execution_id, grant.execution_id);
  assert.equal(s.calls.at(-1).body.execution_id, `wave-4000000000000001-${'a'.repeat(96)}`);
});

test('claim uses current real root and rejects stale observation ACK, not guessed origin', async () => {
  const s = setup(), ctx = s.context();
  await s.transport.plan(ctx);
  s.roots.y = 0.01;
  await assert.rejects(s.transport.claim(ctx), /invalid_root_pose/);
  assert.equal(s.calls.some(call => call.operation === 'observe'), false);
  let slow;
  slow = setup({ observe: async (body, meta, response) => { slow.advance(2001); return { status: 200, body: response }; } });
  const other = slow.context(); await slow.transport.plan(other);
  await assert.rejects(slow.transport.claim(other), /invalid_observation/);
  assert.equal(slow.calls.some(call => call.operation === 'claim'), false);
});

test('each changed local epoch gets a fresh wire mount and exact known predecessor', async () => {
  const s = setup(), old = s.context();
  await s.transport.plan(old);
  const first = await s.transport.claim(old);
  const predecessor = s.transport.snapshot().latest_renderer;
  s.replace({ execution_epoch: 8 });
  const next = s.context('next-request');
  await s.transport.plan(next);
  const registrations = s.calls.filter(call => call.operation === 'register');
  assert.equal(registrations.length, 2);
  assert.notEqual(registrations[0].body.renderer_instance_id, registrations[1].body.renderer_instance_id);
  assert.deepEqual(registrations[1].body.replaces_renderer, predecessor);
  const oldReceipt = { ...s.receipt(first, 'interrupted', 1, 'hidden'), ...old };
  // Build the actual old receipt tuple; local context must not be silently recaptured.
  Object.assign(oldReceipt, { ...first, status: 'interrupted', source: 'browser_renderer',
    receipt_seq: 1, reason: 'hidden', elapsed_ms: 100, contract: CONTRACT });
  assert.equal((await s.transport.receipt(oldReceipt)).accepted, true);
  assert.deepEqual(s.calls.at(-1).body.renderer, predecessor);
});

test('ambiguous registration retries identical body before a different local mount registers', async () => {
  let attempts = 0;
  const s = setup({ register: async (body, meta, response) => {
    if (++attempts === 1) throw new Error('network dropped after possible commit');
    return { status: 200, body: response };
  } });
  await assert.rejects(s.transport.plan(s.context()), /network dropped/);
  assert.equal(s.transport.snapshot().registration_unconfirmed, true);
  s.replace({ execution_epoch: 8 });
  await s.transport.plan(s.context('second-page'));
  const registrations = s.calls.filter(call => call.operation === 'register');
  assert.equal(registrations.length, 3);
  assert.deepEqual(registrations[0].body, registrations[1].body);
  assert.equal(registrations[2].body.replaces_renderer.renderer_instance_id, registrations[0].body.renderer_instance_id);
  assert.equal(s.transport.snapshot().registration_unconfirmed, false);
});

test('concurrent registration recovery joins one exact retry and keeps its confirmed mapping', async () => {
  const first = deferred(); let attempts = 0;
  const s = setup({ register: (body, meta, response) => ++attempts === 1
    ? first.promise : { status: 200, body: response } });
  const ctx = s.context();
  const initial = s.transport.plan(ctx);
  const rejected = assert.rejects(initial, /lost registration/);
  await drain();
  const recover1 = s.transport.reconcileRegistration(ctx);
  const recover2 = s.transport.reconcileRegistration(ctx);
  first.reject(new Error('lost registration'));
  await rejected;
  const [left, right] = await Promise.all([recover1, recover2]);
  assert.deepEqual(left, right);
  assert.equal(attempts, 2);
  assert.equal(s.transport.snapshot().registration_unconfirmed, false);
  await s.transport.plan(ctx);
  assert.equal(attempts, 2, 'confirmed registration is reused, not overwritten by a late recovery');
});

test('concurrent plans on one local tuple share a single registered wire mount', async () => {
  const first = deferred(); let reply;
  const s = setup({ register: (body, meta, response) => { reply = response; return first.promise; } });
  const left = s.transport.plan(s.context('left'));
  const right = s.transport.plan(s.context('right'));
  await drain();
  assert.equal(s.calls.filter(call => call.operation === 'register').length, 1);
  first.resolve({ status: 200, body: reply });
  await Promise.all([left, right]);
  assert.equal(s.calls.filter(call => call.operation === 'register').length, 1);
  const plans = s.calls.filter(call => call.operation === 'plan');
  assert.deepEqual(plans[0].body.renderer, plans[1].body.renderer);
});

test('abort before registration dispatch never creates a remote mount during cleanup', async () => {
  for (const yieldOneMicrotask of [false, true]) {
    const s = setup(), abort = new AbortController(), ctx = { ...s.context(), signal: abort.signal };
    const result = s.transport.plan(ctx);
    if (yieldOneMicrotask) await Promise.resolve();
    abort.abort();
    await assert.rejects(result);
    assert.equal(s.calls.length, 0);
    assert.equal(s.transport.snapshot().registration_unconfirmed, false);
    assert.equal((await s.transport.cancel({ ...ctx, signal: undefined, reason: 'hidden' })).status, 'not_registered');
    assert.equal(s.calls.length, 0);
  }
});

test('definitive first-claim rejection does not cap a later newly issued lease', async () => {
  let attempts = 0;
  const s = setup({ claim: async (body, meta, response) => ++attempts === 1
    ? { status: 400, body: { detail: 'motion_execution_busy' } } : { status: 200, body: response } });
  const ctx = s.context(); await s.transport.plan(ctx);
  await assert.rejects(s.transport.claim(ctx), /motion_execution_busy/);
  s.advance(2500);
  const sent = s.clock(), grant = await s.transport.claim(ctx);
  assert.equal(grant.deadline_ms, sent + 5000);
});

test('an unusably short observed replay lease cannot be revived by a faster retry', async () => {
  let attempts = 0, s;
  s = setup({ claim: async (body, meta, response) => {
    if (++attempts === 1) throw new Error('possible lost authorization');
    if (attempts === 2) s.advance(2000);
    response.lease_remaining_ms = 2000; response.replay = true;
    return { status: 200, body: response };
  } });
  const ctx = s.context(); await s.transport.plan(ctx);
  await assert.rejects(s.transport.claim(ctx), /lost authorization/);
  s.advance(1000);
  await assert.rejects(s.transport.claim(ctx), /lease_too_short/);
  await assert.rejects(s.transport.claim(ctx), /lease_too_short/);
});

test('same-request concurrent claims serialize so a late rejection cannot restore an old deadline', async () => {
  const first = deferred(); let attempts = 0;
  const s = setup({ claim: (body, meta, response) => {
    if (++attempts === 1) return first.promise;
    response.lease_remaining_ms = attempts === 2 ? 1000 : 5000;
    return { status: 200, body: response };
  } });
  const ctx = s.context(); await s.transport.plan(ctx);
  const pending = s.transport.claim(ctx), rejected = assert.rejects(pending, /motion_execution_busy/);
  await drain();
  const concurrent = s.transport.claim(ctx), short = assert.rejects(concurrent, /lease_too_short/);
  await drain();
  assert.equal(attempts, 1, 'no second observation/claim bypasses the unsettled first attempt');
  first.resolve({ status: 400, body: { detail: 'motion_execution_busy' } });
  await Promise.all([rejected, short]);
  await assert.rejects(s.transport.claim(ctx), /lease_too_short/);
});

test('old binding and cancellation-ignoring replies cannot revive a claim', async () => {
  const response = deferred();
  let saved;
  const s = setup({ claim: (body, meta, value) => { saved = value; return response.promise; } });
  const ctx = s.context(); await s.transport.plan(ctx);
  const pending = s.transport.claim(ctx); await drain();
  s.replace({ execution_epoch: 8 });
  response.resolve({ status: 200, body: saved });
  await assert.rejects(pending, /stale_binding/);
  const never = setup({ register: () => new Promise(() => {}) });
  const hanging = never.transport.plan(never.context()); await drain();
  never.advance(10_000);
  await assert.rejects(hanging, /transport_timeout/);
  assert.equal(never.timers.size, 0);
  assert.equal(never.transport.snapshot().registration_unconfirmed, true);
});

test('receipt request is narrow and only the matching actual report is ACKed', async () => {
  const s = setup({ receipt: async (body, meta, response) => {
    // Accepted old started report can be replayed after a later server revocation.
    if (body.status === 'started') {
      response.status = 'revoked_unconfirmed'; response.source = 'server_revocation'; response.replay = true;
    }
    return { status: 200, body: response };
  } }), ctx = s.context();
  await s.transport.plan(ctx); const grant = await s.transport.claim(ctx);
  const historical = await s.transport.receipt(s.receipt(grant, 'started', 1));
  assert.equal(historical.accepted, true);
  assert.equal(historical.authority_lost, 'motion_execution_revoked');
  const body = s.calls.at(-1).body;
  assert.deepEqual(Object.keys(body).sort(), ['contract_version', 'execution_id', 'expected_identity', 'receipt_seq', 'renderer', 'status']);
  assert.equal(Object.hasOwn(body, 'reason'), false);
  assert.equal((await s.transport.receipt(s.receipt(grant, 'interrupted', 2, 'preempted_voice'))).accepted, true);
  assert.equal(s.calls.at(-1).body.reason, 'preempted');
  await assert.rejects(s.transport.receipt(s.receipt(grant, 'completed', 2)), /receipt_conflict/);
});

test('definitive stale receipt is quarantined as unconfirmed; transient outage remains retryable', async () => {
  const s = setup({ receipt: async () => ({ status: 400, body: { detail: 'motion_renderer_mismatch' } }) }), ctx = s.context();
  await s.transport.plan(ctx); const grant = await s.transport.claim(ctx);
  const rejected = await s.transport.receipt(s.receipt(grant, 'started', 1));
  assert.equal(rejected.accepted, false);
  assert.equal(rejected.unconfirmable, true);
  assert.equal(rejected.execution_epoch, 7);
  const transient = setup({ receipt: async () => ({ status: 503, body: { detail: 'motion_renderer_mismatch' } }) });
  const c = transient.context(); await transient.transport.plan(c); const g = await transient.transport.claim(c);
  await assert.rejects(transient.transport.receipt(transient.receipt(g, 'started', 1)));
});

test('full async bridge preserves actual receipts before hidden cancellation on C1', async () => {
  const s = setup({}, { unbound: true });
  const bridge = new CompanionExecutionBridge({ robot: s.robot, transport: s.transport, contract: CONTRACT,
    clock: s.clock, requestId: () => 'full-path', schedule: s.schedule, unschedule: s.unschedule });
  assert.equal(bridge.bind(s.identity).ok, true);
  assert.equal((await bridge.requestWave()).status, 'accepted');
  s.advance(100); s.present();
  s.robot.cancelMotion('hidden');
  await drain();
  assert.deepEqual(s.receipts.map(receipt => receipt.status), ['started', 'interrupted']);
  assert.deepEqual(s.calls.slice(-3).map(call => [call.operation, call.body.status ?? call.body.reason]),
    [['receipt', 'started'], ['receipt', 'interrupted'], ['cancel', 'hidden']]);
  assert.equal(bridge.snapshot().pending_receipts, 0);
  assert.equal(s.transport.snapshot().latest_renderer.execution_epoch, 4_000_000_000_000_001);
  bridge.dispose();
});

test('wire reason mapping keeps privacy/device and visibility domains explicit', () => {
  for (const [local, wire] of [['voice', 'preempted'], ['offscreen', 'hidden'], ['privacy', 'unmounted'],
    ['profile_changed', 'unmounted'], ['renderer_error', 'context_lost'], ['unreachable_pose', 'start_pose_unreachable'],
    ['frame_gap', 'preempted'], ['unknown_local_reason', 'explicit_cancel']]) assert.equal(c1InterruptionReason(local), wire);
});

test('profile changes and renderer errors retire the captured wire mount through the coordinator', async () => {
  for (const [local, wire] of [['profile_changed', 'unmounted'], ['renderer_error', 'context_lost']]) {
    const s = setup({}, { unbound: true });
    const bridge = new CompanionExecutionBridge({ robot: s.robot, transport: s.transport,
      contract: CONTRACT, clock: s.clock, schedule: s.schedule, unschedule: s.unschedule });
    assert.equal(bridge.bind(s.identity).ok, true);
    assert.equal((await bridge.requestWave()).ok, true);
    s.robot.cancelMotion(local);
    await drain();
    const cancel = s.calls.find(call => call.operation === 'cancel');
    assert.equal(cancel?.body.reason, wire);
    assert.deepEqual(cancel.body.renderer, s.transport.snapshot().latest_renderer);
    assert.equal(s.controller.snapshot().active, null);
    bridge.dispose();
  }
});

function coordinator(s) {
  let next = 0, admissions = 0;
  const events = [], execute = s.robot.executeMotion;
  s.robot.executeMotion = (...args) => { admissions++; return execute(...args); };
  const bridge = new CompanionExecutionBridge({ robot: s.robot, transport: s.transport, contract: CONTRACT, clock: s.clock,
    requestId: () => `user-${++next}`, schedule: s.schedule, unschedule: s.unschedule, onEvent: event => events.push(event) });
  assert.equal(bridge.bind(s.identity).ok, true);
  return { bridge, events, admissions: () => admissions, calls: op => s.calls.filter(call => call.operation === op) };
}

const ok = body => ({ status: 200, body });
const offline = () => { throw new TypeError('fetch failed after dispatch'); };
const statusView = ({ plan, replay, ...status }) => clone(status);

test('only the installed frozen v1 document revision and renderer enable the product adapter', async () => {
  const advertised = { available: true, contract_version: C1_VERSION, renderer_version: 'b_renderer_v1',
    contract_revision: '1bc9998b301e8b92f8dd75f3c5e967f8395df936' };
  const pin = advertisedC1Contract(advertised);
  assert.deepEqual(pin, { version: C1_VERSION, contract_revision: C1_V1_CONTRACT_REVISION });
  for (const patch of [{ available: false }, { available: 'true' }, { contract_revision: examples.producer_commit },
    { renderer_version: 'other' }, { contract_version: 'companion_motion_c1_v2' }]) {
    assert.equal(advertisedC1Contract({ ...advertised, ...patch }), null);
  }
  assert.equal(advertisedC1Contract(null), null);
  const s = setup(), transport = new CompanionC1Transport({ robot: s.robot, send: offline, contract: pin });
  assert.equal(await transport.reconcileRegistration({ contract: pin }), null);
  assert.throws(() => new CompanionC1Transport({ robot: s.robot, send: offline,
    contract: { ...pin, contract_revision: examples.producer_commit } }), /matching revision/);
  assert.throws(() => transport.reconcileRegistration({ contract: { ...pin, commit_sha: '0'.repeat(40) } }), /contract_mismatch/);
});

test('lost register, observe and claim replies replay only the original bytes and admit exactly once', async () => {
  let registrations = 0, observations = 0, claims = 0, stored;
  const s = setup({
    register(body, meta, reply) { return ++registrations === 1 ? offline() : ok({ ...reply, replay: true }); },
    observe(body, meta, reply) { return ++observations === 1 ? offline() : ok({ ...reply, replay: true }); },
    claim(body, meta, reply) {
      if (++claims === 1) { stored = statusView(reply); return offline(); }
      return ok({ ...reply, replay: true });
    },
    status: () => ok(stored),
  }, { unbound: true });
  const c = coordinator(s);
  const result = await c.bridge.requestWave();
  assert.equal(result.status, 'accepted');
  assert.deepEqual(s.calls.map(call => call.operation), ['register', 'register', 'plan', 'observe', 'observe', 'claim', 'status', 'claim']);
  for (const op of ['register', 'observe', 'claim']) assert.deepEqual(c.calls(op)[0].body, c.calls(op)[1].body);
  assert.deepEqual(c.calls('status')[0].body, c.calls('claim')[0].body);
  assert.equal(c.admissions(), 1);
  assert.equal((await c.bridge.requestWave()).reason, 'busy');
  for (let i = 0; i < 12; i++) { s.advance(100); s.present(); }
  await c.bridge.flushReceipts();
  assert.deepEqual(s.receipts.map(r => r.status), ['started', 'completed']);
  assert.equal(c.bridge.snapshot().owner_state.outcome, 'completed');
  assert.equal(c.calls('plan').length, 1);
  c.bridge.dispose();
});

test('a lost claim and absent, foreign, historical or expired status never starts a motion', async () => {
  for (const view of [
    (saved, candidate) => candidate,
    saved => ({ ...saved, renderer: { ...saved.renderer, execution_epoch: 9 } }),
    saved => ({ ...saved, status: 'started', receipt_seq: 1, source: 'browser_renderer_report' }),
    saved => ({ ...saved, status: 'expired_unconfirmed', source: 'server_lease_expiry' }),
    saved => ({ ...saved, lease_remaining_ms: 100 }),
  ]) {
    let stored;
    const s = setup({ claim(body, meta, reply) { stored = statusView(reply); return offline(); },
      status(body, meta, reply) { return ok(view(stored, reply)); } }, { unbound: true });
    const c = coordinator(s);
    assert.equal((await c.bridge.requestWave()).ok, false);
    s.advance(91_000); await drain();
    assert.deepEqual([c.calls('claim').length, c.calls('status').length, c.calls('plan').length, c.admissions()], [1, 1, 1, 0]);
    assert.equal(s.receipts.length, 0);
    assert.ok(!c.events.some(e => e.kind === 'owner_state' && e.outcome === 'completed'));
    c.bridge.dispose();
  }
});

test('explicit C1 operations distinguish authentication, request rejection, and an unknown outcome', async () => {
  for (const op of ['register', 'observe', 'claim']) {
    for (const [status, detail, feedback] of [[401, 'motion_renderer_mismatch', 'authentication_required'],
      [400, 'motion_identity_mismatch', 'request_rejected'], [409, 'motion_renderer_mismatch', 'request_rejected'],
      [503, 'motion_renderer_mismatch', 'unconfirmed']]) {
      const s = setup({ [op]: () => ({ status, body: { detail } }), status: offline }, { unbound: true });
      const c = coordinator(s);
      assert.equal((await c.bridge.requestWave()).reason, feedback, `${op}/${status}`);
      await drain();
      assert.equal(c.admissions(), 0);
      const events = c.events.filter(e => e.kind === 'transport_issue');
      assert.equal(events.length, 1);
      assert.equal(events[0].operation, status === 503 && op === 'claim' ? 'status' : op);
      assert.equal(events[0].status, feedback);
      const attempts = status === 503 && op !== 'claim' ? 2 : 1;
      assert.equal(c.calls(op).length, attempts, `${op}/${status} is bounded`);
      assert.equal(c.calls('status').length, status === 503 && op === 'claim' ? 1 : 0);
      c.bridge.dispose();
    }
  }
});

test('a matching status confirms a lost terminal report without rendering or uploading it again', async () => {
  let stored;
  const s = setup({ receipt(body, meta, reply) {
    if (body.status === 'completed') { stored = statusView(reply); return offline(); }
    return ok(reply);
  }, status: () => ok(stored) }, { unbound: true });
  const c = coordinator(s);
  await c.bridge.requestWave();
  for (let i = 0; i < 12; i++) { s.advance(100); s.present(); }
  await c.bridge.flushReceipts();
  assert.deepEqual(c.calls('receipt').map(call => call.body.status), ['started', 'completed']);
  assert.equal(c.calls('status').length, 1);
  assert.equal(c.bridge.snapshot().owner_state.outcome, 'completed');
  assert.equal(c.admissions(), 1);
  assert.equal(c.events.filter(e => e.kind === 'receipt_delivery' && e.status === 'acknowledged').length, 2);
  c.bridge.dispose();
});

test('historical started on status read acknowledges only that fact and stops the live local owner', async () => {
  let stored;
  const s = setup({ receipt(body, meta, reply) {
    if (body.status === 'started') {
      stored = { ...statusView(reply), status: 'revoked_unconfirmed', source: 'server_revocation', reason: 'preempted' };
      return offline();
    }
    return ok(reply);
  }, status: () => ok(stored) }, { unbound: true });
  const c = coordinator(s);
  await c.bridge.requestWave();
  s.advance(100); s.present();
  await c.bridge.flushReceipts();
  assert.deepEqual(s.receipts.map(r => r.status), ['started', 'interrupted']);
  assert.equal(s.controller.snapshot().active, null);
  assert.deepEqual(c.calls('receipt').map(call => call.body.status), ['started', 'interrupted']);
  assert.equal(c.calls('status').length, 1);
  assert.equal(c.events.find(e => e.kind === 'receipt_delivery' && e.receipt_seq === 1).status, 'acknowledged');
  c.bridge.dispose();
});

test('exhausted report recovery clears its bounded queue as unknown without an online replay', async () => {
  const s = setup({ receipt: offline, status: offline }, { unbound: true });
  const c = coordinator(s);
  await c.bridge.requestWave();
  for (let i = 0; i < 12; i++) { s.advance(100); s.present(); }
  await c.bridge.flushReceipts();
  assert.deepEqual(c.calls('receipt').map(call => call.body.receipt_seq), [1, 1, 2, 2]);
  assert.equal(c.calls('status').length, 2);
  assert.equal(c.bridge.snapshot().pending_receipts, 0);
  assert.equal(c.bridge.snapshot().owner_state.outcome, 'unknown');
  assert.deepEqual(c.events.filter(e => e.kind === 'receipt_delivery').map(e => e.status), ['unconfirmed', 'unconfirmed']);
  const requests = s.calls.length;
  s.advance(180_000); await c.bridge.flushReceipts();
  assert.equal(s.calls.length, requests);
  assert.equal(c.admissions(), 1);
  c.bridge.dispose();
});

test('old cancel retries keep their original identity and server epoch after a new binding runs', async () => {
  const sent = deferred(), response = deferred();
  let attempts = 0;
  const s = setup({ cancel(body, meta, reply) {
    if (++attempts === 1) { sent.resolve(); return response.promise; }
    return ok(reply);
  } }, { unbound: true });
  const c = coordinator(s);
  await c.bridge.requestWave();
  c.bridge.cancel('hidden');
  await sent.promise;
  assert.equal(c.bridge.bind({ ...s.identity, generation: s.identity.generation + 1 }).ok, true);
  assert.equal((await c.bridge.requestWave()).status, 'accepted');
  response.reject(new Error('old reply lost'));
  await drain();
  assert.deepEqual(c.calls('cancel')[0].body, c.calls('cancel')[1].body);
  assert.notDeepEqual(c.calls('cancel')[1].body.renderer, c.calls('claim').at(-1).body.renderer);
  assert.equal(c.calls('register').at(-1).body.replaces_renderer, undefined, 'predecessor is scoped to the complete identity');
  assert.equal(s.controller.snapshot().active.request_id, 'user-2');
  assert.equal(c.bridge.snapshot().owner_state.request_id, 'user-2');
  c.bridge.dispose();
});

test('a definitive rejection on readback cannot prove an earlier ambiguous claim was rolled back', async () => {
  for (const op of ['register', 'claim']) {
    let n = 0;
    const reject = { status: 409, body: { detail: 'motion_renderer_mismatch' } };
    const s = setup({ [op]: () => ++n === 1 ? offline() : reject, status: () => reject }, { unbound: true });
    const c = coordinator(s);
    const result = await c.bridge.requestWave();
    assert.equal(result.status, 'unconfirmed', op);
    assert.equal(c.events.find(e => e.kind === 'transport_issue').http_status, 409);
    assert.equal(c.admissions(), 0);
    c.bridge.dispose();
  }
});

test('a 5xx, unknown 400 code or exception that resembles an HTTP rejection cannot establish loss of authority', async () => {
  for (const response of [
    () => ({ status: 503, body: { detail: 'motion_execution_revoked' } }),
    () => ({ status: 400, body: { detail: 'motion_unrecognized_detail' } }),
    () => { throw Object.assign(new Error('interrupted socket'), { operation: 'receipt', definitive: true,
      delivery: 'request_rejected', code: 'motion_execution_revoked' }); },
  ]) {
    const s = setup({ receipt: response, status: offline }, { unbound: true });
    const c = coordinator(s);
    await c.bridge.requestWave();
    s.advance(50); s.present();
    await c.bridge.flushReceipts();
    assert.equal(c.calls('receipt').length, 2);
    assert.equal(c.calls('status').length, 1);
    assert.equal(s.controller.snapshot().active.request_id, 'user-1');
    assert.equal(c.events.find(e => e.kind === 'receipt_delivery').reason, 'receipt_unconfirmed');
    c.bridge.dispose();
  }
});

test('readback can establish revocation while leaving an unacknowledged first frame unknown', async () => {
  let status;
  const s = setup({ receipt(body, meta, report) {
    if (body.status !== 'started') return ok(report);
    status = { ...statusView(report), status: 'revoked_unconfirmed', source: 'server_revocation',
      reason: 'ownership_changed', receipt_seq: 0, last_receipt: null };
    return offline();
  }, status: () => ok(status) }, { unbound: true });
  const c = coordinator(s);
  await c.bridge.requestWave();
  s.advance(25); s.present();
  await c.bridge.flushReceipts();
  assert.equal(s.controller.snapshot().active, null);
  assert.deepEqual(c.calls('receipt').map(r => r.body.status), ['started', 'interrupted']);
  assert.equal(c.calls('status').length, 1);
  const start = c.events.find(e => e.kind === 'receipt_delivery' && e.receipt_seq === 1);
  assert.deepEqual([start.status, start.reason], ['unconfirmed', 'motion_execution_revoked']);
  c.bridge.dispose();
});

test('receipt and cancel keep 401 and known 400/409 rejections distinct from a transport outage', async () => {
  for (const op of ['receipt', 'cancel']) {
    for (const [code, reason] of [[401, 'authentication_required'], [400, 'motion_renderer_mismatch'],
      [409, 'motion_renderer_mismatch'], [503, 'receipt_unconfirmed']]) {
      const s = setup({ [op]: () => ({ status: code, body: { detail: 'motion_renderer_mismatch' } }),
        status: offline }, { unbound: true });
      const c = coordinator(s);
      await c.bridge.requestWave();
      if (op === 'receipt') {
        s.advance(30); s.present();
        await c.bridge.flushReceipts();
        const first = c.events.find(e => e.kind === 'receipt_delivery' && e.receipt_seq === 1);
        assert.deepEqual([first.status, first.reason], ['unconfirmed', reason], String(code));
        assert.equal(c.calls('receipt').filter(r => r.body.receipt_seq === 1).length, code === 503 ? 2 : 1);
        assert.equal(s.controller.snapshot().active === null, code !== 503,
          'auth and exact ownership rejections stop locally; an outage does not assert revocation');
      } else {
        c.bridge.cancel('hidden');
        await drain();
        const ack = c.events.find(e => e.kind === 'cancel_delivery');
        assert.equal(ack.status, 'unconfirmed');
        assert.equal(ack.reason, code === 401 ? 'authentication_required' : code === 503 ? 'unconfirmed' : 'request_rejected');
        assert.equal(c.calls('cancel').length, code === 503 ? 2 : 1);
        assert.equal(s.controller.snapshot().active, null);
      }
      c.bridge.dispose();
    }
  }
});

test('a timed-out register, observe or claim that ignores abort cannot admit late or duplicate work', async () => {
  for (const op of ['register', 'observe', 'claim']) {
    let n = 0, old, timerMeta;
    const hung = deferred(), sent = deferred();
    const s = setup({ [op](body, meta, response) {
      if (++n > 1) return ok({ ...response, replay: true });
      timerMeta = meta; old = clone(response); sent.resolve();
      return hung.promise;
    }, status: () => ok(statusView(old)) }, { unbound: true });
    const c = coordinator(s);
    const action = c.bridge.requestWave();
    await sent.promise;
    assert.equal(timerMeta.timeout_ms, 1200);
    s.advance(timerMeta.timeout_ms);
    assert.equal((await action).status, 'accepted', op);
    assert.equal(timerMeta.signal.aborted, true);
    assert.equal(c.calls(op).length, 2);
    assert.deepEqual(c.calls(op)[0].body, c.calls(op)[1].body);
    assert.equal(c.calls('plan').length, 1);
    hung.resolve(ok(old)); await drain();
    assert.equal(c.admissions(), 1);
    c.bridge.dispose();
  }
});

test('a slow terminal receipt is recovered by exact status; a late failed ACK cannot undo it', async () => {
  const hung = deferred(), sent = deferred();
  let stored, meta;
  const s = setup({ receipt(body, options, reply) {
    if (body.status !== 'completed') return ok(reply);
    stored = statusView(reply); meta = options; sent.resolve();
    return hung.promise;
  }, status: () => ok(stored) }, { unbound: true });
  const c = coordinator(s);
  await c.bridge.requestWave();
  for (let i = 0; i < 12; i++) { s.advance(100); s.present(); }
  await sent.promise;
  s.advance(meta.timeout_ms);
  await c.bridge.flushReceipts();
  assert.equal(meta.signal.aborted, true);
  assert.equal(c.bridge.snapshot().owner_state.outcome, 'completed');
  hung.resolve({ status: 409, body: { detail: 'motion_renderer_mismatch' } }); await drain();
  assert.deepEqual(c.events.filter(e => e.kind === 'receipt_delivery').map(e => e.status), ['acknowledged', 'acknowledged']);
  c.bridge.dispose();
});

test('cancel ACKs with a foreign execution, source, reason or terminal fact stay unconfirmed', async () => {
  for (const patch of [{ execution_id: 'other-id' }, { source: 'server_authorization' },
    { reason: 'other-cancellation' }, { status: 'completed', source: 'browser_renderer_report', reason: null,
      receipt_seq: 2, last_receipt: null }]) {
    const s = setup({ cancel: (body, meta, reply) => ok({ ...reply, ...patch }) });
    const ctx = s.context();
    await s.transport.plan(ctx); await s.transport.claim(ctx);
    await assert.rejects(s.transport.cancel({ ...ctx, reason: 'explicit_cancel' }, { recover: true }), /invalid_cancel_ack/);
    assert.equal(s.calls.filter(c => c.operation === 'cancel').length, 1);
    await assert.rejects(s.transport.claim(ctx), /cancelled/);
  }
});

function preparedWave(s, ctx) {
  const wire = s.transport.registeredRenderer(ctx);
  return { step_id: ctx.request_id, kind: 'wave', c1_request_id: ctx.request_id, c1_prepared: true,
    requires_c1_claim: true, c1_candidate: { ...clone(examples.candidate_execution_response), identity: ctx.identity,
      renderer: wire, request_id: ctx.request_id }, c1_plan: { ...clone(examples.claim_response.plan), plan_id: ctx.request_id } };
}

test('a scene-prepared wave skips inference and charges the shorter original scene deadline', async () => {
  const s = setup(), ctx = s.context('prepared-wave');
  await s.transport.register(ctx);
  const step = preparedWave(s, ctx);
  const scope = { ...ctx, deadline_ms: ctx.started_at_ms + 1800 };
  assert.throws(() => s.transport.adoptSceneWave(scope, { ...step, c1_request_id: 'other' }));
  assert.equal(s.transport.adoptSceneWave(scope, step).status, 'planned_only');
  const grant = await s.transport.claim(scope);
  assert.deepEqual(s.calls.map(v => v.operation), ['register', 'observe', 'claim']);
  assert.equal(grant.deadline_ms, scope.deadline_ms);
  assert.equal(grant.request_id, step.step_id);
  assert.equal(grant.plan.duration_ms, 1200);
});

test('scene wave reads an accepted but lost C1 claim once and keeps its original authorization off the local controller', async () => {
  let stored;
  const s = setup({
    claim(body, meta, reply) { stored = statusView(reply); return offline(); },
    status() { return ok(stored); },
  }, { sceneReadbackOnly: true });
  const ctx = s.context('lost-scene-wave');
  await s.transport.register(ctx);
  s.transport.adoptSceneWave(ctx, preparedWave(s, ctx));
  await assert.rejects(s.transport.claim(ctx, { recover: true }), /claim_unconfirmed/);
  assert.deepEqual(s.calls.map(c => c.operation), ['register','observe','claim','status']);
  assert.ok(s.calls.slice(2).every(c => c.body.request_id === ctx.request_id));
  assert.equal(s.controller.snapshot().active, null);
  assert.deepEqual(s.receipts, []);
});
