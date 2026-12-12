/**
 * Optional async coordinator for the renderer's local execution port.
 *
 * A production adapter must implement the PM-frozen C1 contract. This module
 * defines no HTTP routes and never turns a planned_only response into a grant.
 * `plan` returns {status:'planned_only',request_id}; `claim` looks up that saved
 * request (no plan body is sent back) and returns a b_renderer_v1 authorization.
 * Deadlines use the injected local monotonic clock. The adapter charges the full
 * claim round trip when mapping a server lease to deadline_ms.
 */
import { normalizeIdentity, normalizeBinding, sameBinding } from './companion-motion-controller.js';
import { motionCapabilities, validateMotionPlan } from './companion-motion-plan.js';

const PLAN_BUDGET_MS = 90_000;
const RECEIPT_TIMEOUT_MS = 10_000;
const MAX_RECEIPTS = 64;
const MAX_REQUEST_IDS = 1024;
const OWNER_VERSION = 'b_motion_owner_v1';
const C1_VERSIONS = ['companion_motion_c1_v1', 'companion_motion_c1_v2'];
const SAFE_REASONS = new Set([
  'cancelled', 'disposed', 'identity_changed', 'binding_changed', 'planning_timeout',
  'transport_error', 'invalid_candidate', 'invalid_authorization', 'renderer_rejected',
  'voice', 'hidden', 'offscreen', 'reduced_motion', 'character_changed', 'context_lost',
  'privacy', 'profile', 'profile_changed', 'renderer_error', 'stop', 'unmounted', 'explicit_cancel', 'preempted',
  'pose_guard_invalidated',
  'authentication_required', 'request_rejected', 'unconfirmed',
]);
const START_POSE_REJECTIONS = new Set(['motion_start_pose_epoch', 'motion_start_pose_stale',
  'motion_execution_revoked', 'motion_execution_expired']);
const LOST_OWNER = new Set(['motion_identity_mismatch', 'motion_renderer_mismatch', 'motion_renderer_unregistered',
  'motion_execution_unknown', 'motion_execution_terminal']);
const safeReason = value => SAFE_REASONS.has(value) ? value : 'cancelled';
const clone = value => JSON.parse(JSON.stringify(value));
const token = value => typeof value === 'string' && /^[A-Za-z0-9_.:-]{1,96}$/.test(value);
const clockValue = value => Number.isFinite(value) && value >= 0;
const aborted = reason => Object.assign(new Error(reason), { name: 'AbortError' });
const heldBinding = robot => typeof robot.getMotionSnapshot === 'function'
  ? normalizeBinding(robot.getMotionSnapshot()?.binding) : normalizeBinding(robot.getMotionBinding());

function abortable(operation, signal) {
  if (signal.aborted) return Promise.reject(aborted('cancelled'));
  return new Promise((resolve, reject) => {
    const onAbort = () => { cleanup(); reject(aborted('cancelled')); };
    const cleanup = () => signal.removeEventListener('abort', onAbort);
    signal.addEventListener('abort', onAbort, { once: true });
    // Retain handlers even if an adapter ignores abort and resolves much later.
    Promise.resolve().then(() => {
      if (signal.aborted) throw aborted('cancelled');
      return operation();
    }).then(
      value => { cleanup(); resolve(value); },
      error => { cleanup(); reject(error); },
    );
  });
}

