// CPU integration against production Three.js scene objects. The renderer
// sink can hold or complete an individual fake fence. No GPU/Core is contacted.
import test from 'node:test';
import assert from 'node:assert/strict';
import * as THREE from '../vendor/three/three.module.min.js';
import { CompanionSceneHost, hide, mount } from './fixtures/companion-scene-host-harness.mjs';
const { CompanionRoomGeometry } = await import('../home-environment.js');

const identity = Object.freeze({ namespace: 'simulator', learner_id: 'child', learner_epoch: 1, session_id: 'room', generation: 2 });
const initialPose = { x: -1.2, z: 0.55, yaw: 0 };
const target = { id: 'red', kind: 'target', x: 1.2, z: 0.55, halfX: 0.06, halfZ: 0.06, height: 0.25,
  collidable: true, interactions: ['approach_entity', 'face_entity'] };
const tickPromises = () => new Promise(resolve => setImmediate(resolve));
const grant = goal => ({ status: 'granted', version: 'b_scene_step_local_v1', goal, execution_id: 'execution.' + goal.step_id, deadline_ms: goal.deadline_ms });
const ack = (goal, executionId) => ({ status: 'accepted', task_id: goal.task_id, step_id: goal.step_id, execution_id: executionId });

function createHost(t, h, { authorize = grant, onState, onReport, ...options } = {}) {
  const authorized = [], reports = [], cancels = [];
  const authority = {
    authorize: (goal, limits) => { authorized.push(goal); return authorize(goal, limits); },
    isCurrent: (goal, permission) => permission?.execution_id === 'execution.' + goal.step_id,
    report: result => {
      reports.push(result);
      onReport?.(result);
      return ack(result.goal, result.execution_id);
    },
    cancel: tuple => { cancels.push(tuple); return ack(tuple, tuple.execution_id); },
  };
  const host = new CompanionSceneHost({ element: h.robot, runtimeId: 'classroom', initialPose,
    entities: [{ ...target }], clock: () => h.clock.now, decorations: false, onState, authority, ...options });
  t.after(() => host.dispose());
  h.warm();
  const goal = (stepId, kind = 'approach_entity') => {
    const s = host.snapshot().world, t = s.entities.find(e => e.id === 'red');
    return { task_id: 'greet', step_id: stepId, activity_scope: 'lesson', expected_identity: identity, generation: identity.generation,
      kind, target_id: t.id, max_distance: 0.12, deadline_ms: h.clock.now + 14000,
      dependencies: { runtime_id: s.runtime_id, target_id: t.id, target_revision: t.revision, collision_revision: s.collision_revision } };
  };
  return { host, goal, authorized, reports, cancels };
}

function lowLevel(h, callbacks = {}) {
  return h.robot.attachSceneHost({
    owner_id: 'low-level-fixture', initial_pose: initialPose,
    create: () => ({ group: new THREE.Group(), dispose() {} }),
    ...callbacks,
  });
}

function getRoot(robot) {
  const root = robot._scene.getObjectByName('xiaoyu_root');
  assert.ok(root?.isObject3D);
  return root;
}

function checkRoot(h, host) {
  const state = host.snapshot(), root = getRoot(h.robot);
  const pose = { x: root.position.x, y: root.position.y, z: root.position.z, yaw: root.rotation.y };
  assert.deepEqual(state.actual_root, pose);
  assert.deepEqual(state.world.robot, { ...pose, radius: state.world.footprint.radius });
  return state;
}

function c1Owner(robot) {
  const binding = robot.getMotionBinding();
  assert.ok(binding);
  return { owner_version: 'b_motion_owner_v1', owner_id: 'legacy-C1', rig_version: 'xiaoyu_wave_v1',
    contract_version: 'companion_motion_c1_v1', binding: { ...binding, identity } };
}

test('one visible scene, camera and mounted canvas share measured feet and editable semantic meshes', t => {
  const h = mount(t), renderer = h.robot._renderer, stage = h.robot.shadowRoot.querySelector('.stage');
  const scene = h.robot._scene, camera = h.robot._camera, root = getRoot(h.robot);
  const { host } = createHost(t, h);
  const state = checkRoot(h, host);
  assert.ok(scene.isScene && camera.isPerspectiveCamera);
  const group = scene.getObjectByName('companion_semantic_world'), room = scene.getObjectByName('companion_room_geometry');
  const mesh = scene.getObjectByName('scene_entity_red'), rug = scene.getObjectByName('companion_rug');
  assert.equal(root.parent, scene);
  assert.equal(group.parent, scene);
  assert.equal(room.parent, group);
  assert.equal(mesh.parent, group);
  assert.equal(rug.parent, room);
  assert.equal(renderer.lastScene, scene);
  assert.equal(renderer.lastCamera, camera);
  assert.deepEqual(stage.children, [renderer.domElement]);
  assert.equal(h.robot._renderer, renderer);
  assert.deepEqual(state.world.footprint.vertex_count, 25214);
  assert.equal(state.world.footprint.mesh_count, 12);
  assert.equal(state.world.footprint.source, 'actual_three_mesh_projection');
  assert.equal(state.world.footprint.maxObstacleHeight, 0.5);
  assert.ok(Math.abs(state.world.footprint.measured_radius - 1.0035693293413723) < 1e-12);
  assert.equal(state.world.robot.radius, state.world.footprint.measured_radius + 0.01);
  const box = new THREE.Box3().setFromObject(rug);
  assert.deepEqual(state.world.walkable_bounds, { minX: box.min.x, maxX: box.max.x, minZ: box.min.z, maxZ: box.max.z });
  assert.equal(host.moveEntity('red', { x: 1.16, z: 0.8 }), true);
  const edited = host.snapshot().world.entities.find(e => e.id === 'red');
  assert.equal(scene.getObjectByName('scene_entity_red'), mesh);
  assert.deepEqual(mesh.getWorldPosition(new THREE.Vector3()).toArray(), [edited.x, edited.height / 2, edited.z]);
  assert.equal(mesh.userData.entityRevision, edited.revision);
  let meshDisposals = 0;
  mesh.geometry.addEventListener('dispose', () => meshDisposals++);
  mesh.material.addEventListener('dispose', () => meshDisposals++);
  assert.equal(host.removeEntity('red'), true);
  assert.equal(meshDisposals, 2);
  assert.equal(mesh.parent, null);
});

