import test from 'node:test';
import assert from 'node:assert/strict';
import { Group } from '../vendor/three/three.module.min.js';
import { CompanionSceneWorld } from '../companion-scene-world.js';
import { CompanionSceneController, SCENE_STEP_VERSION } from '../companion-scene-controller.js';

const identity = { namespace: 'simulator', learner_id: 'fixture-child', learner_epoch: 1, session_id: 'session-1', generation: 3 };
const makeTarget = (x, z) => ({ id: 'block', kind: 'target', x, z, halfX: 0.07, halfZ: 0.07, height: 0.16,
  collidable: true, interactions: ['approach_entity', 'face_entity'] });
const wall = (x, z, halfX, halfZ) => ({ id: 'wall', kind: 'obstacle', x, z, halfX, halfZ, height: 0.16, collidable: true, interactions: [] });
const grant = goal => ({ status: 'granted', version: SCENE_STEP_VERSION, goal, execution_id: 'execution.' + goal.step_id, deadline_ms: goal.deadline_ms });
const ack = ({ goal, execution_id }) => ({ status: 'accepted', task_id: goal.task_id, step_id: goal.step_id, execution_id });
function deferred() {
  let resolve, reject;
  const promise = new Promise((a, b) => { resolve = a; reject = b; });
  return { promise, resolve, reject };
}
const settle = () => new Promise(resolve => setImmediate(resolve));

function harness({ robot = { x: -0.8, z: 0.35, yaw: 0 }, target = makeTarget(0.8, 0.35),
  footprint = { radius: 0.12, source: 'synthetic_test' }, obstacles = [], overrides = {}, limits, onState } = {}) {
  const world = new CompanionSceneWorld({ runtimeId: 'r-test', robot, footprint, entities: [target, ...obstacles] });
  const root = new Group(), meshParent = new Group();
  meshParent.add(root);
  root.position.set(robot.x, 0, robot.z); root.rotation.y = robot.yaw;
  const writes = [], released = [], reports = [], cancels = [], authorizations = [];
  const clock = { now: 1000, current: true, generation: 3 };
  const rootPort = {
    isCurrent: () => clock.current && root.parent === meshParent,
    read: () => ({ x: root.position.x, y: root.position.y, z: root.position.z, yaw: root.rotation.y }),
    apply: pose => { root.position.set(pose.x, pose.y, pose.z); root.rotation.y = pose.yaw; writes.push({ ...pose }); },
    release: reason => released.push(reason),
  };
  const authority = { authorize: goal => { authorizations.push(goal); return grant(goal); },
    isCurrent: (goal, granted) => goal.generation === clock.generation && granted?.goal?.step_id === goal.step_id,
    report: report => { reports.push(report); return ack(report); },
    cancel: tuple => { cancels.push(tuple); return { status: 'accepted', task_id: tuple.task_id, step_id: tuple.step_id, execution_id: tuple.execution_id }; },
    ...overrides };
  const controller = new CompanionSceneController({ world, rootPort, clock: () => clock.now, authority, limits, onState });
  const goal = (id = 'step-1', kind = 'approach_entity') => {
    const scene = world.snapshot();
    return { task_id: 'task', step_id: id, activity_scope: 'lesson-a', expected_identity: { ...identity, generation: clock.generation },
      generation: clock.generation, kind, target_id: target.id, deadline_ms: clock.now + 15000,
      dependencies: { runtime_id: scene.runtime_id, target_id: target.id,
        target_revision: scene.entities.find(e => e.id === target.id).revision, collision_revision: scene.collision_revision } };
  };
  const advance = ms => controller.advance(clock.now += ms);
  const run = (cadence = [1000 / 60]) => {
    let r = controller.snapshot();
    for (let i = 0; i < 1350 && r.status === 'running'; i++) r = advance(cadence[i % cadence.length]);
    return r;
  };
  return { clock, world, root, rootPort, meshParent, authority, controller, goal, advance, run, writes, released, reports, cancels, authorizations };
}

