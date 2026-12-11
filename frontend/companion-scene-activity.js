// The dedicated product activity owns one real renderer, one Core scene backend
// and one task at a time. A scene step is issued by Core and read back from the
// same model and GPU. This module never writes hardware or learner answers.
import { CompanionExecutionBridge } from './companion-execution-bridge.js';
import { CompanionC1Transport, C1_VERSION, C1_V1_CONTRACT_REVISION } from './companion-c1-transport.js';
import { normalizeIdentity } from './companion-motion-controller.js';
import { isMotionId } from './companion-motion-plan.js';
import { version, same, fail, newId, maxLease, terminal, integer, interruptions, normalizedIntent,
  normalizedTeachingIntent, teachingOpportunity, normalizedGuard,
  checkEnvelope, checkTask, taskFact, roomVersion, teachingBridgeVersion } from './companion-scene-contract.js';
import { records, saveRecords, saveRow, maxRecords } from './companion-scene-journal.js';
import { requestWorld, requestScene, responseBody, sendMotion } from './companion-scene-http.js';

const contract = Object.freeze({ version: C1_VERSION, contract_revision: C1_V1_CONTRACT_REVISION });
const now = () => performance.now();

function until(test, deadline, signal) {
  return new Promise((resolve, reject) => {
    let timer;
    const finish = (action, value) => { clearTimeout(timer); signal.removeEventListener('abort', abort); action(value); };
    const abort = () => finish(reject, fail('cancelled'));
    const check = () => {
      if (signal.aborted) return abort();
      if (now() >= deadline) return finish(reject, fail('scene_deadline'));
      try {
        const value = test();
        if (value) return finish(resolve, value);
      } catch (cause) { return finish(reject, cause); }
      timer = setTimeout(check, Math.min(32, deadline - now()));
    };
    signal.addEventListener('abort', abort, { once: true });
    check();
  });
}

const busyReasons = ['scene_resources_busy', 'scene_c1_resources_busy', 'scene_observation_after_release_required',
  'scene_observation_after_c1_required'];
const flights = new WeakMap();
const tabLeases = new WeakMap();

function tabLease() {
  let tab;
  try { tab = globalThis.sessionStorage; } catch { /* Manual controls still use the current document. */ }
  tab ??= globalThis;
  if (!tabLeases.has(tab)) tabLeases.set(tab, { key: null, until: 0, stops: new Set(), activities: new Set() });
  return tabLeases.get(tab);
}

function leaseKey(r) {
  const owner = r.row?.owner ?? r.owner;
  return owner && JSON.stringify([normalizeIdentity(owner.expected_identity), owner.scope.activity_id, owner.renderer.renderer_instance_id,
    owner.renderer.execution_epoch, owner.renderer.rig_version, owner.backend.instance_id, r.id]);
}

async function activityTaskId(key) {
  const hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(key));
  return 'activity-' + Array.from(new Uint8Array(hash), byte => byte.toString(16).padStart(2, '0')).join('');
}


// One registered renderer and one execution loop serve both product entry points.
export class CompanionSceneActivity {
  constructor({ robot, host, identity, activityId, runtimeId, onState = () => {}, onFact = () => {}, onAvailability = () => {},
    canExecute = () => true, canTeach = () => false, canPrepare = canExecute }) {
    this.robot = robot; this.host = host; this.identity = normalizeIdentity(identity);
    if (!this.identity || !isMotionId(activityId) || !isMotionId(runtimeId)) throw fail('scene_identity_required');
    this.activityId = activityId; this.runtimeId = runtimeId; this.onState = onState; this.onFact = onFact;
    this.onAvailability = onAvailability; this.tabLease = tabLease();
    this.tabLease.activities.add(this);
    this.canExecute = canExecute; this.canTeach = canTeach; this.canPrepare = canPrepare;
    this.seq = 0; this.active = null; this.preparing = null;
  }

  current(r) {
    return !this.disposed && (this.active === r || this.preparing === r) && !r.abort.signal.aborted;
  }

  state(r, phase, detail = {}) {
    if (this.current(r)) this.onState({ phase, prefix: r.prefix, ...detail });
  }

