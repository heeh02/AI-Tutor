// Capabilities of the mounted virtual Xiao Yu profiles. The planner's
// lite_motion_v1 constraints alone do not select or authorize a profile.
export const XIAOYU_WAVE_V1 = 'xiaoyu_wave_v1';
export const XIAOYU_UPPER_BODY_V2 = 'xiaoyu_upper_body_v2';
export const MAX_AXIS_DEGREES_PER_SECOND = 120;
export const MOTION_JOINTS = Object.freeze(['root', 'left_arm', 'right_arm', 'expression_head']);

const EMPTY = Object.freeze([]);
const STAY = Object.freeze({ kind: 'stay' });
const LEFT_ARM = Object.freeze(['root', 'left_arm']);
const RIGHT_ARM = Object.freeze(['root', 'right_arm']);
const NAMED_PARTS = Object.freeze({
  rest: MOTION_JOINTS,
  wave: RIGHT_ARM,
  nod: Object.freeze(['root', 'expression_head']),
  listen: Object.freeze(['root', 'right_arm', 'expression_head']),
  think: Object.freeze(['root', 'left_arm', 'expression_head']),
});
const shoulder = Object.freeze({
  lift: Object.freeze([-20, 110]), swing: Object.freeze([-60, 60]), twist: Object.freeze([-45, 45]),
});
const elbow = Object.freeze({ bend: Object.freeze([0, 125]) });
const wrist = Object.freeze({ pitch: Object.freeze([-50, 50]), yaw: Object.freeze([-35, 35]) });
const WAVE = Object.freeze({
  rig_version: XIAOYU_WAVE_V1, named_actions: Object.freeze(['wave']), keyframe_axes: Object.freeze({}),
});
const UPPER_BODY = Object.freeze({
  rig_version: XIAOYU_UPPER_BODY_V2, named_actions: Object.freeze(Object.keys(NAMED_PARTS)),
  keyframe_axes: Object.freeze({
    shoulder_left: shoulder, shoulder_right: shoulder, elbow_left: elbow, elbow_right: elbow,
    wrist_left: wrist, wrist_right: wrist,
  }),
});
const PLAN_FIELDS = ['protocol_version', 'plan_id', 'duration_ms', 'action', 'root_motion', 'keyframes'];

export function motionCapabilities(rigVersion) {
  if (rigVersion === XIAOYU_WAVE_V1) return WAVE;
  if (rigVersion === XIAOYU_UPPER_BODY_V2) return UPPER_BODY;
  return null;
}

export function isMotionId(value) {
  return typeof value === 'string' && value.length > 0 && value.length <= 96 && !/[^A-Za-z0-9_.:-]/.test(value);
}

function record(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

export function hasExactFields(value, fields) {
  if (!record(value)) return false;
  const keys = Object.keys(value);
  return keys.length === fields.length && keys.every(key => fields.includes(key));
}

function targetNames(value, allowed) {
  if (!record(value)) return null;
  const names = Object.keys(value);
  if (!names.length || names.some(name => !Object.hasOwn(allowed, name))) return null;
  // JSON object member order does not alter an authorization.
  return names.sort();
}

function normalizeFrames(frames, duration, axesByJoint) {
  if (frames.length < 1 || frames.length > 16) return null;
  const result = [];
  const previousTargets = new Map();
  let previousTime = -1;
  let side = null;
  let targetCount = 0;
  for (const frame of frames) {
    if (!hasExactFields(frame, ['at_ms', 'joints']) || !Number.isInteger(frame.at_ms)
        || frame.at_ms <= previousTime || frame.at_ms > duration) return null;
    const jointNames = targetNames(frame.joints, axesByJoint);
    if (!jointNames) return null;
    const joints = {};
    for (const joint of jointNames) {
      const jointSide = joint.endsWith('_left') ? 'left' : 'right';
      if (side !== null && jointSide !== side) return null;
      side = jointSide;
      const ranges = axesByJoint[joint];
      const axisNames = targetNames(frame.joints[joint], ranges);
      if (!axisNames) return null;
      targetCount += axisNames.length;
      if (targetCount > 48) return null;
      const axes = {};
      for (const axis of axisNames) {
        const angle = frame.joints[joint][axis];
        const [min, max] = ranges[axis];
        if (!Number.isFinite(angle) || angle < min || angle > max) return null;
        const key = joint + '.' + axis;
        const previous = previousTargets.get(key);
        // Each axis has its own segment, including frames that omit this axis.
        // The renderer must check its first target against the live axis pose.
        if (previous && Math.abs(angle - previous.angle)
            > MAX_AXIS_DEGREES_PER_SECOND * ((frame.at_ms - previous.at) / 1000)) return null;
        previousTargets.set(key, { at: frame.at_ms, angle });
        axes[axis] = angle === 0 ? 0 : angle;
      }
      joints[joint] = Object.freeze(axes);
    }
    previousTime = frame.at_ms;
    result.push(Object.freeze({ at_ms: frame.at_ms === 0 ? 0 : frame.at_ms, joints: Object.freeze(joints) }));
  }
  return Object.freeze(result);
}

// Returns an immutable, canonical copy independent of the adapter's payload.
// No live pose, deadline or authority is implied by static plan validation.
export function validateMotionPlan(plan, requestId, rigVersion) {
  const caps = motionCapabilities(rigVersion);
  if (!caps || !isMotionId(requestId) || !hasExactFields(plan, PLAN_FIELDS)
      || plan.protocol_version !== 1 || plan.plan_id !== requestId || !Number.isInteger(plan.duration_ms)
      || plan.duration_ms < 100 || plan.duration_ms > 10000 || !Array.isArray(plan.keyframes)
      || plan.keyframes.length > 16 || Object.keys(plan.keyframes).length !== plan.keyframes.length) return null;
  const root = plan.root_motion;
  // The baseline Rust serializer may explicitly emit a null target.
  if (!(hasExactFields(root, ['kind']) || (hasExactFields(root, ['kind', 'target']) && root.target === null))
      || root.kind !== 'stay') return null;
  let keyframes = EMPTY;
  if (plan.action === null) {
    if (caps !== UPPER_BODY) return null;
    keyframes = normalizeFrames(plan.keyframes, plan.duration_ms, caps.keyframe_axes);
    if (!keyframes) return null;
  } else if (!caps.named_actions.includes(plan.action) || (caps === WAVE && plan.duration_ms < 1200)
      || plan.keyframes.length) {
    return null;
  }
  return Object.freeze({
    protocol_version: 1, plan_id: requestId, duration_ms: plan.duration_ms,
    action: plan.action, root_motion: STAY, keyframes,
  });
}

// The validated plan is single-sided, so its first targeted joint determines
// the arm for its whole lifetime, including frames that hold that arm still.
export function ownedMotionJoints(plan) {
  if (typeof plan?.action === 'string' && Object.hasOwn(NAMED_PARTS, plan.action)) return NAMED_PARTS[plan.action];
  const first = plan?.action === null && plan.keyframes?.[0]?.joints;
  const joint = first && Object.keys(first)[0];
  if (!joint || !Object.hasOwn(UPPER_BODY.keyframe_axes, joint)) return EMPTY;
  return joint.endsWith('_left') ? LEFT_ARM : RIGHT_ARM;
}
