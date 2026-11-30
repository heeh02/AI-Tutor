/**
 * Adapter for A's explicitly pinned companion_motion_c1_v1/v2 proposals.
 * No transport is installed automatically. D/PM supply a pinned, frozen contract
 * and send(operation, JSON, {signal,timeout_ms,contract}) -> {status,body}.
 * This file does not select HTTP routes, credentials, a model, or a device.
 */
import { normalizeBinding, normalizeIdentity, sameBinding } from './companion-motion-controller.js';
import { hasExactFields, isMotionId, motionCapabilities, validateMotionPlan,
  XIAOYU_WAVE_V1, XIAOYU_UPPER_BODY_V2 } from './companion-motion-plan.js';
import { normalizePoseBinding, normalizePoseReservation, POSE_GUARD_VERSION } from './companion-pose-guard.js';

export const C1_VERSION = 'companion_motion_c1_v1';
export const C1_V2_VERSION = 'companion_motion_c1_v2';
const WIRE_RIGS = new Set(['wave_stay_v1', 'named_actions_v1', 'upper_limb_v1']);
const NAMED_ACTIONS = ['rest', 'wave', 'nod', 'listen', 'think'];
const MAX_REGISTRATIONS = 64;
const MAX_REQUESTS = 128;
const LEASE_MS = 5000;
const WIRE_REASONS = new Set(['explicit_cancel', 'preempted', 'hidden', 'unmounted', 'reduced_motion',
  'context_lost', 'character_changed', 'start_pose_unreachable', 'lease_expired']);
const RETIRE_REASONS = new Set(['hidden', 'unmounted', 'reduced_motion', 'context_lost', 'character_changed']);
const UNCONFIRMABLE = new Set(['motion_identity_mismatch', 'motion_renderer_mismatch',
  'motion_renderer_unregistered', 'motion_execution_expired', 'motion_execution_unknown',
  'motion_execution_revoked', 'motion_receipt_out_of_order', 'motion_receipt_conflict', 'motion_execution_terminal',
  'motion_start_pose_epoch', 'motion_start_pose_stale']);
const copy = value => JSON.parse(JSON.stringify(value));
const fail = (code, definitive = false) => Object.assign(new Error(code), { code, definitive });
const validTime = value => Number.isFinite(value) && value >= 0 && value <= Number.MAX_SAFE_INTEGER;
const identityEqual = (left, right) => {
  const a = normalizeIdentity(left), b = normalizeIdentity(right);
  return a !== null && b !== null && JSON.stringify(a) === JSON.stringify(b);
};
const canonicalJson = value => Array.isArray(value) ? value.map(canonicalJson)
  : value !== null && typeof value === 'object' ? Object.fromEntries(Object.keys(value).sort()
    .map(key => [key, canonicalJson(value[key])])) : value;
const sameJson = (a, b) => JSON.stringify(canonicalJson(a)) === JSON.stringify(canonicalJson(b));
const wireRig = version => version === C1_VERSION
  ? { rig_id: 'xiaoyu_lite', rig_version: 'wave_stay_v1', named_actions: ['wave'] }
  : { rig_id: 'xiaoyu_lite', rig_version: 'upper_limb_v1', named_actions: [...NAMED_ACTIONS],
    keyframes: { kind: 'single_arm_v1', sides: ['left', 'right'] } };

function wireBinding(value) {
  if (!hasExactFields(value, ['renderer_instance_id', 'execution_epoch', 'rig_version'])
    || !isMotionId(value.renderer_instance_id) || !Number.isSafeInteger(value.execution_epoch)
    || value.execution_epoch < 1 || !WIRE_RIGS.has(value.rig_version)) return null;
  return Object.freeze({ renderer_instance_id: value.renderer_instance_id,
    execution_epoch: value.execution_epoch, rig_version: value.rig_version });
}

function sameWire(a, b) {
  const left = wireBinding(a), right = wireBinding(b);
  return left !== null && right !== null && JSON.stringify(left) === JSON.stringify(right);
}