test('approach and face are separately authorized, read the live Three root, and have deterministic 12/60 Hz effects', () => {
  const ends = [];
  for (const cadence of [[1000 / 60], [1000 / 12], [21, 61, 53, 73]]) {
    const h = harness(), approach = h.goal();
    assert.equal(h.controller.start(approach).status, 'running');
    const arrival = h.run(cadence);
    assert.equal(arrival.status, 'completed', JSON.stringify(arrival));
    assert.equal(arrival.confirmation, 'accepted');
    assert.deepEqual(arrival.evidence.robot, h.rootPort.read());
    assert.equal(arrival.evidence.source, 'actual_root_readback');
    assert.equal(arrival.evidence.tick, h.world.snapshot().tick);
    assert.ok(h.world.nearAndFacing('block', { maxDistance: 0.12, angleTolerance: Math.PI }));
    let old = { x: -0.8, y: 0, z: 0.35, yaw: 0 };
    for (const next of h.writes) {
      assert.ok(Math.hypot(next.x - old.x, next.z - old.z) <= 0.5 / 60 + 1e-14);
      assert.ok(Math.abs(next.yaw - old.yaw) <= 2 / 60 + 1e-14);
      assert.ok(h.world.canTravel(old, next));
      old = next;
    }
    h.world.moveEntity('block', { x: 0.8, z: 1.2 });
    const facing = h.goal('step-2', 'face_entity');
    assert.equal(h.controller.start(facing).status, 'running');
    const result = h.run(cadence);
    assert.equal(result.status, 'completed');
    assert.equal(h.root.position.x, arrival.evidence.robot.x);
    assert.equal(h.root.position.z, arrival.evidence.robot.z);
    assert.ok(result.evidence.heading_error_rad <= 0.08);
    assert.deepEqual(h.controller.query('task', 'step-1'), arrival);
    assert.deepEqual(h.controller.query('task'), result);
    assert.equal(h.authorizations.length, 2);
    assert.equal(h.reports.length, 2);
    ends.push(result.evidence.robot);
  }
  assert.deepEqual(ends[0], ends[1]);
  assert.deepEqual(ends[0], ends[2]);
});

test('strict goal, explicit authority, bounded budgets and exact five-field identity are required', () => {
  const h = harness();
  const missing = new CompanionSceneController({ world: h.world, rootPort: h.rootPort, clock: () => h.clock.now });
  assert.equal(missing.start(h.goal()).reason, 'authority_unavailable');
  assert.equal(h.controller.start({ ...h.goal(), version: 'candidate' }).reason, 'invalid_goal');
  assert.equal(h.controller.start({ ...h.goal(), kind: 'wave' }).reason, 'invalid_goal');
  assert.equal(h.controller.start({ ...h.goal(), expected_identity: { ...identity, activity_id: 'extra' } }).reason, 'invalid_goal');
  assert.equal(h.controller.start({ ...h.goal(), generation: 4 }).reason, 'invalid_goal');
  assert.equal(h.controller.start({ ...h.goal(), max_distance: Infinity }).reason, 'invalid_goal');
  assert.equal(h.controller.start({ ...h.goal(), deadline_ms: h.clock.now }).reason, 'deadline_expired');
  assert.throws(() => new CompanionSceneController({ limits: { speed: 10 } }), RangeError);
  assert.equal(h.authorizations.length, 0);
  assert.equal(h.world.snapshot().tick, 0);
});

test('malformed and cross-identity grants cannot write a root or acquire the world', () => {
  for (const bad of [
    () => ({ status: 'denied' }), () => true, g => ({ ...grant(g), extra: true }),
    g => ({ ...grant(g), version: 'b_renderer_v1' }), g => ({ ...grant(g), deadline_ms: g.deadline_ms + 10 }),
    g => ({ ...grant(g), goal: { ...g, activity_scope: 'another-activity' } }),
    g => ({ ...grant(g), goal: { ...g, expected_identity: { ...g.expected_identity, learner_epoch: 2 } } }),
    g => ({ ...grant(g), goal: { ...g, target_id: 'other' } }),
  ]) {
    const h = harness({ overrides: { authorize: bad } });
    assert.equal(h.controller.start(h.goal()).status, 'rejected');
    assert.equal(h.writes.length, 0);
    assert.equal(h.released.length, 0);
    assert.ok(h.world.acquireAdvancer({ backend: 'kinematic', instanceId: 'other' }));
  }
});

