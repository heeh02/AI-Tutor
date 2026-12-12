// B-local custody of one measured starting pose. The robot owns the actual
// arbiter, scene nodes and timer. The transport owns producer observation IDs.
import { normalizeBinding, sameBinding } from './companion-motion-controller.js';
import {
  hasExactFields, isMotionId, MAX_AXIS_DEGREES_PER_SECOND, motionCapabilities,
  ownedMotionJoints, validateMotionPlan, XIAOYU_UPPER_BODY_V2,
} from './companion-motion-plan.js';

export const POSE_GUARD_VERSION = 'b_pose_guard_v1';
const START_WINDOW_MS = 250;
const MAX_REQUESTS = 128;
const BINDING_FIELDS = ['identity', 'renderer_instance_id', 'execution_epoch', 'rig_version'];
const PORT_FIELDS = ['guard_version', 'binding', 'request_id'];
const RESERVED_FIELDS = [...PORT_FIELDS, 'reservation_id'];
const SEAL_FIELDS = [
  'source', 'side', 'observation_seq', 'ownership_epoch', 'sample_age_ms', 'required_joints',
  'start_angles', 'first_frame_ms', 'start_window_remaining_ms',
];
const GRANT_FIELDS = [...BINDING_FIELDS, 'bridge_version', 'request_id', 'execution_id', 'deadline_ms', 'status', 'source', 'plan'];

const reject = reason => ({ ok: false, status: 'rejected', reason });
const success = status => ({ ok: true, status });
const positive = n => Number.isSafeInteger(n) && n > 0;
const time = n => Number.isFinite(n) && n >= 0 && n <= Number.MAX_SAFE_INTEGER;
const budget = n => Number.isInteger(n) && n >= 0 && n <= START_WINDOW_MS;
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

function descriptor(value) {
  return hasExactFields(value, BINDING_FIELDS) ? normalizeBinding(value) : null;
}

function armPlan(plan, requestId) {
  const canonical = validateMotionPlan(plan, requestId, XIAOYU_UPPER_BODY_V2);
  return canonical?.action === null ? canonical : null;
}

function armSide(plan) {
  return ownedMotionJoints(plan).includes('left_arm') ? 'left' : 'right';
}

function normalizeJointPose(raw, plan) {
  if (!hasExactFields(raw, ['ownership_epoch', 'joints']) || !positive(raw.ownership_epoch)) return null;
  const side = armSide(plan);
  const names = ['elbow_' + side, 'shoulder_' + side, 'wrist_' + side];
  if (!hasExactFields(raw.joints, names)) return null;
  const ranges = motionCapabilities(XIAOYU_UPPER_BODY_V2).keyframe_axes;
  const joints = {};
  for (const name of names) {
    const sample = raw.joints[name];
    const axes = Object.keys(ranges[name]);
    if (!hasExactFields(sample, ['owner', 'axes']) || sample.owner !== 'motion'
        || !hasExactFields(sample.axes, axes)) return null;
    const angles = {};
    for (const axis of axes) {
      const value = sample.axes[axis];
      const [min, max] = ranges[name][axis];
      if (!Number.isFinite(value) || value < min || value > max) return null;
      angles[axis] = value === 0 ? 0 : value;
    }
    joints[name] = Object.freeze({ owner: 'motion', axes: Object.freeze(angles) });
  }
  return Object.freeze({ ownership_epoch: raw.ownership_epoch, joints: Object.freeze(joints) });
}

function targetStartAngles(plan, pose) {
  const starts = {};
  for (const frame of plan.keyframes) {
    for (const [joint, targets] of Object.entries(frame.joints)) {
      const angles = starts[joint] ??= {};
      for (const [axis, target] of Object.entries(targets)) {
        if (Object.hasOwn(angles, axis)) continue;
        const start = pose.joints[joint].axes[axis];
        if (Math.abs(target - start) > MAX_AXIS_DEGREES_PER_SECOND * (frame.at_ms / 1000)) return null;
        angles[axis] = start;
      }
    }
  }
  for (const angles of Object.values(starts)) Object.freeze(angles);
  return Object.freeze(starts);
}

