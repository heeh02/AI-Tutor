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
const activityVersion = 'companion_activity_scene_intent_v1';
const proposalVersion = 'companion_scene_proposal_v1';
const projectionVersion = 'companion_teaching_scene_projection_v1';
const teachingBridgeVersion = 'companion_teaching_scene_bridge_v1';
const storeKey = 'ai-tutor.scene-opportunities.v1';
const maxRecords = 128;
const maxJournalLength = maxRecords * 4096; // Includes escaped identity strings and the original wire owner.
const maxLease = 5000;
const terminal = ['completed', 'blocked', 'cancelled', 'unknown'];
const busyReasons = ['scene_resources_busy', 'scene_c1_resources_busy', 'scene_observation_after_release_required',
  'scene_observation_after_c1_required'];
const archiveFields = new Set(['protocol_version','identity','scope','renderer','backend','virtual_only','actuator_execution',
  'task_id','status','reason','steps_issued','replans','completed_prefix','verified_effects','verified_interruption',
  'invalidated_steps','last_c1_receipt','unconfirmed_step','stage_counts','step','task_remaining_ms','read_only','can_execute','automatic_replay']);
const integer = (value, minimum = 0) => Number.isSafeInteger(value) && value >= minimum;
const interruptions = ['voice','input','privacy','explicit_stop','hidden','unmounted'];
const flights = new WeakMap();
const tabLeases = new WeakMap();
let journal, journalStore, journalBytes;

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

function teachingCapability(raw) {
  if (!raw || raw.length > 16384) return false;
  let scene;
  try { scene = JSON.parse(raw); } catch { return false; }
  const extension = scene?.activity_intents;
  return scene?.available === true && scene.contract_version === version && scene.snapshot_version === roomVersion
    && scene.backend_id === 'kinematic_v1' && scene.virtual_only === true && scene.actuator_execution === false
    && extension?.available === true && extension.contract_version === activityVersion && extension.proposal_version === proposalVersion
    && extension.source_contract === 'learning_submission_v2' && extension.creator === 'bound_renderer_bridge'
    && extension.max_steps === 64 && extension.max_replans === 4 && extension.max_task_duration_ms === 60000
    && extension.active_pointing === false && Array.isArray(extension.skills) && extension.skills.length === 2
    && extension.skills.includes('approach_face') && extension.skills.includes('approach_face_wave');
}

function normalizedTeachingIntent(value) {
  if (!hasExactFields(value, ['schema_version', 'opportunity_id', 'source', 'expected_target', 'proposal'])
      || value.schema_version !== activityVersion || !isMotionId(value.opportunity_id)) throw fail('scene_intent_invalid');
  const { source, expected_target, proposal } = value;
  if (!hasExactFields(source, ['client_submission_id', 'original_generation']) || !isMotionId(source.client_submission_id)
      || !integer(source.original_generation) || !hasExactFields(expected_target, ['entity_id', 'revision'])
      || !isMotionId(expected_target.entity_id) || !integer(expected_target.revision, 1)
      || !hasExactFields(proposal, ['schema_version', 'skill', 'target', 'budget']) || proposal.schema_version !== proposalVersion
      || !['approach_face', 'approach_face_wave'].includes(proposal.skill)) throw fail('scene_intent_invalid');
  const { target, budget } = proposal;
  if (!(same(target, { only_target: true }) || same(target, { entity_id: expected_target.entity_id }))
      || !hasExactFields(budget, ['max_steps', 'max_replans', 'timeout_ms'])
      || !integer(budget.max_steps, 1) || budget.max_steps > 64 || !integer(budget.max_replans) || budget.max_replans > 4
      || !integer(budget.timeout_ms, 1) || budget.timeout_ms > 60000) throw fail('scene_intent_invalid');
  return { schema_version: activityVersion, opportunity_id: value.opportunity_id,
    source: { client_submission_id: source.client_submission_id, original_generation: source.original_generation },
    expected_target: { entity_id: expected_target.entity_id, revision: expected_target.revision },
    proposal: { schema_version: proposalVersion, skill: proposal.skill, target: { ...target },
      budget: { max_steps: budget.max_steps, max_replans: budget.max_replans, timeout_ms: budget.timeout_ms } } };
}

