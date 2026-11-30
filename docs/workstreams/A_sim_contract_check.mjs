import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { KinematicWorld } from '../../scripts/simulation-lab/world.mjs';
import { RoomTask } from '../../scripts/simulation-lab/task.mjs';

const fixturePath = new URL('./A_SIM_FIXTURES/s1_scenes_v1.json', import.meta.url);
const manifestPath = new URL('./A_SIM_ACCEPTANCE_CASES.json', import.meta.url);
const fixtureBytes = readFileSync(fixturePath);
const fixture = JSON.parse(fixtureBytes);
const manifest = JSON.parse(readFileSync(manifestPath));
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const fixtureHash = hash(fixtureBytes);
const goal = fixture.task.goal;
const limits = fixture.lifecycle;
const targetId = goal.target_entity_id;
const verified = [];
const traces = [];

function worldFrom(scene) {
  // The PM lab accepts target/obstacle rectangles. Decorations belong to Core-only vectors.
  return new KinematicWorld({
    robot: { x: scene.robot.x, z: scene.robot.z, yaw: scene.robot.yaw_rad, radius: scene.robot.radius },
    entities: scene.entities.map(entity => ({
      id: entity.entity_id, kind: entity.kind, x: entity.x, z: entity.z, halfX: entity.half_x, halfZ: entity.half_z,
    })),
  });
}

const world = key => worldFrom(fixture.scenes[key]);
const nearFacing = room => room.nearAndFacing(targetId, { maxDistance: goal.max_distance, angleTolerance: goal.yaw_tolerance_rad });
const approach = room => room.planApproach(targetId, { maxDistance: goal.max_distance });
const entity = (scene, id) => scene.entities.find(value => value.entity_id === id);
const wrapped = angle => Math.atan2(Math.sin(angle), Math.cos(angle));

function crossing(from, to, gate, radius) {
  if (!gate || from.x >= gate.x || gate.x > to.x) return false;
  const fraction = (gate.x - from.x) / (to.x - from.x);
  const atZ = from.z + fraction * (to.z - from.z);
  assert.ok(Math.abs(atZ - gate.z) >= gate.half_z + radius - 1e-12, 'footprint crossed solid gate');
  return true;
}

function consumeWaypoint(room, to, gate) {
  const initial = room.snapshot();
  let crossed = false;
  for (let i = 0; i < limits.max_advance; i++) {
    const before = room.snapshot();
    const result = room.stepToward(to, { maxDistance: limits.max_distance_per_tick, expectedRevision: initial.revision });
    assert.ok(['moving', 'reached'].includes(result.status), 'PM scene refused compiled edge: ' + result.status);
    const after = room.snapshot();
    assert.equal(after.revision, initial.revision);
    crossed = crossing(before.robot, after.robot, gate, before.robot.radius) || crossed;
    if (result.status === 'reached') return crossed;
  }
  assert.fail('waypoint exceeded finite tick budget');
}

function consumeFace(room) {
  for (let i = 0; i < limits.max_advance && !nearFacing(room); i++) {
    const result = room.turnToward(targetId, { maxRadians: limits.max_turn_per_tick_rad });
    assert.ok(['facing', 'turning'].includes(result.status));
  }
  assert.ok(nearFacing(room), 'measured PM pose must be in range, visible and facing the target');
}

function referenceGeometry(vector) {
  const scene = fixture.scenes[vector.scene];
  const room = worldFrom(scene);
  const before = room.snapshot();
  const path = approach(room);
  assert.equal(path.status, vector.status, vector.id);
  assert.deepEqual(room.snapshot(), before, 'planning mutated reference room');
  if (vector.status !== 'ready') {
    assert.deepEqual(path.waypoints, []);
    assert.equal(nearFacing(room), false);
    return;
  }
  assert.equal(nearFacing(room), vector.arrived && vector.facing);
  if (vector.geometry === 'direct') assert.equal(path.waypoints.length, 1);
  if (vector.geometry === 'detour') assert.ok(path.waypoints.length > 1);
  if (vector.geometry === 'arrived') assert.deepEqual(path.waypoints, []);
  const gate = vector.cross_gate ? entity(scene, vector.cross_gate) : null;
  let crossed = false;
  for (const to of path.waypoints) crossed = consumeWaypoint(room, to, gate) || crossed;
  if (gate) assert.ok(crossed, 'the traced robot did not pass the gate');
  consumeFace(room);
  traces.push({ id: vector.id, source:'pm_reference_kinematic_world', waypoints:path.waypoints.length,
    observed_end:room.snapshot().robot, ticks:room.snapshot().tick });
}

