import test from 'node:test';
import assert from 'node:assert/strict';
import { CompanionSceneWorld } from '../companion-scene-world.js';

function entity(id, kind, x, z, options = {}) {
  return {
    id, kind, x, z, halfX: 0.0625, halfZ: 0.0625, height: 0.25,
    collidable: kind === 'target' || kind === 'obstacle',
    interactions: kind === 'target' ? ['approach_entity', 'face_entity'] : [],
    ...options,
  };
}

function world(options = {}) {
  return new CompanionSceneWorld({
    runtimeId: 'room-A',
    robot: { x: -0.875, z: 0.5, yaw: 0 },
    footprint: { source: 'synthetic-test', radius: 0.125 },
    entities: [entity('red', 'target', 0.875, 0.5)],
    ...options,
  });
}

const acquire = (scene, instanceId = 'controller-A') => scene.acquireAdvancer({ backend: 'kinematic', instanceId });
const dependencies = scene => scene.planApproach('red').dependencies;

// Neutral-foot envelope plus 0.01 margin. Source measurement:
// https://github.com/heeh02/AI-Tutor/blob/9d3f87894eaa5f6ec3fda8d3f6a5820064e8bc34/docs/workstreams/B_SIM_EVIDENCE/footprint-7b0ab22.json
const ROOM_RADIUS = 1.0035693293413723 + 0.01;

function measuredWorld(barrierZ, targetZ = 1.46) {
  return world({
    robot: { x: -1.2, z: 0.55, yaw: 0 },
    footprint: { radius: ROOM_RADIUS, source: 'neutral-room-7b0ab22', maxObstacleHeight: 0.5 },
    entities: [
      entity('red', 'target', 1.2, targetZ, { halfX: 0.06, halfZ: 0.06 }),
      entity('barrier', 'obstacle', 0, barrierZ, { halfX: 0.08, halfZ: 0.08 }),
    ],
  });
}

test('snapshot detaches inputs and preserves immutable units, sources, stable IDs and saved observations', () => {
  const red = entity('red', 'target', 0.875, 0.5);
  const footprint = { radius: 0.125, source: 'synthetic', measurement: { units: 'scene_unit', extents: [1, 2] } };
  const scene = world({ footprint, entities: [red, entity('lamp', 'decoration', 0, 0.75)] });
  const initial = scene.snapshot();
  assert.deepEqual([initial.version, initial.runtime_id, initial.source, initial.units],
    ['b_scene_world_local_v1', 'room-A', 'kinematic', 'scene_unit']);
  assert.deepEqual([initial.layout_revision, initial.collision_revision, initial.observation_seq, initial.tick], [1, 1, 1, 0]);
  assert.deepEqual(initial.entities.map(entry => entry.id), ['lamp', 'red']);
  assert.deepEqual(initial.robot, { x: -0.875, z: 0.5, y: 0, yaw: 0, radius: 0.125 });
  red.interactions.push('edited');
  red.x = 10;
  footprint.measurement.extents[0] = 99;
  assert.deepEqual(initial.footprint.measurement.extents, [1, 2]);
  assert.deepEqual(initial.entities[1].interactions, ['approach_entity', 'face_entity']);
  assert.throws(() => initial.footprint.measurement.extents.pop(), TypeError);
  assert.throws(() => { initial.entities[1].x = 42; }, TypeError);
  assert.equal(scene.snapshot(), initial);
  scene.moveEntity('red', { x: 1, z: 0.5 });
  assert.equal(initial.entities[1].x, 0.875);
  assert.equal(scene.snapshot().entities[1].x, 1);
});