test('a second backend cannot advance the same world and an unsuccessful acquisition does not release the incumbent', () => {
  const h = harness();
  const external = h.world.acquireAdvancer({ backend: 'physical', instanceId: 'external' });
  const token = external ?? h.world.acquireAdvancer({ backend: 'kinematic', instanceId: 'external' });
  assert.ok(token);
  assert.equal(h.controller.start(h.goal()).reason, 'advancer_busy');
  assert.equal(h.released.length, 0);
  assert.equal(h.world.acquireAdvancer({ backend: 'kinematic', instanceId: 'third' }), null);
  assert.equal(h.world.releaseAdvancer(token), true);
  assert.equal(h.controller.start(h.goal('fresh')).status, 'running');
});

test('same step replays its original outcome; changed contents or a different task under that ID cannot reuse it', () => {
  const h = harness(), g = h.goal();
  h.controller.start(g);
  h.advance(50);
  assert.equal(h.controller.start(structuredClone(g)).status, 'running');
  assert.equal(h.controller.start({ ...g, max_distance: 0.05 }).reason, 'step_id_conflict');
  assert.equal(h.controller.start({ ...g, task_id: 'other-task' }).reason, 'step_id_conflict');
  const completed = h.run();
  const tick = h.world.snapshot().tick;
  assert.deepEqual(h.controller.start(g), completed);
  assert.equal(h.authorizations.length, 1);
  assert.equal(h.world.snapshot().tick, tick);
  assert.equal(h.reports.length, 1);
  completed.evidence.robot.x = 42;
  assert.notEqual(h.controller.query('task').evidence.robot.x, 42);
});

test('target motion or deletion interrupts a turn at the original revision, a fresh step follows the new target', () => {
  for (const remove of [false, true]) {
    const h = harness();
    const old = h.goal('face-old', 'face_entity');
    h.controller.start(old);
    h.advance(100);
    const before = h.rootPort.read(), tick = h.world.snapshot().tick;
    if (remove) h.world.removeEntity('block'); else h.world.moveEntity('block', { x: -0.8, z: 1.3 });
    assert.equal(h.advance(40).reason, remove ? 'target_missing' : 'target_changed');
    assert.equal(h.world.snapshot().tick, tick);
    assert.deepEqual(h.rootPort.read(), before);
    assert.equal(h.controller.start(old).status, 'interrupted');
    if (!remove) {
      const next = h.goal('face-new', 'face_entity');
      assert.equal(h.controller.start(next).status, 'running');
      const result = h.run();
      assert.equal(result.status, 'completed');
      assert.equal(result.evidence.target.z, 1.3);
      assert.ok(Math.abs(result.evidence.robot.yaw) <= 0.08);
    }
  }
});

test('actual neutral-foot envelope permits a real detour and a closed corridor yields an explicit bounded result', () => {
  for (const blocked of [false, true]) {
    const h = harness({ robot: { x: -1.2, z: 0.55, yaw: 0 }, target: makeTarget(1.2, 0.55),
      footprint: { radius: 1.0135693293413723, source: 'measured_neutral_low_mesh_plus_margin', maxObstacleHeight: 0.5 },
      obstacles: [wall(0, blocked ? 0.85 : -0.15, 0.08, 0.08)] });
    const start = h.controller.start(h.goal());
    const result = h.run();
    assert.equal(result.status, blocked ? 'blocked' : 'completed', JSON.stringify(result));
    if (blocked) {
      assert.equal(start.reason, 'blocked');
      assert.equal(h.writes.length, 0);
    } else {
      assert.ok(Math.max(...h.writes.map(p => p.z)) > 0.94);
      assert.equal(h.world.snapshot().robot.radius, 1.0135693293413723);
      const end = h.rootPort.read();
      assert.ok(h.world.nearAndFacing('block', { maxDistance: 0.12, angleTolerance: Math.PI }));
      assert.ok(Math.hypot(end.x - 1.2, end.z - 0.55) > 1, 'clearance is measured outside the feet');
    }
  }
});