  async scene(r, operation, fields, absoluteDeadline = r.deadline) {
    if (r.preparation && !['bind','observe'].includes(operation)) throw fail('scene_input_blocked');
    const sent = now();
    if (!this.current(r) || sent >= absoluteDeadline) throw fail('cancelled');
    const signal = AbortSignal.any([r.abort.signal, AbortSignal.timeout(Math.max(1, Math.ceil(absoluteDeadline - now())))]);
    const mutation = ['create', 'claim', 'finish'].includes(operation);
    if (mutation) r.pendingMutation = operation;
    try {
      const result = responseBody(await requestScene(operation, { ...r.owner, ...fields }, signal));
      if (!this.current(r) || signal.aborted || now() >= absoluteDeadline) throw fail('cancelled');
      const taskId = operation === 'create' ? r.id : fields.task_id;
      const view = checkEnvelope(result, r.owner, taskId);
      if (taskId) {
        checkTask(view, r, operation);
        if (operation === 'create' && r.row?.activityIntent && view.goal && !r.row.sourceEvent) {
          saveRow(r.row, { sourceEvent: { ...view.source_event }, intentDigest: view.intent_digest });
          r.sourceEvent = r.row.sourceEvent;
          r.intentDigest = r.row.intentDigest;
        }
      }
      if (r.row?.activityIntent && mutation && ['queued','awaiting_result'].includes(view.status)) {
        r.deadline = Math.min(r.deadline, sent + view.task_remaining_ms);
      }
      return view;
    } catch (cause) {
      throw Object.assign(cause, { sceneOperation: operation });
    } finally {
      if (mutation && r.pendingMutation === operation) r.pendingMutation = null;
    }
  }

  async observe(r, deadline = r.deadline) {
    const seq = ++this.seq;
    const snapshot = await until(() => {
      try { return this.host.coreSnapshot(seq, r.sampleAfter); }
      catch (cause) { if (cause.reason !== 'scene_presentation_required') throw cause; return null; }
    }, deadline, r.abort.signal);
    if (snapshot.schema_version !== roomVersion || snapshot.scene_instance_id !== this.runtimeId) throw fail('scene_snapshot_mismatch');
    const ack = await this.scene(r, 'observe', { snapshot }, deadline);
    if (ack.observation_seq !== seq || ack.tick !== snapshot.tick || ack.layout_revision !== snapshot.layout_revision
        || ack.scene_instance_id !== this.runtimeId || ack.replay !== false) throw fail('scene_observation_unconfirmed');
    return snapshot;
  }

  async observeNewTask(r, previousOwner) {
    const bridge = this.bridge;
    try { return await this.observe(r); }
    catch (cause) {
      if (cause.sceneOperation !== 'observe' || cause.reason !== 'motion_renderer_unregistered'
          || ![400, 409].includes(cause.httpStatus) || !previousOwner || r.owner !== previousOwner
          || !r.row || r.row.owner || r.lookup || r.mayHaveTask || !this.current(r)) throw cause;
    }
    const world = responseBody(await requestWorld(r.abort.signal));
    if (!this.current(r) || !bridge?.binding || this.bridge !== bridge || this.connection !== previousOwner) throw fail('cancelled');
    if (!this.canExecute()) throw fail('scene_input_blocked');
    if (!same(world?.identity, this.identity)) throw fail('scene_identity_changed');
    const projection = world.virtual;
    if (projection?.renderer_binding != null || projection?.mount_state != null) throw fail('scene_renderer_in_use');
    if (world.protocol_version !== 1 || world.renderer !== 'lite' || world.world_revision_scope !== 'planning_projection'
        || projection?.authority !== 'browser_renderer' || projection.note !== 'virtual_pose_not_yet_shared_with_core'
        || projection.position !== null || projection.yaw_deg !== null || projection.active_plan !== null) {
      throw fail('scene_world_unconfirmed');
    }
    // The old local bridge can emit binding events while it releases the element.
    this.bridge = null;
    this.transport = null;
    this.connection = null;
    r.owner = null;
    bridge.cancel('binding_changed', { localOnly: true });
    bridge.dispose();
    if (!this.current(r) || !this.canExecute()) throw fail('cancelled');
    await this.open(r, world);
    return this.observe(r);
  }