test('constructor and edits check representable geometry, collision height, IDs and finite measurements', () => {
  for (const footprint of [undefined, {}, { radius: 0.125 }, { source: 'x', radius: 0 },
    { source: 'x', radius: Infinity }, { source: 'x', radius: 0.125, sample: () => 1 },
    { source: 'x', radius: 0.125, sample: Array(800) }, { source: 'x', radius: 0.125, maxObstacleHeight: -1 }]) {
    assert.throws(() => world({ footprint }));
  }
  const red = entity('red', 'target', 0.875, 0.5);
  assert.throws(() => world({ robot: { x: NaN, z: 0, yaw: 0 } }));
  assert.throws(() => world({ robot: { x: 0, z: 0, y: 1, yaw: 0 } }));
  assert.throws(() => world({ entities: [red, red] }), /duplicate/);
  assert.throws(() => world({ entities: Array(129).fill(red) }));
  assert.throws(() => world({ walkableBounds: { minX: 0, maxX: 0, minZ: 0, maxZ: 1 } }));
  const scene = world({ footprint: { radius: 0.125, source: 'height-test', maxObstacleHeight: 0.5 } });
  const initial = scene.snapshot();
  for (const change of [{ id: '' }, { id: 'display label' }, { x: NaN }, { x: Number.MAX_VALUE }, { halfZ: 0 }, { kind: 'puppet' },
    { height: 0 }, { height: 0.500001 }, { collidable: 1 }, { interactions: Array(1) }, { interactions: ['face', 'face'] }]) {
    assert.throws(() => scene.upsertEntity({ ...red, ...change }));
    assert.equal(scene.snapshot(), initial);
  }
  assert.equal(scene.upsertEntity({ ...red, height: 0.5 }), true);
  assert.equal(scene.upsertEntity(entity('curtain', 'decoration', 0, 2, { height: 20 })), true);
  assert.equal(world().upsertEntity({ ...red, height: 20 }), true);
});

test('a dimension that collapses in the actual Float32 box vertices cannot publish a solid or revoke a pending step', () => {
  const scene = world(), before = scene.snapshot(), dependency = scene.dependenciesFor('red');
  const box = entity('extra', 'obstacle', 0, 0);
  for (const change of [{ halfX: 1e-60 }, { halfZ: 1e-60 }, { height: 1e-60 }]) {
    assert.throws(() => scene.upsertEntity({ ...box, ...change }), /representable/);
    assert.equal(scene.snapshot(), before);
    assert.equal(scene.validateCoreDependencies(dependency, before.solid_revision), 'current');
  }
  const floorMarker = { ...box, id: 'marker', kind: 'decoration', collidable: false, height: 0 };
  assert.ok(scene.upsertEntity(floorMarker), 'an intentionally flat noncollidable marker remains supported');
});

test('root bounds and independent footprint support admit the measured room edges exactly once', () => {
  const scene = world({
    robot: { x: -1.25, z: 0.55, yaw: 0 },
    footprint: { radius: ROOM_RADIUS, source: 'neutral-room-7b0ab22', maxObstacleHeight: 0.5 },
    entities: [],
  });
  const initial = scene.snapshot();
  const lower = -0.75 + ROOM_RADIUS, upper = 2.45 - ROOM_RADIUS;
  assert.deepEqual(initial.bounds, { minX: -1.25, maxX: 1.25, minZ: -0.25, maxZ: 1.5 });
  assert.deepEqual(initial.walkable_bounds, { minX: -2.45, maxX: 2.45, minZ: -0.75, maxZ: 2.45 });
  assert.equal(scene.canTravel({ x: -1.25, z: lower }, { x: 1.25, z: upper }), true);
  for (const p of [{ x: 1.250001, z: 0.8 }, { x: 0, z: upper + 1e-10 }, { x: 0, z: lower - 1e-10 }]) {
    assert.equal(scene.canTravel(initial.robot, p), false);
  }
  assert.throws(() => world({ footprint: { source: 'too-wide', radius: 1.7 } }), /fit/);
  const line = world({
    robot: { x: 0, z: 0.5, yaw: 0 },
    walkableBounds: { minX: -0.125, maxX: 0.125, minZ: -0.5, maxZ: 1.7 },
    entities: [entity('red', 'target', 0, 1.4)],
  });
  assert.equal(line.planApproach('red').status, 'ready');
  assert.equal(line.canTravel(line.snapshot().robot, { x: 1e-12, z: 1 }), false);
});

