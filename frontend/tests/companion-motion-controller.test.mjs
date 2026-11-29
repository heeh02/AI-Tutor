import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import {
  MotionExecutionController, normalizeBinding, normalizeIdentity, sameBinding,
} from '../companion-motion-controller.js';

const fixture = JSON.parse(readFileSync(new URL('./fixtures/b-renderer-wave-v1.json', import.meta.url), 'utf8'));
const upper = JSON.parse(readFileSync(new URL('./fixtures/b-renderer-upper-body-v2.json', import.meta.url), 'utf8'));
const t0 = fixture.now_ms;

function grant(id, fields = {}) {
  const value = structuredClone(fixture.authorization);
  if (id !== undefined) {
    value.request_id = value.plan.plan_id = 'wave-' + id;
    value.execution_id = 'execution-' + id;
  }
  return Object.assign(value, fields);
}

function harness(onReceipt) {
  const receipts = [];
  let now = t0;
  const controller = new MotionExecutionController({ clock: () => now, onReceipt: receipt => {
    receipts.push(receipt);
    onReceipt?.(receipt, controller);
  } });
  assert.equal(controller.bind(fixture.binding).status, 'bound');
  return { controller, receipts, time(value) { now = value; } };
}

function present(controller, now) {
  const frame = controller.advance(now);
  assert.ok(frame);
  assert.equal(controller.presented(now), true);
  return frame;
}

function upperGrant(plan, fields = {}) {
  return { ...grant(), ...structuredClone(upper.binding), plan: structuredClone(plan),
    execution_id: 'execution-' + plan.plan_id, request_id: plan.plan_id, ...fields };
}

test('guarded start failures retain their actual cancellation reason before a started receipt', () => {
  for (const reason of ['pose_start_expired', 'pose_guard_invalidated']) {
    const { controller, receipts } = harness();
    assert.ok(controller.admit(grant(reason)).ok);
    assert.ok(controller.advance(t0 + 10));
    assert.ok(controller.cancel(reason));
    assert.equal(controller.presented(t0 + 10), false);
    assert.deepEqual(receipts.map(r => [r.status, r.reason, r.elapsed_ms]), [['interrupted', reason, 0]]);
  }
});

test('normalizes the Rust five-part identity and projects immutable bindings from envelopes', () => {
  const identity = { ...fixture.binding.identity, namespace: 'real', learner_epoch: 0, generation: 0,
    learner_id: '🐟'.repeat(32) };
  const binding = { ...fixture.binding, identity, execution_epoch: 0 };
  const normalized = normalizeBinding(binding);
  assert.deepEqual(normalized, binding);
  assert.ok(Object.isFrozen(normalized) && Object.isFrozen(normalized.identity));
  assert.ok(sameBinding({ ...binding, status: 'started' }, binding));
  identity.learner_id = 'changed';
  assert.equal(normalized.identity.learner_id, '🐟'.repeat(32));
  assert.equal(sameBinding(binding, normalized), false);

  for (const invalid of [
    { ...identity, learner_id: '🐟'.repeat(33) }, { ...identity, learner_id: '' },
    { ...identity, session_id: 'a\u0080b' }, { ...identity, session_id: '\ud800' },
    { ...identity, namespace: 'demo' }, { ...identity, generation: 1.5 },
    { ...identity, learner_epoch: Number.MAX_SAFE_INTEGER + 1 }, { ...identity, learner_epoch: -1 },
    { ...identity, extra: true }, Object.create(identity), null,
  ]) assert.equal(normalizeIdentity(invalid), null);
  assert.equal(normalizeBinding({ ...binding, renderer_instance_id: 'bad\nmount' }), null);
  assert.equal(normalizeBinding({ ...binding, execution_epoch: false }), null);
  assert.equal(sameBinding(null, null), false);
});

