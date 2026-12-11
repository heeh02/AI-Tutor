// Shared product intent and service receipt checks. Only verified service effects can become completed task facts.

import { normalizeIdentity } from './companion-motion-controller.js';
import { hasExactFields, isMotionId } from './companion-motion-plan.js';

export const version = 'companion_scene_task_v1';
export const same = (a, b) => a && b && Object.keys(b).length === Object.keys(a).length
  && Object.keys(b).every(key => Object.hasOwn(a, key) && a[key] === b[key]);
export const fail = reason => Object.assign(new Error(reason), { reason });
export const newId = prefix => prefix + '-' + Array.from(crypto.getRandomValues(new Uint32Array(4)), n => n.toString(16).padStart(8, '0')).join('');
const intentVersion = 'b_scene_activity_intent_v1';
const factVersion = 'b_scene_activity_fact_v1';
export const roomVersion = 'companion_scene_snapshot_room_v1';
const activityVersion = 'companion_activity_scene_intent_v1';
const proposalVersion = 'companion_scene_proposal_v1';
const projectionVersion = 'companion_teaching_scene_projection_v1';
export const teachingBridgeVersion = 'companion_teaching_scene_bridge_v1';
export const maxLease = 5000;
export const terminal = ['completed', 'blocked', 'cancelled', 'unknown'];
const archiveFields = new Set(['protocol_version','identity','scope','renderer','backend','virtual_only','actuator_execution',
  'task_id','status','reason','steps_issued','replans','completed_prefix','verified_effects','verified_interruption',
  'invalidated_steps','last_c1_receipt','unconfirmed_step','stage_counts','step','task_remaining_ms','read_only','can_execute','automatic_replay']);
export const integer = (value, minimum = 0) => Number.isSafeInteger(value) && value >= minimum;
export const interruptions = ['voice','input','privacy','explicit_stop','hidden','unmounted'];

export function normalizedIntent(value) {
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

export function teachingCapability(raw) {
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

export function normalizedTeachingIntent(value) {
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

export function teachingOpportunity(activityIntent, identity, activityId) {
  return { version: activityVersion, identity, activity_id: activityId, decision: 'accepted',
    opportunity_key: activityIntent.opportunity_id, goal: { kind: 'approach_entity',
      target_entity_id: activityIntent.expected_target.entity_id, target_revision: activityIntent.expected_target.revision,
      wave: activityIntent.proposal.skill === 'approach_face_wave' } };
}

export function normalizedGuard(value, identity, activityId) {
  if (!hasExactFields(value, ['schema_version', 'identity', 'activity_id', 'scene_instance_id', 'layout_revision', 'issued_at_ms', 'expires_at_ms'])
      || value.schema_version !== projectionVersion || !same(normalizeIdentity(value.identity), identity) || value.activity_id !== activityId
      || !isMotionId(value.scene_instance_id) || !integer(value.layout_revision, 1) || !integer(value.issued_at_ms)
      || !integer(value.expires_at_ms, 1) || value.expires_at_ms <= value.issued_at_ms || value.expires_at_ms - value.issued_at_ms > 60000) {
    throw fail('scene_intent_scope');
  }
  return { ...value, identity };
}

export function validSource(event, opportunity) {
  return hasExactFields(event, ['request_id','event_id','event_version']) && event.request_id === opportunity
    && isMotionId(event.event_id) && integer(event.event_version, 1);
}

export function sameOwner(a, b) {
  return a?.protocol_version === version && b?.protocol_version === version && same(a.expected_identity, b.expected_identity)
    && same(a.renderer, b.renderer) && same(a.scope, b.scope) && same(a.backend, b.backend);
}

export function checkEnvelope(view, owner, taskId) {
  if (!same(view?.identity, owner.expected_identity) || !same(view.renderer, owner.renderer)
      || !same(view.scope, owner.scope) || !same(view.backend, owner.backend)
      || view.protocol_version !== version || view.virtual_only !== true || view.actuator_execution !== false
      || (taskId && view.task_id !== taskId)) throw fail('scene_response_mismatch');
  return view;
}

export function checkTask(view, r, operation) {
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
  return view;
}

export function taskFact(row, view, reason, taskId) {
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