test('the complete semantic box fits the support even when its edges exceed valid robot root positions', () => {
  const red = entity('red', 'target', 1.2, 1.46, { halfX: 0.08, halfZ: 0.08 });
  const scene = world({ entities: [red] });
  const before = scene.snapshot();
  assert.ok(red.x + red.halfX > before.bounds.maxX);
  assert.equal(before.entities[0].x, 1.2);
  for (const kind of ['target', 'obstacle', 'decoration', 'zone']) {
    const excluded = entity('other', kind, 2.4, 1, { halfX: 0.1 });
    assert.throws(() => world({ entities: [excluded] }), /support/);
    assert.throws(() => scene.upsertEntity(excluded), /support/);
    assert.equal(scene.snapshot(), before);
  }
  assert.throws(() => scene.moveEntity('red', { x: 0, z: 2.4 }), /support/);
  assert.throws(() => scene.upsertEntity({ ...red, halfX: 1e20 }), /support/);
  assert.equal(scene.snapshot(), before);
});

test('a single opaque writer survives duplicate acquisition, forged tokens and late release', () => {
  const scene = world(), before = scene.snapshot(), deps = dependencies(scene);
  const owner = acquire(scene);
  assert.ok(owner);
  assert.equal(scene.ownsAdvancer(owner), true);
  assert.equal(scene.ownsAdvancer({ ...owner }), false);
  assert.equal(acquire(scene), null);
  assert.equal(acquire(scene, 'controller-B'), null);
  assert.equal(scene.acquireAdvancer({ backend: 'physics', instanceId: 'controller-B' }), null);
  const desired = { x: -0.8, z: 0.5, yaw: 0.03 };
  assert.equal(scene.advanceRobot({ ...owner }, desired, { dependencies: deps }).status, 'stale_advancer');
  assert.equal(scene.releaseAdvancer({ ...owner }), false);
  assert.equal(scene.snapshot(), before);
  assert.equal(scene.releaseAdvancer(owner), true);
  assert.equal(scene.ownsAdvancer(null), false);
  const current = acquire(scene);
  assert.ok(current);
  assert.notEqual(current, owner);
  assert.equal(scene.releaseAdvancer(owner), false);
  assert.equal(scene.ownsAdvancer(owner), false);
  assert.equal(scene.ownsAdvancer(current), true);
  assert.equal(scene.advanceRobot(owner, desired, { dependencies: deps }).status, 'stale_advancer');
  assert.equal(scene.advanceRobot(current, desired, {}).status, 'invalid_dependencies');
  assert.equal(scene.advanceRobot(current, desired, { dependencies: deps }).status, 'advanced');
  assert.deepEqual(scene.advanceRobot(current, desired, { dependencies: deps }), { status: 'unchanged', tick: 1, observation_seq: 2 });
  assert.equal(scene.snapshot().robot.yaw, 0.03);
  assert.equal(scene.advanceRobot(current, { ...desired, yaw: -Math.PI }, { dependencies: deps }).status, 'advanced');
  assert.equal(scene.advanceRobot(current, { ...desired, yaw: Math.PI }, { dependencies: deps }).status, 'unchanged');
  assert.equal(scene.snapshot().robot.yaw, Math.PI);
});

test('synchronous adapter property reads cannot take a successor token or commit obsolete geometry', () => {
  const scene = world(), deps = dependencies(scene);
  let nested;
  assert.equal(scene.acquireAdvancer({ backend: 'kinematic', get instanceId() { nested = acquire(scene); return 'outer'; } }), null);
  assert.ok(nested);
  const start = scene.snapshot();
  let successor;
  const desired = { get x() { scene.releaseAdvancer(nested); successor = acquire(scene); return -0.8; }, z: 0.5, yaw: 0 };
  assert.equal(scene.advanceRobot(nested, desired, { dependencies: deps }).status, 'stale_advancer');
  assert.equal(scene.snapshot(), start);
  const edited = { get x() { scene.moveEntity('red', { x: 1, z: 0.7 }); return -0.8; }, z: 0.5, yaw: 0 };
  assert.equal(scene.advanceRobot(successor, edited, { dependencies: deps }).status, 'target_changed');
  assert.equal(scene.snapshot().robot, start.robot);
});

