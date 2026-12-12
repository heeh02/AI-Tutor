// Local planar scene state. Coordinates are scene units; yaw turns +Z toward +X.
import { hasExactFields, isMotionId } from './companion-motion-plan.js';

const ROOT_BOUNDS = Object.freeze({ minX: -1.25, maxX: 1.25, minZ: -0.25, maxZ: 1.5 });
const RUG_BOUNDS = Object.freeze({ minX: -2.45, maxX: 2.45, minZ: -0.75, maxZ: 2.45 });
const CELL_SIZE = 0.05;
const MAX_NODES = 2048;
const MAX_ENTITIES = 128;
const DEPENDENCIES = ['runtime_id', 'target_id', 'target_revision', 'collision_revision'];
const KINDS = new Set(['target', 'obstacle', 'decoration', 'zone']);
const DIRECTIONS = [[1, 0], [0, 1], [-1, 0], [0, -1], [1, 1], [-1, 1], [-1, -1], [1, -1]];

function finite(value, name) {
  if (!Number.isFinite(value)) throw new TypeError(`${name} must be finite`);
  return value;
}

function positive(value, name) {
  if (finite(value, name) <= 0) throw new RangeError(`${name} must be positive`);
  return value;
}

function id(value, name) {
  if (!isMotionId(value)) throw new TypeError(`invalid ${name}`);
  return value;
}

function point(value) {
  return { x: finite(value?.x, 'x'), z: finite(value?.z, 'z') };
}

function angle(value) {
  const radians = finite(value, 'yaw');
  if (radians > -Math.PI && radians <= Math.PI) return radians || 0;
  const revolution = 2 * Math.PI;
  const remainder = radians % revolution;
  if (remainder <= -Math.PI) return remainder + revolution;
  if (remainder > Math.PI) return remainder - revolution;
  return remainder || 0;
}

function immutableFootprint(value) {
  // Measurements may include their units, mesh counts or extents. Retain only
  // a bounded immutable JSON value, never a caller-owned mesh or live callback.
  let items = 0;
  function copy(input, depth) {
    if (++items > 512 || depth > 8) throw new RangeError('footprint metadata exceeds its limit');
    if (input === null || typeof input === 'boolean' || Number.isFinite(input)) return input;
    if (typeof input === 'string' && input.length <= 512) return input;
    if (Array.isArray(input)) {
      if (input.length > 512 - items) throw new RangeError('footprint metadata exceeds its limit');
      return Object.freeze(Array.from(input, item => copy(item, depth + 1)));
    }
    if (!input || typeof input !== 'object' || ![Object.prototype, null].includes(Object.getPrototypeOf(input))) {
      throw new TypeError('footprint metadata must be finite JSON');
    }
    return Object.freeze(Object.fromEntries(Object.entries(input).map(([key, item]) => {
      if (!isMotionId(key)) throw new TypeError('invalid footprint metadata key');
      return [key, copy(item, depth + 1)];
    })));
  }
  const footprint = copy(value, 0);
  positive(footprint?.radius, 'footprint.radius');
  id(footprint.source, 'footprint.source');
  if (footprint.maxObstacleHeight !== undefined) positive(footprint.maxObstacleHeight, 'footprint.maxObstacleHeight');
  return footprint;
}

function readBounds(value) {
  const bounds = {};
  for (const key of ['minX', 'maxX', 'minZ', 'maxZ']) bounds[key] = finite(value?.[key], key);
  if (bounds.minX >= bounds.maxX || bounds.minZ >= bounds.maxZ) throw new RangeError('invalid support bounds');
  return Object.freeze(bounds);
}

