// Headless, planar kinematics for the companion lab. Coordinates match the
// product's virtual root bounds. A robot is a disc; each semantic entity is
// also its collision rectangle. Motion advances only when a caller steps it.
const BOUNDS = Object.freeze({ minX: -1.25, maxX: 1.25, minZ: -0.25, maxZ: 1.5 });
const GRID_SPACING = 0.05;
const MAX_ENTITIES = 128;
const NEIGHBORS = [
  [1, 0], [0, 1], [-1, 0], [0, -1],
  [1, 1], [-1, 1], [-1, -1], [1, -1],
];

function finite(value, name) {
  if (!Number.isFinite(value)) throw new TypeError(`${name} must be finite`);
  return value;
}

function positive(value, name) {
  if (finite(value, name) <= 0) throw new RangeError(`${name} must be positive`);
  return value;
}

function readPoint(value) {
  return { x: finite(value?.x, 'x'), z: finite(value?.z, 'z') };
}

function readId(id) {
  if (typeof id !== 'string' || !id || id.length > 96 || id.trim() !== id || /[\u0000-\u001f\u007f]/u.test(id)) {
    throw new TypeError('invalid entity id');
  }
  return id;
}

function rangeDistance(distance) {
  if (finite(distance, 'maxDistance') < 0) throw new RangeError('maxDistance must be nonnegative');
  return distance;
}

function insideRoom(point, radius) {
  return point.x >= BOUNDS.minX + radius && point.x <= BOUNDS.maxX - radius
    && point.z >= BOUNDS.minZ + radius && point.z <= BOUNDS.maxZ - radius;
}

function entityInsideRoom(entity) {
  // Decimal fixtures can round the outer edge of a flush wall by a few ulps.
  const rounding = 8 * Number.EPSILON;
  return entity.x - entity.halfX >= BOUNDS.minX - rounding && entity.x + entity.halfX <= BOUNDS.maxX + rounding
    && entity.z - entity.halfZ >= BOUNDS.minZ - rounding && entity.z + entity.halfZ <= BOUNDS.maxZ + rounding;
}

function readEntity(value) {
  const entity = {
    id: readId(value?.id), kind: value.kind, ...readPoint(value),
    halfX: positive(value.halfX, 'halfX'), halfZ: positive(value.halfZ, 'halfZ'),
  };
  if (entity.kind !== 'target' && entity.kind !== 'obstacle') throw new TypeError('invalid entity kind');
  if (!entityInsideRoom(entity)) throw new RangeError('entity extends outside the room');
  if (value.label !== undefined) {
    if (typeof value.label !== 'string' || value.label.length > 200) throw new TypeError('invalid entity label');
    entity.label = value.label;
  }
  return entity;
}

function samePoint(a, b) {
  return a.x === b.x && a.z === b.z;
}

function wrapAngle(angle) {
  return Math.atan2(Math.sin(angle), Math.cos(angle));
}

// Clip the parameter interval [0,1] to the two coordinate slabs (closed
// boundaries). This catches crossings even when both endpoints are outside.
function crossesBox(from, to, minX, maxX, minZ, maxZ) {
  let enter = 0;
  let leave = 1;
  for (const [start, delta, low, high] of [
    [from.x, to.x - from.x, minX, maxX], [from.z, to.z - from.z, minZ, maxZ],
  ]) {
    if (delta === 0) {
      if (start < low || start > high) return false;
      continue;
    }
    const a = (low - start) / delta;
    const b = (high - start) / delta;
    enter = Math.max(enter, Math.min(a, b));
    leave = Math.min(leave, Math.max(a, b));
    if (enter > leave) return false;
  }
  return true;
}

function cornerDistanceSquared(from, to, x, z) {
  const dx = to.x - from.x;
  const dz = to.z - from.z;
  const lengthSquared = dx * dx + dz * dz;
  const projection = lengthSquared ? ((x - from.x) * dx + (z - from.z) * dz) / lengthSquared : 0;
  const t = Math.max(0, Math.min(1, projection));
  const gapX = from.x + t * dx - x;
  const gapZ = from.z + t * dz - z;
  return gapX * gapX + gapZ * gapZ;
}

// Sweeping a disc against a rectangle is equivalent to testing its centre
// segment against two expanded slabs and four round corners.
function touchesEntity(from, to, entity, radius) {
  const minX = entity.x - entity.halfX;
  const maxX = entity.x + entity.halfX;
  const minZ = entity.z - entity.halfZ;
  const maxZ = entity.z + entity.halfZ;
  if (Math.max(from.x, to.x) < minX - radius || Math.min(from.x, to.x) > maxX + radius
      || Math.max(from.z, to.z) < minZ - radius || Math.min(from.z, to.z) > maxZ + radius) return false;
  if (crossesBox(from, to, minX - radius, maxX + radius, minZ, maxZ)) return true;
  if (radius === 0) return false;
  if (crossesBox(from, to, minX, maxX, minZ - radius, maxZ + radius)) return true;
  for (const x of [minX, maxX]) {
    for (const z of [minZ, maxZ]) {
      if (cornerDistanceSquared(from, to, x, z) <= radius * radius) return true;
    }
  }
  return false;
}