test('rejects planning responses, stale identity components and motions outside the Xiao Yu capability', () => {
  const { controller, receipts } = harness();
  const edits = [
    g => { g.status = 'planned_only'; }, g => { g.bridge_version = 'future'; },
    g => { g.execution = { status: 'planned_only' }; }, g => { g.rig_version = 'lite_motion_v1'; },
    g => { g.identity.namespace = 'real'; }, g => { g.identity.learner_id += '-old'; },
    g => { g.identity.learner_epoch++; }, g => { g.identity.session_id += '-old'; },
    g => { g.identity.generation++; }, g => { g.renderer_instance_id += '-old'; },
    g => { g.execution_epoch++; }, g => { g.identity = null; }, g => { g.source = 'voice'; },
    g => { g.execution_id = 'bad id'; }, g => { g.request_id = g.plan.plan_id = 'x'.repeat(97); },
    g => { g.deadline_ms = '5000'; }, g => { g.deadline_ms = Infinity; },
    g => { g.plan.protocol_version = 2; }, g => { g.plan.plan_id = 'other'; },
    g => { g.plan.action = 'nod'; }, g => { g.plan.duration_ms = 1199; },
    g => { g.plan.duration_ms = 1200.1; }, g => { g.plan.duration_ms = 10001; },
    g => { g.plan.root_motion = { kind: 'walk_to', target: [0, 0] }; },
    g => { g.plan.root_motion.target = [0, 0]; }, g => { g.plan.root_motion.device = 'head'; },
    g => { g.plan.root_motion = null; }, g => { g.plan.keyframes = [{ at_ms: 100, joints: {} }]; },
    g => { delete g.plan.keyframes; }, g => { g.plan.targets = []; },
  ];
  for (const edit of edits) {
    const value = grant();
    edit(value);
    assert.equal(controller.admit(value).status, 'rejected', edit.toString());
  }
  assert.equal(controller.snapshot().active, null);
  assert.equal(controller.advance(t0), null);
  assert.deepEqual(receipts, []);
  const rustPlan = grant();
  rustPlan.plan.root_motion.target = null;
  assert.equal(controller.admit(rustPlan).status, 'accepted');
});

test('bind is idempotent, a retired epoch cannot be rebound, and old feedback always identifies the old mount', () => {
  const { controller, receipts } = harness();
  const first = grant();
  controller.admit(first);
  present(controller, t0 + 50);
  assert.equal(controller.bind(structuredClone(fixture.binding)).status, 'bound');
  const other = { ...fixture.binding, renderer_instance_id: 'new-mount',
    identity: { ...fixture.binding.identity, generation: 2 } };
  assert.equal(controller.bind(other).reason, 'stale_binding');
  assert.equal(controller.bind({ ...other, execution_epoch: 2, rig_version: 'xiaolan' }).reason, 'invalid_binding');
  assert.equal(controller.bind({ ...fixture.binding, extra: true }).reason, 'invalid_binding');
  const second = { ...other, execution_epoch: 2 };
  assert.equal(controller.bind(second).status, 'bound');
  assert.deepEqual(receipts.map(r => [r.status, r.reason]), [['started', null], ['interrupted', 'binding_changed']]);
  assert.deepEqual(normalizeBinding(receipts[1]), fixture.binding);
  assert.equal(controller.admit(first, t0).reason, 'stale_binding');
  const current = grant('new', second);
  assert.equal(controller.admit(current, t0 + 51).status, 'accepted');
  // A stale async callback carries both an old token and an old clock sample.
  assert.equal(controller.admit(first, t0).reason, 'stale_binding');
  assert.equal(controller.snapshot().active.execution_id, current.execution_id);
  assert.equal(controller.invalidate('hidden'), true);
  assert.equal(controller.invalidate('hidden'), false);
  assert.deepEqual([receipts[2].status, receipts[2].reason, receipts[2].receipt_seq, receipts[2].elapsed_ms],
    ['interrupted', 'hidden', 1, 0]);
  assert.deepEqual(normalizeBinding(receipts[2]), second);
  assert.equal(controller.bind(second).reason, 'stale_binding');
  assert.equal(controller.bind(fixture.binding).reason, 'stale_binding');
  assert.equal(controller.bind({ ...second, execution_epoch: 3 }).status, 'bound');
  assert.equal(controller.admit(current, t0 + 52).reason, 'stale_binding');
  assert.equal(controller.advance(t0 + 52), null);
});

