// B's normalized, in-browser execution port. A planning response cannot enter
// the state machine. All times use the renderer's local monotonic clock.
const BRIDGE_VERSION = 'b_renderer_v1';
const RIG_VERSION = 'xiaoyu_wave_v1';
const STEP_HZ = 120;
const MAX_PRESENTATION_GAP_MS = 250;
const MAX_GRANTS_PER_BINDING = 128;
const JOINTS = ['root', 'right_arm', 'expression_head'];
const WAVE_JOINTS = ['root', 'right_arm'];
const PRIORITY = ['stop', 'privacy', 'profile', 'voice', 'explicit_user', 'camera_attention', 'ai', 'roaming', 'idle'];
const IDENTITY_KEYS = ['namespace', 'learner_id', 'learner_epoch', 'session_id', 'generation'];
const BINDING_KEYS = ['identity', 'renderer_instance_id', 'execution_epoch', 'rig_version'];
const GRANT_KEYS = [...BINDING_KEYS, 'bridge_version', 'status', 'request_id', 'execution_id', 'deadline_ms', 'source', 'plan'];
const PLAN_KEYS = ['protocol_version', 'plan_id', 'duration_ms', 'action', 'root_motion', 'keyframes'];
const LOCAL_REASONS = new Set([
  'explicit_cancel', 'profile_changed', 'privacy', 'stop', 'voice', 'hidden', 'offscreen',
  'reduced_motion', 'character_changed', 'context_lost', 'unmounted', 'renderer_error', 'rig_unavailable',
  'cancelled', 'disposed', 'identity_changed', 'binding_changed', 'planning_timeout', 'transport_error',
  'invalid_candidate', 'invalid_authorization', 'renderer_rejected', 'profile',
]);
const encoder = new TextEncoder();

function hasFields(value, required) {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    && required.every(key => Object.hasOwn(value, key));
}

function exactFields(value, required) {
  return hasFields(value, required) && Object.keys(value).length === required.length;
}

function identityId(value) {
  // Match the Rust identity's UTF-8 byte limit and rejection of control chars.
  return typeof value === 'string' && value.length > 0 && value.length <= 128
    && !/[\u0000-\u001f\u007f-\u009f\ud800-\udfff]/u.test(value) && encoder.encode(value).length <= 128;
}

function token(value) {
  return typeof value === 'string' && value.length > 0 && value.length <= 96 && !/[^A-Za-z0-9_.:-]/.test(value);
}

function counter(value) {
  return Number.isSafeInteger(value) && value >= 0;
}

function localTime(value) {
  return Number.isFinite(value) && value >= 0 && value <= Number.MAX_SAFE_INTEGER;
}

export function normalizeIdentity(value) {
  if (!exactFields(value, IDENTITY_KEYS) || !['real', 'simulator'].includes(value.namespace)
      || !identityId(value.learner_id) || !identityId(value.session_id)
      || !counter(value.learner_epoch) || !counter(value.generation)) return null;
  return Object.freeze({
    namespace: value.namespace, learner_id: value.learner_id, learner_epoch: value.learner_epoch,
    session_id: value.session_id, generation: value.generation,
  });
}

// Project a binding from either a descriptor or an execution/receipt envelope.
export function normalizeBinding(value) {
  if (!hasFields(value, BINDING_KEYS) || !token(value.renderer_instance_id)
      || !counter(value.execution_epoch) || value.rig_version !== RIG_VERSION) return null;
  const identity = normalizeIdentity(value.identity);
  if (!identity) return null;
  return Object.freeze({
    identity, renderer_instance_id: value.renderer_instance_id, execution_epoch: value.execution_epoch,
    rig_version: RIG_VERSION,
  });
}

function bindingsMatch(left, right) {
  return left !== null && right !== null && left.renderer_instance_id === right.renderer_instance_id
    && left.execution_epoch === right.execution_epoch && left.rig_version === right.rig_version
    && IDENTITY_KEYS.every(key => left.identity[key] === right.identity[key]);
}

export function sameBinding(left, right) {
  return bindingsMatch(normalizeBinding(left), normalizeBinding(right));
}

function supportedWave(plan, requestId) {
  if (!exactFields(plan, PLAN_KEYS) || plan.protocol_version !== 1 || plan.plan_id !== requestId
      || plan.action !== 'wave' || !Array.isArray(plan.keyframes) || plan.keyframes.length !== 0
      || !Number.isInteger(plan.duration_ms) || plan.duration_ms < 1200 || plan.duration_ms > 10000) return false;
  const root = plan.root_motion;
  // Rust serializes Option::None as a JSON null; the normalized example omits it.
  return (exactFields(root, ['kind']) || (exactFields(root, ['kind', 'target']) && root.target === null))
    && root.kind === 'stay';
}

function result(status, reason = null) {
  return { ok: status !== 'rejected', status, reason };
}

function sameGrant(record, grant) {
  // Every other accepted field is fixed by the schema and the current binding.
  return record.request_id === grant.request_id && record.deadline_ms === grant.deadline_ms
    && record.source === grant.source && record.duration_ms === grant.plan.duration_ms;
}