test('scene and legacy C1 cannot co-own the root; denied and late grants leave the successor intact', async t => {
  const h = mount(t);
  let lateResolve;
  const s = createHost(t, h, { authorize: goal => {
    if (goal.step_id === 'late') return new Promise(resolve => { lateResolve = resolve; });
    if (goal.step_id === 'deny') return { status: 'denied' };
    return grant(goal);
  } });
  const oldC1 = c1Owner(h.robot);
  assert.equal(s.host.start(s.goal('deny')).status, 'rejected');
  assert.equal(s.host.snapshot().resources.root_owner, false);
  const late = s.goal('late');
  assert.equal(s.host.start(late).status, 'authorizing');
  assert.equal(h.robot.getMotionBinding(), null);
  assert.equal(h.robot.acquireMotionOwner(oldC1).ok, false);
  assert.equal(h.robot.bindMotion(oldC1.binding).ok, false);
  assert.equal(s.host.stop('explicit_stop').status, 'cancelled');
  const fresh = s.goal('successor');
  assert.equal(s.host.start(fresh).status, 'running');
  const pose = s.host.snapshot().actual_root;
  lateResolve(grant(late));
  await tickPromises();
  assert.deepEqual(s.cancels.map(c => c.execution_id), ['execution.late']);
  assert.equal(s.host.query('greet', fresh.step_id).status, 'running');
  assert.equal(s.host.snapshot().resources.root_owner, true);
  assert.deepEqual(s.host.snapshot().actual_root, pose);
  s.host.stop();
  const c1 = h.robot.acquireMotionOwner(c1Owner(h.robot));
  assert.equal(c1.ok, true);
  assert.equal(s.host.start(s.goal('while-legacy-owns')).reason, 'renderer_not_ready_or_owned');
  assert.deepEqual(s.authorized.map(g => g.step_id), ['deny', 'late', 'successor']);
  assert.equal(h.robot.ownsMotionOwner(c1.token), true);
  assert.equal(h.robot.releaseMotionOwner(c1.token), true);
});

test('only registered teaching props occupy the shared floor while the legacy room retains its visual toys', t => {
  const h = mount(t), legacy = new CompanionRoomGeometry({ renderer: h.robot._renderer, decorations: true });
  t.after(() => legacy.dispose());
  const s = createHost(t, h, { decorations: true });
  const room = h.robot._scene.getObjectByName('companion_room_geometry');
  const floorToys = group => group.children.filter(node => (
    node.position.x === -2.55 && node.position.z === 1.45 || node.position.x === 2.45 && node.position.z === 1.42
  ));
  assert.equal(floorToys(legacy.root).length, 2);
  assert.equal(floorToys(room).length, 0);
  assert.ok(room.getObjectByName('companion_rug'));
  const targetIds = s.host.snapshot().world.entities.map(e => e.id);
  const meshes = h.robot._scene.getObjectByName('companion_semantic_world').children.filter(node => node.userData.entityId);
  assert.deepEqual(meshes.map(node => node.userData.entityId), targetIds);
});

test('inspecting an adjacent low block measures real limbs, preserves every local joint and rejects an externally moved mesh', t => {
  const h = mount(t);
  const s = createHost(t, h, { initialPose: { x: 0.065, z: 0.55, yaw: Math.PI / 2 } });
  const root = getRoot(h.robot), mesh = h.robot._scene.getObjectByName('scene_entity_red');
  const state = s.host.snapshot();
  const transforms = () => {
    const local = [];
    root.traverse(node => local.push([node.uuid, ...node.position.toArray(), ...node.quaternion.toArray(), ...node.scale.toArray()]));
    return local;
  };
  const before = transforms();
  for (const side of ['left', 'right']) {
    const result = s.host.inspectTarget('red', { side, fingerIndex: 1 });
    assert.equal(result.status, 'observed');
    assert.equal(result.executed, false);
    assert.equal(result.source, 'actual_three_scene_geometry');
    assert.equal(result.entity_revision, state.world.entities[0].revision);
    assert.equal(result.reach.status, 'unreachable');
    assert.equal(result.reach.target_id, 'red');
    assert.equal(result.reach.contact_verified, false);
    const index = side === 'left' ? 0 : 1;
    const shoulder = h.robot._characters.robot._arms[index].getWorldPosition(new THREE.Vector3());
    assert.deepEqual(result.reach.shoulder_world, { x: shoulder.x, y: shoulder.y, z: shoulder.z });
    const actualBounds = new THREE.Box3().setFromObject(mesh);
    assert.ok(Math.abs(result.reach.target_distance_lower_bound - actualBounds.distanceToPoint(shoulder)) < 1e-10);
    assert.ok(result.reach.target_distance_lower_bound > result.reach.arm_reach_upper_bound);
    assert.equal(result.pointing.status, 'missed');
  }
  assert.deepEqual(transforms(), before);
  assert.deepEqual(s.host.snapshot(), state);
  assert.equal(s.authorized.length, 0);
  assert.equal(s.reports.length, 0);
  mesh.position.x += 0.05;
  assert.deepEqual(s.host.inspectTarget('red'), { status: 'unsupported', reason: 'entity_mesh_mismatch', executed: false });
  assert.equal(s.host.snapshot().world, state.world);
  assert.equal(s.host.inspectTarget('missing').status, 'target_missing');
});

test('stopping synchronously inside motion-owner-state registration sends no authorization and frees the element', t => {
  const h = mount(t), s = createHost(t, h);
  const listener = event => {
    if (event.detail.contract_version === 'b_scene_step_local_v1' && event.detail.phase === 'registering') {
      h.robot.removeEventListener('motion-owner-state', listener);
      s.host.stop('explicit_stop');
    }
  };
  h.robot.addEventListener('motion-owner-state', listener);
  const initial = s.host.snapshot().world.robot;
  assert.equal(s.host.start(s.goal('stop-in-listener')).status, 'cancelled');
  assert.equal(s.authorized.length, 0);
  assert.equal(s.cancels.length, 0);
  assert.equal(s.host.snapshot().resources.root_owner, false);
  assert.deepEqual(s.host.snapshot().world.robot, initial);
  assert.ok(h.robot.getMotionBinding());
  assert.equal(s.host.start(s.goal('new-intent')).status, 'running');
  assert.equal(s.authorized.length, 1);
});