export class CompanionExecutionBridge {
  constructor({ robot, transport, contract = null,
    clock = () => performance.now(), onEvent = () => {},
    requestId = () => `motion-${crypto.randomUUID()}`,
    schedule = (fn, delay) => setTimeout(fn, delay), unschedule = id => clearTimeout(id) } = {}) {
    for (const name of ['getMotionBinding', 'bindMotion', 'executeMotion', 'cancelMotion',
      'invalidateMotion', 'addEventListener', 'removeEventListener']) {
      if (typeof robot?.[name] !== 'function') throw new TypeError(`Missing renderer method: ${name}`);
    }
    this.robot = robot;
    this.transport = transport;
    const revision = contract?.contract_revision ?? contract?.commit_sha;
    this.contract = contract && typeof contract.version === 'string'
      && contract.version.length > 0 && contract.version.length <= 64
      && /^[0-9a-f]{40}$/.test(revision ?? '') && (contract.commit_sha == null || contract.commit_sha === revision)
      ? Object.freeze({ version: contract.version, [contract.contract_revision == null ? 'commit_sha' : 'contract_revision']: revision }) : null;
    this.clock = clock;
    this.onEvent = onEvent;
    this.requestId = requestId;
    this.schedule = schedule;
    this.unschedule = unschedule;
    this.binding = null;
    const ownerMethods = ['acquireMotionOwner', 'releaseMotionOwner', 'ownsMotionOwner', 'updateMotionOwner', 'getMotionOwnerState'];
    this.managed = ownerMethods.some(name => typeof robot[name] === 'function');
    if (this.managed && !ownerMethods
      .every(name => typeof robot[name] === 'function')) throw new TypeError('Incomplete renderer owner port');
    this.ownerId = `coordinator-${crypto.randomUUID()}`;
    this.ownerToken = null;
    this.ownerState = null;
    this.acquiring = null;
    this.registered = false;
    this.pending = null;
    this.disposed = false;
    this.usedRequests = new Set();
    this.executions = new Map();
    this.outbox = [];
    this.receiptOwners = new WeakMap();
    this.flushing = null;
    const fromElement = event => (event.composedPath()[0] ?? event.target) === robot;
    this._onBinding = event => { if (fromElement(event)) this._bindingChanged(event.detail?.reason); };
    this._onReceipt = event => { if (fromElement(event)) this._receipt(event.detail); };
    robot.addEventListener('motion-binding-change', this._onBinding);
    robot.addEventListener('motion-receipt', this._onReceipt);
  }

  _emit(event) {
    // A consumer's diagnostics callback must never break local cancellation.
    try { this.onEvent(clone(event)); } catch { /* No state transition depends on diagnostics. */ }
  }

  _reject(reason, request_id, binding = this.binding) {
    const result = { ok: false, status: 'rejected', reason, ...(request_id ? { request_id } : {}) };
    this._emit({ ...result, binding });
    return result;
  }

  _owns(binding, capability) {
    return sameBinding(this.binding, binding) && this.ownerToken === capability
      && (!this.managed || this.robot.ownsMotionOwner(capability));
  }

  _state(phase, binding, capability, request_id = null, execution_id = null, outcome = null, reason = null) {
    if (!this._owns(binding, capability)) return false;
    const change = { phase, request_id, execution_id, outcome, reason };
    if (this.managed) {
      const matches = current => sameBinding(current?.binding, binding)
        && Object.keys(change).every(key => current[key] === change[key]);
      if (!matches(this.robot.getMotionOwnerState())
        && !this.robot.updateMotionOwner(capability, change)) return false;
      // A terminal listener can start a different request on this *same*
      // capability before the element returns. Preserve that newer state.
      if (!matches(this.robot.getMotionOwnerState())) return false;
    }
    // A synchronous state listener can dispose or bind a successor.
    if (!this._owns(binding, capability)) return false;
    this.ownerState = { owner_version: OWNER_VERSION, contract_version: this._ownerContract(),
      rig_version: binding.rig_version, binding, ...change };
    this._emit({ kind: 'owner_state', ...this.ownerState });
    return this._owns(binding, capability);
  }

  _ownerContract() {
    return C1_VERSIONS.includes(this.contract?.version) ? this.contract.version : 'b_renderer_v1';
  }