test('requires a full local lease and remembers rejected authorizations across deadline mutation', () => {
  const { controller, receipts } = harness();
  const expired = grant('expired', { deadline_ms: t0 });
  const short = grant('short', { deadline_ms: t0 + 1199.99 });
  assert.equal(controller.admit(expired).reason, 'lease_expired');
  assert.equal(controller.admit(short).reason, 'lease_too_short');
  short.deadline_ms++;
  assert.equal(controller.admit(short).reason, 'execution_id_reused');
  const boundary = grant('boundary', { deadline_ms: t0 + 1200 });
  assert.equal(controller.admit(boundary).status, 'accepted');
  for (let ms = 0; ms <= 1200; ms += 100) present(controller, t0 + ms);
  assert.deepEqual(receipts.map(r => r.status), ['started', 'completed']);
  assert.equal(receipts.at(-1).elapsed_ms, 1200);
  assert.equal(controller.admit(boundary, t0 + 1201).reason, 'lease_expired');
});

test('duplicate grants, equivalent Rust JSON and mutable caller objects never restart a wave', () => {
  const { controller, receipts } = harness();
  const value = grant();
  const original = structuredClone(value);
  let checks = 0;
  const check = () => { checks++; return true; };
  assert.equal(controller.admit(value, t0, check).status, 'accepted');
  present(controller, t0 + 100);
  const equivalent = structuredClone(original);
  equivalent.plan.root_motion.target = null;
  assert.equal(controller.admit(equivalent, t0 + 100, check).status, 'duplicate');
  assert.equal(checks, 1);
  for (const field of ['deadline_ms', 'source', 'request_id', 'duration_ms']) {
    const changed = structuredClone(original);
    if (field === 'duration_ms') changed.plan.duration_ms++;
    else if (field === 'request_id') changed.request_id = changed.plan.plan_id = 'another';
    else if (field === 'source') changed.source = 'ai';
    else changed.deadline_ms++;
    assert.equal(controller.admit(changed, t0 + 100).reason, 'execution_id_reused');
  }
  assert.equal(controller.admit({ ...original, execution_id: 'another' }, t0 + 100).reason, 'request_id_reused');
  value.identity.generation++;
  value.plan.duration_ms *= 2;
  assert.equal(controller.snapshot().binding.identity.generation, original.identity.generation);
  assert.equal(controller.advance(t0 + 125).duration_ms, 1200);
  controller.cancel();
  assert.equal(controller.admit(original, t0 + 125, check).status, 'duplicate');
  assert.equal(controller.advance(t0 + 125), null);
  assert.equal(checks, 1);
  assert.deepEqual(receipts.map(r => [r.receipt_seq, r.elapsed_ms]), [[1, 100], [2, 100]]);
});