export function c1InterruptionReason(reason) {
  if (WIRE_REASONS.has(reason)) return reason;
  if (typeof reason === 'string' && (reason === 'voice' || reason.startsWith('preempted_'))) return 'preempted';
  if (reason === 'offscreen') return 'hidden';
  if (reason === 'renderer_error') return 'context_lost';
  if (['frame_gap', 'invalid_clock', 'clock_regression', 'pose_start_expired', 'pose_guard_invalidated',
    'motion_start_pose_epoch', 'motion_start_pose_stale'].includes(reason)) return 'preempted';
  if (['rig_unavailable', 'unreachable_pose'].includes(reason)) return 'start_pose_unreachable';
  if (['privacy', 'profile', 'profile_changed', 'identity_changed', 'binding_changed', 'disposed', 'stop'].includes(reason)) return 'unmounted';
  return 'explicit_cancel';
}

export class CompanionC1Transport {
  constructor({ robot, send, contract, clock = () => performance.now(),
    wireId = () => `renderer-${crypto.randomUUID()}`, executionId = () => `c1-${crypto.randomUUID()}`, getPredecessor = () => null,
    schedule = (fn, ms) => setTimeout(fn, ms), unschedule = id => clearTimeout(id) } = {}) {
    if (typeof send !== 'function' || typeof robot?.getMotionBinding !== 'function'
      || typeof robot?.getMotionSnapshot !== 'function') throw new TypeError('C1 requires renderer and explicit transport');
    if (![C1_VERSION, C1_V2_VERSION].includes(contract?.version)
      || !/^[0-9a-f]{40}$/.test(contract.commit_sha ?? '')) {
      throw new TypeError('C1 requires an explicit contract version and commit pin');
    }
    this.robot = robot; this.send = send; this.clock = clock; this.wireId = wireId;
    this.executionId = executionId; this.executionIds = new Set();
    this.getPredecessor = getPredecessor; this.schedule = schedule; this.unschedule = unschedule;
    this.contract = Object.freeze({ version: contract.version, commit_sha: contract.commit_sha });
    this.registrations = new Map(); this.wireIds = new Set();
    this.cancelledRequests = new Map(); this.cancellationSaturated = false;
    this.latest = null; this.uncertain = null; this.registrationFlight = null; this.lastNow = -1;
    this.registrationTail = Promise.resolve();
  }

  _now() {
    const now = this.clock();
    if (!validTime(now) || now < this.lastNow) throw fail('invalid_clock');
    this.lastNow = now;
    return now;
  }

  _pin(context) {
    if (context?.contract?.version !== this.contract.version
      || context.contract.commit_sha !== this.contract.commit_sha) throw fail('contract_mismatch');
  }

  _local(context, current = true) {
    this._pin(context);
    const local = normalizeBinding(context);
    const expectedRig = this.contract.version === C1_VERSION ? XIAOYU_WAVE_V1 : XIAOYU_UPPER_BODY_V2;
    if (!local || local.rig_version !== expectedRig) throw fail('unsupported_c1_profile');
    if (current && !sameBinding(this.robot.getMotionBinding(), local)) throw fail('stale_binding');
    return local;
  }

  _current(local, context) {
    this._local({ ...local, contract: context.contract });
    const now = this._now();
    if (context.signal?.aborted) throw fail('cancelled');
    if (context.deadline_ms !== undefined && (!validTime(context.deadline_ms)
      || now >= context.deadline_ms)) throw fail('planning_timeout');
  }