  _retired(binding, reason) {
    if (this.binding || !binding || !sameBinding(this.ownerState?.binding, binding)) return;
    this.ownerState = { ...this.ownerState, phase: 'retired', reason,
      outcome: this.ownerState.outcome ?? (this.ownerState.request_id ? 'unknown' : null) };
    this._emit({ kind: 'owner_state', ...this.ownerState });
  }

  bind(identity) {
    if (this.disposed) return this._reject('disposed');
    const normalized = normalizeIdentity(identity);
    if (!normalized) return this._reject('invalid_identity');
    const descriptor = this.robot.getMotionBinding();
    if (!descriptor) return this._reject('renderer_unavailable');
    if (descriptor.identity !== null && !sameBinding(this.binding, descriptor)) {
      return this._reject('binding_owned');
    }
    const candidate = normalizeBinding({ ...descriptor, identity: normalized });
    if (!candidate) return this._reject('invalid_binding');
    if (sameBinding(candidate, descriptor) && this._owns(candidate, this.ownerToken)) {
      return { ok: true, status: 'bound', binding: clone(candidate) };
    }
    if (this.binding && !sameBinding(this.binding, candidate)) this.cancel('identity_changed');
    // Cancellation may rotate the local epoch; always re-read the real mount.
    const current = this.robot.getMotionBinding();
    if (!current) return this._reject('renderer_unavailable');
    // Cancellation dispatches synchronously; another owner can acquire the
    // new descriptor in that event before control returns to this caller.
    if (current.identity !== null && !sameBinding(this.binding, current)) return this._reject('binding_owned');
    const binding = normalizeBinding({ ...current, identity: normalized });
    if (!binding) return this._reject('invalid_binding');
    if (this.acquiring) return this._reject('binding_owned');
    const attempt = {};
    this.acquiring = attempt;
    let result;
    try {
      result = this.managed ? this.robot.acquireMotionOwner({ owner_version: OWNER_VERSION,
        owner_id: this.ownerId, contract_version: this._ownerContract(), rig_version: binding.rig_version, binding })
        : this.robot.bindMotion(binding);
    } finally {
      if (this.acquiring === attempt) this.acquiring = null;
    }
    if (!result?.ok) return this._reject(result?.reason ?? 'binding_rejected');
    const capability = this.managed ? result.token : null;
    if (attempt.cancelled || this.disposed || !sameBinding(this.robot.getMotionBinding(), binding)
      || (this.managed && (typeof capability !== 'string' || !this.robot.ownsMotionOwner(capability)))) {
      if (this.managed && this.robot.ownsMotionOwner(capability)) this.robot.releaseMotionOwner(capability, 'binding_changed');
      return this._reject(this.disposed ? 'disposed' : 'binding_rejected');
    }
    this.binding = binding;
    this.ownerToken = capability;
    this.registered = typeof this.transport?.register !== 'function';
    this._state(this.registered ? 'ready' : 'registering', binding, capability);
    if (!this._owns(binding, capability)) return this._reject('binding_rejected');
    this._emit({ kind: 'binding', binding });
    return this._owns(binding, capability) ? { ok: true, status: 'bound', binding: clone(binding) }
      : this._reject('binding_rejected');
  }

  _current(pending) {
    const now = this.clock();
    return !this.disposed && this.pending === pending && !pending.abort.signal.aborted
      && clockValue(now) && now >= pending.started_at_ms && now < pending.deadline_ms
      && this._owns(pending.binding, pending.capability)
      && sameBinding(this.robot.getMotionBinding(), pending.binding);
  }

  requestWave(options = {}) {
    return this.requestMotion({ ...options, action: 'wave' });
  }