function closestPoint(point, entity) {
  return {
    x: Math.max(entity.x - entity.halfX, Math.min(point.x, entity.x + entity.halfX)),
    z: Math.max(entity.z - entity.halfZ, Math.min(point.z, entity.z + entity.halfZ)),
  };
}

function targetDistance(point, target) {
  const nearest = closestPoint(point, target);
  return Math.hypot(point.x - nearest.x, point.z - nearest.z);
}

export class KinematicWorld {
  #robot;
  #entities = new Map();
  #revision = 1;
  #tick = 0;

  constructor({ robot, entities = [] }) {
    const radius = positive(robot?.radius === undefined ? 0.08 : robot.radius, 'radius');
    const position = readPoint(robot);
    const yaw = wrapAngle(finite(robot.yaw === undefined ? 0 : robot.yaw, 'yaw'));
    if (2 * radius >= BOUNDS.maxZ - BOUNDS.minZ || !insideRoom(position, radius)) {
      throw new RangeError('robot must fit inside the room');
    }
    if (!Array.isArray(entities) || entities.length > MAX_ENTITIES) throw new RangeError('invalid entities list');
    this.#robot = { ...position, yaw, radius };
    for (const value of entities) {
      const entity = readEntity(value);
      if (this.#entities.has(entity.id)) throw new RangeError('duplicate entity id');
      if (touchesEntity(position, position, entity, radius)) throw new RangeError('entity overlaps robot');
      this.#entities.set(entity.id, entity);
    }
  }

  snapshot() {
    return {
      revision: this.#revision, tick: this.#tick, bounds: { ...BOUNDS }, robot: { ...this.#robot },
      entities: Array.from(this.#entities.values(), entity => ({ ...entity })),
    };
  }

  moveEntity(id, point) {
    const entity = this.#entities.get(readId(id));
    const position = readPoint(point);
    if (!entity || samePoint(entity, position)) return false;
    const moved = { ...entity, ...position };
    if (!entityInsideRoom(moved)) throw new RangeError('entity extends outside the room');
    if (touchesEntity(this.#robot, this.#robot, moved, this.#robot.radius)) {
      throw new RangeError('entity overlaps robot');
    }
    this.#entities.set(id, moved);
    this.#revision++;
    return true;
  }

  removeEntity(id) {
    if (!this.#entities.delete(readId(id))) return false;
    this.#revision++;
    return true;
  }

  #target(id) {
    const entity = this.#entities.get(readId(id));
    return entity?.kind === 'target' ? entity : null;
  }

  #canTravel(from, to) {
    const radius = this.#robot.radius;
    // The room eroded by the radius is convex. Endpoints inside imply the
    // entire segment stays inside. Obstacles still need the full sweep.
    if (!insideRoom(from, radius) || !insideRoom(to, radius)) return false;
    for (const entity of this.#entities.values()) {
      if (touchesEntity(from, to, entity, radius)) return false;
    }
    return true;
  }

  #seesTarget(from, target) {
    for (const entity of this.#entities.values()) {
      if (entity !== target && touchesEntity(from, target, entity, 0)) return false;
    }
    return true;
  }

  #approachFrom(from, target, maxDistance) {
    const nearest = closestPoint(from, target);
    const dx = from.x - nearest.x;
    const dz = from.z - nearest.z;
    const distance = Math.hypot(dx, dz);
    if (distance <= maxDistance && this.#seesTarget(from, target)) return from;
    const radius = this.#robot.radius;
    if (maxDistance <= radius || distance <= radius) return null;
    // An off-grid final position lets narrow approach tolerances work. Stop
    // between the solid surface clearance and the requested range.
    const clearance = (radius + Math.min(distance, maxDistance)) / 2;
    const goal = { x: nearest.x + dx / distance * clearance, z: nearest.z + dz / distance * clearance };
    return this.#canTravel(from, goal) && targetDistance(goal, target) <= maxDistance
      && this.#seesTarget(goal, target) ? goal : null;
  }

  planApproach(targetId, { maxDistance = 0.28 } = {}) {
    rangeDistance(maxDistance);
    const target = this.#target(targetId);
    const result = (status, waypoints = []) => ({ status, revision: this.#revision, waypoints });
    if (!target) return result('target_missing');
    const start = this.#robot;
    const direct = this.#approachFrom(start, target, maxDistance);
    if (direct) return result('ready', samePoint(start, direct) ? [] : [direct]);
    if (maxDistance <= start.radius) return result('blocked');

    // Finite eight-neighbour search. Narrow passages between lattice samples
    // can conservatively return blocked. Every proposed edge is swept.
    const minX = BOUNDS.minX + start.radius, maxX = BOUNDS.maxX - start.radius;
    const minZ = BOUNDS.minZ + start.radius, maxZ = BOUNDS.maxZ - start.radius;
    const columns = Math.ceil((maxX - minX) / GRID_SPACING) + 1;
    const rows = Math.ceil((maxZ - minZ) / GRID_SPACING) + 1;
    const pointAt = (column, row) => ({
      x: column === columns - 1 ? maxX : minX + (maxX - minX) * column / (columns - 1),
      z: row === rows - 1 ? maxZ : minZ + (maxZ - minZ) * row / (rows - 1),
    });
    const previous = new Int32Array(columns * rows).fill(-2);
    const queue = [];
    const visit = (column, row, from, parent) => {
      if (column < 0 || column >= columns || row < 0 || row >= rows) return;
      const index = row * columns + column;
      if (previous[index] !== -2 || !this.#canTravel(from, pointAt(column, row))) return;
      previous[index] = parent;
      queue.push(index);
    };

    const originColumn = Math.round((start.x - minX) / (maxX - minX) * (columns - 1));
    const originRow = Math.round((start.z - minZ) / (maxZ - minZ) * (rows - 1));
    visit(originColumn, originRow, start, -1);
    for (const [dc, dr] of NEIGHBORS) visit(originColumn + dc, originRow + dr, start, -1);
    for (let head = 0; head < queue.length; head++) {
      const index = queue[head];
      const column = index % columns, row = Math.floor(index / columns);
      const from = pointAt(column, row);
      const goal = this.#approachFrom(from, target, maxDistance);
      if (goal) {
        const reverseRoute = [goal];
        for (let node = index; node !== -1; node = previous[node]) {
          reverseRoute.push(pointAt(node % columns, Math.floor(node / columns)));
        }
        return result('ready', this.#shortenRoute(start, reverseRoute.reverse()));
      }
      for (const [dc, dr] of NEIGHBORS) visit(column + dc, row + dr, from, index);
    }
    return result('blocked');
  }

  #shortenRoute(from, points) {
    const waypoints = [];
    for (let index = 0; index < points.length;) {
      let next = points.length - 1;
      while (next > index && !this.#canTravel(from, points[next])) next--;
      if (!samePoint(from, points[next])) {
        from = points[next];
        waypoints.push(from);
      }
      index = next + 1;
    }
    return waypoints;
  }

  #outcome(status) {
    return { status, revision: this.#revision, tick: this.#tick };
  }

  stepToward(point, { maxDistance, expectedRevision }) {
    const to = readPoint(point);
    positive(maxDistance, 'maxDistance');
    if (!Number.isSafeInteger(expectedRevision) || expectedRevision < 0) throw new RangeError('invalid revision');
    if (expectedRevision !== this.#revision) return this.#outcome('stale_revision');
    if (!insideRoom(to, this.#robot.radius)) return this.#outcome('blocked');
    const dx = to.x - this.#robot.x, dz = to.z - this.#robot.z;
    const distance = Math.hypot(dx, dz);
    if (distance === 0) return this.#outcome('reached');
    const reached = distance <= maxDistance;
    const next = reached ? to : {
      x: this.#robot.x + dx / distance * maxDistance,
      z: this.#robot.z + dz / distance * maxDistance,
    };
    if (samePoint(this.#robot, next) || !this.#canTravel(this.#robot, next)) return this.#outcome('blocked');
    Object.assign(this.#robot, next);
    this.#tick++;
    return this.#outcome(reached ? 'reached' : 'moving');
  }

  turnToward(targetId, { maxRadians }) {
    positive(maxRadians, 'maxRadians');
    const target = this.#target(targetId);
    if (!target) return this.#outcome('target_missing');
    const desired = Math.atan2(target.x - this.#robot.x, target.z - this.#robot.z);
    const difference = wrapAngle(desired - this.#robot.yaw);
    const facing = Math.abs(difference) <= maxRadians;
    const yaw = facing ? desired : wrapAngle(this.#robot.yaw + Math.sign(difference) * maxRadians);
    if (yaw !== this.#robot.yaw) {
      this.#robot.yaw = yaw;
      this.#tick++;
    }
    return this.#outcome(facing ? 'facing' : 'turning');
  }

  nearAndFacing(targetId, { maxDistance = 0.28, angleTolerance = 0.08 } = {}) {
    rangeDistance(maxDistance);
    finite(angleTolerance, 'angleTolerance');
    if (angleTolerance < 0 || angleTolerance > Math.PI) throw new RangeError('angleTolerance outside [0, pi]');
    const target = this.#target(targetId);
    if (!target || targetDistance(this.#robot, target) > maxDistance || !this.#seesTarget(this.#robot, target)) return false;
    const desired = Math.atan2(target.x - this.#robot.x, target.z - this.#robot.z);
    return Math.abs(wrapAngle(desired - this.#robot.yaw)) <= angleTolerance;
  }
}