function task(room, generation = fixture.task.expected_identity.generation) {
  return new RoomTask(room, { taskId:fixture.task.task_id, generation, targetId, gesture:'wave' },
    { maxDistance:goal.max_distance, angleTolerance:goal.yaw_tolerance_rad, movePerTick:limits.max_distance_per_tick,
      turnPerTick:limits.max_turn_per_tick_rad, maxTicks:limits.max_advance });
}

function waitGesture(operation) {
  let state = operation.snapshot();
  for (let i = 0; i < limits.max_advance && state.status === 'running'; i++) state = operation.step();
  assert.equal(state.status, 'waiting_for_gesture');
  assert.ok(state.pendingGesture);
  return state.pendingGesture;
}

function scriptedReceipt(request) {
  return { ...request, source:'scripted_adapter', outcome:'presented' };
}

const referenceChanges = {
  'self-tick-and-same-id-edit'() {
    const room = world('clear');
    const before = room.snapshot();
    const original = approach(room);
    const ownTick = fixture.scenes.self_tick;
    const progress = room.stepToward(ownTick.robot, { maxDistance:1, expectedRevision:before.revision });
    assert.equal(progress.tick, ownTick.tick);
    assert.equal(progress.revision, before.revision);
    assert.equal(room.snapshot().robot.x, ownTick.robot.x);
    const changedTarget = entity(fixture.scenes.moved_target, targetId);
    assert.ok(room.moveEntity(targetId, changedTarget));
    const changed = room.snapshot();
    assert.equal(changed.tick, progress.tick);
    assert.equal(changed.revision, before.revision + 1);
    assert.equal(room.stepToward(original.waypoints[0], {maxDistance:2, expectedRevision:before.revision}).status, 'stale_revision');
    assert.deepEqual(room.snapshot(), changed);
    const revised = approach(room);
    assert.equal(revised.status, 'ready');
    assert.notDeepEqual(revised.waypoints.at(-1), original.waypoints.at(-1));
    const operation = task(room);
    waitGesture(operation);
    assert.ok(nearFacing(room));
    assert.equal(operation.snapshot().evidence, null);
  },

  'obstacle-moved-into-live-route'() {
    const room = world('clear');
    const initial = room.snapshot();
    const old = approach(room);
    const gate = entity(fixture.scenes.detour, 'gate');
    assert.ok(room.moveEntity(gate.entity_id, gate));
    const after = room.snapshot();
    assert.equal(room.stepToward(old.waypoints[0], { maxDistance:2, expectedRevision:initial.revision }).status, 'stale_revision');
    assert.equal(room.stepToward(old.waypoints[0], { maxDistance:2, expectedRevision:after.revision }).status, 'blocked');
    assert.deepEqual(room.snapshot(), after);
    const newPath = approach(room);
    assert.equal(newPath.status, 'ready');
    assert.notDeepEqual(newPath.waypoints, old.waypoints);
    let crossed = false;
    for (const to of newPath.waypoints) crossed = consumeWaypoint(room, to, gate) || crossed;
    assert.ok(crossed);
  },

  'stop-during-approach'() {
    const room = world('clear');
    const operation = task(room);
    while (room.snapshot().tick === 0) assert.equal(operation.step().status, 'running');
    const stopped = operation.stop();
    const atStop = room.snapshot();
    assert.equal(stopped.status, 'stopped');
    assert.equal(stopped.evidence, null);
    assert.equal(stopped.pendingGesture, null);
    for (let i = 0; i < 3; i++) assert.deepEqual(operation.step(), stopped);
    assert.deepEqual(room.snapshot(), atStop);
  },

  'cancel-waiting-and-old-generation'() {
    const room = world('facing');
    const original = task(room);
    const old = waitGesture(original);
    assert.equal(original.stop().status, 'stopped');
    assert.equal(original.acceptGestureEvidence(scriptedReceipt(old)), false);
    const next = task(room, old.generation + 1);
    const current = waitGesture(next);
    assert.equal(old.taskId, current.taskId);
    assert.notEqual(old.stepId, current.stepId);
    assert.equal(next.acceptGestureEvidence(scriptedReceipt(old)), false);
    assert.equal(next.snapshot().evidence, null);
  },

  'target-restored-during-wave'() {
    const room = world('facing');
    const operation = task(room);
    const old = waitGesture(operation);
    assert.ok(room.moveEntity(targetId, entity(fixture.scenes.moved_target, targetId)));
    assert.ok(room.moveEntity(targetId, entity(fixture.scenes.target_returned, targetId)));
    assert.equal(operation.acceptGestureEvidence(scriptedReceipt(old)), false);
    const fresh = waitGesture(operation);
    assert.ok(fresh.revision > old.revision);
    assert.notEqual(fresh.stepId, old.stepId);
    assert.equal(operation.snapshot().evidence, null);
  },

  'scripted-receipt-required'() {
    const room = world('facing');
    const operation = task(room);
    const pending = waitGesture(operation);
    assert.equal(operation.acceptGestureEvidence({ ...pending, source:'model_text', outcome:'presented' }), false);
    assert.equal(operation.step().evidence, null);
    assert.ok(operation.acceptGestureEvidence(scriptedReceipt(pending)));
    const done = operation.snapshot();
    assert.equal(done.status, 'completed');
    assert.equal(done.evidence.gesture.source, 'scripted_adapter');
    assert.equal(done.evidence.observation.source, 'kinematic_world');
    assert.equal(done.evidence.observation.target.id, targetId);
  },
};