test('adding a blocker interrupts before the next write; unrelated decoration does not retire the route', () => {
  const h = harness();
  h.controller.start(h.goal()); h.advance(60);
  h.world.upsertEntity({ ...wall(0.1, 0.8, 0.03, 0.03), id: 'curtain', kind: 'decoration', collidable: false });
  assert.equal(h.advance(60).status, 'running');
  const prior = h.rootPort.read();
  h.world.upsertEntity(wall(0, 0.55, 0.15, 1.2));
  assert.equal(h.advance(50).reason, 'collision_changed');
  assert.deepEqual(h.rootPort.read(), prior);
  assert.equal(h.controller.start(h.goal('after-wall')).status, 'blocked');
});

test('mismatched starting roots, rejected writes and partially effective writes cannot report arrival', () => {
  for (const mode of ['start', 'ignore', 'offset', 'throw']) {
    const h = harness();
    const original = h.rootPort.apply;
    if (mode === 'start') h.root.position.x += 0.05;
    else h.rootPort.apply = p => {
      if (mode === 'ignore') return false;
      if (p.yaw === 0) return original(p);
      original({ ...p, x: p.x + 0.001 });
      if (mode === 'throw') throw new Error('device write failed');
    };
    h.controller.start(h.goal()); h.advance(20);
    assert.equal(h.controller.snapshot().status, 'interrupted');
    if (mode !== 'start') assert.deepEqual(h.rootPort.read(), { x: -0.8, y: 0, z: 0.35, yaw: 0 });
    assert.equal(h.world.snapshot().tick, 0);
    assert.ok(h.reports.every(r => r.outcome !== 'completed'));
  }
});

test('frame gaps, reduced visibility, owner loss and generation changes stop immediately without catch-up', () => {
  for (const mode of ['frame_gap', 'hidden', 'owner_lost', 'authorization_retired', 'deadline_expired']) {
    const h = harness(), g = h.goal();
    if (mode === 'deadline_expired') g.deadline_ms = h.clock.now + 70;
    h.controller.start(g); h.advance(50);
    const before = h.rootPort.read(), oldTick = h.world.snapshot().tick;
    if (mode === 'frame_gap') h.advance(251);
    if (mode === 'hidden') h.controller.pause('hidden');
    if (mode === 'owner_lost') { h.clock.current = false; h.advance(20); }
    if (mode === 'authorization_retired') { h.clock.generation++; h.advance(20); }
    if (mode === 'deadline_expired') h.advance(21);
    assert.equal(h.controller.snapshot().reason, mode);
    h.clock.current = true; h.advance(50);
    assert.deepEqual(h.rootPort.read(), before);
    assert.equal(h.world.snapshot().tick, oldTick);
    assert.equal(h.released.length, 1);
    assert.equal(h.cancels.length, 1);
    assert.equal(h.controller.start(g).local_outcome === 'completed', false);
  }
});

test('catch-up and iterations are bounded independently from the real user deadline', () => {
  const h = harness({ limits: { maxCatchUp: 2, maxIterations: 3 } });
  h.controller.start(h.goal());
  assert.equal(h.advance(240).iterations, 2);
  assert.equal(h.writes.length, 2);
  assert.equal(h.advance(0).iterations, 2);
  const final = h.advance(40);
  assert.equal(final.reason, 'iteration_budget');
  assert.equal(final.status, 'blocked');
  assert.equal(h.writes.length, 3);
});

