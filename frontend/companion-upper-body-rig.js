import { DEG, POSE_EPSILON, armPart, bodyBranch, visibleBranch, XiaoYuWaveRig } from './companion-wave-rig.js';
import { MAX_AXIS_DEGREES_PER_SECOND, XIAOYU_UPPER_BODY_V2, motionCapabilities, ownedMotionJoints } from './companion-motion-plan.js';

const MAX_SPEED = MAX_AXIS_DEGREES_PER_SECOND * DEG;
const SIDES = ['left', 'right'];
const GUARD_AXES = ['lift', 'swing', 'twist', 'bend', 'pitch', 'yaw', 'elbow_roll'];
const ROOT_AXES = 6;
const ARM_REST = { lift: 0.09 / DEG, swing: 0, twist: 0, bend: 0.035 / DEG, elbow_roll: 0, pitch: 0, yaw: 0 };
const PRESETS = {
  rest: { left_arm: ARM_REST, right_arm: ARM_REST, expression_head: { pitch: 0, yaw: 0, roll: 0 } },
  listen: { right_arm: { lift: 19, swing: -12, bend: 25, pitch: -8 },
    expression_head: { pitch: -6, yaw: 6, roll: -2 } },
  think: { left_arm: { lift: 18, swing: -10, bend: 38, pitch: -12, yaw: -4 },
    expression_head: { pitch: 4, yaw: -8, roll: 5 } },
};
const ease = t => t * t * (3 - 2 * t);

function presetTracks(pose, plan) {
  if (plan.action === 'nod') {
    const pitch = pose.parts.expression_head.pitch;
    // Positive local X pitches the forward-facing expression down. Both
    // endpoints equal the actual captured angle, including a preceding cue.
    const amplitude = 12 * DEG;
    if (pitch.start + amplitude > 25 * DEG || pitch.start < -25 * DEG
        || amplitude * Math.PI > MAX_SPEED * plan.duration_ms / 1000) return false;
    pitch.sample = frame => frame.finishing ? pitch.start : pitch.start + amplitude * Math.sin(Math.PI * frame.progress) ** 2;
    return true;
  }
  const rest = plan.action === 'rest';
  // smoothstep has peak slope 1.5. Listen/think enter in 45% of the
  // duration, briefly hold, and leave in the final 45%.
  const transitionSeconds = plan.duration_ms / 1000 * (rest ? 1 : 0.45);
  const maxReach = MAX_SPEED * transitionSeconds / 1.5;
  for (const [part, axes] of Object.entries(PRESETS[plan.action])) {
    for (const [axis, degrees] of Object.entries(axes)) {
      const channel = pose.parts[part][axis];
      const change = channel.sign * degrees * DEG - channel.start;
      if (Math.abs(change) > maxReach + 1e-12) return false;
      channel.sample = frame => {
        const p = frame.progress;
        const height = rest ? ease(p) : ease(Math.min(1, Math.min(p, 1 - p) / 0.45));
        return channel.start + change * height;
      };
    }
  }
  return true;
}

function interpolated(points, elapsed) {
  let previous = points[0];
  for (let i = 1; i < points.length; i++) {
    const next = points[i];
    if (elapsed <= next.at) {
      const progress = (elapsed - previous.at) / (next.at - previous.at);
      return previous.angle + (next.angle - previous.angle) * progress;
    }
    previous = next;
  }
  return previous.angle;
}

function keyframeTracks(pose, plan) {
  const part = pose.parts.left_arm ?? pose.parts.right_arm;
  const side = pose.parts.left_arm ? 'left' : 'right';
  const limits = motionCapabilities(XIAOYU_UPPER_BODY_V2).keyframe_axes;
  for (const [joint, axes] of Object.entries(limits)) {
    if (!joint.endsWith('_' + side)) continue;
    for (const [axis, [min, max]] of Object.entries(axes)) {
      const channel = part[axis];
      const degrees = channel.start * channel.sign / DEG;
      if (degrees < min - 1e-9 || degrees > max + 1e-9) return false;
    }
  }
  const timelines = new Map();
  for (const frame of plan.keyframes) {
    for (const axes of Object.values(frame.joints)) {
      for (const [axis, degrees] of Object.entries(axes)) {
        const channel = part[axis];
        let points = timelines.get(channel);
        if (!points) {
          points = [{ at: 0, angle: channel.start }];
          timelines.set(channel, points);
        }
        const previous = points[points.length - 1];
        const angle = degrees * channel.sign * DEG;
        const limit = MAX_SPEED * (frame.at_ms - previous.at) / 1000;
        if (Math.abs(angle - previous.angle) > limit + 1e-12) return false;
        if (frame.at_ms > 0) points.push({ at: frame.at_ms, angle });
      }
    }
  }
  for (const [channel, points] of timelines) {
    channel.sample = frame => interpolated(points, frame.elapsed_ms);
    if (points.some(point => Math.abs(point.angle - channel.start) > POSE_EPSILON)) {
      channel.requiresMovement = true;
      pose.requiresMovement = true;
    }
  }
  return true;
}