function runReference() {
  for (const vector of fixture.geometry_cases) {
    referenceGeometry(vector);
    verified.push('reference/' + vector.id);
  }
  for (const [id, check] of Object.entries(referenceChanges)) {
    check();
    verified.push('reference/' + id);
  }
  assert.deepEqual(verified, manifest.reference_ids, 'reference coverage differs from acceptance manifest');
}

function checkRustRoutes() {
  const data = JSON.parse(readFileSync(0));
  assert.equal(data.schema_version, 'pro_a_compiled_scene_routes_v1');
  assert.equal(data.fixture_sha256, fixtureHash);
  assert.deepEqual(data.cases.map(entry => entry.id), fixture.geometry_cases.map(entry => entry.id));
  for (const [i, vector] of fixture.geometry_cases.entries()) {
    const example = data.cases[i];
    const room = world(vector.scene);
    const gate = vector.cross_gate ? entity(fixture.scenes[vector.scene], vector.cross_gate) : null;
    const reference = approach(room);
    assert.equal(reference.status, vector.status);
    if (vector.error) {
      assert.equal(example.error, vector.error);
      assert.deepEqual(example.commands, []);
    } else {
      assert.equal(example.error, null);
      assert.ok(example.commands.length && example.commands.length < limits.max_advance);
      assert.equal(example.commands[0].kind, vector.next);
      let crossed = false;
      for (const [offset, command] of example.commands.entries()) {
        const prior = room.snapshot();
        assert.equal(command.target_entity_id, targetId);
        assert.equal(command.start.radius, prior.robot.radius);
        assert.ok(Math.hypot(command.start.x - prior.robot.x, command.start.z - prior.robot.z) < 1e-12);
        assert.ok(Math.abs(wrapped(command.start.yaw_rad - prior.robot.yaw)) < 1e-12);
        assert.ok(Number.isSafeInteger(command.duration_ms) && command.duration_ms > 0);
        if (command.kind === 'approach_entity') {
          assert.ok(Math.hypot(command.to.x - prior.robot.x, command.to.z - prior.robot.z) <= 0.36 + 1e-12);
          crossed = consumeWaypoint(room, command.to, gate) || crossed;
        } else if (command.kind === 'face_entity') {
          const delta = Math.abs(wrapped(command.to_yaw_rad - prior.robot.yaw));
          assert.ok(delta > 0 && delta <= Math.PI / 2 + 1e-12);
          room.turnToward(targetId, { maxRadians:delta });
          assert.ok(Math.abs(wrapped(room.snapshot().robot.yaw - command.to_yaw_rad)) < 1e-12);
        } else {
          assert.equal(command.kind, 'wave');
          assert.equal(offset, example.commands.length - 1);
          assert.ok(nearFacing(room));
        }
      }
      assert.equal(example.commands.at(-1).kind, 'wave');
      if (gate) assert.ok(crossed, 'Rust compiled path did not cross around the gate');
    }
    verified.push('rust-route-in-reference/' + vector.id);
  }
}

assert.equal(fixture.fixture_version, 'pro_a_scene_s1_vectors_v1');
assert.ok(fixture.geometry_cases.length && manifest.reference_ids.length);
const args = process.argv.slice(2);
if (args.length) {
  assert.deepEqual(args, ['--verify-rust-routes']);
  checkRustRoutes();
} else {
  runReference();
}
console.log(JSON.stringify({ fixture_version:fixture.fixture_version, fixture_sha256:fixtureHash,
  pm_reference_commit:fixture.pm_reference_commit,
  pm_reference_sha256:Object.fromEntries(['world.mjs', 'task.mjs'].map(file =>
    [file, hash(readFileSync(new URL('../../scripts/simulation-lab/' + file, import.meta.url)))])),
  evidence:'headless_pm_reference_kinematics', renderer_observed:false, model_invocations:0, verified, traces }));