  async requestMotion({ action = 'wave', instruction = {
    wave: '轻轻挥一下手', rest: '放松到休息姿态', nod: '轻轻点一下头',
    listen: '做一个简短的聆听动作', think: '做一个简短的思考动作',
  }[action] ?? '做一个简短的单臂动作', allow_remote_fallback = false,
    binding: expectedBinding = this.binding, sceneStep = null, sceneDeadline = null } = {}) {
    if (this.disposed) return this._reject('disposed');
    if (!this.contract) return this._reject('contract_unavailable');
    if (!['plan', 'claim', 'cancel', 'receipt'].every(name => typeof this.transport?.[name] === 'function')) {
      return this._reject('transport_unavailable');
    }
    if (this.pending || [...this.executions.values()].some(value => !value.terminal)) return this._reject('busy');
    if (this.outbox.length + 2 > MAX_RECEIPTS) return this._reject('receipt_backpressure');
    if (this.usedRequests.size >= MAX_REQUEST_IDS) return this._reject('request_capacity');
    if (typeof instruction !== 'string' || !instruction.trim()
      || [...instruction.trim()].length > 300 || typeof allow_remote_fallback !== 'boolean') {
      return this._reject('invalid_request');
    }
    const binding = normalizeBinding(expectedBinding);
    if (!binding || !this._owns(binding, this.ownerToken)
      || !sameBinding(binding, this.robot.getMotionBinding())) return this._reject('stale_binding');
    const capabilities = motionCapabilities(binding.rig_version);
    if (!(typeof action === 'string' && capabilities?.named_actions.includes(action))
      && !(action === null && Object.keys(capabilities?.keyframe_axes ?? {}).length > 0)) {
      return this._reject('unsupported_action');
    }
    const started = this.clock();
    if (!clockValue(started)) return this._reject('invalid_clock');
    if (sceneStep && (action !== 'wave' || typeof this.transport.adoptSceneWave !== 'function'
        || !clockValue(sceneDeadline) || sceneDeadline <= started)) return this._reject('invalid_scene_wave');
    const id = sceneStep ? sceneStep.step_id : this.requestId();
    if (!token(id) || this.usedRequests.has(id)) return this._reject('invalid_request_id');
    this.usedRequests.add(id);
    const capability = this.ownerToken;
    const pending = { request_id: id, binding, capability, action, started_at_ms: started,
      deadline_ms: Math.min(started + PLAN_BUDGET_MS, sceneStep ? sceneDeadline : Infinity), abort: new AbortController(), timer: null,
      reason: null };
    this.pending = pending;
    pending.timer = this.schedule(() => {
      if (this.pending === pending) this.cancel('planning_timeout');
    }, pending.deadline_ms - started);
    const context = { ...clone(binding), request_id: id, action, contract: this.contract,
      signal: pending.abort.signal, started_at_ms: started, deadline_ms: pending.deadline_ms,
      ...(capability ? { owner_token: capability } : {}) };
    try {
      if (!this.registered) {
        const registration = await abortable(() => this.transport.register(context, { recover: true }), pending.abort.signal);
        if (!this._current(pending)) return this._stale(pending);
        if (registration?.status !== 'registered' || !sameBinding(registration.binding, binding)) {
          throw Object.assign(new Error('Unconfirmed registration'), { operation: 'register', delivery: 'unconfirmed' });
        }
        this.registered = true;
        if (!this._state('ready', binding, capability)) return this._stale(pending);
      }
      if (!this._current(pending)) return this._stale(pending);
      if (!this._state('planning', binding, capability, id) || !this._current(pending)) return this._stale(pending);
      this._emit({ kind: 'planning', binding, request_id: id, action });
      const candidate = await abortable(() => sceneStep
        ? this.transport.adoptSceneWave(context, sceneStep)
        : this.transport.plan({ ...context, instruction: instruction.trim(), allow_remote_fallback }), pending.abort.signal);
      if (!this._current(pending)) return this._stale(pending);
      if (candidate?.status !== 'planned_only' || candidate.request_id !== id) {
        this.cancel('invalid_candidate');
        return this._reject('invalid_candidate', id);
      }
      this._emit({ kind: 'planned_only', binding, request_id: id });
      const grant = await abortable(() => this.transport.claim({ ...context,
        claim_started_at_ms: this.clock() }, { recover: true }), pending.abort.signal);
      if (!this._current(pending)) return this._stale(pending);
      const plan = validateMotionPlan(grant?.plan, id, binding.rig_version);
      if (grant?.bridge_version !== 'b_renderer_v1' || grant.status !== 'authorized'
        || grant.source !== 'explicit_user' || grant.request_id !== id || !token(grant.execution_id)
        || !sameBinding(grant, binding) || !plan || plan.action !== pending.action) {
        this.cancel('invalid_authorization');
        return this._reject('invalid_authorization', id);
      }
      if (this.executions.has(grant.execution_id)) {
        this.cancel('invalid_authorization');
        return this._reject('duplicate_execution_id', id);
      }
      if (!this._state('claimed', binding, capability, id, grant.execution_id) || !this._current(pending)) return this._stale(pending);
      // Install receipt ownership before entering the renderer: admission may
      // synchronously interrupt, and those receipts still need delivery.
      const execution = { binding, capability, request_id: id, execution_id: grant.execution_id,
        duration_ms: plan.duration_ms, lastElapsed: 0, lastSeq: 0, terminal: false };
      this.executions.set(grant.execution_id, execution);
      const result = this.robot.executeMotion(clone({ ...grant, plan }), capability ?? undefined);
      // Admission can synchronously emit a receipt or a binding change. A
      // listener may already have retired this click and started another one.
      if (!this._current(pending)) return this._stale(pending);
      if (!result?.ok || result.status !== 'accepted' || execution.terminal) {
        if (!execution.terminal) this.executions.delete(grant.execution_id);
        this.cancel('renderer_rejected');
        return this._reject('renderer_rejected', id);
      }
      this.unschedule(pending.timer);
      this.pending = null;
      this._emit({ kind: 'authorized', binding, request_id: id, execution_id: grant.execution_id });
      return { ok: true, status: 'accepted', request_id: id, execution_id: grant.execution_id,
        ...(sceneStep ? { deadline_ms: grant.deadline_ms } : {}) };
    } catch (error) {
      const issue = !pending.reason && error?.delivery;
      const reason = pending.reason ?? issue ?? 'transport_error';
      if (issue && this.pending === pending) {
        this._state('terminal', binding, capability, id, null, issue === 'request_rejected' ? 'rejected' : 'unknown', reason);
        this._emit({ kind: 'transport_issue', binding, request_id: id, operation: error.operation,
          status: issue, http_status: error.http_status ?? null });
      }
      if (this.pending === pending) this.#cancel(reason, !(sceneStep && issue === 'unconfirmed'));
      if (issue === 'unconfirmed') {
        return { ok: false, status: 'unconfirmed', reason, request_id: id };
      }
      return this._reject(reason, id, binding);
    } finally {
      this.unschedule(pending.timer);
      if (this.pending === pending) this.pending = null;
    }
  }

