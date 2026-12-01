import { MAX_AXIS_DEGREES_PER_SECOND, XIAOYU_WAVE_V1 } from './companion-motion-plan.js';
import { MAX_PRESENTATION_GAP_MS } from './companion-motion-controller.js';

export const DEG = Math.PI / 180;
export const POSE_EPSILON = 1e-12; // radians, for round trips from a captured angle through degrees
const MAX_SPEED = MAX_AXIS_DEGREES_PER_SECOND * DEG;
const RAMP = 0.42;
const EASE = 0.125;
const SHOULDER = 48 * DEG;
const ELBOW = 43 * DEG;
const WRIST_SWING = 18 * DEG;
export const XIAOYU_WAVE_RIG = XIAOYU_WAVE_V1;
const XYZ = ['x', 'y', 'z'];

export function localDegrees(value, sign = 1) {
  const degrees = sign * value / DEG;
  return degrees === 0 ? 0 : degrees; // JSON encodes both Euler zero signs as 0.
}

// Three builds each local matrix from the quaternion. A non-unit quaternion
// can scale or shear a limb even when its Euler coordinates and scale look valid.
export function hasRigidRotation(node) {
  return Math.abs(node.quaternion.lengthSq() - 1) <= 64 * Number.EPSILON;
}

// A constant-speed ramp with short continuous acceleration/deceleration.
function lift(progress) {
  const p = Math.min(progress, 1 - progress) / RAMP;
  if (p >= 1) return 1;
  if (p < EASE) return p * p / (2 * EASE * (1 - EASE));
  if (p > 1 - EASE) return 1 - (1 - p) ** 2 / (2 * EASE * (1 - EASE));
  return (p - EASE / 2) / (1 - EASE);
}

// Each required pivot must still be visible on its original chain into the live scene.
export function visibleBranch(scene, ...nodes) {
  if (scene?.isScene !== true || !scene.visible || !localFrame(scene)) return false;
  let parent = scene;
  for (const node of nodes) {
    if (node?.visible !== true || node.parent !== parent || !localFrame(node)) return false;
    parent = node;
  }
  return true;
}

function localFrame(node) {
  return node.isObject3D === true && node.rotation.order === 'XYZ' && node.matrixAutoUpdate && node.matrixWorldAutoUpdate
    && hasRigidRotation(node)
    && Number.isFinite(node.position.x) && Number.isFinite(node.position.y) && Number.isFinite(node.position.z)
    && Number.isFinite(node.rotation.x) && Number.isFinite(node.rotation.y) && Number.isFinite(node.rotation.z)
    && Number.isFinite(node.scale.x) && Number.isFinite(node.scale.y) && Number.isFinite(node.scale.z)
    && node.scale.x > 0 && node.scale.y > 0 && node.scale.z > 0;
}

export function bodyBranch(refs) {
  const path = [refs.root?.parent, refs.root];
  const model = refs._bodyMotion?.parent;
  if (model !== refs.root) path.push(model);
  return [...path, refs._bodyMotion];
}

// Semantic degrees are shared by C1 execution, pose readback and the local
// pointing solver. elbow_roll belongs only to the named gesture.
export function xiaoyuArmAxes(shoulder, elbow, wrist, side) {
  return { lift: [shoulder, 'z', side], swing: [shoulder, 'x', 1], twist: [shoulder, 'y', side],
    bend: [elbow, 'x', -1], elbow_roll: [elbow, 'z', 1], pitch: [wrist, 'x', 1], yaw: [wrist, 'z', side] };
}

export function armPart(refs, side) {
  const i = refs._arms.findIndex(arm => arm.userData.side === side);
  const shoulder = refs._arms[i], elbow = refs._elbows[i], wrist = refs._wrists[i];
  const path = [...bodyBranch(refs), shoulder, elbow, wrist];
  return {
    path, pivots: [shoulder, elbow, wrist],
    attached: () => shoulder?.userData.side === side && visibleBranch(...path),
    axes: xiaoyuArmAxes(shoulder, elbow, wrist, side),
  };
}