test('attachment construction rejects reentry, cleans up its own interrupted group and preserves a foreign parent', t => {
  const h = mount(t), oldRoot = getRoot(h.robot), outside = new THREE.Group(), foreign = new THREE.Group();
  outside.add(foreign);
  let foreignDisposals = 0, ownDisposals = 0, nested;
  assert.equal(lowLevel(h, { create: () => ({ group: foreign, dispose: () => { foreignDisposals++; foreign.removeFromParent(); } }) }).ok, false);
  assert.equal(foreign.parent, outside);
  assert.equal(foreignDisposals, 0);
  const draft = new THREE.Group();
  const interrupted = lowLevel(h, { create: () => {
    nested = lowLevel(h);
    h.robot.disconnectedCallback();
    h.robot.connectedCallback();
    return { group: draft, dispose: () => ownDisposals++ };
  } });
  assert.equal(nested.ok, false);
  assert.equal(interrupted.ok, false);
  assert.equal(ownDisposals, 1);
  assert.equal(draft.parent, null);
  assert.notEqual(getRoot(h.robot), oldRoot);
  h.robot._intersectionObserver.callback([{ isIntersecting: true }]);
  const current = lowLevel(h);
  assert.equal(current.ok, true);
  assert.equal(current.isCurrent(), true);
  assert.equal(current.dispose(), true);
});

test('invalid controller limits release installed room resources and permit a new host on the same element', t => {
  const h = mount(t), scene = h.robot._scene;
  let roomsAdded = 0, rugDisposals = 0;
  const originalAdd = scene.add;
  t.mock.method(scene, 'add', function (...objects) {
    for (const object of objects) {
      if (object.name !== 'companion_semantic_world') continue;
      roomsAdded++;
      const rug = object.getObjectByName('companion_rug');
      for (const resource of [rug.geometry, rug.material, rug.material.map]) resource.addEventListener('dispose', () => rugDisposals++);
    }
    return originalAdd.apply(this, objects);
  });
  assert.throws(() => new CompanionSceneHost({ element: h.robot, runtimeId: 'invalid', initialPose, decorations: false, limits: { speed: 2 } }),
    /Invalid scene step limit/);
  assert.equal(roomsAdded, 1);
  assert.equal(rugDisposals, 3);
  assert.equal(scene.getObjectByName('companion_semantic_world'), undefined);
  const fresh = createHost(t, h);
  assert.equal(roomsAdded, 2);
  assert.equal(fresh.host.snapshot().disposed, false);
});

test('synchronous unmount after the group was installed disposes that content exactly once', t => {
  const h = mount(t), scene = h.robot._scene, group = new THREE.Group();
  let retirements = 0, disposals = 0;
  const unmount = () => {
    if (group.parent !== scene) return;
    h.robot.removeEventListener('renderer-readiness', unmount);
    retirements++;
    h.robot.disconnectedCallback();
  };
  h.robot.addEventListener('renderer-readiness', unmount);
  const interrupted = lowLevel(h, { create: () => ({ group, dispose: () => disposals++ }) });
  assert.equal(retirements, 1);
  assert.equal(interrupted.ok, false);
  assert.equal(disposals, 1);
  assert.equal(group.parent, null);
});

test('after a reset, completion of an unrelated sink fence cannot present the previous scene submission', t => {
  const h = mount(t), receipts = [];
  const a = lowLevel(h, { onPresented: receipt => receipts.push(receipt) });
  assert.equal(a.ok, true);
  h.warm();
  const submitted = h.frame(), meter = h.robot._presentation, renderer = h.robot._renderer;
  const staleFence = meter.fence;
  assert.ok(staleFence && renderer.fences.has(staleFence));
  receipts.length = 0;
  meter.reset();
  assert.equal(renderer.fences.has(staleFence), false);
  // The production meter accepts a different submission after reset. No
  // scene draw accompanied it, so its successful poll cannot certify the old one.
  meter.draw(h.clock.now, renderer, true, true, h.clock.now);
  const unrelated = meter.fence;
  assert.ok(unrelated && unrelated !== staleFence);
  h.frame();
  assert.equal(renderer.fences.has(unrelated), false);
  assert.deepEqual(receipts, []);
  const realSubmission = meter.fence;
  h.frame();
  assert.ok(receipts.some(r => r.fence === realSubmission && r.submitted_at_ms > submitted));
});

test('a renderer epoch change retires its Core observation and pending draw even when the actual root stays still', t => {
  const h = mount(t), { host } = createHost(t, h);
  const old = host.coreSnapshot(1), prev = h.robot.getMotionBinding();
  assert.ok(h.robot._presentation.fence);
  assert.equal(h.robot.setMotionProfile('xiaoyu_upper_body_v2'), true);
  assert.ok(h.robot.getMotionBinding().execution_epoch > prev.execution_epoch);
  const step = { observation_seq: old.observation_seq, tick: old.tick, layout_revision: old.layout_revision };
  assert.throws(() => host.coreSnapshot(2), /scene_presentation_required/);
  assert.throws(() => host.watchCoreDependencies('red', () => {}, step), /scene_grant_mismatch/);
  h.frame(16); // Poll the previous epoch's outstanding fence.
  assert.throws(() => host.coreSnapshot(2), /scene_presentation_required/);
  h.frame(100);
  h.frame(16);
  const current = host.coreSnapshot(2);
  assert.deepEqual(current.robot, old.robot);
  assert.equal(current.tick, old.tick);
});