test('12 and 60 Hz present the same 120 Hz motion samples and only the final rendered frame completes', () => {
  const scenario = fixture.scenarios.find(s => s.name === 'completed');
  function run(hz) {
    const { controller, receipts, time } = harness();
    controller.admit(grant());
    const samples = [];
    for (let frame = 0; frame * 1000 / hz < 1200; frame++) {
      const ms = frame * 1000 / hz;
      time(t0 + ms);
      const pending = controller.advance();
      if (frame % (hz / 4) === 0) samples.push([pending.elapsed_ms, pending.progress]);
      assert.equal(pending.finishing, false);
      assert.equal(controller.presented(), true);
      assert.equal(controller.presented(), false);
      assert.equal(receipts.length, frame === 0 ? 0 : 1);
    }
    time(t0 + 1200);
    assert.equal(controller.advance().finishing, true);
    assert.ok(controller.snapshot().active.elapsed_ms < 1200);
    assert.deepEqual(receipts.map(r => r.status), ['started']);
    assert.equal(controller.presented(), true);
    assert.equal(controller.presented(), false);
    assert.equal(controller.advance(), null);
    assert.deepEqual(receipts.map(r => r.status), scenario.expected_receipts);
    assert.deepEqual(receipts.map(r => r.receipt_seq), [1, 2]);
    const last = receipts.at(-1);
    assert.equal(last.elapsed_ms, 1200);
    assert.equal(last.source, 'browser_renderer');
    assert.equal(last.reason, null);
    assert.ok(sameBinding(last, fixture.binding));
    assert.equal(last.execution_id, fixture.authorization.execution_id);
    assert.deepEqual(JSON.parse(JSON.stringify(last)), last);
    return samples;
  }
  const [slow, fast] = scenario.render_hz.map(run);
  assert.deepEqual(slow, fast);
  assert.deepEqual(slow.map(([elapsed]) => elapsed), [0, 250, 500, 750, 1000]);
});

test('uses fixed ticks between endpoints and supports integer durations off the 120 Hz grid', () => {
  const { controller, receipts } = harness();
  const value = grant();
  value.plan.duration_ms = 1201;
  controller.admit(value);
  assert.equal(present(controller, t0 + 7).elapsed_ms, 0);
  assert.equal(present(controller, t0 + 9).elapsed_ms, 1000 / 120);
  for (let ms = 100; ms <= 1200; ms += 100) present(controller, t0 + ms);
  assert.equal(receipts.length, 1);
  const endpoint = present(controller, t0 + 1201);
  assert.equal(endpoint.progress, 1);
  assert.equal(receipts.at(-1).elapsed_ms, 1201);
});

test('a missed presentation, hidden-length frame gap or clock rollback cannot fabricate progress', () => {
  for (const mode of ['undrawn', 'long_gap', 'clock_regression', 'lease_expired']) {
    const { controller, receipts } = harness();
    controller.admit(grant('timing', { deadline_ms: t0 + 1200 }));
    if (mode === 'undrawn') {
      for (let ms = 0; ms < 250; ms += 25) assert.ok(controller.advance(t0 + ms));
      assert.equal(controller.advance(t0 + 260), null);
    } else if (mode === 'lease_expired') {
      for (let ms = 0; ms < 1200; ms += 100) present(controller, t0 + ms);
      assert.equal(controller.advance(t0 + 1200).finishing, true);
      assert.equal(controller.presented(t0 + 1201), false);
    } else {
      present(controller, t0 + 100);
      controller.advance(t0 + 200);
      assert.equal(controller.advance(t0 + (mode === 'long_gap' ? 351 : 199)), null);
    }
    const end = receipts.at(-1);
    assert.equal(end.status, 'interrupted');
    assert.equal(end.reason, ['long_gap', 'undrawn'].includes(mode) ? 'frame_gap' : mode);
    assert.equal(end.elapsed_ms, mode === 'undrawn' ? 0 : mode === 'lease_expired' ? 1100 : 100);
    assert.equal(end.receipt_seq, mode === 'undrawn' ? 1 : 2);
    assert.equal(controller.presented(t0 + 1300), false);
    assert.equal(controller.advance(t0 + 1310), null);
  }
});