  async open(r, verifiedWorld) {
    if (this.bridge?.binding && this.connection) {
      r.binding = this.bridge.binding;
    } else {
      this.bridge?.dispose();
      this.connection = null;
      const world = verifiedWorld ?? responseBody(await requestWorld(r.abort.signal));
      if (!this.current(r) || !same(world.identity, this.identity)) throw fail('scene_identity_changed');
      this.transport = new CompanionC1Transport({ robot: this.robot, contract, sceneReadbackOnly: true,
        wireId: () => newId('scene-renderer'), getPredecessor: () => world.virtual.renderer_binding,
        send: sendMotion });
      const bridge = new CompanionExecutionBridge({ robot: this.robot, contract, transport: this.transport,
        onEvent: event => {
          if (this.bridge === bridge && event.kind === 'binding' && event.binding === null) {
            this.connection = null;
            if (this.active?.owner && !this.active.dependencyChanged) this.stop('renderer_retired');
          }
        } });
      this.bridge = bridge;
      const bound = bridge.bind(this.identity);
      if (!bound.ok) throw fail(bound.reason);
      r.binding = bound.binding;
    }
    r.context = { ...r.binding, contract, owner_token: this.bridge.ownerToken, request_id: r.id,
      signal: r.abort.signal, deadline_ms: r.deadline };
    if (this.connection) { r.owner = this.connection; return; }
    await this.transport.register(r.context, { recover: true });
    if (!this.current(r)) throw fail('cancelled');
    r.owner = { protocol_version: version, expected_identity: this.identity, renderer: this.transport.registeredRenderer(r.context),
      scope: { activity_id: this.activityId }, backend: { kind: 'kinematic_v1', instance_id: this.runtimeId } };
    await this.scene(r, 'bind', { replace_retired_renderer: true });
    if (!this.current(r)) throw fail('cancelled');
    this.connection = r.owner;
  }

  async wave(r, step, deadline) {
    const bridge = this.bridge;
    const execution = await bridge.requestWave({ sceneStep: step, sceneDeadline: deadline });
    if (r.dependencyChanged) throw fail(r.dependencyChanged);
    if (!execution.ok || execution.request_id !== step.step_id || !Number.isFinite(execution.deadline_ms)) {
      throw fail(execution.reason || 'scene_wave_unconfirmed');
    }
    const waveDeadline = Math.min(deadline, execution.deadline_ms);
    await until(() => {
      if (r.dependencyChanged) throw fail(r.dependencyChanged);
      if (this.bridge !== bridge || bridge.ownerToken !== r.context.owner_token) throw fail('scene_wave_unconfirmed');
      const { owner_state: state, terminal_receipt_in_flight } = bridge.snapshot();
      if (state?.request_id !== step.step_id || state?.execution_id !== execution.execution_id) throw fail('scene_wave_unconfirmed');
      if (state.phase === 'claimed' || state.phase === 'executing') return false;
      if (state.phase === 'terminal' && state.outcome === 'completed') return true;
      if (state.phase === 'terminal' && state.outcome === 'unknown' && state.reason === null && terminal_receipt_in_flight) return false;
      throw fail(state.reason || 'scene_wave_unconfirmed');
    }, waveDeadline, r.abort.signal);
    await this.transport.observeSceneRoot({ ...r.context, deadline_ms: waveDeadline });
    return waveDeadline;
  }

  getSceneTargets() {
    return this.host.snapshot().world.entities.filter(e => e.kind === 'target'
      && e.interactions.includes('approach_entity') && e.interactions.includes('face_entity'))
      .map(e => ({ target_entity_id: e.id, target_revision: e.revision }));
  }

  getTeachingSceneContext() {
    if (this.disposed || !this.canTeach()) return null;
    const { disposed, world } = this.host.snapshot();
    if (disposed) return null;
    return { schema_version: teachingBridgeVersion, scene_instance_id: world.runtime_id, layout_revision: world.layout_revision,
      targets: this.getSceneTargets().map(({ target_entity_id, target_revision }) => ({ entity_id: target_entity_id, revision: target_revision })) };
  }

  prepareTeachingScene() {
    if (this.disposed || !this.canTeach() || !this.canPrepare()) return Promise.reject(fail('scene_input_blocked'));
    if (this.preparing) return this.preparing.promise;
    if (this.active || this.stopPending || this.waitingForRelease()) return Promise.reject(fail('scene_busy'));
    const r = { preparation: true, id: newId('scene-prepare'), abort: new AbortController(), deadline: now() + 6500 };
    this.preparing = r;
    const timer = setTimeout(() => r.abort.abort(), Math.max(1, r.deadline - now()));
    r.promise = (async () => {
      if (typeof this.robot.getRendererDiagnostics === 'function') {
        await until(() => {
          const state = this.robot.getRendererDiagnostics().state;
          if (state === 'unavailable') throw fail('renderer_unavailable');
          return state === 'ready';
        }, r.deadline, r.abort.signal);
      }
      if (!this.current(r) || !this.canPrepare()) throw fail('scene_input_blocked');
      await this.open(r);
      if (!this.current(r) || !this.canPrepare()) throw fail('scene_input_blocked');
      r.sampleAfter = now();
      const observed = await this.observe(r);
      if (!this.current(r) || !this.canPrepare()) throw fail('scene_input_blocked');
      this.preparedRoom = true;
      return { scene_instance_id: observed.scene_instance_id, layout_revision: observed.layout_revision };
    })().finally(() => {
      clearTimeout(timer);
      if (this.preparing === r) this.preparing = null;
    });
    return r.promise;
  }