function teachingOpportunity(activityIntent, identity, activityId) {
  return { version: activityVersion, identity, activity_id: activityId, decision: 'accepted',
    opportunity_key: activityIntent.opportunity_id, goal: { kind: 'approach_entity',
      target_entity_id: activityIntent.expected_target.entity_id, target_revision: activityIntent.expected_target.revision,
      wave: activityIntent.proposal.skill === 'approach_face_wave' } };
}

function normalizedGuard(value, identity, activityId) {
  if (!hasExactFields(value, ['schema_version', 'identity', 'activity_id', 'scene_instance_id', 'layout_revision', 'issued_at_ms', 'expires_at_ms'])
      || value.schema_version !== projectionVersion || !same(normalizeIdentity(value.identity), identity) || value.activity_id !== activityId
      || !isMotionId(value.scene_instance_id) || !integer(value.layout_revision, 1) || !integer(value.issued_at_ms)
      || !integer(value.expires_at_ms, 1) || value.expires_at_ms <= value.issued_at_ms || value.expires_at_ms - value.issued_at_ms > 60000) {
    throw fail('scene_intent_scope');
  }
  return { ...value, identity };
}

async function activityTaskId(key) {
  const hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(key));
  return 'activity-' + Array.from(new Uint8Array(hash), byte => byte.toString(16).padStart(2, '0')).join('');
}

function validSource(event, opportunity) {
  return hasExactFields(event, ['request_id','event_id','event_version']) && event.request_id === opportunity
    && isMotionId(event.event_id) && integer(event.event_version, 1);
}

function sameOwner(a, b) {
  return a?.protocol_version === version && b?.protocol_version === version && same(a.expected_identity, b.expected_identity)
    && same(a.renderer, b.renderer) && same(a.scope, b.scope) && same(a.backend, b.backend);
}

function checkStoredRow(row) {
  let intent;
  if (row.activityIntent !== undefined) {
    const native = normalizedTeachingIntent(row.activityIntent), identity = normalizeIdentity(row.intent.identity);
    intent = teachingOpportunity(native, identity, row.intent.activity_id);
    if (!identity || !isMotionId(intent.activity_id) || !same(intent.goal, row.intent.goal)
        || !same({ ...row.intent, identity, goal: intent.goal }, intent)
        || (row.taskId !== undefined && !/^activity-[0-9a-f]{64}$/.test(row.taskId))
        || (row.owner && !row.taskId) || (row.intentDigest !== undefined && !/^[a-f0-9]{64}$/.test(row.intentDigest))
        || ((row.sourceEvent !== undefined) !== (row.intentDigest !== undefined))
        || (row.createConflict !== undefined && (row.createConflict !== true || !row.owner || row.sourceEvent))
        || (row.sourceEvent !== undefined && (!row.owner || !validSource(row.sourceEvent, native.opportunity_id)))) {
      throw fail('scene_intent_history_unavailable');
    }
    row.activityIntent = native;
  } else {
    intent = normalizedIntent(row.intent);
    if (row.taskId !== undefined) throw fail('scene_intent_history_unavailable');
  }
  if (!['accepted', 'preview', 'rejected'].includes(intent.decision)
      || (row.interruptedBy != null && !interruptions.includes(row.interruptedBy))
      || (row.unsentStop !== undefined && typeof row.unsentStop !== 'boolean')
      || (row.targetChanged !== undefined && typeof row.targetChanged !== 'boolean')) throw fail('scene_intent_history_unavailable');
  if (!Object.hasOwn(row, 'owner') || !Object.hasOwn(row, 'wireGoal')
      || (row.owner != null && intent.decision !== 'accepted')) throw fail('scene_intent_history_unavailable');
  if (row.owner === null && row.wireGoal === null) return intent;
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
  return intent;
}

