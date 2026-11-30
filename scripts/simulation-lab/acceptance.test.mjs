import assert from 'node:assert/strict';
import test from 'node:test';
import { RoomTask } from './task.mjs';
import { KinematicWorld } from './world.mjs';

const targetId = 'display';
const taskId = 'visit-display';

function runUntilDecision(task) {
  let state = task.snapshot();
  for (let i = 0; i < 256 && state.status === 'running'; i++) state = task.step();
  assert.notEqual(state.status, 'running', 'task did not reach a decision within 256 steps');
  return state;
}

function scriptedReceipt(request) {
  return { ...request, source: 'scripted_adapter', outcome: 'presented' };
}

function nearbyWorld(entities = []) {
  return new KinematicWorld({
    robot: { x: -0.16, z: 0.6, yaw: Math.PI / 2, radius: 0.06 },
    entities: [
      { id: targetId, kind: 'target', x: 0.1, z: 0.6, halfX: 0.035, halfZ: 0.05 },
      ...entities,
    ],
  });
}

function waveTask(world, generation, limits = {}) {
  return new RoomTask(world, { taskId, generation, targetId, gesture: 'wave' }, limits);
}

test('a gate moved into a live route invalidates that route and is crossed on its open side', () => {
  const world = new KinematicWorld({
    robot: { x: -0.9, z: 0.61, yaw: Math.PI / 2, radius: 0.08 },
    entities: [
      { id: targetId, kind: 'target', x: 0.98, z: 0.61, halfX: 0.06, halfZ: 0.06 },
      { id: 'gate', kind: 'obstacle', x: 0, z: 1.23, halfX: 0.012, halfZ: 0.24 },
    ],
  });
  const task = new RoomTask(world, { taskId, generation: 1, targetId }, {
    maxTicks: 220, maxSteps: 16, maxReplans: 3, movePerTick: 0.16,
  });
  const initial = world.snapshot();
  for (let i = 0; i < 10 && world.snapshot().robot.x === initial.robot.x; i++) task.step();
  const moving = world.snapshot();
  assert.ok(moving.robot.x > initial.robot.x && moving.robot.x < -0.2);
  assert.equal(moving.revision, initial.revision);
  assert.ok(moving.tick > initial.tick);

  assert.equal(world.moveEntity('gate', { x: 0, z: 0.61 }), true);
  const changed = world.snapshot();
  assert.equal(changed.revision, moving.revision + 1);
  assert.equal(changed.tick, moving.tick);
  const stale = world.stepToward({ x: 0.8, z: 0.61 }, {
    maxDistance: 2, expectedRevision: moving.revision,
  });
  assert.equal(stale.status, 'stale_revision');
  assert.deepEqual(world.snapshot(), changed);

  const gate = changed.entities.find(entity => entity.id === 'gate');
  let crossed = false;
  let previous = changed.robot;
  let state = task.snapshot();
  for (let i = 0; i < 220 && state.status === 'running'; i++) {
    state = task.step();
    const observed = world.snapshot();
    assert.equal(observed.revision, changed.revision);
    const current = observed.robot;
    // Examine the actual traced segment where the center crosses the gate's centerline.
    if (previous.x < gate.x && gate.x <= current.x) {
      const t = (gate.x - previous.x) / (current.x - previous.x);
      const crossingZ = previous.z + t * (current.z - previous.z);
      assert.ok(Math.abs(crossingZ - gate.z) >= gate.halfZ + current.radius - 1e-9,
        'robot crossed the solid gate');
      crossed = true;
    }
    previous = current;
  }
  assert.equal(state.status, 'completed');
  assert.ok(crossed);
  assert.ok(state.replans >= 1);
});

test('a room-spanning divider invalidates a pending gesture even if the target stays within range', () => {
  const world = nearbyWorld([
    { id: 'divider', kind: 'obstacle', x: -1, z: 0.625, halfX: 0.01, halfZ: 0.875 },
  ]);
  const task = waveTask(world, 1);
  const requested = runUntilDecision(task);
  assert.equal(requested.status, 'waiting_for_gesture');
  assert.equal(world.moveEntity('divider', { x: 0, z: 0.625 }), true);
  assert.equal(world.nearAndFacing(targetId), false);
  assert.equal(task.acceptGestureEvidence(scriptedReceipt(requested.pendingGesture)), false);
  task.step();
  const blocked = runUntilDecision(task);
  assert.equal(blocked.status, 'blocked');
  assert.equal(blocked.pendingGesture, null);
});

test('restoring the same target pose and reusing the task ID cannot revive old evidence', () => {
  const world = nearbyWorld();
  const first = waveTask(world, 1);
  const pending = runUntilDecision(first).pendingGesture;
  assert.ok(pending);
  assert.equal(world.moveEntity(targetId, { x: 0.32, z: 0.6 }), true);
  assert.equal(world.moveEntity(targetId, { x: 0.1, z: 0.6 }), true);
  assert.equal(first.acceptGestureEvidence(scriptedReceipt(pending)), false);
  first.step();
  const retry = runUntilDecision(first).pendingGesture;
  assert.ok(retry && retry.revision > pending.revision);
  assert.notEqual(retry.stepId, pending.stepId);
  const stopped = first.stop();
  assert.equal(stopped.status, 'stopped');
  assert.equal(first.acceptGestureEvidence(scriptedReceipt(retry)), false);
  assert.deepEqual(first.step(), stopped);

  const second = waveTask(world, 2);
  const current = runUntilDecision(second).pendingGesture;
  assert.ok(current);
  assert.equal(current.taskId, retry.taskId);
  assert.notEqual(current.generation, retry.generation);
  assert.equal(second.acceptGestureEvidence(scriptedReceipt(retry)), false);
  assert.equal(world.removeEntity(targetId), true);
  assert.equal(second.acceptGestureEvidence(scriptedReceipt(current)), false);
  second.step();
  assert.equal(runUntilDecision(second).status, 'target_missing');
});

test('a wave request expires when the robot leaves and returns between task updates', () => {
  const world = nearbyWorld();
  const task = waveTask(world, 1);
  function leaveAndReturn() {
    const before = world.snapshot();
    const motion = { maxDistance: 1, expectedRevision: before.revision };
    assert.equal(world.stepToward({ x: -0.9, z: before.robot.z }, motion).status, 'reached');
    assert.equal(world.nearAndFacing(targetId), false);
    assert.equal(world.stepToward(before.robot, motion).status, 'reached');
    const after = world.snapshot();
    assert.deepEqual(after.robot, before.robot);
    assert.equal(after.revision, before.revision);
    assert.equal(after.tick, before.tick + 2);
    assert.equal(world.nearAndFacing(targetId), true);
  }

  const first = runUntilDecision(task).pendingGesture;
  assert.ok(first);
  leaveAndReturn();
  // The callback can arrive before the next scheduled task update.
  assert.equal(task.acceptGestureEvidence(scriptedReceipt(first)), false);
  const second = runUntilDecision(task).pendingGesture;
  assert.ok(second);
  assert.notEqual(second.stepId, first.stepId);

  leaveAndReturn();
  // With the opposite event order, polling alone must expire the old request.
  task.step();
  const third = runUntilDecision(task).pendingGesture;
  assert.ok(third);
  assert.notEqual(third.stepId, second.stepId);
  assert.equal(task.acceptGestureEvidence(scriptedReceipt(second)), false);
  assert.equal(task.acceptGestureEvidence(scriptedReceipt(third)), true);
  const completed = task.snapshot();
  assert.equal(completed.status, 'completed');
  assert.equal(completed.evidence.observation.tick, world.snapshot().tick);
});
