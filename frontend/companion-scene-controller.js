// One locally authorized spatial step. The C1 motion/pose wire remains independent.
import { MAX_PRESENTATION_GAP_MS, normalizeIdentity } from './companion-motion-controller.js';
import { hasExactFields, isMotionId } from './companion-motion-plan.js';

export const SCENE_STEP_VERSION = 'b_scene_step_local_v1';
const HZ = 60;
const REQUIRED = ['task_id', 'step_id', 'activity_scope', 'expected_identity', 'generation', 'kind', 'target_id', 'deadline_ms', 'dependencies'];
const DEPS = ['runtime_id', 'target_id', 'target_revision', 'collision_revision'];
const GRANT = ['status', 'version', 'goal', 'execution_id', 'deadline_ms'];
const ACK = ['status', 'task_id', 'step_id', 'execution_id'];
const DEFAULT_LIMITS = { speed: 0.5, turnRate: 2, maxCatchUp: 8, maxIterations: 1080, maxDurationMs: 18000, maxNodes: 2048 };
const CEILINGS = { speed: 1, turnRate: Math.PI, maxCatchUp: 15, maxIterations: 1800, maxDurationMs: 30000, maxNodes: 2048 };
const HISTORY_LIMIT = 128;
const revision = n => Number.isSafeInteger(n) && n >= 1;
const time = n => Number.isFinite(n) && n >= 0 && n <= Number.MAX_SAFE_INTEGER;
function angle(value) {
  if (value > -Math.PI && value <= Math.PI) return value || 0;
  const remainder = value % (2 * Math.PI);
  if (remainder <= -Math.PI) return remainder + 2 * Math.PI;
  return remainder > Math.PI ? remainder - 2 * Math.PI : remainder || 0;
}
let nextController = 0;

function readLimits(input) {
  const result = { ...DEFAULT_LIMITS, ...input };
  for (const [key, value] of Object.entries(result)) {
    if (!Object.hasOwn(CEILINGS, key) || !Number.isFinite(value) || value <= 0 || value > CEILINGS[key]
        || (key.startsWith('max') && !Number.isSafeInteger(value))) throw new RangeError('Invalid scene step limit: ' + key);
  }
  return result;
}

function normalizeGoal(raw) {
  if (!raw || !['approach_entity', 'face_entity'].includes(raw.kind)) return null;
  const optional = ['max_distance', 'angle_tolerance'].filter(k => Object.hasOwn(raw, k));
  if (!hasExactFields(raw, [...REQUIRED, ...optional]) || !time(raw.deadline_ms)
      || ![raw.task_id, raw.step_id, raw.activity_scope, raw.target_id].every(isMotionId)) return null;
  const identity = normalizeIdentity(raw.expected_identity), d = raw.dependencies;
  if (!identity || raw.generation !== identity.generation || !hasExactFields(d, DEPS) || !isMotionId(d.runtime_id)
      || raw.target_id !== d.target_id || !revision(d.target_revision) || !revision(d.collision_revision)) return null;
  if (optional.includes('max_distance') && !(Number.isFinite(raw.max_distance) && raw.max_distance >= 0)) return null;
  if (optional.includes('angle_tolerance') && !(Number.isFinite(raw.angle_tolerance) && raw.angle_tolerance >= 0 && raw.angle_tolerance <= Math.PI)) return null;
  const dependencies = Object.freeze(Object.fromEntries(DEPS.map(key => [key, d[key]])));
  return Object.freeze({ task_id: raw.task_id, step_id: raw.step_id, activity_scope: raw.activity_scope, expected_identity: identity,
    generation: raw.generation, kind: raw.kind, target_id: raw.target_id, deadline_ms: raw.deadline_ms, dependencies,
    ...Object.fromEntries(optional.map(key => [key, raw[key]])) });
}

