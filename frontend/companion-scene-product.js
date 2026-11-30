// The dedicated product activity owns one real renderer, one Core scene backend
// and one task at a time. A scene step is issued by Core and read back from the
// same model and GPU. This module never writes hardware or learner answers.
import { CompanionSceneHost } from './companion-scene-host.js';
import { CompanionExecutionBridge } from './companion-execution-bridge.js';
import { CompanionC1Transport, C1_VERSION, C1_V1_CONTRACT_REVISION } from './companion-c1-transport.js';
import { normalizeIdentity } from './companion-motion-controller.js';
import { hasExactFields, isMotionId } from './companion-motion-plan.js';

const contract = Object.freeze({ version: C1_VERSION, contract_revision: C1_V1_CONTRACT_REVISION });
const version = 'companion_scene_task_v1';
const routes = { register: 'renderer/register', observe: 'renderer/observe', plan: 'motion/plan',
  claim: 'motion/claim', receipt: 'motion/receipt', cancel: 'motion/execution/cancel', status: 'motion/execution/status' };
const same = (a, b) => a && b && Object.keys(b).length === Object.keys(a).length
  && Object.keys(b).every(key => Object.hasOwn(a, key) && a[key] === b[key]);
const fail = reason => Object.assign(new Error(reason), { reason });
const now = () => performance.now();
const newId = prefix => prefix + '-' + Array.from(crypto.getRandomValues(new Uint32Array(4)), n => n.toString(16).padStart(8, '0')).join('');
const target = { id: 'red-block', kind: 'target', x: 1.20, z: 1.16, halfX: 0.08, halfZ: 0.08,
  height: 0.40, collidable: true, interactions: ['approach_entity', 'face_entity'] };
const post = { id: 'low-post', kind: 'obstacle', x: 0, z: 1.46, halfX: 0.025, halfZ: 0.025,
  height: 0.35, collidable: true, interactions: [] };

async function http(path, body, signal, keepalive = false) {
  if (signal?.aborted) throw fail('cancelled');
  const request = fetch('/api/companion/' + path, { method: body ? 'POST' : 'GET', credentials: 'same-origin',
    cache: 'no-store', signal, keepalive, ...(body ? { headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) } : {})
  }).then(async response => ({ status: response.status, body: await response.json() }));
  if (!signal) return request;
  // A delayed body reader may settle after local retirement. End our wait immediately.
  return new Promise((resolve, reject) => {
    const abort = () => reject(fail('cancelled'));
    signal.addEventListener('abort', abort, { once: true });
    request.then(value => { signal.removeEventListener('abort', abort); resolve(value); },
      cause => { signal.removeEventListener('abort', abort); reject(cause); });
    if (signal.aborted) abort();
  });
}

function read(response) {
  if (response.status < 200 || response.status >= 300) {
    throw Object.assign(fail(response.body?.detail || 'scene_service_unavailable'), { httpStatus: response.status });
  }
  return response.body;
}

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

const intentVersion = 'b_scene_activity_intent_v1';
const factVersion = 'b_scene_activity_fact_v1';
const roomVersion = 'companion_scene_snapshot_room_v1';
const storeKey = 'ai-tutor.scene-opportunities.v1';
const maxRecords = 128;
const maxJournalLength = maxRecords * 4096; // Includes escaped identity strings and the original wire owner.
const maxLease = 5000;
const terminal = ['completed', 'blocked', 'cancelled', 'unknown'];
const busyReasons = ['scene_resources_busy', 'scene_c1_resources_busy', 'scene_observation_after_release_required',
  'scene_observation_after_c1_required'];
const integer = (value, minimum = 0) => Number.isSafeInteger(value) && value >= minimum;
const flights = new WeakMap();
const tabLeases = new WeakMap();
let journal, journalStore;

function tabLease() {
  let tab;
  try { tab = globalThis.sessionStorage; } catch { /* Manual controls still use the current document. */ }
  tab ??= globalThis;
  if (!tabLeases.has(tab)) tabLeases.set(tab, { key: null, until: 0 });
  return tabLeases.get(tab);
}

