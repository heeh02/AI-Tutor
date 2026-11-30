import assert from 'node:assert/strict';
import test from 'node:test';

import { RoomTask } from './task.mjs';
import { KinematicWorld } from './world.mjs';

const goal = { taskId: 'show-shape', generation: 7, targetId: 'triangle' };
const shape = { id: 'triangle', kind: 'target', x: 0.85, z: 0.32, halfX: 0.06, halfZ: 0.06 };
function worldAt(robot, target = shape) {
  return new KinematicWorld({ robot, entities: [target] });
}

// Reachable, close and already aligned with the center of the triangle.
function nearby() {
  return worldAt({ x: 0, z: 0.32, yaw: Math.PI / 2 }, { ...shape, x: 0.24 });
}

function advance(task) {
  let state = task.snapshot();
  for (let i = 0; state.status === 'running' && i < 320; i++) state = task.step();
  assert.notEqual(state.status, 'running', 'task should reach a decision in its tick budget');
  return state;
}

function presented(request) {
  return { ...request, source: 'scripted_adapter', outcome: 'presented' };
}

test('already at the observed geometric goal completes even on the last tick with no skill budget', () => {
  const world = nearby();
  const task = new RoomTask(world, goal, { maxTicks: 1, maxSteps: 0 });
  const before = world.snapshot();
  const state = task.step();
  assert.equal(state.status, 'completed');
  assert.equal(state.steps, 0);
  assert.equal(state.ticks, 1);
  assert.equal(state.evidence.observation.source, 'kinematic_world');
  assert.equal(state.evidence.observation.tick, before.tick);
  assert.equal(state.evidence.gesture, null);
  assert.deepEqual(world.snapshot(), before);
  assert.deepEqual(task.step(), state);
  assert.deepEqual(task.stop(), state);
});

test('a moved entity causes a fresh approach and only its current pose enters the completion evidence', () => {
  const world = worldAt({ x: -0.85, z: 0.2, yaw: Math.PI });
  const limits = { maxReplans: 1, movePerTick: 0.07 };
  const task = new RoomTask(world, goal, limits);
  task.step();
  for (let i = 0; i < 3; i++) task.step();
  assert.ok(world.snapshot().tick > 0, 'the first approach actually moved');
  assert.ok(world.moveEntity(goal.targetId, { x: 0.82, z: 1.18 }));
  let previous = world.snapshot().robot;
  let state = task.snapshot();
  while (state.status === 'running') {
    state = task.step();
    const { robot } = world.snapshot();
    assert.ok(Math.hypot(robot.x - previous.x, robot.z - previous.z) <= limits.movePerTick + 1e-12);
    previous = robot;
  }
  assert.equal(state.status, 'completed');
  assert.equal(state.replans, 1);
  assert.equal(state.evidence.observation.revision, world.snapshot().revision);
  assert.deepEqual(state.evidence.observation.target, { id: goal.targetId, x: 0.82, z: 1.18 });
  assert.ok(world.nearAndFacing(goal.targetId));
});

test('wave requires matching positive adapter evidence and still times out while waiting', () => {
  const task = new RoomTask(nearby(), { ...goal, gesture: 'wave' }, { maxTicks: 3 });
  const pending = task.step().pendingGesture;
  assert.ok(pending);
  const valid = presented(pending);
  for (const wrong of [
    { source: 'language_model' }, { source: 'renderer' }, { outcome: 'timed_out' },
    { taskId: 'different' }, { generation: 8 }, { stepId: 'earlier' }, { targetId: 'square' },
    { revision: pending.revision + 1 }, { poseTick: pending.poseTick + 1 }, { gesture: 'nod' },
  ]) assert.equal(task.acceptGestureEvidence({ ...valid, ...wrong }), false);
  assert.deepEqual(task.step().pendingGesture, pending);
  const terminal = task.step();
  assert.equal(terminal.status, 'budget_exhausted');
  assert.equal(terminal.reason, 'max_ticks');
  assert.equal(terminal.pendingGesture, null);
  assert.equal(terminal.evidence, null);
  assert.equal(task.acceptGestureEvidence(valid), false);
});