  _stale(pending) {
    if (this.pending === pending) this.cancel(this.clock() >= pending.deadline_ms
      ? 'planning_timeout' : 'binding_changed');
    return this._reject(pending.reason ?? 'binding_changed', pending.request_id, pending.binding);
  }

  _cancelRemote(binding, request_id, reason, capability) {
    if (typeof this.transport?.cancel !== 'function') return;
    // A lifecycle cancellation may retire the server mount and make even its
    // real interrupted receipt inadmissible. Give only this request's already
    // observed terminal a bounded opportunity. Pending model cancellation must
    // not wait for an unrelated old receipt or a whole queue's retry budgets.
    const deliver = async () => {
      await this._terminalOpportunity(binding, request_id);
      const abort = new AbortController();
      const timer = this.schedule(() => abort.abort(), RECEIPT_TIMEOUT_MS);
      try {
        return await abortable(() => this.transport.cancel({ ...clone(binding), request_id,
          reason, contract: this.contract, signal: abort.signal }, { recover: true, owner_token: capability }), abort.signal);
      } finally { this.unschedule(timer); }
    };
    void deliver().then(
      result => this._emit({ kind: 'cancel_delivery', binding, request_id,
        status: ['not_registered', 'unconfirmed'].includes(result?.status) ? result.status : 'sent' }),
      error => this._emit({ kind: 'cancel_delivery', binding, request_id, status: 'unconfirmed',
        ...(error?.delivery ? { reason: error.delivery } : {}) }),
    );
  }

