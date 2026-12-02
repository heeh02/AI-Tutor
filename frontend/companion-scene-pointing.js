// Read-only scene geometry. Candidates operate on detached CPU transforms.
import * as THREE from './vendor/three/three.module.min.js';
import { isMotionId, motionCapabilities, validateMotionPlan, XIAOYU_UPPER_BODY_V2 } from './companion-motion-plan.js';
import { DEG, hasRigidRotation, localDegrees, xiaoyuArmAxes } from './companion-wave-rig.js';

export const SCENE_POINTING_VERSION = 'b_scene_point_readback_v1';
export const SCENE_POINT_CANDIDATE_VERSION = 'b_scene_point_candidate_v1';
const MAX_NODES = 2048;
const MAX_VERTICES = 600000;
const MAX_TRIANGLES = 300000;
const MAX_DEPTH = 64;
const EPS = 1e-7;
const xyz = p => ({ x: p.x, y: p.y, z: p.z });
const finite = p => p && [p.x, p.y, p.z].every(Number.isFinite);
const record = (status, fields = {}) => ({ version: SCENE_POINTING_VERSION, source: 'three_scene_geometry', status, ...fields });

function belongs(node, ancestor) {
  for (let depth = 0; node && depth < MAX_DEPTH; depth++, node = node.parent) if (node === ancestor) return true;
  return false;
}

function validateTarget(scene, root, target, id) {
  return scene?.isScene && root?.isObject3D && target?.isObject3D && root !== target
    && belongs(root, scene) && belongs(target, scene) && !belongs(target, root) && !belongs(root, target)
    && typeof id === 'string' && id.length > 0 && id.length <= 96 && target.userData.entityId === id
    && Number.isSafeInteger(target.userData.entityRevision) && target.userData.entityRevision > 0;
}

// Legacy readbacks accept an unpinned target. A candidate or a recheck of an
// already selected target binds the exact revision, including remove/re-add.
function targetFailure(scene, target, targetId, expected) {
  if (!Number.isSafeInteger(expected) || expected < 1 || !isMotionId(targetId)) return 'unsupported';
  if (!target?.isObject3D || !belongs(target, scene) || target.userData.entityId !== targetId) return 'target_missing';
  return target.userData.entityRevision === expected ? null : 'target_changed';
}

// Bound all traversal before raycasting. Update only world-matrix caches; never
// install geometry, materials, render targets, listeners or a temporary scene.
function sceneMeshes(scene, requireVisible) {
  const stack = [[scene, 0]], meshes = [], visited = new Set();
  let positions = 0, triangles = 0;
  let depth = 0;
  for (let p = scene.parent; p; p = p.parent) if (++depth > MAX_DEPTH || (requireVisible && !p.visible)) return null;
  scene.updateWorldMatrix(true, false);
  while (stack.length) {
    const [n, level] = stack.pop();
    if (visited.has(n) || visited.size >= MAX_NODES || level >= MAX_DEPTH) return null;
    visited.add(n);
    if (requireVisible && !n.visible) continue;
    if (n.isSprite || n.isPoints || n.isLine) return null;
    n.updateWorldMatrix(false, false);
    if (n.isMesh) {
      const attr = n.geometry?.attributes?.position;
      if (!attr || !Number.isSafeInteger(attr.count) || attr.count < 0) return null;
      positions += attr.count;
      triangles += (n.geometry.index?.count ?? attr.count) / 3;
      if (positions > MAX_VERTICES || triangles > MAX_TRIANGLES) return null;
      meshes.push(n);
    }
    if (n.children.length > MAX_NODES - visited.size - stack.length) return null;
    for (const child of n.children) stack.push([child, level + 1]);
  }
  return meshes;
}

function staticMesh(mesh) {
  return mesh?.isMesh && !mesh.isSkinnedMesh && !mesh.isInstancedMesh && !mesh.morphTargetInfluences?.length
    && mesh.raycast === THREE.Mesh.prototype.raycast;
}

function staticVertices(mesh) {
  if (!staticMesh(mesh)) return false;
  const materials = Array.isArray(mesh.material) ? mesh.material : [mesh.material];
  return materials.every(m => m && !m.displacementMap && !m.isShaderMaterial
    && m.onBeforeCompile === THREE.Material.prototype.onBeforeCompile);
}