  // A cancellation-ignoring transport never keeps a caller pending forever.
  async _send(operation, body, context, onDispatch = () => {}) {
    this._pin(context);
    const now = this._now();
    const timeout = Math.min(operation === 'plan' ? 90_000 : 10_000,
      context.deadline_ms === undefined ? Infinity : context.deadline_ms - now);
    if (!Number.isFinite(timeout) || timeout <= 0 || context.signal?.aborted) {
      throw Object.assign(fail('cancelled', true), { unsent: true });
    }
    const abort = new AbortController();
    let timer, onAbort, dispatched = false;
    try {
      const result = await new Promise((resolve, reject) => {
        onAbort = () => { abort.abort(); reject(fail('cancelled')); };
        context.signal?.addEventListener('abort', onAbort, { once: true });
        timer = this.schedule(() => { abort.abort(); reject(fail('transport_timeout')); }, timeout);
        Promise.resolve().then(() => {
          if (abort.signal.aborted || context.signal?.aborted) throw fail('cancelled');
          onDispatch();
          dispatched = true;
          return this.send(operation, copy(body), { signal: abort.signal, timeout_ms: timeout, contract: this.contract });
        }).then(resolve, reject);
      });
      this._now();
      if (!Number.isInteger(result?.status) || result.status < 100 || result.status > 599) throw fail('invalid_transport_response');
      if (result.status < 200 || result.status >= 300) {
        const detail = result.body?.detail ?? result.body?.error;
        const code = typeof detail === 'string' && /^[a-z][a-z0-9_]{0,63}$/.test(detail) ? detail : 'remote_rejection';
        throw fail(code, result.status >= 400 && result.status < 500);
      }
      return result.body;
    } catch (error) {
      if (!dispatched && error && typeof error === 'object') {
        error.unsent = true;
        error.definitive = true;
      }
      throw error;
    } finally {
      if (timer !== undefined) this.unschedule(timer);
      if (onAbort) context.signal?.removeEventListener('abort', onAbort);
    }
  }

  _envelope(registration) {
    return { contract_version: this.contract.version, expected_identity: registration.local.identity,
      renderer: registration.wire };
  }

  _response(registration, value, requestId) {
    if (value?.contract_version !== this.contract.version || !identityEqual(value.identity, registration.local.identity)
      || !sameWire(value.renderer, registration.wire)
      || (requestId !== undefined && value.request_id !== requestId)) throw fail('response_binding_mismatch');
  }

  _acceptRegistration(registration, response) {
    const wire = wireBinding(response?.renderer);
    const rig = response?.rig;
    if (!wire || response.contract_version !== this.contract.version
      || !identityEqual(response.identity, registration.local.identity)
      || wire.renderer_instance_id !== registration.body.renderer_instance_id
      || !sameJson(rig, registration.body.rig) || wire.rig_version !== registration.body.rig.rig_version
      || typeof response.replay !== 'boolean') throw fail('invalid_registration');
    registration.wire = wire;
    this.latest = wire;
    if (this.uncertain === registration) this.uncertain = null;
  }

  async _registerRecord(registration, context) {
    const flight = Promise.resolve().then(async () => {
      try { this._acceptRegistration(registration, await this._send('register', registration.body, context,
        () => { registration.dispatched = true; })); }
      catch (error) {
        if (!registration.dispatched || (error.definitive && !error.unsent)) {
          const key = JSON.stringify(registration.local);
          if (this.registrations.get(key) === registration) this.registrations.delete(key);
          if (this.uncertain === registration) this.uncertain = null;
        } else this.uncertain = registration;
        throw error;
      }
    });
    this.registrationFlight = flight;
    try { await flight; } finally { if (this.registrationFlight === flight) this.registrationFlight = null; }
  }

  // Recover only by retrying the exact ambiguous registration body. A fresh
  // page must not guess the server epoch or displace an unseen newer mount.
  _serializeRegistration(operation) {
    const result = this.registrationTail.then(operation);
    this.registrationTail = result.catch(() => {});
    return result;
  }

  reconcileRegistration(context) {
    this._pin(context);
    return this._serializeRegistration(async () => {
      if (this.uncertain) await this._registerRecord(this.uncertain, context);
      return this.latest ? copy(this.latest) : null;
    });
  }

  _registration(local, context) {
    return this._serializeRegistration(() => this._registrationLocked(local, context));
  }

