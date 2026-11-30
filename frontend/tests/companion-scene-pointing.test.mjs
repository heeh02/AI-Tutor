import assert from 'node:assert/strict';
import test from 'node:test';
import * as THREE from '../vendor/three/three.module.min.js';
import { inspectScenePointing, measureSceneArmReach } from '../companion-scene-pointing.js';

function geometry(kind, color = 0x66aaaa) {
  return new THREE.Mesh(kind, new THREE.MeshLambertMaterial({ color }));
}
function graph({ cameraKind = 'perspective' } = {}) {
  const scene = new THREE.Scene(), robotRoot = new THREE.Group(), shoulder = new THREE.Group();
  const elbow = new THREE.Group(), wrist = new THREE.Group(), hand = new THREE.Group(), finger = new THREE.Group();
  scene.add(robotRoot); robotRoot.add(shoulder); shoulder.add(elbow); elbow.add(wrist); wrist.add(hand); hand.add(finger);
  shoulder.position.set(-0.6, 1, 0); elbow.position.x = 0.3; wrist.position.x = 0.3;
  const tip = geometry(new THREE.SphereGeometry(0.06, 24, 20));
  tip.name = 'distal-cap'; tip.position.x = 0.4; finger.add(tip);
  const target = geometry(new THREE.BoxGeometry(0.3, 0.32, 0.3), 0xaa3344);
  target.name = 'registered-target'; target.userData.entityId = 'block'; target.userData.entityRevision = 7;
  target.position.set(1.4, 1, 0); scene.add(target);
  const camera = cameraKind === 'perspective' ? new THREE.PerspectiveCamera(55, 1.25, 0.1, 12) : new THREE.OrthographicCamera(-2, 2, 1.6, -1.6, 0.1, 12);
  camera.position.set(-2, 2.2, 4); camera.lookAt(0.7, 1, 0); camera.updateProjectionMatrix();
  return { scene, camera, robotRoot, shoulder, elbow, wrist, hand, finger, tip, target, targetId: 'block' };
}
const vec = p => new THREE.Vector3(p.x, p.y, p.z);

for (const cameraKind of ['perspective', 'orthographic']) {
  test(cameraKind + ' camera observes the real cap surface, aimed region and registered target', () => {
    const g = graph({ cameraKind }), e = inspectScenePointing(g);
    assert.equal(e.status, 'ray_target', JSON.stringify(e));
    assert.equal(e.target_revision, 7);
    assert.ok(Math.abs(e.ray.origin.x - 0.46) < 1e-6);
    assert.deepEqual(e.ray.direction, { x: 1, y: 0, z: 0 });
    assert.ok(Math.abs(e.hit.point.x - 1.25) < 1e-6);
    assert.ok(Math.abs(e.hit.distance - 0.79) < 1e-6);
    assert.ok(Math.abs(e.finger_ndc.x) < 1 && Math.abs(e.target_ndc.y) < 1);
  });
}

test('nested scale and yaw are reflected in the world ray, and the same entity moved off that ray is a miss', () => {
  const g = graph();
  const mount = new THREE.Group();
  g.scene.add(mount); mount.add(g.robotRoot, g.target);
  mount.scale.setScalar(1.32); mount.rotation.y = Math.PI / 3; mount.position.set(-0.3, 0.2, 0.5);
  const view = g.camera.position.clone().multiplyScalar(1.32).applyAxisAngle(new THREE.Vector3(0, 1, 0), mount.rotation.y).add(mount.position);
  g.camera.position.copy(view);
  g.camera.lookAt(new THREE.Vector3(0.7, 1, 0).multiplyScalar(1.32).applyAxisAngle(new THREE.Vector3(0, 1, 0), mount.rotation.y).add(mount.position));
  const result = inspectScenePointing(g);
  assert.equal(result.status, 'ray_target', JSON.stringify(result));
  assert.ok(Math.abs(result.ray.direction.x - 0.5) < 1e-12);
  assert.ok(Math.abs(result.ray.direction.z + Math.sqrt(3) / 2) < 1e-12);
  assert.ok(Math.abs(result.hit.distance - 0.79 * 1.32) < 1e-6);
  g.target.position.z += 0.4; g.target.userData.entityRevision++;
  assert.equal(inspectScenePointing(g).status, 'missed');
  assert.equal(inspectScenePointing(g).target_revision, 8);
});