function visitVertices(mesh, fn) {
  const attr = mesh.geometry.attributes.position, local = new THREE.Vector3(), world = new THREE.Vector3();
  for (let i = 0; i < attr.count; i++) {
    local.fromBufferAttribute(attr, i);
    world.copy(local).applyMatrix4(mesh.matrixWorld);
    if (!finite(world)) return false;
    fn(local, world);
  }
  return true;
}

function hitMaterial(hit) {
  return Array.isArray(hit.object.material) ? hit.object.material[hit.face?.materialIndex] : hit.object.material;
}

function altersDepthOrder(m) {
  return m && (!m.depthTest || m.polygonOffset || (m.depthFunc !== THREE.LessEqualDepth && m.depthFunc !== THREE.LessDepth));
}

function appearance(hit) {
  const m = hitMaterial(hit);
  if (!m || !m.visible || (m.transparent && m.opacity === 0 && !m.depthWrite && !m.stencilWrite
      && m.blending === THREE.NormalBlending)) return 'skip';
  // Per-pixel alpha, clipping, transmission and custom shaders require raster
  // evidence. They cannot be treated as a solid visible surface by a CPU ray.
  if (m.transparent || m.alphaTest > 0 || m.alphaHash || m.alphaMap || m.transmission > 0 || m.clippingPlanes?.length
      || m.isShadowMaterial || m.wireframe || m.stencilWrite || !m.colorWrite || altersDepthOrder(m) || !m.depthWrite
      || (m.blending !== THREE.NormalBlending && m.blending !== THREE.NoBlending)) return 'uncertain';
  return 'solid';
}

function firstSurface(ray, meshes, eligible = () => true) {
  let first = null;
  for (const hit of ray.intersectObjects(meshes, false)) {
    if (first && hit.distance > first.hit.distance + EPS) break;
    if (!eligible(hit)) continue;
    const kind = appearance(hit);
    if (kind === 'skip') continue;
    if (!first) first = { hit, kind };
    else if (first.hit.object !== hit.object || kind === 'uncertain') return { hit: first.hit, kind: 'uncertain' };
  }
  return first;
}

function obstruction(hit) {
  const object = hit.object;
  let entity = object;
  for (let i = 0; entity && !entity.userData.entityId && i < MAX_DEPTH; i++) entity = entity.parent;
  return { entity_id: entity?.userData.entityId ?? null, mesh: object.name || null,
    distance: hit.distance, point: xyz(hit.point) };
}

function cameraVisibility(camera, meshes, depthExceptions, point, subject, allowSameSurface) {
  const ndc = point.clone().project(camera);
  if (!finite(ndc) || Math.abs(ndc.x) > 1 || Math.abs(ndc.y) > 1 || ndc.z < -1 || ndc.z > 1) return { status: 'offscreen' };
  const ray = new THREE.Raycaster();
  ray.layers.mask = camera.layers.mask;
  ray.setFromCamera(new THREE.Vector2(ndc.x, ndc.y), camera);
  const distance = point.clone().sub(ray.ray.origin).dot(ray.ray.direction);
  if (!Number.isFinite(distance) || distance < 0) return { status: 'offscreen' };
  ray.far = distance + EPS;
  // A mesh closer than the camera's near clipping plane does not appear.
  const inClipRange = h => {
    const z = h.point.clone().project(camera).z;
    return z >= -1 && z <= 1;
  };
  const surface = firstSurface(ray, meshes, inClipRange);
  if (!surface) return { status: 'visibility_unconfirmed' };
  if (surface.kind === 'uncertain') return { status: 'visibility_unconfirmed', obstruction: obstruction(surface.hit) };
  if (!belongs(surface.hit.object, subject) || (!allowSameSurface && surface.hit.distance < distance - EPS)) {
    return { status: 'occluded', obstruction: obstruction(surface.hit) };
  }
  // A later draw can paint over this pixel even from behind the visible
  // surface when its depth comparison or depth offset changes the ordering.
  if (depthExceptions.length) {
    ray.near = surface.hit.distance;
    ray.far = Infinity;
    const overlay = firstSurface(ray, depthExceptions, h => altersDepthOrder(hitMaterial(h)) && inClipRange(h));
    if (overlay) return { status: 'visibility_unconfirmed', obstruction: obstruction(overlay.hit) };
  }
  return { status: 'visible', ndc: xyz(ndc) };
}

