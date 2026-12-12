import assert from 'node:assert/strict';
import test from 'node:test';
import { KinematicWorld } from './world.mjs';

function teachingRoom() {
  return {
    robot: { x: -0.85, z: 0.20, radius: 0.08 },
    entities: [
      { id: 'block', label: '积木', kind: 'target', x: 0.85, z: 0.32, halfX: 0.06, halfZ: 0.06 },
      { id: 'divider', kind: 'obstacle', x: 0, z: 0.20, halfX: 0.075, halfZ: 0.45 },
      { id: 'gate', kind: 'obstacle', x: -1.10, z: 1.075, halfX: 0.075, halfZ: 0.425 },
    ],
  };
}

function clearance(point, entity) {
  const gapX = Math.max(Math.abs(point.x - entity.x) - entity.halfX, 0);
  const gapZ = Math.max(Math.abs(point.z - entity.z) - entity.halfZ, 0);
  return Math.hypot(gapX, gapZ);
}

function assertClearSegment(before, after, scene) {
  const length = Math.hypot(after.x - before.x, after.z - before.z);
  const samples = Math.max(1, Math.ceil(length / 0.002));
  for (let i = 0; i <= samples; i++) {
    const t = i / samples;
    const point = { x: before.x + t * (after.x - before.x), z: before.z + t * (after.z - before.z) };
    assert.ok(point.x - scene.robot.radius >= scene.bounds.minX - 1e-12);
    assert.ok(point.x + scene.robot.radius <= scene.bounds.maxX + 1e-12);
    assert.ok(point.z - scene.robot.radius >= scene.bounds.minZ - 1e-12);
    assert.ok(point.z + scene.robot.radius <= scene.bounds.maxZ + 1e-12);
    for (const entity of scene.entities) {
      assert.ok(clearance(point, entity) >= scene.robot.radius - 1e-12, `overlap with ${entity.id}`);
    }
  }
}

test('a real detour clears the divider, stops near the object and turns at the bounded rate', () => {
  const world = new KinematicWorld(teachingRoom());
  const initial = world.snapshot();
  const plan = world.planApproach('block');
  assert.equal(plan.status, 'ready');
  assert.deepEqual(world.snapshot(), initial);
  assert.ok(plan.waypoints.length >= 2);
  assert.equal(world.stepToward({ x: 0.45, z: 0.20 }, { maxDistance: 2, expectedRevision: plan.revision }).status, 'blocked');
  assert.deepEqual(world.snapshot(), initial);
  let highestZ = initial.robot.z;
  for (const waypoint of plan.waypoints) {
    let arrived = false;
    for (let step = 0; step < 100; step++) {
      const before = world.snapshot();
      const result = world.stepToward(waypoint, { maxDistance: 0.047, expectedRevision: plan.revision });
      assert.ok(result.status === 'moving' || result.status === 'reached');
      const after = world.snapshot();
      assert.equal(after.revision, plan.revision);
      assert.equal(after.tick, before.tick + 1);
      assert.equal(after.robot.yaw, initial.robot.yaw);
      assert.ok(Math.hypot(after.robot.x - before.robot.x, after.robot.z - before.robot.z) <= 0.047 + 1e-12);
      assertClearSegment(before.robot, after.robot, initial);
      highestZ = Math.max(highestZ, after.robot.z);
      if (result.status === 'reached') {
        arrived = true;
        break;
      }
    }
    assert.ok(arrived);
  }
  assert.ok(highestZ > 0.65 + initial.robot.radius, 'the robot went round the free end of the wall');
  const stop = world.snapshot().robot;
  const block = initial.entities.find(entity => entity.id === 'block');
  assert.ok(clearance(stop, block) <= 0.28);
  assert.equal(world.nearAndFacing('block'), false);
  for (let i = 0; i < 150; i++) {
    const before = world.snapshot().robot;
    const result = world.turnToward('block', { maxRadians: 0.027 });
    const after = world.snapshot().robot;
    assert.equal(after.x, stop.x);
    assert.equal(after.z, stop.z);
    const delta = after.yaw - before.yaw;
    assert.ok(Math.abs(Math.atan2(Math.sin(delta), Math.cos(delta))) <= 0.027 + 1e-12);
    if (result.status === 'facing') break;
  }
  assert.equal(world.nearAndFacing('block', { angleTolerance: 0 }), true);
  assert.deepEqual(world.planApproach('block').waypoints, []);
  const atGoal = world.snapshot();
  assert.equal(world.turnToward('block', { maxRadians: 0.027 }).status, 'facing');
  assert.equal(world.stepToward(stop, { maxDistance: 0.01, expectedRevision: plan.revision }).status, 'reached');
  assert.deepEqual(world.snapshot(), atGoal);
});