test('Core snapshot freshness is measured from submission even when its fence completes later', t => {
  const h = mount(t), { host } = createHost(t, h);
  const submitted = h.frame(100);
  h.frame(170);
  const draw = host.snapshot().last_presentation;
  assert.equal(draw.submitted_at_ms, submitted);
  assert.equal(draw.completed_at_ms, submitted + 170);
  h.clock.now = submitted + 250;
  host.coreSnapshot(1);
  h.clock.now++;
  assert.throws(() => host.coreSnapshot(2), /scene_presentation_required/);
  h.frame(16);
  assert.equal(host.coreSnapshot(2).observation_seq, 2);
});

test('a hidden, manually transformed or undrawable registered box cannot certify the current world', t => {
  const h = mount(t), { host } = createHost(t, h);
  const mesh = h.robot._scene.getObjectByName('scene_entity_red'), group = mesh.parent;
  const hidden = [
    [group, 'visible', false],
    [mesh.material, 'visible', false],
    [mesh.material, 'colorWrite', false],
    [mesh.layers, 'mask', 0],
    [mesh.geometry.drawRange, 'count', 0],
  ];
  for (const [object, key, value] of hidden) {
    const original = object[key];
    object[key] = value;
    h.frame(100);
    h.frame(100);
    assert.throws(() => host.coreSnapshot(1), /scene_presentation_required/, key);
    object[key] = original;
  }
  for (const object of [mesh, group]) {
    object.updateMatrix();
    object.matrixAutoUpdate = false;
    object.matrix.setPosition(1, 0, 1);
    object.matrixWorldNeedsUpdate = true;
    h.frame(100);
    h.frame(100);
    assert.throws(() => host.coreSnapshot(1), /scene_presentation_required/);
    object.matrixAutoUpdate = true;
  }
  h.frame(100);
  h.frame(100);
  assert.equal(host.coreSnapshot(1).entities[0].entity_id, 'red');
});

test('a non-unit quaternion that shrinks the rendered box, group or robot invalidates its readback', t => {
  const h = mount(t), { host } = createHost(t, h);
  const mesh = h.robot._scene.getObjectByName('scene_entity_red');
  for (const node of [mesh, mesh.parent, getRoot(h.robot)]) {
    const original = node.quaternion.clone();
    node.quaternion.set(0.2, 0, 0, 0);
    node.updateMatrix();
    assert.ok(node.rotation.toArray().slice(0, 3).every(value => value === 0));
    assert.ok(node.matrix.elements[5] < 0.95, 'actual matrix has shrunk despite zero Euler angles and unit scale');
    h.frame(100);
    h.frame(100);
    assert.throws(() => host.coreSnapshot(1), /scene_presentation_required/);
    node.quaternion.copy(original);
  }
  h.frame(100);
  h.frame(100);
  assert.equal(host.coreSnapshot(1).entities[0].entity_id, 'red');
});

test('a grant must name its original observation sequence even if layout and tick still agree', t => {
  const h = mount(t), { host } = createHost(t, h);
  const old = host.coreSnapshot(1);
  const dependencies = { tick: old.tick, layout_revision: old.layout_revision };
  assert.throws(() => host.watchCoreDependencies('red', () => {}, dependencies), /scene_grant_mismatch/);
});

test('a snapshot that fails wire encoding cannot establish a new grant observation', t => {
  const h = mount(t), { host } = createHost(t, h);
  host.coreSnapshot(1);
  host.upsertEntity({ ...target, id: 'local-zone', kind: 'zone', collidable: false, interactions: [] });
  h.frame(100);
  h.frame(100);
  assert.throws(() => host.coreSnapshot(2), /scene_entity_kind/);
  const world = host.snapshot().world;
  assert.throws(() => host.watchCoreDependencies('red', () => {}, { observation_seq: 2, tick: world.tick,
    layout_revision: world.layout_revision }), /scene_grant_mismatch/);
});

test('removing a replaced entity mesh releases its owned geometry and material exactly once', t => {
  const h = mount(t), { host } = createHost(t, h);
  const mesh = h.robot._scene.getObjectByName('scene_entity_red');
  const owned = [mesh.geometry, mesh.material];
  const replacements = [owned[0].clone(), owned[1].clone()];
  const disposed = [];
  for (const item of [...owned, ...replacements]) item.addEventListener('dispose', () => disposed.push(item));
  [mesh.geometry, mesh.material] = replacements;
  host.removeEntity('red');
  host.dispose();
  assert.deepEqual(disposed.map(item => item.uuid), owned.map(item => item.uuid));
  for (const item of replacements) item.dispose();
});

test('a throwing mesh disposal listener still releases the remaining owned meshes and room', t => {
  const h = mount(t), { host } = createHost(t, h, { entities: [target, { ...target,
    id: 'second', kind: 'decoration', collidable: false, interactions: [] }] });
  const scene = h.robot._scene, first = scene.getObjectByName('scene_entity_red'), next = scene.getObjectByName('scene_entity_second');
  const rug = scene.getObjectByName('companion_rug'), releases = [];
  for (const item of [first.geometry,first.material,next.geometry,next.material,rug.geometry]) {
    item.addEventListener('dispose', () => releases.push(item.uuid));
  }
  first.geometry.addEventListener('dispose', () => { throw Error('controlled geometry disposal failure'); });
  host.dispose();
  assert.deepEqual(releases.slice().sort(), [first.geometry,first.material,next.geometry,next.material,rug.geometry].map(r => r.uuid).sort());
  assert.equal(host.snapshot().resources.entity_meshes, 0);
  assert.equal(host.snapshot().cleanup_error, 'controlled geometry disposal failure');
});

test('retirement inside a dependency observer leaves the old scene content disposed', t => {
  const h = mount(t), { host } = createHost(t, h);
  const observed = host.coreSnapshot(1);
  host.watchCoreDependencies('red', () => host.dispose(), observed);
  assert.equal(host.moveEntity('red', { x: 1.16, z: 0.8 }), true);
  const state = host.snapshot();
  assert.equal(state.disposed, true);
  assert.deepEqual(state.resources, { entity_meshes: 0, presentation_timers: 0, root_owner: false });
  assert.equal(h.robot._scene.getObjectByName('companion_semantic_world'), undefined);
});