test('the presentation gap starts when the preceding render actually returned', () => {
  const { controller, receipts } = harness();
  controller.admit(grant());
  const first = controller.advance(t0 + 40);
  assert.equal(controller.presented(t0 + 170), true);
  assert.equal(receipts[0].elapsed_ms, first.elapsed_ms);
  // 310 ms since sampling the previous pose, only 180 ms since it was drawn.
  const next = controller.advance(t0 + 350);
  assert.equal(next.elapsed_ms, 350);
  assert.equal(controller.presented(t0 + 360), true);
  assert.equal(controller.advance(t0 + 611), null);
  assert.deepEqual([receipts.at(-1).reason, receipts.at(-1).elapsed_ms], ['frame_gap', 350]);
});

test('arbitrates affected virtual joints and interrupts the displayed pose only on conflicting claims', () => {
  const { controller, receipts } = harness();
  controller.setSource('roaming', true);
  assert.ok(controller.owns('roaming', 'root'));
  assert.ok(controller.owns('idle', 'right_arm'));
  controller.setSource('camera_attention', true);
  assert.ok(controller.owns('camera_attention', 'expression_head'));
  assert.equal(controller.setSource('camera_attention', true, ['root']), false);
  assert.equal(controller.setSource('voice', true, ['hardware_head']), false);
  assert.equal(controller.owns('camera_attention', 'hardware_head'), false);
  const ai = grant('ai', { source: 'ai' });
  assert.equal(controller.admit(ai).status, 'accepted');
  assert.deepEqual(controller.snapshot().owners, { root: 'ai', right_arm: 'ai', expression_head: 'camera_attention' });
  controller.setSource('voice', true, ['expression_head']);
  assert.ok(controller.owns('voice', 'expression_head'));
  present(controller, t0 + 100);

  controller.setSource('voice', true, ['right_arm']);
  assert.deepEqual(receipts.map(r => [r.status, r.reason]), [['started', null], ['interrupted', 'preempted_voice']]);
  assert.ok(controller.owns('roaming', 'root'));
  const blocked = grant('during-voice');
  assert.equal(controller.admit(blocked, t0 + 100).reason, 'preempted_voice');
  controller.setSource('voice', false);
  assert.equal(controller.admit(blocked, t0 + 100).reason, 'preempted_voice');
  assert.equal(controller.admit(ai, t0 + 100).status, 'duplicate');
  assert.deepEqual(controller.snapshot().owners, {
    root: 'roaming', right_arm: 'idle', expression_head: 'camera_attention',
  });
  for (const barrier of ['stop', 'privacy', 'profile']) {
    controller.setSource(barrier, true);
    assert.equal(controller.admit(grant(barrier), t0 + 100).reason, 'preempted_' + barrier);
    controller.setSource(barrier, false);
  }
  assert.equal(receipts.length, 2);
});

test('explicit wave preempts AI only once it is reachable, and an offline greet can take its arm', () => {
  const { controller, receipts } = harness();
  const ai = grant('ai', { source: 'ai' });
  controller.admit(ai);
  present(controller, t0 + 100);
  const failed = grant('unreachable');
  assert.equal(controller.admit(failed, t0 + 100, () => false).reason, 'unreachable_pose');
  assert.equal(controller.admit(failed, t0 + 100, () => true).reason, 'unreachable_pose');
  assert.equal(controller.admit(grant('throw'), t0 + 100, () => { throw new Error(); }).reason, 'unreachable_pose');
  assert.equal(controller.snapshot().active.execution_id, ai.execution_id);
  const explicit = grant('explicit');
  assert.equal(controller.admit(explicit, t0 + 100, () => true).status, 'accepted');
  assert.equal(receipts[1].reason, 'preempted_explicit_user');
  assert.equal(controller.admit(grant('busy', { source: 'ai' }), t0 + 100).reason, 'busy');
  controller.setSource('explicit_user', true, ['right_arm']);
  assert.equal(receipts[2].execution_id, explicit.execution_id);
  assert.equal(receipts[2].receipt_seq, 1);
  assert.equal(receipts[2].reason, 'preempted_explicit_user');
  assert.equal(controller.advance(t0 + 101), null);
});

