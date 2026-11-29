import assert from 'node:assert/strict';
import { test } from 'node:test';
import fixture from './fixtures/b-renderer-upper-body-v2.json' with { type: 'json' };
import { MotionPoseGuard, normalizePoseBinding, normalizePoseReservation, POSE_GUARD_VERSION } from '../companion-pose-guard.js';

const clone = value => structuredClone(value);
const binding = fixture.binding;
const version = { guard_version: POSE_GUARD_VERSION };
const planFor = (side, id) => ({
  ...clone(fixture.plans.find(plan => plan.plan_id === 'synthetic-' + side + '-keyframes')), plan_id: id,
});

function sample(side, ownership_epoch = 7) {
  return { ownership_epoch, joints: {
    ['shoulder_' + side]: { owner: 'motion', axes: { lift: 3.25, swing: 0, twist: -1 } },
    ['elbow_' + side]: { owner: 'motion', axes: { bend: 4 } },
    ['wrist_' + side]: { owner: 'motion', axes: { pitch: 2, yaw: -3 } },
  } };
}

// Independent examples of A's sparse pose_binding. Its keys are the union of
// all targeted axes, including the wrist first mentioned in the second frame.
function wire(side, seq = 11, epoch = 7) {
  const start_angles = side === 'left'
    ? { elbow_left: { bend: 4 }, shoulder_left: { lift: 3.25, twist: -1 } }
    : { elbow_right: { bend: 4 }, shoulder_right: { lift: 3.25, swing: 0 }, wrist_right: { pitch: 2, yaw: -3 } };
  return { source: 'browser_renderer_report', side, observation_seq: seq, ownership_epoch: epoch,
    sample_age_ms: 10, required_joints: Object.keys(start_angles), start_angles, first_frame_ms: 500,
    start_window_remaining_ms: 240 };
}

function harness(side = 'left', onRelease) {
  const request_id = 'checked-' + side;
  const plan = planFor(side, request_id);
  const request = { ...version, binding: clone(binding), request_id, plan };
  const released = [];
  let now = 1000;
  const guard = new MotionPoseGuard({ clock: () => now,
    onRelease: (...args) => { released.push(args); onRelease?.(...args); } });
  assert.equal(guard.bind(binding), true);
  const pose = sample(side), grant = { ...clone(binding), bridge_version: 'b_renderer_v1', status: 'authorized',
    source: 'explicit_user', request_id, execution_id: 'exec-' + side, deadline_ms: 4500, plan: clone(plan) };
  const reserve = () => guard.reserve(request, () => pose);
  const seal = reservation => ({ ...version, binding: clone(binding), request_id, reservation_id: reservation.reservation_id,
    execution_id: grant.execution_id, start_deadline_ms: 1240, pose_binding: wire(side) });
  const release = (reservation, reason = 'explicit_cancel') => ({ ...version, binding: clone(binding), request_id,
    reservation_id: reservation.reservation_id, reason });
  return { guard, request, grant, pose, plan, seal, reserve, release, released, clock: value => { now = value; } };
}

test('both single-arm reservations seal exact sparse angles and transfer once through positive presentation', () => {
  for (const side of ['left', 'right']) {
    const h = harness(side);
    const { reservation } = h.reserve();
    assert.ok(reservation);
    assert.deepEqual(reservation.joint_pose, h.pose);
    assert.deepEqual([reservation.captured_at_ms, reservation.expires_at_ms], [1000, 1250]);
    assert.equal(h.guard.current().status, 'reserved');
    const seal = h.seal(reservation);
    h.clock(1015);
    assert.ok(h.guard.confirm(seal).ok);
    assert.equal(h.guard.current().status, 'sealed');
    assert.equal(h.guard.current().deadline_ms, 1240);
    let reads = 0;
    const read = (plan, token) => {
      reads++;
      assert.deepEqual(plan, h.plan);
      assert.equal(token, reservation.reservation_id);
      return h.pose;
    };
    assert.equal(h.guard.begin(h.grant, read).status, 'guarded');
    assert.equal(h.guard.started('unrelated-execution').ok, false);
    assert.equal(h.guard.begin(clone(h.grant), read).status, 'duplicate');
    assert.equal(h.guard.current().status, 'starting');
    h.clock(1239.99);
    assert.equal(h.guard.started(h.grant.execution_id).status, 'started');
    assert.equal(h.guard.current(), null);
    h.clock(1400);
    assert.equal(h.guard.expire(), false);
    assert.equal(h.guard.started(h.grant.execution_id).status, 'duplicate');
    assert.equal(h.guard.begin(h.grant, read).status, 'duplicate');
    assert.equal(reads, 1);
    assert.deepEqual(h.released.map(([info, reason, started]) => [info.status, reason, started]), [['starting', 'started', true]]);
  }
});