test('scene.onBeforeRender changing the actual root or root owner invalidates that individual submission', t => {
  const h = mount(t), receipts = [];
  const a = lowLevel(h, { onPresented: receipt => receipts.push(receipt) });
  h.warm();
  const root = getRoot(h.robot);
  let port = a.acquireRoot({ owner_id: 'start', expected_identity: identity });
  assert.ok(port?.isCurrent());
  const scene = h.robot._scene;
  for (const change of ['root', 'owner']) {
    const priorHook = scene.onBeforeRender;
    let calls = 0;
    scene.onBeforeRender = function (...args) {
      priorHook.apply(this, args);
      calls++;
      if (change === 'root') assert.ok(port.apply({ ...a.readRoot(), yaw: root.rotation.y + 0.1 }));
      else {
        assert.ok(port.release('superseded'));
        port = a.acquireRoot({ owner_id: 'another-step', expected_identity: identity });
        assert.ok(port?.isCurrent());
      }
      scene.onBeforeRender = priorHook;
    };
    const invalidTime = h.frame();
    assert.equal(calls, 1);
    const laterTime = h.frame();
    h.frame();
    assert.ok(!receipts.some(r => r.submitted_at_ms === invalidTime));
    assert.ok(receipts.some(r => r.submitted_at_ms === laterTime && port.matchesPresentation(r)));
  }
});

test('real root read-backs and a matching sink fence precede the step report; target edits invalidate handoff', async t => {
  const h = mount(t), renderer = h.robot._renderer;
  let held = false;
  const s = createHost(t, h, { onState: state => {
    if (state.status === 'reporting' && state.local_outcome === 'completed' && !held) {
      held = true;
      renderer.signaled = false;
    }
  } });
  assert.equal(s.host.start(s.goal('approach')).status, 'running');
  let moved = false;
  for (let i = 0; i < 110 && !held; i++) {
    h.frame();
    const state = checkRoot(h, s.host);
    moved ||= state.actual_root.x !== initialPose.x;
  }
  assert.ok(held && moved);
  const waiting = s.host.snapshot();
  assert.equal(waiting.controller.status, 'reporting');
  assert.equal(waiting.resources.presentation_timers, 1);
  h.frame(50);
  await tickPromises();
  assert.equal(s.reports.length, 0);
  renderer.signaled = true;
  h.frame(50);
  await tickPromises();
  const completed = checkRoot(h, s.host);
  assert.equal(completed.controller.status, 'completed');
  assert.equal(s.reports.length, 1);
  const result = s.reports[0];
  assert.equal(result.evidence.tick, completed.world.tick);
  assert.deepEqual(result.evidence.robot, completed.actual_root);
  assert.equal(result.evidence.presentation.source, 'webgl_gpu_completed');
  assert.deepEqual(result.evidence.presentation.robot, completed.actual_root);
  assert.equal(result.evidence.presentation.matches_current_world, true);
  assert.equal(result.evidence.presentation.meshes_match_world, true);
  assert.equal(completed.resources.presentation_timers, 0);
  assert.equal(completed.resources.root_owner, false);
  assert.equal(s.host.gestureHandoff()?.execution_permission, false);
  s.host.moveEntity('red', { x: 1.18, z: 0.6 });
  assert.equal(s.host.gestureHandoff(), null);
  assert.equal(s.host.start(s.goal('face-current', 'face_entity')).status, 'running');
  for (let i = 0; i < 20 && s.host.snapshot().controller.status !== 'completed'; i++) {
    h.frame();
    await tickPromises();
  }
  assert.equal(s.host.snapshot().controller.status, 'completed');
  assert.ok(s.host.gestureHandoff());
  s.host.removeEntity('red');
  assert.equal(s.host.gestureHandoff(), null);
});

test('a target displaced in scene.onBeforeRender cannot certify arrival even when the root and sink fence agree', async t => {
  const h = mount(t), scene = h.robot._scene;
  let edited = false;
  const s = createHost(t, h, { initialPose: { x: 0.065, z: 0.55, yaw: Math.PI / 2 },
    onState: state => {
      if (state.status !== 'reporting' || state.local_outcome !== 'completed' || edited) return;
      const oldHook = scene.onBeforeRender;
      scene.onBeforeRender = function (...args) {
        oldHook.apply(this, args);
        scene.getObjectByName('scene_entity_red').position.z += 0.25;
        scene.onBeforeRender = oldHook;
        edited = true;
      };
    } });
  const goal = s.goal('false-render', 'face_entity');
  goal.deadline_ms = h.clock.now + 450;
  s.host.start(goal);
  h.frame();
  const waiting = checkRoot(h, s.host);
  assert.equal(edited, true);
  assert.equal(waiting.resources.presentation_timers, 1);
  assert.notEqual(scene.getObjectByName('scene_entity_red').position.z, waiting.world.entities[0].z);
  const completedFences = h.robot.getRendererDiagnostics().gpu_completed_draws;
  for (let i = 0; i < 5; i++) {
    h.frame();
    await tickPromises();
  }
  assert.ok(h.robot.getRendererDiagnostics().gpu_completed_draws > completedFences);
  assert.equal(s.reports.length, 0);
  assert.equal(s.host.query('greet', goal.step_id).status, 'unknown');
  assert.equal(s.host.query('greet', goal.step_id).local_outcome, 'completed');
  assert.equal(s.host.snapshot().resources.presentation_timers, 0);
  assert.equal(s.host.gestureHandoff(), null);
});

test('moving the target after the matching fence completes but before the transport continuation prevents a stale report', async t => {
  const h = mount(t), renderer = h.robot._renderer;
  const s = createHost(t, h, { initialPose: { x: 0.065, z: 0.55, yaw: Math.PI / 2 },
    onState: state => {
      if (state.status === 'reporting' && state.local_outcome === 'completed') renderer.signaled = false;
    } });
  assert.equal(s.host.start(s.goal('already-near', 'face_entity')).status, 'running');
  h.frame();
  const waiting = s.host.snapshot();
  assert.equal(waiting.controller.status, 'reporting');
  assert.equal(waiting.resources.presentation_timers, 1);
  renderer.signaled = true;
  h.frame();
  assert.equal(s.host.snapshot().resources.presentation_timers, 0);
  assert.equal(s.reports.length, 0);
  s.host.moveEntity('red', { x: 1.2, z: 0.85 });
  await tickPromises();
  assert.equal(s.reports.length, 0);
  const state = s.host.query('greet', 'already-near');
  assert.equal(state.status, 'unknown');
  assert.equal(state.confirmation, 'unknown');
  assert.equal(s.host.gestureHandoff(), null);
});