test('ledger remains bounded without reviving either key, even with a renewed deadline', () => {
  const { controller } = harness();
  const capacity = controller.snapshot().replay_capacity;
  assert.ok(capacity > 1 && capacity <= 1024);
  for (let i = 0; i < capacity; i++) {
    assert.equal(controller.admit(grant(i), t0).status, 'accepted');
    assert.equal(controller.cancel(), true);
  }
  assert.equal(controller.admit(grant('overflow'), t0).reason, 'replay_capacity');
  assert.equal(controller.admit(grant(0), t0).status, 'duplicate');
  const later = fixture.authorization.deadline_ms + 1;
  const renewed = grant(0, { deadline_ms: later + 3000 });
  assert.equal(controller.admit(renewed, later).reason, 'execution_id_reused');
  assert.equal(controller.admit({ ...renewed, execution_id: 'alias' }, later).reason, 'request_id_reused');
  assert.equal(controller.snapshot().active, null);
  assert.equal(controller.snapshot().replay_size, capacity);
  const freshBinding = { ...fixture.binding, execution_epoch: fixture.binding.execution_epoch + 1 };
  controller.invalidate('privacy');
  assert.equal(controller.bind(fixture.binding).reason, 'stale_binding');
  assert.equal(controller.bind(freshBinding).status, 'bound');
  assert.equal(controller.snapshot().replay_size, 0);
  assert.equal(controller.admit(renewed, later).reason, 'stale_binding');
  assert.equal(controller.admit(grant('after-rotation', { ...freshBinding, deadline_ms: later + 3000 }), later).status, 'accepted');
});

test('observer loss and synchronous invalidation preserve ordered local transitions', () => {
  const lost = harness(() => { throw new Error('synthetic offline observer'); });
  lost.controller.admit(grant());
  for (let ms = 0; ms <= 1200; ms += 100) present(lost.controller, t0 + ms);
  assert.deepEqual(lost.receipts.map(r => r.status), ['started', 'completed']);
  assert.equal(lost.controller.admit(grant(), t0 + 1200).status, 'duplicate');

  const stopped = harness((receipt, c) => { if (receipt.status === 'started') c.invalidate('privacy'); });
  stopped.controller.admit(grant());
  present(stopped.controller, t0 + 100);
  assert.deepEqual(stopped.receipts.map(r => [r.status, r.receipt_seq]), [['started', 1], ['interrupted', 2]]);
  assert.equal(stopped.controller.snapshot().binding, null);
  assert.equal(stopped.controller.bind(fixture.binding).reason, 'stale_binding');

  const pending = harness();
  assert.equal(pending.controller.admit(grant(), t0, () => {
    pending.controller.invalidate('unmounted');
    return true;
  }).reason, 'stale_binding');
  assert.equal(pending.controller.advance(t0 + 10), null);
  assert.deepEqual(pending.receipts, []);
});

test('upper-body grants require the explicitly bound profile; changing it retires old grants', () => {
  const { controller, receipts } = harness();
  const nod = upperGrant(upper.plans.find(p => p.action === 'nod'));
  assert.equal(controller.admit(nod).reason, 'stale_binding');
  assert.equal(controller.admit({ ...nod, ...fixture.binding }).reason, 'unsupported_plan');
  assert.equal(controller.bind({ ...fixture.binding, rig_version: upper.binding.rig_version }).reason, 'stale_binding');
  assert.equal(controller.admit(grant()).status, 'accepted');
  present(controller, t0 + 50);
  assert.equal(controller.bind(upper.binding).status, 'bound');
  assert.equal(receipts.at(-1).rig_version, fixture.binding.rig_version);
  assert.equal(receipts.at(-1).status, 'interrupted');
  assert.equal(controller.admit(grant(), t0 + 50).reason, 'stale_binding');
  assert.equal(controller.admit(nod, t0 + 50).status, 'accepted');
  assert.equal(controller.admit({ ...nod, plan: { ...nod.plan, action: 'rest' } }, t0 + 50).reason, 'execution_id_reused');
  present(controller, t0 + 100);
  controller.invalidate('profile_changed');
  assert.equal(receipts.at(-1).rig_version, upper.binding.rig_version);
  assert.equal(receipts.at(-1).reason, 'profile_changed');
  assert.equal(controller.bind(upper.binding).reason, 'stale_binding');
  const nextDefault = { ...fixture.binding, execution_epoch: upper.binding.execution_epoch + 1 };
  assert.equal(controller.bind(nextDefault).status, 'bound');
  assert.equal(controller.admit(nod, t0 + 100).reason, 'stale_binding');
  assert.equal(controller.admit({ ...nod, ...nextDefault }, t0 + 100).reason, 'unsupported_plan');
});