test('reservation is an independent, deeply immutable copy and retries preserve original identity and window', () => {
  const h = harness(), originalPlan = clone(h.plan);
  const reservation = h.reserve().reservation;
  h.clock(1080);
  const retry = { ...h.request, plan: clone(h.plan) };
  retry.plan.root_motion.target = null;
  assert.equal(h.guard.reserve(retry, () => assert.fail('recaptured')).reservation, reservation);
  h.pose.joints.shoulder_left.axes.lift = 111;
  h.request.binding.identity.generation++;
  h.plan.keyframes[0].at_ms += 2;
  assert.equal(reservation.joint_pose.joints.shoulder_left.axes.lift, 3.25);
  assert.deepEqual(h.guard.current().plan, originalPlan);
  for (const nested of [reservation, reservation.binding, reservation.binding.identity, reservation.joint_pose,
    reservation.joint_pose.joints, reservation.joint_pose.joints.shoulder_left, reservation.joint_pose.joints.shoulder_left.axes]) {
    assert.ok(Object.isFrozen(nested));
  }
  assert.throws(() => { reservation.joint_pose.joints.wrist_left.axes.yaw = 12; }, TypeError);
  const normalized = normalizePoseReservation(clone(reservation), originalPlan);
  const bindingCopy = normalizePoseBinding(normalized, originalPlan, wire('left'), 11);
  assert.deepEqual(bindingCopy, wire('left'));
  assert.ok(Object.isFrozen(bindingCopy.required_joints) && Object.isFrozen(bindingCopy.start_angles.shoulder_left));
});

test('the captured table must be actual, complete, in range and first-segment reachable on the one target side', () => {
  const h = harness(), good = h.reserve().reservation;
  for (const change of [
    x => { x.extra = true; }, x => { x.guard_version = 'future'; }, x => { x.binding.extra = true; },
    x => { x.binding.rig_version = 'xiaoyu_wave_v1'; }, x => { x.request_id += '-other'; },
    x => { x.reservation_id = 'bad id'; }, x => { x.captured_at_ms = -1; }, x => { x.expires_at_ms = Infinity; },
    x => { x.expires_at_ms = 1250.01; }, x => { x.expires_at_ms = 1000; },
    x => { x.joint_pose.joints = sample('right').joints; }, x => { delete x.joint_pose.joints.wrist_left; },
    x => { x.joint_pose.joints.elbow_left.owner = 'speech'; }, x => { x.joint_pose.joints.elbow_left.axes.bend = NaN; },
    x => { x.joint_pose.joints.elbow_left.axes.bend = -0.001; }, x => { x.joint_pose.joints.shoulder_left.axes.lift = 111; },
    x => { x.joint_pose.joints.shoulder_left.axes.lift = 110; }, // Cannot reach 25 in 500 ms.
    x => { x.joint_pose.joints.wrist_left.axes.elbow_roll = 0; }, x => { delete x.joint_pose.joints.wrist_left.axes.yaw; },
    x => { x.joint_pose.joints.hardware_head = {}; }, x => { x.joint_pose.ownership_epoch = 0; },
    x => { x.joint_pose.ownership_epoch = Number.MAX_SAFE_INTEGER + 1; },
  ]) {
    const bad = clone(good); change(bad);
    assert.equal(normalizePoseReservation(bad, h.plan), null, change.toString());
  }
  const firstAtZero = clone(h.plan);
  firstAtZero.keyframes[0] = { at_ms: 0, joints: { shoulder_left: { lift: 3.25 } } };
  assert.ok(normalizePoseReservation(good, firstAtZero));
  firstAtZero.keyframes[0].joints.shoulder_left.lift += 0.000001;
  assert.equal(normalizePoseReservation(good, firstAtZero), null);
});

