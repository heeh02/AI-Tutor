// Room-space waypoints inside the clear centre of the living-room rug. Travel
// consists only of straight segments between these points and the origin, so
// the root stays in x [-0.58, 0.54], z [0, 1.18] throughout every circuit.
const WAYPOINTS = [[-0.58, 0.42], [0.54, 0.72], [0.34, 1.18], [-0.5, 0.96]];
const HZ = 60;
const DISTANCE_PER_TICK = 0.2 / HZ;
const TURN_PER_TICK = 1.4 / HZ;

export class CompanionRoaming {
  constructor() {
    this.x = 0;
    this.z = 0;
    this.yaw = 0;
    this.phase = 0;
    this.index = 0;
    this.waitTicks = 3.4 * HZ;
    this.fraction = 0;
    this.activity = 'waiting';
  }

  holdAt(x, z, yaw) {
    // Resume the route at the actual root captured by the incoming gesture.
    this.x = x;
    this.z = z;
    this.yaw = yaw;
    this.fraction = 0;
    this.activity = 'paused';
  }

  update(delta, allowed) {
    if (!allowed) {
      this.activity = 'paused';
      return;
    }
    if (!Number.isFinite(delta) || delta <= 0) return;
    // Ignore long gaps from throttled or suspended tabs. Short visible frames
    // advance the same fixed steps at the idle and interaction render rates.
    this.fraction += Math.min(delta, 0.1) * HZ;
    const ticks = Math.floor(this.fraction + 1e-9);
    this.fraction = Math.max(0, this.fraction - ticks);
    for (let i = 0; i < ticks; i++) this._step();
  }

  _step() {
    if (this.waitTicks > 0) {
      this.waitTicks--;
      this.activity = 'waiting';
      return;
    }
    const [targetX, targetZ] = WAYPOINTS[this.index];
    const dx = targetX - this.x;
    const dz = targetZ - this.z;
    const difference = Math.atan2(dx, dz) - this.yaw;
    const turn = Math.atan2(Math.sin(difference), Math.cos(difference));
    if (Math.abs(turn) > 1e-8) {
      const heading = this.yaw + Math.sign(turn) * Math.min(Math.abs(turn), TURN_PER_TICK);
      this.yaw = Math.atan2(Math.sin(heading), Math.cos(heading));
      this.activity = 'turning';
      return;
    }
    const distance = Math.hypot(dx, dz);
    const stride = Math.min(distance, DISTANCE_PER_TICK);
    this.phase = (this.phase + stride * 27) % (2 * Math.PI);
    if (distance <= DISTANCE_PER_TICK) {
      this.x = targetX;
      this.z = targetZ;
      this.index = (this.index + 1) % WAYPOINTS.length;
      this.waitTicks = Math.round((3.8 + (this.index % 3) * 0.8) * HZ);
      this.activity = 'waiting';
    } else {
      this.x += dx / distance * stride;
      this.z += dz / distance * stride;
      this.activity = 'walking';
    }
  }

  snapshot() {
    return { x: this.x, z: this.z, yaw: this.yaw, phase: this.phase, activity: this.activity,
      moving: this.activity === 'walking', waypoint: this.index };
  }
}
