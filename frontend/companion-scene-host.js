// Explicit, opt-in shared renderer host. The normal product's C1 capabilities
// remain unchanged until the spatial Core contract and asset graph are frozen.
import { MAX_PRESENTATION_GAP_MS } from './companion-motion-controller.js';
import { isMotionId } from './companion-motion-plan.js';
import { hasRigidRotation } from './companion-wave-rig.js';
import * as THREE from './vendor/three/three.module.min.js';
import { CompanionRoomGeometry } from './home-environment.js';
import { CompanionSceneWorld } from './companion-scene-world.js';
import { CompanionSceneController } from './companion-scene-controller.js';
import { inspectScenePointing, measureSceneArmReach, solveScenePointingCandidate } from './companion-scene-pointing.js';

const LIVE = new Set(['authorizing', 'running', 'reporting']);
const samePose = (a, b) => a && b && ['x', 'y', 'z', 'yaw'].every(k => a[k] === b[k]);
const error = reason => Object.assign(new Error(reason), { reason });

function freshPresentation(frame, now) {
  return frame?.source === 'webgl_gpu_completed' && Number.isFinite(now)
    && Number.isFinite(frame.submitted_at_ms) && Number.isFinite(frame.completed_at_ms)
    && frame.submitted_at_ms >= 0 && frame.submitted_at_ms <= frame.completed_at_ms
    && frame.completed_at_ms <= now && now - frame.submitted_at_ms <= MAX_PRESENTATION_GAP_MS;
}

function registeredBoxMatches(entry, entity, group) {
  if (!entry) return false;
  const { mesh, geometry, material } = entry;
  return mesh.parent === group && mesh.matrixAutoUpdate && mesh.matrixWorldAutoUpdate && hasRigidRotation(mesh)
    && mesh.position.x === entity.x && mesh.position.z === entity.z && mesh.position.y === entity.height / 2
    && mesh.rotation.x === 0 && mesh.rotation.y === 0 && mesh.rotation.z === 0
    && mesh.scale.x === 1 && mesh.scale.y === 1 && mesh.scale.z === 1
    && mesh.geometry === geometry && mesh.material === material && geometry.attributes.position === entry.position
    && geometry.index === entry.index && entry.position.version === 0 && entry.index.version === 0
    && geometry.parameters.width === 2 * entity.halfX && geometry.parameters.depth === 2 * entity.halfZ
    && geometry.parameters.height === entity.height && mesh.userData.entityId === entity.id
    && mesh.userData.entityRevision === entity.revision && mesh.userData.collidable === entity.collidable;
}

export class CompanionSceneHost {
  #element;
  #world;
  #room;
  #group;
  #meshes = new Map();
  #attachment;
  #rootOwner = null;
  #coreStep = null;
  #observation = null;
  #watch = null;
  #controller;
  #clock;
  #disposed = false;
  #cleanupError = null;
  #wait = null;
  #presentationEpoch = 0;
  #lastPresentation = null;
  #lastArticulation = null;
  #pointSelections = new Map(); // At most one selection per arm.
  #pointDraw = null;
  #lastPointDraw = null;
  #pointWait = null;
  #onState;

