// Run from the repository root: node scripts/simulation-lab/demo.mjs
// Only the kinematic world moves. The optional gesture case uses a labelled
// test adapter, with no connection to the product renderer, Core or a model.
import assert from 'node:assert/strict';
import { RoomTask } from './task.mjs';
import { KinematicWorld } from './world.mjs';

const targetId = 'triangle';
const target = { id: targetId, label: 'Red triangle card', kind: 'target',
  x: 0.85, z: 0.32, halfX: 0.06, halfZ: 0.06 };

function room() {
  return new KinematicWorld({ robot: { x: -0.85, z: 0.20, yaw: 0, radius: 0.08 }, entities: [
    target,
    { id: 'lower_barrier', kind: 'obstacle', x: 0, z: 0.20, halfX: 0.075, halfZ: 0.45 },
    { id: 'sliding_gate', kind: 'obstacle', x: -1.10, z: 1.075, halfX: 0.075, halfZ: 0.425 },
  ] });
}

function scenario(name, event) {
  const world = room();
  const task = new RoomTask(world, { taskId: name, generation: 1, targetId });
  for (let i = 0; i < 5; i++) task.step();
  assert.ok(world.snapshot().tick > 0, 'baseline approach must move the robot');
  if (event) event(world, task);
  let state = task.snapshot();
  while (state.status === 'running') state = task.step();
  if (state.status === 'completed') assert.ok(world.nearAndFacing(targetId));
  return { scenario: name, goal: 'reach_and_face', status: state.status,
    taskTicks: state.ticks, skillsStarted: state.steps, replans: state.replans,
    worldRevision: world.snapshot().revision, observation: state.evidence?.observation ?? null };
}

const moved = scenario('target_moved_during_approach', world => {
  assert.ok(world.moveEntity(targetId, { x: 0.82, z: 1.18 }));
});
assert.equal(moved.status, 'completed');
assert.ok(moved.replans > 0);
assert.equal(moved.observation.target.z, 1.18);

const blocked = scenario('last_passage_closed', world => {
  assert.ok(world.moveEntity('sliding_gate', { x: 0, z: 1.075 }));
});
assert.equal(blocked.status, 'blocked');

const removed = scenario('target_removed', world => assert.ok(world.removeEntity(targetId)));
assert.equal(removed.status, 'target_missing');

const stopped = scenario('user_stopped_during_approach', (_world, task) => task.stop());
assert.equal(stopped.status, 'stopped');

// An adapter must explicitly answer the exact pending request. No clock or
// number of frames can turn that request into a positive presentation receipt.
const waveWorld = room();
const wave = new RoomTask(waveWorld, { taskId: 'adapter_example', generation: 1, targetId, gesture: 'wave' });
let waiting = wave.snapshot();
while (waiting.status === 'running') waiting = wave.step();
assert.equal(waiting.status, 'waiting_for_gesture');
assert.equal(waiting.evidence, null);
const accepted = wave.acceptGestureEvidence({ ...waiting.pendingGesture,
  source: 'scripted_adapter', outcome: 'presented' });
assert.ok(accepted);
const waveResult = wave.snapshot();
assert.equal(waveResult.status, 'completed');

console.log(JSON.stringify({
  scope: 'standalone_node_kinematic_lab',
  controller: 'deterministic_local',
  integrations: { productionCore: false, productRenderer: false, model: false },
  scenarios: [moved, blocked, removed, stopped],
  gestureExample: { beforeAdapter: waiting.status, afterAdapter: waveResult.status,
    evidence: waveResult.evidence.gesture },
}, null, 2));