export class MotionExecutionController {
  #clock;
  #onReceipt;
  #binding = null;
  #highestEpoch = -1;
  #lastNow = -1;
  #active = null;
  #claims = new Map();
  #executions = new Map();
  #requests = new Set();

  constructor({ clock = () => performance.now(), onReceipt = () => {} } = {}) {
    this.#clock = clock;
    this.#onReceipt = onReceipt;
  }

  bind(value) {
    const binding = exactFields(value, BINDING_KEYS) ? normalizeBinding(value) : null;
    if (!binding) return result('rejected', 'invalid_binding');
    if (bindingsMatch(binding, this.#binding)) return result('bound');
    if (binding.execution_epoch <= this.#highestEpoch) return result('rejected', 'stale_binding');
    const oldReceipt = this.#terminal('interrupted', 'binding_changed');
    this.#binding = binding;
    this.#highestEpoch = binding.execution_epoch;
    this.#executions.clear();
    this.#requests.clear();
    this.#publish(oldReceipt);
    return this.#binding === binding ? result('bound') : result('rejected', 'stale_binding');
  }

  invalidate(reason) {
    const wasBound = this.#binding !== null;
    const receipt = this.#terminal('interrupted', LOCAL_REASONS.has(reason) ? reason : 'binding_invalidated');
    this.#binding = null;
    // No future bind can reinstate the retired epoch, even with a different mount ID.
    this.#executions.clear();
    this.#requests.clear();
    this.#publish(receipt);
    return wasBound;
  }

  cancel(reason) {
    const receipt = this.#terminal('interrupted', LOCAL_REASONS.has(reason) ? reason : 'explicit_cancel');
    this.#publish(receipt);
    return receipt !== null;
  }

  admit(grant, nowMs = this.#clock(), checkRig) {
    if (!exactFields(grant, GRANT_KEYS) || grant.bridge_version !== BRIDGE_VERSION || grant.status !== 'authorized')
      return result('rejected', 'unauthorized');
    if (!token(grant.request_id) || !token(grant.execution_id) || !localTime(grant.deadline_ms)
        || !['explicit_user', 'ai'].includes(grant.source)) return result('rejected', 'invalid_grant');
    if (!supportedWave(grant.plan, grant.request_id)) return result('rejected', 'unsupported_plan');
    const binding = this.#binding;
    if (!bindingsMatch(binding, normalizeBinding(grant))) return result('rejected', 'stale_binding');
    const clockError = this.#observeTime(nowMs);
    if (clockError) return result('rejected', clockError);
    if (this.#binding !== binding) return result('rejected', 'stale_binding');

    const previous = this.#executions.get(grant.execution_id);
    if (previous) {
      if (!sameGrant(previous, grant)) return result('rejected', 'execution_id_reused');
      if (grant.deadline_ms < nowMs) return result('rejected', 'lease_expired');
      return previous.rejection ? result('rejected', previous.rejection) : result('duplicate');
    }
    if (this.#requests.has(grant.request_id)) return result('rejected', 'request_id_reused');
    if (this.#executions.size >= MAX_GRANTS_PER_BINDING) return result('rejected', 'replay_capacity');

    // Keep both accepted and denied authorization IDs until this binding retires.
    // Evicting an expired ID would allow a duplicate with a changed deadline.
    const record = {
      execution_id: grant.execution_id, request_id: grant.request_id, duration_ms: grant.plan.duration_ms,
      source: grant.source, deadline_ms: grant.deadline_ms, rejection: 'admission_in_progress',
    };
    this.#executions.set(record.execution_id, record);
    this.#requests.add(record.request_id);
    let rejection;
    if (record.deadline_ms <= nowMs) rejection = 'lease_expired';
    else if (record.deadline_ms - nowMs < record.duration_ms) rejection = 'lease_too_short';
    else rejection = this.#admissionBlocker(record.source);
    if (!rejection && checkRig !== undefined) {
      try {
        if (checkRig() !== true) rejection = 'unreachable_pose';
      } catch {
        rejection = 'unreachable_pose';
      }
      // A synchronous rig check must not commit into a mount or owner it lost.
      if (binding !== this.#binding) rejection = 'stale_binding';
      else if (!rejection) rejection = this.#admissionBlocker(record.source);
    }
    record.rejection = rejection;
    if (rejection) return result('rejected', rejection);

    const oldReceipt = this.#terminal('interrupted', 'preempted_' + record.source);
    const active = {
      binding, record, admittedAt: nowMs, lastPresentedAt: nowMs, presentedMs: 0,
      pendingFrame: null, sampledAt: nowMs, receiptSeq: 0,
    };
    this.#active = active;
    this.#publish(oldReceipt);
    return this.#active === active ? result('accepted') : result('rejected', 'interrupted');
  }

  advance(nowMs = this.#clock()) {
    const active = this.#active;
    if (!active || this.#observeTime(nowMs) || this.#active !== active) return null;
    const age = nowMs - active.admittedAt;
    // Absolute ticks avoid frame-rate-dependent integration drift. A non-grid
    // duration has one final fractional step to reach its exact endpoint.
    const ticks = Math.floor(age * STEP_HZ / 1000 + 1e-9);
    const duration = active.record.duration_ms;
    const elapsed = age >= duration ? duration : Math.min(ticks * 1000 / STEP_HZ, duration);
    const frame = Object.freeze({
      elapsed_ms: elapsed, duration_ms: duration, progress: elapsed / duration,
      execution_id: active.record.execution_id, finishing: elapsed === duration,
    });
    active.pendingFrame = frame;
    active.sampledAt = nowMs;
    return frame;
  }

  presented(nowMs = this.#clock()) {
    const active = this.#active;
    if (!active?.pendingFrame || this.#observeTime(nowMs) || this.#active !== active) return false;
    const frame = active.pendingFrame;
    active.pendingFrame = null;
    active.lastPresentedAt = active.sampledAt;
    active.presentedMs = frame.elapsed_ms;
    if (frame.elapsed_ms > 0 && active.receiptSeq === 0) {
      this.#publish(this.#receipt(active, 'started', null));
    }
    if (frame.finishing && this.#active === active) this.#publish(this.#terminal('completed', null));
    return true;
  }

  setSource(source, active, joints) {
    if (!PRIORITY.includes(source) || typeof active !== 'boolean') return false;
    if (!active) {
      this.#claims.delete(source);
      return true;
    }
    const allowed = source === 'camera_attention' ? ['expression_head'] : JOINTS;
    const affected = joints === undefined ? (source === 'roaming' ? ['root'] : allowed) : joints;
    if (!Array.isArray(affected) || affected.length === 0 || affected.length > JOINTS.length
        || !Array.from(affected).every(joint => allowed.includes(joint))) return false;
    this.#claims.set(source, new Set(affected));
    const blocker = this.#active && this.#externalBlocker(this.#active.record.source);
    if (blocker) this.#publish(this.#terminal('interrupted', 'preempted_' + blocker));
    return true;
  }

  owns(source, joint) {
    if (!JOINTS.includes(joint) || !PRIORITY.includes(source)) return false;
    return this.#owner(joint) === source;
  }

  snapshot() {
    const active = this.#active;
    return {
      binding: this.#binding,
      active: active && {
        execution_id: active.record.execution_id, request_id: active.record.request_id, source: active.record.source,
        status: active.receiptSeq ? 'started' : 'accepted', elapsed_ms: active.presentedMs,
        duration_ms: active.record.duration_ms,
      },
      owners: Object.fromEntries(JOINTS.map(joint => [joint, this.#owner(joint)])),
      replay_size: this.#executions.size, replay_capacity: MAX_GRANTS_PER_BINDING,
    };
  }

  #owner(joint) {
    for (const source of PRIORITY) {
      if (this.#claims.get(source)?.has(joint)
          || (this.#active?.record.source === source && WAVE_JOINTS.includes(joint))) return source;
    }
    return 'idle';
  }

  #externalBlocker(source) {
    // An external claim of equal priority (e.g. the offline greet) already
    // owns its joints. An unrelated claim on the expression pivot can coexist.
    for (const candidate of PRIORITY) {
      if (WAVE_JOINTS.some(joint => this.#claims.get(candidate)?.has(joint))) return candidate;
      if (candidate === source) break;
    }
    return null;
  }

  #admissionBlocker(source) {
    const blocker = this.#externalBlocker(source);
    if (blocker) return 'preempted_' + blocker;
    if (this.#active && PRIORITY.indexOf(this.#active.record.source) <= PRIORITY.indexOf(source)) return 'busy';
    return null;
  }

  #observeTime(nowMs) {
    let reason = null;
    if (!localTime(nowMs)) reason = 'invalid_clock';
    else if (nowMs < this.#lastNow) reason = 'clock_regression';
    if (reason) {
      this.#publish(this.#terminal('interrupted', reason));
      return reason;
    }
    this.#lastNow = nowMs;
    const active = this.#active;
    if (active) {
      if (nowMs > active.record.deadline_ms) reason = 'lease_expired';
      else if (nowMs - active.lastPresentedAt > MAX_PRESENTATION_GAP_MS) reason = 'frame_gap';
      if (reason) this.#publish(this.#terminal('interrupted', reason));
    }
    return null;
  }

  #receipt(active, status, reason) {
    return Object.freeze({
      bridge_version: BRIDGE_VERSION, source: 'browser_renderer', ...active.binding,
      request_id: active.record.request_id, execution_id: active.record.execution_id,
      receipt_seq: ++active.receiptSeq, status, reason, elapsed_ms: active.presentedMs,
    });
  }

  #terminal(status, reason) {
    const active = this.#active;
    if (!active) return null;
    this.#active = null;
    return this.#receipt(active, status, reason);
  }

  #publish(receipt) {
    if (!receipt) return;
    try {
      this.#onReceipt(receipt);
    } catch {
      // Receipt delivery is best effort. A failed observer cannot roll back a
      // frame or reopen the local state transition.
    }
  }
}