test('the swept disc catches thin obstacles, side contact and rounded corners in both directions', () => {
  const obstacle = entity('box', 'obstacle', 0, 0.5, { halfX: 0.125, halfZ: 0.125 });
  const scene = world({ entities: [obstacle] });
  const left = { x: -0.5, z: 0.75 }, right = { x: 0.5, z: 0.75 };
  assert.equal(scene.canTravel(left, left), true);
  assert.equal(scene.canTravel(right, right), true);
  assert.equal(scene.canTravel(left, right), false);
  assert.equal(scene.canTravel(right, left), false);
  assert.equal(scene.canTravel({ x: -0.5, z: 0.750001 }, { x: 0.5, z: 0.750001 }), true);
  // Both endpoints lie inside the square bounding the rounded top-right corner.
  assert.equal(scene.canTravel({ x: 0.212, z: 0.74 }, { x: 0.24, z: 0.712 }), true);
  assert.equal(scene.canTravel({ x: 0.18, z: 0.75 }, { x: 0.25, z: 0.68 }), true);
  assert.equal(scene.canTravel({ x: 0.18, z: 0.739 }, { x: 0.239, z: 0.68 }), false);
  const thin = world({ entities: [entity('thin', 'obstacle', 0, 0.5, { halfX: 0.00001, halfZ: 0.25 })] });
  assert.equal(thin.canTravel({ x: -1.2, z: 0.5 }, { x: 1.2, z: 0.5 }), false);
});

test('real neutral-foot radius yields a swept detour, a reproducible node budget and a sealed route', () => {
  for (const targetZ of [0.55, 1.46]) {
    const scene = measuredWorld(-0.15, targetZ);
    const pose = scene.snapshot().robot;
    const plan = scene.planApproach('red', { maxDistance: 0.12 });
    assert.equal(plan.status, 'ready');
    assert.ok(plan.waypoints.length >= 2);
    assert.ok(plan.expanded_nodes > 1 && plan.expanded_nodes <= 2048);
    assert.equal(scene.canTravel(pose, plan.waypoints.at(-1)), false);
    assert.deepEqual(scene.planApproach('red', { maxDistance: 0.12 }), plan);
    assert.equal(scene.planApproach('red', { maxDistance: 0.12, maxNodes: 0 }).status, 'budget_exhausted');
    const one = scene.planApproach('red', { maxDistance: 0.12, maxNodes: 1 });
    assert.deepEqual([one.status, one.expanded_nodes, one.waypoints], ['budget_exhausted', 1, []]);
    const closed = measuredWorld(0.85, targetZ);
    const noRoute = closed.planApproach('red', { maxDistance: 0.12 });
    assert.equal(noRoute.status, 'blocked');
    assert.ok(noRoute.expanded_nodes > 0 && noRoute.expanded_nodes < 2048);
    assert.deepEqual(noRoute.waypoints, []);
  }
});

test('different frame subdivisions finish the same measured route without changing the route dependencies', () => {
  function run(subdivisions) {
    const scene = measuredWorld(-0.15);
    const token = acquire(scene), plan = scene.planApproach('red', { maxDistance: 0.12 });
    const obstacle = scene.snapshot().entities.find(item => item.id === 'barrier');
    for (const end of plan.waypoints) {
      const start = scene.snapshot().robot;
      assert.equal(scene.canTravel(start, end), true);
      for (let i = 1; i <= subdivisions; i++) {
        const p = i === subdivisions ? end : { x: start.x + (end.x - start.x) * i / subdivisions, z: start.z + (end.z - start.z) * i / subdivisions };
        // Independent point-to-rectangle clearance on each sampled actual pose.
        const dx = Math.max(0, Math.abs(p.x - obstacle.x) - obstacle.halfX);
        const dz = Math.max(0, Math.abs(p.z - obstacle.z) - obstacle.halfZ);
        assert.ok(Math.hypot(dx, dz) > ROOM_RADIUS);
        assert.equal(scene.advanceRobot(token, { ...p, yaw: 0 }, { dependencies: plan.dependencies }).status, 'advanced');
        assert.equal(scene.validateDependencies(plan.dependencies), 'current');
      }
    }
    assert.equal(scene.nearAndFacing('red', { maxDistance: 0.12, angleTolerance: Math.PI }), true);
    assert.deepEqual(scene.planApproach('red', { maxDistance: 0.12, maxNodes: 0 }).waypoints, []);
    return scene.snapshot();
  }
  const coarse = run(1), fine = run(8);
  assert.deepEqual(coarse.robot, fine.robot);
  assert.equal(fine.tick, coarse.tick * 8);
  assert.deepEqual([fine.collision_revision, fine.layout_revision], [1, 1]);
});