function normalizeReservation(raw, plan) {
  if (!plan || !hasExactFields(raw, [...RESERVED_FIELDS, 'captured_at_ms', 'expires_at_ms', 'joint_pose'])
      || raw.guard_version !== POSE_GUARD_VERSION || raw.request_id !== plan.plan_id
      || !isMotionId(raw.reservation_id) || !time(raw.captured_at_ms) || !time(raw.expires_at_ms)
      || raw.expires_at_ms <= raw.captured_at_ms || raw.expires_at_ms - raw.captured_at_ms > START_WINDOW_MS) return null;
  const binding = descriptor(raw.binding);
  if (binding?.rig_version !== XIAOYU_UPPER_BODY_V2) return null;
  const joint_pose = normalizeJointPose(raw.joint_pose, plan);
  if (!joint_pose || !targetStartAngles(plan, joint_pose)) return null;
  return Object.freeze({
    guard_version: POSE_GUARD_VERSION, binding, request_id: plan.plan_id, reservation_id: raw.reservation_id,
    captured_at_ms: raw.captured_at_ms, expires_at_ms: raw.expires_at_ms, joint_pose,
  });
}

export function normalizePoseReservation(raw, plan) {
  return normalizeReservation(raw, armPlan(plan, raw?.request_id));
}

function normalizeSeal(reservation, plan, wire, observationSeq) {
  if (!hasExactFields(wire, SEAL_FIELDS) || wire.source !== 'browser_renderer_report'
      || wire.side !== armSide(plan) || !positive(observationSeq) || wire.observation_seq !== observationSeq
      || wire.ownership_epoch !== reservation.joint_pose.ownership_epoch || wire.first_frame_ms !== plan.keyframes[0].at_ms
      || !budget(wire.sample_age_ms) || !budget(wire.start_window_remaining_ms)
      || wire.start_window_remaining_ms > START_WINDOW_MS - wire.sample_age_ms) return null;
  const angles = targetStartAngles(plan, reservation.joint_pose);
  if (!angles) return null;
  // Rust BTreeMap orders required joints; each member lists only axes that
  // actually occur in the plan, regardless of which frame first addresses it.
  const joints = Object.keys(angles).sort();
  if (!Array.isArray(wire.required_joints) || wire.required_joints.length !== joints.length
      || Object.keys(wire.required_joints).length !== joints.length
      || !hasExactFields(wire.start_angles, joints)) return null;
  for (const [i, joint] of joints.entries()) {
    const axes = Object.keys(angles[joint]);
    if (wire.required_joints[i] !== joint || !hasExactFields(wire.start_angles[joint], axes)
        || axes.some(axis => wire.start_angles[joint][axis] !== angles[joint][axis])) return null;
  }
  return Object.freeze({
    source: wire.source, side: wire.side, observation_seq: observationSeq, ownership_epoch: wire.ownership_epoch,
    sample_age_ms: wire.sample_age_ms, required_joints: Object.freeze(joints), start_angles: angles,
    first_frame_ms: wire.first_frame_ms, start_window_remaining_ms: wire.start_window_remaining_ms,
  });
}

// The transport supplies the sequence it actually sent with this reservation.
// A claim replay may still refer to its original observation.
export function normalizePoseBinding(rawReservation, rawPlan, wire, expectedObservationSeq) {
  const plan = armPlan(rawPlan, rawReservation?.request_id);
  const reservation = normalizeReservation(rawReservation, plan);
  return reservation ? normalizeSeal(reservation, plan, wire, expectedObservationSeq) : null;
}

function view(record) {
  return Object.freeze({
    status: record.status, binding: record.binding, request_id: record.id, reservation_id: record.token,
    plan: record.plan, reservation: record.reservation, execution_id: record.execution, deadline_ms: record.deadline,
  });
}

export class MotionPoseGuard {
  #clock;
  #onRelease;
  #binding = null;
  #highestBinding = -1;
  #lastNow = -1;
  #highestOwner = 0;
  #highestSequence = 0;
  #requests = new Map();
  #executions = new Map();
  #active = null;
  #saturated = false;

  constructor({ clock = () => performance.now(), onRelease = () => {} } = {}) {
    this.#clock = clock;
    this.#onRelease = onRelease;
  }