test('a thin obstacle between two clear endpoints stops even a long single step', () => {
  const world = new KinematicWorld({
    robot: { x: -1, z: 0.4 },
    entities: [{ id: 'film', kind: 'obstacle', x: 0.0761, z: 0.4, halfX: 0.00001, halfZ: 0.18 }],
  });
  const before = world.snapshot();
  assert.equal(world.stepToward({ x: 1, z: 0.4 }, { maxDistance: 99, expectedRevision: before.revision }).status, 'blocked');
  assert.deepEqual(world.snapshot(), before);
});

test('a rounded corner admits positive clearance and rejects a mid-segment disc strike', () => {
  const square = { id: 'square', kind: 'obstacle', x: 0, z: 0.4, halfX: 0.2, halfZ: 0.2 };
  const clear = new KinematicWorld({ robot: { x: -0.33, z: 0.62, radius: 0.1 }, entities: [square] });
  // Both paths lie inside the diagonal quadrant of the upper-left corner.
  // The first passes at 0.15 / sqrt(2), outside the disc's contact radius.
  const clearTo = { x: -0.22, z: 0.73 };
  assert.equal(clear.stepToward(clearTo, { maxDistance: 1, expectedRevision: 1 }).status, 'reached');
  const strike = new KinematicWorld({ robot: { x: -0.325, z: 0.61, radius: 0.1 }, entities: [square] });
  const strikeTo = { x: -0.21, z: 0.725 };
  assert.ok(clearance(strike.snapshot().robot, square) > 0.1 && clearance(strikeTo, square) > 0.1);
  // The second passes at 0.135 / sqrt(2); endpoint-only checks miss it.
  assert.equal(strike.stepToward(strikeTo, { maxDistance: 1, expectedRevision: 1 }).status, 'blocked');
  assert.equal(strike.snapshot().tick, 0);
});

test('the finite radius blocks a gap that would admit a point robot', () => {
  const input = {
    robot: { x: -0.6, z: 0.5, radius: 0.08 },
    entities: [
      { id: 'low', kind: 'obstacle', x: 0, z: 0.09, halfX: 0.03, halfZ: 0.34 },
      { id: 'high', kind: 'obstacle', x: 0, z: 1.035, halfX: 0.03, halfZ: 0.465 },
      { id: 'card', kind: 'target', x: 0.75, z: 0.5, halfX: 0.04, halfZ: 0.04 },
    ],
  };
  const wideRobot = new KinematicWorld(input);
  assert.equal(wideRobot.planApproach('card').status, 'blocked'); // gap 0.14, diameter 0.16
  const slimmerRobot = new KinematicWorld({ ...input, robot: { ...input.robot, radius: 0.06 } });
  assert.equal(slimmerRobot.planApproach('card').status, 'ready');
});

test('even a nearby target cannot be reached or seen through a room-spanning wall', () => {
  const world = new KinematicWorld({
    robot: { x: -0.11, z: 0.6, radius: 0.04, yaw: Math.PI / 2 },
    entities: [
      { id: 'card', kind: 'target', x: 0.11, z: 0.6, halfX: 0.035, halfZ: 0.035 },
      { id: 'wall', kind: 'obstacle', x: 0, z: 0.625, halfX: 0.005, halfZ: 0.875 },
    ],
  });
  assert.equal(world.nearAndFacing('card'), false);
  assert.equal(world.planApproach('card').status, 'blocked');
  assert.ok(world.removeEntity('wall'));
  assert.equal(world.nearAndFacing('card'), true);
  assert.deepEqual(world.planApproach('card'), { status: 'ready', revision: 2, waypoints: [] });
});