// Cast back through the terminal mesh to start exactly at its outer surface.
function fingertipRay(finger, tip, camera) {
  const base = new THREE.Vector3().setFromMatrixPosition(finger.matrixWorld);
  const center = new THREE.Vector3().setFromMatrixPosition(tip.matrixWorld);
  const direction = center.sub(base);
  if (!finite(direction) || direction.lengthSq() <= EPS * EPS) return { status: 'unsupported', reason: 'undefined_finger_direction' };
  direction.normalize();
  let farthest = 0;
  const delta = new THREE.Vector3();
  if (!visitVertices(tip, (_local, world) => { farthest = Math.max(farthest, delta.subVectors(world, base).dot(direction)); }) || !(farthest > 0)) {
    return { status: 'unsupported', reason: 'invalid_fingertip_geometry' };
  }
  const capRay = new THREE.Raycaster(base.addScaledVector(direction, farthest + 2 * EPS), direction.clone().negate(), 0, farthest + 2 * EPS);
  capRay.layers.mask = camera.layers.mask;
  const cap = firstSurface(capRay, [tip]);
  if (!cap || cap.kind !== 'solid') return { status: 'visibility_unconfirmed', reason: 'fingertip_surface' };
  return { origin: cap.hit.point, direction };
}

export function inspectScenePointing({ scene, camera, robotRoot, wrist, finger, tip, target, targetId, targetRevision, maxDistance = 8 } = {}) {
  if (targetRevision !== undefined) {
    const status = targetFailure(scene, target, targetId, targetRevision);
    if (status) return record(status, { target_id: targetId, target_revision: target?.userData?.entityRevision ?? null,
      expected_target_revision: targetRevision });
  }
  if (!validateTarget(scene, robotRoot, target, targetId) || (!camera?.isPerspectiveCamera && !camera?.isOrthographicCamera)
      || !wrist?.isObject3D || !finger?.isObject3D || !staticMesh(tip) || tip.parent !== finger || finger === wrist
      || !belongs(finger, wrist) || !belongs(wrist, robotRoot) || !Number.isFinite(maxDistance) || maxDistance <= 0) {
    return record('unsupported', { reason: 'invalid_articulation_or_target' });
  }
  let cameraDepth = 0;
  for (let n = camera; n; n = n.parent) if (++cameraDepth > MAX_DEPTH) return record('unsupported', { reason: 'camera_depth' });
  if (camera.isArrayCamera || camera.reversedDepth || camera.coordinateSystem !== THREE.WebGLCoordinateSystem) {
    return record('unsupported', { reason: 'camera_projection' });
  }
  if (scene.overrideMaterial) return record('visibility_unconfirmed', { reason: 'scene_override_material' });
  const meshes = sceneMeshes(scene, true);
  if (!meshes) return record('unsupported', { reason: 'unsupported_scene_or_budget' });
  if (!meshes.includes(tip) || !meshes.some(m => belongs(m, target))) return record('unsupported', { reason: 'hidden_geometry' });
  const observable = meshes.filter(m => camera.layers.test(m.layers));
  if (!observable.includes(tip) || !observable.some(m => belongs(m, target))) return record('offscreen', { reason: 'camera_layers' });
  if (observable.some(m => !staticVertices(m))) return record('visibility_unconfirmed', { reason: 'deformed_or_custom_geometry' });
  camera.updateWorldMatrix(true, false);
  const emitter = fingertipRay(finger, tip, camera);
  if (emitter.status) return record(emitter.status, { reason: emitter.reason });
  const { origin, direction } = emitter;
  const ray = new THREE.Raycaster(origin, direction, EPS, maxDistance);
  ray.layers.mask = camera.layers.mask;
  const fields = { target_id: targetId, target_revision: target.userData.entityRevision,
    ray: { origin: xyz(origin), direction: xyz(direction), range: maxDistance } };
  const targetMeshes = observable.filter(m => belongs(m, target));
  const targetSurface = firstSurface(ray, targetMeshes);
  if (targetSurface) ray.far = targetSurface.hit.distance + EPS;
  const front = firstSurface(ray, observable, h => h.object !== tip);
  // A ray aimed at the other teaching prop must retain its actual first hit.
  fields.first_hit = front?.kind === 'solid' ? obstruction(front.hit) : null;
  if (!targetSurface) return record('missed', fields);
  fields.hit = { point: xyz(targetSurface.hit.point), distance: targetSurface.hit.distance };
  if (targetSurface.kind !== 'solid') return record('visibility_unconfirmed', { ...fields, reason: 'target_material' });
  if (!front || front.kind === 'uncertain') return record('visibility_unconfirmed', { ...fields, reason: 'pointing_ray_material' });
  if (!belongs(front.hit.object, target)) return record('occluded', { ...fields, stage: 'pointing_ray', obstruction: fields.first_hit });
  const depthExceptions = observable.filter(m => Array.isArray(m.material) ? m.material.some(altersDepthOrder) : altersDepthOrder(m.material));
  const targetView = cameraVisibility(camera, observable, depthExceptions, targetSurface.hit.point, target, false);
  if (targetView.status !== 'visible') return record(targetView.status, { ...fields, stage: 'camera_target', obstruction: targetView.obstruction });
  const fingerView = cameraVisibility(camera, observable, depthExceptions, origin, tip, true);
  if (fingerView.status !== 'visible') return record(fingerView.status, { ...fields, stage: 'camera_fingertip', obstruction: fingerView.obstruction });
  return record('ray_target', { ...fields, finger_ndc: fingerView.ndc, target_ndc: targetView.ndc });
}