test('the producer echo requires exact observation provenance, ownership, original start angles and budget', () => {
  const h = harness(), reservation = h.reserve().reservation;
  assert.equal(normalizePoseBinding(reservation, h.plan, wire('left'), 12), null);
  for (const change of [
    x => { delete x.source; }, x => { x.extra = true; }, x => { x.source = 'server_authorization'; },
    x => { x.side = 'right'; }, x => { x.ownership_epoch++; }, x => { x.observation_seq = 0; },
    x => { x.first_frame_ms++; }, x => { x.required_joints.reverse(); },
    x => { x.required_joints.push('wrist_left'); }, x => { delete x.required_joints[0]; },
    x => { x.start_angles.wrist_left = { pitch: 2 }; }, x => { delete x.start_angles.shoulder_left.twist; },
    x => { x.start_angles.shoulder_left.swing = 0; }, x => { x.start_angles.shoulder_left.lift = 3.250000000001; },
    x => { x.sample_age_ms = -1; }, x => { x.sample_age_ms = 251; }, x => { x.sample_age_ms = 10.1; },
    x => { x.start_window_remaining_ms = 241; }, x => { x.start_window_remaining_ms = -1; },
    x => { x.start_window_remaining_ms = NaN; },
  ]) {
    const bad = wire('left'); change(bad);
    assert.equal(normalizePoseBinding(reservation, h.plan, bad, 11), null, change.toString());
    assert.equal(h.guard.confirm({ ...h.seal(reservation), pose_binding: bad }).ok, false);
    assert.equal(h.guard.begin(h.grant, () => h.pose).ok, false);
  }
  assert.ok(h.guard.confirm(h.seal(reservation)).ok);
});

test('confirm replay pins one sequence and execution, only tightens the original start deadline', () => {
  const h = harness(), reservation = h.reserve().reservation;
  const seal = h.seal(reservation);
  h.clock(1020);
  assert.ok(h.guard.confirm({ ...seal, start_deadline_ms: 8000 }).ok);
  assert.equal(h.guard.current().deadline_ms, 1250);
  h.clock(1050);
  const smaller = { ...seal, start_deadline_ms: 1140, pose_binding: { ...seal.pose_binding, start_window_remaining_ms: 100 } };
  assert.ok(h.guard.confirm(smaller).ok);
  assert.ok(h.guard.confirm({ ...smaller, start_deadline_ms: 1200 }).ok);
  assert.equal(h.guard.current().deadline_ms, 1140);
  for (const patch of [
    { execution_id: 'other-exec' }, { reservation_id: 'foreign-token' }, { request_id: 'other' },
    { start_deadline_ms: NaN }, { extra: 'unused' }, { binding: { ...binding, execution_epoch: binding.execution_epoch + 1 } },
    { pose_binding: { ...smaller.pose_binding, observation_seq: 12 } },
    { pose_binding: { ...smaller.pose_binding, sample_age_ms: 11 } },
    { pose_binding: { ...smaller.pose_binding, start_window_remaining_ms: 101 } },
  ]) assert.equal(h.guard.confirm({ ...smaller, ...patch }).ok, false);
  assert.equal(h.guard.current().deadline_ms, 1140);
  h.clock(1140);
  assert.equal(h.guard.confirm(smaller).ok, false);
  assert.equal(h.reserve().ok, false);
  assert.equal(h.guard.begin(h.grant, () => h.pose).ok, false);
  assert.equal(h.released.length, 1);
  assert.deepEqual(h.released[0].slice(1), ['pose_start_expired', false]);
});

test('expiry closes pending, sealed and admitted starts; a late real draw can never establish started', () => {
  for (const phase of ['reserved', 'sealed', 'starting']) {
    const h = harness(), reservation = h.reserve().reservation;
    if (phase !== 'reserved') assert.ok(h.guard.confirm(h.seal(reservation)).ok);
    if (phase === 'starting') assert.ok(h.guard.begin(h.grant, () => h.pose).ok);
    h.clock(1300);
    if (phase === 'starting') assert.deepEqual(h.guard.started(h.grant.execution_id),
      { ok: false, status: 'rejected', reason: 'pose_start_expired' });
    else assert.ok(h.guard.expire());
    assert.equal(h.guard.current(), null);
    assert.equal(h.reserve().ok, false);
    assert.equal(h.guard.begin(h.grant, () => h.pose).ok, false);
    assert.deepEqual(h.released.map(([info, reason, ok]) => [info.status, reason, ok]), [[phase, 'pose_start_expired', false]]);
  }
});