test('hiding a presented mount stops the current step; unmount releases room, timer, root, RAF and sink fence', async t => {
  const h = mount(t), renderer = h.robot._renderer;
  const s = createHost(t, h, { onState: state => {
    if (state.status === 'reporting' && state.local_outcome === 'completed') renderer.signaled = false;
  } });
  const group = h.robot._scene.getObjectByName('companion_semantic_world');
  const mesh = group.getObjectByName('scene_entity_red'), rug = group.getObjectByName('companion_rug');
  const disposed = [];
  for (const resource of [mesh.geometry, mesh.material, rug.geometry, rug.material, rug.material.map]) {
    resource.addEventListener('dispose', () => disposed.push(resource));
  }
  s.host.start(s.goal('pause'));
  h.frame();
  const pose = checkRoot(h, s.host).actual_root;
  hide(true);
  const stopped = s.host.snapshot();
  assert.equal(stopped.controller.status, 'paused');
  assert.equal(stopped.resources.root_owner, false);
  assert.equal(h.pendingFrames(), 0);
  h.frame(500);
  assert.deepEqual(s.host.snapshot().actual_root, pose);
  hide(false);
  h.warm();
  assert.deepEqual(s.host.snapshot().actual_root, pose);
  assert.equal(s.authorized.length, 1);
  assert.equal(s.host.start(s.goal('fresh-after-show')).status, 'running');
  for (let i = 0; i < 110 && s.host.snapshot().controller.status === 'running'; i++) h.frame();
  const waiting = s.host.snapshot();
  assert.equal(waiting.controller.status, 'reporting');
  assert.equal(waiting.resources.presentation_timers, 1);
  assert.equal(waiting.resources.root_owner, true);
  assert.equal(renderer.fences.size, 1);
  h.robot.disconnectedCallback();
  await tickPromises();
  const final = s.host.snapshot();
  assert.equal(final.disposed, true);
  assert.equal(final.actual_root, null);
  assert.equal(s.reports.length, 0);
  assert.equal(final.controller.confirmation, 'unknown');
  assert.deepEqual(final.resources, { entity_meshes: 0, presentation_timers: 0, root_owner: false });
  assert.equal(group.parent, null);
  assert.equal(disposed.length, 5);
  assert.equal(new Set(disposed).size, 5);
  assert.equal(h.pendingFrames(), 0);
  assert.equal(renderer.fences.size, 0);
  assert.ok(renderer.disposed && renderer.contextReleased);
  assert.equal(renderer.domElement.parentNode, null);
});

test('Core short translations use the real footprint, exact endpoint and stable C1 mount', async t => {
  const h = mount(t), { host } = createHost(t, h);
  const request = c1Owner(h.robot);
  const bound = h.robot.acquireMotionOwner(request);
  assert.ok(bound.ok);
  const initial = host.coreSnapshot(1);
  const digest = 'a'.repeat(64);
  const step = { step_id: 'core-step-1', kind: 'approach_entity', tick: initial.tick,
    observation_seq: initial.observation_seq, layout_revision: initial.layout_revision, dependency_digest: digest,
    skill: { start: initial.robot, kind: 'approach_entity', target_entity_id: 'red', duration_ms: 500,
      to: { x: initial.robot.x + 0.3, z: initial.robot.z }, dependency_digest: digest } };
  const scope = { identity, ownerToken: bound.token, signal: new AbortController().signal, deadline: h.clock.now + 2500 };
  await assert.rejects(host.executeCoreStep(step, { ...scope, ownerToken: 'different-owner' }), /scene_owner_unavailable/);
  await assert.rejects(host.executeCoreStep({ ...step, skill: { ...step.skill, duration_ms: 399 } }, scope), /scene_step_bounds/);
  const work = host.executeCoreStep(step, scope);
  assert.deepEqual(h.robot.getMotionBinding(), request.binding);
  while (h.clock.now < scope.deadline - 1700) {
    h.frame(100);
    await tickPromises();
  }
  const proof = await work, observed = host.coreSnapshot(2);
  assert.equal(proof.source, 'webgl_gpu_completed');
  assert.equal(proof.meshes_match_world, true);
  assert.equal(proof.robot.yaw, initial.robot.yaw_rad);
  assert.equal(observed.robot.x, step.skill.to.x);
  assert.equal(observed.robot.z, step.skill.to.z);
  assert.equal(observed.robot.yaw_rad, initial.robot.yaw_rad);
  assert.equal(observed.robot.radius, initial.robot.radius);
  assert.equal(observed.robot.radius, host.snapshot().world.footprint.measured_radius + 0.01);
  assert.ok(observed.tick > initial.tick);
  assert.ok(h.robot.ownsMotionOwner(bound.token));
  assert.equal(host.snapshot().resources.root_owner, false);
  assert.deepEqual(h.robot.getMotionBinding(), request.binding);
});

test('retiring a product mount or missing a presentation cannot finish its Core step', async t => {
  const h = mount(t), { host } = createHost(t, h);
  const bound = h.robot.acquireMotionOwner(c1Owner(h.robot));
  const initial = host.coreSnapshot(1), digest = 'b'.repeat(64);
  const skill = { kind: 'face_entity', start: initial.robot, target_entity_id: 'red', duration_ms: 400,
    to_yaw_rad: 1, dependency_digest: digest };
  const step = { step_id: 'turn-1', kind: 'face_entity', tick: initial.tick,
    observation_seq: initial.observation_seq, layout_revision: initial.layout_revision, dependency_digest: digest, skill };
  const job = host.executeCoreStep(step, { identity, ownerToken: bound.token, deadline: h.clock.now + 2450 });
  const stopped = assert.rejects(job);
  h.frame(251);
  await stopped;
  assert.equal(host.snapshot().resources.root_owner, false);
  assert.equal(host.snapshot().world.robot.yaw, initial.robot.yaw_rad);
});

