// Experimental in-process contract for the simulation lab. This is not C1 wire.
// Each call to step() advances one logical task tick, with at most one translation
// or turn. A host must stop the task when its activity or generation is retired.
const DEFAULTS = {
  maxTicks: 320, maxSteps: 24, maxReplans: 3,
  maxDistance: 0.28, angleTolerance: 0.08, movePerTick: 0.06, turnPerTick: 0.18,
};
let nextInstance = 0;

function id(value, name) {
  if (typeof value !== 'string' || !value || value.length > 96 || value.trim() !== value
    || /[\u0000-\u001f\u007f]/u.test(value)) throw new TypeError(name);
  return value;
}

function count(value, name) {
  if (!Number.isSafeInteger(value) || value < 0) throw new RangeError(name);
  return value;
}

function options(input) {
  const out = { ...DEFAULTS, ...input };
  for (const key of ['maxTicks', 'maxSteps', 'maxReplans']) count(out[key], key);
  for (const key of ['movePerTick', 'turnPerTick']) {
    if (!Number.isFinite(out[key]) || out[key] <= 0) throw new RangeError(key);
  }
  if (!Number.isFinite(out.maxDistance) || out.maxDistance < 0) throw new RangeError('maxDistance');
  if (!Number.isFinite(out.angleTolerance) || out.angleTolerance < 0 || out.angleTolerance > Math.PI) {
    throw new RangeError('angleTolerance');
  }
  return out;
}

