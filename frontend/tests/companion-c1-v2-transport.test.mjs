import assert from 'node:assert/strict';
import { test } from 'node:test';
import { CompanionC1Transport } from '../companion-c1-transport.js';
import { CompanionExecutionBridge } from '../companion-execution-bridge.js';
import { MotionExecutionController } from '../companion-motion-controller.js';
import { motionCapabilities } from '../companion-motion-plan.js';
import fixture from './fixtures/b-c1-proposal-upper-v2.json' with { type: 'json' };

const clone = structuredClone;
const contract = { version: fixture.register.contract_version, commit_sha: fixture.producer_commit };
const identity = fixture.register.expected_identity;
const wire = fixture.register_response.renderer;
const scope = { contract_version: contract.version, expected_identity: identity, renderer: wire };
const responseScope = { contract_version: contract.version, identity, renderer: wire };
const flags = { virtual_only: true, actuator_execution: false };
const instruction = '执行测试动作';
const local = { identity, renderer_instance_id: 'local-upper', execution_epoch: 3, rig_version: 'xiaoyu_upper_body_v2' };
const left = fixture.arms.left;
const normalized = plan => ({ ...clone(plan), root_motion: { kind: 'stay' } });
const turn = () => new Promise(resolve => setImmediate(resolve));
const pass = body => ({ status: 200, body });
function deferred() {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

// These are scripted producer responses and recorded renderer calls. The real
// adapter, coordinator and controller decide admission, deadlines and receipts.
function harness(example = left, { hooks = {}, reservation, confirmation, unbound = false } = {}) {
  const plan = clone(example.plan), id = plan.plan_id;
  const wireExecution = 'motion-19-' + id;
  let now = 1000, descriptor = { ...clone(local), identity: unbound ? null : clone(identity) };
  const calls = [], emitted = [], receipts = [];
  const record = (op, body) => calls.push({ op, body: clone(body), at: now });
  const selected = op => calls.filter(call => call.op === op);
  const robot = new EventTarget();
  const controller = new MotionExecutionController({ clock: () => now, onReceipt(value) {
    receipts.push(value);
    robot.dispatchEvent(new CustomEvent('motion-receipt', { detail: value }));
  } });
  if (!unbound) assert.equal(controller.bind(descriptor).ok, true);
  robot.getMotionBinding = () => clone(descriptor);
  robot.getMotionCapabilities = () => motionCapabilities(descriptor?.rig_version);
  robot.getMotionSnapshot = () => ({ ...controller.snapshot(), rig: { root: { x: 0, y: 0, z: 0.5, yaw_deg: 0 } } });
  robot.bindMotion = value => {
    const result = controller.bind(value);
    if (result.ok) descriptor = clone(value);
    return result;
  };
  robot.cancelMotion = reason => {
    record('localCancel', reason);
    controller.invalidate(reason);
    descriptor = { ...descriptor, identity: null, execution_epoch: descriptor.execution_epoch + 1 };
    robot.dispatchEvent(new CustomEvent('motion-binding-change', { detail: { reason, binding: clone(descriptor) } }));
  };
  robot.invalidateMotion = robot.cancelMotion;
  robot.reserveMotionPose = body => {
    record('reserve', body);
    assert.deepEqual(body, { guard_version: 'b_pose_guard_v1', binding: local, request_id: id, plan: normalized(plan) });
    const value = { guard_version: 'b_pose_guard_v1', binding: clone(local), request_id: id,
      reservation_id: 'capture-' + id, captured_at_ms: now, expires_at_ms: now + 250,
      joint_pose: clone(example.joint_pose) };
    return reservation ? reservation(value) : { ok: true, reservation: value };
  };
  robot.confirmMotionPose = body => {
    record('confirm', body);
    return confirmation ? confirmation(body) : { ok: true };
  };
  robot.releaseMotionPose = body => { record('release', body); return true; };
  robot.executeMotion = grant => {
    record('execute', grant);
    return controller.admit(grant, now, () => true);
  };

  function reply(op, body) {
    if (op === 'register') return clone(fixture.register_response);
    if (op === 'plan') return { request_id: id, identity: clone(identity), rig_version: 'lite_motion_v1',
      context_snapshot_id: 'synthetic-snapshot', provider: 'qwen_omni', fallback_from: null, fallback_reason: null,
      world_revision: 'synthetic-world', plan: clone(plan), execution: { ...clone(responseScope), ...flags,
        request_id: id, status: 'candidate_ready', executed: false, candidate_remaining_ms: 10_000 } };
    if (op === 'observe') return { ...clone(responseScope), replay: false, observation: {
      source: 'browser_renderer_report', coordinate_space: 'virtual_scene_root', renderer: clone(wire),
      observation_seq: body.observation_seq, position: [0, 0, 0.5], yaw_deg: 0, age_ms: 0, fresh: true,
      ...(example.joint_pose ? { joint_pose: clone(example.joint_pose) } : {}) } };
    if (op === 'claim') {
      const value = clone(fixture.claim_left_response);
      Object.assign(value, { request_id: id, execution_id: wireExecution, action: plan.action,
        duration_ms: plan.duration_ms, lease_remaining_ms: plan.duration_ms + 2000, plan: clone(plan) });
      if (example.pose_binding) value.pose_binding = clone(example.pose_binding);
      else delete value.pose_binding;
      return value;
    }
    if (op === 'cancel') return { ...clone(responseScope), ...flags, request_id: id, reason: body.reason,
      executed: false, status: 'retired', renderer_retired: body.reason === 'unmounted', planning_cancelled: false };
    if (op === 'receipt') return { ...clone(responseScope), ...flags, request_id: id, execution_id: wireExecution,
      status: body.status, source: 'browser_renderer_report', reason: body.reason ?? null, action: plan.action,
      duration_ms: plan.duration_ms, lease_remaining_ms: Math.max(0, 1000 + plan.duration_ms + 2000 - now),
      receipt_seq: body.receipt_seq, replay: false,
      ...(example.pose_binding ? { pose_binding: { ...clone(example.pose_binding),
        start_window_remaining_ms: Math.max(0, 1250 - now) } } : {}),
      last_receipt: { source: 'browser_renderer_report', status: body.status, reason: body.reason ?? null,
        receipt_seq: body.receipt_seq, age_ms: 0, fresh: true } };
    throw new Error('Unexpected producer operation ' + op);
  }
  const transport = new CompanionC1Transport({ robot, contract, clock: () => now, wireId: () => wire.renderer_instance_id,
    send(op, body, meta) {
      assert.deepEqual(meta.contract, contract);
      assert.ok(meta.signal instanceof AbortSignal);
      record(op, body);
      const value = reply(op, body);
      return hooks[op] ? hooks[op](value, body, meta) : pass(value);
    } });
  const bridge = new CompanionExecutionBridge({ robot, transport, contract, clock: () => now,
    requestId: () => id, onEvent: value => emitted.push(value) });
  const ctx = { ...clone(local), contract, request_id: id, action: plan.action, instruction, allow_remote_fallback: false,
    started_at_ms: now, deadline_ms: now + 90_000, signal: new AbortController().signal };
  function draw(ms) {
    now += ms;
    if (controller.advance(now)) controller.presented(now);
  }
  return { transport, robot, controller, bridge, ctx, selected, calls, receipts, emitted, draw, wireExecution,
    advance: ms => { now += ms; }, setDescriptor: value => { descriptor = clone(value); } };
}

for (const example of [...fixture.named_plans.map(plan => ({ plan })), ...Object.values(fixture.arms)]) {
  const { plan } = example;
  test('pinned v2 coordinator claims and delivers controller receipts for ' + plan.plan_id, async () => {
    const s = harness(example, { unbound: true });
    assert.equal(s.bridge.bind(identity).ok, true);
    assert.equal((await s.bridge.requestMotion({ action: plan.action, instruction })).ok, true);
    const ops = s.calls.map(call => call.op);
    assert.deepEqual(ops, ['register', 'plan', ...(example.joint_pose ? ['reserve'] : []), 'observe', 'claim',
      ...(example.joint_pose ? ['confirm'] : []), 'execute']);
    assert.deepEqual(s.selected('register')[0].body, fixture.register);
    assert.deepEqual(s.selected('plan')[0].body, { ...scope, learner_id: identity.learner_id,
      request_id: plan.plan_id, instruction, allow_remote_fallback: false });
    const observation = s.selected('observe')[0].body;
    assert.deepEqual(observation, { ...scope, observation_seq: 1, position: [0, 0, 0.5], yaw_deg: 0,
      ...(example.joint_pose ? { joint_pose: example.joint_pose } : {}) });
    if (example === left) assert.deepEqual(observation, fixture.observe_left);
    assert.deepEqual(s.selected('claim')[0].body, { ...scope, request_id: plan.plan_id });
    const grant = s.selected('execute')[0].body;
    assert.deepEqual(grant, { bridge_version: 'b_renderer_v1', status: 'authorized', ...local,
      request_id: plan.plan_id, execution_id: s.wireExecution, source: 'explicit_user', deadline_ms: 1000 + plan.duration_ms + 2000,
      plan: normalized(plan) });
    if (example.pose_binding) assert.deepEqual(s.selected('confirm')[0].body, { guard_version: 'b_pose_guard_v1',
      binding: local, request_id: plan.plan_id, reservation_id: 'capture-' + plan.plan_id,
      execution_id: s.wireExecution, start_deadline_ms: 1250, pose_binding: example.pose_binding });
    assert.deepEqual(s.receipts, []);
    for (let ms = 0; ms < plan.duration_ms; ms += 50) {
      s.draw(Math.min(50, plan.duration_ms - ms));
      if (!ms) await s.bridge.flushReceipts();
    }
    await s.bridge.flushReceipts();
    assert.deepEqual(s.receipts.map(r => [r.status, r.receipt_seq]), [['started', 1], ['completed', 2]]);
    assert.deepEqual(s.selected('receipt').map(c => c.body), ['started', 'completed'].map((status, index) => ({
      ...scope, execution_id: s.wireExecution, receipt_seq: index + 1, status })));
    assert.deepEqual(s.emitted.filter(e => e.kind === 'receipt_delivery').map(e => e.status), ['acknowledged', 'acknowledged']);
    s.bridge.dispose();
  });
}

test('v2 refuses the default wave mount, changed capabilities and a foreign plan identity or action', async () => {
  const wrongProfile = harness();
  wrongProfile.setDescriptor({ ...local, rig_version: 'xiaoyu_wave_v1' });
  await assert.rejects(wrongProfile.transport.plan({ ...wrongProfile.ctx, rig_version: 'xiaoyu_wave_v1' }));
  assert.equal(wrongProfile.calls.length, 0);
  for (const change of [r => { r.rig.named_actions.pop(); }, r => { r.rig.keyframes.sides = ['right']; },
    r => { r.renderer.rig_version = 'named_actions_v1'; }]) {
    const s = harness(left, { hooks: { register(value) { change(value); return pass(value); } } });
    await assert.rejects(s.transport.plan(s.ctx));
    assert.equal(s.selected('plan').length, 0);
  }
  for (const change of [r => { r.execution.identity.session_id = 'older-session'; },
    r => { r.plan = { ...fixture.named_plans[0], plan_id: left.plan.plan_id }; },
    r => { r.plan.duration_ms = 99; }, r => { r.plan.keyframes[0].joints = { neck: { pitch: 1 } }; }]) {
    const s = harness(left, { hooks: { plan(value) { change(value); return pass(value); } } });
    await assert.rejects(s.transport.plan(s.ctx));
    await assert.rejects(s.transport.claim(s.ctx));
    assert.equal(s.selected('reserve').length, 0);
  }
});

test('a named claim must match its candidate, motion execution ID, duration and bounded v2 lease', async () => {
  const example = { plan: fixture.named_plans[0] };
  for (const change of [r => { r.execution_id = 'wave-19-named-rest'; }, r => { r.duration_ms++; },
    r => { r.action = 'nod'; }, r => { r.plan.duration_ms++; }, r => { r.lease_remaining_ms = 2101; },
    r => { r.lease_remaining_ms = 99; }, r => { r.pose_binding = clone(left.pose_binding); }]) {
    const s = harness(example, { hooks: { claim(value) { change(value); return pass(value); } } });
    await s.transport.plan(s.ctx);
    await assert.rejects(s.transport.claim(s.ctx));
    assert.equal(s.selected('execute').length, 0);
  }
});

test('foreign or incomplete local joint reservations cannot reach a wire claim', async () => {
  for (const change of [r => { r.request_id = 'previous-request'; }, r => { r.binding.execution_epoch++; },
    r => { r.guard_version = 'unknown'; }, r => { r.expires_at_ms++; }, r => { r.captured_at_ms++; },
    r => { r.joint_pose.ownership_epoch = 0; }, r => { r.joint_pose.joints.elbow_left.owner = 'speech'; },
    r => { r.joint_pose = clone(fixture.arms.right.joint_pose); },
    r => { delete r.joint_pose.joints.shoulder_left.axes.twist; }, r => { r.joint_pose.joints.wrist_left.axes.roll = 0; }]) {
    const s = harness(left, { reservation(value) { change(value); return { ok: true, reservation: value }; } });
    await s.transport.plan(s.ctx);
    await assert.rejects(s.transport.claim(s.ctx));
    assert.equal(s.selected('claim').length, 0);
  }
});

test('every accepted joint observation must echo the reserved joint table and actual sequence', async () => {
  for (const change of [o => { o.observation_seq++; }, o => { o.joint_pose.ownership_epoch++; },
    o => { o.joint_pose.joints.shoulder_left.owner = 'user'; }, o => { o.joint_pose.joints.wrist_left.axes.pitch++; },
    o => { delete o.joint_pose.joints.elbow_left; }, o => { o.joint_pose = clone(fixture.arms.right.joint_pose); },
    o => { o.source = 'server_authorization'; }]) {
    const s = harness(left, { hooks: { observe(value) { change(value.observation); return pass(value); } } });
    await s.transport.plan(s.ctx);
    await assert.rejects(s.transport.claim(s.ctx));
    assert.equal(s.selected('claim').length, 0);
    assert.equal(s.selected('confirm').length, 0);
  }
});

test('an authorized wire envelope cannot seal a foreign or incomplete start-pose proof', async () => {
  for (const [field, value] of Object.entries({ source: 'server_authorization', side: 'right', observation_seq: 2,
    ownership_epoch: 8, sample_age_ms: 251, start_window_remaining_ms: 251, first_frame_ms: 0,
    required_joints: ['shoulder_left'], start_angles: { shoulder_left: { lift: 4 } }, unrelated: true })) {
    const s = harness(left, { hooks: { claim(response) { response.pose_binding[field] = value; return pass(response); } } });
    await s.transport.plan(s.ctx);
    await assert.rejects(s.transport.claim(s.ctx), undefined, field);
    assert.equal(s.selected('confirm').length, 0, field);
  }
  for (const change of [r => { delete r.pose_binding; }, r => { r.pose_binding.start_angles.wrist_left.pitch = 0; },
    r => { r.pose_binding.start_angles.shoulder_left.twist = -1; },
    r => { r.pose_binding.sample_age_ms = 60; r.pose_binding.start_window_remaining_ms = 191; }]) {
    const s = harness(left, { hooks: { claim(value) { change(value); return pass(value); } } });
    await s.transport.plan(s.ctx);
    await assert.rejects(s.transport.claim(s.ctx));
    assert.equal(s.selected('confirm').length, 0);
  }
  const lost = harness(left, { confirmation: () => ({ ok: false, reason: 'ownership_changed' }) });
  await lost.transport.plan(lost.ctx);
  await assert.rejects(lost.transport.claim(lost.ctx));
  assert.equal(lost.selected('confirm').length, 1);
});

test('both start and execution deadlines charge the round trip and can only tighten on replay', async () => {
  let claimNumber = 0, s;
  s = harness(left, { hooks: {
    observe(response, body, meta) {
      assert.ok(meta.timeout_ms <= 250);
      s.advance(20);
      return pass(response);
    },
    claim(response, body, meta) {
      if (++claimNumber === 1) {
        assert.ok(meta.timeout_ms <= 230);
        s.advance(120);
        response.lease_remaining_ms = 2600;
        response.pose_binding.sample_age_ms = 100;
        response.pose_binding.start_window_remaining_ms = 150;
      } else {
        response.replay = true;
        response.lease_remaining_ms = 2540;
        response.pose_binding.sample_age_ms = 100;
        response.pose_binding.start_window_remaining_ms = 100;
      }
      return pass(response);
    },
  } });
  await s.transport.plan(s.ctx);
  const first = await s.transport.claim(s.ctx);
  assert.equal(first.deadline_ms, 1020 + 2600);
  assert.equal(s.selected('confirm')[0].body.start_deadline_ms, 1020 + 150);
  s.advance(10);
  const retry = await s.transport.claim(s.ctx);
  assert.deepEqual(retry, first);
  assert.equal(s.selected('confirm').at(-1).body.start_deadline_ms, 1170);
  assert.equal(s.selected('reserve').length, 1);
  assert.equal(s.selected('observe').length, 1);
  s.advance(21);
  await assert.rejects(s.transport.claim(s.ctx));
  assert.equal(s.selected('claim').length, 2, 'the earlier start cutoff prevents another wire claim');
});

test('a first response after the 250 ms capture window cannot authorize or revive its request', async () => {
  let s;
  s = harness(left, { hooks: { claim(response) { s.advance(251); return pass(response); } } });
  await s.transport.plan(s.ctx);
  await assert.rejects(s.transport.claim(s.ctx));
  await assert.rejects(s.transport.claim(s.ctx));
  assert.deepEqual(s.calls.filter(c => c.op !== 'release').map(c => c.op), ['register', 'plan', 'reserve', 'observe', 'claim']);
  assert.ok(s.selected('release').some(c => c.body.reservation_id === 'capture-arm-left'));
});

test('concurrent claims retain a single observed pose, original proof and execution ID', async () => {
  const sent = deferred(), response = deferred();
  let first = true;
  const s = harness(left, { hooks: { claim(value) {
    if (first) { first = false; sent.resolve(value); return response.promise; }
    value.replay = true;
    return pass(value);
  } } });
  await s.transport.plan(s.ctx);
  const a = s.transport.claim(s.ctx), b = s.transport.claim(s.ctx);
  const original = await sent.promise;
  await turn();
  assert.deepEqual(s.calls.map(c => c.op), ['register', 'plan', 'reserve', 'observe', 'claim']);
  response.resolve(pass(original));
  const grants = await Promise.all([a, b]);
  assert.deepEqual(grants[0], grants[1]);
  assert.equal(s.selected('reserve').length, 1);
  assert.equal(s.selected('observe').length, 1);
  assert.ok(s.selected('confirm').length >= 1);
  for (const call of s.selected('confirm')) {
    assert.equal(call.body.pose_binding.observation_seq, 1);
    assert.equal(call.body.start_deadline_ms, 1250);
    assert.equal(call.body.execution_id, 'motion-19-arm-left');
  }
});

test('ambiguous observe and claim retry only the original capture, sequence and deadline', async () => {
  let observes = 0, claims = 0, s;
  s = harness(left, { hooks: {
    observe(response) {
      if (++observes === 1) { s.advance(15); throw new Error('lost observation acknowledgement'); }
      response.replay = true;
      return pass(response);
    },
    claim(response) {
      if (++claims === 1) { s.advance(20); throw new Error('lost claim acknowledgement'); }
      response.replay = true;
      return pass(response);
    },
  } });
  await s.transport.plan(s.ctx);
  await assert.rejects(s.transport.claim(s.ctx), /lost observation/);
  await assert.rejects(s.transport.claim(s.ctx), /lost claim/);
  const grant = await s.transport.claim(s.ctx);
  assert.equal(grant.deadline_ms, 1015 + 2800);
  assert.deepEqual(s.selected('observe').map(call => call.body), [fixture.observe_left, fixture.observe_left]);
  assert.equal(s.selected('reserve').length, 1);
  assert.equal(s.selected('confirm')[0].body.start_deadline_ms, 1250);
  assert.equal(s.selected('confirm')[0].body.pose_binding.observation_seq, 1);
});

test('a replay may reduce remaining time but cannot substitute a different original pose', async () => {
  for (const change of [pose => { pose.observation_seq = 2; }, pose => { pose.sample_age_ms = 10; },
    pose => { pose.start_angles.shoulder_left.lift = 5; }]) {
    let n = 0;
    const s = harness(left, { hooks: { claim(response) {
      if (++n > 1) { response.replay = true; response.pose_binding.start_window_remaining_ms = 220; change(response.pose_binding); }
      return pass(response);
    } } });
    await s.transport.plan(s.ctx);
    await s.transport.claim(s.ctx);
    await assert.rejects(s.transport.claim(s.ctx));
    assert.equal(s.selected('confirm').length, 1);
    assert.equal(s.selected('observe').length, 1);
  }
});

test('cancellation releases this exact capture before a remote failure; a late claim cannot seal it', async () => {
  const sent = deferred(), reply = deferred();
  const s = harness(left, { hooks: {
    claim(value) { sent.resolve(value); return reply.promise; },
    cancel() { throw new Error('lost cancellation acknowledgement'); },
  } });
  await s.transport.plan(s.ctx);
  const claiming = s.transport.claim(s.ctx);
  const late = await sent.promise;
  const cancelled = s.transport.cancel({ ...s.ctx, reason: 'explicit_cancel' });
  assert.deepEqual(s.selected('release')[0].body, { guard_version: 'b_pose_guard_v1', binding: local,
    request_id: 'arm-left', reservation_id: 'capture-arm-left', reason: 'explicit_cancel' });
  await assert.rejects(cancelled, /lost cancellation/);
  reply.resolve(pass(late));
  await assert.rejects(claiming);
  await assert.rejects(s.transport.claim(s.ctx));
  assert.equal(s.selected('confirm').length, 0);
  assert.equal(s.selected('reserve').length, 1);
});

test('cancelling during renderer registration also prevents the queued request from acquiring an arm', async () => {
  const sent = deferred(), reply = deferred();
  const s = harness(left, { hooks: {
    register(value) { sent.resolve(value); return reply.promise; },
    cancel() { throw new Error('lost cancellation acknowledgement'); },
  } });
  const planning = s.transport.plan(s.ctx);
  const settled = Promise.allSettled([planning]);
  const registered = await sent.promise;
  const cancelled = s.transport.cancel({ ...s.ctx, reason: 'explicit_cancel' });
  const cancelDone = Promise.allSettled([cancelled]);
  reply.resolve(pass(registered));
  await Promise.all([settled, cancelDone]);
  await assert.rejects(s.transport.claim(s.ctx));
  assert.equal(s.selected('reserve').length, 0);
  assert.equal(s.selected('claim').length, 0);
});

test('a synchronous cancellation inside reserve releases the returned reservation before observing it', async () => {
  let s, cancelled;
  s = harness(left, { reservation(value) {
    cancelled = s.transport.cancel({ ...s.ctx, reason: 'explicit_cancel' });
    return { ok: true, reservation: value };
  } });
  await s.transport.plan(s.ctx);
  await assert.rejects(s.transport.claim(s.ctx));
  await cancelled;
  assert.deepEqual(s.selected('release').map(call => call.body.reservation_id), ['capture-arm-left']);
  assert.equal(s.selected('observe').length, 0);
  assert.equal(s.selected('claim').length, 0);
});

test('unmount while the pose observation is in flight blocks its late acknowledgement and wire claim', async () => {
  const sent = deferred(), reply = deferred();
  const s = harness(left, { hooks: { observe(value) { sent.resolve(value); return reply.promise; } } });
  await s.transport.plan(s.ctx);
  const claiming = s.transport.claim(s.ctx);
  const late = await sent.promise;
  s.setDescriptor(null);
  const cancelled = s.transport.cancel({ ...s.ctx, reason: 'unmounted' });
  assert.deepEqual(s.selected('release')[0].body.binding, local);
  assert.equal((await cancelled).renderer_retired, true);
  s.setDescriptor({ ...local, renderer_instance_id: 'new-mount', execution_epoch: 4 });
  reply.resolve(pass(late));
  await assert.rejects(claiming);
  assert.equal(s.selected('claim').length, 0);
  assert.equal(s.selected('confirm').length, 0);
});

test('mount retirement through another request releases the pending arm and rejects a late claim', async () => {
  const claimSent = deferred(), claimReply = deferred(), cancelSent = deferred(), cancelReply = deferred();
  const s = harness(left, { hooks: {
    claim(value) { claimSent.resolve(value); return claimReply.promise; },
    cancel(value, body) { cancelSent.resolve({ ...value, request_id: body.request_id }); return cancelReply.promise; },
  } });
  await s.transport.plan(s.ctx);
  const claiming = s.transport.claim(s.ctx);
  const late = await claimSent.promise;
  const retiring = s.transport.cancel({ ...s.ctx, request_id: 'other-request', reason: 'unmounted' });
  assert.deepEqual(s.selected('release').map(call => call.body.reservation_id), ['capture-arm-left']);
  const retired = await cancelSent.promise;
  assert.equal(retired.renderer_retired, true);
  cancelReply.resolve(pass(retired));
  assert.equal((await retiring).renderer_retired, true);
  claimReply.resolve(pass(late));
  await assert.rejects(claiming);
  assert.equal(s.selected('confirm').length, 0);
  await assert.rejects(s.transport.claim(s.ctx));
});

test('time spent synchronously confirming a pose cannot return a grant past the start window', async () => {
  let s;
  s = harness(left, { confirmation() { s.advance(251); return { ok: true }; } });
  await s.transport.plan(s.ctx);
  await assert.rejects(s.transport.claim(s.ctx));
  assert.equal(s.selected('confirm').length, 1);
  assert.ok(s.selected('release').some(c => c.body.reservation_id === 'capture-arm-left'));
  assert.equal(s.selected('execute').length, 0);
  await assert.rejects(s.transport.claim(s.ctx));
  assert.equal(s.selected('confirm').length, 1);
});

function rejectedStart(reason) { return { status: 409, body: { detail: reason } }; }

test('a receipt acknowledgement must carry the original arm proof with a nonincreasing remaining window', async () => {
  for (const change of [r => { delete r.pose_binding; }, r => { r.pose_binding.ownership_epoch++; },
    r => { r.pose_binding.side = 'right'; }, r => { r.pose_binding.observation_seq++; },
    r => { delete r.pose_binding.start_angles.elbow_left.bend; }, r => { r.pose_binding.start_angles.shoulder_left.lift++; },
    r => { r.pose_binding.sample_age_ms++; }, r => { r.pose_binding.start_window_remaining_ms = 220; }]) {
    const s = harness(left, { hooks: {
      claim(r) { r.pose_binding.start_window_remaining_ms = 200; return pass(r); },
      receipt(r) { r.pose_binding.start_window_remaining_ms = 175; change(r); return pass(r); },
    } });
    await s.transport.plan(s.ctx);
    const grant = await s.transport.claim(s.ctx);
    const receipt = { ...local, contract, bridge_version: 'b_renderer_v1', source: 'browser_renderer',
      request_id: left.plan.plan_id, execution_id: grant.execution_id, receipt_seq: 1,
      status: 'started', reason: null, elapsed_ms: 25 };
    s.advance(25);
    await assert.rejects(s.transport.receipt(receipt));
    assert.equal(s.selected('confirm').length, 1);
  }
});

test('a named receipt acknowledgement cannot attach a trajectory pose proof', async () => {
  const plan = fixture.named_plans[0];
  const s = harness({ plan }, { hooks: { receipt(r) { r.pose_binding = clone(left.pose_binding); return pass(r); } } });
  await s.transport.plan(s.ctx);
  const grant = await s.transport.claim(s.ctx);
  await assert.rejects(s.transport.receipt({ ...local, contract, bridge_version: 'b_renderer_v1', source: 'browser_renderer',
    request_id: plan.plan_id, execution_id: grant.execution_id, receipt_seq: 1, status: 'started', reason: null, elapsed_ms: 25 }));
  assert.equal(s.selected('confirm').length, 0);
});

for (const reason of ['motion_start_pose_stale', 'motion_start_pose_epoch', 'motion_execution_revoked']) {
  test('a definitive ' + reason + ' for a genuine started receipt stops the owned trajectory', async () => {
    const s = harness(left, { unbound: true, hooks: { receipt(response, body) {
      return body.status === 'started' ? rejectedStart(reason) : pass(response);
    } } });
    assert.equal(s.bridge.bind(identity).ok, true);
    assert.equal((await s.bridge.requestMotion({ action: null, instruction })).ok, true);
    s.draw(25);
    await s.bridge.flushReceipts();
    assert.deepEqual(s.receipts.map(r => r.status), ['started', 'interrupted']);
    assert.equal(s.selected('localCancel').length, 1);
    assert.deepEqual(s.emitted.filter(e => e.kind === 'receipt_delivery').map(e => e.status), ['unconfirmed', 'acknowledged']);
    assert.equal(s.emitted.find(e => e.kind === 'receipt_delivery').reason, reason);
    assert.deepEqual(s.selected('receipt').map(call => call.body.status), ['started', 'interrupted']);
    s.bridge.dispose();
  });
}

test('an old page’s delayed start rejection cannot retire a replacement binding', async () => {
  const sent = deferred(), reply = deferred();
  const s = harness(left, { unbound: true, hooks: { receipt(response, body) {
    if (body.status !== 'started') return pass(response);
    sent.resolve();
    return reply.promise;
  } } });
  assert.equal(s.bridge.bind(identity).ok, true);
  assert.equal((await s.bridge.requestMotion({ action: null, instruction })).ok, true);
  s.draw(25);
  await sent.promise;
  s.robot.cancelMotion('unmounted');
  const successor = { ...local, identity: { ...identity, session_id: 'next-session' },
    renderer_instance_id: 'next-mount', execution_epoch: 4 };
  assert.equal(s.robot.bindMotion(successor).ok, true);
  reply.resolve(rejectedStart('motion_execution_revoked'));
  await s.bridge.flushReceipts();
  assert.deepEqual(s.selected('localCancel').map(call => call.body), ['unmounted']);
  assert.deepEqual(s.robot.getMotionSnapshot().binding, successor);
  s.bridge.dispose();
});