export class XiaoYuUpperBodyRig extends XiaoYuWaveRig {
  constructor(refs) {
    super(refs);
    this.parts.left_arm = armPart(refs, -1);
    const head = refs._expressionPivot;
    const path = bodyBranch(refs);
    this.parts.expression_head = {
      attached: () => visibleBranch(...path, refs._yawPivot, refs._pitchPivot, head),
      axes: { pitch: [head, 'x', 1], yaw: [head, 'y', 1], roll: [head, 'z', 1] },
    };
    this.drawnArms = {};
    for (const side of SIDES) {
      const part = this.parts[side + '_arm'];
      const axes = GUARD_AXES.map(axis => part.axes[axis]);
      // These two unadvertised Euler components also affect what the arm
      // looks like. Keep them fixed without exposing them on the wire.
      axes.push([part.axes.bend[0], 'y', 1], [part.axes.pitch[0], 'y', 1]);
      const size = ROOT_AXES + axes.length;
      this.drawnArms[side] = { part, axes,
        values: new Float64Array(size), pending: new Float64Array(size), visible: false, pendingVisible: false };
    }
  }

  _readArm(arm, values) {
    const root = this.root;
    values[0] = root.position.x;
    values[1] = root.position.y;
    values[2] = root.position.z;
    values[3] = root.rotation.y;
    values[4] = root.rotation.x;
    values[5] = root.rotation.z;
    for (let i = 0; i < arm.axes.length; i++) {
      const [node, component, sign] = arm.axes[i];
      values[ROOT_AXES + i] = sign * node.rotation[component];
    }
  }

  beforePresentation() {
    for (const side of SIDES) {
      const arm = this.drawnArms[side];
      arm.pendingVisible = arm.part.attached();
      if (arm.pendingVisible) this._readArm(arm, arm.pending);
    }
  }

  // Keep only successful draws with stable pivots across the renderer call.
  // A nested scene callback may have changed a pivot after it was submitted.
  rememberPresentation() {
    for (const side of SIDES) {
      const arm = this.drawnArms[side];
      arm.visible = arm.pendingVisible && arm.part.attached();
      if (arm.visible) {
        this._readArm(arm, arm.values);
        arm.visible = arm.values.every((value, i) => value === arm.pending[i]);
      }
    }
  }

  sampleGuardPose(side, frozen) {
    const arm = this.drawnArms[side];
    if (!arm?.visible || !arm.part.attached()) return null;
    const values = new Float64Array(arm.values.length);
    this._readArm(arm, values);
    // Both the actual graph and the last rendered sample must still equal the
    // reserved root and arm, including local Euler axes outside the protocol.
    if (!values.every((v, i) => Number.isFinite(v) && v === arm.values[i] && (!frozen || v === frozen.values[i]))) return null;
    const [lift, swing, twist, bend, pitch, yaw] = values.subarray(ROOT_AXES).map(v => v / DEG);
    return { values, x: values[0], z: values[2], yaw: values[3], joints: {
      ['shoulder_' + side]: { owner: 'motion', axes: { lift, swing, twist } },
      ['elbow_' + side]: { owner: 'motion', axes: { bend } },
      ['wrist_' + side]: { owner: 'motion', axes: { pitch, yaw } },
    } };
  }

  supportsProfile(version) {
    if (version === XIAOYU_UPPER_BODY_V2) return Object.values(this.parts).every(part => part.attached());
    return super.supportsProfile(version);
  }

  // The controller supplies a frozen, already validated plan. Resolve node
  // bindings and live first segments synchronously at this new admission.
  prepare(plan) {
    if (plan.action === 'wave') return super.prepare(plan.duration_ms);
    const names = ownedMotionJoints(plan).filter(name => name !== 'root');
    const pose = this.capture(names);
    if (!pose) return null;
    const reachable = plan.action === null ? keyframeTracks(pose, plan) : presetTracks(pose, plan);
    return reachable ? pose : null;
  }
}