function leaseKey(r) {
  const owner = r.row?.owner ?? r.owner;
  return owner && JSON.stringify([owner.expected_identity, owner.scope.activity_id, owner.renderer.renderer_instance_id,
    owner.renderer.execution_epoch, owner.renderer.rig_version, owner.backend.instance_id, r.id]);
}

function normalizedIntent(value) {
  if (!hasExactFields(value, ['version', 'identity', 'activity_id', 'opportunity_key', 'opportunity_seq', 'decision', 'goal'])
      || value.version !== intentVersion || !normalizeIdentity(value.identity) || !isMotionId(value.activity_id)
      || !isMotionId(value.opportunity_key) || value.opportunity_key.length > 89 || !integer(value.opportunity_seq, 1)
      || !['preview', 'accepted', 'rejected', 'readback'].includes(value.decision)
      || !hasExactFields(value.goal, ['kind', 'target_entity_id', 'target_revision', 'wave'])
      || value.goal.kind !== 'approach_entity' || !isMotionId(value.goal.target_entity_id)
      || !integer(value.goal.target_revision, 1) || typeof value.goal.wave !== 'boolean') throw fail('scene_intent_invalid');
  const { kind, target_entity_id, target_revision, wave } = value.goal;
  return { ...value, identity: normalizeIdentity(value.identity), goal: { kind, target_entity_id, target_revision, wave } };
}

function checkStoredRow(row) {
  const intent = normalizedIntent(row.intent);
  if (!['accepted', 'preview', 'rejected'].includes(intent.decision)) throw fail('scene_intent_history_unavailable');
  if (row.owner == null && row.wireGoal == null) return;
  const owner = row.owner, goal = row.wireGoal;
  if (!hasExactFields(owner, ['protocol_version','expected_identity','renderer','scope','backend'])
      || owner.protocol_version !== version || !same(owner.expected_identity, intent.identity)
      || !same(owner.scope, { activity_id: intent.activity_id })
      || !hasExactFields(owner.backend, ['kind','instance_id']) || owner.backend.kind !== 'kinematic_v1'
      || !isMotionId(owner.backend.instance_id) || !hasExactFields(owner.renderer, ['renderer_instance_id','execution_epoch','rig_version'])
      || !isMotionId(owner.renderer.renderer_instance_id) || !integer(owner.renderer.execution_epoch, 1)
      || owner.renderer.rig_version !== 'wave_stay_v1' || !hasExactFields(goal, ['target_entity_id','max_distance','yaw_tolerance_rad','wave'])
      || goal.target_entity_id !== intent.goal.target_entity_id || goal.wave !== intent.goal.wave
      || !Number.isFinite(goal.max_distance) || goal.max_distance <= 0 || goal.yaw_tolerance_rad !== 0.08) {
    throw fail('scene_intent_history_unavailable');
  }
}

function records() {
  try {
    const storage = globalThis.sessionStorage;
    if (journal && storage === journalStore) return journal;
    const encoded = storage?.getItem(storeKey);
    if (encoded && encoded.length > maxJournalLength) throw fail('scene_intent_history_unavailable');
    const entries = encoded == null ? [] : JSON.parse(encoded);
    if (!Array.isArray(entries) || entries.length > maxRecords) throw fail('scene_intent_history_unavailable');
    entries.forEach(checkStoredRow);
    journal = entries; journalStore = storage;
    return journal;
  } catch { throw fail('scene_intent_history_unavailable'); }
}

function saveRecords() {
  const encoded = JSON.stringify(journal);
  if (encoded.length > maxJournalLength) throw fail('scene_intent_history_limit');
  try { globalThis.sessionStorage?.setItem(storeKey, encoded); }
  catch { throw fail('scene_intent_history_unavailable'); }
}

function checkEnvelope(view, owner, taskId) {
  if (!same(view?.identity, owner.expected_identity) || !same(view.renderer, owner.renderer)
      || !same(view.scope, owner.scope) || !same(view.backend, owner.backend)
      || view.protocol_version !== version || view.virtual_only !== true || view.actuator_execution !== false
      || (taskId && view.task_id !== taskId)) throw fail('scene_response_mismatch');
  return view;
}