  async _terminalOpportunity(binding, request_id) {
    if (!this.outbox.some(receipt => receipt.request_id === request_id && sameBinding(receipt, binding)
      && receipt.status !== 'started')) return;
    let timer;
    try {
      await Promise.race([this.flushReceipts(), new Promise(resolve => {
        timer = this.schedule(resolve, RECEIPT_TIMEOUT_MS);
      })]);
    } finally { if (timer !== undefined) this.unschedule(timer); }
  }

  _cancelPending(reason, notifyServer = true) {
    const pending = this.pending;
    if (!pending) return;
    this.pending = null;
    pending.reason = reason;
    this.unschedule(pending.timer);
    pending.abort.abort();
    if (notifyServer) this._cancelRemote(pending.binding, pending.request_id, reason, pending.capability);
    return pending;
  }

  cancel(reason = 'cancelled', { localOnly = false } = {}) { this.#cancel(reason, !localOnly); }

  #cancel(reason, notifyServer) {
    reason = safeReason(reason);
    if (this.acquiring) this.acquiring.cancelled = true;
    const active = [...this.executions.values()].filter(value => !value.terminal);
    const owned = this.binding;
    const capability = this.ownerToken;
    const pending = this._cancelPending(reason, false);
    const requests = new Map(active.map(value => [value.request_id, value]));
    if (pending) requests.set(pending.request_id, pending);
    if (owned && requests.size === 0) {
      const last = [...this.executions.values()].reverse().find(record => sameBinding(record.binding, owned));
      requests.set(last?.request_id ?? `retire-${crypto.randomUUID()}`, { binding: owned, capability });
    }
    // Invalidate locally first. A missing server cancel response cannot revive it.
    // An unbound/retired coordinator must not stop another owner of the element.
    this.binding = null;
    this.ownerToken = null;
    this.registered = false;
    if (this.managed) {
      if (capability) this.robot.releaseMotionOwner(capability, reason);
    } else if (owned && sameBinding(heldBinding(this.robot), owned)) this.robot.cancelMotion(reason);
    this._retired(owned, reason);
    this._retireUnconfirmed();
    if (notifyServer) for (const [request_id, request] of requests) {
      this._cancelRemote(request.binding, request_id, reason, request.capability);
    }
    this._emit({ kind: 'cancelled_locally', binding: owned, reason });
  }

  _retireUnconfirmed() {
    const current = heldBinding(this.robot);
    for (const [id, execution] of this.executions) {
      if (!execution.terminal && (!sameBinding(current, execution.binding)
        || (this.managed && !this.robot.ownsMotionOwner(execution.capability)))) {
        // A retired local reservation is not evidence that a missing terminal
        // was received. Keep queued real receipts, and report only unknown.
        this.executions.delete(id);
        this._emit({ kind: 'execution_status', binding: execution.binding, execution_id: id,
          request_id: execution.request_id, status: 'unconfirmed' });
      }
    }
  }