function maxStretch(node) {
  let factor = 1;
  for (let n = node, depth = 0; n; n = n.parent) {
    if (++depth > MAX_DEPTH || !n.matrixAutoUpdate || !n.matrixWorldAutoUpdate || !hasRigidRotation(n)
        || !finite(n.scale) || Math.min(n.scale.x, n.scale.y, n.scale.z) <= 0) return null;
    factor *= Math.max(n.scale.x, n.scale.y, n.scale.z);
  }
  return Number.isFinite(factor) ? factor : null;
}

// Contact is a different predicate from pointing. The conservative envelope
// uses fixed local offsets and scales and permits every joint rotation. A
// target inside the bound still requires a constrained solver/contact check.
export function measureSceneArmReach({ scene, robotRoot, shoulder, elbow, wrist, target, targetId, targetRevision } = {}) {
  if (targetRevision !== undefined) {
    const status = targetFailure(scene, target, targetId, targetRevision);
    if (status) return record(status, { target_id: targetId, target_revision: target?.userData?.entityRevision ?? null,
      expected_target_revision: targetRevision });
  }
  if (!validateTarget(scene, robotRoot, target, targetId) || !shoulder?.isObject3D || elbow?.parent !== shoulder
      || wrist?.parent !== elbow || !belongs(shoulder, robotRoot)) return record('unsupported', { reason: 'invalid_arm_chain' });
  const meshes = sceneMeshes(scene, false);
  if (!meshes) return record('unsupported', { reason: 'unsupported_scene_or_budget' });
  const distal = meshes.filter(m => belongs(m, wrist)), targetMeshes = meshes.filter(m => belongs(m, target));
  if (!distal.length || !targetMeshes.length || [...distal, ...targetMeshes].some(m => !staticVertices(m))) {
    return record('unsupported', { reason: 'unmeasurable_geometry' });
  }
  const shoulderScale = maxStretch(shoulder), elbowScale = maxStretch(elbow);
  if (shoulderScale === null || elbowScale === null) return record('unsupported', { reason: 'invalid_arm_transform' });
  const first = elbow.position.length() * shoulderScale, second = wrist.position.length() * elbowScale;
  let hand = 0;
  for (const m of distal) {
    let edges = 0;
    for (let n = m; n !== wrist; n = n.parent) {
      const stretch = maxStretch(n.parent);
      if (stretch === null || !finite(n.position) || !n.matrixAutoUpdate || !n.matrixWorldAutoUpdate) {
        return record('unsupported', { reason: 'invalid_hand_transform' });
      }
      edges += n.position.length() * stretch;
    }
    const parentStretch = maxStretch(m.parent);
    let extent = 0;
    if (parentStretch === null || !m.matrixAutoUpdate || !m.matrixWorldAutoUpdate || !hasRigidRotation(m) || !finite(m.scale) || !visitVertices(m, local => {
      extent = Math.max(extent, Math.hypot(local.x * m.scale.x, local.y * m.scale.y, local.z * m.scale.z) * parentStretch);
    })) return record('unsupported', { reason: 'invalid_hand_geometry' });
    hand = Math.max(hand, edges + extent);
  }
  const bounds = new THREE.Box3();
  for (const m of targetMeshes) if (!visitVertices(m, (_local, world) => bounds.expandByPoint(world))) {
    return record('unsupported', { reason: 'invalid_target_geometry' });
  }
  const pivot = new THREE.Vector3().setFromMatrixPosition(shoulder.matrixWorld);
  const upper = first + second + hand, lower = bounds.distanceToPoint(pivot);
  if (!finite(pivot) || !Number.isFinite(upper) || !Number.isFinite(lower) || bounds.isEmpty()) return record('unsupported', { reason: 'invalid_measurement' });
  return record(lower > upper + EPS ? 'unreachable' : 'within_reach_bound', {
    target_id: targetId, target_revision: target.userData.entityRevision, units: 'scene_unit', shoulder_world: xyz(pivot),
    shoulder_elbow_bound: first, elbow_wrist_bound: second, wrist_hand_bound: hand, arm_reach_upper_bound: upper,
    target_distance_lower_bound: lower, contact_verified: false });
}