test('late cancelled grants and their cancel ACK cannot obtain a lease or change a successor', async () => {
  const late = deferred(), cancelled = deferred(), cancels = [];
  const h = harness({ overrides: { authorize: goal => goal.step_id === 'old' ? late.promise : grant(goal),
    cancel: tuple => { cancels.push(tuple); return cancelled.promise; } } });
  const old = h.goal('old'), fresh = h.goal('new');
  assert.equal(h.controller.start(old).status, 'authorizing');
  assert.equal(h.controller.start(fresh).status, 'running');
  h.advance(40);
  const writes = h.writes.length;
  late.resolve(grant(old)); await settle();
  assert.equal(h.writes.length, writes);
  assert.equal(h.controller.query('task', 'old').status, 'cancelled');
  assert.deepEqual(cancels.map(c => c.execution_id), ['execution.old']);
  cancelled.resolve({ status: 'accepted', task_id: 'task', step_id: 'old', execution_id: 'execution.old' }); await settle();
  assert.equal(h.controller.snapshot().goal.step_id, 'new');
  assert.equal(h.controller.query('task', 'old').cancel_confirmation, 'accepted');
  assert.equal(h.controller.snapshot().status, 'running');
});

test('lost authorization and lost or mismatched result remain unknown, with no repeat execution', async () => {
  const h = harness({ overrides: { authorize: () => Promise.reject(new Error('lost')) } });
  const first = h.goal();
  h.controller.start(first); await settle();
  assert.equal(h.controller.start(first).status, 'unknown');
  assert.equal(h.writes.length, 0);
  for (const report of [undefined, () => Promise.reject(new Error('lost')),
    r => ({ ...ack(r), step_id: 'other' }), r => ({ ...ack(r), extra: true })]) {
    const g = harness({ overrides: { report } });
    const task = g.goal('original');
    g.controller.start(task); g.run(); await settle();
    const result = g.controller.snapshot();
    assert.equal(result.status, 'unknown');
    assert.equal(result.local_outcome, 'completed');
    assert.equal(result.confirmation, 'unknown');
    const count = g.writes.length;
    assert.deepEqual(g.controller.start(task), result);
    assert.equal(g.writes.length, count);
  }
});

test('target changes while the final actual draw is awaiting report; stale ACK cannot certify the previous target', async () => {
  const hold = deferred(); let oldReport;
  const h = harness({ overrides: { report: r => { oldReport = r; return hold.promise; } } });
  h.controller.start(h.goal()); assert.equal(h.run().status, 'reporting');
  const tick = h.world.snapshot().tick;
  h.world.moveEntity('block', { x: 0.8, z: 0.95 });
  hold.resolve(ack(oldReport)); await settle();
  assert.equal(h.controller.snapshot().status, 'unknown');
  assert.equal(h.controller.snapshot().reason, 'target_changed');
  assert.equal(h.world.snapshot().tick, tick);
  assert.equal(h.released.length, 1);
});

test('cancelling a pending report releases without waiting; stale results and late cancel errors neither move nor overwrite', async () => {
  const hold = deferred(), stop = deferred(); let originalReport;
  const h = harness({ overrides: {
    report: r => { if (r.goal.step_id === 'first') { originalReport = r; return hold.promise; } return ack(r); },
    cancel: () => stop.promise } });
  h.controller.start(h.goal('first')); assert.equal(h.run().status, 'reporting');
  assert.equal(h.controller.cancel().status, 'unknown');
  h.clock.generation++;
  assert.equal(h.controller.start(h.goal('fresh')).status, 'running');
  hold.resolve(ack(originalReport)); stop.reject(new Error('cancel response dropped')); await settle();
  assert.equal(h.controller.snapshot().goal.step_id, 'fresh');
  assert.equal(h.controller.snapshot().status, 'running');
  assert.equal(h.controller.query('task', 'first').cancel_confirmation, 'unknown');
  assert.equal(h.controller.query('task', 'first').confirmation, 'unknown');
});