function records() {
  try {
    const storage = globalThis.sessionStorage;
    const encoded = storage.getItem(storeKey);
    if (journal && storage === journalStore && encoded === journalBytes) return journal;
    if (encoded && encoded.length > maxJournalLength) throw fail('scene_intent_history_unavailable');
    const entries = encoded == null ? [] : JSON.parse(encoded);
    if (!Array.isArray(entries) || entries.length > maxRecords) throw fail('scene_intent_history_unavailable');
    const keys = new Map(), sequences = new Set();
    for (const row of entries) {
      const i = checkStoredRow(row), scope = [i.identity, i.activity_id];
      const key = JSON.stringify([...scope, i.opportunity_key]), seq = JSON.stringify([...scope, i.opportunity_seq]);
      if (keys.has(key) || (i.opportunity_seq && sequences.has(seq))) throw fail('scene_intent_history_unavailable');
      keys.set(key, row);
      if (i.opportunity_seq) sequences.add(seq);
    }
    // A restored document can see decisions made by another document in the same tab.
    // Keep live row references, and never silently discard or roll back a known barrier.
    if (journal && storage === journalStore) {
      const replacements = journal.map(old => {
        const i = old.intent, row = keys.get(JSON.stringify([normalizeIdentity(i.identity), i.activity_id, i.opportunity_key]));
        if (!row || i.version !== row.intent.version || i.opportunity_seq !== row.intent.opportunity_seq
            || !same(i.goal, row.intent.goal) || (i.decision !== 'preview' && row.intent.decision !== i.decision)
            || (old.owner && (!sameOwner(old.owner, row.owner) || !same(old.wireGoal, row.wireGoal)))
            || (old.taskId && old.taskId !== row.taskId) || (old.intentDigest && old.intentDigest !== row.intentDigest)
            || (old.sourceEvent && !same(old.sourceEvent, row.sourceEvent)) || (old.targetChanged && !row.targetChanged)
            || (old.unsentStop && !row.unsentStop) || (old.createConflict && !row.createConflict)
            || JSON.stringify(old.activityIntent) !== JSON.stringify(row.activityIntent)) {
          throw fail('scene_intent_history_unavailable');
        }
        return [old, row];
      });
      for (const [old, row] of replacements) entries[entries.indexOf(row)] = Object.assign(old, row);
    }
    journal = entries; journalStore = storage; journalBytes = encoded;
    return journal;
  } catch { throw fail('scene_intent_history_unavailable'); }
}

function saveRecords(entries = journal) {
  const encoded = JSON.stringify(entries);
  if (encoded.length > maxJournalLength) throw fail('scene_intent_history_limit');
  try {
    const storage = globalThis.sessionStorage;
    if (storage !== journalStore || storage.getItem(storeKey) !== journalBytes) throw fail('scene_intent_history_unavailable');
    storage.setItem(storeKey, encoded);
    if (storage.getItem(storeKey) !== encoded) throw fail('scene_intent_history_unavailable');
    journalBytes = encoded;
  }
  catch { throw fail('scene_intent_history_unavailable'); }
}

// Commit replay authority to session storage before changing the shared row used by live flights.
function saveRow(row, changes = {}) {
  const all = records(), index = all.indexOf(row);
  if (index < 0 && all.length >= maxRecords) throw fail('scene_intent_history_limit');
  const next = [...all];
  next[index < 0 ? all.length : index] = { ...row, ...changes };
  saveRecords(next);
  Object.assign(row, changes);
  if (index < 0) all.push(row);
}

function checkEnvelope(view, owner, taskId) {
  if (!same(view?.identity, owner.expected_identity) || !same(view.renderer, owner.renderer)
      || !same(view.scope, owner.scope) || !same(view.backend, owner.backend)
      || view.protocol_version !== version || view.virtual_only !== true || view.actuator_execution !== false
      || (taskId && view.task_id !== taskId)) throw fail('scene_response_mismatch');
  return view;
}