test('a real obstacle on the finger ray obscures the target; a hidden parent and a back obstruction do not', () => {
  const g = graph(), group = new THREE.Group(), obstacle = geometry(new THREE.BoxGeometry(0.12, 0.25, 0.25));
  group.add(obstacle); g.scene.add(group); obstacle.userData.entityId = 'blue-obstacle'; obstacle.position.set(1, 1, 0);
  let q = inspectScenePointing(g);
  assert.equal(q.status, 'occluded');
  assert.equal(q.stage, 'pointing_ray');
  assert.equal(q.obstruction.entity_id, 'blue-obstacle');
  group.visible = false;
  assert.equal(inspectScenePointing(g).status, 'ray_target');
  group.visible = true; obstacle.position.x = 2;
  assert.equal(inspectScenePointing(g).status, 'ray_target');
});

test('the target or the fingertip can independently be hidden from the camera while the finger ray stays clear', () => {
  for (const stage of ['camera_target', 'camera_fingertip']) {
    const g = graph(), initial = inspectScenePointing(g);
    const occluder = geometry(new THREE.SphereGeometry(0.065, 20, 16));
    occluder.name = 'opaque-mask';
    const point = vec(stage === 'camera_target' ? initial.hit.point : initial.ray.origin);
    occluder.position.copy(point).lerp(g.camera.position, 0.23);
    g.scene.add(occluder);
    const blocked = inspectScenePointing(g);
    assert.equal(blocked.status, 'occluded', JSON.stringify(blocked));
    assert.equal(blocked.stage, stage);
    assert.equal(blocked.obstruction.mesh, 'opaque-mask');
  }
});

test('transparent surfaces are uncertain and genuinely invisible surfaces do not occlude', () => {
  const g = graph(), screen = geometry(new THREE.BoxGeometry(0.08, 0.2, 0.2));
  screen.position.set(0.9, 1, 0); screen.material.transparent = true; screen.material.opacity = 0.15; g.scene.add(screen);
  assert.equal(inspectScenePointing(g).status, 'visibility_unconfirmed');
  screen.material.visible = false;
  assert.equal(inspectScenePointing(g).status, 'ray_target');
  screen.material.visible = true; screen.material.opacity = 0; screen.material.depthWrite = false;
  assert.equal(inspectScenePointing(g).status, 'ray_target');
});

test('ambiguous equal-depth meshes and shader-deformed vertices cannot certify the ray', () => {
  const g = graph(), duplicate = g.target.clone();
  duplicate.userData.entityId = 'overlapping-block'; g.scene.add(duplicate);
  assert.equal(inspectScenePointing(g).status, 'visibility_unconfirmed');
  duplicate.position.set(0, 5, 0); duplicate.material = new THREE.MeshLambertMaterial();
  duplicate.material.onBeforeCompile = () => {};
  assert.equal(inspectScenePointing(g).reason, 'deformed_or_custom_geometry');
  duplicate.visible = false;
  assert.equal(inspectScenePointing(g).status, 'ray_target');
  g.target.material.displacementMap = new THREE.Texture();
  assert.equal(measureSceneArmReach(g).reason, 'unmeasurable_geometry');
});

test('unsupported visible primitives and hidden distal extents fail conservatively', () => {
  const g = graph(), sprite = new THREE.Sprite();
  g.scene.add(sprite); assert.equal(inspectScenePointing(g).status, 'unsupported');
  sprite.visible = false; assert.equal(inspectScenePointing(g).status, 'ray_target');
  g.scene.remove(sprite);
  const extra = geometry(new THREE.BoxGeometry(0.3, 0.3, 0.3));
  extra.position.x = 2; extra.visible = false; g.wrist.add(extra);
  assert.equal(measureSceneArmReach(g).status, 'within_reach_bound');
});

test('out-of-frustum, clipped, camera-layer and disabled target cases cannot yield visible pointing evidence', () => {
  const g = graph();
  g.camera.lookAt(-4, 8, 7);
  assert.equal(inspectScenePointing(g).status, 'offscreen');
  g.camera.lookAt(0.7, 1, 0); g.camera.far = 1; g.camera.updateProjectionMatrix();
  assert.equal(inspectScenePointing(g).status, 'offscreen');
  g.camera.far = 12; g.camera.updateProjectionMatrix(); g.target.layers.set(3);
  assert.equal(inspectScenePointing(g).reason, 'camera_layers');
  g.target.visible = false;
  assert.equal(inspectScenePointing(g).reason, 'hidden_geometry');
});

