const WAYPOINTS = Object.freeze([
  [-0.58, 0.42], [0.54, 0.72], [0.34, 1.18], [-0.5, 0.96],
]);

export class CompanionRoaming {
  constructor() {
    this.x = 0;
    this.z = 0;
    this.yaw = 0;
    this.phase = 0;
    this.index = 0;
    this.wait = 3.4;
    this.moving = false;
  }

  update(delta, allowed) {
    const stepTime = Math.min(Math.max(delta, 0), 0.1);
    if (!allowed) {
      this.moving = false;
      return this.snapshot();
    }
    if (this.wait > 0) {
      this.wait = Math.max(0, this.wait - stepTime);
      this.moving = false;
      return this.snapshot();
    }
    const [targetX, targetZ] = WAYPOINTS[this.index];
    const dx = targetX - this.x;
    const dz = targetZ - this.z;
    const distance = Math.hypot(dx, dz);
    if (distance < 0.025) {
      this.x = targetX;
      this.z = targetZ;
      this.index = (this.index + 1) % WAYPOINTS.length;
      this.wait = 3.8 + (this.index % 3) * 0.8;
      this.yaw = 0;
      this.moving = false;
      return this.snapshot();
    }
    const step = Math.min(distance, 0.2 * stepTime);
    this.x += dx / distance * step;
    this.z += dz / distance * step;
    this.yaw = Math.atan2(dx, dz);
    this.phase += stepTime * 5.4;
    this.moving = true;
    return this.snapshot();
  }

  snapshot() {
    return { x: this.x, z: this.z, yaw: this.yaw, phase: this.phase, moving: this.moving, waypoint: this.index };
  }
}