function poseOf(value) {
  if (!value || value.y !== 0 || ![value.x, value.z, value.yaw].every(Number.isFinite)
      || value.x < -1.25 || value.x > 1.25 || value.z < -0.25 || value.z > 1.5) return null;
  return { x: value.x, y: 0, z: value.z, yaw: angle(value.yaw) };
}

function samePose(a, b) {
  return a && b && a.x === b.x && a.y === b.y && a.z === b.z && a.yaw === b.yaw;
}

function sameDependencies(a, b) {
  return a && b && hasExactFields(b, DEPS) && DEPS.every(k => a[k] === b[k]);
}

function grantFor(value, record) {
  if (!hasExactFields(value, GRANT) || value.status !== 'granted' || value.version !== SCENE_STEP_VERSION
      || !isMotionId(value.execution_id) || !time(value.deadline_ms) || value.deadline_ms > record.goal.deadline_ms
      || JSON.stringify(normalizeGoal(value.goal)) !== record.fingerprint) return null;
  return Object.freeze({ version: SCENE_STEP_VERSION, status: 'granted', goal: record.goal,
    execution_id: value.execution_id, deadline_ms: value.deadline_ms });
}

function accepts(ack, record) {
  return hasExactFields(ack, ACK) && ack.status === 'accepted' && ack.task_id === record.goal.task_id
    && ack.step_id === record.goal.step_id && ack.execution_id === record.grant.execution_id;
}

function publicState(record) {
  return { version: SCENE_STEP_VERSION, status: record.status, reason: record.reason, goal: record.goal,
    execution_id: record.grant?.execution_id ?? null, local_outcome: record.localOutcome, confirmation: record.confirmation,
    cancel_confirmation: record.cancelConfirmation, iterations: record.iterations, evidence: record.evidence && structuredClone(record.evidence),
    ...(record.stoppedAt ? { stopped_at: structuredClone(record.stoppedAt) } : {}) };
}

function refusal(reason) {
  return { version: SCENE_STEP_VERSION, status: 'rejected', reason };
}

// Synchronous ports can resolve before start/advance returns. Native promises
// preserve the same per-record guards, including after a synchronous callback.
function settle(invoke, resolved, failed) {
  try {
    const value = invoke();
    if (value && typeof value.then === 'function') Promise.resolve(value).then(resolved, failed).catch(failed);
    else resolved(value);
  } catch { failed(); }
}

export class CompanionSceneController {
  #world;
  #root;
  #authority;
  #clock;
  #limits;
  #onState;
  #instance = 'scene-controller-' + ++nextController;
  #records = new Map();
  #latest = null;
  #active = null;
  #disposed = false;
  #advancing = false;

  constructor({ world, rootPort, authority, clock = () => performance.now(), limits, onState } = {}) {
    this.#world = world;
    this.#root = rootPort;
    this.#authority = authority;
    this.#clock = clock;
    this.#limits = readLimits(limits);
    this.#onState = onState;
  }

  snapshot() {
    return this.#latest ? publicState(this.#latest) : { version: SCENE_STEP_VERSION, status: this.#disposed ? 'disposed' : 'idle', reason: null };
  }