function checkTask(view, r, operation) {
  const goal = r.goal, native = r.row?.activityIntent, owner = r.row?.owner ?? r.owner;
  const archive = !Object.hasOwn(view, 'goal');
  const tombstone = view.goal === null && view.status === 'cancelled' && view.step === null;
  if (archive) {
    if (!['status','recover'].includes(operation) || Object.keys(view).some(key => !archiveFields.has(key))
        || view.read_only !== true || view.can_execute !== false
        || view.automatic_replay !== false || view.step !== null || view.task_remaining_ms !== 0 || !terminal.includes(view.status)
        || !integer(view.steps_issued) || view.steps_issued > (native?.proposal.budget.max_steps ?? 64)
        || !integer(view.replans) || view.replans > (native?.proposal.budget.max_replans ?? 4)
        || !Object.hasOwn(view, 'verified_effects') || !Object.hasOwn(view, 'unconfirmed_step')
        || (view.reason !== null && (!isMotionId(view.reason) || view.status === 'completed'))) throw fail('scene_archive_unconfirmed');
  } else if ((native && operation === 'recover') || (!same(view.goal, goal) && !tombstone)
      || ['read_only','can_execute','automatic_replay'].some(k => Object.hasOwn(view, k))) {
    throw fail('scene_task_unconfirmed');
  }
  if (native && !tombstone && !archive) {
    if (!same(view.budget, native.proposal.budget) || typeof view.intent_digest !== 'string' || !/^[a-f0-9]{64}$/.test(view.intent_digest)
        || (r.intentDigest && r.intentDigest !== view.intent_digest)
        || !integer(view.steps_issued) || view.steps_issued > view.budget.max_steps || !integer(view.replans)
        || view.replans > view.budget.max_replans || !integer(view.task_remaining_ms) || view.task_remaining_ms > view.budget.timeout_ms) {
      throw fail('scene_intent_unconfirmed');
    }
    if (['create','claim','status','finish'].includes(operation)) {
      const source = view.source_event;
      if (!validSource(source, native.opportunity_id) || (r.sourceEvent && !same(r.sourceEvent, source))) {
        throw fail('scene_intent_source_unconfirmed');
      }
    }
  }
  const targetMatches = fact => {
    if (!Object.hasOwn(fact, 'target_entity_id') && !Object.hasOwn(fact, 'target_revision')) return !native;
    return fact.target_entity_id === goal.target_entity_id && integer(fact.target_revision, 1)
      && (!r.row || fact.target_revision === r.row.intent.goal.target_revision);
  };
  if (!['queued','awaiting_result',...terminal].includes(view.status)
      || !Array.isArray(view.completed_prefix) || view.completed_prefix.length > 64
      || (view.steps_issued !== undefined && view.completed_prefix.length > view.steps_issued)
      || !view.completed_prefix.every(step => isMotionId(step?.step_id) && targetMatches(step)
        && integer(step.observation_seq, 1) && integer(step.tick) && integer(step.layout_revision, 1)
        && (step.kind === 'wave' ? goal.wave && step.source === 'c1_renderer_completed'
          && step.c1_execution_id === 'wave-' + owner.renderer.execution_epoch + '-' + step.step_id && step.c1_receipt_seq === 2
          : ['approach_entity','face_entity'].includes(step.kind) && step.source === 'accepted_scene_observation'))
      || (tombstone && (view.completed_prefix.length || view.verified_effects))) throw fail('scene_task_unconfirmed');
  const ids = new Set();
  let previous = null;
  const follows = step => !previous || (step.observation_seq >= previous.observation_seq
    && step.tick >= previous.tick && step.layout_revision >= previous.layout_revision);
  for (const step of view.completed_prefix) {
    if (ids.has(step.step_id) || previous?.kind === 'wave' || !follows(step)) throw fail('scene_task_unconfirmed');
    ids.add(step.step_id);
    previous = step;
  }
  if (view.unconfirmed_step != null
      && (!isMotionId(view.unconfirmed_step.step_id) || view.unconfirmed_step.status !== 'unknown'
        || !integer(view.unconfirmed_step.lease_remaining_ms) || view.unconfirmed_step.lease_remaining_ms > maxLease)) {
    throw fail('scene_task_unconfirmed');
  }
  if (view.status === 'awaiting_result' && (!isMotionId(view.step?.step_id) || !integer(view.step.lease_remaining_ms)
      || view.step.lease_remaining_ms > maxLease)) throw fail('scene_task_unconfirmed');
  if (view.verified_effects != null) {
    const e = view.verified_effects;
    if (e.source !== 'accepted_scene_observation' || !targetMatches(e) || !follows(e) || typeof e.arrived !== 'boolean' || typeof e.facing !== 'boolean'
        || !integer(e.observation_seq, 1) || !integer(e.tick) || !integer(e.layout_revision, 1)) throw fail('scene_effect_unconfirmed');
  }
  if (view.status === 'completed' && (view.unconfirmed_step || view.verified_effects?.arrived !== true
      || view.verified_effects?.facing !== true || (goal.wave && view.completed_prefix.at(-1)?.kind !== 'wave'))) {
    throw fail('scene_effect_unconfirmed');
  }
  if (native && !archive && !tombstone && operation === 'create' && !r.row.sourceEvent) {
    saveRow(r.row, { sourceEvent: { ...view.source_event }, intentDigest: view.intent_digest });
    r.sourceEvent = r.row.sourceEvent;
    r.intentDigest = r.row.intentDigest;
  }
  return view;
}

