import { MAX_AXIS_DEGREES_PER_SECOND, XIAOYU_WAVE_V1 } from './companion-motion-plan.js';

export const DEG = Math.PI / 180;
export const POSE_EPSILON = 1e-12; // radians, for round trips from a captured angle through degrees
const MAX_SPEED = MAX_AXIS_DEGREES_PER_SECOND * DEG;
const RAMP = 0.42;
const EASE = 0.125;
const SHOULDER = 48 * DEG;
const ELBOW = 43 * DEG;
const WRIST_SWING = 18 * DEG;
export const XIAOYU_WAVE_RIG = XIAOYU_WAVE_V1;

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
  if (scene?.isScene !== true || !scene.visible) return false;
  let parent = scene;
  for (const node of nodes) {
    if (node?.visible !== true || node.parent !== parent) return false;
    parent = node;
  }
  return true;
}

export function bodyBranch(refs) {
  const path = [refs.root?.parent, refs.root];
  const model = refs._bodyMotion?.parent;
  if (model !== refs.root) path.push(model);
  return [...path, refs._bodyMotion];
}

export function armPart(refs, side) {
  const i = refs._arms.findIndex(arm => arm.userData.side === side);
  const shoulder = refs._arms[i], elbow = refs._elbows[i], wrist = refs._wrists[i];
  const path = bodyBranch(refs);
  return {
    attached: () => visibleBranch(...path, shoulder, elbow, wrist),
    // Axis names are semantic degrees. The sign converts to/from a local Euler
    // component. elbow_roll is an internal gesture axis, never a keyframe input.
    axes: { lift: [shoulder, 'z', side], swing: [shoulder, 'x', 1], twist: [shoulder, 'y', side],
      bend: [elbow, 'x', -1], elbow_roll: [elbow, 'z', 1], pitch: [wrist, 'x', 1], yaw: [wrist, 'z', side] },
  };
}

export class XiaoYuWaveRig {
  constructor(refs) {
    this.root = refs.root;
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
    for (const name of names) {
      const part = this.parts[name];
      if (!part?.attached()) return null;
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
    return pose;
  }

  start(executionId, pose, now) {
    this.motion = { executionId, pose, drawnAt: now, moved: false };
    for (const part of Object.keys(pose.parts)) this.recoveringParts.delete(part);
  }

  apply(frame, now, secondsSinceRender = Infinity) {
    if (!this.motion || frame.execution_id !== this.motion.executionId) return false;
    const { pose, drawnAt } = this.motion;
    if (!Object.keys(pose.parts).every(name => this.parts[name].attached())) return false;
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
    this.root.position.set(pose.x, pose.y, pose.z);
    this.root.rotation.y = pose.yaw;
    return true;
  }

  presented(frame, now) {
    if (this.motion?.executionId !== frame.execution_id) return false;
    for (const channel of this.motion.pose.channels) {
      channel.drawn = channel.node.rotation[channel.component];
      if (channel.requiresMovement && Math.abs(channel.drawn - channel.start) > POSE_EPSILON) this.motion.moved = true;
    }
    this.motion.drawnAt = now;
    return true;
  }

  get missedMovement() { return this.motion?.pose.requiresMovement && !this.motion.moved; }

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
        [axis, sign * node.rotation[component] / DEG]));
    }
    return { shoulder_z_deg: angles.right_arm?.lift ?? null, elbow_z_deg: angles.right_arm?.elbow_roll ?? null,
      wrist_z_deg: angles.right_arm?.yaw ?? null, root: { x, y, z, yaw_deg: this.root.rotation.y / DEG },
      recovering: this.recovering, angles_deg: angles };
  }
}