test('only the attached real distal cap and a registered distinct entity are supported', () => {
  const g = graph();
  assert.equal(inspectScenePointing({ ...g, targetId: 'other' }).status, 'unsupported');
  assert.equal(inspectScenePointing({ ...g, tip: new THREE.Mesh() }).status, 'unsupported');
  assert.equal(inspectScenePointing({ ...g, maxDistance: 0.05 }).status, 'missed');
  delete g.target.userData.entityRevision;
  assert.equal(inspectScenePointing(g).status, 'unsupported');
  g.target.userData.entityRevision = 8;
  g.finger.remove(g.tip); g.wrist.add(g.tip);
  assert.equal(inspectScenePointing(g).status, 'unsupported');
});

test('a physical target outside all rigid arm rotations can still be pointed at; proximity alone never verifies contact', () => {
  const g = graph();
  let result = measureSceneArmReach(g);
  assert.equal(result.status, 'unreachable');
  assert.equal(result.contact_verified, false);
  assert.ok(Math.abs(result.arm_reach_upper_bound - 1.06) < 1e-6);
  assert.ok(result.target_distance_lower_bound > result.arm_reach_upper_bound);
  assert.equal(inspectScenePointing(g).status, 'ray_target');
  g.target.position.x = 0.15;
  result = measureSceneArmReach(g);
  assert.equal(result.status, 'within_reach_bound');
  assert.equal(result.contact_verified, false);
});

test('conservative bounds remain valid with nonuniform ancestor scaling and arbitrary elbow rotations', () => {
  const g = graph();
  g.robotRoot.scale.set(0.7, 2.1, 1.2); g.elbow.rotation.z = 1.1; g.wrist.rotation.y = -0.7;
  const result = measureSceneArmReach(g);
  assert.equal(typeof result.arm_reach_upper_bound, 'number');
  const root = vec(result.shoulder_world);
  for (const rot of [-2.6, -1.1, 0, 0.7, 2.3]) {
    g.shoulder.rotation.z = rot; g.finger.rotation.z = rot / 2; g.scene.updateMatrixWorld(true);
    const p = new THREE.Vector3(), attr = g.tip.geometry.attributes.position;
    for (let i = 0; i < attr.count; i++) {
      p.fromBufferAttribute(attr, i).applyMatrix4(g.tip.matrixWorld);
      assert.ok(root.distanceTo(p) <= result.arm_reach_upper_bound + 1e-7);
    }
  }
  g.robotRoot.scale.y = 0;
  assert.equal(measureSceneArmReach(g).status, 'unsupported');
});

test('repeated observations preserve scene membership, geometry, materials and local joint poses', () => {
  const g = graph(), before = [];
  g.scene.traverse(node => before.push([node, node.parent, node.geometry, node.material, node.position.clone(), node.quaternion.clone(), node.scale.clone()]));
  let disposed = 0;
  g.tip.geometry.addEventListener('dispose', () => disposed++);
  g.tip.material.addEventListener('dispose', () => disposed++);
  for (let i = 0; i < 30; i++) { assert.equal(inspectScenePointing(g).status, 'ray_target'); measureSceneArmReach(g); }
  const after = []; g.scene.traverse(node => after.push(node));
  assert.equal(after.length, before.length); assert.equal(disposed, 0);
  for (const [node, parent, geometry, material, pos, quat, scale] of before) {
    assert.equal(node.parent, parent); assert.equal(node.geometry, geometry); assert.equal(node.material, material);
    assert.ok(node.position.equals(pos) && node.quaternion.equals(quat) && node.scale.equals(scale));
  }
});

test('a bounded query rejects an oversized graph before raycasting it', () => {
  const g = graph();
  for (let i = 0; i < 2100; i++) g.scene.add(new THREE.Group());
  assert.equal(inspectScenePointing(g).reason, 'unsupported_scene_or_budget');
  assert.equal(measureSceneArmReach(g).reason, 'unsupported_scene_or_budget');
});