function taskFact(row, view, reason, taskId) {
  const i = row.intent, e = row.targetChanged ? null : view?.verified_effects;
  const outcome = !view && row.unsentStop ? 'interrupted' : !view || view.unconfirmed_step || !terminal.includes(view.status)
      || (row.targetChanged && view.status === 'completed') ? 'unknown' : view.status === 'cancelled' ? 'interrupted' : view.status;
  return { version: factVersion, identity: i.identity, activity_id: i.activity_id, opportunity_key: i.opportunity_key,
    task_id: taskId, target_entity_id: i.goal.target_entity_id, target_revision: i.goal.target_revision,
    source: view ? version : 'local_renderer', outcome, reason: view?.reason ?? reason ?? null,
    arrived: e?.arrived ?? null, facing: e?.facing ?? null, pointing: null,
    completed_steps: view?.completed_prefix.length ?? 0, interrupted_by: row.interruptedBy ?? null,
    renderer: row.owner?.renderer ?? null, backend: row.owner?.backend ?? null,
    observation: e ? { observation_seq: e.observation_seq, tick: e.tick, layout_revision: e.layout_revision } : null,
    unconfirmed_step_id: view?.unconfirmed_step?.step_id ?? null };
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
      const result = read(await http('scene/' + operation, { ...r.owner, ...fields }, signal));
      if (!this.current(r) || signal.aborted || now() >= absoluteDeadline) throw fail('cancelled');
      const taskId = operation === 'create' ? r.id : fields.task_id;
      const view = checkEnvelope(result, r.owner, taskId);
      if (taskId) checkTask(view, r, operation);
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
      const view = read(await http('scene/' + op, body, AbortSignal.timeout(3000), op === 'cancel'));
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
  static get observedAttributes() { return ['identity', 'activity-id', 'blocked', 'blocked-reason', 'lang', 'scene-intent', 'scene-capability']; }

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
      if (name === 'scene-capability' && !teachingCapability(value) && this.activity?.active?.guard) {
        this.activity.stop('scene_capability_changed');
      }
      if (name === 'blocked' && value === 'true') {
        const reason = this.getAttribute('blocked-reason');
        this.activity?.stop(['voice','input','privacy'].includes(reason) ? reason : 'product_blocked');
      }
      this.render();
    }
  }

  getSceneTargets() { return this.activity?.getSceneTargets() ?? []; }

  getTeachingSceneContext() { return this.activity?.getTeachingSceneContext() ?? null; }

  prepareTeachingScene() { return this.activity?.prepareTeachingScene() ?? Promise.reject(fail('scene_unavailable')); }

  acceptTeachingSceneProposal(intent, guard) {
    const activity = this.activity;
    const result = activity?.acceptTeachingSceneProposal(intent, guard) ?? Promise.reject(fail('scene_unavailable'));
    // D's synchronous WebAssembly event handler can discard the returned Promise.
    void result.catch(cause => {
      if (activity && this.activity === activity && !activity.active && !activity.stopPending) {
        this.state = { phase: 'rejected', reason: cause.reason || 'scene_intent_invalid' };
        this.render();
      }
    });
    return result;
  }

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

  createControls() {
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
    this.replaceChildren(stage, controls, status);
    return { robot, layout, layoutTitle, waveTitle, wave, start, stop, status };
  }

  initialize(force = false) {
    let identity;
    try { identity = normalizeIdentity(JSON.parse(this.getAttribute('identity'))); } catch { /* Waiting for the owner attributes. */ }
    const activityId = this.getAttribute('activity-id');
    if (!force && this.activity && same(identity, this.activity.identity) && activityId === this.activity.activityId) return;
    const previous = this.activity;
    const warmedNodes = !force && identity && previous && activityId === previous.activityId
      && same({ ...previous.identity, generation: identity.generation }, identity) ? this.nodes : null;
    // An idle, explicitly prepared room keeps its measured geometry and its
    // observation sequence across the turn. Its previous registry and execution
    // owner retire before the successor can register and send a new sample.
    const room = warmedNodes && previous.transferPreparedRoom();
    this.clearActivity();
    if (!identity || !isMotionId(activityId)) { this.replaceChildren(); return; }
    const nodes = this.nodes = warmedNodes ? { ...warmedNodes } : this.createControls();
    const { robot, layout, wave, start, stop } = nodes;
    const runtimeId = room?.runtimeId ?? newId('scene');
    try {
      const mode = layout.value, entities = [{ ...target, z: mode === 'moved' ? 0.32 : target.z }];
      if (mode === 'detour' || mode === 'blocked') entities.push({ ...post, z: mode === 'blocked' ? 0.85 : post.z });
      const host = room?.host ?? new CompanionSceneHost({ element: robot, runtimeId, initialPose: { x: -1.18, z: 1, yaw: 0 }, entities,
        decorations: false });
      this.activity = new CompanionSceneActivity({ robot, host, identity, activityId, runtimeId,
        onAvailability: () => { if (this.nodes === nodes) this.render(); },
        canTeach: () => this.nodes === nodes && this.isConnected && teachingCapability(this.getAttribute('scene-capability')),
        canPrepare: () => this.nodes === nodes && this.isConnected && !document.hidden
          && (this.getAttribute('blocked') !== 'true' || this.getAttribute('teaching-preparation') === 'true'),
        canExecute: () => this.nodes === nodes && this.isConnected && !document.hidden && this.getAttribute('blocked') !== 'true',
        onState: state => {
          if (this.nodes === nodes) { this.state = state; this.render(); }
        },
        onFact: fact => {
          if (this.nodes !== nodes || !this.isConnected) return;
          const signature = JSON.stringify(fact);
          if (this.lastFact === signature) return;
          this.lastFact = signature;
          this.dispatchEvent(new CustomEvent('companion-scene-fact', { bubbles: true, composed: true, detail: structuredClone(fact) }));
        } });
      this.activity.seq = room?.sequence ?? 0;
    } catch (cause) {
      room?.host.dispose();
      this.state = { phase: 'unavailable', reason: cause.reason || cause.message };
    }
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