  checkTeachingOffer(intent, guard, snapshot) {
    const context = this.getTeachingSceneContext(), time = Date.now();
    if (!context || !this.canExecute() || time < guard.issued_at_ms || time >= guard.expires_at_ms
        || guard.scene_instance_id !== context.scene_instance_id || guard.layout_revision !== context.layout_revision
        || (snapshot && (snapshot.scene_instance_id !== guard.scene_instance_id || snapshot.layout_revision !== guard.layout_revision))) {
      throw fail('scene_teaching_context_changed');
    }
    const targets = this.host.snapshot().world.entities.filter(e => e.kind === 'target');
    if (!context.targets.some(t => same(t, intent.expected_target)) || (intent.proposal.target.only_target && targets.length !== 1)) {
      throw fail('scene_target_changed');
    }
  }

  async acceptTeachingSceneProposal(value, context) {
    if (this.disposed || !this.canTeach()) throw fail('scene_teaching_unavailable');
    const native = normalizedTeachingIntent(value), guard = normalizedGuard(context, this.identity, this.activityId);
    const i = teachingOpportunity(native, this.identity, this.activityId);
    let row = records().find(item => same(item.intent.identity, i.identity) && item.intent.activity_id === i.activity_id
      && item.intent.opportunity_key === i.opportunity_key);
    if (row) {
      // Both sides use normalized field order. No caller-owned object survives acceptance.
      if (!row.activityIntent || JSON.stringify(row.activityIntent) !== JSON.stringify(native)) throw fail('scene_intent_conflict');
      if (row.createConflict) throw fail('scene_task_conflict');
      return this.startOpportunity(row, true);
    }
    this.checkTeachingOffer(native, guard);
    if (this.preparing || this.active || this.waitingForRelease()) throw fail('scene_busy');
    row = { intent: i, activityIntent: native, owner: null, wireGoal: null };
    saveRow(row);
    return this.launch(row, i.goal.wave, false, guard);
  }

  async applyIntent(value) {
    const i = normalizedIntent(value);
    if (this.disposed || !same(i.identity, this.identity) || i.activity_id !== this.activityId) throw fail('scene_intent_scope');
    const all = records(), scoped = all.filter(row => same(row.intent.identity, i.identity) && row.intent.activity_id === i.activity_id);
    let row = scoped.find(row => row.intent.opportunity_key === i.opportunity_key);
    const latest = scoped.reduce((n, item) => Math.max(n, item.intent.opportunity_seq ?? 0), 0);
    if (row && (row.intent.opportunity_seq !== i.opportunity_seq || !same(row.intent.goal, i.goal))) throw fail('scene_intent_conflict');
    if (!row && i.opportunity_seq <= latest) throw fail('scene_intent_stale');
    if (!row) {
      if (all.length >= maxRecords) throw fail('scene_intent_history_limit');
      row = { intent: { ...i, decision: 'preview' }, owner: null, wireGoal: null };
      saveRow(row);
    }
    if (i.decision === 'rejected') {
      if (row.intent.decision === 'accepted') {
        const original = flights.get(row);
        if (original && !original.run.lookup && original.activity.current(original.run)) original.activity.stop('scene_intent_rejected');
      } else if (row.intent.decision !== 'rejected') saveRow(row, { intent: { ...row.intent, decision: 'rejected' } });
      return { status: 'rejected' };
    }
    if (row.intent.decision === 'rejected') return { status: 'rejected' };
    if (i.decision === 'preview') return { status: 'preview' };
    const lookup = i.decision === 'readback' || row.intent.decision === 'accepted';
    if (!lookup && i.opportunity_seq < latest) throw fail('scene_intent_stale');
    return this.startOpportunity(row, lookup);
  }