  async _registrationLocked(local, context) {
    if (this.uncertain) await this._registerRecord(this.uncertain, context);
    this._current(local, context);
    const key = JSON.stringify(local);
    let registration = this.registrations.get(key);
    if (registration?.wire) {
      if (registration.retired) throw fail('retired_registration');
      return registration;
    }
    if (this.registrations.size >= MAX_REGISTRATIONS || this.wireIds.size >= MAX_REGISTRATIONS) throw fail('registration_capacity');
    const id = this.wireId();
    if (!isMotionId(id) || this.wireIds.has(id)) throw fail('invalid_wire_id');
    const suppliedPredecessor = this.getPredecessor();
    const predecessor = suppliedPredecessor == null ? this.latest : wireBinding(suppliedPredecessor);
    if (suppliedPredecessor != null && !predecessor) throw fail('invalid_predecessor');
    this.wireIds.add(id);
    registration = { local, wire: null, retired: false, dispatched: false, observationSeq: 0, requests: new Map(),
      body: { contract_version: this.contract.version, expected_identity: local.identity, renderer_instance_id: id,
        rig: wireRig(this.contract.version),
        ...(predecessor ? { replaces_renderer: predecessor } : {}) } };
    this.registrations.set(key, registration);
    await this._registerRecord(registration, context);
    this._current(local, context);
    return registration;
  }

  _requestId(context) {
    if (!isMotionId(context.request_id)) throw fail('c1_request_id_length');
    return context.request_id;
  }

  _rememberCancellation(local, id, retire = false) {
    const key = JSON.stringify(local);
    let record = this.cancelledRequests.get(key);
    if (!record) {
      if (this.cancelledRequests.size >= MAX_REGISTRATIONS) {
        this.cancellationSaturated = true;
        return;
      }
      record = { ids: new Set(), saturated: false, retired: false };
      this.cancelledRequests.set(key, record);
    }
    if (!record.ids.has(id) && record.ids.size >= MAX_REQUESTS) record.saturated = true;
    else record.ids.add(id);
    record.retired ||= retire;
  }

  _requestCurrent(local, id, request = null) {
    const cancellations = this.cancelledRequests.get(JSON.stringify(local));
    if (request?.cancelled || this.cancellationSaturated || cancellations?.saturated || cancellations?.retired
      || cancellations?.ids.has(id)) throw fail('cancelled');
  }

  async plan(context) {
    const local = this._local(context), id = this._requestId(context);
    this._requestCurrent(local, id);
    const capabilities = motionCapabilities(local.rig_version);
    const supported = capabilities?.named_actions.includes(context.action)
      || (context.action === null && this.contract.version === C1_V2_VERSION);
    if (!supported || typeof context.instruction !== 'string' || !context.instruction.trim()
      || [...context.instruction.trim()].length > 300 || typeof context.allow_remote_fallback !== 'boolean') throw fail('invalid_request');
    const registration = await this._registration(local, context);
    this._requestCurrent(local, id);
    if (registration.requests.has(id)) throw fail('request_id_reused');
    if (registration.requests.size >= MAX_REQUESTS) throw fail('request_capacity');
    const request = { id, candidate: null, grant: null, wireExecution: null, safetyDeadline: Infinity,
      startDeadline: Infinity, reservation: null, observation: null, cancelled: false,
      claimTail: Promise.resolve(), receipts: new Map() };
    registration.requests.set(id, request);
    const response = await this._send('plan', { ...this._envelope(registration), request_id: id,
      learner_id: local.identity.learner_id, instruction: context.instruction.trim(),
      allow_remote_fallback: context.allow_remote_fallback }, context,
    () => { this._current(local, context); this._requestCurrent(local, id, request); });
    this._current(local, context);
    this._requestCurrent(local, id, request);
    const candidate = response?.execution;
    this._response(registration, candidate, id);
    const plan = validateMotionPlan(response.plan, id, local.rig_version);
    if (response.request_id !== id || !identityEqual(response.identity, local.identity) || response.rig_version !== 'lite_motion_v1'
      || candidate.status !== 'candidate_ready' || candidate.executed !== false
      || candidate.virtual_only !== true || candidate.actuator_execution !== false
      || !Number.isInteger(candidate.candidate_remaining_ms) || candidate.candidate_remaining_ms <= 0
      || candidate.candidate_remaining_ms > 10_000 || !plan || plan.action !== context.action
      || (this.contract.version === C1_VERSION && plan.duration_ms !== 1200)) throw fail('invalid_candidate');
    request.candidate = plan;
    return { status: 'planned_only', request_id: id };
  }