const POINT_SEARCH = Object.freeze({
  maxEvaluations: 1024, maxRange: 8, minClearance: 0.10, maxAngle: 0.012, maxMiss: 0.012, speedDegPerSecond: 75,
});
const armRoles = ['shoulder', 'elbow', 'wrist'];
const matrixRoles = ['robotRoot', ...armRoles, 'finger', 'tip', 'target'];
const candidateResult = (status, fields = {}) => ({ version: SCENE_POINT_CANDIDATE_VERSION, status, executed: false, ...fields });

function visibleArmFrame(node) {
  for (let n = node, depth = 0; n; n = n.parent) {
    if (++depth > MAX_DEPTH || !n.visible || !n.matrixAutoUpdate || !n.matrixWorldAutoUpdate || n.rotation.order !== 'XYZ' || !hasRigidRotation(n)
        || !finite(n.position) || !finite(n.scale) || Math.min(n.scale.x, n.scale.y, n.scale.z) <= 0
        || ![n.rotation.x, n.rotation.y, n.rotation.z].every(Number.isFinite)) return false;
  }
  return true;
}

function supportedArm(c) {
  const sign = c.side === 'left' ? -1 : 1;
  return c.rigVersion === XIAOYU_UPPER_BODY_V2 && ['left', 'right'].includes(c.side)
    && armRoles.every(role => c[role]?.isObject3D && c[role].name === role + '_' + c.side)
    && c.shoulder.userData.side === sign && c.elbow.parent === c.shoulder && c.wrist.parent === c.elbow
    && belongs(c.shoulder, c.robotRoot) && c.finger?.userData.side === sign
    && Number.isInteger(c.finger.userData.index) && c.finger.userData.index >= 0 && c.finger.userData.index <= 3
    && belongs(c.finger, c.wrist) && staticMesh(c.tip) && c.tip.geometry?.type === 'SphereGeometry'
    && c.tip.parent === c.finger && visibleArmFrame(c.tip) && !belongs(c.camera, c.robotRoot);
}

// Copy node transforms only. Meshes share the original geometry and material
// for CPU raycasts; none of these objects is attached to a live renderer.
function predictionScene(c) {
  const virtual = new THREE.Scene(), nodes = new Map([[c.scene, virtual]]);
  virtual.matrixAutoUpdate = false;
  virtual.matrix.copy(c.scene.matrixWorld);
  const stack = [c.scene];
  while (stack.length) {
    const parent = stack.pop();
    for (const child of parent.children) {
      if (!child.visible) continue;
      const node = child.isMesh ? new THREE.Mesh(child.geometry, child.material) : new THREE.Object3D();
      node.name = child.name;
      node.userData = { entityId: child.userData.entityId, entityRevision: child.userData.entityRevision };
      node.layers.mask = child.layers.mask;
      node.position.copy(child.position);
      node.rotation.copy(child.rotation);
      node.scale.copy(child.scale);
      node.matrix.copy(child.matrix);
      node.matrixWorld.copy(child.matrixWorld);
      node.matrixAutoUpdate = child.matrixAutoUpdate;
      node.matrixWorldAutoUpdate = child.matrixWorldAutoUpdate;
      nodes.get(parent).add(node);
      nodes.set(child, node);
      stack.push(child);
    }
  }
  const result = { ...c, scene: virtual };
  for (const role of matrixRoles) result[role] = nodes.get(c[role]);
  return result;
}