  _bindingChanged(reason) {
    // Earlier DOM listeners may have acquired the newly available descriptor.
    // An event's cached empty binding must not invalidate that newer owner.
    const next = normalizeBinding(this.robot.getMotionBinding());
    if (!this.binding || (sameBinding(this.binding, next) && this._owns(this.binding, this.ownerToken))) return;
    const owned = this.binding;
    const capability = this.ownerToken;
    const pending = this._cancelPending('binding_changed', false);
    this.binding = null;
    this.ownerToken = null;
    this.registered = false;
    if (this.managed && this.robot.ownsMotionOwner(capability)) {
      this.robot.releaseMotionOwner(capability, safeReason(reason ?? 'binding_changed'));
    }
    if (owned) {
      const execution = [...this.executions.values()].reverse().find(record => sameBinding(record.binding, owned));
      this._cancelRemote(owned, pending?.request_id ?? execution?.request_id ?? `retire-${crypto.randomUUID()}`,
        safeReason(reason ?? 'binding_changed'), capability);
    }
    this._retired(owned, reason ?? 'binding_changed');
    this._retireUnconfirmed();
    if (!this.binding) this._emit({ kind: 'binding', binding: null, retired_binding: owned });
  }

  _receipt(value) {
    if (!value || value.bridge_version !== 'b_renderer_v1' || value.source !== 'browser_renderer') return;
    const execution = this.executions.get(value.execution_id);
    if (!execution || !sameBinding(value, execution.binding) || value.request_id !== execution.request_id
      || !Number.isSafeInteger(value.receipt_seq) || value.receipt_seq !== execution.lastSeq + 1
      || execution.terminal || !['started', 'completed', 'interrupted'].includes(value.status)) return;
    if ((value.status === 'started' && value.receipt_seq !== 1)
      || (value.status === 'completed' && execution.lastSeq !== 1)
      || !Number.isFinite(value.elapsed_ms) || value.elapsed_ms < execution.lastElapsed
      || value.elapsed_ms > execution.duration_ms
      || (value.status === 'started' && value.elapsed_ms <= 0)
      || (value.status === 'completed' && value.elapsed_ms !== execution.duration_ms)
      || (value.status !== 'interrupted' && value.reason !== null)
      || (value.status === 'interrupted' && (typeof value.reason !== 'string'
        || !/^[a-z][a-z0-9_]{0,47}$/.test(value.reason)))) return;
    // Two slots are reserved before admission; there is only one running action.
    if (this.outbox.length >= MAX_RECEIPTS) return;
    execution.lastSeq = value.receipt_seq;
    execution.lastElapsed = value.elapsed_ms;
    execution.terminal = value.status !== 'started';
    const receipt = { bridge_version: 'b_renderer_v1', source: 'browser_renderer',
      ...clone(execution.binding), request_id: execution.request_id, execution_id: execution.execution_id,
      receipt_seq: value.receipt_seq, status: value.status, reason: value.reason, elapsed_ms: value.elapsed_ms };
    this.outbox.push(receipt);
    this.receiptOwners.set(receipt, execution.capability);
    if (this._owns(execution.binding, execution.capability)) {
      this._state(execution.terminal ? 'terminal' : 'executing', execution.binding, execution.capability,
        receipt.request_id, receipt.execution_id, execution.terminal ? 'unknown' : null, receipt.reason);
    }
    this._emit({ kind: 'receipt', receipt });
    void this.flushReceipts();
  }