test('synchronous state-listener cancellation and disposal precede any authorization or root write', () => {
  let controller;
  const h = harness({ onState: state => { if (state.status === 'authorizing') controller.dispose(); } });
  controller = h.controller;
  assert.equal(controller.start(h.goal()).status, 'cancelled');
  assert.equal(h.authorizations.length, 0);
  assert.equal(h.writes.length, 0);
  assert.equal(controller.start(h.goal('later')).reason, 'disposed');
});

test('a reporting listener can move the target before transport; no stale completed payload is sent', () => {
  let h;
  h = harness({ onState: state => {
    if (state.status === 'reporting') h.world.moveEntity('block', { x: 0.8, z: 0.95 });
  } });
  h.controller.start(h.goal());
  const result = h.run();
  assert.equal(result.status, 'unknown');
  assert.equal(result.reason, 'target_changed');
  assert.equal(h.reports.length, 0);
});

test('a root getter retiring this step inside an ACK cannot confirm that retired record', async () => {
  let payload, retire = false;
  const hold = deferred();
  const h = harness({ overrides: { report: r => { payload = r; return hold.promise; } } });
  const read = h.rootPort.read;
  h.rootPort.read = () => {
    const p = read();
    if (retire) { retire = false; h.controller.cancel('stop'); }
    return p;
  };
  h.controller.start(h.goal()); assert.equal(h.run().status, 'reporting');
  retire = true; hold.resolve(ack(payload)); await settle();
  const result = h.controller.query('task');
  assert.equal(result.status, 'unknown');
  assert.equal(result.confirmation, 'unknown');
});

test('synchronous stop within a partially applied step restores its last verified root before giving up the token', () => {
  const h = harness(), write = h.rootPort.apply;
  let stop = true;
  h.rootPort.apply = p => { write(p); if (stop) { stop = false; h.controller.cancel('stop'); } };
  h.controller.start(h.goal());
  const old = h.rootPort.read();
  const result = h.advance(25);
  assert.equal(result.status, 'cancelled');
  assert.deepEqual(h.rootPort.read(), old);
  assert.equal(h.world.snapshot().tick, 0);
  const count = h.writes.length;
  h.advance(200);
  assert.equal(h.writes.length, count);
  assert.equal(h.released.length, 1);
});

test('stale dependencies and a late or expired grant cause no new write or successful receipt', async () => {
  const auth = deferred(), h = harness({ overrides: { authorize: () => auth.promise } });
  const old = h.goal();
  h.world.moveEntity('block', { x: 0.8, z: 0.9 });
  assert.equal(h.controller.start(old).reason, 'target_changed');
  const g = h.goal('short'); g.deadline_ms = h.clock.now + 25;
  assert.equal(h.controller.start(g).status, 'authorizing');
  h.clock.now += 26;
  auth.resolve(grant(g)); await settle();
  assert.equal(h.controller.snapshot().reason, 'deadline_expired');
  assert.equal(h.writes.length, 0);
  assert.equal(h.cancels[0].execution_id, 'execution.short');
});

test('an ACK following a foreground gap without intervening advance keeps local observation and remote outcome separate', async () => {
  const hold = deferred(); let payload;
  const h = harness({ overrides: { report: r => { payload = r; return hold.promise; } } });
  h.controller.start(h.goal()); assert.equal(h.run().status, 'reporting');
  h.clock.now += 251;
  hold.resolve(ack(payload)); await settle();
  assert.equal(h.controller.snapshot().local_outcome, 'completed');
  assert.equal(h.controller.snapshot().status, 'unknown');
  assert.equal(h.controller.snapshot().reason, 'frame_gap');
});