function pointingChannels(c) {
  const axes = xiaoyuArmAxes(c.shoulder, c.elbow, c.wrist, c.side === 'left' ? -1 : 1);
  const ranges = motionCapabilities(XIAOYU_UPPER_BODY_V2).keyframe_axes;
  const channels = [];
  for (const role of armRoles) {
    const joint = role + '_' + c.side;
    for (const [axis, [min, max]] of Object.entries(ranges[joint])) {
      const [node, component, sign] = axes[axis];
      const start = node.rotation[component];
      channels.push({ joint, axis, node, component, sign, min, max, start, degrees: localDegrees(start, sign) });
    }
  }
  return channels;
}

function wireJoints(channels, values) {
  const joints = {};
  for (const [i, channel] of channels.entries()) (joints[channel.joint] ??= {})[channel.axis] = values[i];
  return joints;
}

// Start at the centre of the registered prop. Bounded samples on the same
// upper surface let a visible part of a block remain a pointing target when
// another prop or a foreground rail covers only its centre.
function targetAims(c, meshes) {
  const surfaces = meshes.filter(m => belongs(m, c.target) && c.camera.layers.test(m.layers));
  if (!surfaces.length) return { status: 'offscreen', reason: 'target_camera_layers' };
  const bounds = new THREE.Box3();
  for (const m of surfaces) if (!visitVertices(m, (_local, world) => bounds.expandByPoint(world))) {
    return { status: 'unsupported', reason: 'invalid_target_geometry' };
  }
  if (bounds.isEmpty()) return { status: 'unsupported', reason: 'empty_target' };
  const centre = bounds.getCenter(new THREE.Vector3());
  centre.y = bounds.max.y + Math.max(0.1, bounds.max.y - bounds.min.y);
  const dx = (bounds.max.x - bounds.min.x) / 3, dz = (bounds.max.z - bounds.min.z) / 3;
  const offsets = [[dx, 0], [-dx, 0]], cross = [[0, dz], [0, -dz]];
  const samples = [[0, 0], ...(dz > dx ? [...cross, ...offsets] : [...offsets, ...cross])];
  const ray = new THREE.Raycaster(centre.clone(), new THREE.Vector3(0, -1, 0));
  ray.layers.mask = c.camera.layers.mask;
  const points = [];
  let uncertain = false;
  for (const [x, z] of samples) {
    ray.ray.origin.set(centre.x + x, centre.y, centre.z + z);
    const surface = firstSurface(ray, surfaces);
    if (!surface) continue;
    if (surface.kind !== 'solid') { uncertain = true; continue; }
    const point = surface.hit.point;
    if (!points.some(p => p.distanceToSquared(point) <= EPS * EPS)) points.push(point);
  }
  if (points.length) return { points };
  return uncertain ? { status: 'visibility_unconfirmed', reason: 'target_material' } : { status: 'no_solution', reason: 'no_aim_surface' };
}

// The arm rotates upstream of the fixed finger/cap. The outer cap point
// measured from its triangles is therefore fixed in tip-local coordinates.
function forwardEvaluator(c, channels, capLocal, aim, range) {
  const base = new THREE.Vector3(), direction = new THREE.Vector3(), origin = new THREE.Vector3();
  const delta = new THREE.Vector3(), cross = new THREE.Vector3();
  return values => {
    for (const [i, a] of channels.entries()) {
      a.node.rotation[a.component] = values[i] === a.degrees ? a.start : a.sign * DEG * values[i];
    }
    c.tip.updateWorldMatrix(true, false);
    base.setFromMatrixPosition(c.finger.matrixWorld);
    direction.setFromMatrixPosition(c.tip.matrixWorld).sub(base).normalize();
    origin.copy(capLocal).applyMatrix4(c.tip.matrixWorld);
    delta.subVectors(aim, origin);
    const forward = direction.dot(delta), miss = cross.crossVectors(direction, delta).length();
    const angle = Math.atan2(miss, forward);
    const excess = Math.max(0, forward - range, POINT_SEARCH.minClearance - forward);
    return { angle, miss, forward, score: angle * angle + miss * miss + excess * excess };
  };
}