function issuedTranslation(h, host) {
  const bound = h.robot.acquireMotionOwner(c1Owner(h.robot));
  assert.equal(bound.ok, true);
  const s = host.coreSnapshot(1), digest = 'c'.repeat(64);
  const step = { kind: 'approach_entity', step_id: 'granted-translation', tick: s.tick,
    observation_seq: s.observation_seq, layout_revision: s.layout_revision, dependency_digest: digest,
    skill: { kind: 'approach_entity', start: s.robot, target_entity_id: 'red', duration_ms: 500,
      dependency_digest: digest, to: { x: s.robot.x + 0.25, z: s.robot.z } } };
  const run = host.executeCoreStep(step, { identity, ownerToken: bound.token, deadline: h.clock.now + 2500 });
  return { run, step, original: s };
}

test('an independent local request with a matching step ID cannot release the active Core root', async t => {
  const h = mount(t), { host, goal } = createHost(t, h);
  const { run, step } = issuedTranslation(h, host);
  const outcome = run.catch(e => e);
  assert.equal(host.start(goal(step.step_id)).reason, 'scene_owner_busy');
  assert.equal(host.snapshot().resources.root_owner, true);
  for (let i = 0; i < 6; i++) { h.frame(100); await tickPromises(); }
  const proof = await outcome;
  assert.equal(proof.robot.x, step.skill.to.x);
});

test('pausing an executing Core step synchronously freezes the real root', async t => {
  const h = mount(t), { host } = createHost(t, h);
  const { run, original } = issuedTranslation(h, host);
  const outcome = run.then(() => 'completed', e => e.reason);
  h.frame(100);
  const frozen = checkRoot(h, host).actual_root;
  assert.ok(frozen.x > original.robot.x);
  host.pause('input');
  assert.equal(host.snapshot().resources.root_owner, false);
  h.frame(100);
  assert.deepEqual(checkRoot(h, host).actual_root, frozen);
  assert.equal(await outcome, 'input');
});

const post = { id: 'post', kind: 'obstacle', x: 0.55, z: 1.5,
  halfX: 0.025, halfZ: 0.025, height: 0.35, collidable: true, interactions: [] };
for (const [name, edit, reason] of [
  ['target moved', host => host.moveEntity('red', { x: 1.13, z: 0.8 }), 'target_changed'],
  ['target removed', host => host.removeEntity('red'), 'target_missing'],
  ['obstacle moved into corridor', host => host.moveEntity('post', { x: 0, z: 0.85 }), 'collision_changed']
]) {
  test('an executing Core translation stops synchronously after ' + name, async t => {
    const h = mount(t), { host } = createHost(t, h, { entities: [target, post] });
    const { run, original } = issuedTranslation(h, host);
    const stopped = assert.rejects(run, cause => cause.reason === reason);
    h.frame(100);
    const frozen = checkRoot(h, host);
    assert.ok(frozen.actual_root.x > original.robot.x, 'actual root advanced before the edit');
    assert.equal(edit(host), true);
    assert.equal(host.snapshot().resources.root_owner, false, 'the change releases the original step in the same call');
    await stopped;
    h.frame(16);
    assert.deepEqual(checkRoot(h, host).actual_root, frozen.actual_root);
    assert.equal(host.snapshot().world.tick, frozen.world.tick);
  });
}

test('a late completed draw cannot confirm a translation after its target changes during the fence wait', async t => {
  const h = mount(t), { host } = createHost(t, h);
  const { run, step } = issuedTranslation(h, host);
  const stale = run.then(() => null, cause => cause.reason);
  const renderer = h.robot._renderer, render = renderer.render.bind(renderer);
  t.mock.method(renderer, 'render', (...args) => {
    if (checkRoot(h, host).actual_root.x === step.skill.to.x) renderer.signaled = false;
    return render(...args);
  });
  for (let i = 0; i < 16 && checkRoot(h, host).actual_root.x !== step.skill.to.x; i++) {
    h.frame(50);
    await tickPromises();
  }
  assert.equal(checkRoot(h, host).actual_root.x, step.skill.to.x);
  assert.ok(host.snapshot().resources.root_owner);
  assert.ok(host.moveEntity('red', { x: 1.15, z: 0.8 }));
  assert.equal(host.snapshot().resources.root_owner, false);
  h.robot._renderer.signaled = true;
  h.frame(16);
  assert.equal(await stale, 'target_changed');
  assert.equal(host.snapshot().resources.presentation_timers, 0);
});

test('editing a noncollidable decoration preserves the original step and its measured endpoint', async t => {
  const prop = { ...post, id: 'paint', kind: 'decoration', collidable: false };
  const h = mount(t), { host } = createHost(t, h, { entities: [target, prop] });
  const { run, step } = issuedTranslation(h, host);
  h.frame(100);
  const collision = host.snapshot().world.collision_revision;
  assert.equal(host.moveEntity('paint', { x: 0.45, z: 1.4 }), true);
  assert.equal(host.snapshot().world.collision_revision, collision);
  assert.equal(host.snapshot().resources.root_owner, true);
  for (let i = 0; i < 6; i++) { h.frame(100); await tickPromises(); }
  const proof = await run;
  assert.equal(proof.robot.x, step.skill.to.x);
  assert.equal(proof.meshes_match_world, true);
});