test('canTravel and advanceRobot agree on the whole segment and reject invalid poses before publication', () => {
  const scene = measuredWorld(-0.15, 0.55);
  const token = acquire(scene), plan = scene.planApproach('red', { maxDistance: 0.12 });
  const before = scene.snapshot();
  const end = { ...plan.waypoints.at(-1), yaw: 0 };
  assert.equal(scene.canTravel(before.robot, end), false);
  assert.equal(scene.advanceRobot(token, end, { dependencies: plan.dependencies }).status, 'blocked');
  for (const pose of [{ ...end, y: 1 }, { ...end, yaw: NaN }, { ...end, z: Infinity }]) {
    assert.throws(() => scene.advanceRobot(token, pose, { dependencies: plan.dependencies }));
  }
  assert.equal(scene.snapshot(), before);
});

test('target edits and removal invalidate the original ID; unrelated decoration and robot motion leave it current', () => {
  const scene = world(), token = acquire(scene), deps = dependencies(scene);
  assert.equal(scene.validateDependencies({ ...deps, runtime_id: 'another-room' }), 'runtime_changed');
  assert.equal(scene.validateDependencies({ ...deps, tick: 0 }), 'invalid_dependencies');
  assert.equal(scene.validateDependencies({ ...deps, target_revision: 1.5 }), 'invalid_dependencies');
  const missing = scene.planApproach('green');
  assert.equal(missing.status, 'target_missing');
  assert.equal(scene.validateDependencies(missing.dependencies), 'target_missing');
  assert.equal(scene.moveEntity('not-here', { x: 0, z: 0 }), false);
  const initial = scene.snapshot();
  assert.equal(scene.upsertEntity(initial.entities[0]), false);
  assert.equal(scene.moveEntity('red', initial.entities[0]), false);
  assert.equal(scene.snapshot(), initial);
  scene.upsertEntity(entity('shade', 'decoration', 0, 0));
  scene.moveEntity('shade', { x: 0.2, z: 0 });
  scene.removeEntity('shade');
  assert.equal(scene.validateDependencies(deps), 'current');
  assert.equal(scene.snapshot().collision_revision, initial.collision_revision);
  assert.equal(scene.advanceRobot(token, { x: -0.8, z: 0.5, yaw: 0 }, { dependencies: deps }).status, 'advanced');
  const current = scene.snapshot().robot;
  scene.moveEntity('red', { x: 0.9, z: 0.6 });
  assert.equal(scene.validateDependencies(deps), 'target_changed');
  assert.equal(scene.advanceRobot(token, { ...current, x: -0.75 }, { dependencies: deps }).status, 'target_changed');
  scene.removeEntity('red');
  scene.upsertEntity(entity('red-lookalike', 'target', 0.9, 0.6));
  assert.equal(scene.nearAndFacing('red'), false);
  assert.equal(scene.validateDependencies(deps), 'target_missing');
  scene.upsertEntity(entity('red', 'target', 0.875, 0.5));
  assert.equal(scene.validateDependencies(deps), 'target_changed');
  assert.ok(dependencies(scene).target_revision > deps.target_revision);
  assert.equal(scene.snapshot().robot, current);
});