  async startOpportunity(row, lookup) {
    if (this.preparing) throw fail('scene_busy');
    const running = flights.get(row);
    if (running?.activity.current(running.run)) return running.run.promise;
    if (this.stopPending) {
      if (this.lastStop?.row === row) return this.lastStop.stopPromise;
      throw fail('scene_busy');
    }
    if (this.active || (!lookup && this.waitingForRelease())) throw fail('scene_busy');
    if (row.intent.decision !== 'accepted') saveRow(row, { intent: { ...row.intent, decision: 'accepted' } });
    if (lookup && !row.owner) {
      const reason = row.unsentStop ? 'scene_stopped' : 'scene_original_task_unknown';
      const taskId = row.activityIntent ? await activityTaskId(row.intent.opportunity_key) : 'intent-' + row.intent.opportunity_key;
      if (!this.disposed && !this.active) this.onFact(taskFact(row, null, reason, taskId));
      return { status: 'unknown', reason };
    }
    if (!lookup && !this.canExecute()) {
      row.unsentStop = true; saveRecords();
      throw fail('scene_input_blocked');
    }
    return this.launch(row, row.intent.goal.wave, lookup);
  }

  run(wave = true) {
    return this.launch(null, Boolean(wave), false);
  }

  launch(row, wave, lookup, guard = null) {
    if (this.disposed || this.preparing || this.active || (!lookup && (this.waitingForRelease() || !this.canExecute()))) {
      return Promise.reject(fail('scene_busy'));
    }
    this.preparedRoom = false;
    const r = { id: row?.activityIntent ? null : row ? 'intent-' + row.intent.opportunity_key : newId('task'), row, wave, lookup, guard,
      deadline: now() + 60000, abort: new AbortController(), owner: null, mayHaveTask: false, prefix: 0,
      sourceEvent: row?.sourceEvent ?? null, intentDigest: row?.intentDigest ?? null,
      goal: row?.wireGoal ?? null, targetId: row?.intent.goal.target_entity_id ?? 'red-block' };
    this.active = r;
    if (row?.activityIntent) {
      r.taskIdReady = activityTaskId(row.intent.opportunity_key).then(id => {
        if (row.taskId !== undefined && id !== row.taskId) throw fail('scene_intent_history_unavailable');
        r.id = id;
      });
    }
    if (!lookup) this.lastStop = null;
    const timer = setTimeout(() => {
      if (!this.current(r) || r.readingAfterLoss) return;
      const readOnly = r.lookup || Boolean(r.pendingMutation || this.bridge?.snapshot().pending_request_id);
      this.#stop('scene_deadline', readOnly);
    }, 60000);
    r.promise = Promise.resolve().then(() => this.execute(r)).catch(cause => {
      if (r.abort.signal.aborted && r.stopPromise) return r.stopPromise;
      throw cause;
    }).finally(() => {
      clearTimeout(timer);
      if (this.active === r) this.active = null;
      if (row && flights.get(row)?.run === r) flights.delete(row);
    });
    if (row) flights.set(row, { run: r, activity: this });
    return r.promise;
  }

  async readOriginal(r) {
    const old = r.row?.owner ?? r.owner, key = { task_id: r.id }, deadline = now() + 3000;
    if (same(old.renderer, r.owner.renderer) && same(old.backend, r.owner.backend)) return this.scene(r, 'status', key, deadline);
    return this.scene(r, 'recover', { ...key, previous_owner: old }, deadline);
  }

  present(r, view, reason = null) {
    if (!this.current(r)) throw fail('cancelled');
    if (view) r.prefix = view.completed_prefix.length;
    const phase = !view || view.unconfirmed_step || !terminal.includes(view.status)
      || (r.row?.targetChanged && view.status === 'completed') ? 'unknown' : view.status;
    this.updateLease(r, view);

    const detail = { reason: view?.reason ?? (view?.read_only ? 'scene_archived_result' : reason), evidence: view };
    this.lastState = { phase, prefix: r.prefix, ...detail };
    this.state(r, phase, detail);
    // An unacknowledged A13 create has no pinned Core content digest or source event.
    // Its technical readback cannot establish which selection was admitted for that key.
    if (r.row && r.id && this.current(r) && !view?.read_only && (!view || !r.row.activityIntent || r.row.sourceEvent)) {
      this.onFact(taskFact(r.row, view, reason, r.id));
    }
    return view ?? { status: 'unknown', reason };
  }