  _reservePose(registration, request, context) {
    if (request.candidate.action !== null) return;
    this._requestCurrent(registration.local, request.id, request);
    if (!['reserveMotionPose', 'confirmMotionPose', 'releaseMotionPose']
      .every(name => typeof this.robot[name] === 'function')) throw fail('pose_guard_unavailable');
    if (!request.reservation) {
      const result = this.robot.reserveMotionPose({ guard_version: POSE_GUARD_VERSION,
        binding: copy(registration.local), request_id: request.id, plan: copy(request.candidate) });
      const reservation = result?.ok === true ? normalizePoseReservation(result.reservation, request.candidate) : null;
      if (!reservation || reservation.request_id !== request.id
        || !sameBinding(reservation.binding, registration.local)) throw fail('invalid_pose_reservation');
      request.reservation = reservation;
      request.startDeadline = Math.min(request.startDeadline, reservation.expires_at_ms);
    }
    try {
      this._requestCurrent(registration.local, request.id, request);
      this._current(registration.local, context);
      const now = this._now();
      if (now < request.reservation.captured_at_ms || now >= request.startDeadline) throw fail('pose_start_expired');
    } catch (error) {
      // reserveMotionPose may synchronously dispatch a cancellation callback
      // before it returns its newly captured hold to this transport.
      this._releasePose(registration, request, 'explicit_cancel');
      throw error;
    }
  }

  _poseContext(request, context) {
    return request.reservation ? { ...context,
      deadline_ms: Math.min(context.deadline_ms ?? Infinity, request.startDeadline) } : context;
  }

  _releasePose(registration, request, reason) {
    if (!request?.reservation || typeof this.robot.releaseMotionPose !== 'function') return;
    // Release only this exact captured owner; an old response cannot clear a
    // newer request's hold even when both use the same robot element.
    try { this.robot.releaseMotionPose({ guard_version: POSE_GUARD_VERSION,
      binding: copy(registration.local), request_id: request.id,
      reservation_id: request.reservation.reservation_id, reason }); }
    catch { /* The renderer's own bounded reservation timer still applies. */ }
  }