test('only a matched presentation completes a wave, and interruption remains a terminal result', () => {
  const world = nearby();
  const first = new RoomTask(world, { ...goal, gesture: 'wave' });
  const pending = first.step().pendingGesture;
  const second = new RoomTask(world, { ...goal, gesture: 'wave' });
  const another = second.step().pendingGesture;
  assert.notEqual(another.stepId, pending.stepId);
  assert.equal(second.acceptGestureEvidence(presented(pending)), false);

  const receipt = presented(another);
  assert.equal(second.acceptGestureEvidence(receipt), true);
  const done = second.snapshot();
  assert.equal(done.status, 'completed');
  assert.equal(done.evidence.observation.source, 'kinematic_world');
  assert.deepEqual(done.evidence.gesture, receipt);
  assert.equal(second.acceptGestureEvidence(receipt), false);
  assert.deepEqual(second.step(), done);

  assert.equal(first.acceptGestureEvidence({ ...presented(pending), outcome: 'interrupted' }), true);
  assert.equal(first.snapshot().status, 'interrupted');
  assert.equal(first.acceptGestureEvidence(presented(pending)), false);
});

test('losing the achieved pose without a room edit invalidates a pending wave', () => {
  const world = nearby();
  const task = new RoomTask(world, { ...goal, gesture: 'wave' });
  const pending = task.step().pendingGesture;
  const before = world.snapshot();
  const moved = world.stepToward({ x: -0.4, z: 0.32 }, { maxDistance: 0.4, expectedRevision: before.revision });
  assert.equal(moved.status, 'reached');
  assert.equal(world.snapshot().revision, before.revision);
  assert.equal(world.nearAndFacing(goal.targetId), false);
  assert.equal(task.acceptGestureEvidence(presented(pending)), false);
  const retry = advance(task);
  assert.equal(retry.status, 'waiting_for_gesture');
  assert.notEqual(retry.pendingGesture.stepId, pending.stepId);
  assert.equal(task.acceptGestureEvidence(presented(pending)), false);
  assert.equal(task.acceptGestureEvidence(presented(retry.pendingGesture)), true);
});

test('stop during approach is immediate and does not launch later phases or change the world', () => {
  const world = worldAt({ x: -0.85, z: 0.2 });
  const task = new RoomTask(world, { ...goal, gesture: 'wave' });
  task.step();
  task.step();
  const before = world.snapshot();
  const stopped = task.stop();
  assert.equal(stopped.status, 'stopped');
  assert.equal(stopped.pendingGesture, null);
  for (let i = 0; i < 5; i++) assert.deepEqual(task.step(), stopped);
  assert.deepEqual(world.snapshot(), before);
});

test('an absent target, zero ticks, insufficient skill budget and excess replans have distinct results', () => {
  const world = nearby();
  const missing = new RoomTask(world, { ...goal, targetId: 'missing' });
  assert.equal(missing.step().status, 'target_missing');
  const zero = new RoomTask(world, goal, { maxTicks: 0 });
  assert.equal(zero.step().ticks, 0);
  assert.equal(zero.snapshot().reason, 'max_ticks');
  const wave = new RoomTask(world, { ...goal, gesture: 'wave' }, { maxSteps: 0 });
  assert.equal(wave.step().reason, 'max_steps');
  assert.equal(wave.snapshot().pendingGesture, null);
  const retry = new RoomTask(world, { ...goal, gesture: 'wave' }, { maxReplans: 0 });
  const pending = retry.step().pendingGesture;
  world.moveEntity(goal.targetId, { x: 0.25, z: 0.32 });
  assert.equal(retry.acceptGestureEvidence(presented(pending)), false);
  assert.equal(retry.snapshot().reason, 'max_replans');
});

test('invalid task units are rejected before any world movement', () => {
  const world = nearby();
  const before = world.snapshot();
  for (const limits of [
    { maxTicks: -1 }, { maxSteps: 1.2 }, { maxReplans: Infinity },
    { movePerTick: NaN }, { turnPerTick: 0 }, { maxDistance: -0.1 }, { angleTolerance: 4 },
  ]) assert.throws(() => new RoomTask(world, goal, limits), RangeError);
  assert.throws(() => new RoomTask(world, { ...goal, taskId: '  ' }), TypeError);
  assert.throws(() => new RoomTask(world, { ...goal, gesture: 'fly' }), RangeError);
  assert.deepEqual(world.snapshot(), before);
});