  async execute(r) {
    try {
      if (r.taskIdReady) await r.taskIdReady;
      if (!this.current(r)) throw fail('cancelled');
      this.state(r, r.lookup ? 'checking' : 'starting');
      if (typeof this.robot.getRendererDiagnostics === 'function') {
        await until(() => {
          const readiness = this.robot.getRendererDiagnostics();
          if (readiness.state === 'unavailable') throw fail('renderer_unavailable');
          return readiness.state === 'ready';
        }, r.deadline, r.abort.signal);
      }
      if (!r.lookup && r.row && !this.targetCurrent(r)) throw fail('scene_target_changed');
      if (r.guard) this.checkTeachingOffer(r.row.activityIntent, r.guard);
      const previousOwner = this.connection;
      await this.open(r);
      if (r.lookup) return this.present(r, await this.readOriginal(r), 'scene_original_task_unconfirmed');
      const snapshot = await this.observeNewTask(r, previousOwner);
      if (r.row && !this.targetCurrent(r, snapshot)) throw fail('scene_target_changed');
      if (!this.canExecute() || !this.current(r)) throw fail('scene_input_blocked');
      if (r.guard) {
        this.checkTeachingOffer(r.row.activityIntent, r.guard, snapshot);
        r.deadline = Math.min(r.deadline, now() + r.row.activityIntent.proposal.budget.timeout_ms);
      }
      r.goal = { target_entity_id: r.targetId, max_distance: snapshot.robot.radius + 0.12, yaw_tolerance_rad: 0.08, wave: r.wave };
      if (r.row) saveRow(r.row, { owner: r.owner, wireGoal: r.goal, ...(r.row.activityIntent ? { taskId: r.id } : {}) });
      const key = { task_id: r.id };
      r.mayHaveTask = true;
      let view = await this.scene(r, 'create', r.row?.activityIntent ? { activity_intent: r.row.activityIntent } : { ...key, goal: r.goal });
      if (view.status === 'queued' && (view.steps_issued > 0 || view.completed_prefix.length > 0)) {
        return this.present(r, view, 'scene_existing_task');
      }
      while (view.status === 'queued') {
        if (!this.canExecute() || !this.current(r)) throw fail('scene_input_blocked');
        const sent = now();
        r.releaseAt = sent + maxLease; r.claimPending = true;
        try { view = await this.scene(r, 'claim', key); r.claimPending = false; }
        catch (cause) {
          r.claimPending = false;
          if (!busyReasons.includes(cause.reason) || ![400,409].includes(cause.httpStatus)) {
            // A delayed admission may have been issued just before this response was lost.
            r.releaseAt = Math.max(r.releaseAt, now() + maxLease);
            throw cause;
          }
          r.releaseAt = 0; // Core explicitly refused this claim.
          r.waitedSince ??= now();
          if (now() - r.waitedSince >= 5500) throw cause;
          this.state(r, 'waiting');
          const next = now() + 350;
          await until(() => now() >= next, r.deadline, r.abort.signal);
          const fresh = await this.observe(r);
          if (r.row && !this.targetCurrent(r, fresh)) throw fail('scene_target_changed');
          continue;
        }
        r.waitedSince = null;
        if (view.status !== 'awaiting_result') { r.releaseAt = 0; break; }
        const step = view.step;
        if (!isMotionId(step?.step_id) || !integer(step.lease_remaining_ms, 1) || step.lease_remaining_ms > maxLease
            || step.skill?.target_entity_id !== r.targetId || (step.kind === 'wave' && !r.wave)) throw fail('scene_grant_mismatch');
        let deadline = Math.min(r.deadline, sent + step.lease_remaining_ms);
        r.releaseAt = now() + step.lease_remaining_ms;
        r.dependencyChanged = null;
        this.state(r, step.kind);
        if (!this.current(r) || !this.canExecute()) throw fail('scene_input_blocked');
        const stopWatching = this.host.watchCoreDependencies?.(r.targetId, reason => {
          if (!this.current(r)) return;
          r.dependencyChanged = reason;
          if (step.kind === 'wave') this.bridge.cancel('preempted');
        }, step);
        try {
          if (r.row && !this.targetCurrent(r)) r.dependencyChanged = 'target_changed';
          if (r.dependencyChanged) throw fail(r.dependencyChanged);
          if (step.kind === 'wave') deadline = await this.wave(r, step, deadline);
          else await this.host.executeCoreStep(step, { identity: this.identity, ownerToken: this.bridge.ownerToken,
            deadline, signal: r.abort.signal });
          if (r.dependencyChanged) throw fail(r.dependencyChanged);
          const seen = await this.observe(r, deadline);
          if (r.row && !this.targetCurrent(r, seen)) r.dependencyChanged = 'target_changed';
          if (r.dependencyChanged) throw fail(r.dependencyChanged);
          view = await this.scene(r, 'finish', { ...key, step_id: step.step_id }, deadline);
          if (r.row) this.targetCurrent(r);
          const prefix = view.completed_prefix;
          if (prefix.length !== r.prefix + 1 || prefix.at(-1).step_id !== step.step_id) throw fail('scene_step_unconfirmed');
          r.prefix = prefix.length;
          r.releaseAt = 0;
        } catch (cause) {
          if (!this.current(r) || !r.dependencyChanged || cause.sceneOperation === 'finish') throw cause;
          // The old permit ended locally. Core decides whether a fresh claim is possible.
          const observed = await this.observe(r);
          const pinned = !r.row || this.targetCurrent(r, observed);
          view = await this.scene(r, 'status', key);
          if (!pinned && !terminal.includes(view.status)) return this.present(r, view, 'scene_target_changed');
          if (view.status === 'awaiting_result') return this.present(r, view, 'scene_dependencies_changed');
        } finally { stopWatching?.(); }
      }
      return this.present(r, view);
    } catch (cause) {
      if (!this.current(r)) throw cause;
      const reason = cause.reason || 'scene_service_unavailable';
      if (r.row?.activityIntent && cause.sceneOperation === 'create' && [400,409].includes(cause.httpStatus)
          && reason === 'scene_task_conflict') {
        r.mayHaveTask = false;
        r.row.createConflict = true;
        try { saveRow(r.row); } catch { /* The unacknowledged owner also has no persisted source proof. */ }
      }
      if (r.lookup || !r.mayHaveTask) {
        this.present(r, null, reason);
        if (r.lookup) return { status: 'unknown', reason };
        throw cause;
      }
      this.host.stop(reason);
      r.readingAfterLoss = true;
      const motion = this.bridge?.snapshot();
      if (motion?.active_executions || motion?.pending_request_id) this.bridge.cancel('preempted');
      // A missing response, malformed grant or failed renderer has no retry authority.
      // Read the original tuple once. Never turn a recovered pending step into execution.
      try { return this.present(r, await this.readOriginal(r), reason); }
      catch {
        if (!this.current(r)) throw cause;
        return this.present(r, null, reason);
      }
    }
  }