test('unsealed, released and mutated authorizations cannot enter through the ordinary grant port', () => {
  const h = harness(), reservation = h.reserve().reservation, seal = h.seal(reservation);
  assert.equal(h.guard.begin(h.grant, () => h.pose).ok, false);
  const other = { ...h.grant, request_id: 'unrelated', execution_id: 'unrelated-exec' };
  other.plan = planFor('right', other.request_id);
  assert.equal(h.guard.begin(other, () => assert.fail('unguarded readback')).status, 'unguarded');
  assert.ok(h.guard.confirm(seal).ok);
  assert.equal(h.guard.begin({ ...other, execution_id: seal.execution_id }, () => h.pose).ok, false);
  for (const mutate of [
    g => { g.execution_id += '-other'; }, g => { g.plan.keyframes[1].at_ms++; }, g => { g.plan.keyframes[0].joints.elbow_left.bend++; },
    g => { g.plan = { ...g.plan, action: 'rest', keyframes: [] }; }, g => { g.plan.duration_ms++; }, g => { g.source = 'ai'; },
    g => { g.status = 'planned_only'; }, g => { g.identity.namespace = 'real'; }, g => { g.renderer_instance_id += '-new'; },
    g => { g.extra = 'unknown'; },
  ]) {
    const bad = clone(h.grant); mutate(bad);
    assert.equal(h.guard.begin(bad, () => assert.fail('read for wrong grant')).ok, false, mutate.toString());
  }
  const release = h.release(reservation);
  for (const patch of [{ reservation_id: 'wrong' }, { request_id: 'wrong' }, { binding: { ...binding, execution_epoch: 0 } }]) {
    assert.equal(h.guard.release({ ...release, ...patch }).ok, false);
  }
  assert.ok(h.guard.release(release).ok);
  assert.ok(h.guard.release(release).ok);
  assert.equal(h.guard.begin(h.grant, () => h.pose).ok, false);
  assert.equal(h.guard.begin({ ...h.grant, execution_id: 'replacement' }, () => h.pose).ok, false);
  assert.equal(h.guard.confirm(seal).ok, false);
  assert.equal(h.reserve().ok, false);
  assert.equal(h.released.length, 1);
});

test('admission requires actual ownership epoch, owner and complete held pose to stay unchanged', () => {
  for (const move of [
    p => { p.ownership_epoch++; }, p => { p.joints.elbow_left.owner = 'user'; }, p => { p.joints.shoulder_left.axes.lift += 0.001; },
    p => { p.joints.wrist_left.axes.pitch++; }, p => { delete p.joints.shoulder_left; },
  ]) {
    const h = harness(), reservation = h.reserve().reservation;
    assert.ok(h.guard.confirm(h.seal(reservation)).ok);
    const actual = clone(h.pose); move(actual);
    assert.equal(h.guard.begin(h.grant, () => actual).reason, 'pose_guard_invalidated');
    assert.equal(h.guard.begin(h.grant, () => h.pose).ok, false);
    assert.deepEqual(h.released[0].slice(1), ['pose_guard_invalidated', false]);
  }
});

test('a released execution or observation cannot be assigned to another reservation on this binding', () => {
  const h = harness(), first = h.reserve().reservation;
  assert.ok(h.guard.confirm(h.seal(first)).ok);
  assert.ok(h.guard.release(h.release(first)).ok);
  const request_id = 'next-left';
  const request = { ...h.request, request_id, plan: planFor('left', request_id) };
  assert.equal(h.guard.reserve({ ...request, request_id: 'stale-owner', plan: planFor('left', 'stale-owner') }, () => sample('left', 7)).ok, false);
  const second = h.guard.reserve(request, () => sample('left', 8)).reservation;
  const next = { ...h.seal(second), request_id, reservation_id: second.reservation_id, pose_binding: wire('left', 12, 8) };
  assert.equal(h.guard.confirm(next).ok, false); // Original execution ID.
  assert.equal(h.guard.confirm({ ...next, execution_id: 'next-exec', pose_binding: wire('left', 11, 8) }).ok, false);
  assert.ok(h.guard.confirm({ ...next, execution_id: 'next-exec' }).ok);
});