function readEntity(value, footprint) {
  const entity = {
    id: id(value?.id, 'entity id'),
    kind: value.kind,
    ...point(value),
    halfX: positive(value.halfX, 'halfX'),
    halfZ: positive(value.halfZ, 'halfZ'),
    height: finite(value.height, 'height'),
    collidable: value.collidable,
  };
  if (!KINDS.has(entity.kind) || typeof entity.collidable !== 'boolean') throw new TypeError('invalid entity kind or collidable flag');
  if (entity.height < 0 || (entity.collidable && (entity.height === 0 || entity.height > (footprint.maxObstacleHeight ?? Infinity)))) {
    throw new RangeError('entity height outside measured collision envelope');
  }
  const minX = entity.x - entity.halfX, maxX = entity.x + entity.halfX;
  const minZ = entity.z - entity.halfZ, maxZ = entity.z + entity.halfZ;
  // Each face and the relative displacement between any two boxes must be representable.
  const span = 2 * (Math.max(Math.abs(minX), Math.abs(maxX)) + Math.max(Math.abs(minZ), Math.abs(maxZ)));
  // BoxGeometry stores half-dimensions in Float32 position attributes.
  if (minX >= maxX || minZ >= maxZ || !Number.isFinite(span)
      || Math.fround(entity.halfX) === 0 || Math.fround(entity.halfZ) === 0 || (entity.height > 0 && Math.fround(entity.height / 2) === 0)
      || ![entity.halfX * 2, entity.halfZ * 2, entity.height].every(n => Number.isFinite(Math.fround(n)))) {
    throw new RangeError('entity bounds exceed representable scene geometry');
  }
  const label = value.label;
  if (label !== undefined) {
    if (typeof label !== 'string' || label.length > 200) throw new TypeError('invalid entity label');
    entity.label = label;
  }
  const actions = value.interactions;
  if (!Array.isArray(actions) || actions.length > 16) throw new RangeError('invalid entity interactions');
  const interactions = Array.from(actions);
  if (!interactions.every(isMotionId) || new Set(interactions).size !== interactions.length) throw new TypeError('invalid entity interactions');
  entity.interactions = Object.freeze(interactions);
  return entity;
}

const samePoint = (a, b) => a.x === b.x && a.z === b.z;
const sameBox = (a, b) => samePoint(a, b) && a.halfX === b.halfX && a.halfZ === b.halfZ;
const within = (p, b) => p.x >= b.minX && p.x <= b.maxX && p.z >= b.minZ && p.z <= b.maxZ;
const coreSolid = e => e?.kind === 'target' || e?.kind === 'obstacle';

// Test the closed segment against both slabs. The same point is a valid segment.
function crossesBox(a, b, minX, maxX, minZ, maxZ) {
  let enter = 0, leave = 1;
  for (const [start, end, low, high] of [[a.x, b.x, minX, maxX], [a.z, b.z, minZ, maxZ]]) {
    if (start === end) {
      if (start < low || start > high) return false;
    } else {
      const first = (low - start) / (end - start), last = (high - start) / (end - start);
      enter = Math.max(enter, Math.min(first, last));
      leave = Math.min(leave, Math.max(first, last));
      if (enter > leave) return false;
    }
  }
  return true;
}

// Rectangle expanded by a disc: two slabs and the four rounded corners.
// An enlarged axis-aligned rectangle alone rejects valid diagonal clearances.
function touches(a, b, entity, radius) {
  const minX = entity.x - entity.halfX, maxX = entity.x + entity.halfX;
  const minZ = entity.z - entity.halfZ, maxZ = entity.z + entity.halfZ;
  if (Math.max(a.x, b.x) < minX - radius || Math.min(a.x, b.x) > maxX + radius
      || Math.max(a.z, b.z) < minZ - radius || Math.min(a.z, b.z) > maxZ + radius) return false;
  if (crossesBox(a, b, minX - radius, maxX + radius, minZ, maxZ)
      || crossesBox(a, b, minX, maxX, minZ - radius, maxZ + radius)) return true;
  const dx = b.x - a.x, dz = b.z - a.z;
  const length = Math.hypot(dx, dz);
  for (const x of [minX, maxX]) for (const z of [minZ, maxZ]) {
    const along = length ? Math.max(0, Math.min(length, (x - a.x) * (dx / length) + (z - a.z) * (dz / length))) : 0;
    const nearestX = length ? a.x + (dx / length) * along : a.x;
    const nearestZ = length ? a.z + (dz / length) * along : a.z;
    if (Math.hypot(nearestX - x, nearestZ - z) <= radius) return true;
  }
  return false;
}

function closest(p, e) {
  return { x: Math.max(e.x - e.halfX, Math.min(e.x + e.halfX, p.x)),
    z: Math.max(e.z - e.halfZ, Math.min(e.z + e.halfZ, p.z)) };
}

function distanceOption(value) {
  if (finite(value, 'maxDistance') < 0) throw new RangeError('maxDistance must be nonnegative');
  return value;
}

function next(value) {
  if (value >= Number.MAX_SAFE_INTEGER) throw new RangeError('world sequence exhausted');
  return value + 1;
}

function gridCoordinate(index, count, low, high) {
  if (index === 0) return low;
  if (index === count - 1) return high;
  return low + (high - low) * index / (count - 1);
}

export class CompanionSceneWorld {
  #runtime;
  #footprint;
  #floor;
  #centres;
  #robot;
  #entities = new Map();
  #colliders;
  #layout = 1;
  #collision = 1;
  #solid = 1;
  #observation = 1;
  #tick = 0;
  #advancer = null;
  #list;
  #snapshot;