  targetCurrent(r, snapshot) {
    const i = r.row.intent;
    const registered = this.getSceneTargets().some(e => e.target_entity_id === r.targetId && e.target_revision === i.goal.target_revision);
    const current = registered && (!snapshot || snapshot.entities.some(e => e.entity_id === r.targetId && e.kind === 'target'
      && e.revision === i.goal.target_revision));
    if (!current) { r.row.targetChanged = true; saveRecords(); }
    return current;
  }

  updateLease(r, view) {
    const key = leaseKey(r);
    if (!key) return;
    const sameTask = this.tabLease.key === key, previous = sameTask ? this.tabLease.until : 0;
    const step = view?.unconfirmed_step ?? (view?.status === 'awaiting_result' ? view.step : null);
    let until = 0, stepId = null;
    if (step) {
      until = now() + step.lease_remaining_ms;
      stepId = step.step_id;
      if (sameTask && this.tabLease.stepId === stepId) until = Math.min(previous, until);
      // A persisted archive has no reusable process clock. Its zero duration does
      // not release an outstanding local hold on a still-unconfirmed step.
      if (view.read_only && step.lease_remaining_ms === 0) until = Math.max(until, previous);
    } else if (!view || !terminal.includes(view.status)) {
      until = Math.max(previous, r.releaseAt || 0);
      stepId = sameTask ? this.tabLease.stepId : null;
    }
    if (sameTask || this.tabLease.until <= now() || until >= this.tabLease.until) {
      Object.assign(this.tabLease, { key, stepId, until });
    }
  }

  waitingForRelease() {
    const until = this.tabLease.until;
    if (until > now() && !this.disposed && this.notifyAt !== until) {
      clearTimeout(this.releaseTimer);
      this.notifyAt = until;
      this.releaseTimer = setTimeout(() => {
        this.notifyAt = null;
        if (!this.disposed) this.onAvailability();
      }, Math.ceil(until - now()) + 1);
    }
    return this.tabLease.stops.size > 0 || until > now();
  }

  stop(reason = 'explicit_stop') {
    this.preparing?.abort.abort();
    this.#stop(reason, false);
  }

