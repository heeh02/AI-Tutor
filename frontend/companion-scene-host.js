// Explicit, opt-in shared renderer host. The normal product's C1 capabilities
// remain unchanged until the spatial Core contract and asset graph are frozen.
import * as THREE from './vendor/three/three.module.min.js';
import { CompanionRoomGeometry } from './home-environment.js';
import { CompanionSceneWorld } from './companion-scene-world.js';
import { CompanionSceneController } from './companion-scene-controller.js';
import { inspectScenePointing, measureSceneArmReach } from './companion-scene-pointing.js';

const LIVE = new Set(['authorizing', 'running', 'reporting']);
const samePose = (a, b) => a && b && ['x', 'y', 'z', 'yaw'].every(k => a[k] === b[k]);
const error = reason => Object.assign(new Error(reason), { reason });

export class CompanionSceneHost {
  #element;
  #world;
  #room;
  #group;
  #meshes = new Map();
  #attachment;
  #rootOwner = null;
  #controller;
  #clock;
  #disposed = false;
  #wait = null;
  #lastPresentation = null;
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
      captureState: () => this.#captureSceneState(),
      onAdvance: now => { if (!this.#disposed) this.#controller?.advance(now); },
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
            || !samePose(owner.port.read(), result.evidence.robot)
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
        if (!LIVE.has(state.status) && this.#rootOwner?.stepId === state.goal?.step_id) this.#releaseRoot(state.reason ?? state.status);
        this.#onState?.(state);
      } }); }
    catch (cause) { this.#disposed = true; attachment.dispose(); throw cause; }
  }

  #syncEntities() {
    const entities = this.#world.snapshot().entities;
    const live = new Set(entities.map(e => e.id));
    for (const [id, entry] of this.#meshes) {
      if (live.has(id)) continue;
      entry.mesh.removeFromParent(); entry.mesh.geometry.dispose(); entry.mesh.material.dispose(); this.#meshes.delete(id);
    }
    for (const entity of entities) {
      const dimensions = [entity.halfX * 2, entity.height, entity.halfZ * 2];
      let entry = this.#meshes.get(entity.id);
      if (!entry) {
        const color = entity.kind === 'target' ? 0xc94e48 : entity.kind === 'obstacle' ? 0x557e9c : 0xc1a86f;
        const mesh = new THREE.Mesh(new THREE.BoxGeometry(...dimensions), new THREE.MeshLambertMaterial({ color }));
        mesh.name = 'scene_entity_' + entity.id;
        mesh.userData.entityId = entity.id;
        mesh.castShadow = mesh.receiveShadow = true;
        this.#group.add(mesh); entry = { mesh, dimensions }; this.#meshes.set(entity.id, entry);
      } else if (dimensions.some((value, i) => entry.dimensions[i] !== value)) {
        entry.mesh.geometry.dispose(); entry.mesh.geometry = new THREE.BoxGeometry(...dimensions); entry.dimensions = dimensions;
      }
      entry.mesh.position.set(entity.x, entity.height / 2, entity.z);
      entry.mesh.userData.entityRevision = entity.revision;
      entry.mesh.userData.collidable = entity.collidable;
    }
    this.#attachment?.requestFrame();
  }

  #releaseRoot(reason) {
    const owner = this.#rootOwner;
    this.#rootOwner = null;
    this.#rejectWait('owner_released');
    return owner?.port.release(reason) ?? false;
  }

  #captureSceneState() {
    if (!this.#world || !this.#group || this.#group.parent !== this.#element._scene
        || this.#group.position.lengthSq() !== 0 || this.#group.rotation.x !== 0
        || this.#group.rotation.y !== 0 || this.#group.rotation.z !== 0
        || this.#group.scale.x !== 1 || this.#group.scale.y !== 1 || this.#group.scale.z !== 1) return null;
    const world = this.#world.snapshot();
    if (world.entities.length !== this.#meshes.size) return null;
    for (const entity of world.entities) {
      const mesh = this.#meshes.get(entity.id)?.mesh;
      if (!mesh || mesh.parent !== this.#group || !mesh.visible || mesh.position.x !== entity.x
          || mesh.position.z !== entity.z || mesh.position.y !== entity.height / 2
          || mesh.rotation.x !== 0 || mesh.rotation.y !== 0 || mesh.rotation.z !== 0
          || mesh.scale.x !== 1 || mesh.scale.y !== 1 || mesh.scale.z !== 1
          || mesh.geometry.parameters.width !== 2 * entity.halfX || mesh.geometry.parameters.depth !== 2 * entity.halfZ
          || mesh.geometry.parameters.height !== entity.height || mesh.userData.entityRevision !== entity.revision) return null;
    }
    return JSON.stringify({ runtime_id: world.runtime_id, observation_seq: world.observation_seq,
      layout_revision: world.layout_revision, tick: world.tick });
  }

  #retired(reason) {
    const owner = this.#rootOwner;
    this.#controller?.pause(reason);
    if (this.#rootOwner === owner) this.#releaseRoot(reason);
    if (reason === 'scene_detached') this.#disposed = true;
  }

  #waitForPresentation(owner, result, signal) {
    if (this.#wait || signal?.aborted) return Promise.reject(error('presentation_unavailable'));
    const remaining = Math.min(1500, result.goal.deadline_ms - this.#clock());
    if (!(remaining > 0)) return Promise.reject(error('deadline_expired'));
    return new Promise((resolve, reject) => {
      const wait = { owner, robot: result.evidence.robot, tick: result.evidence.tick, resolve, reject, signal,
        timer: null, abort: () => this.#rejectWait('cancelled') };
      this.#wait = wait;
      signal?.addEventListener('abort', wait.abort, { once: true });
      wait.timer = setTimeout(() => { if (this.#wait === wait) this.#rejectWait('presentation_timeout'); }, remaining);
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
    this.#lastPresentation = { source: receipt.source, submitted_at_ms: receipt.submitted_at_ms,
      completed_at_ms: receipt.completed_at_ms, robot: { ...receipt.robot }, runtime_id: world.runtime_id,
      // A mesh read-back and a GPU completion are separate observations.
      matches_current_world: samePose(receipt.robot, world.robot),
      meshes_match_world: typeof receipt.scene_state === 'string' && receipt.scene_state === this.#captureSceneState() };
    const wait = this.#wait;
    if (!wait || this.#rootOwner !== wait.owner || !wait.owner.port.matchesPresentation(receipt)) return;
    if (!samePose(receipt.robot, wait.robot) || !samePose(world.robot, wait.robot) || world.tick !== wait.tick
        || !this.#lastPresentation.meshes_match_world) return;
    if (this.#clearWait(wait)) wait.resolve(structuredClone(this.#lastPresentation));
  }

  start(goal) {
    if (this.#disposed) return { status: 'rejected', reason: 'disposed' };
    return this.#controller.start(goal);
  }

  stop(reason = 'explicit_stop') { return this.#controller.cancel(reason); }
  pause(reason = 'paused') { return this.#controller.pause(reason); }
  query(taskId, stepId) { return this.#controller.query(taskId, stepId); }

  moveEntity(id, point) {
    if (this.#disposed) throw error('disposed');
    const changed = this.#world.moveEntity(id, point);
    if (changed) { this.#syncEntities(); this.#controller.advance(this.#clock()); }
    return changed;
  }

  upsertEntity(entity) {
    if (this.#disposed) throw error('disposed');
    const changed = this.#world.upsertEntity(entity);
    if (changed) { this.#syncEntities(); this.#controller.advance(this.#clock()); }
    return changed;
  }

  removeEntity(id) {
    if (this.#disposed) throw error('disposed');
    const changed = this.#world.removeEntity(id);
    if (changed) { this.#syncEntities(); this.#controller.advance(this.#clock()); }
    return changed;
  }

  snapshot() {
    return { version: 'b_scene_host_local_v1', disposed: this.#disposed, world: this.#world.snapshot(),
      controller: this.#controller.snapshot(), actual_root: this.#attachment.readRoot(),
      last_presentation: this.#lastPresentation && structuredClone(this.#lastPresentation),
      resources: { entity_meshes: this.#meshes.size, presentation_timers: Number(Boolean(this.#wait)),
        root_owner: Boolean(this.#rootOwner) } };
  }

  inspectTarget(targetId, { side = 'right', fingerIndex = 1 } = {}) {
    if (this.#disposed || this.#element._drawing || !['left', 'right'].includes(side)
        || !Number.isInteger(fingerIndex) || fingerIndex < 0 || fingerIndex > 3) {
      return { status: 'unsupported', reason: 'scene_or_query_unavailable', executed: false };
    }
    const entity = this.#world.snapshot().entities.find(item => item.id === targetId);
    const target = this.#meshes.get(targetId)?.mesh;
    if (!entity || !target) return { status: 'target_missing', executed: false };
    if (target.position.x !== entity.x || target.position.z !== entity.z || target.position.y !== entity.height / 2
        || target.userData.entityRevision !== entity.revision || target.parent !== this.#group) {
      return { status: 'unsupported', reason: 'entity_mesh_mismatch', executed: false };
    }
    const character = this.#element._characters?.robot;
    const index = side === 'left' ? 0 : 1, sign = side === 'left' ? -1 : 1;
    const finger = character?._fingers.find(node => node.userData.side === sign && node.userData.index === fingerIndex);
    const tip = finger?.children.findLast(node => node.isMesh && node.geometry?.type === 'SphereGeometry');
    const context = { scene: this.#element._scene, camera: this.#element._camera, robotRoot: character?.root,
      shoulder: character?._arms[index], elbow: character?._elbows[index], wrist: character?._wrists[index],
      finger, tip, target, targetId };
    return { status: 'observed', source: 'actual_three_scene_geometry', executed: false,
      runtime_id: this.#world.snapshot().runtime_id, entity_revision: entity.revision,
      pointing: inspectScenePointing(context), reach: measureSceneArmReach(context) };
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
    this.#rejectWait('disposed');
    for (const { mesh } of this.#meshes.values()) { mesh.removeFromParent(); mesh.geometry.dispose(); mesh.material.dispose(); }
    this.#meshes.clear(); this.#room?.dispose(); this.#group?.removeFromParent(); this.#group?.clear();
  }

  dispose() {
    if (this.#disposed) return;
    this.#disposed = true;
    this.#controller.dispose(); this.#releaseRoot('disposed'); this.#attachment.dispose();
  }
}