test('only a changed planar collider invalidates an unrelated route; edits through the robot fail atomically', () => {
  const scene = world(), initial = dependencies(scene);
  const barrier = entity('gate', 'obstacle', -0.875, -0.05);
  scene.upsertEntity(barrier);
  assert.equal(scene.validateDependencies(initial), 'collision_changed');
  const deps = dependencies(scene);
  scene.upsertEntity({ ...barrier, label: '低门', height: 0.3 });
  assert.equal(scene.validateDependencies(deps), 'current');
  const before = scene.snapshot();
  assert.throws(() => scene.moveEntity('gate', before.robot), /overlaps/);
  assert.throws(() => scene.moveEntity('gate', { x: -0.875, z: 1 }), /crosses/);
  assert.equal(scene.snapshot(), before);
  scene.moveEntity('gate', { x: -0.5, z: -0.05 });
  assert.equal(scene.validateDependencies(deps), 'collision_changed');
  const after = dependencies(scene);
  scene.removeEntity('gate');
  assert.equal(scene.validateDependencies(after), 'collision_changed');
  assert.equal(scene.removeEntity('gate'), false);
});

test('near/facing checks footprint surface gap, zero-facing axis, angular wrap and intervening solids', () => {
  const scene = world({
    robot: { x: 0, z: 0.5, yaw: 0 },
    entities: [entity('red', 'target', 0, 0.875, { halfZ: 0.125 })],
  });
  assert.equal(scene.nearAndFacing('red', { maxDistance: 0.125, angleTolerance: 0 }), true);
  assert.equal(scene.nearAndFacing('red', { maxDistance: 0.124999, angleTolerance: Math.PI }), false);
  const occluder = entity('screen', 'obstacle', 0, 0.6875, { halfX: 0.1, halfZ: 0.015625 });
  scene.upsertEntity(occluder);
  assert.equal(scene.nearAndFacing('red', { maxDistance: 0.125, angleTolerance: Math.PI }), false);
  scene.removeEntity('screen');
  scene.moveEntity('red', { x: 0.375, z: 0.875 });
  scene.moveEntity('red', { x: 0.375, z: 0.125 });
  scene.moveEntity('red', { x: -1e-7, z: 0.125 });
  const token = acquire(scene), deps = dependencies(scene);
  scene.advanceRobot(token, { x: 0, z: 0.5, yaw: Math.PI - 1e-7 }, { dependencies: deps });
  assert.equal(scene.nearAndFacing('red', { maxDistance: 0.125, angleTolerance: 1e-6 }), true);
  assert.equal(scene.nearAndFacing('red', { maxDistance: 0.125, angleTolerance: 1e-8 }), false);
  assert.throws(() => scene.nearAndFacing('red', { angleTolerance: Math.PI + 0.001 }));
  const marker = world({ entities: [entity('red', 'target', -0.875, 0.5, { collidable: false })] });
  assert.deepEqual(marker.planApproach('red', { maxDistance: 0, maxNodes: 0 }).waypoints, []);
  assert.equal(marker.nearAndFacing('red', { maxDistance: 0, angleTolerance: Math.PI }), true);
  assert.equal(marker.nearAndFacing('red', { maxDistance: 0, angleTolerance: 0.08 }), false);
});

test('direct routes and initial arrival cost zero grid expansions; invalid budgets and touch-only solid goals fail', () => {
  const scene = world();
  const direct = scene.planApproach('red', { maxNodes: 0 });
  assert.equal(direct.status, 'ready');
  assert.equal(direct.expanded_nodes, 0);
  assert.equal(scene.planApproach('red', { maxDistance: 0 }).status, 'blocked');
  for (const options of [{ maxDistance: -1 }, { maxDistance: Infinity }, { maxNodes: 1.5 }, { maxNodes: 2049 }]) {
    assert.throws(() => scene.planApproach('red', options));
  }
  const beyondRoot = world({ entities: [entity('red', 'target', 1.58, 0.5, { collidable: false })] });
  const edge = beyondRoot.planApproach('red', { maxDistance: 0.2, maxNodes: 0 });
  assert.equal(edge.status, 'ready');
  assert.equal(edge.expanded_nodes, 0);
  assert.deepEqual(edge.waypoints, [{ x: 1.25, z: 0.5 }]);
});