test('an edited layout invalidates old movement, replans for the same id and detects deletion', () => {
  const world = new KinematicWorld(teachingRoom());
  const old = world.planApproach('block');
  assert.equal(world.stepToward(old.waypoints[0], { maxDistance: 0.01, expectedRevision: old.revision }).status, 'moving');
  assert.ok(world.moveEntity('block', { x: 0.82, z: 1.18 }));
  assert.equal(world.moveEntity('block', { x: 0.82, z: 1.18 }), false);
  const moved = world.snapshot();
  assert.equal(moved.revision, old.revision + 1);
  assert.equal(moved.tick, 1);
  assert.equal(world.stepToward(old.waypoints[0], { maxDistance: 1, expectedRevision: old.revision }).status, 'stale_revision');
  assert.deepEqual(world.snapshot(), moved);
  const fresh = world.planApproach('block');
  assert.equal(fresh.status, 'ready');
  assert.notDeepEqual(fresh.waypoints.at(-1), old.waypoints.at(-1));
  assert.ok(clearance(fresh.waypoints.at(-1), moved.entities.find(e => e.id === 'block')) <= 0.28);
  assert.ok(world.moveEntity('gate', { x: 0, z: 1.075 }));
  assert.equal(world.planApproach('block').status, 'blocked');
  assert.ok(world.removeEntity('block'));
  assert.equal(world.removeEntity('block'), false);
  assert.equal(world.moveEntity('missing', { x: 0.8, z: 0.3 }), false);
  assert.deepEqual(world.planApproach('block'), { status: 'target_missing', revision: 4, waypoints: [] });
  assert.equal(world.turnToward('block', { maxRadians: 1 }).status, 'target_missing');
  assert.equal(world.nearAndFacing('block'), false);
  assert.equal(world.snapshot().tick, 1);
});

test('planning is deterministic and off-grid final approach meets a tight tolerance', () => {
  const input = teachingRoom();
  const a = new KinematicWorld(input);
  const b = new KinematicWorld({ ...input, entities: [...input.entities].reverse() });
  const options = { maxDistance: 0.081 };
  const first = a.planApproach('block', options);
  assert.equal(first.status, 'ready');
  assert.deepEqual(first, a.planApproach('block', options));
  assert.deepEqual(first, b.planApproach('block', options));
  const gap = clearance(first.waypoints.at(-1), input.entities[0]);
  assert.ok(gap > input.robot.radius && gap <= options.maxDistance);
});

test('inputs and snapshots cannot mutate the authoritative scene, and invalid edits are atomic', () => {
  const input = teachingRoom();
  const world = new KinematicWorld(input);
  const initial = world.snapshot();
  input.robot.x = 5;
  input.entities[0].id = 'changed-external-id';
  const exposed = world.snapshot();
  exposed.bounds.minX = 10;
  exposed.robot.x = 100;
  exposed.entities[0].x = 100;
  assert.deepEqual(world.snapshot(), initial);
  assert.throws(() => world.moveEntity('block', initial.robot), /overlaps robot/);
  assert.throws(() => world.moveEntity('block', { x: 1.249, z: 0.5 }), /outside the room/);
  assert.throws(() => world.moveEntity('block', { x: NaN, z: 0.5 }), /finite/);
  assert.throws(() => world.stepToward({ x: 0, z: Infinity }, { maxDistance: 1, expectedRevision: 1 }), /finite/);
  assert.throws(() => world.stepToward({ x: 0, z: 0 }, { maxDistance: 0, expectedRevision: 1 }), /positive/);
  assert.throws(() => world.stepToward({ x: 0, z: 0 }, { maxDistance: 1, expectedRevision: 1.2 }), /revision/);
  assert.throws(() => world.turnToward('block', { maxRadians: NaN }), /finite/);
  assert.throws(() => world.nearAndFacing('block', { angleTolerance: 5 }), /angleTolerance/);
  assert.throws(() => world.planApproach('block', { maxDistance: -1 }), /nonnegative/);
  assert.equal(world.stepToward({ x: -1.20, z: 0.20 }, { maxDistance: 2, expectedRevision: 1 }).status, 'blocked');
  assert.deepEqual(world.snapshot(), initial);
  assert.throws(() => new KinematicWorld({ robot: { x: -1.20, z: 0.20 }, entities: [] }), /fit inside/);
  assert.throws(() => new KinematicWorld({ robot: { x: 0, z: 0, radius: 0 }, entities: [] }), /positive/);
  assert.throws(() => new KinematicWorld({ robot: initial.robot, entities: [initial.entities[0], initial.entities[0]] }), /duplicate/);
});