  #stop(reason, readOnly) {
    if (this.disposed) return;
    const r = this.active;
    const confirm = r?.mayHaveTask && Boolean(r.owner) && !r.readingAfterLoss;
    let settleStop;
    this.active = null;
    if (r) {
      // Abort and renderer retirement notify DOM listeners synchronously. Install the
      // original task's barrier before either can reenter from this or another mount.
      this.lastStop = r;
      this.stopPending = true;
      this.tabLease.stops.add(r);
      r.stopPromise = new Promise(resolve => { settleStop = resolve; });
      if (r.claimPending) r.releaseAt = Math.max(r.releaseAt || 0, now() + maxLease);
      if (r.releaseAt) this.updateLease(r, null);
      r.abort.abort(reason);
    }
    this.host.stop(reason);
    this.bridge?.cancel(reason, { localOnly: readOnly });
    if (!r) return;
    const release = () => {
      if (this.lastStop === r) this.stopPending = false;
      this.tabLease.stops.delete(r);
      for (const activity of this.tabLease.activities) activity.onAvailability();
    };
    if (r.row && !r.lookup) {
      if (!r.mayHaveTask && !r.row.owner) r.row.unsentStop = true;
      r.row.interruptedBy = interruptions.includes(reason) ? reason : null;
      try { saveRecords(); } catch { /* The already-written owner still prevents a fresh create. */ }
    }
    if (!confirm) {
      const phase = readOnly || r.readingAfterLoss || r.lookup ? 'unknown' : 'cancelled';
      settleStop(Promise.resolve(r.taskIdReady).then(() => {
        if (r.row && r.id && !r.lookup && this.lastStop === r && !this.disposed) this.onFact(taskFact(r.row, null, reason, r.id));
        return { status: phase, reason };
      }, () => ({ status: phase, reason })));
      this.lastState = { phase, reason, prefix: r.prefix, stoppedLocally: true };
      this.onState(this.lastState);
      release();
      return;
    }
    const body = { ...r.owner, task_id: r.id };
    const original = async op => {
      const view = responseBody(await requestScene(op, body, AbortSignal.timeout(3000), op === 'cancel'));
      return checkTask(checkEnvelope(view, r.owner, r.id), r, op);
    };
    settleStop(Promise.resolve().then(async () => {
      let view = null, cancelProof = null, directCancel = false;
      try { view = await original(readOnly ? 'status' : 'cancel'); directCancel = !readOnly; }
      catch {
        if (!readOnly && !this.disposed && this.lastStop === r) {
          try { view = await original('status'); } catch { /* Keep the original hold and unknown outcome. */ }
        }
      }
      if (directCancel && r.row?.activityIntent && view && !view.read_only
          && (view.status === 'completed' || view.verified_effects || view.completed_prefix.length)) {
        // Cancel proves the stop and its lease, but the Core checks the live Store
        // source on status. Never project a positive teaching fact from cancel alone.
        cancelProof = view;
        try { view = await original('status'); } catch { view = null; }
      }
      if (this.disposed || this.active || this.lastStop !== r) return { status: 'unknown', reason };
      const phase = !view || view.unconfirmed_step || !terminal.includes(view.status) ? 'unknown' : view.status;
      this.updateLease(r, view ?? cancelProof);
      this.lastState = { phase, reason: view?.reason ?? reason, prefix: view?.completed_prefix.length ?? r.prefix,
        evidence: view, stoppedLocally: true };
      this.onState(this.lastState);
      if (r.row && !view?.read_only && this.lastStop === r && !this.disposed && (!r.row.activityIntent || !view || r.row.sourceEvent)) {
        this.onFact(taskFact(r.row, view, reason, r.id));
      }
      return view ?? { status: 'unknown', reason };
    }).finally(release));
    this.onState({ phase: readOnly ? 'unknown' : 'stopping', reason, prefix: r.prefix, stoppedLocally: true });
  }

  transferPreparedRoom() {
    if (!this.preparedRoom || this.disposed || this.active || this.preparing || this.waitingForRelease()) return null;
    const room = { host: this.host, runtimeId: this.runtimeId, sequence: this.seq };
    this.#retire(true);
    return room;
  }

  dispose() { this.#retire(false); }

  #retire(keepRoom) {
    if (this.disposed) return;
    this.stop('unmounted');
    this.disposed = true;
    this.tabLease.activities.delete(this);
    this.bridge?.dispose();
    if (!keepRoom) this.host.dispose();
    this.lastStop = null;
    clearTimeout(this.releaseTimer);
  }
}