export class RoomTask {
  #world;
  #limits;
  #goal;
  #instance;
  #route = [];
  #waypoint = 0;
  #state = {
    status: 'running', phase: 'observe', reason: null, revision: null,
    ticks: 0, steps: 0, replans: 0, pendingGesture: null, evidence: null,
  };

  constructor(world, { taskId, generation, targetId, gesture = null }, limits = {}) {
    if (gesture !== null && gesture !== 'wave') throw new RangeError('gesture');
    this.#goal = { taskId: id(taskId, 'taskId'), generation: count(generation, 'generation'),
      targetId: id(targetId, 'targetId'), gesture };
    this.#world = world;
    this.#limits = options(limits);
    this.#instance = ++nextInstance;
  }

  snapshot() {
    return structuredClone({ ...this.#goal, ...this.#state });
  }

  #live() {
    return this.#state.status === 'running' || this.#state.status === 'waiting_for_gesture';
  }

  #finish(status, reason = null) {
    this.#state.status = status;
    this.#state.phase = 'terminal';
    this.#state.reason = reason;
    this.#state.pendingGesture = null;
    this.#route = [];
  }

  stop() {
    if (this.#live()) this.#finish('stopped', 'explicit_stop');
    return this.snapshot();
  }

  #beginSkill(phase) {
    if (this.#state.steps >= this.#limits.maxSteps) {
      this.#finish('budget_exhausted', 'max_steps');
      return false;
    }
    this.#state.steps++;
    this.#state.phase = phase;
    return true;
  }

  #replan() {
    if (this.#state.replans >= this.#limits.maxReplans) {
      this.#finish('budget_exhausted', 'max_replans');
      return false;
    }
    this.#state.replans++;
    this.#state.revision = null;
    this.#state.pendingGesture = null;
    this.#state.phase = 'observe';
    this.#state.status = 'running';
    this.#route = [];
    this.#waypoint = 0;
    return true;
  }

  #target(scene) {
    return scene.entities.find(entity => entity.id === this.#goal.targetId && entity.kind === 'target');
  }

  #atGoal() {
    const { maxDistance, angleTolerance } = this.#limits;
    return this.#world.nearAndFacing(this.#goal.targetId, { maxDistance, angleTolerance });
  }

  #complete(scene, gesture = null) {
    const target = this.#target(scene);
    this.#state.evidence = {
      observation: { source: 'kinematic_world', revision: scene.revision, tick: scene.tick,
        robot: { x: scene.robot.x, z: scene.robot.z, yaw: scene.robot.yaw },
        target: { id: target.id, x: target.x, z: target.z } },
      gesture,
    };
    this.#finish('completed');
  }

  #arrived(scene) {
    if (this.#goal.gesture === null) {
      this.#complete(scene);
      return;
    }
    if (!this.#beginSkill('gesture')) return;
    this.#state.status = 'waiting_for_gesture';
    // This is a request to the lab adapter, never a renderer execution grant.
    // The step ID also distinguishes reconstructed tasks within this process.
    this.#state.pendingGesture = { ...this.#goal, revision: scene.revision,
      poseTick: scene.tick, stepId: this.#instance + '.' + this.#state.steps };
  }

  #plan() {
    const plan = this.#world.planApproach(this.#goal.targetId, { maxDistance: this.#limits.maxDistance });
    this.#state.revision = plan.revision;
    if (plan.status === 'target_missing' || plan.status === 'blocked') {
      this.#finish(plan.status);
      return;
    }
    if (plan.status !== 'ready') throw new Error('Unknown approach result');
    this.#route = plan.waypoints;
    this.#waypoint = 0;
    this.#beginSkill(this.#route.length ? 'approach' : 'face');
  }

  #move() {
    const result = this.#world.stepToward(this.#route[this.#waypoint], {
      maxDistance: this.#limits.movePerTick, expectedRevision: this.#state.revision,
    });
    if (result.status === 'stale_revision' || result.status === 'blocked') {
      this.#replan();
      return;
    }
    if (result.status !== 'moving' && result.status !== 'reached') throw new Error('Unknown movement result');
    if (this.#atGoal()) {
      this.#arrived(this.#world.snapshot());
      return;
    }
    if (result.status === 'reached') {
      this.#waypoint++;
      if (this.#waypoint === this.#route.length) this.#beginSkill('face');
    }
  }

  #face() {
    const result = this.#world.turnToward(this.#goal.targetId, { maxRadians: this.#limits.turnPerTick });
    if (result.status === 'target_missing') this.#finish('target_missing');
    else if (this.#atGoal()) this.#arrived(this.#world.snapshot());
    // An external move can invalidate the approach without changing the room revision.
    else if (result.status === 'facing') this.#replan();
    else if (result.status !== 'turning') throw new Error('Unknown turn result');
  }

  #advance() {
    const scene = this.#world.snapshot();
    if (!this.#target(scene)) {
      this.#state.revision = scene.revision;
      this.#finish('target_missing');
      return;
    }
    if (this.#state.revision !== null && scene.revision !== this.#state.revision && !this.#replan()) return;
    this.#state.revision = scene.revision;
    if (this.#state.status === 'waiting_for_gesture') {
      if (scene.tick !== this.#state.pendingGesture.poseTick || !this.#atGoal()) this.#replan();
    } else if (this.#atGoal()) {
      this.#arrived(scene);
    } else if (this.#state.phase === 'observe') {
      this.#plan();
    } else if (this.#state.phase === 'approach') {
      this.#move();
    } else {
      this.#face();
    }
  }

  step() {
    if (!this.#live()) return this.snapshot();
    if (this.#state.ticks < this.#limits.maxTicks) {
      this.#state.ticks++;
      this.#advance();
    }
    // A completed result on the last tick is admissible. No pending command
    // escapes the last tick if verification still requires another event.
    if (this.#live() && this.#state.ticks >= this.#limits.maxTicks) {
      this.#finish('budget_exhausted', 'max_ticks');
    }
    return this.snapshot();
  }

  acceptGestureEvidence(report) {
    // The lab only knows its test adapter. A future product bridge must bind
    // genuine renderer evidence to a Core-owned execution, not rename this source.
    const pending = this.#state.pendingGesture;
    if (!pending || !report || report.source !== 'scripted_adapter'
      || !['presented', 'interrupted'].includes(report.outcome)
      || Object.keys(pending).some(key => report[key] !== pending[key])) return false;
    const scene = this.#world.snapshot();
    if (!this.#target(scene)) {
      this.#state.revision = scene.revision;
      this.#finish('target_missing');
      return false;
    }
    if (scene.revision !== pending.revision || scene.tick !== pending.poseTick || !this.#atGoal()) {
      this.#replan();
      return false;
    }
    const receipt = { ...pending, source: report.source, outcome: report.outcome };
    if (receipt.outcome === 'presented') this.#complete(scene, receipt);
    else {
      this.#state.evidence = { gesture: receipt };
      this.#finish('interrupted', 'adapter_interrupted');
    }
    return true;
  }
}