  constructor({ element, runtimeId, initialPose, entities = [], authority, limits,
    clock = () => performance.now(), onState, decorations = true } = {}) {
    if (!element?.attachSceneHost) throw new TypeError('A mounted real companion element is required');
    this.#element = element; this.#clock = clock; this.#onState = onState;
    const attachment = element.attachSceneHost({ owner_id: runtimeId, initial_pose: initialPose,
      create: ({ renderer, footprint, initialPose: actual }) => {
        this.#group = new THREE.Group();
        this.#group.name = 'companion_semantic_world';
        try {
          // Legacy floor toys were decorative and have no accepted collision
          // state. This explicit scene uses only its registered semantic props.
          this.#room = new CompanionRoomGeometry({ renderer, decorations, floorToys: false });
          this.#group.add(this.#room.root);
          this.#world = new CompanionSceneWorld({ runtimeId, robot: { x: actual.x, z: actual.z, yaw: actual.yaw },
            footprint, entities, walkableBounds: this.#room.getWalkableBounds() });
          this.#syncEntities();
          return { group: this.#group, dispose: () => this.#disposeContent() };
        } catch (cause) { this.#disposeContent(); throw cause; }
      },
      captureState: terminalRequest => {
        if (terminalRequest) this.#capturePointingDraw(terminalRequest);
        return this.#captureSceneState();
      },
      onAdvance: now => {
        if (this.#disposed) return;
        if (this.#coreStep) this.#advanceCore(now);
        else this.#controller?.advance(now);
      },
      onPresented: receipt => this.#presented(receipt),
      onRetired: reason => this.#retired(reason),
    });
    if (!attachment.ok) throw error(attachment.detail ?? attachment.reason);
    this.#attachment = attachment;
    const rootPort = {
      read: () => this.#rootOwner?.port.read() ?? null,
      isCurrent: () => this.#rootOwner?.port.isCurrent() === true,
      apply: pose => this.#rootOwner?.port.apply(pose) ?? false,
      release: reason => this.#releaseRoot(reason),
    };
    const authorityPort = typeof authority?.authorize === 'function' && typeof authority.isCurrent === 'function' ? {
      authorize: (goal, options) => {
        if (this.#disposed || this.#rootOwner) return { status: 'rejected', reason: 'scene_owner_busy' };
        const port = this.#attachment.acquireRoot({ owner_id: goal.step_id, expected_identity: goal.expected_identity });
        if (!port) return { status: 'rejected', reason: 'renderer_not_ready_or_owned' };
        if (options.signal.aborted || this.#disposed || this.#rootOwner || !port.isCurrent()) {
          port.release('superseded');
          return { status: 'rejected', reason: 'superseded' };
        }
        const owner = this.#rootOwner = { stepId: goal.step_id, port, grant: null };
        const remember = grant => { if (this.#rootOwner === owner) owner.grant = grant; return grant; };
        const response = authority.authorize(goal, options);
        return response && typeof response.then === 'function' ? Promise.resolve(response).then(remember) : remember(response);
      },
      isCurrent: (goal, grant) => this.#rootOwner?.stepId === goal.step_id && authority.isCurrent(goal, grant) === true,
      report: async (result, options) => {
        if (typeof authority.report !== 'function') throw error('result_unconfirmed');
        if (result.outcome !== 'completed') return authority.report(result, options);
        const owner = this.#rootOwner;
        if (!owner || owner.stepId !== result.goal.step_id || !samePose(owner.port.read(), result.evidence?.robot)
            || this.#world.validateDependencies(result.goal.dependencies) !== 'current') {
          throw error('root_unconfirmed');
        }
        const presentation = await this.#waitForPresentation(owner, result, options?.signal);
        if (this.#rootOwner !== owner || !owner.port.isCurrent()
            || this.#world.validateDependencies(result.goal.dependencies) !== 'current'
            || !samePose(owner.port.read(), result.evidence.robot) || !this.#captureSceneState()
            || !freshPresentation(presentation, this.#clock())
            || authority.isCurrent(result.goal, owner.grant) !== true
            || this.#rootOwner !== owner || options?.signal.aborted) throw error('owner_or_dependency_lost');
        return authority.report({ ...result, evidence: { ...result.evidence, presentation } }, options);
      },
      cancel: typeof authority.cancel === 'function' ? tuple => authority.cancel(tuple) : undefined,
    } : undefined;
    try { this.#controller = new CompanionSceneController({ world: this.#world, rootPort, authority: authorityPort, clock, limits,
      onState: state => {
        // No world token exists when authorization itself fails. That local
        // root lease still has to be retired before a successor can acquire it.
        if (!this.#coreStep && !LIVE.has(state.status) && this.#rootOwner?.stepId === state.goal?.step_id) {
          this.#releaseRoot(state.reason ?? state.status);
        }
        this.#onState?.(state);
      } }); }
    catch (cause) { this.#disposed = true; attachment.dispose(); throw cause; }
  }

  #syncEntities() {
    if (this.#disposed) return;
    const entities = this.#world.snapshot().entities;
    const live = new Set(entities.map(e => e.id));
    for (const id of this.#meshes.keys()) if (!live.has(id)) this.#removeMesh(id);
    for (const entity of entities) {
      if (this.#disposed || this.#world.snapshot().entities !== entities) return;
      const dimensions = [entity.halfX * 2, entity.height, entity.halfZ * 2];
      let entry = this.#meshes.get(entity.id);
      if (!entry) {
        const color = entity.kind === 'target' ? (entity.id === 'blue-block' ? 0x307ab6 : 0xc94e48) : entity.kind === 'obstacle' ? 0x557e9c : 0xc1a86f;
        const mesh = new THREE.Mesh(new THREE.BoxGeometry(...dimensions), new THREE.MeshLambertMaterial({ color }));
        mesh.name = 'scene_entity_' + entity.id;
        mesh.userData.entityId = entity.id;
        mesh.castShadow = mesh.receiveShadow = true;
        entry = { mesh, dimensions, geometry: mesh.geometry, material: mesh.material,
          position: mesh.geometry.attributes.position, index: mesh.geometry.index };
        this.#meshes.set(entity.id, entry);
        this.#group.add(mesh);
      } else if (dimensions.some((value, i) => entry.dimensions[i] !== value)) {
        const old = entry.geometry;
        entry.geometry = entry.mesh.geometry = new THREE.BoxGeometry(...dimensions);
        entry.position = entry.geometry.attributes.position;
        entry.index = entry.geometry.index;
        entry.dimensions = dimensions;
        this.#releaseResource(() => old.dispose());
      }
      if (this.#disposed || this.#world.snapshot().entities !== entities) return;
      entry.mesh.position.set(entity.x, entity.height / 2, entity.z);
      entry.mesh.userData.entityRevision = entity.revision;
      entry.mesh.userData.collidable = entity.collidable;
    }
    this.#attachment?.requestFrame();
  }

  #releaseResource(release) {
    try { release(); }
    catch (cause) { this.#cleanupError ??= String(cause?.message ?? cause).slice(0, 160); }
  }

  #removeMesh(id) {
    const { mesh, geometry, material } = this.#meshes.get(id);
    this.#meshes.delete(id);
    this.#releaseResource(() => mesh.removeFromParent());
    this.#releaseResource(() => geometry.dispose());
    this.#releaseResource(() => material.dispose());
  }

  #releaseRoot(reason) {
    const owner = this.#rootOwner;
    this.#rootOwner = null;
    this.#rejectWait('owner_released');
    return owner?.port.release(reason) ?? false;
  }

  #registeredGroup() {
    const g = this.#group;
    return g && g.parent === this.#element._scene && g.matrixAutoUpdate && g.matrixWorldAutoUpdate && hasRigidRotation(g)
      && g.position.lengthSq() === 0 && g.rotation.x === 0 && g.rotation.y === 0 && g.rotation.z === 0
      && g.scale.x === 1 && g.scale.y === 1 && g.scale.z === 1;
  }

  #captureSceneState() {
    const scene = this.#element._scene, root = this.#element._characters?.robot?.root;
    if (!this.#world || !this.#registeredGroup() || !this.#group.visible || !scene?.visible
        || root?.parent !== scene || !root.visible || !root.matrixAutoUpdate || !root.matrixWorldAutoUpdate
        || !hasRigidRotation(root) || root.rotation.x !== 0 || root.rotation.z !== 0
        || root.scale.x !== 1 || root.scale.y !== 1 || root.scale.z !== 1) return null;
    const world = this.#world.snapshot();
    if (world.entities.length !== this.#meshes.size) return null;
    for (const entity of world.entities) {
      const entry = this.#meshes.get(entity.id);
      if (!registeredBoxMatches(entry, entity, this.#group)) return null;
      const { mesh, geometry, material } = entry;
      if (!mesh.visible || !this.#element._camera.layers.test(mesh.layers) || !material.visible || !material.colorWrite
          || (material.transparent && material.opacity <= 0) || material.opacity < material.alphaTest
          || geometry.drawRange.start !== 0 || !(geometry.drawRange.count >= entry.index.count)) return null;
    }
    return JSON.stringify({ presentation_epoch: this.#presentationEpoch, runtime_id: world.runtime_id, observation_seq: world.observation_seq,
      layout_revision: world.layout_revision, tick: world.tick });
  }

  #retired(reason) {
    this.#presentationEpoch++;
    this.#lastPresentation = null;
    this.#lastArticulation = null;
    this.#pointDraw = null;
    this.#lastPointDraw = null;
    this.#pointSelections.clear();
    this.#observation = null;
    this.#watch = null;
    this.#endPointWait(reason);
    const owner = this.#rootOwner;
    this.#endCore(error(reason));
    this.#controller?.pause(reason);
    if (this.#rootOwner === owner) this.#releaseRoot(reason);
    if (reason === 'scene_detached') this.#disposed = true;
  }

  #waitForPresentation(owner, result, signal) {
    if (this.#wait || signal?.aborted) return Promise.reject(error('presentation_unavailable'));
    const remaining = Math.min(MAX_PRESENTATION_GAP_MS, result.goal.deadline_ms - this.#clock());
    if (!(remaining > 0)) return Promise.reject(error('deadline_expired'));
    return new Promise((resolve, reject) => {
      const wait = { owner, robot: result.evidence.robot, tick: result.evidence.tick, resolve, reject, signal,
        timer: null, abort: () => this.#rejectWait('cancelled') };
      this.#wait = wait;
      signal?.addEventListener('abort', wait.abort, { once: true });
      wait.timer = setTimeout(() => { if (this.#wait === wait) this.#rejectWait('presentation_timeout'); }, Math.ceil(remaining));
      this.#attachment.requestFrame();
    });
  }

  #clearWait(wait) {
    if (this.#wait !== wait) return false;
    this.#wait = null; clearTimeout(wait.timer); wait.signal?.removeEventListener('abort', wait.abort); return true;
  }

  #rejectWait(reason) {
    const wait = this.#wait;
    if (wait && this.#clearWait(wait)) wait.reject(error(reason));
  }

  #presented(receipt) {
    if (this.#disposed || !this.#world) return;
    const world = this.#world.snapshot();
    this.#lastArticulation = receipt.articulation ?? null;
    this.#lastPointDraw = this.#pointDraw && this.#pointDraw.requestId === receipt.terminal_request_id
      && this.#pointDraw.submittedAt === receipt.submitted_at_ms ? this.#pointDraw : null;
    this.#lastPresentation = { source: receipt.source, submitted_at_ms: receipt.submitted_at_ms,
      completed_at_ms: receipt.completed_at_ms, robot: { ...receipt.robot }, runtime_id: world.runtime_id,
      tick: world.tick, layout_revision: world.layout_revision,
      // A mesh read-back and a GPU completion are separate observations.
      matches_current_world: samePose(receipt.robot, world.robot),
      meshes_match_world: typeof receipt.scene_state === 'string' && receipt.scene_state === this.#captureSceneState() };
    if (this.#pointWait && receipt.submitted_at_ms >= this.#pointWait.after) this.#resolvePointingFrame(receipt);
    const wait = this.#wait;
    if (!wait || this.#rootOwner !== wait.owner || !wait.owner.port.matchesPresentation(receipt)) return;
    if (!freshPresentation(receipt, this.#clock()) || !samePose(receipt.robot, wait.robot)
        || !samePose(world.robot, wait.robot) || world.tick !== wait.tick
        || !this.#lastPresentation.meshes_match_world) return;
    if (this.#clearWait(wait)) wait.resolve(structuredClone(this.#lastPresentation));
  }

  /** Read the real scene graph, the measured mesh footprint and a completed GPU
   * presentation. Each actual read can be published as a new observation.
   * The world's tick changes only when its real root moved. */
  coreSnapshot(observationSeq, sampleAfter = 0) {
    const world = this.#world.snapshot(), robot = this.#attachment.readRoot(), draw = this.#lastPresentation;
    if (this.#disposed || !Number.isSafeInteger(observationSeq) || observationSeq < 1
        || !this.#captureSceneState() || !samePose(robot, world.robot)
        || !freshPresentation(draw, this.#clock()) || draw.submitted_at_ms < sampleAfter || !draw.meshes_match_world
        || draw.tick !== world.tick || draw.layout_revision !== world.layout_revision
        || !samePose(draw.robot, robot) || !this.#element.getMotionBinding()) {
      throw error('scene_presentation_required');
    }
    const snapshot = { schema_version: 'companion_scene_snapshot_room_v1', scene_instance_id: world.runtime_id,
      layout_revision: world.layout_revision, observation_seq: observationSeq, tick: world.tick,
      robot: { x: robot.x, z: robot.z, yaw_rad: robot.yaw, radius: world.footprint.radius },
      entities: world.entities.map(e => {
        if (!['target', 'obstacle', 'decoration'].includes(e.kind) || e.collidable !== (e.kind !== 'decoration')) {
          throw error('scene_entity_kind');
        }
        return { entity_id: e.id, revision: e.revision, kind: e.kind, x: e.x, z: e.z, half_x: e.halfX, half_z: e.halfZ };
      }) };
    this.#observation = { seq: observationSeq, world };
    return snapshot;
  }

  #grantDependencies(targetId, step) {
    const observed = this.#observation;
    if (!observed || step?.observation_seq !== observed.seq
        || step.tick !== observed.world.tick || step.layout_revision !== observed.world.layout_revision) return null;
    const world = observed.world, target = world.entities.find(e => e.id === targetId && e.kind === 'target');
    return { dependencies: { runtime_id: world.runtime_id, target_id: targetId, target_revision: target?.revision ?? null,
      collision_revision: world.collision_revision }, solidRevision: world.solid_revision };
  }

  // The observation used to issue the grant may precede an edit or a late HTTP reply.
  watchCoreDependencies(targetId, onChange, step) {
    if (this.#watch || this.#disposed) throw error('scene_owner_unavailable');
    const original = this.#grantDependencies(targetId, step);
    if (!original) throw error('scene_grant_mismatch');
    const watch = this.#watch = { ...original, onChange };
    this.#notifyEdit();
    return () => { if (this.#watch === watch) this.#watch = null; };
  }

  #notifyEdit() {
    const r = this.#coreStep, watch = this.#watch;
    if (r) {
      const reason = this.#world.validateCoreDependencies(r.dependencies, r.solidRevision);
      if (reason !== 'current') this.#endCore(error(reason));
    }
    if (watch) {
      const reason = this.#world.validateCoreDependencies(watch.dependencies, watch.solidRevision);
      if (reason !== 'current') { this.#watch = null; watch.onChange(reason); }
    }
  }

  /** A Core grant designates one exact translation OR turn. Never route or turn
   * independently while executing it. Both the scene and the C1 renderer share
   * one private mount capability for the complete activity. */
  executeCoreStep(step, { identity, ownerToken, deadline, signal } = {}) {
    const world = this.#world.snapshot(), skill = step?.skill, actual = this.#attachment.readRoot();
    const original = isMotionId(skill?.target_entity_id) && this.#grantDependencies(skill.target_entity_id, step);
    const now = this.#clock(), duration = skill?.duration_ms;
    if (this.#disposed || this.#rootOwner || this.#coreStep || signal?.aborted || !ownerToken
        || !isMotionId(step?.step_id) || !original || !skill || skill.kind !== step.kind
        || !['approach_entity', 'face_entity'].includes(step.kind)
        || !/^[a-f0-9]{64}$/.test(step.dependency_digest) || skill.dependency_digest !== step.dependency_digest
        || !Number.isSafeInteger(duration) || duration < 1 || duration > 1000
        || !Number.isFinite(deadline) || deadline - now <= duration
        || !samePose(actual, world.robot) || !this.#captureSceneState() || world.tick !== step.tick
        || this.#world.validateCoreDependencies(original.dependencies, original.solidRevision) !== 'current'
        || skill.start?.x !== actual.x || skill.start?.z !== actual.z || skill.start?.yaw_rad !== actual.yaw
        || skill.start?.radius !== world.footprint.radius) return Promise.reject(error('scene_grant_mismatch'));
    const moving = step.kind === 'approach_entity';
    const to = moving ? { x: skill.to?.x, y: 0, z: skill.to?.z, yaw: actual.yaw }
      : { ...actual, yaw: skill.to_yaw_rad };
    const turn = Math.atan2(Math.sin(to.yaw - actual.yaw), Math.cos(to.yaw - actual.yaw));
    const length = Math.hypot(to.x - actual.x, to.z - actual.z);
    if (![to.x, to.z, to.yaw].every(Number.isFinite) || Math.abs(to.yaw) > Math.PI
        || (moving ? !(length > 0 && length <= 0.36 + 1e-14 && length <= 0.60 * duration / 1000 + 1e-14)
          : !(Math.abs(turn) > 0 && Math.abs(turn) <= Math.PI / 2 + 1e-14 && Math.abs(turn) <= 3 * duration / 1000 + 1e-14))
        || !this.#world.canTravel(actual, to)) return Promise.reject(error('scene_step_bounds'));
    const port = this.#attachment.acquireRoot({ owner_id: step.step_id, expected_identity: identity, owner_token: ownerToken });
    if (!port?.isCurrent()) return Promise.reject(error('scene_owner_unavailable'));
    const advancer = this.#world.acquireAdvancer({ backend: 'kinematic', instanceId: step.step_id });
    if (!advancer) { port.release('scene_busy'); return Promise.reject(error('scene_busy')); }
    const owner = this.#rootOwner = { stepId: step.step_id, port };
    return new Promise((resolve, reject) => {
      const r = this.#coreStep = { owner, advancer, ...original, from: actual, to, turn, moving, duration,
        started: now, last: now, deadline, signal, resolve, reject, presenting: false,
        abort: () => this.#endCore(error('cancelled')) };
      signal?.addEventListener('abort', r.abort, { once: true });
      r.timer = setTimeout(() => { if (this.#coreStep === r) this.#endCore(error('deadline_expired')); }, deadline - now);
      this.#attachment.requestFrame();
    });
  }

  #advanceCore(now) {
    const r = this.#coreStep;
    if (r.presenting) return;
    const port = r.owner.port, world = this.#world.snapshot(), before = port.read();
    if (!port.isCurrent() || r.signal?.aborted || now >= r.deadline || now < r.last
        || now - r.last > MAX_PRESENTATION_GAP_MS || !samePose(before, world.robot) || !this.#captureSceneState()
        || this.#world.validateCoreDependencies(r.dependencies, r.solidRevision) !== 'current') {
      this.#endCore(error(now - r.last > MAX_PRESENTATION_GAP_MS ? 'frame_gap' : 'scene_owner_or_dependency_lost'));
      return;
    }
    r.last = now;
    const fraction = Math.min(1, (now - r.started) / r.duration);
    const pose = fraction === 1 ? { ...r.to } : r.moving
      ? { ...r.from, x: r.from.x + (r.to.x - r.from.x) * fraction, z: r.from.z + (r.to.z - r.from.z) * fraction }
      : { ...r.from, yaw: Math.atan2(Math.sin(r.from.yaw + r.turn * fraction), Math.cos(r.from.yaw + r.turn * fraction)) };
    if (pose.yaw === -Math.PI) pose.yaw = Math.PI;
    r.previousRoot = before;
    if (!this.#world.canTravel(before, pose) || !port.apply(pose) || !samePose(port.read(), pose)) {
      if (this.#coreStep === r) this.#endCore(error('scene_root_unconfirmed'));
      return;
    }
    if (this.#coreStep !== r) return;
    const update = this.#world.advanceRobot(r.advancer, port.read(), { dependencies: r.dependencies });
    if (!['advanced', 'unchanged'].includes(update.status) || !samePose(this.#world.snapshot().robot, port.read())) {
      if (this.#coreStep === r) this.#endCore(error('scene_root_unconfirmed'));
      return;
    }
    r.previousRoot = null;
    if (this.#coreStep !== r || fraction !== 1) return;
    r.presenting = true;
    const result = { goal: { deadline_ms: r.deadline }, evidence: { robot: port.read(), tick: update.tick } };
    this.#waitForPresentation(r.owner, result, r.signal).then(proof => {
      if (this.#coreStep !== r) return;
      const current = this.#clock();
      if (current >= r.deadline || current - r.last > MAX_PRESENTATION_GAP_MS || !port.isCurrent()
          || !freshPresentation(proof, current) || !this.#captureSceneState()
          || !samePose(port.read(), pose) || this.#world.validateCoreDependencies(r.dependencies, r.solidRevision) !== 'current') {
        this.#endCore(error('scene_presentation_stale'));
      } else this.#endCore(null, proof);
    }, cause => { if (this.#coreStep === r) this.#endCore(cause); });
  }

  #endCore(cause, proof) {
    const r = this.#coreStep;
    if (!r) return;
    this.#coreStep = null;
    clearTimeout(r.timer);
    r.signal?.removeEventListener('abort', r.abort);
    const port = r.owner.port;
    if (r.previousRoot && port.isCurrent() && this.#world.ownsAdvancer(r.advancer)
        && samePose(this.#world.snapshot().robot, r.previousRoot) && !samePose(port.read(), r.previousRoot)) port.apply(r.previousRoot);
    this.#world.releaseAdvancer(r.advancer);
    this.#releaseRoot(cause?.reason ?? 'step_presented');
    if (cause) r.reject(cause); else r.resolve(proof);
  }

  start(goal) {
    if (this.#disposed) return { status: 'rejected', reason: 'disposed' };
    return this.#controller.start(goal);
  }

  stop(reason = 'explicit_stop') {
    this.#endPointWait(reason);
    this.#endCore(error(reason));
    return this.#controller.cancel(reason);
  }
  pause(reason = 'paused') {
    this.#endPointWait(reason);
    this.#endCore(error(reason));
    return this.#controller.pause(reason);
  }
  query(taskId, stepId) { return this.#controller.query(taskId, stepId); }

  #entitiesEdited() {
    this.#endPointWait('scene_dependencies_changed');
    this.#notifyEdit();
    this.#syncEntities();
    this.#controller.revalidateDependencies();
  }

  moveEntity(id, point) {
    if (this.#disposed) throw error('disposed');
    const changed = this.#world.moveEntity(id, point);
    if (changed) this.#entitiesEdited();
    return changed;
  }

  upsertEntity(entity) {
    if (this.#disposed) throw error('disposed');
    const changed = this.#world.upsertEntity(entity);
    if (changed) this.#entitiesEdited();
    return changed;
  }

  removeEntity(id) {
    if (this.#disposed) throw error('disposed');
    const changed = this.#world.removeEntity(id);
    if (changed) this.#entitiesEdited();
    return changed;
  }

  snapshot() {
    return { version: 'b_scene_host_local_v1', disposed: this.#disposed, world: this.#world.snapshot(),
      controller: this.#controller.snapshot(), actual_root: this.#attachment.readRoot(),
      last_presentation: this.#lastPresentation && structuredClone(this.#lastPresentation),
      ...(this.#cleanupError === null ? {} : { cleanup_error: this.#cleanupError }),
      resources: { entity_meshes: this.#meshes.size, presentation_timers: Number(Boolean(this.#wait)) + Number(Boolean(this.#pointWait)),
        root_owner: Boolean(this.#rootOwner) } };
  }

  #pointingContext(targetId, side, fingerIndex, targetRevision, samplingDraw = false) {
    if (this.#disposed || (this.#element._drawing && !samplingDraw) || !['left', 'right'].includes(side)
        || !Number.isInteger(fingerIndex) || fingerIndex < 0 || fingerIndex > 3) {
      return { status: 'unsupported', reason: 'scene_or_query_unavailable', executed: false };
    }
    const entity = this.#world.snapshot().entities.find(item => item.id === targetId);
    const entry = this.#meshes.get(targetId), target = entry?.mesh;
    if (!entity || entity.kind !== 'target' || !target) return { status: 'target_missing', executed: false };
    if (targetRevision !== undefined && targetRevision !== entity.revision) return { status: 'target_changed', executed: false };
    if (!this.#registeredGroup() || !registeredBoxMatches(entry, entity, this.#group)) {
      return { status: 'unsupported', reason: 'entity_mesh_mismatch', executed: false };
    }
    const character = this.#element._characters?.robot;
    const index = side === 'left' ? 0 : 1, sign = side === 'left' ? -1 : 1;
    const finger = character?._fingers.find(node => node.userData.side === sign && node.userData.index === fingerIndex);
    const tip = finger?.children.findLast(node => node.isMesh && node.geometry?.type === 'SphereGeometry');
    return { context: { scene: this.#element._scene, camera: this.#element._camera, robotRoot: character?.root,
      shoulder: character?._arms[index], elbow: character?._elbows[index], wrist: character?._wrists[index],
      finger, tip, target, targetId, targetRevision, side }, revision: entity.revision };
  }

  #capturePointingDraw(requestId) {
    const selection = [...this.#pointSelections.values()].find(item => item.requestId === requestId);
    if (!selection) { this.#pointDraw = null; return; }
    const { targetId, targetRevision, side, fingerIndex } = selection;
    const { context } = this.#pointingContext(targetId, side, fingerIndex, targetRevision, true);
    const pointing = context && inspectScenePointing(context);
    const signature = pointing?.status === 'ray_target' ? JSON.stringify(pointing) : null;
    if (this.#element._drawing) this.#pointDraw = { requestId, signature, side, fingerIndex, submittedAt: null };
    else if (signature && this.#pointDraw?.requestId === requestId && this.#pointDraw.signature === signature) {
      this.#pointDraw.submittedAt = this.#element._lastRenderEnd;
    } else this.#pointDraw = null;
  }

  #pointingPresentation({ pointing, entity_revision }, afterSubmittedAt, side, fingerIndex) {
    const frame = this.#lastPresentation, drawn = this.#lastArticulation;
    const current = this.#attachment.readArticulation?.(), world = this.#world.snapshot(), time = this.#clock();
    const probe = this.#lastPointDraw;
    if (!probe || probe.side !== side || probe.fingerIndex !== fingerIndex || JSON.stringify(pointing) !== probe.signature
        || !current || !drawn || current.version !== 'b_scene_articulation_v1' || drawn.version !== current.version
        || drawn.mount_generation !== current.mount_generation || drawn.stamp !== current.stamp
        || !frame?.meshes_match_world || !frame.matches_current_world || frame.layout_revision !== world.layout_revision
        || frame.tick !== world.tick || !samePose(frame.robot, this.#attachment.readRoot())
        || !freshPresentation(frame, time) || !Number.isFinite(afterSubmittedAt) || afterSubmittedAt < 0
        || frame.submitted_at_ms < afterSubmittedAt
        || !this.#captureSceneState() || pointing.status !== 'ray_target' || pointing.target_revision !== entity_revision) {
      return { status: 'unconfirmed', executed: false };
    }
    return { status: 'presented_geometry', executed: false, source: frame.source, mount_generation: drawn.mount_generation,
      renderer: { ...drawn.binding }, request_id: probe.requestId, submitted_at_ms: frame.submitted_at_ms, completed_at_ms: frame.completed_at_ms,
      target_id: pointing.target_id, target_revision: entity_revision, layout_revision: world.layout_revision, tick: world.tick };
  }

  inspectTarget(targetId, { side = 'right', fingerIndex = 1, targetRevision, afterSubmittedAt = 0 } = {}) {
    const result = this.#pointingContext(targetId, side, fingerIndex, targetRevision);
    if (!result.context) return result;
    const observation = { status: 'observed', source: 'actual_three_scene_geometry', executed: false,
      runtime_id: this.#world.snapshot().runtime_id, entity_revision: result.revision,
      pointing: inspectScenePointing(result.context), reach: measureSceneArmReach(result.context) };
    return { ...observation, presentation: this.#pointingPresentation(observation, afterSubmittedAt, side, fingerIndex) };
  }

  planPointingCandidate(targetId, { targetRevision, requestId, side = 'right', fingerIndex = 1, maxDistance = 8 } = {}) {
    const result = this.#pointingContext(targetId, side, fingerIndex, targetRevision);
    if (!result.context) return { version: 'b_scene_point_candidate_v1', ...result };
    for (const selected of this.#pointSelections.values()) {
      if (selected.requestId === requestId && (selected.side !== side || selected.fingerIndex !== fingerIndex
          || selected.targetId !== targetId || selected.targetRevision !== targetRevision)) {
        return { version: 'b_scene_point_candidate_v1', status: 'unsupported', reason: 'pointing_request_conflict', executed: false };
      }
    }
    const candidate = solveScenePointingCandidate({ ...result.context, requestId, maxDistance,
      rigVersion: this.#element.getMotionBinding()?.rig_version });
    if (candidate.status === 'candidate_ready') this.#pointSelections.set(side, { side, fingerIndex, targetId, targetRevision, requestId });
    return candidate;
  }

  #unknownPoint(targetId, targetRevision, reason, observation = null) {
    return { ...(observation ?? { status: 'unconfirmed', target_id: targetId, target_revision: targetRevision }),
      executed: false, presentation: { status: 'unconfirmed', executed: false, reason } };
  }

  #endPointWait(reason, observation = null) {
    const w = this.#pointWait;
    if (!w) return;
    this.#pointWait = null;
    clearTimeout(w.timer);
    w.signal?.removeEventListener('abort', w.abort);
    w.resolve(reason ? this.#unknownPoint(w.targetId, w.targetRevision, reason, observation) : observation);
  }

  #resolvePointingFrame(receipt) {
    const w = this.#pointWait;
    if (receipt.submitted_at_ms !== w.after || receipt.terminal_request_id !== w.requestId
        || receipt.articulation?.stamp !== w.stamp || this.#clock() - w.after > MAX_PRESENTATION_GAP_MS) {
      this.#endPointWait('terminal_frame_mismatch');
      return;
    }
    const observation = this.inspectTarget(w.targetId, { targetRevision: w.targetRevision, side: w.side,
      fingerIndex: w.fingerIndex, afterSubmittedAt: w.after });
    const matches = observation.presentation?.status === 'presented_geometry'
      && JSON.stringify(observation.pointing) === w.signature;
    this.#endPointWait(matches ? null : 'pointing_unconfirmed', observation);
  }

  waitForPointingPresentation(targetId, { targetRevision, side = 'right', fingerIndex = 1, afterSubmittedAt, signal } = {}) {
    const after = this.#element._lastRenderEnd, selection = this.#pointSelections.get(side);
    const arm = this.#attachment?.readArticulation?.(), time = this.#clock();
    if (this.#disposed || this.#pointWait || signal?.aborted || !arm?.stamp || !selection
        || arm.binding?.rig_version !== 'xiaoyu_upper_body_v2' || selection.targetId !== targetId
        || selection.targetRevision !== targetRevision || selection.fingerIndex !== fingerIndex
        || !Number.isFinite(after) || after !== afterSubmittedAt || time < after
        || time - after >= MAX_PRESENTATION_GAP_MS) {
      return Promise.resolve(this.#unknownPoint(targetId, targetRevision, 'pointing_terminal_unavailable'));
    }
    const observation = this.inspectTarget(targetId, { targetRevision, side, fingerIndex, afterSubmittedAt: after });
    if (observation.pointing?.status !== 'ray_target') {
      return Promise.resolve(this.#unknownPoint(targetId, targetRevision, observation.pointing?.status ?? observation.status, observation));
    }
    if (observation.presentation?.submitted_at_ms === after && observation.presentation.request_id === selection.requestId) {
      return Promise.resolve(observation);
    }
    return new Promise(resolve => {
      const w = this.#pointWait = { targetId, targetRevision, side, fingerIndex, after, stamp: arm.stamp, requestId: selection.requestId,
        signature: JSON.stringify(observation.pointing), resolve, signal, timer: null,
        abort: () => { if (this.#pointWait === w) this.#endPointWait('cancelled'); } };
      signal?.addEventListener('abort', w.abort, { once: true });
      w.timer = setTimeout(() => {
        if (this.#pointWait === w) this.#endPointWait('pointing_frame_timeout');
      }, Math.ceil(after + MAX_PRESENTATION_GAP_MS - time));
      this.#attachment.requestFrame();
    });
  }

  // The caller can now use the existing C1 bridge with a NEW gesture grant.
  // This is a read-only readiness fact, never a gesture execution permission.
  gestureHandoff() {
    const state = this.#controller.snapshot(), world = this.#world.snapshot();
    return !this.#disposed && state.status === 'completed' && !this.#rootOwner
      && this.#world.validateDependencies(state.goal.dependencies) === 'current'
      && this.#world.nearAndFacing(state.goal.target_id, { maxDistance: state.goal.max_distance ?? 0.12,
        angleTolerance: state.goal.angle_tolerance ?? 0.08 })
      && samePose(this.#attachment.readRoot(), world.robot)
      ? { runtime_id: world.runtime_id, observation_seq: world.observation_seq,
        dependencies: state.goal.dependencies, actual_root: this.#attachment.readRoot(), execution_permission: false } : null;
  }

  #disposeContent() {
    this.#endPointWait('disposed'); this.#pointSelections.clear();
    this.#rejectWait('disposed');
    for (const id of this.#meshes.keys()) this.#removeMesh(id);
    this.#releaseResource(() => this.#room?.dispose());
    if (this.#room?._disposeError) this.#cleanupError ??= String(this.#room._disposeError.message ?? this.#room._disposeError).slice(0, 160);
    this.#releaseResource(() => this.#group?.removeFromParent());
    this.#releaseResource(() => this.#group?.clear());
  }

  dispose() {
    if (this.#disposed) return;
    this.#disposed = true; this.#watch = null; this.#observation = null;
    this.#endPointWait('disposed'); this.#pointSelections.clear(); this.#pointDraw = null; this.#lastPointDraw = null; this.#lastArticulation = null;
    this.#endCore(error('disposed'));
    this.#controller.dispose(); this.#releaseRoot('disposed'); this.#attachment.dispose();
  }
}
