import assert from 'node:assert/strict';
import { test } from 'node:test';
import examples from './fixtures/b-renderer-upper-body-v2.json' with { type: 'json' };
import wave from './fixtures/b-renderer-wave-v1.json' with { type: 'json' };
import {
  motionCapabilities, ownedMotionJoints, validateMotionPlan, XIAOYU_UPPER_BODY_V2, XIAOYU_WAVE_V1,
} from '../companion-motion-plan.js';

const validate = (plan, profile = XIAOYU_UPPER_BODY_V2) => validateMotionPlan(plan, plan.plan_id, profile);
const keyframes = (frames, duration = 1500) => ({
  protocol_version: 1, plan_id: 'synthetic-arm', action: null, duration_ms: duration,
  root_motion: { kind: 'stay' }, keyframes: frames,
});
const frame = (at_ms, joints) => ({ at_ms, joints });

test('each profile advertises only its named actions and mapped joint ranges', () => {
  assert.deepEqual(motionCapabilities(XIAOYU_WAVE_V1), {
    rig_version: XIAOYU_WAVE_V1, named_actions: ['wave'], keyframe_axes: {},
  });
  const upper = motionCapabilities(XIAOYU_UPPER_BODY_V2);
  assert.deepEqual(upper.named_actions, ['rest', 'wave', 'nod', 'listen', 'think']);
  assert.equal(Object.keys(upper.keyframe_axes).length, 6);
  for (const side of ['left', 'right']) {
    assert.deepEqual(upper.keyframe_axes['shoulder_' + side], { lift: [-20, 110], swing: [-60, 60], twist: [-45, 45] });
    assert.deepEqual(upper.keyframe_axes['elbow_' + side], { bend: [0, 125] });
    assert.deepEqual(upper.keyframe_axes['wrist_' + side], { pitch: [-50, 50], yaw: [-35, 35] });
  }
  assert.throws(() => { upper.keyframe_axes.wrist_left.yaw[1] = 100; }, TypeError);
  assert.throws(() => upper.named_actions.push('walk_to'), TypeError);
  for (const unknown of ['lite_motion_v1', 'xiaolan', 'toString', null]) assert.equal(motionCapabilities(unknown), null);
});

test('shared fixture plans retain their exact affected parts; the default profile stays wave-only', () => {
  const expected = {
    rest: ['root', 'left_arm', 'right_arm', 'expression_head'], wave: ['root', 'right_arm'],
    nod: ['root', 'expression_head'], listen: ['root', 'right_arm', 'expression_head'],
    think: ['root', 'left_arm', 'expression_head'],
    'synthetic-right-keyframes': ['root', 'right_arm'], 'synthetic-left-keyframes': ['root', 'left_arm'],
  };
  for (const plan of [...examples.plans, wave.authorization.plan]) {
    const canonical = validate(plan);
    assert.deepEqual(canonical, plan);
    assert.deepEqual(ownedMotionJoints(canonical), expected[plan.action ?? plan.plan_id]);
    assert.ok(Object.isFrozen(ownedMotionJoints(canonical)));
    assert.equal(Boolean(validate(plan, XIAOYU_WAVE_V1)), plan.action === 'wave');
  }
  assert.equal(validateMotionPlan(wave.authorization.plan, 'another-request', XIAOYU_UPPER_BODY_V2), null);
});

test('canonical sparse plans compare equally across JSON field order and are deeply immutable', () => {
  const raw = structuredClone(examples.plans.find(p => p.plan_id === 'synthetic-right-keyframes'));
  const reordered = structuredClone(raw);
  reordered.root_motion.target = null;
  for (const f of reordered.keyframes) {
    const joints = Object.entries(f.joints).reverse();
    f.joints = Object.fromEntries(joints.map(([joint, axes]) => [joint, Object.fromEntries(Object.entries(axes).reverse())]));
  }
  const canonical = validate(raw);
  assert.equal(JSON.stringify(validate(reordered)), JSON.stringify(canonical));
  assert.ok(Object.isFrozen(canonical) && Object.isFrozen(canonical.root_motion) && Object.isFrozen(canonical.keyframes));
  for (const next of canonical.keyframes) {
    assert.ok(Object.isFrozen(next) && Object.isFrozen(next.joints));
    assert.ok(Object.values(next.joints).every(Object.isFrozen));
  }
  raw.keyframes[0].joints.shoulder_right.lift = 99;
  assert.equal(canonical.keyframes[0].joints.shoulder_right.lift, 25);
  assert.throws(() => { canonical.keyframes[0].joints.shoulder_right.lift = 30; }, TypeError);
});