function checkTask(view, goal) {
  const tombstone = view.goal === null && view.status === 'cancelled' && view.step === null;
  if ((!same(view.goal, goal) && !tombstone) || !['queued','awaiting_result',...terminal].includes(view.status)
      || !Array.isArray(view.completed_prefix) || view.completed_prefix.length > 64
      || !view.completed_prefix.every(step => isMotionId(step?.step_id)
        && integer(step.observation_seq, 1) && integer(step.tick) && integer(step.layout_revision, 1)
        && (step.kind === 'wave' ? step.source === 'c1_renderer_completed'
          && isMotionId(step.c1_execution_id) && step.c1_receipt_seq === 2
          : ['approach_entity','face_entity'].includes(step.kind) && step.source === 'accepted_scene_observation'))
      || (tombstone && (view.completed_prefix.length || view.verified_effects))) throw fail('scene_task_unconfirmed');
  if (view.unconfirmed_step != null
      && (!isMotionId(view.unconfirmed_step.step_id) || view.unconfirmed_step.status !== 'unknown'
        || !integer(view.unconfirmed_step.lease_remaining_ms) || view.unconfirmed_step.lease_remaining_ms > maxLease)) {
    throw fail('scene_task_unconfirmed');
  }
  if (view.verified_effects != null) {
    const e = view.verified_effects;
    if (e.source !== 'accepted_scene_observation' || typeof e.arrived !== 'boolean' || typeof e.facing !== 'boolean'
        || !integer(e.observation_seq, 1) || !integer(e.tick) || !integer(e.layout_revision, 1)) throw fail('scene_effect_unconfirmed');
  }
  if (view.status === 'completed' && (view.unconfirmed_step || view.verified_effects?.arrived !== true
      || view.verified_effects?.facing !== true || (goal.wave && view.completed_prefix.at(-1)?.kind !== 'wave'))) {
    throw fail('scene_effect_unconfirmed');
  }
  return view;
}

function remainingLease(view, received) {
  const step = view?.unconfirmed_step ?? (view?.status === 'awaiting_result' ? view.step : null);
  if (!step) return 0;
  return received + (integer(step.lease_remaining_ms) && step.lease_remaining_ms <= maxLease
    ? step.lease_remaining_ms : maxLease);
}

function taskFact(row, view, reason) {
  const i = row.intent, e = row.targetChanged ? null : view?.verified_effects;
  const outcome = !view && row.unsentStop ? 'interrupted' : !view || view.unconfirmed_step || !terminal.includes(view.status)
      || (row.targetChanged && view.status === 'completed') ? 'unknown' : view.status === 'cancelled' ? 'interrupted' : view.status;
  return { version: factVersion, identity: i.identity, activity_id: i.activity_id, opportunity_key: i.opportunity_key,
    task_id: 'intent-' + i.opportunity_key, target_entity_id: i.goal.target_entity_id, target_revision: i.goal.target_revision,
    source: view ? version : 'local_renderer', outcome, reason: view?.reason ?? reason ?? null,
    arrived: e?.arrived ?? null, facing: e?.facing ?? null, pointing: null,
    completed_steps: view?.completed_prefix.length ?? 0, interrupted_by: row.interruptedBy ?? null,
    renderer: row.owner?.renderer ?? null, backend: row.owner?.backend ?? null,
    observation: e ? { observation_seq: e.observation_seq, tick: e.tick, layout_revision: e.layout_revision } : null,
    unconfirmed_step_id: view?.unconfirmed_step?.step_id ?? null };
}

// One registered renderer and one execution loop serve both product entry points.
export class CompanionSceneActivity {
  constructor({ robot, host, identity, activityId, runtimeId, onState = () => {}, onFact = () => {}, onAvailability = () => {}, canExecute = () => true }) {
    this.robot = robot; this.host = host; this.identity = normalizeIdentity(identity);
    if (!this.identity || !isMotionId(activityId) || !isMotionId(runtimeId)) throw fail('scene_identity_required');
    this.activityId = activityId; this.runtimeId = runtimeId; this.onState = onState; this.onFact = onFact;
    this.onAvailability = onAvailability; this.tabLease = tabLease();
    this.canExecute = canExecute; this.seq = 0; this.active = null;
  }