// A wire rotation is parent-local. Freeze the backing frame of reference,
// including the room model's scale and any non-advertised Euler components.
// The real camera yaw/pitch pivots remain independent of expression ownership.
function fixedFrames(nodes, channels) {
  return Array.from(nodes, node => ({ node, position: node.position.clone(), scale: node.scale.clone(),
    rotations: XYZ.filter(axis => !channels.some(c => c.node === node && c.component === axis))
      .map(axis => [axis, node.rotation[axis]]) }));
}

function fixedFramesMatch(pose) {
  return pose.fixed.every(({ node, position, scale, rotations }) => node.position.equals(position) && node.scale.equals(scale)
    && rotations.every(([axis, value]) => node.rotation[axis] === value));
}

export class XiaoYuWaveRig {
  constructor(refs) {
    this.root = refs.root;
    this.bodyPath = bodyBranch(refs);
    this.parts = { right_arm: armPart(refs, 1) };
    this.motion = null;
    this.recoveringParts = new Set();
  }

  supportsProfile(version) {
    return version === XIAOYU_WAVE_RIG && this.parts.right_arm.attached();
  }

  get recovering() { return this.recoveringParts.size > 0; }
  ownsPart(name) { return Boolean(this.motion?.pose.parts[name]); }

  capture(names) {
    const { x, y, z } = this.root.position;
    const yaw = this.root.rotation.y;
    if (![x, y, z, yaw, this.root.rotation.x, this.root.rotation.z].every(Number.isFinite)) return null;
    const pose = { x, y, z, yaw, parts: {}, channels: [] };
    const frames = new Set(this.bodyPath);
    for (const name of names) {
      const part = this.parts[name];
      if (!part?.attached()) return null;
      for (const node of part.pivots) frames.add(node);
      const channels = {};
      for (const [axis, [node, component, sign]] of Object.entries(part.axes)) {
        if (![node.rotation.x, node.rotation.y, node.rotation.z].every(Number.isFinite)) return null;
        // A synchronous preemption can arrive during a render. The last
        // presented value belongs to the old execution until that render returns.
        const start = this.motion?.pose.parts[name]?.[axis]?.drawn ?? node.rotation[component];
        if (!Number.isFinite(start)) return null;
        const channel = { node, component, sign, start, drawn: start, sample: null };
        channels[axis] = channel;
        pose.channels.push(channel);
      }
      pose.parts[name] = channels;
    }
    pose.fixed = fixedFrames(frames, pose.channels);
    return pose;
  }

  prepare(durationMs) {
    const pose = this.capture(['right_arm']);
    if (!pose) return null;
    const { lift: shoulder, elbow_roll: elbow, yaw: wrist } = pose.parts.right_arm;
    const reach = MAX_SPEED * durationMs / 1000 * RAMP * (1 - EASE);
    // sin²(πp) sin(2πp) peaks at ±3√3/8 and its derivative is at most 2π.
    if (shoulder.start < -20 * DEG || shoulder.start > 110 * DEG || Math.abs(elbow.start) > 125 * DEG
        || Math.abs(SHOULDER - shoulder.start) > reach || Math.abs(ELBOW - elbow.start) > reach
        || Math.abs(wrist.start) + WRIST_SWING * 3 * Math.sqrt(3) / 8 > 35 * DEG
        || WRIST_SWING * 2 * Math.PI > MAX_SPEED * durationMs / 1000) return null;
    shoulder.sample = frame => shoulder.start + (SHOULDER - shoulder.start) * lift(frame.progress);
    elbow.sample = frame => elbow.start + (ELBOW - elbow.start) * lift(frame.progress);
    wrist.sample = frame => frame.finishing ? wrist.start : wrist.start
      + WRIST_SWING * Math.sin(Math.PI * frame.progress) ** 2 * Math.sin(2 * Math.PI * frame.progress);
    shoulder.requiresMovement = Math.abs(shoulder.start - SHOULDER) > POSE_EPSILON;
    elbow.requiresMovement = Math.abs(elbow.start - ELBOW) > POSE_EPSILON;
    wrist.requiresMovement = true;
    return pose;
  }

  start(executionId, pose, now) {
    this.motion = { executionId, pose, drawnAt: now, pending: null, appliedAt: now };
    for (const part of Object.keys(pose.parts)) this.recoveringParts.delete(part);
  }

