const DEG = Math.PI / 180;
const MAX_SPEED = 120 * DEG;
const RAMP = 0.42;
const EASE = 0.125;
const SHOULDER = 48 * DEG;
const ELBOW = 43 * DEG;
const WRIST_SWING = 18 * DEG;
const WAVE_JOINTS = ['shoulder', 'elbow', 'wrist'];

// A constant-speed ramp with short, continuous acceleration/deceleration.
// Its derivative is bounded by 1/(1-EASE). The exit retraces the entry.
function lift(progress) {
  const p = Math.min(progress, 1 - progress) / RAMP;
  if (p >= 1) return 1;
  if (p < EASE) return p * p / (2 * EASE * (1 - EASE));
  if (p > 1 - EASE) return 1 - (1 - p) ** 2 / (2 * EASE * (1 - EASE));
  return (p - EASE / 2) / (1 - EASE);
}

export const XIAOYU_WAVE_RIG = 'xiaoyu_wave_v1';

// These are the procedural Xiao Yu joints, captured before the Xiao Lan rig is
// built. The camera readback pivots are deliberately outside this adapter.
export class XiaoYuWaveRig {
  constructor({ root, _arms, _elbows, _wrists }) {
    const right = _arms.findIndex(arm => arm.userData.side === 1);
    this.root = root;
    this.shoulder = _arms[right];
    this.elbow = _elbows[right];
    this.wrist = _wrists[right];
    this.motion = null;
    this.recovering = false;
  }

  prepare(durationMs) {
    if (!this.shoulder || this.elbow?.parent !== this.shoulder || this.wrist?.parent !== this.elbow) return null;
    const shoulder = this.shoulder.rotation.z;
    const elbow = this.elbow.rotation.z;
    const wrist = this.wrist.rotation.z;
    const { x, y, z } = this.root.position;
    const yaw = this.root.rotation.y;
    if (![x, y, z].every(Number.isFinite) || [this.root, this.shoulder, this.elbow, this.wrist].some(node =>
      ![node.rotation.x, node.rotation.y, node.rotation.z].every(Number.isFinite))) return null;
    if (shoulder < -20 * DEG || shoulder > 110 * DEG || Math.abs(elbow) > 125 * DEG) return null;
    const reach = MAX_SPEED * durationMs / 1000 * RAMP * (1 - EASE);
    // sin²(πp) sin(2πp) peaks at ±3√3/8. Its derivative is at most 2π.
    if (Math.abs(SHOULDER - shoulder) > reach || Math.abs(ELBOW - elbow) > reach
        || Math.abs(wrist) + WRIST_SWING * 3 * Math.sqrt(3) / 8 > 35 * DEG
        || WRIST_SWING * 2 * Math.PI > MAX_SPEED * durationMs / 1000) return null;
    return { shoulder, elbow, wrist, x, y, z, yaw };
  }

  start(executionId, pose, now) {
    this.motion = { executionId, pose, drawn: { shoulder: pose.shoulder, elbow: pose.elbow, wrist: pose.wrist, at: now } };
    this.recovering = false;
  }

  apply(frame, now) {
    if (!this.motion || frame.execution_id !== this.motion.executionId) return false;
    const { pose, drawn } = this.motion;
    const p = frame.progress;
    const height = lift(p);
    const swing = p === 1 ? 0 : Math.sin(Math.PI * p) ** 2 * Math.sin(2 * Math.PI * p);
    const targets = { shoulder: pose.shoulder + (SHOULDER - pose.shoulder) * height,
      elbow: pose.elbow + (ELBOW - pose.elbow) * height, wrist: pose.wrist + WRIST_SWING * swing };
    // Irregular RAFs can cross three simulation ticks in barely two ticks of
    // wall time. Also bound the change between frames actually drawn.
    const limit = MAX_SPEED * Math.max(0, now - drawn.at) / 1000;
    if (frame.finishing && WAVE_JOINTS.some(name => Math.abs(targets[name] - drawn[name]) > limit + 1e-12)) return false;
    for (const name of WAVE_JOINTS) {
      const delta = targets[name] - drawn[name];
      this[name].rotation.z = Math.abs(delta) <= limit + 1e-12 ? targets[name] : drawn[name] + Math.sign(delta) * limit;
    }
    this.root.position.set(pose.x, pose.y, pose.z);
    this.root.rotation.y = pose.yaw;
    return true;
  }

  presented(frame, now) {
    if (this.motion?.executionId !== frame.execution_id) return false;
    for (const name of WAVE_JOINTS) this.motion.drawn[name] = this[name].rotation.z;
    this.motion.drawn.at = now;
    return true;
  }

  release(executionId) {
    if (this.motion?.executionId !== executionId) return;
    // A thrown renderer or lost context can leave unpresented rotations in
    // the scene graph. The next owner must take over the last visible pose.
    for (const name of WAVE_JOINTS) this[name].rotation.z = this.motion.drawn[name];
    this.motion = null;
    this.recovering = true;
  }

  // The next owner supplies its ordinary targets. Take over from the actual
  // last drawn joints even when the action was interrupted near its peak.
  recover(shoulderX, shoulderZ, elbowX, elbowZ, wristX, wristZ, delta) {
    const maxChange = MAX_SPEED * delta;
    let settled = true;
    const move = (joint, axis, target) => {
      const change = target - joint.rotation[axis];
      if (Math.abs(change) <= maxChange) joint.rotation[axis] = target;
      else {
        joint.rotation[axis] += Math.sign(change) * maxChange;
        settled = false;
      }
    };
    move(this.shoulder, 'x', shoulderX);
    move(this.shoulder, 'z', shoulderZ);
    move(this.elbow, 'x', elbowX);
    move(this.elbow, 'z', elbowZ);
    move(this.wrist, 'x', wristX);
    move(this.wrist, 'z', wristZ);
    this.recovering = !settled;
  }

  snapshot() {
    const { x, y, z } = this.root.position;
    return {
      shoulder_z_deg: this.shoulder.rotation.z / DEG,
      elbow_z_deg: this.elbow.rotation.z / DEG,
      wrist_z_deg: this.wrist.rotation.z / DEG,
      root: { x, y, z, yaw_deg: this.root.rotation.y / DEG },
      recovering: this.recovering,
    };
  }
}