  async _observe(registration, context, request) {
    this._current(registration.local, context);
    // A trajectory's reservation and observation form one capture. Retrying a
    // claim must never replace that sample, change its owner epoch or refresh
    // its 250-ms start window. An ambiguous observe retries its exact body.
    if (request.reservation && request.observation?.accepted) return;
    let observationRecord = request.reservation && request.observation;
    if (!observationRecord) {
      const root = this.robot.getMotionSnapshot()?.rig?.root;
      if (!root || ![root.x, root.y, root.z, root.yaw_deg].every(Number.isFinite)
        || root.x < -1.25 || root.x > 1.25 || root.y !== 0 || root.z < -0.25 || root.z > 1.5) throw fail('invalid_root_pose');
      const yaw = ((root.yaw_deg + 180) % 360 + 360) % 360 - 180;
      if (registration.observationSeq >= Number.MAX_SAFE_INTEGER) throw fail('observation_capacity');
      observationRecord = { accepted: false, body: { ...this._envelope(registration),
        observation_seq: ++registration.observationSeq, position: [root.x, root.y, root.z], yaw_deg: yaw,
        ...(request.reservation ? { joint_pose: copy(request.reservation.joint_pose) } : {}) } };
      if (request.reservation) request.observation = observationRecord;
    }
    const { observation_seq: sequence, position, yaw_deg: yaw, joint_pose: jointPose } = observationRecord.body;
    const sent = this._now();
    const response = await this._send('observe', observationRecord.body, this._poseContext(request, context),
      () => { this._current(registration.local, context); this._requestCurrent(registration.local, request.id, request); });
    this._current(registration.local, context);
    this._requestCurrent(registration.local, request.id, request);
    this._response(registration, response);
    const observation = response.observation;
    const maximumAge = request.reservation ? 250 : 2000;
    if (this._now() - sent > maximumAge || observation?.source !== 'browser_renderer_report'
      || observation.coordinate_space !== 'virtual_scene_root' || observation.observation_seq !== sequence
      || !sameWire(observation.renderer, registration.wire) || JSON.stringify(observation.position) !== JSON.stringify(position)
      || observation.yaw_deg !== yaw || observation.fresh !== true
      || !Number.isInteger(observation.age_ms) || observation.age_ms < 0 || observation.age_ms > maximumAge
      || !sameJson(observation.joint_pose, jointPose)) throw fail('invalid_observation');
    observationRecord.accepted = true;
  }

  async claim(context) {
    const local = this._local(context), id = this._requestId(context);
    this._requestCurrent(local, id);
    const registration = this.registrations.get(JSON.stringify(local));
    const request = registration?.requests.get(id);
    if (!registration?.wire || registration.retired || !request?.candidate || request.cancelled) throw fail('candidate_unavailable');
    // A delayed definitive rejection must not restore its old deadline over a
    // different in-flight attempt's tighter observed lease. Join the per-request
    // queue, including observation, so attempts have one ordered history.
    const flight = request.claimTail.then(() => this._claimLocked(context, local, id, registration, request));
    request.claimTail = flight.catch(() => {});
    return flight;
  }