test('time spent inside a synchronous root read or write belongs to the same 250 ms frame', () => {
  for (const port of ['read', 'apply']) {
    const h = harness();
    h.controller.start(h.goal());
    const before = h.rootPort.read(), original = h.rootPort[port];
    let stall = true;
    h.rootPort[port] = (...args) => {
      const result = original(...args);
      if (stall) { stall = false; h.clock.now += 71; }
      return result;
    };
    // 180 ms between RAF calls and another 71 ms inside the adapter.
    const stopped = h.advance(180);
    assert.equal(stopped.reason, 'frame_gap', port);
    assert.equal(stopped.status, 'paused');
    assert.equal(h.world.snapshot().tick, 0);
    assert.deepEqual(h.rootPort.read(), before);
    assert.equal(h.writes.length, port === 'read' ? 0 : 2, 'only a provisional write needs rollback');
    assert.deepEqual(stopped.stopped_at.robot, before);
    assert.equal(h.cancels.length, 1);
  }
});

test('a final root read that outlives the frame or loses its owner during the ACK stays unknown', async () => {
  for (const reason of ['frame_gap', 'owner_lost', 'deadline_expired']) {
    const hold = deferred();
    let payload;
    const h = harness({ overrides: { report: result => { payload = result; return hold.promise; } } });
    const goal = h.goal();
    h.controller.start(goal);
    assert.equal(h.run().status, 'reporting');
    const read = h.rootPort.read;
    h.rootPort.read = () => {
      const pose = read();
      if (reason === 'frame_gap') h.clock.now += 251;
      else if (reason === 'owner_lost') h.clock.current = false;
      else h.clock.now = goal.deadline_ms;
      return pose;
    };
    hold.resolve(ack(payload));
    await settle();
    const state = h.controller.snapshot();
    assert.equal(state.status, 'unknown', reason);
    assert.equal(state.reason, reason);
    assert.equal(state.local_outcome, 'completed');
    assert.equal(state.confirmation, 'unknown');
  }
});

test('a final legal turn at the iteration limit is verified and canonical 180 degrees survives world and root readback', () => {
  const h = harness({ robot: { x: 0, z: 0.9, yaw: Math.PI - 0.02 }, target: makeTarget(0, -0.1), limits: { maxIterations: 1 } });
  h.controller.start({ ...h.goal('face', 'face_entity'), angle_tolerance: 0 });
  assert.equal(h.run().status, 'completed');
  assert.equal(h.controller.snapshot().iterations, 1);
  assert.equal(h.rootPort.read().yaw, Math.PI);
  assert.equal(h.world.snapshot().robot.yaw, Math.PI);
});

test('a never-resolving grant expires as unknown with no repeated grant or movement', () => {
  const hold = deferred(); let calls = 0;
  const h = harness({ overrides: { authorize: () => { calls++; return hold.promise; } } });
  const g = h.goal(); g.deadline_ms = h.clock.now + 80;
  h.controller.start(g);
  assert.equal(h.advance(80).status, 'unknown');
  assert.equal(h.controller.start(g).confirmation, 'unknown');
  assert.equal(calls, 1);
  assert.equal(h.writes.length, 0);
});

test('a non-boolean owner port or an observer exception cannot authorize an otherwise matching step', () => {
  const h = harness();
  h.rootPort.isCurrent = () => Promise.resolve(true);
  assert.equal(h.controller.start(h.goal()).reason, 'owner_lost');
  assert.equal(h.writes.length, 0);
  const broken = harness({ onState: () => { throw new Error('observer'); } });
  assert.equal(broken.controller.start(broken.goal()).reason, 'state_listener_failed');
  assert.equal(broken.authorizations.length, 0);
});

test('approaching a coincident noncolliding marker can succeed while facing that marker has no defined heading', () => {
  const h = harness({ target: { ...makeTarget(-0.8, 0.35), collidable: false } });
  h.controller.start(h.goal()); const arrival = h.run();
  assert.equal(arrival.status, 'completed');
  assert.equal(arrival.evidence.heading_error_rad, null);
  assert.equal(h.writes.length, 0);
  h.controller.start(h.goal('face-marker', 'face_entity'));
  assert.equal(h.run().reason, 'undefined_heading');
  assert.equal(h.writes.length, 0);
});