test('the current named action or single arm owns exactly its declared parts', () => {
  const { controller } = harness();
  controller.bind(upper.binding);
  const partsByAction = {
    wave: ['right_arm'], rest: ['left_arm', 'right_arm', 'expression_head'],
    nod: ['expression_head'], listen: ['right_arm', 'expression_head'], think: ['left_arm', 'expression_head'],
    'synthetic-right-keyframes': ['right_arm'], 'synthetic-left-keyframes': ['left_arm'],
  };
  for (const plan of [...upper.plans, fixture.authorization.plan]) {
    assert.equal(controller.admit(upperGrant(plan), t0, () => true).status, 'accepted');
    const owners = controller.snapshot().owners;
    assert.equal(owners.root, 'explicit_user');
    for (const joint of ['left_arm', 'right_arm', 'expression_head']) {
      const expected = partsByAction[plan.action ?? plan.plan_id].includes(joint) ? 'explicit_user' : 'idle';
      assert.equal(owners[joint], expected, plan.plan_id + ' ' + joint);
      assert.ok(controller.owns(expected, joint));
    }
    assert.equal(controller.owns('explicit_user', 'hardware_head'), false);
    assert.equal(controller.cancel('explicit_cancel'), true);
  }
});

test('camera attention may interrupt an AI nod but can coexist with a single-arm plan', () => {
  const { controller, receipts } = harness();
  controller.bind(upper.binding);
  const ai = plan => upperGrant(plan, { source: 'ai' });
  controller.setSource('voice', true, ['left_arm']);
  const nod = ai(upper.plans.find(p => p.action === 'nod'));
  assert.equal(controller.admit(nod).status, 'accepted');
  present(controller, t0 + 100);
  controller.setSource('camera_attention', true);
  assert.equal(receipts.at(-1).reason, 'preempted_camera_attention');
  const listen = ai(upper.plans.find(p => p.action === 'listen'));
  assert.equal(controller.admit(listen, t0 + 100).reason, 'preempted_camera_attention');
  const right = ai(upper.plans.find(p => p.plan_id === 'synthetic-right-keyframes'));
  assert.equal(controller.admit(right, t0 + 100, () => true).status, 'accepted');
  assert.deepEqual(controller.snapshot().owners, {
    root: 'ai', left_arm: 'voice', right_arm: 'ai', expression_head: 'camera_attention',
  });
  controller.setSource('voice', false);
  assert.ok(controller.owns('idle', 'left_arm'));
  controller.setSource('privacy', true);
  assert.equal(receipts.at(-1).execution_id, right.execution_id);
  assert.equal(receipts.at(-1).reason, 'preempted_privacy');
  assert.deepEqual(Object.values(controller.snapshot().owners), Array(4).fill('privacy'));
});