test('a caller-supplied release reason cannot masquerade as a successful positive frame', () => {
  const h = harness(), reservation = h.reserve().reservation;
  assert.ok(h.guard.confirm(h.seal(reservation)).ok);
  assert.ok(h.guard.begin(h.grant, () => h.pose).ok);
  assert.ok(h.guard.release(h.release(reservation, 'started')).ok);
  assert.deepEqual(h.released[0].slice(1), ['pose_guard_invalidated', false]);
  assert.equal(h.guard.started(h.grant.execution_id).ok, false);
});

test('identity and lifecycle retirement clear only the old binding and cannot restore its seals', () => {
  const h = harness(), reservation = h.reserve().reservation, oldSeal = h.seal(reservation);
  assert.equal(h.guard.bind(clone(binding)), true);
  assert.ok(h.guard.invalidate('voice'));
  assert.equal(h.guard.confirm(oldSeal).ok, false);
  assert.equal(h.guard.bind(binding), false);
  const next = { ...clone(binding), renderer_instance_id: 'remounted', execution_epoch: binding.execution_epoch + 1 };
  assert.ok(h.guard.bind(next));
  assert.equal(h.guard.begin(h.grant, () => h.pose).ok, false);
  const fresh = h.guard.reserve({ ...h.request, binding: next }, () => sample('left', 1)).reservation;
  assert.ok(fresh);
  assert.notEqual(fresh.reservation_id, reservation.reservation_id);
  assert.equal(h.guard.release(h.release(reservation)).ok, false);
  assert.equal(h.guard.current().reservation, fresh);
  assert.deepEqual(h.released[0].slice(1), ['voice', false]);
});

test('capture, readback and clock failures retire provisional custody even under synchronous re-entry', () => {
  for (const change of ['regression', 'NaN', 'expire', 'retire', 'throw']) {
    const h = harness();
    const result = h.guard.reserve(h.request, () => {
      if (change === 'regression') h.clock(990);
      if (change === 'NaN') h.clock(NaN);
      if (change === 'expire') h.clock(1251);
      if (change === 'retire') h.guard.invalidate('unmounted');
      if (change === 'throw') throw Error('cannot read nodes');
      return h.pose;
    });
    assert.equal(result.ok, false);
    assert.equal(h.guard.current(), null);
    assert.equal(h.released.length, 1);
    h.clock(1500);
    assert.equal(h.guard.begin(h.grant, () => h.pose).ok, false);
  }
  const h = harness(), reservation = h.reserve().reservation;
  assert.ok(h.guard.confirm(h.seal(reservation)).ok);
  assert.equal(h.guard.begin(h.grant, () => {
    assert.equal(h.guard.begin(h.grant, () => h.pose).ok, false);
    h.guard.interrupt('stop');
    return h.pose;
  }).ok, false);
  assert.equal(h.guard.started(h.grant.execution_id).ok, false);
});

test('invalid requests, contention and capacity cannot bypass pending or expired request tombstones', () => {
  const h = harness(), first = h.reserve().reservation;
  const nonkey = { ...clone(h.request), request_id: 'named' };
  nonkey.plan = { ...nonkey.plan, plan_id: 'named', action: 'rest', keyframes: [] };
  assert.equal(h.guard.reserve(nonkey, () => h.pose).ok, false);
  assert.equal(h.guard.begin({ ...h.grant, request_id: 'named', plan: nonkey.plan }, () => h.pose).ok, false);
  const malformed = { ...h.request, request_id: 'malformed', plan: planFor('left', 'malformed'), unknown: true };
  assert.equal(h.guard.reserve(malformed, () => h.pose).ok, false);
  assert.equal(h.guard.begin({ ...h.grant, request_id: malformed.request_id, plan: malformed.plan }, () => h.pose).ok, false);
  for (let i = 0; i < 127; i++) {
    const id = 'blocked-' + i;
    const request = { ...h.request, request_id: id, plan: planFor('left', id) };
    assert.equal(h.guard.reserve(request, () => assert.fail('another owner')).ok, false);
  }
  assert.equal(h.guard.current().reservation, first);
  h.clock(1300);
  assert.ok(h.guard.expire());
  const unseen = { ...h.grant, request_id: 'not-stored', plan: planFor('left', 'not-stored') };
  assert.equal(h.guard.begin(unseen, () => h.pose).ok, false);
  assert.equal(h.guard.begin(h.grant, () => h.pose).ok, false);
  assert.equal(h.released.length, 1);
});