  bind(value) {
    const binding = descriptor(value);
    if (!binding) return false;
    if (sameBinding(binding, this.#binding)) return true;
    if (binding.execution_epoch <= this.#highestBinding) return false;
    const old = this.#active;
    this.#setBinding(binding);
    this.#highestBinding = binding.execution_epoch;
    if (old) this.#finish(old, 'pose_guard_invalidated');
    return this.#binding === binding;
  }

  invalidate(reason = 'pose_guard_invalidated') {
    const old = this.#active;
    const wasBound = this.#binding !== null;
    this.#setBinding(null);
    if (old) this.#finish(old, reason);
    return wasBound;
  }

  interrupt(reason = 'pose_guard_invalidated') {
    if (!this.#active) return false;
    this.#finish(this.#active, reason);
    return true;
  }

  current() {
    return this.#active ? view(this.#active) : null;
  }

  expire(nowMs = this.#now()) {
    const old = this.#active;
    this.#observe(nowMs);
    return old !== null && old !== this.#active;
  }

  reserve(input, capture) {
    if (!input || !this.#portMatches(input)
        || this.#binding.rig_version !== XIAOYU_UPPER_BODY_V2) return reject('invalid_pose_request');
    const binding = this.#binding;
    const now = this.#now();
    const clockError = this.#observe(now);
    if (binding !== this.#binding) return reject('stale_binding');
    const id = input.request_id;
    const exactRequest = hasExactFields(input, [...PORT_FIELDS, 'plan']);
    const plan = exactRequest ? armPlan(input.plan, id) : null;
    const previous = this.#requests.get(id);
    if (previous) {
      if (clockError) return reject(clockError);
      if (!plan || !same(plan, previous.plan)) return reject('pose_request_reused');
      if (this.#active !== previous || !previous.reservation) return reject(previous.reason ?? 'pose_busy');
      return { ok: true, reservation: previous.reservation };
    }
    if (this.#requests.size >= MAX_REQUESTS) {
      // We cannot retain a new tombstone. Unknown requests may no longer use
      // an unguarded grant on this binding, including this rejected request.
      this.#saturated = true;
      return reject('pose_capacity');
    }
    const token = 'b-pose-' + binding.execution_epoch + '-' + (this.#requests.size + 1);
    const record = {
      id, token, binding, plan, reservation: null, seal: null, execution: null, grantDeadline: null,
      deadline: now + START_WINDOW_MS, status: 'retired', reason: null, reading: false,
    };
    this.#requests.set(id, record);
    if (clockError || !plan || this.#active || !time(record.deadline) || typeof capture !== 'function') {
      record.reason = clockError ?? (!plan ? 'unsupported_plan' : this.#active ? 'pose_busy' : 'invalid_pose_capture');
      return reject(record.reason);
    }
    record.status = 'reserving';
    this.#active = record;
    let sample;
    try { sample = capture(plan, token); } catch { sample = null; }
    this.#observe(this.#now());
    if (this.#active !== record) return reject(record.reason ?? 'pose_guard_invalidated');
    const reservation = normalizeReservation({
      guard_version: POSE_GUARD_VERSION, binding, request_id: id, reservation_id: token,
      captured_at_ms: now, expires_at_ms: record.deadline, joint_pose: sample,
    }, plan);
    if (!reservation || reservation.joint_pose.ownership_epoch <= this.#highestOwner) {
      this.#finish(record, 'pose_guard_invalidated');
      return reject('invalid_pose_capture');
    }
    this.#highestOwner = reservation.joint_pose.ownership_epoch;
    record.reservation = reservation;
    record.status = 'reserved';
    return { ok: true, reservation };
  }

  confirm(input) {
    if (!hasExactFields(input, [...RESERVED_FIELDS, 'execution_id', 'start_deadline_ms', 'pose_binding'])
        || !this.#portMatches(input) || !isMotionId(input.execution_id) || !time(input.start_deadline_ms)) return reject('invalid_pose_seal');
    const now = this.#now();
    const error = this.#observe(now);
    if (error) return reject(error);
    const record = this.#matching(input);
    if (!record || record !== this.#active || !record.reservation) return reject(record?.reason ?? 'pose_unavailable');
    if ((record.execution && record.execution !== input.execution_id)
        || (this.#executions.has(input.execution_id) && this.#executions.get(input.execution_id) !== record)) return reject('pose_execution_reused');
    const seq = record.seal?.observation_seq ?? input.pose_binding?.observation_seq;
    const seal = normalizeSeal(record.reservation, record.plan, input.pose_binding, seq);
    if (!seal || (record.seal && (seal.sample_age_ms !== record.seal.sample_age_ms
        || seal.start_window_remaining_ms > record.seal.start_window_remaining_ms))
        || (!record.seal && seq <= this.#highestSequence)) return reject('invalid_pose_binding');
    this.#highestSequence = seq;
    record.deadline = Math.min(record.deadline, input.start_deadline_ms, now + seal.start_window_remaining_ms);
    record.seal = seal;
    record.execution = input.execution_id;
    this.#executions.set(record.execution, record);
    if (now >= record.deadline) {
      this.#finish(record, 'pose_start_expired');
      return reject('pose_start_expired');
    }
    if (record.status === 'reserved') record.status = 'sealed';
    return success('confirmed');
  }

  release(input) {
    if (!hasExactFields(input, [...RESERVED_FIELDS, 'reason']) || !this.#portMatches(input)
        || !isMotionId(input.reason)) return reject('invalid_pose_release');
    const record = this.#matching(input);
    if (!record) return reject('pose_unavailable');
    if (record === this.#active) this.#finish(record, input.reason);
    return success('released');
  }

  begin(grant, readPose) {
    if (!sameBinding(grant, this.#binding) || !isMotionId(grant.request_id)) return reject('stale_binding');
    const now = this.#now();
    const error = this.#observe(now);
    if (error || !sameBinding(grant, this.#binding)) return reject(error ?? 'stale_binding');
    const record = this.#requests.get(grant.request_id);
    if (!record) return this.#saturated || this.#executions.has(grant.execution_id)
      ? reject('pose_unavailable') : success('unguarded');
    if (record.status === 'retired') return reject(record.reason ?? 'pose_unavailable');
    if (!record.seal || !hasExactFields(grant, GRANT_FIELDS) || grant.bridge_version !== 'b_renderer_v1'
        || grant.status !== 'authorized' || grant.source !== 'explicit_user' || grant.execution_id !== record.execution
        || !time(grant.deadline_ms) || !same(armPlan(grant.plan, grant.request_id), record.plan)) return reject('pose_grant_mismatch');
    if (record.grantDeadline !== null) return grant.deadline_ms === record.grantDeadline ? success('duplicate') : reject('pose_grant_mismatch');
    if (record !== this.#active || record.status !== 'sealed' || record.reading) return reject('pose_unavailable');
    record.reading = true;
    let actual;
    try { actual = normalizeJointPose(readPose(record.plan, record.token), record.plan); } catch { actual = null; }
    record.reading = false;
    this.#observe(this.#now());
    if (this.#active !== record) return reject(record.reason ?? 'pose_guard_invalidated');
    if (!actual || !same(actual, record.reservation.joint_pose)) {
      this.#finish(record, 'pose_guard_invalidated');
      return reject('pose_guard_invalidated');
    }
    record.grantDeadline = grant.deadline_ms;
    record.status = 'starting';
    return success('guarded');
  }

  // Called only after a successfully drawn, positive-progress frame, immediately
  // before the controller creates its started receipt. Never marks a pose started
  // from admission, a timer or a frame-zero readback.
  started(executionId, nowMs = this.#now()) {
    const binding = this.#binding;
    const record = this.#executions.get(executionId);
    const error = this.#observe(nowMs);
    if (error || !binding || binding !== this.#binding || !isMotionId(executionId)) return reject(error ?? 'stale_binding');
    if (!record) return this.#active?.status === 'starting' ? reject('pose_execution_mismatch') : success('unguarded');
    if (record.status === 'started') return success('duplicate');
    if (record !== this.#active || record.status !== 'starting') return reject(record.reason ?? 'pose_unavailable');
    this.#finish(record, 'started', true);
    return success('started');
  }

  #setBinding(binding) {
    this.#binding = binding;
    this.#active = null;
    this.#highestOwner = 0;
    this.#highestSequence = 0;
    this.#requests.clear();
    this.#executions.clear();
    this.#saturated = false;
  }

  #portMatches(input) {
    return input.guard_version === POSE_GUARD_VERSION && isMotionId(input.request_id)
      && sameBinding(descriptor(input.binding), this.#binding);
  }

  #matching(input) {
    const record = this.#requests.get(input.request_id);
    return record && record.token === input.reservation_id && sameBinding(input.binding, record.binding) ? record : null;
  }

  #observe(now) {
    if (!time(now) || now < this.#lastNow) {
      this.interrupt('pose_guard_invalidated');
      return 'invalid_pose_clock';
    }
    this.#lastNow = now;
    if (this.#active && now >= this.#active.deadline) this.#finish(this.#active, 'pose_start_expired');
    return null;
  }

  #now() {
    try { return this.#clock(); } catch { return NaN; }
  }

  #finish(record, reason, started = false) {
    const info = view(record);
    if (record === this.#active) this.#active = null;
    if (!started && (!isMotionId(reason) || reason === 'started')) reason = 'pose_guard_invalidated';
    record.status = started ? 'started' : 'retired';
    record.reason = reason;
    // Close the state transition before notifying the component. A release
    // callback may synchronously cancel a controller or bind a new instance.
    try { this.#onRelease(info, reason, started); } catch { /* state remains closed */ }
  }
}