test('rejects unknown plan structure, navigation and ambiguous named/keyframe forms', () => {
  const plain = wave.authorization.plan;
  for (const plan of [
    { ...plain, extra: 'n/a' }, { ...plain, protocol_version: '1' }, { ...plain, plan_id: 'invalid request ID' },
    { ...plain, action: 'toString' }, { ...plain, root_motion: { kind: 'walk_to' } },
    { ...plain, root_motion: { kind: 'stay', target: [0, 0] } }, { ...plain, root_motion: { kind: 'stay', target: undefined } },
    { ...plain, action: null }, { ...plain, keyframes: [frame(0, { elbow_left: { bend: 0 } })] },
    { ...plain, duration_ms: 99 }, { ...plain, duration_ms: 10001 },
    { ...plain, keyframes: Object.assign([], { other: 1 }) }, { ...plain, keyframes: null },
  ]) assert.equal(validate(plan), null);
  const omitted = { ...plain };
  delete omitted.action;
  assert.equal(validate(omitted), null);
  assert.ok(validate({ ...plain, duration_ms: 10000 }));
});

test('only the extended profile accepts named actions from 100 through 1199 ms', () => {
  for (const action of motionCapabilities(XIAOYU_UPPER_BODY_V2).named_actions) {
    for (const duration_ms of [99, 100, 1199, 1200, 10000, 10001]) {
      const plan = { ...wave.authorization.plan, action, duration_ms };
      assert.equal(Boolean(validate(plan)), duration_ms >= 100 && duration_ms <= 10000);
      assert.equal(Boolean(validate(plan, XIAOYU_WAVE_V1)),
        action === 'wave' && duration_ms >= 1200 && duration_ms <= 10000);
    }
  }
});

test('enforces one side, exact virtual axis names and finite closed angle ranges', () => {
  const axes = motionCapabilities(XIAOYU_UPPER_BODY_V2).keyframe_axes;
  for (const [joint, ranges] of Object.entries(axes)) {
    for (const [axis, [min, max]] of Object.entries(ranges)) {
      for (const value of [min, max]) assert.ok(validate(keyframes([frame(0, { [joint]: { [axis]: value } })])));
      for (const value of [min - 0.001, max + 0.001, NaN, Infinity, '0', null]) {
        assert.equal(validate(keyframes([frame(0, { [joint]: { [axis]: value } })])), null);
      }
    }
  }
  for (const joints of [
    {}, [], { shoulder_left: {} }, { shoulder_left: [] }, { elbow_left: { pitch: 0 } },
    { wrist_right: { twist: 0 } }, { hardware_head: { yaw: 0 } }, { hand_left: { curl: 0 } },
    { neck: { pitch: 0 } }, { constructor: { bend: 0 } },
    { shoulder_right: JSON.parse('{"__proto__":0}') }, JSON.parse('{"__proto__":{"lift":0}}'),
    { shoulder_left: { lift: 0 }, elbow_right: { bend: 0 } },
  ]) assert.equal(validate(keyframes([frame(0, joints)])), null);
  assert.equal(validate(keyframes([frame(0, { wrist_left: { yaw: 0 } }), frame(100, { wrist_right: { yaw: 0 } })])), null);
});

test('enforces integer frame times, frame and scalar bounds independently', () => {
  const target = { wrist_left: { pitch: 0 } };
  assert.ok(validate(keyframes([frame(0, target), frame(100, target)], 100)));
  assert.ok(validate(keyframes([frame(10000, target)], 10000)));
  for (const duration of [99, 100.5, 10001, NaN]) assert.equal(validate(keyframes([frame(0, target)], duration)), null);
  for (const times of [[], [-1], [0.2], [Infinity], ['100'], [10, 10], [11, 10], [1501]]) {
    assert.equal(validate(keyframes(times.map(at => frame(at, target)))), null);
  }
  assert.equal(validate(keyframes([{ ...frame(0, target), duration_ms: 1 }])), null);
  assert.equal(validate(keyframes(new Array(3))), null);
  const sixteen = Array.from({ length: 16 }, (_, i) => frame(i, target));
  assert.ok(validate(keyframes(sixteen)));
  assert.equal(validate(keyframes([...sixteen, frame(16, target)])), null);
  const allAxes = { shoulder_left: { lift: 0, swing: 0, twist: 0 }, elbow_left: { bend: 0 }, wrist_left: { pitch: 0, yaw: 0 } };
  const fortyEight = Array.from({ length: 8 }, (_, i) => frame(i, allAxes));
  assert.ok(validate(keyframes(fortyEight)));
  assert.equal(validate(keyframes([...fortyEight, frame(8, target)])), null);
});

test('speed checks use the previous declaration of each sparse axis at 120 degrees per second', () => {
  const frames = [
    frame(100, { shoulder_right: { lift: 0 } }),
    frame(599, { shoulder_right: { swing: -60 }, wrist_right: { pitch: 50 } }),
    frame(600, { shoulder_right: { lift: 60 } }),
  ];
  assert.ok(validate(keyframes(frames)));
  frames[2].joints.shoulder_right.lift += 0.000001;
  assert.equal(validate(keyframes(frames)), null);
  // The actual live starting value is required for checking a first target,
  // even if it appears much later than the first frame on a different axis.
  assert.ok(validate(keyframes([frame(0, { elbow_left: { bend: 125 } })])));
});