  current(r) {
    return !this.disposed && this.active === r && !r.abort.signal.aborted;
  }

  state(r, phase, detail = {}) {
    if (this.current(r)) this.onState({ phase, prefix: r.prefix, ...detail });
  }

  async scene(r, operation, fields, absoluteDeadline = r.deadline) {
    if (!this.current(r) || now() >= absoluteDeadline) throw fail('cancelled');
    const signal = AbortSignal.any([r.abort.signal, AbortSignal.timeout(Math.max(1, Math.ceil(absoluteDeadline - now())))]);
    const mutation = ['create', 'claim', 'finish'].includes(operation);
    if (mutation) r.pendingMutation = operation;
    try {
      const result = read(await http('scene/' + operation, { ...r.owner, ...fields }, signal));
      if (!this.current(r) || signal.aborted || now() >= absoluteDeadline) throw fail('cancelled');
      const view = checkEnvelope(result, r.owner, fields.task_id);
      return fields.task_id ? checkTask(view, r.goal) : view;
    } catch (cause) {
      throw Object.assign(cause, { sceneOperation: operation });
    } finally {
      if (mutation && r.pendingMutation === operation) r.pendingMutation = null;
    }
  }

  async observe(r, deadline = r.deadline) {
    const seq = ++this.seq;
    const snapshot = await until(() => {
      try { return this.host.coreSnapshot(seq); }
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
    const world = read(await http('world', null, r.abort.signal));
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
      const world = verifiedWorld ?? read(await http('world', null, r.abort.signal));
      if (!this.current(r) || !same(world.identity, this.identity)) throw fail('scene_identity_changed');
      this.transport = new CompanionC1Transport({ robot: this.robot, contract, sceneReadbackOnly: true,
        wireId: () => newId('scene-renderer'), getPredecessor: () => world.virtual.renderer_binding,
        send: (op, body, opts) => http(routes[op], body, opts.signal) });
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

  async applyIntent(value) {
    const i = normalizedIntent(value);
    if (this.disposed || !same(i.identity, this.identity) || i.activity_id !== this.activityId) throw fail('scene_intent_scope');
    const all = records(), scoped = all.filter(row => same(row.intent.identity, i.identity) && row.intent.activity_id === i.activity_id);
    let row = scoped.find(row => row.intent.opportunity_key === i.opportunity_key);
    const latest = scoped.reduce((n, item) => Math.max(n, item.intent.opportunity_seq), 0);
    if (row && (row.intent.opportunity_seq !== i.opportunity_seq || !same(row.intent.goal, i.goal))) throw fail('scene_intent_conflict');
    if (!row && i.opportunity_seq <= latest) throw fail('scene_intent_stale');
    if (!row) {
      if (all.length >= maxRecords) throw fail('scene_intent_history_limit');
      row = { intent: { ...i, decision: 'preview' }, owner: null, wireGoal: null };
      all.push(row);
      saveRecords();
    }
    if (i.decision === 'rejected') {
      if (row.intent.decision === 'accepted') {
        if (this.active?.row === row && !this.active.lookup) this.stop('scene_intent_rejected');
      } else { row.intent.decision = 'rejected'; saveRecords(); }
      return { status: 'rejected' };
    }
    if (row.intent.decision === 'rejected') return { status: 'rejected' };
    if (i.decision === 'preview') return { status: 'preview' };
    const lookup = i.decision === 'readback' || row.intent.decision === 'accepted';
    if (!lookup && i.opportunity_seq < latest) throw fail('scene_intent_stale');
    const running = flights.get(row);
    if (running?.activity.current(running.run)) return running.run.promise;
    if (this.stopPending) {
      if (this.lastStop?.row === row) return this.lastStop.stopPromise;
      throw fail('scene_busy');
    }
    if (this.active || (!lookup && this.waitingForRelease())) throw fail('scene_busy');
    row.intent.decision = 'accepted';
    saveRecords();
    if (lookup && !row.owner) {
      const reason = row.unsentStop ? 'scene_stopped' : 'scene_original_task_unknown';
      this.onFact(taskFact(row, null, reason));
      return { status: 'unknown', reason };
    }
    if (!lookup && !this.canExecute()) {
      row.unsentStop = true; saveRecords();
      throw fail('scene_input_blocked');
    }
    return this.launch(row, i.goal.wave, lookup);
  }

  run(wave = true) {
    return this.launch(null, Boolean(wave), false);
  }

  launch(row, wave, lookup) {
    if (this.disposed || this.active || (!lookup && (this.waitingForRelease() || !this.canExecute()))) {
      return Promise.reject(fail('scene_busy'));
    }
    const r = { id: row ? 'intent-' + row.intent.opportunity_key : newId('task'), row, wave, lookup,
      deadline: now() + 60000, abort: new AbortController(), owner: null, mayHaveTask: false, prefix: 0,
      goal: row?.wireGoal ?? null, targetId: row?.intent.goal.target_entity_id ?? 'red-block' };
    this.active = r;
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

    const detail = { reason: view?.reason ?? reason, evidence: view };
    this.lastState = { phase, prefix: r.prefix, ...detail };
    this.state(r, phase, detail);
    if (r.row && this.current(r)) this.onFact(taskFact(r.row, view, reason));
    return view ?? { status: 'unknown', reason };
  }

  async execute(r) {
    try {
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
      const previousOwner = this.connection;
      await this.open(r);
      if (r.lookup) return this.present(r, await this.readOriginal(r), 'scene_original_task_unconfirmed');
      const snapshot = await this.observeNewTask(r, previousOwner);
      if (r.row && !this.targetCurrent(r, snapshot)) throw fail('scene_target_changed');
      if (!this.canExecute() || !this.current(r)) throw fail('scene_input_blocked');
      r.goal = { target_entity_id: r.targetId, max_distance: snapshot.robot.radius + 0.12, yaw_tolerance_rad: 0.08, wave: r.wave };
      if (r.row) { r.row.owner = r.owner; r.row.wireGoal = r.goal; saveRecords(); }
      const key = { task_id: r.id };
      r.mayHaveTask = true;
      let view = await this.scene(r, 'create', { ...key, goal: r.goal });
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
            || step.skill?.target_entity_id !== r.targetId) throw fail('scene_grant_mismatch');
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
    const confirmed = remainingLease(view, now());
    const until = confirmed || (!view || !terminal.includes(view.status) ? r.releaseAt || 0 : 0);
    if (this.tabLease.key === key || this.tabLease.until <= now() || until >= this.tabLease.until) {
      this.tabLease.key = key;
      this.tabLease.until = until;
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
    return Boolean(this.stopPending) || until > now();
  }

  stop(reason = 'explicit_stop') { this.#stop(reason, false); }

  #stop(reason, readOnly) {
    const r = this.active;
    this.active = null;
    if (r) {
      if (r.claimPending) r.releaseAt = Math.max(r.releaseAt || 0, now() + maxLease);
      if (r.releaseAt) this.updateLease(r, null);
      r.abort.abort(reason);
    }
    this.host.stop(reason);
    this.bridge?.cancel(reason, { localOnly: readOnly });
    if (!r || this.disposed) return;
    this.lastStop = r;
    if (r.row && !r.lookup) {
      if (!r.mayHaveTask && !r.row.owner) r.row.unsentStop = true;
      r.row.interruptedBy = ['voice','input','privacy','explicit_stop','hidden','unmounted'].includes(reason) ? reason : null;
      try { saveRecords(); } catch { /* The already-written owner still prevents a fresh create. */ }
    }
    this.stopPending = r.mayHaveTask && Boolean(r.owner) && !r.readingAfterLoss;
    if (!this.stopPending) {
      const phase = readOnly || r.readingAfterLoss || r.lookup ? 'unknown' : 'cancelled';
      r.stopPromise = Promise.resolve({ status: phase, reason });
      this.lastState = { phase, reason, prefix: r.prefix, stoppedLocally: true };
      this.onState(this.lastState);
      if (r.row && !r.lookup && this.lastStop === r && !this.disposed) this.onFact(taskFact(r.row, null, reason));
      return;
    }
    const body = { ...r.owner, task_id: r.id };
    const original = async op => {
      const view = read(await http('scene/' + op, body, AbortSignal.timeout(3000), op === 'cancel'));
      return checkTask(checkEnvelope(view, r.owner, r.id), r.goal);
    };
    r.stopPromise = Promise.resolve().then(async () => {
      let view = null;
      try { view = await original(readOnly ? 'status' : 'cancel'); }
      catch {
        if (!readOnly && !this.disposed && this.lastStop === r) {
          try { view = await original('status'); } catch { /* Keep the original hold and unknown outcome. */ }
        }
      }
      if (this.disposed || this.active || this.lastStop !== r) return { status: 'unknown', reason };
      this.stopPending = false;
      const phase = !view || view.unconfirmed_step || !terminal.includes(view.status) ? 'unknown' : view.status;
      this.updateLease(r, view);
      this.lastState = { phase, reason: view?.reason ?? reason, prefix: view?.completed_prefix.length ?? r.prefix,
        evidence: view, stoppedLocally: true };
      this.onState(this.lastState);
      if (r.row && this.lastStop === r && !this.disposed) this.onFact(taskFact(r.row, view, reason));
      return view ?? { status: 'unknown', reason };
    });
    this.onState({ phase: readOnly ? 'unknown' : 'stopping', reason, prefix: r.prefix, stoppedLocally: true });
  }

  dispose() {
    if (this.disposed) return;
    this.stop('unmounted');
    this.disposed = true;
    this.bridge?.dispose();
    this.host.dispose();
    this.lastStop = null;
    clearTimeout(this.releaseTimer);
  }
}

const words = {
  zh: { route: '场景布局', direct: '直达红色积木', moved: '积木在另一处', detour: '绕过矮柱', blocked: '矮柱封路',
    wave: '到达后挥手', start: '让小宇走向积木', stop: '停止场景动作', ready: '小宇已准备好。', warming: '正在准备场景…',
    starting: '正在确认场景和目标。', approach_entity: '小宇正在走向积木。', face_entity: '小宇正在转向积木。',
    waving: '小宇正在挥手。', completed: '演示完成。', sealed: '当前布局没有可通过的路线。',
    checking: '正在核对原任务。', preview: '正在预览场景建议。', rejected: '本次场景建议未执行。',
    waiting: '正在等待上一次动作的执行许可到期。', stoppedUnknown: '小宇已在本页停止。停止前的最后一步尚未确认。',
    stopping: '已在本页停止，正在等待服务确认。', cancelled: '动作已停止。', paused: '当前语音或输入活动已暂停动作。',
    unknown: '动作结果未能确认。', prefix: '服务已确认的步骤', unavailable: '当前设备暂时不能流畅播放场景动作。' },
  en: { route: 'Scene layout', direct: 'Direct path to the red block', moved: 'Block in another position', detour: 'Go around the post',
    blocked: 'Path blocked by the post', wave: 'Wave on arrival', start: 'Ask Xiao Yu to approach the block', stop: 'Stop scene action',
    ready: 'Xiao Yu is ready.', warming: 'Preparing the scene…', starting: 'Checking the scene and target.',
    approach_entity: 'Xiao Yu is approaching the block.', face_entity: 'Xiao Yu is turning toward the block.', waving: 'Xiao Yu is waving.',
    completed: 'Demonstration complete.', sealed: 'There is no clear route in this layout.', stopping: 'Stopped here. Waiting for confirmation.',
    checking: 'Checking the original task.', preview: 'Previewing the scene suggestion.', rejected: 'This scene suggestion was declined.',
    waiting: 'Waiting for the previous motion permission to expire.', stoppedUnknown: 'Xiao Yu stopped here. The last step before stopping is unconfirmed.',
    cancelled: 'Movement stopped.', paused: 'The current recording or input has paused movement.',
    unknown: 'The outcome could not be confirmed.', prefix: 'Steps confirmed by the service', unavailable: 'This device cannot play the scene smoothly right now.' }
};

class SceneDemoElement extends HTMLElement {
  static get observedAttributes() { return ['identity', 'activity-id', 'blocked', 'blocked-reason', 'lang', 'scene-intent']; }

  connectedCallback() {
    const mount = this.mount = {};
    if (customElements.get('ai-tutor-robot')) this.initialize();
    else customElements.whenDefined('ai-tutor-robot').then(() => {
      if (this.isConnected && this.mount === mount && !this.nodes) this.initialize();
    });
  }

  attributeChangedCallback(name, old, value) {
    if (!this.isConnected || old === value || !customElements.get('ai-tutor-robot')) return;
    if (!this.nodes || name === 'identity' || name === 'activity-id') this.initialize();
    else if (name === 'scene-intent') this.consumeAttribute();
    else {
      if (name === 'blocked' && value === 'true') {
        const reason = this.getAttribute('blocked-reason');
        this.activity?.stop(['voice','input','privacy'].includes(reason) ? reason : 'product_blocked');
      }
      this.render();
    }
  }

  getSceneTargets() { return this.activity?.getSceneTargets() ?? []; }

  applySceneIntent(value) {
    return this.activity?.applyIntent(value) ?? Promise.reject(fail('scene_unavailable'));
  }

  consumeAttribute() {
    const raw = this.getAttribute('scene-intent'), activity = this.activity;
    if (!activity || raw === null) return;
    const hint = (phase, reason = null) => {
      if (this.activity !== activity || this.getAttribute('scene-intent') !== raw || activity.active) return;
      this.state = { phase, reason }; this.render();
    };
    let value;
    try {
      if (raw.length > 4096) throw fail('scene_intent_invalid');
      value = JSON.parse(raw);
    } catch { hint('rejected', 'scene_intent_invalid'); return; }
    void this.applySceneIntent(value).then(result => {
      if (['preview', 'rejected'].includes(result?.status)) hint(result.status);
    }, cause => hint('rejected', cause.reason || 'scene_intent_invalid'));
  }

  initialize(force = false) {
    let identity;
    try { identity = normalizeIdentity(JSON.parse(this.getAttribute('identity'))); } catch { /* Waiting for the owner attributes. */ }
    const activityId = this.getAttribute('activity-id');
    if (!force && this.activity && same(identity, this.activity.identity) && activityId === this.activity.activityId) return;
    this.clearActivity();
    if (!identity || !isMotionId(activityId)) { this.replaceChildren(); return; }
    const element = (tag, className) => {
      const node = document.createElement(tag);
      if (className) node.className = className;
      return node;
    };
    const stage = element('div', 'home-robot-scene has-room'), controls = element('div', 'scene-controls');
    const layout = element('select'), layoutLabel = element('label'), waveLabel = element('label');
    const wave = element('input'), start = element('button', 'primary'), stop = element('button', 'text-button');
    const status = element('p'), robot = element('ai-tutor-robot');
    start.type = stop.type = 'button'; wave.type = 'checkbox'; wave.checked = true;
    start.dataset.sceneStart = 'true'; stop.dataset.sceneStop = 'true'; layout.dataset.sceneLayout = 'true';
    status.setAttribute('role', 'status'); status.setAttribute('aria-live', 'polite'); status.dataset.sceneStatus = 'true';
    const layoutTitle = element('span'), waveTitle = element('span');
    for (const mode of ['direct', 'moved', 'detour', 'blocked']) {
      const option = element('option'); option.value = mode; layout.append(option);
    }
    layout.value = this.layout || 'direct';
    layoutLabel.append(layoutTitle, layout); waveLabel.append(wave, waveTitle);
    controls.append(layoutLabel, waveLabel, start, stop); stage.append(robot);
    this.nodes = { robot, layout, layoutTitle, waveTitle, wave, start, stop, status };
    this.replaceChildren(stage, controls, status);
    const runtimeId = newId('scene');
    try {
      const mode = layout.value, entities = [{ ...target, z: mode === 'moved' ? 0.32 : target.z }];
      if (mode === 'detour' || mode === 'blocked') entities.push({ ...post, z: mode === 'blocked' ? 0.85 : post.z });
      const host = new CompanionSceneHost({ element: robot, runtimeId, initialPose: { x: -1.18, z: 1, yaw: 0 }, entities,
        decorations: false });
      this.activity = new CompanionSceneActivity({ robot, host, identity, activityId, runtimeId,
        onAvailability: () => { if (this.nodes?.robot === robot) this.render(); },
        canExecute: () => this.nodes?.robot === robot && this.isConnected && !document.hidden && this.getAttribute('blocked') !== 'true',
        onState: state => {
          if (this.nodes?.robot === robot) { this.state = state; this.render(); }
        },
        onFact: fact => {
          if (this.nodes?.robot !== robot || !this.isConnected) return;
          const signature = JSON.stringify(fact);
          if (this.lastFact === signature) return;
          this.lastFact = signature;
          this.dispatchEvent(new CustomEvent('companion-scene-fact', { bubbles: true, composed: true, detail: structuredClone(fact) }));
        } });
    } catch (cause) { this.state = { phase: 'unavailable', reason: cause.reason || cause.message }; }
    const listeners = this.listeners = new AbortController(), options = { signal: listeners.signal };
    layout.addEventListener('change', () => { this.layout = layout.value; this.initialize(true); }, options);
    start.addEventListener('click', () => {
      if (!start.disabled && this.activity) void this.activity.run(wave.checked).catch(() => {});
    }, options);
    stop.addEventListener('click', () => this.activity?.stop(), options);
    document.addEventListener('visibilitychange', () => { if (document.hidden) this.activity?.stop('hidden'); }, options);
    window.addEventListener('pagehide', () => this.activity?.stop('hidden'), options);
    robot.addEventListener('renderer-readiness', () => this.render(), options);
    this.render();
    this.consumeAttribute();
  }

  render() {
    const n = this.nodes;
    if (!n) return;
    const lang = this.getAttribute('lang') === 'en' ? 'en' : 'zh', t = words[lang];
    const blocked = this.getAttribute('blocked') === 'true', active = Boolean(this.activity?.active);
    const graphics = n.robot.getRendererDiagnostics?.(), ready = graphics?.state === 'ready';
    const phase = this.state?.phase ?? (blocked ? 'paused' : ready ? 'ready' : graphics?.state === 'unavailable' ? 'unavailable' : 'warming');
    this.dataset.scenePhase = phase;
    this.dataset.completedSteps = String(this.state?.prefix || 0);
    this.dataset.sceneReason = this.state?.reason || '';
    n.robot.setAttribute('lang', lang);
    n.layoutTitle.textContent = t.route + ' '; n.waveTitle.textContent = ' ' + t.wave;
    for (const option of n.layout.options) option.textContent = t[option.value];
    n.start.textContent = t.start; n.stop.textContent = t.stop;
    const waiting = this.activity?.waitingForRelease();
    n.start.disabled = blocked || waiting || !ready || !this.activity || (active && !['completed','blocked','cancelled','unknown'].includes(phase));
    n.layout.disabled = n.wave.disabled = waiting || active && !['completed','blocked','cancelled','unknown'].includes(phase);
    n.stop.hidden = !active || ['completed', 'blocked', 'cancelled', 'unknown'].includes(phase);
    const text = phase === 'unknown' && this.state?.stoppedLocally ? t.stoppedUnknown
      : t[phase === 'wave' ? 'waving' : phase === 'blocked' ? 'sealed' : phase] || t.unknown;
    const message = this.state?.prefix ? text + ' ' + t.prefix + ' ' + this.state.prefix + '.' : text;
    if (n.status.textContent !== message) n.status.textContent = message;
  }

  clearActivity() {
    this.listeners?.abort();
    this.nodes = null; this.state = null; this.lastFact = null;
    this.activity?.dispose(); this.activity = null;
  }

  disconnectedCallback() { this.mount = null; this.clearActivity(); }
}

if (!customElements.get('ai-tutor-scene-demo')) customElements.define('ai-tutor-scene-demo', SceneDemoElement);