  query(taskId, stepId) {
    let found;
    for (const r of this.#records.values()) if (r.goal.task_id === taskId && (stepId === undefined || r.goal.step_id === stepId)) found = r;
    return found ? publicState(found) : null;
  }

  #publish(r) {
    if (this.#latest !== r) return;
    try { this.#onState?.(publicState(r)); }
    catch { if (this.#active === r && !r.closing) this.#stop(r, 'interrupted', 'state_listener_failed'); }
  }

  start(rawGoal) {
    const goal = normalizeGoal(rawGoal);
    if (!goal) return refusal('invalid_goal');
    const fingerprint = JSON.stringify(goal), key = goal.step_id;
    const known = this.#records.get(key);
    if (known) return known.fingerprint === fingerprint ? publicState(known) : refusal('step_id_conflict');
    if (this.#disposed) return refusal('disposed');
    const now = this.#clock();
    if (!time(now) || goal.deadline_ms <= now) return refusal('deadline_expired');
    if (this.#records.size >= HISTORY_LIMIT) return refusal('history_full');
    if (typeof this.#authority?.authorize !== 'function' || typeof this.#authority.isCurrent !== 'function') return refusal('authority_unavailable');
    if (!['read', 'apply', 'isCurrent', 'release'].every(k => typeof this.#root?.[k] === 'function')
        || !['snapshot', 'planApproach', 'acquireAdvancer', 'releaseAdvancer', 'advanceRobot', 'validateDependencies', 'canTravel', 'nearAndFacing']
          .every(k => typeof this.#world?.[k] === 'function')) return refusal('scene_unavailable');
    const dependency = this.#world.validateDependencies(goal.dependencies);
    if (dependency !== 'current') return refusal(dependency || 'invalid_dependencies');
    const prior = this.#active;
    if (prior) {
      if (prior.closing) return refusal('releasing_owner');
      this.#stop(prior, 'cancelled', 'superseded');
      if (this.#disposed || this.#active || this.#latest !== prior) return refusal('superseded');
    }
    const r = { goal, fingerprint, status: 'authorizing', reason: null, grant: null, token: null, localOutcome: null,
      confirmation: 'none', cancelConfirmation: 'none', abort: new AbortController(), closing: false,
      iterations: 0, evidence: null, waypoints: [], index: 0, fraction: 0, lastAt: now,
      deadline: Math.min(goal.deadline_ms, now + this.#limits.maxDurationMs) };
    this.#records.set(key, r);
    this.#active = this.#latest = r;
    this.#publish(r);
    if (this.#active === r) settle(() => this.#authority.authorize(goal, { signal: r.abort.signal }),
      grant => this.#authorized(r, grant), () => this.#unknown(r, 'authorization_unknown'));
    return publicState(r);
  }

  #authorized(r, value) {
    const grant = grantFor(value, r);
    if (this.#active !== r || r.status !== 'authorizing') {
      // A cancelled request can still have been granted remotely. Revoke only
      // that exact late execution; never acquire a local root or a world token.
      if (grant && !r.grant && r.abort.signal.aborted) { r.grant = grant; this.#cancelRemote(r, r.reason); }
      return;
    }
    if (!grant) {
      if (value == null) { this.#unknown(r, 'authorization_unknown'); return; }
      const denied = value.status === 'rejected' || value.status === 'denied';
      const reason = denied ? (isMotionId(value.reason) ? value.reason : 'authorization_denied') : 'invalid_grant';
      this.#close(r, 'rejected', reason);
      return;
    }
    r.grant = grant;
    r.deadline = Math.min(r.deadline, grant.deadline_ms);
    const now = this.#clock();
    if (!this.#canContinue(r, now)) return;
    const token = this.#world.acquireAdvancer({ backend: 'kinematic', instanceId: this.#instance });
    if (this.#active !== r) { if (token) this.#world.releaseAdvancer(token); return; }
    if (!token) { this.#stop(r, 'interrupted', 'advancer_busy'); return; }
    r.token = token;
    r.lastAt = now;
    r.status = 'running';
    const scene = this.#world.snapshot(), actual = poseOf(this.#root.read());
    if (this.#active !== r) return;
    if (!samePose(actual, poseOf(scene.robot))) { this.#finish(r, 'interrupted', 'root_mismatch'); return; }
    const target = scene.entities.find(e => e.id === r.goal.target_id);
    if (!target?.interactions?.includes(r.goal.kind)) { this.#finish(r, 'blocked', target ? 'unsupported_interaction' : 'target_missing'); return; }
    if (r.goal.kind === 'approach_entity') {
      const plan = this.#world.planApproach(r.goal.target_id, { maxDistance: r.goal.max_distance ?? 0.12, maxNodes: this.#limits.maxNodes });
      if (this.#active !== r) return;
      if (plan.status !== 'ready' || !sameDependencies(r.goal.dependencies, plan.dependencies)) {
        this.#finish(r, 'blocked', plan.status === 'ready' ? 'plan_dependencies_changed' : plan.status);
        return;
      }
      if (!Array.isArray(plan.waypoints) || plan.waypoints.length > this.#limits.maxNodes
          || plan.waypoints.some(p => !p || !Number.isFinite(p.x) || !Number.isFinite(p.z))) {
        this.#finish(r, 'blocked', 'invalid_route'); return;
      }
      r.waypoints = plan.waypoints.map(p => ({ x: p.x, z: p.z }));
    }
    this.#publish(r);
  }

  #clockFailure(r, now) {
    if (!time(now) || now < r.lastAt) return 'clock_reversed';
    if (now >= r.deadline) return 'deadline_expired';
    return r.token && now - r.lastAt > MAX_PRESENTATION_GAP_MS ? 'frame_gap' : null;
  }

  #gate(r, now) {
    const timing = this.#clockFailure(r, now);
    if (timing) return timing;
    if (this.#root.isCurrent() !== true) return 'owner_lost';
    if (r.grant && this.#authority.isCurrent(r.goal, r.grant) !== true) return 'authorization_retired';
    const dep = this.#world.validateDependencies(r.goal.dependencies);
    if (dep !== 'current') return dep || 'invalid_dependencies';
    if (r.token) {
      if (typeof this.#world.ownsAdvancer === 'function') {
        if (this.#world.ownsAdvancer(r.token) !== true) return 'stale_advancer';
      } else {
        const { x, z, yaw } = this.#world.snapshot().robot;
        const check = this.#world.advanceRobot(r.token, { x, z, yaw }, { dependencies: r.goal.dependencies });
        if (check.status !== 'unchanged') return check.status || 'stale_advancer';
      }
    }
    // Synchronous authority and scene ports can consume part of the same frame.
    return this.#clockFailure(r, Math.max(now, this.#clock()));
  }

  #canContinue(r, now) {
    if (this.#active !== r) return false;
    const reason = this.#gate(r, now);
    if (this.#active !== r) return false;
    if (reason) this.#stop(r, reason === 'frame_gap' ? 'paused' : 'interrupted', reason);
    return !reason;
  }

  // An entity edit is not a presented frame. It may revoke a step while its
  // authorization, root write or final fence is pending, but it cannot move it.
  revalidateDependencies() {
    const r = this.#active;
    if (r && !r.closing) {
      const dependency = this.#world.validateDependencies(r.goal.dependencies);
      if (dependency !== 'current' && this.#active === r) this.#stop(r, 'interrupted', dependency);
    }
    return this.snapshot();
  }

  advance(now = this.#clock()) {
    const r = this.#active;
    if (!r || r.closing || this.#advancing) return this.snapshot();
    this.#advancing = true;
    try {
      if (this.#canContinue(r, now) && (r.status === 'running' || r.status === 'reporting')) {
        const elapsed = now - r.lastAt;
        if (r.status === 'running') {
          const steps = r.fraction + elapsed * HZ / 1000;
          const whole = Math.floor(steps + 1e-9);
          r.fraction = Math.max(0, steps - whole);
          for (let i = 0; i < Math.min(whole, this.#limits.maxCatchUp) && this.#active === r && r.status === 'running'; i++) {
            this.#step(r, now);
          }
        }
        // Keep the previous frame's time until this frame's reads and writes
        // are done. Resetting it at entry would give a slow port a second window.
        if (this.#active === r) r.lastAt = now;
      }
    } catch { this.#unknown(r, 'scene_port_error'); }
    finally { this.#advancing = false; }
    return this.snapshot();
  }

  #step(r, now) {
    const scene = this.#world.snapshot(), pose = poseOf(this.#root.read());
    if (!this.#canContinue(r, Math.max(now, this.#clock()))) return;
    if (!samePose(pose, poseOf(scene.robot))) { this.#finish(r, 'interrupted', 'root_mismatch'); return; }
    const target = scene.entities.find(e => e.id === r.goal.target_id);
    if (!target) { this.#finish(r, 'blocked', 'target_missing'); return; }
    const targetX = target.x - pose.x, targetZ = target.z - pose.z;
    const needsFacing = r.goal.kind === 'face_entity' || r.goal.angle_tolerance !== undefined;
    const coincident = targetX === 0 && targetZ === 0;
    if (!Number.isFinite(targetX) || !Number.isFinite(targetZ) || (coincident && needsFacing)) {
      this.#finish(r, 'blocked', 'undefined_heading'); return;
    }
    const heading = coincident ? null : Math.atan2(targetX, targetZ), error = coincident ? null : angle(heading - pose.yaw);
    const near = r.goal.kind === 'approach_entity' || r.goal.max_distance !== undefined
      ? this.#world.nearAndFacing(target.id, { maxDistance: r.goal.max_distance ?? 0.12, angleTolerance: Math.PI }) : true;
    const facing = !needsFacing || Math.abs(error) <= (r.goal.angle_tolerance ?? 0.08);
    if (this.#active !== r) return;
    if (near && facing) {
      // Even when already at the goal, require the still-exclusive advancer
      // and the target revisions on this very observation.
      const proof = this.#world.advanceRobot(r.token, { x: pose.x, z: pose.z, yaw: pose.yaw }, { dependencies: r.goal.dependencies });
      if (this.#active !== r) return;
      if (proof.status !== 'unchanged') { this.#finish(r, 'interrupted', proof.status); return; }
      const actual = poseOf(this.#root.read());
      if (!this.#canContinue(r, Math.max(now, this.#clock()))) return;
      if (!samePose(actual, pose)) { this.#finish(r, 'interrupted', 'root_mismatch'); return; }
      r.evidence = { source: 'actual_root_readback', runtime_id: scene.runtime_id, tick: proof.tick,
        observation_seq: proof.observation_seq, robot: actual, target: { id: target.id, x: target.x, z: target.z, revision: target.revision },
        dependencies: r.goal.dependencies, heading_error_rad: error === null ? null : Math.abs(error) };
      this.#finish(r, 'completed', null);
      return;
    }
    if (r.goal.kind === 'face_entity' && !near) { this.#finish(r, 'blocked', 'outside_requested_distance'); return; }
    if (r.iterations >= this.#limits.maxIterations) { this.#finish(r, 'blocked', 'iteration_budget'); return; }
    r.iterations++;
    let next;
    if (near) next = this.#turn(pose, heading);
    else {
      while (r.index < r.waypoints.length && pose.x === r.waypoints[r.index].x && pose.z === r.waypoints[r.index].z) r.index++;
      const point = r.waypoints[r.index];
      if (!point) { this.#finish(r, 'blocked', 'route_exhausted'); return; }
      const dx = point.x - pose.x, dz = point.z - pose.z, distance = Math.hypot(dx, dz);
      const direction = Math.atan2(dx, dz);
      if (Math.abs(angle(direction - pose.yaw)) > 1e-9) next = this.#turn(pose, direction);
      else {
        const stride = this.#limits.speed / HZ;
        next = distance <= stride ? { ...pose, x: point.x, z: point.z } : { ...pose, x: pose.x + stride * dx / distance, z: pose.z + stride * dz / distance };
      }
    }
    r.pendingWrite = pose;
    try { this.#apply(r, pose, next, now); }
    finally { r.pendingWrite = null; }
  }

  #turn(pose, heading) {
    const delta = angle(heading - pose.yaw), limit = this.#limits.turnRate / HZ;
    return { ...pose, yaw: angle(Math.abs(delta) <= limit ? heading : pose.yaw + Math.sign(delta) * limit) };
  }

  #apply(r, before, next, now) {
    if (!poseOf(next) || !this.#world.canTravel(before, next)) { this.#finish(r, 'blocked', 'blocked'); return; }
    if (!this.#canContinue(r, Math.max(now, this.#clock()))) return;
    // Give the world only the value read from the object. A failed or partial
    // write is restored while this same root lease and step are still current.
    let actual, status = 'root_write_failed';
    try {
      const wrote = this.#root.apply(next);
      if (this.#active !== r) return;
      if (wrote && typeof wrote.then === 'function') {
        Promise.resolve(wrote).catch(() => {});
        this.#unknown(r, 'asynchronous_root_write');
        return;
      }
      actual = poseOf(this.#root.read());
      if (wrote === false || !samePose(actual, poseOf(next))) status = 'root_mismatch';
      else {
        if (!this.#canContinue(r, Math.max(now, this.#clock()))) return;
        const committed = this.#world.advanceRobot(r.token, { x: actual.x, z: actual.z, yaw: actual.yaw }, { dependencies: r.goal.dependencies });
        if (this.#active !== r) return;
        if (committed.status === 'advanced' && samePose(poseOf(this.#world.snapshot().robot), actual)) return;
        status = committed.status === 'advanced' ? 'world_mismatch' : committed.status;
      }
    } catch { status = 'root_write_failed'; }
    if (this.#active !== r) return;
    const worldPose = poseOf(this.#world.snapshot().robot);
    if (this.#root.isCurrent() === true && samePose(worldPose, before)) {
      if (!samePose(poseOf(this.#root.read()), before)) this.#root.apply(before);
      if (samePose(poseOf(this.#root.read()), before)) { this.#finish(r, 'interrupted', status); return; }
    }
    this.#unknown(r, 'root_world_unconfirmed');
  }

  #finish(r, outcome, reason) {
    if (this.#active !== r || r.closing) return;
    r.localOutcome = outcome;
    r.reason = reason;
    r.status = 'reporting';
    r.confirmation = 'pending';
    this.#publish(r);
    if (this.#active !== r || r.status !== 'reporting') return;
    if (outcome === 'completed') {
      const invalid = this.#evidenceFailure(r);
      if (this.#active !== r || r.status !== 'reporting') return;
      if (invalid) { this.#unknown(r, invalid); return; }
    }
    if (typeof this.#authority.report !== 'function') { this.#unknown(r, 'result_unconfirmed'); return; }
    const result = { goal: r.goal, execution_id: r.grant.execution_id, outcome, evidence: r.evidence && structuredClone(r.evidence) };
    settle(() => this.#authority.report(result, { signal: r.abort.signal }), ack => {
      if (this.#active !== r || r.status !== 'reporting') return;
      if (!accepts(ack, r)) { this.#unknown(r, 'result_unconfirmed'); return; }
      if (outcome === 'completed') {
        const invalid = this.#evidenceFailure(r);
        if (this.#active !== r || r.status !== 'reporting') return;
        if (invalid) { this.#unknown(r, invalid); return; }
      }
      r.confirmation = 'accepted';
      this.#close(r, outcome, reason);
    }, () => this.#unknown(r, 'result_unconfirmed'));
  }

  #evidenceFailure(r) {
    const actual = poseOf(this.#root.read()), world = this.#world.snapshot();
    if (this.#active !== r) return 'owner_lost';
    const reason = this.#gate(r, this.#clock());
    if (reason) return reason;
    if (!samePose(r.evidence.robot, actual) || !samePose(r.evidence.robot, poseOf(world.robot))) return 'root_mismatch';
    if (world.tick !== r.evidence.tick) return 'observation_changed';
    return null;
  }

  #close(r, status, reason) {
    if (this.#active !== r || r.closing) return;
    r.closing = true;
    r.status = status;
    r.reason = reason;
    if (r.token) {
      const token = r.token;
      r.token = null;
      try { this.#root.release(reason ?? status); }
      catch { r.status = 'unknown'; r.reason = 'release_unconfirmed'; }
      try { if (!this.#world.releaseAdvancer(token)) { r.status = 'unknown'; r.reason = 'release_unconfirmed'; } }
      catch { r.status = 'unknown'; r.reason = 'release_unconfirmed'; }
    }
    r.waypoints = [];
    this.#active = null;
    r.closing = false;
    this.#publish(r);
  }

  #unknown(r, reason) {
    if (this.#active !== r) return;
    r.confirmation = 'unknown';
    this.#close(r, 'unknown', reason);
  }

  #cancelRemote(r, reason) {
    if (!r.grant || r.cancelConfirmation !== 'none') return;
    if (typeof this.#authority.cancel !== 'function') { r.cancelConfirmation = 'unknown'; return; }
    r.cancelConfirmation = 'pending';
    const tuple = { task_id: r.goal.task_id, step_id: r.goal.step_id, execution_id: r.grant.execution_id, reason };
    settle(() => this.#authority.cancel(tuple), ack => {
      r.cancelConfirmation = accepts(ack, r) ? 'accepted' : 'unknown';
      this.#publish(r);
    }, () => { r.cancelConfirmation = 'unknown'; this.#publish(r); });
  }

  #stop(r, status, reason) {
    if (this.#active !== r || r.closing) return;
    const reporting = r.status === 'reporting';
    const authorizationPending = r.status === 'authorizing' && !r.grant;
    r.localOutcome ??= status;
    if (reporting || authorizationPending) r.confirmation = 'unknown';
    r.closing = true;
    let reconciled = true;
    if (r.pendingWrite && r.token) {
      // apply() can synchronously dispatch a stop after changing its object
      // but before the world accepts that sample. Reconcile this one write
      // while the old token is still exclusively held. Do not touch a successor.
      try {
        const world = poseOf(this.#world.snapshot().robot);
        if (!samePose(poseOf(this.#root.read()), world)) {
          if (samePose(world, r.pendingWrite) && this.#root.isCurrent() === true) this.#root.apply(r.pendingWrite);
          reconciled = samePose(poseOf(this.#root.read()), world);
        }
      } catch { reconciled = false; }
    }
    if (reconciled && r.token) {
      try {
        const scene = this.#world.snapshot(), actual = poseOf(this.#root.read());
        if (this.#root.isCurrent() === true && samePose(actual, poseOf(scene.robot))) {
          r.stoppedAt = { source: 'actual_root_readback', runtime_id: scene.runtime_id,
            tick: scene.tick, observation_seq: scene.observation_seq, layout_revision: scene.layout_revision,
            robot: actual, dependency_status: this.#world.validateDependencies(r.goal.dependencies) };
        }
      } catch { /* A released/failed port cannot supply a stop observation. */ }
    }
    r.abort.abort(reason);
    r.closing = false;
    if (!reconciled) r.confirmation = 'unknown';
    const unknown = reporting || !reconciled || (authorizationPending && reason === 'deadline_expired');
    this.#close(r, unknown ? 'unknown' : status, reconciled ? reason : 'root_world_unconfirmed');
    this.#cancelRemote(r, reason);
  }

  cancel(reason = 'explicit_stop') {
    if (this.#active) this.#stop(this.#active, 'cancelled', isMotionId(reason) ? reason : 'explicit_stop');
    return this.snapshot();
  }

  pause(reason = 'paused') {
    if (this.#active) this.#stop(this.#active, 'paused', isMotionId(reason) ? reason : 'paused');
    return this.snapshot();
  }

  dispose() {
    this.#disposed = true;
    if (this.#active) this.#stop(this.#active, 'cancelled', 'disposed');
    return this.snapshot();
  }
}
