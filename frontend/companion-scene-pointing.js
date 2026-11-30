// Read-only local predicates. Neither function controls a joint or issues an execution receipt.
import * as THREE from './vendor/three/three.module.min.js';

export const SCENE_POINTING_VERSION = 'b_scene_point_readback_v1';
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

function appearance(hit) {
  const m = Array.isArray(hit.object.material) ? hit.object.material[hit.face?.materialIndex] : hit.object.material;
  if (!m || !m.visible || (m.transparent && m.opacity === 0 && !m.depthWrite)) return 'skip';
  // Per-pixel alpha, clipping, transmission and custom shaders require raster
  // evidence. They cannot be treated as a solid visible surface by a CPU ray.
  if (m.transparent || m.alphaTest > 0 || m.alphaHash || m.alphaMap || m.transmission > 0 || m.clippingPlanes?.length
      || m.isShadowMaterial || m.wireframe || m.stencilWrite || !m.colorWrite || !m.depthTest || !m.depthWrite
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

function cameraVisibility(camera, meshes, point, subject, allowSameSurface) {
  const ndc = point.clone().project(camera);
  if (!finite(ndc) || Math.abs(ndc.x) > 1 || Math.abs(ndc.y) > 1 || ndc.z < -1 || ndc.z > 1) return { status: 'offscreen' };
  const ray = new THREE.Raycaster();
  ray.layers.mask = camera.layers.mask;
  ray.setFromCamera(new THREE.Vector2(ndc.x, ndc.y), camera);
  const distance = point.clone().sub(ray.ray.origin).dot(ray.ray.direction);
  if (!Number.isFinite(distance) || distance < 0) return { status: 'offscreen' };
  ray.far = distance + EPS;
  // A mesh closer than the camera's near clipping plane does not appear.
  const surface = firstSurface(ray, meshes, h => {
    const z = h.point.clone().project(camera).z;
    return z >= -1 && z <= 1;
  });
  if (!surface) return { status: 'visibility_unconfirmed' };
  if (surface.kind === 'uncertain') return { status: 'visibility_unconfirmed', obstruction: obstruction(surface.hit) };
  if (!belongs(surface.hit.object, subject) || (!allowSameSurface && surface.hit.distance < distance - EPS)) {
    return { status: 'occluded', obstruction: obstruction(surface.hit) };
  }
  return { status: 'visible', ndc: xyz(ndc) };
}

// The emitter is a real finger pivot and its actual terminal cap mesh. Cast
// back through that mesh to find its outer surface along the finger centreline.
export function inspectScenePointing({ scene, camera, robotRoot, wrist, finger, tip, target, targetId, maxDistance = 8 } = {}) {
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
  const meshes = sceneMeshes(scene, true);
  if (!meshes) return record('unsupported', { reason: 'unsupported_scene_or_budget' });
  if (!meshes.includes(tip) || !meshes.some(m => belongs(m, target))) return record('unsupported', { reason: 'hidden_geometry' });
  const observable = meshes.filter(m => camera.layers.test(m.layers));
  if (!observable.includes(tip) || !observable.some(m => belongs(m, target))) return record('offscreen', { reason: 'camera_layers' });
  if (observable.some(m => !staticVertices(m))) return record('visibility_unconfirmed', { reason: 'deformed_or_custom_geometry' });
  camera.updateWorldMatrix(true, false);
  const base = new THREE.Vector3().setFromMatrixPosition(finger.matrixWorld);
  const center = new THREE.Vector3().setFromMatrixPosition(tip.matrixWorld);
  const direction = center.clone().sub(base);
  if (!finite(direction) || direction.lengthSq() <= EPS * EPS) return record('unsupported', { reason: 'undefined_finger_direction' });
  direction.normalize();
  let farthest = 0;
  const delta = new THREE.Vector3();
  if (!visitVertices(tip, (_local, world) => { farthest = Math.max(farthest, delta.subVectors(world, base).dot(direction)); }) || !(farthest > 0)) {
    return record('unsupported', { reason: 'invalid_fingertip_geometry' });
  }
  const capRay = new THREE.Raycaster(base.clone().addScaledVector(direction, farthest + 2 * EPS), direction.clone().negate(), 0, farthest + 2 * EPS);
  capRay.layers.mask = camera.layers.mask;
  const cap = firstSurface(capRay, [tip]);
  if (!cap || cap.kind !== 'solid') return record('visibility_unconfirmed', { reason: 'fingertip_surface' });
  const origin = cap.hit.point;
  const ray = new THREE.Raycaster(origin, direction, EPS, maxDistance);
  ray.layers.mask = camera.layers.mask;
  const fields = { target_id: targetId, target_revision: target.userData.entityRevision,
    ray: { origin: xyz(origin), direction: xyz(direction), range: maxDistance } };
  const targetMeshes = observable.filter(m => belongs(m, target));
  const targetSurface = firstSurface(ray, targetMeshes);
  if (!targetSurface) return record('missed', fields);
  fields.hit = { point: xyz(targetSurface.hit.point), distance: targetSurface.hit.distance };
  if (targetSurface.kind !== 'solid') return record('visibility_unconfirmed', { ...fields, reason: 'target_material' });
  ray.far = targetSurface.hit.distance + EPS;
  const front = firstSurface(ray, observable, h => h.object !== tip);
  if (!front || front.kind === 'uncertain') return record('visibility_unconfirmed', { ...fields, reason: 'pointing_ray_material' });
  if (!belongs(front.hit.object, target)) return record('occluded', { ...fields, stage: 'pointing_ray', obstruction: obstruction(front.hit) });
  const targetView = cameraVisibility(camera, observable, targetSurface.hit.point, target, false);
  if (targetView.status !== 'visible') return record(targetView.status, { ...fields, stage: 'camera_target', obstruction: targetView.obstruction });
  const fingerView = cameraVisibility(camera, observable, origin, tip, true);
  if (fingerView.status !== 'visible') return record(fingerView.status, { ...fields, stage: 'camera_fingertip', obstruction: fingerView.obstruction });
  return record('ray_target', { ...fields, finger_ndc: fingerView.ndc, target_ndc: targetView.ndc });
}

function maxStretch(node) {
  let factor = 1;
  for (let n = node, depth = 0; n; n = n.parent) {
    if (++depth > MAX_DEPTH || !n.matrixAutoUpdate || !n.matrixWorldAutoUpdate
        || !finite(n.scale) || Math.min(n.scale.x, n.scale.y, n.scale.z) <= 0) return null;
    factor *= Math.max(n.scale.x, n.scale.y, n.scale.z);
  }
  return Number.isFinite(factor) ? factor : null;
}

// Contact is a different predicate from pointing. The conservative envelope
// uses fixed local offsets and scales and permits every joint rotation. A
// target inside the bound still requires a constrained solver/contact check.
export function measureSceneArmReach({ scene, robotRoot, shoulder, elbow, wrist, target, targetId } = {}) {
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
    if (parentStretch === null || !m.matrixAutoUpdate || !m.matrixWorldAutoUpdate || !finite(m.scale) || !visitVertices(m, local => {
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