  constructor({ runtimeId, robot, footprint, entities = [], walkableBounds = RUG_BOUNDS }) {
    this.#runtime = id(runtimeId, 'runtimeId');
    this.#footprint = immutableFootprint(footprint);
    this.#floor = readBounds(walkableBounds);
    const r = this.#footprint.radius;
    // The frozen C1 rectangle limits the root. The rug supports the whole disc.
    this.#centres = {
      minX: Math.max(ROOT_BOUNDS.minX, this.#floor.minX + r),
      maxX: Math.min(ROOT_BOUNDS.maxX, this.#floor.maxX - r),
      minZ: Math.max(ROOT_BOUNDS.minZ, this.#floor.minZ + r),
      maxZ: Math.min(ROOT_BOUNDS.maxZ, this.#floor.maxZ - r),
    };
    if (robot?.y !== undefined && robot.y !== 0) throw new RangeError('robot root requires y=0');
    this.#robot = Object.freeze({ ...point(robot), y: 0, yaw: angle(robot.yaw), radius: r });
    if (!within(this.#robot, this.#centres)) throw new RangeError('robot footprint does not fit the support or root bounds');
    if (!Array.isArray(entities) || entities.length > MAX_ENTITIES) throw new RangeError('invalid entity count');
    for (const value of entities) {
      const entity = readEntity(value, this.#footprint);
      if (this.#entities.has(entity.id)) throw new RangeError('duplicate entity id');
      this.#checkPlacement(entity);
      this.#entities.set(entity.id, Object.freeze({ ...entity, revision: this.#layout }));
    }
    this.#refreshEntities();
  }

  #refreshEntities() {
    this.#list = Object.freeze([...this.#entities.values()].sort((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
    this.#colliders = this.#list.filter(e => e.collidable);
    this.#snapshot = null;
  }

  snapshot() {
    return this.#snapshot ??= Object.freeze({
      version: 'b_scene_world_local_v1',
      runtime_id: this.#runtime,
      source: 'kinematic',
      units: 'scene_unit',
      layout_revision: this.#layout,
      collision_revision: this.#collision,
      solid_revision: this.#solid,
      observation_seq: this.#observation,
      tick: this.#tick,
      robot: this.#robot,
      footprint: this.#footprint,
      bounds: ROOT_BOUNDS,
      walkable_bounds: this.#floor,
      entities: this.#list,
    });
  }

  acquireAdvancer(request) {
    const backend = request?.backend, instance = request?.instanceId;
    if (backend !== 'kinematic' || !isMotionId(instance) || this.#advancer) return null;
    return this.#advancer = Object.freeze(Object.create(null));
  }

  ownsAdvancer(token) {
    return this.#advancer !== null && token === this.#advancer;
  }

  releaseAdvancer(token) {
    if (!this.ownsAdvancer(token)) return false;
    this.#advancer = null;
    return true;
  }

  #checkPlacement(entity, old) {
    // Root travel limits and the placement surface for semantic props are independent.
    if (entity.x - entity.halfX < this.#floor.minX || entity.x + entity.halfX > this.#floor.maxX
        || entity.z - entity.halfZ < this.#floor.minZ || entity.z + entity.halfZ > this.#floor.maxZ) {
      throw new RangeError('entity bounds extend outside the support');
    }
    if (!entity.collidable) return;
    if (touches(this.#robot, this.#robot, entity, this.#robot.radius)) throw new RangeError('entity overlaps robot');
    if (old?.collidable && !samePoint(old, entity)) {
      // Relative motion of the stationary robot against a translated collider.
      // A simultaneous resize uses the larger extent on each axis.
      const a = { x: this.#robot.x - old.x, z: this.#robot.z - old.z };
      const b = { x: this.#robot.x - entity.x, z: this.#robot.z - entity.z };
      const box = { x: 0, z: 0, halfX: Math.max(old.halfX, entity.halfX), halfZ: Math.max(old.halfZ, entity.halfZ) };
      if (touches(a, b, box, this.#robot.radius)) throw new RangeError('moving collider crosses robot');
    }
  }

  #edit(id, entity, collisionChanged) {
    const layout = next(this.#layout), observation = next(this.#observation);
    const collision = collisionChanged ? next(this.#collision) : this.#collision;
    // Core hashes the revision of *every* target and obstacle. A label/height
    // edit changes that wire dependency even when planar clearance is identical.
    const solid = coreSolid(this.#entities.get(id)) || coreSolid(entity) ? next(this.#solid) : this.#solid;
    if (entity) this.#entities.set(id, Object.freeze({ ...entity, revision: layout }));
    else this.#entities.delete(id);
    this.#layout = layout;
    this.#collision = collision;
    this.#solid = solid;
    this.#observation = observation;
    this.#refreshEntities();
    return true;
  }

  upsertEntity(value) {
    const entity = readEntity(value, this.#footprint), old = this.#entities.get(entity.id);
    if (!old && this.#entities.size >= MAX_ENTITIES) throw new RangeError('entity capacity reached');
    const unchangedBox = old && sameBox(entity, old);
    if (unchangedBox && old.kind === entity.kind && old.height === entity.height && old.label === entity.label
        && old.collidable === entity.collidable && old.interactions.length === entity.interactions.length
        && old.interactions.every((interaction, i) => interaction === entity.interactions[i])) return false;
    this.#checkPlacement(entity, old);
    return this.#edit(entity.id, entity, Boolean(old?.collidable) !== entity.collidable || (entity.collidable && !unchangedBox));
  }

  moveEntity(entityId, position) {
    const p = point(position), old = this.#entities.get(id(entityId, 'entity id'));
    return old && !samePoint(old, p) ? this.upsertEntity({ ...old, ...p }) : false;
  }

  removeEntity(entityId) {
    const old = this.#entities.get(id(entityId, 'entity id'));
    return old ? this.#edit(old.id, null, old.collidable) : false;
  }

  #target(entityId) {
    const target = this.#entities.get(entityId);
    return target?.kind === 'target' ? target : null;
  }

  dependenciesFor(entityId) {
    const target = this.#target(id(entityId, 'target id'));
    return Object.freeze({ runtime_id: this.#runtime, target_id: entityId,
      target_revision: target?.revision ?? null, collision_revision: this.#collision });
  }

  validateCoreDependencies(deps, solidRevision) {
    if (!Number.isSafeInteger(solidRevision) || solidRevision < 1) return 'invalid_dependencies';
    const status = this.validateDependencies(deps);
    if (status !== 'current') return status;
    return solidRevision === this.#solid ? 'current' : 'collision_changed';
  }

  validateDependencies(deps) {
    if (!hasExactFields(deps, DEPENDENCIES)) return 'invalid_dependencies';
    const { runtime_id, target_id, target_revision, collision_revision } = deps ?? {};
    if (!isMotionId(runtime_id) || !isMotionId(target_id)
        || (target_revision !== null && (!Number.isSafeInteger(target_revision) || target_revision < 1))
        || !Number.isSafeInteger(collision_revision) || collision_revision < 1) return 'invalid_dependencies';
    if (runtime_id !== this.#runtime) return 'runtime_changed';
    const target = this.#target(target_id);
    if (!target) return 'target_missing';
    if (target.revision !== target_revision) return 'target_changed';
    return this.#collision === collision_revision ? 'current' : 'collision_changed';
  }

  canTravel(from, to) {
    return this.#clear(point(from), point(to));
  }

  #clear(from, to) {
    return within(from, this.#centres) && within(to, this.#centres)
      && !this.#colliders.some(entity => touches(from, to, entity, this.#robot.radius));
  }

  advanceRobot(token, desired, options) {
    const result = status => ({ status, tick: this.#tick, observation_seq: this.#observation });
    if (!this.ownsAdvancer(token)) return result('stale_advancer');
    const p = point(desired), yaw = angle(desired.yaw), y = desired.y;
    if (y !== undefined && y !== 0) throw new RangeError('robot root requires y=0');
    const valid = this.validateDependencies(options?.dependencies);
    // Local adapter properties may run synchronous callbacks while being read.
    if (!this.ownsAdvancer(token)) return result('stale_advancer');
    if (valid !== 'current') return result(valid);
    if (!this.#clear(this.#robot, p)) return result('blocked');
    if (samePoint(this.#robot, p) && yaw === this.#robot.yaw) return result('unchanged');
    const tick = next(this.#tick), observation = next(this.#observation);
    this.#robot = Object.freeze({ ...p, y: 0, yaw, radius: this.#robot.radius });
    this.#tick = tick;
    this.#observation = observation;
    this.#snapshot = null;
    return result('advanced');
  }

  #visible(from, target) {
    return !this.#colliders.some(other => other !== target && touches(from, target, other, 0));
  }

  #goalFrom(p, target, distance) {
    const surface = closest(p, target), dx = p.x - surface.x, dz = p.z - surface.z;
    const centreDistance = Math.hypot(dx, dz), r = this.#robot.radius;
    if (centreDistance <= r + distance && this.#visible(p, target)) return p;
    if (centreDistance === 0 || (target.collidable && distance === 0)) return null;
    const clearance = target.collidable ? r + distance / 2 : Math.min(r, centreDistance) / 2;
    const goal = {
      x: Math.max(this.#centres.minX, Math.min(this.#centres.maxX, surface.x + dx / centreDistance * clearance)),
      z: Math.max(this.#centres.minZ, Math.min(this.#centres.maxZ, surface.z + dz / centreDistance * clearance)),
    };
    const edge = closest(goal, target);
    return this.#clear(p, goal) && Math.hypot(edge.x - goal.x, edge.z - goal.z) <= r + distance && this.#visible(goal, target) ? goal : null;
  }

  planApproach(entityId, { maxDistance = 0.2, maxNodes = MAX_NODES } = {}) {
    distanceOption(maxDistance);
    if (!Number.isSafeInteger(maxNodes) || maxNodes < 0 || maxNodes > MAX_NODES) throw new RangeError('invalid maxNodes');
    const target = this.#target(entityId), start = this.#robot;
    const dependencies = this.dependenciesFor(entityId);
    let expanded = 0;
    const result = (status, waypoints = []) => ({ status, dependencies, waypoints, expanded_nodes: expanded });
    if (!target) return result('target_missing');
    const direct = this.#goalFrom(start, target, maxDistance);
    if (direct) return result('ready', samePoint(start, direct) ? [] : [point(direct)]);
    if (target.collidable && maxDistance === 0) return result('blocked');
    if (maxNodes === 0) return result('budget_exhausted');

    const { minX, maxX, minZ, maxZ } = this.#centres;
    const nx = Math.ceil((maxX - minX) / CELL_SIZE) + 1;
    const nz = Math.ceil((maxZ - minZ) / CELL_SIZE) + 1;
    const at = i => ({
      x: gridCoordinate(i % nx, nx, minX, maxX),
      z: gridCoordinate(Math.floor(i / nx), nz, minZ, maxZ),
    });
    const parents = new Int16Array(nx * nz).fill(-2), queue = [];
    const visit = (x, z, from, parent) => {
      if (x < 0 || x >= nx || z < 0 || z >= nz) return;
      const i = z * nx + x;
      if (parents[i] !== -2 || !this.#clear(from, at(i))) return;
      parents[i] = parent;
      queue.push(i);
    };
    const startX = nx === 1 ? 0 : Math.round((start.x - minX) * (nx - 1) / (maxX - minX));
    const startZ = nz === 1 ? 0 : Math.round((start.z - minZ) * (nz - 1) / (maxZ - minZ));
    visit(startX, startZ, start, -1);
    for (const [dx, dz] of DIRECTIONS) visit(startX + dx, startZ + dz, start, -1);
    for (let head = 0; head < queue.length; head++) {
      if (expanded >= maxNodes) return result('budget_exhausted');
      expanded++;
      const index = queue[head], from = at(index), goal = this.#goalFrom(from, target, maxDistance);
      if (goal) {
        const reversed = [goal];
        for (let i = index; i !== -1; i = parents[i]) reversed.push(at(i));
        return result('ready', this.#shorten(start, reversed.reverse()));
      }
      for (const [dx, dz] of DIRECTIONS) visit(index % nx + dx, Math.floor(index / nx) + dz, from, index);
    }
    return result('blocked');
  }

  #shorten(start, route) {
    const waypoints = [];
    let anchor = start, previous = start;
    for (const next of route) {
      if (samePoint(next, previous)) continue;
      if (!this.#clear(anchor, next)) {
        waypoints.push(previous);
        anchor = previous;
      }
      previous = next;
    }
    if (!samePoint(anchor, previous)) waypoints.push(previous);
    return waypoints;
  }

  nearAndFacing(entityId, { maxDistance = 0.2, angleTolerance = 0.08 } = {}) {
    distanceOption(maxDistance);
    finite(angleTolerance, 'angleTolerance');
    if (angleTolerance < 0 || angleTolerance > Math.PI) throw new RangeError('angleTolerance outside [0, pi]');
    const target = this.#target(id(entityId, 'target id'));
    if (!target) return false;
    const p = this.#robot, nearest = closest(p, target);
    if (Math.hypot(nearest.x - p.x, nearest.z - p.z) > p.radius + maxDistance || !this.#visible(p, target)) return false;
    // A noncollidable floor marker may coincide with the root. It is near,
    // but no directional bearing exists at that point.
    if (angleTolerance === Math.PI) return true;
    if (samePoint(p, target)) return false;
    const desired = Math.atan2(target.x - p.x, target.z - p.z);
    return Math.abs(angle(desired - p.yaw)) <= angleTolerance;
  }
}