test('keyframe preflight receives an immutable normalized plan and replay compares all targets', () => {
  const { controller } = harness();
  controller.bind(upper.binding);
  const original = upperGrant(upper.plans.find(p => p.plan_id === 'synthetic-right-keyframes'));
  const mutable = structuredClone(original);
  let calls = 0;
  let prepared;
  const check = plan => { calls++; prepared = plan; return true; };
  assert.equal(controller.admit(mutable, t0, check).status, 'accepted');
  const initial = prepared.keyframes[0].joints.shoulder_right.lift;
  mutable.plan.keyframes[0].joints.shoulder_right.lift++;
  assert.equal(prepared.keyframes[0].joints.shoulder_right.lift, initial);
  assert.ok(Object.isFrozen(prepared.keyframes[0].joints.shoulder_right));
  const equivalent = structuredClone(original);
  const first = equivalent.plan.keyframes[0];
  first.joints = Object.fromEntries(Object.entries(first.joints).reverse());
  first.joints.shoulder_right = Object.fromEntries(Object.entries(first.joints.shoulder_right).reverse());
  equivalent.plan.root_motion.target = null;
  assert.equal(controller.admit(equivalent, t0, check).status, 'duplicate');
  for (const change of [
    plan => { plan.keyframes[0].at_ms++; }, plan => { plan.keyframes[0].joints.shoulder_right.lift++; },
    plan => { delete plan.keyframes[0].joints.elbow_right; }, plan => { plan.duration_ms++; },
    plan => { plan.action = 'wave'; plan.keyframes = []; },
  ]) {
    const changed = structuredClone(original);
    change(changed.plan);
    assert.equal(controller.admit(changed, t0, check).reason, 'execution_id_reused');
  }
  assert.equal(calls, 1);
  controller.cancel();
  assert.equal(controller.admit(original, t0, check).status, 'duplicate');
  assert.equal(controller.admit({ ...original, execution_id: 'another-execution' }, t0, check).reason, 'request_id_reused');
  assert.equal(calls, 1);
});

test('a short single-arm action needs a live pose check and an interior presentation', () => {
  const { controller, receipts } = harness();
  controller.bind(upper.binding);
  const arm = {
    protocol_version: 1, action: null, duration_ms: 100, root_motion: { kind: 'stay' },
    keyframes: [{ at_ms: 50, joints: { wrist_right: { yaw: 2 } } }, { at_ms: 100, joints: { wrist_right: { yaw: 0 } } }],
  };
  const make = id => upperGrant({ ...arm, plan_id: id });
  assert.equal(controller.admit(make('unverified'), t0).reason, 'unreachable_pose');
  assert.equal(controller.admit(make('unreachable'), t0, () => false).reason, 'unreachable_pose');
  assert.deepEqual(receipts, []);
  assert.equal(controller.admit(make('not-drawn'), t0, () => true).status, 'accepted');
  controller.advance(t0 + 50);
  assert.equal(controller.advance(t0 + 100), null);
  assert.deepEqual(receipts.map(r => [r.status, r.reason, r.elapsed_ms]), [['interrupted', 'frame_gap', 0]]);
  assert.equal(controller.admit(make('drawn'), t0 + 100, () => true).status, 'accepted');
  present(controller, t0 + 150);
  const end = controller.advance(t0 + 200);
  assert.equal(end.finishing, true);
  assert.equal(receipts.at(-1).status, 'started');
  assert.equal(controller.presented(t0 + 200), true);
  assert.deepEqual(receipts.slice(1).map(r => [r.status, r.elapsed_ms]), [['started', 50], ['completed', 100]]);
  // The rig may also detect an entirely missed short excursion after an
  // interior frame was presented. Preserve its diagnosis and last drawn pose.
  assert.equal(controller.admit(make('excursion-missed'), t0 + 200, () => true).status, 'accepted');
  present(controller, t0 + 250);
  assert.ok(controller.advance(t0 + 300).finishing);
  controller.cancel('frame_gap');
  assert.deepEqual([receipts.at(-1).status, receipts.at(-1).reason, receipts.at(-1).elapsed_ms],
    ['interrupted', 'frame_gap', 50]);
  assert.equal(controller.presented(t0 + 300), false);
});