test('two independent registered props select opposite arms and bounded six-axis plans without changing live matrices', async t => {
  const { default: fixture } = await import('../../tests/fixtures/scene/pointing_examples_v13.json', { with: { type: 'json' } });
  const { x, z, yaw } = fixture.robot;
  const h = mount(t), { host } = createHost(t, h, { initialPose: { x, z, yaw }, entities: fixture.entities });
  const robot = h.robot, root = getRoot(robot);
  const snapshot = () => {
    const result = [];
    root.traverse(n => result.push([n.uuid, ...n.position.toArray(), ...n.quaternion.toArray(), ...n.scale.toArray()]));
    return result;
  };
  const left = fixture.cases.find(c => c.id === 'left_near'), right = fixture.cases.find(c => c.id === 'right_far');
  const planned = item => host.planPointingCandidate(item.targetId, item);
  assert.equal(planned(left).status, 'unsupported', 'C1 named wave does not advertise the v2 limb axes');
  assert.equal(robot.setMotionProfile(fixture.rig_version), true);
  assert.deepEqual(host.snapshot().world.robot, { ...fixture.robot, radius: fixture.footprint.radius });
  function assertCandidate(item) {
    const before = snapshot(), state = host.snapshot(), result = planned(item);
    assert.deepEqual(snapshot(), before, 'candidate search leaves every live local matrix unchanged');
    assert.deepEqual(host.snapshot(), state, 'planning creates no world tick or root owner');
    assert.equal(result.status, 'candidate_ready', JSON.stringify({ reason: result.reason, solver: result.solver }));
    assert.equal(result.executed, false);
    assert.equal(result.target_id, item.targetId);
    assert.equal(result.target_revision, item.targetRevision);
    assert.equal(result.predicted.source, 'predicted_three_scene_geometry');
    assert.equal(result.predicted.status, 'ray_target');
    assert.equal(result.predicted.first_hit.entity_id, item.targetId);
    assert.ok(result.predicted.hit.distance >= 0.10 && result.predicted.hit.distance <= 8);
    assert.ok(result.solver.evaluations > 0 && result.solver.evaluations <= 1024);
    assert.ok(result.solver.angular_error_rad <= 0.012 && result.solver.perpendicular_error <= 0.012);
    assert.deepEqual(result.plan.root_motion, { kind: 'stay' });
    assert.equal(result.plan.action, null);
    assert.equal(result.plan.plan_id, item.requestId);
    assert.equal(result.plan.keyframes.length, 1);
    const end = result.plan.keyframes[0];
    assert.equal(end.at_ms, result.plan.duration_ms);
    assert.equal(Object.values(end.joints).flatMap(Object.keys).length, 6);
    for (const [joint, axes] of Object.entries(end.joints)) {
      assert.ok(joint.endsWith('_' + item.side), joint);
      for (const [axis, value] of Object.entries(axes)) {
        assert.ok(Math.abs(value - result.start_pose.joints[joint][axis]) <= 75 * end.at_ms / 1000 + 1e-7);
      }
    }
  }
  for (const item of [left, right]) {
    const mesh = robot._scene.getObjectByName('scene_entity_' + item.targetId);
    const prop = fixture.entities.find(e => e.id === item.targetId);
    assert.deepEqual(mesh.position.toArray(), [prop.x, prop.height / 2, prop.z]);
    assert.ok(item.side === 'left' ? mesh.material.color.r > mesh.material.color.b : mesh.material.color.b > mesh.material.color.r);
    assert.equal(host.inspectTarget(item.targetId, item).pointing.status, 'missed', 'prop was fixed before solving');
    assertCandidate(item);
  }
  const conflict = planned({ ...right, requestId: left.requestId });
  assert.equal(conflict.status, 'unsupported');
  assert.equal(conflict.reason, 'pointing_request_conflict');
  assert.equal(conflict.plan, undefined);
  robot._characters.robot._elbows[1].rotation.x = -32 * Math.PI / 180;
  assertCandidate(fixture.cases.find(c => c.id === 'nonzero_elbow'));
  const out = planned({ ...right, maxDistance: 0.12 });
  assert.equal(out.status, 'no_solution');
  assert.equal(out.plan, undefined);
  assert.ok(host.moveEntity(right.targetId, { x: 1.82, z: 1.81 }));
  assert.equal(planned(right).status, 'target_changed');
  assert.ok(host.removeEntity(left.targetId));
  assert.equal(planned(left).status, 'target_missing');
});

test('only an unchanged robot and camera can attest articulation on a completed draw for the current mount', async t => {
  const h = mount(t), draws = [];
  const callbacks = { create: () => ({ group: new THREE.Group(), dispose() {} }), onPresented: d => draws.push(d) };
  const port = lowLevel(h, callbacks);
  assert.equal(port.ok, true);
  t.after(() => port.dispose());
  h.warm();
  const original = port.readArticulation();
  assert.equal(original.version, 'b_scene_articulation_v1');
  assert.equal(original.stamp, h.robot.getSceneArticulationState().stamp);
  assert.ok(draws.some(d => d.articulation?.version === original.version));
  const renderer = h.robot._renderer, render = renderer.render.bind(renderer);
  let perturb, mutationTime;
  t.mock.method(renderer, 'render', (...args) => {
    const value = render(...args);
    if (perturb) { const fn = perturb; perturb = null; mutationTime = h.clock.now; fn(); }
    return value;
  });
  for (const change of [
    () => { h.robot._characters.robot._wrists[1].rotation.z += 0.07; },
    () => { h.robot._camera.position.x += 0.1; },
    () => { h.robot._camera.fov += 2; h.robot._camera.updateProjectionMatrix(); }
  ]) {
    perturb = change; mutationTime = null;
    for (let i = 0; i < 10 && mutationTime === null; i++) { h.frame(32); await tickPromises(); }
    assert.notEqual(mutationTime, null);
    for (let i = 0; i < 8 && !draws.some(d => d.submitted_at_ms === mutationTime); i++) {
      h.frame(32); await tickPromises();
    }
    const draw = draws.find(d => d.submitted_at_ms === mutationTime);
    assert.equal(draw?.source, 'webgl_gpu_completed');
    assert.equal(draw.articulation, null, 'valid GPU completion retains no unverifiable articulation stamp');
  }
  h.robot.disconnectedCallback();
  assert.equal(port.readArticulation(), null);
  h.robot.connectedCallback();
  h.robot._intersectionObserver.callback([{ isIntersecting: true }]);
  h.warm();
  const successor = lowLevel(h, callbacks);
  assert.equal(successor.ok, true);
  t.after(() => successor.dispose());
  const fresh = successor.readArticulation();
  assert.notEqual(fresh.stamp, original.stamp);
  assert.notEqual(fresh.binding.renderer_instance_id, original.binding.renderer_instance_id);
  assert.ok(fresh.mount_generation > original.mount_generation);
});