  apply(frame, now, secondsSinceRender = Infinity) {
    if (!this.motion || frame.execution_id !== this.motion.executionId) return false;
    const { pose, drawnAt } = this.motion;
    if (!Number.isFinite(now) || !Number.isFinite(drawnAt) || now < drawnAt || now - drawnAt > MAX_PRESENTATION_GAP_MS
        || !(secondsSinceRender >= 0)) return false;
    if (!Object.keys(pose.parts).every(name => this.parts[name].attached()) || !fixedFramesMatch(pose)
        || pose.channels.some(channel => channel.node.rotation[channel.component] !== channel.drawn)) return false;
    // Irregular RAFs can cross three simulation ticks in barely two ticks of
    // wall time. Bound both the trajectory and each actually displayed change.
    // A new execution may be admitted inside somebody else's render callback.
    // That scene's eventual return is also a lower bound on the previous draw.
    const limit = MAX_SPEED * Math.min(secondsSinceRender, Math.max(0, now - drawnAt) / 1000);
    for (const channel of pose.channels) {
      const target = channel.sample ? channel.sample(frame) : channel.start;
      const delta = target - channel.drawn;
      if (!Number.isFinite(delta) || (frame.finishing && Math.abs(delta) > limit + 1e-12)) return false;
      channel.next = Math.abs(delta) <= limit + 1e-12 ? target : channel.drawn + Math.sign(delta) * limit;
    }
    for (const channel of pose.channels) channel.node.rotation[channel.component] = channel.next;
    // The root is part of fixedFrames for a stay plan. Only this arm/head's
    // channels need writes; the captured root must still compare exactly.
    this.motion.pending = frame;
    this.motion.appliedAt = now;
    return true;
  }

  presented(frame, now) {
    if (!this.motion || this.motion.executionId !== frame.execution_id || this.motion.pending !== frame) return false;
    this.motion.pending = null;
    if (!Number.isFinite(now) || now < this.motion.appliedAt || now - this.motion.drawnAt > MAX_PRESENTATION_GAP_MS) return false;
    const { pose } = this.motion;
    if (!Object.keys(pose.parts).every(name => this.parts[name].attached()) || !fixedFramesMatch(pose)
        || pose.channels.some(channel => channel.node.rotation[channel.component] !== channel.next)) return false;
    for (const channel of pose.channels) {
      channel.drawn = channel.next;
      if (channel.requiresMovement && Math.abs(channel.drawn - channel.start) > POSE_EPSILON) channel.moved = true;
    }
    this.motion.drawnAt = now;
    return true;
  }

  get missedMovement() { return this.motion?.pose.channels.some(channel => channel.requiresMovement && !channel.moved); }

  release(executionId) {
    if (this.motion?.executionId !== executionId) return;
    // Roll back graph mutations from a failed or unpresented render.
    const { pose } = this.motion;
    this.motion = null;
    for (const part of Object.keys(pose.parts)) this.recoveringParts.add(part);
    for (const channel of pose.channels) channel.node.rotation[channel.component] = channel.drawn;
    this.root.position.set(pose.x, pose.y, pose.z);
    this.root.rotation.y = pose.yaw;
  }

  recoverPart(name, rawTargets, delta) {
    const limit = MAX_SPEED * delta;
    let settled = true;
    for (const [axis, target] of Object.entries(rawTargets)) {
      const [node, component] = this.parts[name].axes[axis];
      const change = target - node.rotation[component];
      if (Math.abs(change) <= limit) node.rotation[component] = target;
      else {
        node.rotation[component] += Math.sign(change) * limit;
        settled = false;
      }
    }
    if (settled) this.recoveringParts.delete(name);
  }

  snapshot() {
    const { x, y, z } = this.root.position;
    const angles = {};
    for (const [name, part] of Object.entries(this.parts)) {
      if (!part.attached()) continue;
      angles[name] = Object.fromEntries(Object.entries(part.axes).map(([axis, [node, component, sign]]) =>
        [axis, localDegrees(node.rotation[component], sign)]));
    }
    return { shoulder_z_deg: angles.right_arm?.lift ?? null, elbow_z_deg: angles.right_arm?.elbow_roll ?? null,
      wrist_z_deg: angles.right_arm?.yaw ?? null, root: { x, y, z, yaw_deg: localDegrees(this.root.rotation.y) },
      recovering: this.recovering, angles_deg: angles };
  }
}