  async _claimLocked(context, local, id, registration, request) {
    if (registration.retired) throw fail('retired_registration');
    this._requestCurrent(local, id, request);
    this._reservePose(registration, request, context);
    await this._observe(registration, context, request);
    this._current(local, context);
    this._requestCurrent(local, id, request);
    const sent = this._now();
    const lease = this.contract.version === C1_VERSION ? LEASE_MS : request.candidate.duration_ms + 2000;
    const priorDeadline = request.safetyDeadline;
    request.safetyDeadline = Math.min(request.safetyDeadline, sent + lease);
    let response;
    try { response = await this._send('claim', { ...this._envelope(registration), request_id: id }, this._poseContext(request, context),
      () => { this._current(local, context); this._requestCurrent(local, id, request); }); }
    catch (error) {
      if (error.definitive && !request.grant) request.safetyDeadline = priorDeadline;
      throw error;
    }
    this._current(local, context);
    this._requestCurrent(local, id, request);
    this._response(registration, response, id);
    const plan = validateMotionPlan(response.plan, id, local.rig_version);
    if (response.status !== 'authorized' || response.source !== 'server_authorization'
      || response.virtual_only !== true || response.actuator_execution !== false
      || response.receipt_seq !== 0 || response.last_receipt !== null || response.reason !== null
      || response.action !== request.candidate.action || response.duration_ms !== request.candidate.duration_ms
      || typeof response.replay !== 'boolean'
      || !plan || JSON.stringify(plan) !== JSON.stringify(request.candidate)
      || response.execution_id !== `${this.contract.version === C1_VERSION ? 'wave' : 'motion'}-${registration.wire.execution_epoch}-${id}`
      || !Number.isInteger(response.lease_remaining_ms) || response.lease_remaining_ms <= 0
      || response.lease_remaining_ms > lease
      || (!request.reservation && response.pose_binding !== undefined)) throw fail('invalid_authorization');
    const deadline = Math.min(request.safetyDeadline, sent + response.lease_remaining_ms,
      request.grant?.deadline_ms ?? Infinity);
    // Remember even an unusably short observed deadline. A later, faster retry
    // must not revive a lease beyond a cutoff already observed by this client.
    request.safetyDeadline = deadline;
    if (deadline - this._now() < plan.duration_ms) throw fail('lease_too_short');
    if (request.wireExecution && request.wireExecution !== response.execution_id) throw fail('execution_id_reused');
    // The producer embeds up to a 96-char request ID in a longer execution ID.
    // Preserve it exactly on wire, using a stable bounded local alias if needed.
    const execution = request.grant?.execution_id ?? (response.execution_id.length <= 96
      ? response.execution_id : this.executionId());
    if (!isMotionId(execution) || (!request.grant && this.executionIds.has(execution))) throw fail('invalid_execution_alias');
    if (request.reservation) {
      const pose = normalizePoseBinding(request.reservation, plan, response.pose_binding,
        request.observation.body.observation_seq);
      if (!pose || (request.poseProof && !sameJson({ ...pose, start_window_remaining_ms: 0 },
        { ...request.poseProof, start_window_remaining_ms: 0 }))) throw fail('invalid_pose_binding');
      request.startDeadline = Math.min(request.startDeadline,
        request.reservation.expires_at_ms, sent + pose.start_window_remaining_ms);
      if (this._now() >= request.startDeadline) throw fail('pose_start_expired');
      const confirmed = this.robot.confirmMotionPose({ guard_version: POSE_GUARD_VERSION,
        binding: copy(local), request_id: id, reservation_id: request.reservation.reservation_id,
        execution_id: execution, start_deadline_ms: request.startDeadline, pose_binding: copy(pose) });
      if (confirmed?.ok !== true) throw fail('pose_guard_rejected');
      try {
        this._current(local, context);
        this._requestCurrent(local, id, request);
        if (this._now() >= request.startDeadline) throw fail('pose_start_expired');
        if (deadline - this._now() < plan.duration_ms) throw fail('lease_too_short');
      } catch (error) {
        this._releasePose(registration, request, 'preempted');
        throw error;
      }
      request.poseProof = pose;
    }
    const grant = { bridge_version: 'b_renderer_v1', status: 'authorized', ...local,
      request_id: id, execution_id: execution, deadline_ms: deadline, source: 'explicit_user', plan };
    this.executionIds.add(execution);
    request.wireExecution = response.execution_id;
    request.grant = Object.freeze(grant);
    return copy(grant);
  }

  _lookup(context) {
    const local = this._local(context, false), id = this._requestId(context);
    const registration = this.registrations.get(JSON.stringify(local));
    return { local, id, registration, request: registration?.requests.get(id) };
  }

