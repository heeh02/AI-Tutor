// The tab's bounded replay journal. Live activities share rows and fail closed on a conflicting storage update.

import { normalizeIdentity } from './companion-motion-controller.js';
import { hasExactFields, isMotionId } from './companion-motion-plan.js';
import { version, fail, integer, same, sameOwner, interruptions, normalizedIntent, normalizedTeachingIntent,
  teachingOpportunity, validSource } from './companion-scene-contract.js';

const storeKey = 'ai-tutor.scene-opportunities.v1';
export const maxRecords = 128;
const maxJournalLength = maxRecords * 4096; // Includes escaped identity strings and the original wire owner.
let journal, journalStore, journalBytes;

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

export function records() {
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

export function saveRecords(entries = journal) {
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
export function saveRow(row, changes = {}) {
  const all = records(), index = all.indexOf(row);
  if (index < 0 && all.length >= maxRecords) throw fail('scene_intent_history_limit');
  const next = [...all];
  next[index < 0 ? all.length : index] = { ...row, ...changes };
  saveRecords(next);
  Object.assign(row, changes);
  if (index < 0) all.push(row);
}