// Bounded coordinate descent uses multiple elbow/shoulder postures to find
// an alternative when the robot itself hides an otherwise accurate ray.
function fitPointing(seed, channels, evaluate, budget) {
  const angles = seed.slice();
  const sample = () => { budget.count++; return evaluate(angles); };
  let best = sample();
  for (const stride of [24, 12, 6, 3, 1.5, 0.75, 0.375, 0.1875]) {
    for (let pass = 0; pass < 3; pass++) {
      let improved = false;
      for (const [i, axis] of channels.entries()) {
        const previous = angles[i];
        let choice = previous;
        for (const step of [-stride, stride]) {
          const attempt = Math.max(axis.min, Math.min(axis.max, previous + step));
          if (attempt === previous || budget.count >= POINT_SEARCH.maxEvaluations - 1) continue;
          angles[i] = attempt;
          const trial = sample();
          if (trial.score < best.score) { best = trial; choice = attempt; }
        }
        angles[i] = choice;
        if (previous !== choice) improved = true;
      }
      if (!improved || budget.count >= POINT_SEARCH.maxEvaluations - 1) break;
    }
    if (budget.count >= POINT_SEARCH.maxEvaluations - 1) break;
  }
  return { angles, solution: sample() };
}

export function solveScenePointingCandidate(context = {}) {
  const { maxDistance = POINT_SEARCH.maxRange } = context ?? {};
  const c = { ...context, maxDistance };
  const { targetId, targetRevision, requestId, camera, scene } = c;
  if (!isMotionId(requestId) || !Number.isFinite(maxDistance) || maxDistance < POINT_SEARCH.minClearance
      || maxDistance > POINT_SEARCH.maxRange || !scene?.isScene) return candidateResult('unsupported', { reason: 'invalid_request' });
  const dependency = targetFailure(scene, c.target, targetId, targetRevision);
  if (dependency) return candidateResult(dependency, { reason: dependency, target_id: targetId,
    target_revision: c.target?.userData?.entityRevision ?? null, expected_target_revision: targetRevision });
  if (!validateTarget(scene, c.robotRoot, c.target, targetId) || !supportedArm(c)) {
    return candidateResult('unsupported', { reason: 'invalid_rig_or_articulation' });
  }
  if ((!camera?.isPerspectiveCamera && !camera?.isOrthographicCamera) || camera.isArrayCamera || camera.reversedDepth
      || camera.coordinateSystem !== THREE.WebGLCoordinateSystem) return candidateResult('unsupported', { reason: 'camera_projection' });
  const fields = { target_id: targetId, target_revision: targetRevision, side: c.side, finger_index: c.finger.userData.index };
  if (scene.overrideMaterial) return candidateResult('visibility_unconfirmed', { ...fields, reason: 'scene_override_material' });
  const meshes = sceneMeshes(scene, true);
  if (!meshes || !meshes.includes(c.tip)) return candidateResult('unsupported', { ...fields, reason: 'unsupported_scene_or_budget' });
  if (matrixRoles.some(role => {
    const m = c[role].matrixWorld, determinant = m.determinant();
    return !m.elements.every(Number.isFinite) || !Number.isFinite(determinant) || determinant === 0;
  })) {
    return candidateResult('unsupported', { ...fields, reason: 'invalid_world_transform' });
  }
  if (!camera.layers.test(c.tip.layers)) return candidateResult('offscreen', { ...fields, reason: 'fingertip_camera_layers' });
  if (meshes.some(m => camera.layers.test(m.layers) && !staticVertices(m))) {
    return candidateResult('visibility_unconfirmed', { ...fields, reason: 'deformed_or_custom_geometry' });
  }
  const aims = targetAims(c, meshes), emitter = fingertipRay(c.finger, c.tip, camera);
  if (aims.status) return candidateResult(aims.status, { ...fields, reason: aims.reason });
  if (emitter.status) return candidateResult(emitter.status, { ...fields, reason: emitter.reason });
  const capLocal = c.tip.worldToLocal(emitter.origin.clone());
  const virtual = predictionScene(c), channels = pointingChannels(virtual);
  const start = channels.map(a => a.degrees);
  if (channels.some(a => a.degrees < a.min || a.degrees > a.max)) return candidateResult('unsupported', { ...fields, reason: 'start_outside_limits' });
  const matrices = Object.fromEntries(matrixRoles.map(role => [role, c[role].matrixWorld.toArray()]));
  fields.start_pose = { ...matrices, joints: wireJoints(channels, start) };
  const budget = { count: 0 };
  const seeds = [start, [32, -26, 28, 48, -15, 12], [20, 12, -32, 78, 16, -20]];
  const pending = seeds.map(seed => ({ aim: aims.points[0], seed }));
  const alternatives = aims.points.slice(1);
  let failure = null, closest = null;
  while (pending.length || alternatives.length) {
    if (budget.count >= POINT_SEARCH.maxEvaluations - 1) break;
    if (!pending.length) pending.push(...alternatives.splice(0).map(aim => ({ aim, seed: start })));
    const { aim, seed } = pending.shift();
    fields.aim_point = xyz(aim);
    const evaluate = forwardEvaluator(virtual, channels, capLocal, aim, maxDistance);
    const { angles, solution } = fitPointing(seed, channels, evaluate, budget);
    if (!Number.isFinite(solution.score)) return candidateResult('unsupported', { ...fields, reason: 'invalid_forward_transform' });
    if (!closest || solution.score < closest.solution.score) closest = { solution, aim };
    if (solution.angle > POINT_SEARCH.maxAngle || solution.miss > POINT_SEARCH.maxMiss
        || solution.forward < POINT_SEARCH.minClearance || solution.forward > maxDistance) continue;
    const observed = inspectScenePointing(virtual);
    if (observed.status !== 'ray_target') {
      failure ??= { observed, solution, aim };
      // An accurate but hidden ray supplies a nearby starting posture. Try
      // other patches before spending more of the shared budget on that ray.
      if (observed.stage === 'camera_target' || observed.stage === 'pointing_ray') {
        pending.unshift(...alternatives.splice(0).map(aim => ({ aim, seed: angles })));
      }
      continue;
    }
    if (observed.hit.distance < POINT_SEARCH.minClearance || observed.hit.distance > maxDistance) continue;
    const span = Math.max(...angles.map((v, i) => Math.abs(v - start[i])));
    const duration = Math.max(400, Math.ceil(1000 * span / POINT_SEARCH.speedDegPerSecond));
    const plan = validateMotionPlan({ protocol_version: 1, plan_id: requestId, duration_ms: duration, action: null,
      root_motion: { kind: 'stay' }, keyframes: [{ at_ms: duration, joints: wireJoints(channels, angles) }] }, requestId, c.rigVersion);
    if (!plan) return candidateResult('unsupported', { ...fields, reason: 'invalid_keyframes' });
    return candidateResult('candidate_ready', { ...fields, plan,
      solver: { evaluations: budget.count, angular_error_rad: solution.angle, perpendicular_error: solution.miss },
      predicted: { ...observed, source: 'predicted_three_scene_geometry' } });
  }
  const best = failure ?? closest;
  fields.aim_point = xyz(best.aim);
  const solver = { evaluations: budget.count, angular_error_rad: best.solution.angle, perpendicular_error: best.solution.miss };
  if (failure && ['offscreen', 'occluded', 'visibility_unconfirmed', 'unsupported'].includes(failure.observed.status)) {
    const { observed } = failure;
    return candidateResult(observed.status, { ...fields, solver, reason: observed.reason ?? observed.stage,
      predicted: { ...observed, source: 'predicted_three_scene_geometry' } });
  }
  const reach = measureSceneArmReach(c);
  if (reach.status === 'unreachable' && reach.target_distance_lower_bound > reach.arm_reach_upper_bound + maxDistance + EPS) {
    return candidateResult('no_solution', { ...fields, solver, reason: 'outside_arm_plus_ray_range', reach });
  }
  return candidateResult('no_solution', { ...fields, solver, reason: 'bounded_search_no_valid_ray' });
}
