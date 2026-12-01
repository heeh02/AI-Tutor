import { DEG, POSE_EPSILON, armPart, bodyBranch, localDegrees, visibleBranch, XiaoYuWaveRig } from './companion-wave-rig.js';
import { MAX_AXIS_DEGREES_PER_SECOND, XIAOYU_UPPER_BODY_V2, motionCapabilities, ownedMotionJoints } from './companion-motion-plan.js';

const MAX_SPEED = MAX_AXIS_DEGREES_PER_SECOND * DEG;
const SIDES = ['left', 'right'];
const XYZ = ['x', 'y', 'z'];
const TRANSFORM_SIZE = 9; // parent-local position XYZ, Euler XYZ, scale XYZ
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
    pitch.requiresMovement = true;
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
      const target = channel.sign * degrees * DEG;
      const change = target - channel.start;
      if (Math.abs(change) > maxReach + 1e-12) return false;
      channel.requiresMovement = Math.abs(change) > POSE_EPSILON;
      channel.sample = frame => {
        if (frame.finishing) return rest ? target : channel.start;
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
    if (elapsed === next.at) return next.angle;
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
      const degrees = localDegrees(channel.start, channel.sign);
      if (degrees < min || degrees > max) return false;
    }
  }
  const timelines = new Map();
  for (const frame of plan.keyframes) {
    for (const axes of Object.values(frame.joints)) {
      for (const [axis, degrees] of Object.entries(axes)) {
        const channel = part[axis];
        let points = timelines.get(channel);
        if (!points) {
          points = [{ at: 0, angle: channel.start, degrees: localDegrees(channel.start, channel.sign) }];
          timelines.set(channel, points);
        }
        const previous = points[points.length - 1];
        const angle = degrees === previous.degrees ? previous.angle : degrees * channel.sign * DEG;
        const limit = MAX_AXIS_DEGREES_PER_SECOND * ((frame.at_ms - previous.at) / 1000);
        if (Math.abs(degrees - previous.degrees) > limit) return false;
        if (frame.at_ms > 0) points.push({ at: frame.at_ms, angle, degrees });
      }
    }
  }
  for (const [channel, points] of timelines) {
    channel.sample = frame => interpolated(points, frame.elapsed_ms);
    if (points.some(point => Math.abs(point.angle - channel.start) > POSE_EPSILON)) {
      channel.requiresMovement = true;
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
      pivots: [head],
      axes: { pitch: [head, 'x', 1], yaw: [head, 'y', 1], roll: [head, 'z', 1] },
    };
    this.drawnArms = {};
    this.pendingPresentation = null;
    for (const side of SIDES) {
      const part = this.parts[side + '_arm'];
      const size = part.path.length * TRANSFORM_SIZE;
      this.drawnArms[side] = { part,
        values: new Float64Array(size), pending: new Float64Array(size), visible: false, pendingVisible: false };
    }
  }

  _readArm(arm, values) {
    let i = 0;
    for (const node of arm.part.path) {
      values[i++] = node.position.x; values[i++] = node.position.y; values[i++] = node.position.z;
      values[i++] = node.rotation.x; values[i++] = node.rotation.y; values[i++] = node.rotation.z;
      values[i++] = node.scale.x; values[i++] = node.scale.y; values[i++] = node.scale.z;
    }
  }

  beforePresentation() {
    const ticket = this.pendingPresentation = {};
    for (const side of SIDES) {
      const arm = this.drawnArms[side];
      arm.pendingVisible = arm.part.attached();
      if (arm.pendingVisible) this._readArm(arm, arm.pending);
    }
    return ticket;
  }

  // Keep only successful draws with stable pivots across the renderer call.
  // A nested scene callback may have changed a pivot after it was submitted.
  rememberPresentation(ticket = this.pendingPresentation) {
    if (!ticket || ticket !== this.pendingPresentation) return false;
    this.pendingPresentation = null;
    for (const side of SIDES) {
      const arm = this.drawnArms[side];
      arm.visible = arm.pendingVisible && arm.part.attached();
      if (arm.visible) {
        this._readArm(arm, arm.values);
        arm.visible = arm.values.every((value, i) => value === arm.pending[i]);
      }
    }
    return true;
  }

  sampleGuardPose(side, frozen) {
    const arm = this.drawnArms[side];
    if (!arm?.visible || !arm.part.attached()) return null;
    const values = new Float64Array(arm.values.length);
    this._readArm(arm, values);
    // Both the actual graph and the last rendered sample must still equal the
    // reserved root and arm, including local Euler axes outside the protocol.
    if (!values.every((v, i) => Number.isFinite(v) && v === arm.values[i] && (!frozen || v === frozen.values[i]))) return null;
    const axesByJoint = motionCapabilities(XIAOYU_UPPER_BODY_V2).keyframe_axes;
    const joints = {};
    for (const [i, role] of ['shoulder', 'elbow', 'wrist'].entries()) {
      const name = role + '_' + side;
      const node = arm.part.pivots[i];
      const axes = {};
      for (const axis of Object.keys(axesByJoint[name])) {
        const [, component, sign] = arm.part.axes[axis];
        axes[axis] = localDegrees(node.rotation[component], sign);
      }
      joints[name] = { owner: 'motion', axes };
    }
    return { values, x: this.root.position.x, z: this.root.position.z, yaw: this.root.rotation.y, joints };
  }

  describeCoordinates(side) {
    const sample = this.sampleGuardPose(side);
    if (!sample) return null;
    const { part } = this.drawnArms[side];
    const path = part.path.map((node, index) => ({ node: node.name, parent: index ? part.path[index - 1].name : null,
      position: node.position.toArray(), rotation_rad: XYZ.map(axis => node.rotation[axis]), scale: node.scale.toArray() }));
    const joints = {};
    for (const [name, sampleJoint] of Object.entries(sample.joints)) {
      joints[name] = Object.fromEntries(Object.keys(sampleJoint.axes).map(axis => {
        const [, component, sign] = part.axes[axis];
        return [axis, { component, sign, degrees: sampleJoint.axes[axis] }];
      }));
    }
    return { version: 'xiaoyu_joint_coordinates_v1', side, space: 'parent_local', euler_order: 'XYZ',
      length_unit: 'scene_unit', wire_angle_unit: 'degree', path, joints };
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
