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
const SAFE_REASONS = new Set([
  'cancelled', 'disposed', 'identity_changed', 'binding_changed', 'planning_timeout',
  'transport_error', 'invalid_candidate', 'invalid_authorization', 'renderer_rejected',
  'voice', 'hidden', 'offscreen', 'reduced_motion', 'character_changed', 'context_lost',
  'privacy', 'profile', 'profile_changed', 'renderer_error', 'stop', 'unmounted', 'explicit_cancel', 'preempted',
  'pose_guard_invalidated',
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
    this.contract = contract && typeof contract.version === 'string'
      && contract.version.length > 0 && contract.version.length <= 64
      && /^[0-9a-f]{40}$/.test(contract.commit_sha ?? '')
      ? Object.freeze({ version: contract.version, commit_sha: contract.commit_sha }) : null;
    this.clock = clock;
    this.onEvent = onEvent;
    this.requestId = requestId;
    this.schedule = schedule;
    this.unschedule = unschedule;
    this.binding = null;
    this.pending = null;
    this.disposed = false;
    this.usedRequests = new Set();
    this.executions = new Map();
    this.outbox = [];
    this.flushing = null;
    this._onBinding = event => this._bindingChanged(event.detail?.binding, event.detail?.reason);
    this._onReceipt = event => this._receipt(event.detail);
    robot.addEventListener('motion-binding-change', this._onBinding);
    robot.addEventListener('motion-receipt', this._onReceipt);
  }

  _emit(event) {
    // A consumer's diagnostics callback must never break local cancellation.
    try { this.onEvent(clone(event)); } catch { /* No state transition depends on diagnostics. */ }
  }

  _reject(reason, request_id) {
    const result = { ok: false, status: 'rejected', reason, ...(request_id ? { request_id } : {}) };
    this._emit(result);
    return result;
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
    if (this.binding && !sameBinding(this.binding, candidate)) this.cancel('identity_changed');
    // Cancellation may rotate the local epoch; always re-read the real mount.
    const current = this.robot.getMotionBinding();
    if (!current) return this._reject('renderer_unavailable');
    // Cancellation dispatches synchronously; another owner can acquire the
    // new descriptor in that event before control returns to this caller.
    if (current.identity !== null && !sameBinding(this.binding, current)) return this._reject('binding_owned');
    const binding = normalizeBinding({ ...current, identity: normalized });
    if (!binding) return this._reject('invalid_binding');
    const result = this.robot.bindMotion(binding);
    if (!result?.ok || !sameBinding(this.robot.getMotionBinding(), binding)) {
      this.binding = null;
      return this._reject('binding_rejected');
    }
    this.binding = binding;
    this._emit({ kind: 'binding', binding });
    return { ok: true, status: 'bound', binding: clone(binding) };
  }

  _current(pending) {
    const now = this.clock();
    return !this.disposed && this.pending === pending && !pending.abort.signal.aborted
      && clockValue(now) && now >= pending.started_at_ms && now < pending.deadline_ms
      && sameBinding(this.binding, pending.binding)
      && sameBinding(this.robot.getMotionBinding(), pending.binding);
  }

  requestWave(options = {}) {
    return this.requestMotion({ ...options, action: 'wave' });
  }

  async requestMotion({ action = 'wave', instruction = {
    wave: '轻轻挥一下手', rest: '放松到休息姿态', nod: '轻轻点一下头',
    listen: '做一个简短的聆听动作', think: '做一个简短的思考动作',
  }[action] ?? '做一个简短的单臂动作', allow_remote_fallback = false,
    binding: expectedBinding = this.binding } = {}) {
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
    if (!binding || !sameBinding(binding, this.binding)
      || !sameBinding(binding, this.robot.getMotionBinding())) return this._reject('stale_binding');
    const capabilities = motionCapabilities(binding.rig_version);
    if (!(typeof action === 'string' && capabilities?.named_actions.includes(action))
      && !(action === null && Object.keys(capabilities?.keyframe_axes ?? {}).length > 0)) {
      return this._reject('unsupported_action');
    }
    const started = this.clock();
    if (!clockValue(started)) return this._reject('invalid_clock');
    const id = this.requestId();
    if (!token(id) || this.usedRequests.has(id)) return this._reject('invalid_request_id');
    this.usedRequests.add(id);
    const pending = { request_id: id, binding, action, started_at_ms: started,
      deadline_ms: started + PLAN_BUDGET_MS, abort: new AbortController(), timer: null,
      reason: null };
    this.pending = pending;
    pending.timer = this.schedule(() => {
      if (this.pending === pending) this.cancel('planning_timeout');
    }, PLAN_BUDGET_MS);
    const context = { ...clone(binding), request_id: id, action, contract: this.contract,
      signal: pending.abort.signal, started_at_ms: started, deadline_ms: pending.deadline_ms };
    this._emit({ kind: 'planning', binding, request_id: id, action });
    try {
      const candidate = await abortable(() => this.transport.plan({ ...context,
        instruction: instruction.trim(), allow_remote_fallback }), pending.abort.signal);
      if (!this._current(pending)) return this._stale(pending);
      if (candidate?.status !== 'planned_only' || candidate.request_id !== id) {
        this.cancel('invalid_candidate');
        return this._reject('invalid_candidate', id);
      }
      this._emit({ kind: 'planned_only', binding, request_id: id });
      const grant = await abortable(() => this.transport.claim({ ...context,
        claim_started_at_ms: this.clock() }), pending.abort.signal);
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
      // Install receipt ownership before entering the renderer: admission may
      // synchronously interrupt, and those receipts still need delivery.
      const execution = { binding, request_id: id, execution_id: grant.execution_id,
        duration_ms: plan.duration_ms, lastElapsed: 0, lastSeq: 0, terminal: false };
      this.executions.set(grant.execution_id, execution);
      const result = this.robot.executeMotion(clone({ ...grant, plan }));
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
      return { ok: true, status: 'accepted', request_id: id, execution_id: grant.execution_id };
    } catch {
      const reason = pending.reason ?? 'transport_error';
      if (this.pending === pending) this.cancel(reason);
      return this._reject(reason, id);
    } finally {
      this.unschedule(pending.timer);
      if (this.pending === pending) this.pending = null;
    }
  }

  _stale(pending) {
    if (this.pending === pending) this.cancel(this.clock() >= pending.deadline_ms
      ? 'planning_timeout' : 'binding_changed');
    return this._reject(pending.reason ?? 'binding_changed', pending.request_id);
  }

  _cancelRemote(binding, request_id, reason) {
    if (typeof this.transport?.cancel !== 'function') return;
    // A lifecycle cancellation may retire the server mount and make even its
    // real interrupted receipt inadmissible. Give only this request's already
    // observed terminal a bounded opportunity. Pending model cancellation must
    // not wait for an unrelated old receipt or a whole queue's retry budgets.
    Promise.resolve().then(() => this._terminalOpportunity(binding, request_id)).then(() => this.transport.cancel({ ...clone(binding), request_id,
      reason, contract: this.contract })).then(
      () => this._emit({ kind: 'cancel_delivery', request_id, status: 'sent' }),
      () => this._emit({ kind: 'cancel_delivery', request_id, status: 'unconfirmed' }),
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
    if (notifyServer) this._cancelRemote(pending.binding, pending.request_id, reason);
    return pending;
  }

  cancel(reason = 'cancelled') {
    reason = safeReason(reason);
    const active = [...this.executions.values()].filter(value => !value.terminal);
    const owned = this.binding;
    const pending = this._cancelPending(reason, false);
    const requests = new Map(active.map(value => [value.request_id, value.binding]));
    if (pending) requests.set(pending.request_id, pending.binding);
    if (owned && requests.size === 0) requests.set(`retire-${crypto.randomUUID()}`, owned);
    // Invalidate locally first. A missing server cancel response cannot revive it.
    // An unbound/retired coordinator must not stop another owner of the element.
    this.binding = null;
    if (owned && sameBinding(heldBinding(this.robot), owned)) this.robot.cancelMotion(reason);
    this._retireUnconfirmed();
    for (const [request_id, binding] of requests) this._cancelRemote(binding, request_id, reason);
    this._emit({ kind: 'cancelled_locally', reason });
  }

  _retireUnconfirmed() {
    const current = heldBinding(this.robot);
    for (const [id, execution] of this.executions) {
      if (!execution.terminal && !sameBinding(current, execution.binding)) {
        // A retired local reservation is not evidence that a missing terminal
        // was received. Keep queued real receipts, and report only unknown.
        this.executions.delete(id);
        this._emit({ kind: 'execution_status', execution_id: id,
          request_id: execution.request_id, status: 'unconfirmed' });
      }
    }
  }

  _bindingChanged(value, reason) {
    // Earlier DOM listeners may have acquired the newly available descriptor.
    // An event's cached empty binding must not invalidate that newer owner.
    const next = normalizeBinding(this.robot.getMotionBinding());
    if (sameBinding(this.binding, next)) return;
    const owned = this.binding;
    const pending = this._cancelPending('binding_changed', false);
    this.binding = null;
    if (owned) {
      const execution = [...this.executions.values()].reverse().find(record => sameBinding(record.binding, owned));
      this._cancelRemote(owned, pending?.request_id ?? execution?.request_id ?? `retire-${crypto.randomUUID()}`,
        safeReason(reason ?? 'binding_changed'));
    }
    this._retireUnconfirmed();
    this._emit({ kind: 'binding', binding: null });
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
          contract: this.contract, signal: abort.signal }), abort.signal); }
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
        this._emit({ kind: 'receipt_delivery', execution_id: receipt.execution_id,
          receipt_seq: receipt.receipt_seq, status: unconfirmed ? 'unconfirmed' : 'acknowledged',
          ...(unconfirmed ? { reason: ack.reason } : {}) });
        const stopReason = unconfirmed && START_POSE_REJECTIONS.has(ack.reason) ? 'pose_guard_invalidated'
          : ((unconfirmed && LOST_OWNER.has(ack.reason)) ||
            (ack.accepted === true && ['motion_execution_revoked', 'motion_execution_expired'].includes(ack.authority_lost)))
            ? 'preempted' : null;
        if (stopReason && receipt.status === 'started'
          && execution && !execution.terminal && sameBinding(execution.binding, receipt)
          && sameBinding(this.binding, receipt) && sameBinding(heldBinding(this.robot), receipt)) {
          // The server may confirm the old first frame while also reporting
          // that its authority ended. Stop only our still-live local action.
          this.cancel(stopReason);
        }
      }
      if (this.outbox.length) this._emit({ kind: 'receipt_delivery', status: 'unconfirmed',
        pending: this.outbox.length });
      return { pending: this.outbox.length };
    });
    this.flushing = flight;
    try { return await flight; } finally { if (this.flushing === flight) this.flushing = null; }
  }

  snapshot() {
    return { disposed: this.disposed, binding: this.binding ? clone(this.binding) : null,
      pending_request_id: this.pending?.request_id ?? null, pending_receipts: this.outbox.length,
      active_executions: [...this.executions.values()].filter(value => !value.terminal).length,
      contract: this.contract };
  }

  dispose() {
    if (this.disposed) return;
    this.cancel('disposed');
    this.disposed = true;
    this.binding = null;
    this.robot.removeEventListener('motion-binding-change', this._onBinding);
    this.robot.removeEventListener('motion-receipt', this._onReceipt);
    void this.flushReceipts();
  }
}

export { PLAN_BUDGET_MS, RECEIPT_TIMEOUT_MS };