  async receipt(context) {
    const { local, id, registration, request } = this._lookup(context);
    if (!request?.grant || context.execution_id !== request.grant.execution_id
      || context.bridge_version !== 'b_renderer_v1' || context.source !== 'browser_renderer'
      || ![1, 2].includes(context.receipt_seq) || !['started', 'completed', 'interrupted'].includes(context.status)
      || !Number.isFinite(context.elapsed_ms) || context.elapsed_ms < 0 || context.elapsed_ms > request.candidate.duration_ms
      || (context.status === 'started' && (context.receipt_seq !== 1 || context.elapsed_ms <= 0))
      || (context.status === 'completed' && (context.receipt_seq !== 2 || context.elapsed_ms !== request.candidate.duration_ms))
      || (context.status === 'interrupted' ? typeof context.reason !== 'string' : context.reason !== null)) throw fail('invalid_receipt');
    const reason = context.status === 'interrupted' ? c1InterruptionReason(context.reason) : null;
    const body = { ...this._envelope(registration), execution_id: request.wireExecution,
      receipt_seq: context.receipt_seq, status: context.status, ...(reason ? { reason } : {}) };
    const signature = JSON.stringify([body, context.elapsed_ms]);
    const previous = request.receipts.get(context.receipt_seq);
    if (previous && previous !== signature) throw fail('receipt_conflict');
    request.receipts.set(context.receipt_seq, signature);
    const acknowledgement = { ...local, request_id: id, execution_id: context.execution_id, receipt_seq: context.receipt_seq };
    try {
      const response = await this._send('receipt', body, context);
      this._response(registration, response, id);
      const report = response.last_receipt;
      const ordinary = response.status === context.status && response.source === 'browser_renderer_report'
        && response.reason === reason;
      const oldStarted = response.replay === true && context.status === 'started'
        && ((response.status === 'revoked_unconfirmed' && response.source === 'server_revocation')
          || (response.status === 'expired_unconfirmed' && response.source === 'server_lease_expiry'));
      if (response.execution_id !== request.wireExecution || response.virtual_only !== true
        || response.actuator_execution !== false || response.receipt_seq !== context.receipt_seq
        || response.action !== request.candidate.action || response.duration_ms !== request.candidate.duration_ms || (!ordinary && !oldStarted)
        || report?.source !== 'browser_renderer_report' || report.receipt_seq !== context.receipt_seq
        || report.status !== context.status || report.reason !== reason) throw fail('invalid_receipt_ack');
      if (request.reservation) {
        const pose = normalizePoseBinding(request.reservation, request.candidate, response.pose_binding,
          request.observation.body.observation_seq);
        if (!pose || !request.poseProof || pose.start_window_remaining_ms > request.poseProof.start_window_remaining_ms
          || !sameJson({ ...pose, start_window_remaining_ms: 0 },
            { ...request.poseProof, start_window_remaining_ms: 0 })) throw fail('invalid_receipt_ack');
      } else if (response.pose_binding !== undefined) throw fail('invalid_receipt_ack');
      // After revocation/expiry, a replay may still confirm an earlier accepted
      // report. Only that exact report is acknowledged, never the new outcome.
      return { ...acknowledgement, accepted: true, ...(oldStarted ? {
        authority_lost: response.status === 'revoked_unconfirmed' ? 'motion_execution_revoked' : 'motion_execution_expired',
      } : {}) };
    } catch (error) {
      if (error.definitive && UNCONFIRMABLE.has(error.code)) return { ...acknowledgement,
        accepted: false, unconfirmable: true, reason: error.code };
      throw error;
    }
  }

  async cancel(context) {
    const { local, id, registration, request } = this._lookup(context);
    const reason = c1InterruptionReason(context.reason), retiring = RETIRE_REASONS.has(reason);
    // The public cancel port remains locally authoritative before registration
    // or request records exist, and even when every remote response is lost.
    this._rememberCancellation(local, id, retiring);
    if (registration && retiring) {
      registration.retired = true;
      for (const pending of registration.requests.values()) {
        pending.cancelled = true;
        this._releasePose(registration, pending, reason);
      }
    } else if (request) {
      request.cancelled = true;
      this._releasePose(registration, request, reason);
    }
    if (!registration) return { status: 'not_registered' };
    if (!registration.wire) await this.reconcileRegistration(context);
    if (!registration.wire) {
      if (this.registrations.get(JSON.stringify(registration.local)) !== registration) return { status: 'not_registered' };
      throw fail('registration_unconfirmed');
    }
    const response = await this._send('cancel', { ...this._envelope(registration), request_id: id, reason }, context);
    this._response(registration, response, id);
    if (response.virtual_only !== true || response.actuator_execution !== false
      || typeof response.renderer_retired !== 'boolean') throw fail('invalid_cancel_ack');
    if (response.renderer_retired) registration.retired = true;
    return { status: response.status, renderer_retired: response.renderer_retired };
  }

  snapshot() {
    return { contract: this.contract, registrations: this.registrations.size,
      registration_unconfirmed: this.uncertain !== null, latest_renderer: this.latest && copy(this.latest) };
  }
}