  async flushReceipts() {
    if (this.flushing) return this.flushing;
    if (typeof this.transport?.receipt !== 'function') return { pending: this.outbox.length };
    // Install the lock before invoking an adapter, including a synchronous one
    // that cancels and emits another receipt during the first upload.
    const flight = Promise.resolve().then(async () => {
      while (this.outbox.length) {
        const receipt = this.outbox[0];
        let ack;
        const abort = new AbortController();
        const timer = this.schedule(() => abort.abort(), RECEIPT_TIMEOUT_MS);
        try { ack = await abortable(() => this.transport.receipt({ ...clone(receipt),
          contract: this.contract, signal: abort.signal }, { recover: true, owner_token: this.receiptOwners.get(receipt) }), abort.signal); }
        catch { break; }
        finally { this.unschedule(timer); }
        if (ack?.execution_id !== receipt.execution_id
          || ack.request_id !== receipt.request_id || ack.receipt_seq !== receipt.receipt_seq
          || !sameBinding(ack, receipt) || this.outbox[0] !== receipt) break;
        const unconfirmed = ack.accepted === false && ack.unconfirmable === true
          && typeof ack.reason === 'string' && /^[a-z][a-z0-9_]{0,63}$/.test(ack.reason);
        if (ack.accepted !== true && !unconfirmed) break;
        this.outbox.shift();
        const execution = this.executions.get(receipt.execution_id);
        if (receipt.status !== 'started' && execution?.request_id === receipt.request_id
          && sameBinding(execution.binding, receipt)) this.executions.delete(receipt.execution_id);
        if (receipt.status !== 'started' && this.ownerState?.request_id === receipt.request_id
          && this.ownerState.execution_id === receipt.execution_id) {
          this._state('terminal', normalizeBinding(receipt), this.receiptOwners.get(receipt), receipt.request_id,
            receipt.execution_id, unconfirmed ? 'unknown' : receipt.status, unconfirmed ? ack.reason : receipt.reason);
        }
        this._emit({ kind: 'receipt_delivery', binding: normalizeBinding(receipt), request_id: receipt.request_id, execution_id: receipt.execution_id,
          receipt_seq: receipt.receipt_seq, status: unconfirmed ? 'unconfirmed' : 'acknowledged',
          ...(unconfirmed ? { reason: ack.reason } : {}) });
        const stopReason = unconfirmed && START_POSE_REJECTIONS.has(ack.reason) ? 'pose_guard_invalidated'
          : ((unconfirmed && (LOST_OWNER.has(ack.reason) || ack.reason === 'authentication_required')) ||
            (ack.accepted === true && ['motion_execution_revoked', 'motion_execution_expired'].includes(ack.authority_lost)))
            ? 'preempted' : null;
        if (stopReason && receipt.status === 'started'
          && execution && !execution.terminal && sameBinding(execution.binding, receipt)
          && this._owns(receipt, execution.capability) && sameBinding(heldBinding(this.robot), receipt)) {
          // The server may confirm the old first frame while also reporting
          // that its authority ended. Stop only our still-live local action.
          this.cancel(stopReason);
        }
      }
      if (this.outbox.length) this._emit({ kind: 'receipt_delivery', status: 'unconfirmed',
        pending: this.outbox.length });
      // A receipt can arrive in the next microtask, after this drain saw an
      // empty queue but before its Promise settles. Let it start its own drain.
      this.flushing = null;
      return { pending: this.outbox.length };
    });
    this.flushing = flight;
    try { return await flight; } finally { if (this.flushing === flight) this.flushing = null; }
  }

  snapshot() {
    const owner = this.ownerState, first = this.outbox[0];
    const confirmingTerminal = Boolean(this.flushing && first && owner?.phase === 'terminal' && owner.outcome === 'unknown'
      && first.request_id === owner.request_id && first.execution_id === owner.execution_id
      && this.outbox.some(receipt => receipt.request_id === owner.request_id && receipt.execution_id === owner.execution_id
        && receipt.receipt_seq === 2 && receipt.status === 'completed' && this._owns(receipt, this.receiptOwners.get(receipt))));
    return { disposed: this.disposed, binding: this.binding ? clone(this.binding) : null,
      pending_request_id: this.pending?.request_id ?? null, pending_receipts: this.outbox.length,
      terminal_receipt_in_flight: confirmingTerminal,
      active_executions: [...this.executions.values()].filter(value => !value.terminal).length,
      contract: this.contract, owner_state: this.ownerState ? clone(this.ownerState) : null };
  }

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    this.cancel('disposed');
    this.binding = null;
    this.robot.removeEventListener('motion-binding-change', this._onBinding);
    this.robot.removeEventListener('motion-receipt', this._onReceipt);
    void this.flushReceipts();
  }
}

export { PLAN_BUDGET_MS, RECEIPT_TIMEOUT_MS };
