//! Server-generated skills for a single virtual kinematic world. Accepted adapter snapshots
//! supply the state; the compiler never advances that state, grants a lease, or issues hardware I/O.
use std::{
    collections::VecDeque,
    f64::consts::{PI, TAU},
    time::Duration,
};

use anyhow::{Result, anyhow, bail, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::execution_capabilities::WAVE_DURATION_MS;
use super::scene_contract::{
    EntityKind, SceneEntity, SceneGoal, SceneRobot, SceneSnapshot, SceneSurface,
};

const GRID_SPACING_M: f64 = 0.05;
const MAX_GRID_CELLS: usize = 51 * 36;
const MAX_ROUTE_M: f64 = 8.0;
pub const MAX_APPROACH_STEP_M: f64 = 0.36;
pub const MAX_LINEAR_SPEED_M_S: f64 = 0.60;
pub const MAX_TURN_STEP_RAD: f64 = std::f64::consts::FRAC_PI_2;
pub const MAX_TURN_SPEED_RAD_S: f64 = 3.0;
// Only for arithmetic on an already-authorized segment, in this <3 m room.
// Collision, the configured goal tolerance, and the frozen C1 pose guard get no slack.
const ROUNDING: f64 = 32.0 * f64::EPSILON;
const NEIGHBORS: [(i32, i32); 8] = [
    (1, 0),
    (0, 1),
    (-1, 0),
    (0, -1),
    (1, 1),
    (-1, 1),
    (-1, -1),
    (1, -1),
];

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ScenePoint {
    pub x: f64,
    pub z: f64,
}

impl ScenePoint {
    fn robot(robot: &SceneRobot) -> Self {
        Self {
            x: robot.x,
            z: robot.z,
        }
    }
    fn entity(entity: &SceneEntity) -> Self {
        Self {
            x: entity.x,
            z: entity.z,
        }
    }
    fn distance(self, other: Self) -> f64 {
        (self.x - other.x).hypot(self.z - other.z)
    }
    fn toward(self, other: Self, fraction: f64) -> Self {
        Self {
            x: self.x + (other.x - self.x) * fraction,
            z: self.z + (other.z - self.z) * fraction,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneSkillKind {
    ApproachEntity,
    FaceEntity,
    Wave,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SceneCommand {
    ApproachEntity { to: ScenePoint },
    FaceEntity { to_yaw_rad: f64 },
    Wave,
}

/// Only the compiler constructs this candidate. The task owner binds it to a step ID and lease.
#[derive(Clone, Debug, Serialize)]
pub struct SceneSkill {
    target_entity_id: String,
    #[serde(skip)]
    target_revision: u64,
    start: SceneRobot,
    dependency_digest: String,
    duration_ms: u64,
    #[serde(flatten)]
    command: SceneCommand,
    #[serde(skip)]
    goal: SceneGoal,
}

impl SceneSkill {
    /// The entity captured when Core compiled this candidate. Its revision stays fixed
    /// even when a later observation reuses the same entity ID.
    pub fn target_binding(&self) -> (&str, u64) {
        (&self.target_entity_id, self.target_revision)
    }

    pub fn command(&self) -> SceneCommand {
        self.command
    }

    pub fn kind(&self) -> SceneSkillKind {
        match self.command() {
            SceneCommand::ApproachEntity { .. } => SceneSkillKind::ApproachEntity,
            SceneCommand::FaceEntity { .. } => SceneSkillKind::FaceEntity,
            SceneCommand::Wave => SceneSkillKind::Wave,
        }
    }
    pub fn duration_ms(&self) -> u64 {
        self.duration_ms
    }
    pub fn dependency_digest(&self) -> &str {
        &self.dependency_digest
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct SceneEffects {
    pub arrived: bool,
    pub facing: bool,
}

fn is_solid(entity: &SceneEntity) -> bool {
    matches!(entity.kind, EntityKind::Target | EntityKind::Obstacle)
}

fn inside(point: ScenePoint, radius: f64, surface: SceneSurface) -> bool {
    let (left, right, back, front) = surface.centre_bounds(radius);
    point.x >= left && point.x <= right && point.z >= back && point.z <= front
}

fn segment_crosses_box(
    from: ScenePoint,
    to: ScenePoint,
    min_x: f64,
    max_x: f64,
    min_z: f64,
    max_z: f64,
) -> bool {
    let mut enter: f64 = 0.0;
    let mut leave: f64 = 1.0;
    for (start, delta, low, high) in [
        (from.x, to.x - from.x, min_x, max_x),
        (from.z, to.z - from.z, min_z, max_z),
    ] {
        if delta == 0.0 {
            if start < low || start > high {
                return false;
            }
        } else {
            let a = (low - start) / delta;
            let b = (high - start) / delta;
            enter = enter.max(a.min(b));
            leave = leave.min(a.max(b));
            if enter > leave {
                return false;
            }
        }
    }
    true
}

fn segment_distance_squared(from: ScenePoint, to: ScenePoint, point: ScenePoint) -> f64 {
    let dx = to.x - from.x;
    let dz = to.z - from.z;
    let length_squared = dx * dx + dz * dz;
    let t = if length_squared == 0.0 {
        0.0
    } else {
        (((point.x - from.x) * dx + (point.z - from.z) * dz) / length_squared).clamp(0.0, 1.0)
    };
    let gap_x = from.x + t * dx - point.x;
    let gap_z = from.z + t * dz - point.z;
    gap_x * gap_x + gap_z * gap_z
}

/// Swept disc against a closed axis-aligned rectangle; tangent contact counts as occupied.
/// The two slabs and four circular corners also cover very thin walls between free endpoints.
fn touches(from: ScenePoint, to: ScenePoint, entity: &SceneEntity, radius: f64) -> bool {
    let (x0, x1) = (entity.x - entity.half_x, entity.x + entity.half_x);
    let (z0, z1) = (entity.z - entity.half_z, entity.z + entity.half_z);
    if from.x.max(to.x) < x0 - radius
        || from.x.min(to.x) > x1 + radius
        || from.z.max(to.z) < z0 - radius
        || from.z.min(to.z) > z1 + radius
    {
        return false;
    }
    if segment_crosses_box(from, to, x0 - radius, x1 + radius, z0, z1) {
        return true;
    }
    if radius == 0.0 {
        return false;
    }
    if segment_crosses_box(from, to, x0, x1, z0 - radius, z1 + radius) {
        return true;
    }
    [x0, x1].into_iter().any(|x| {
        [z0, z1]
            .into_iter()
            .any(|z| segment_distance_squared(from, to, ScenePoint { x, z }) <= radius * radius)
    })
}

fn can_travel(scene: &SceneSnapshot, from: ScenePoint, to: ScenePoint) -> bool {
    let radius = scene.robot.radius;
    inside(from, radius, scene.surface)
        && inside(to, radius, scene.surface)
        && !scene
            .entities
            .iter()
            .any(|e| is_solid(e) && touches(from, to, e, radius))
}

/// Geometry-only part of SceneSnapshot::validate. The contract checks scalar values, entity
/// schema, uniqueness and room bounds before calling this; do not recurse into that validator.
pub fn validate_scene_pose(scene: &SceneSnapshot) -> Result<()> {
    let position = ScenePoint::robot(&scene.robot);
    ensure!(
        inside(position, scene.robot.radius, scene.surface),
        "scene_pose_bounds"
    );
    ensure!(
        !scene
            .entities
            .iter()
            .any(|e| is_solid(e) && touches(position, position, e, scene.robot.radius)),
        "scene_pose_collision"
    );
    Ok(())
}

fn target<'a>(scene: &'a SceneSnapshot, id: &str) -> Result<&'a SceneEntity> {
    scene
        .entity(id)
        .filter(|e| e.kind == EntityKind::Target)
        .ok_or_else(|| anyhow!("scene_target_missing"))
}

fn nearest(point: ScenePoint, e: &SceneEntity) -> ScenePoint {
    ScenePoint {
        x: point.x.clamp(e.x - e.half_x, e.x + e.half_x),
        z: point.z.clamp(e.z - e.half_z, e.z + e.half_z),
    }
}

fn visible(scene: &SceneSnapshot, point: ScenePoint, target: &SceneEntity) -> bool {
    !scene.entities.iter().any(|e| {
        is_solid(e)
            && e.entity_id != target.entity_id
            && touches(point, ScenePoint::entity(target), e, 0.0)
    })
}

/// Signed shortest turn between two accepted angles in [-π, π]. Across the
/// seam, subtract each endpoint from its nearby boundary before combining.
/// Adding two near-π values first can erase a real one-ULP difference.
fn yaw_delta(from: f64, to: f64) -> f64 {
    let delta = to - from;
    if delta > PI {
        (to - PI) - (from + PI)
    } else if delta < -PI {
        (to + PI) - (from - PI)
    } else {
        delta
    }
}

// A single bounded turn from an accepted yaw crosses at most one boundary.
fn turn_endpoint(from: f64, increment: f64) -> f64 {
    let angle = from + increment;
    if angle > PI {
        angle - TAU
    } else if angle < -PI {
        angle + TAU
    } else {
        angle
    }
}
fn desired_yaw(point: ScenePoint, target: &SceneEntity) -> f64 {
    (target.x - point.x).atan2(target.z - point.z)
}

fn effects(scene: &SceneSnapshot, goal: &SceneGoal, entity: &SceneEntity) -> SceneEffects {
    let point = ScenePoint::robot(&scene.robot);
    let seen = visible(scene, point, entity);
    SceneEffects {
        arrived: seen && point.distance(nearest(point, entity)) <= goal.max_distance,
        facing: seen
            && yaw_delta(scene.robot.yaw_rad, desired_yaw(point, entity)).abs()
                <= goal.yaw_tolerance_rad,
    }
}

pub fn scene_effects(scene: &SceneSnapshot, goal: &SceneGoal) -> Result<SceneEffects> {
    scene.validate()?;
    goal.validate()?;
    Ok(effects(scene, goal, target(scene, &goal.target_entity_id)?))
}

fn hash_text(hash: &mut Sha256, value: &str) {
    hash.update((value.len() as u64).to_be_bytes());
    hash.update(value.as_bytes());
}

fn hash_number(hash: &mut Sha256, value: f64) {
    let bits = if value == 0.0 { 0 } else { value.to_bits() };
    hash.update(bits.to_be_bytes());
}

fn dependencies(scene: &SceneSnapshot, goal: &SceneGoal) -> String {
    let mut hash = Sha256::new();
    hash.update(b"companion_scene_skill_dependencies_v1");
    if scene.surface == SceneSurface::ProductRug {
        hash_text(&mut hash, scene.surface.version());
    }
    hash_text(&mut hash, &scene.scene_instance_id);
    hash_text(&mut hash, &goal.target_entity_id);
    for value in [
        scene.robot.radius,
        goal.max_distance,
        goal.yaw_tolerance_rad,
    ] {
        hash_number(&mut hash, value);
    }
    hash.update([u8::from(goal.wave)]);
    let mut solids: Vec<_> = scene.entities.iter().filter(|e| is_solid(e)).collect();
    solids.sort_unstable_by(|a, b| a.entity_id.cmp(&b.entity_id));
    for e in solids {
        hash_text(&mut hash, &e.entity_id);
        hash.update(e.revision.to_be_bytes());
        hash.update([u8::from(e.kind == EntityKind::Target)]);
        for value in [e.x, e.z, e.half_x, e.half_z] {
            hash_number(&mut hash, value);
        }
    }
    format!("{:x}", hash.finalize())
}

pub fn semantic_dependencies(scene: &SceneSnapshot, goal: &SceneGoal) -> Result<String> {
    scene.validate()?;
    goal.validate()?;
    target(scene, &goal.target_entity_id)?;
    Ok(dependencies(scene, goal))
}

/// Attempt an off-grid endpoint with positive clearance inside the requested surface distance.
fn approach_from(
    scene: &SceneSnapshot,
    from: ScenePoint,
    target: &SceneEntity,
    max_distance: f64,
) -> Option<ScenePoint> {
    let surface = nearest(from, target);
    let distance = from.distance(surface);
    if distance <= max_distance && visible(scene, from, target) {
        return Some(from);
    }
    let radius = scene.robot.radius;
    if max_distance <= radius || distance <= radius {
        return None;
    }
    let clearance = (radius + distance.min(max_distance)) * 0.5;
    let goal = surface.toward(from, clearance / distance);
    (can_travel(scene, from, goal)
        && goal.distance(nearest(goal, target)) <= max_distance
        && visible(scene, goal, target))
    .then_some(goal)
}

struct Grid {
    x0: f64,
    x1: f64,
    z0: f64,
    z1: f64,
    columns: usize,
    rows: usize,
}
impl Grid {
    fn new(radius: f64, surface: SceneSurface) -> Self {
        let (x0, x1, z0, z1) = surface.centre_bounds(radius);
        Self {
            x0,
            x1,
            z0,
            z1,
            columns: ((x1 - x0) / GRID_SPACING_M).ceil() as usize + 1,
            rows: ((z1 - z0) / GRID_SPACING_M).ceil() as usize + 1,
        }
    }
    fn point(&self, i: usize) -> ScenePoint {
        let (c, r) = (i % self.columns, i / self.columns);
        ScenePoint {
            x: if c + 1 == self.columns {
                self.x1
            } else {
                self.x0 + (self.x1 - self.x0) * c as f64 / (self.columns - 1) as f64
            },
            z: if r + 1 == self.rows {
                self.z1
            } else {
                self.z0 + (self.z1 - self.z0) * r as f64 / (self.rows - 1) as f64
            },
        }
    }
    fn origin(&self, p: ScenePoint) -> usize {
        let nearest_index = |value: f64, low: f64, high: f64, count: usize| {
            if count == 1 {
                0
            } else {
                ((value - low) / (high - low) * (count - 1) as f64).round() as usize
            }
        };
        let c = nearest_index(p.x, self.x0, self.x1, self.columns);
        let r = nearest_index(p.z, self.z0, self.z1, self.rows);
        r * self.columns + c
    }
    fn neighbors(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        let (c, r) = ((i % self.columns) as i32, (i / self.columns) as i32);
        NEIGHBORS.iter().filter_map(move |&(dc, dr)| {
            let (x, z) = (c + dc, r + dr);
            (x >= 0 && x < self.columns as i32 && z >= 0 && z < self.rows as i32)
                .then(|| z as usize * self.columns + x as usize)
        })
    }
}

fn first_waypoint(
    scene: &SceneSnapshot,
    target: &SceneEntity,
    max_distance: f64,
) -> Result<ScenePoint> {
    let start = ScenePoint::robot(&scene.robot);
    if let Some(end) = approach_from(scene, start, target, max_distance) {
        return Ok(end);
    }
    ensure!(max_distance > scene.robot.radius, "scene_path_blocked");

    let grid = Grid::new(scene.robot.radius, scene.surface);
    let size = grid.rows * grid.columns;
    ensure!(size <= MAX_GRID_CELLS, "scene_path_blocked");
    let origin = grid.origin(start);
    let unseen = usize::MAX;
    let source = size;
    let mut parents = vec![unseen; size];
    let mut travelled = vec![0.0; size];
    let mut queue = VecDeque::new();
    for i in std::iter::once(origin).chain(grid.neighbors(origin)) {
        let point = grid.point(i);
        if can_travel(scene, start, point) {
            parents[i] = source;
            travelled[i] = start.distance(point);
            queue.push_back(i);
        }
    }
    while let Some(i) = queue.pop_front() {
        let from = grid.point(i);
        if let Some(end) = approach_from(scene, from, target, max_distance)
            && travelled[i] + from.distance(end) <= MAX_ROUTE_M
        {
            // Walk the predecessor chain backwards to select the farthest waypoint with
            // a verified straight sweep from the actual start. Only this edge can be issued.
            if end != start && can_travel(scene, start, end) {
                return Ok(end);
            }
            let mut cursor = i;
            while cursor != source {
                let point = grid.point(cursor);
                if point != start && can_travel(scene, start, point) {
                    return Ok(point);
                }
                cursor = parents[cursor];
            }
        }
        for neighbor in grid.neighbors(i) {
            if parents[neighbor] != unseen {
                continue;
            }
            let next = grid.point(neighbor);
            let length = travelled[i] + from.distance(next);
            if length <= MAX_ROUTE_M && can_travel(scene, from, next) {
                parents[neighbor] = i;
                travelled[neighbor] = length;
                queue.push_back(neighbor);
            }
        }
    }
    bail!("scene_path_blocked")
}

fn duration_ms(distance: f64, speed: f64) -> u64 {
    ((distance / speed) * 1000.0).ceil().max(1.0) as u64
}

/// None means the geometric goal is already observed and no C1 gesture was requested.
pub fn compile_next_skill(scene: &SceneSnapshot, goal: &SceneGoal) -> Result<Option<SceneSkill>> {
    scene.validate()?;
    goal.validate()?;
    let target = target(scene, &goal.target_entity_id)?;
    let current = effects(scene, goal, target);
    let from = ScenePoint::robot(&scene.robot);
    let (command, ms) = if !current.arrived {
        let next = first_waypoint(scene, target, goal.max_distance)?;
        let distance = from.distance(next);
        ensure!(distance > 0.0, "scene_path_blocked");
        let to = if distance > MAX_APPROACH_STEP_M {
            from.toward(next, MAX_APPROACH_STEP_M / distance)
        } else {
            next
        };
        ensure!(
            from != to && can_travel(scene, from, to),
            "scene_path_blocked"
        );
        (
            SceneCommand::ApproachEntity { to },
            duration_ms(from.distance(to), MAX_LINEAR_SPEED_M_S),
        )
    } else if !current.facing {
        let desired = desired_yaw(from, target);
        let delta = yaw_delta(scene.robot.yaw_rad, desired);
        let to = if delta.abs() > MAX_TURN_STEP_RAD {
            turn_endpoint(scene.robot.yaw_rad, delta.signum() * MAX_TURN_STEP_RAD)
        } else {
            desired
        };
        (
            SceneCommand::FaceEntity { to_yaw_rad: to },
            duration_ms(
                yaw_delta(scene.robot.yaw_rad, to).abs(),
                MAX_TURN_SPEED_RAD_S,
            ),
        )
    } else if goal.wave {
        // The task runtime must obtain and match a separate C1 execution authorization and receipt.
        (SceneCommand::Wave, u64::from(WAVE_DURATION_MS))
    } else {
        return Ok(None);
    };
    Ok(Some(SceneSkill {
        target_entity_id: goal.target_entity_id.clone(),
        target_revision: target.revision,
        start: scene.robot,
        dependency_digest: dependencies(scene, goal),
        duration_ms: ms,
        command,
        goal: goal.clone(),
    }))
}

fn check_dependencies(skill: &SceneSkill, scene: &SceneSnapshot, goal: &SceneGoal) -> Result<()> {
    ensure!(
        semantic_dependencies(scene, goal)? == skill.dependency_digest,
        "scene_step_dependencies"
    );
    Ok(())
}

/// At claim, capture a bounded command from exactly the current accepted starting pose.
pub fn validate_scene_step(
    skill: &SceneSkill,
    scene: &SceneSnapshot,
    goal: &SceneGoal,
) -> Result<()> {
    check_dependencies(skill, scene, goal)?;
    ensure!(skill.start == scene.robot, "scene_step_start");
    let from = ScenePoint::robot(&scene.robot);
    match skill.command {
        SceneCommand::ApproachEntity { to } => ensure!(
            from.distance(to) > 0.0
                && from.distance(to) <= MAX_APPROACH_STEP_M + ROUNDING
                && can_travel(scene, from, to),
            "scene_step_path"
        ),
        SceneCommand::FaceEntity { to_yaw_rad } => ensure!(
            (-PI..=PI).contains(&to_yaw_rad)
                && yaw_delta(scene.robot.yaw_rad, to_yaw_rad).abs() <= MAX_TURN_STEP_RAD + ROUNDING,
            "scene_step_path"
        ),
        SceneCommand::Wave => {
            let current = effects(scene, goal, target(scene, &goal.target_entity_id)?);
            ensure!(
                goal.wave && current.arrived && current.facing,
                "scene_step_start"
            );
        }
    }
    Ok(())
}

/// Certificate of the issued geometric substep only. Wave completion needs the actual
/// accepted C1 receipt; a clock, matching pose, or claimed gesture text can never prove it.
pub fn step_effect(skill: &SceneSkill, scene: &SceneSnapshot, goal: &SceneGoal) -> Result<bool> {
    check_dependencies(skill, scene, goal)?;
    let point = ScenePoint::robot(&scene.robot);
    let start = ScenePoint::robot(&skill.start);
    Ok(match skill.command {
        SceneCommand::ApproachEntity { to } => {
            point == to && yaw_delta(skill.start.yaw_rad, scene.robot.yaw_rad) == 0.0
        }
        SceneCommand::FaceEntity { to_yaw_rad } => {
            point == start
                && yaw_delta(skill.start.yaw_rad, scene.robot.yaw_rad) != 0.0
                && yaw_delta(scene.robot.yaw_rad, to_yaw_rad).abs()
                    <= ROUNDING.min(goal.yaw_tolerance_rad)
        }
        SceneCommand::Wave => false,
    })
}

fn linear_progress(start: ScenePoint, to: ScenePoint, p: ScenePoint) -> Result<f64> {
    let total = start.distance(to);
    ensure!(
        total > 0.0 && segment_distance_squared(start, to, p) <= ROUNDING * ROUNDING,
        "scene_step_path"
    );
    Ok(((p.x - start.x) * (to.x - start.x) + (p.z - start.z) * (to.z - start.z)) / total)
}

fn angular_progress(origin: f64, direction: f64, yaw: f64) -> Result<f64> {
    let value = yaw_delta(origin, yaw) * direction.signum();
    ensure!(
        value >= -ROUNDING && value <= direction.abs() + ROUNDING,
        "scene_step_path"
    );
    Ok(value)
}

/// Adapter readback must stay on this authorized segment. Caller supplies the checked interval
/// between accepted monotonic samples (from grant for the first progress report).
pub fn validate_observed_motion(
    skill: &SceneSkill,
    previous: &SceneSnapshot,
    next: &SceneSnapshot,
    elapsed: Duration,
) -> Result<()> {
    check_dependencies(skill, previous, &skill.goal)?;
    check_dependencies(skill, next, &skill.goal)?;
    validate_segment_progress(skill, previous, next, elapsed)
}

/// An external edit can coincide with motion already applied on the old segment.
/// Check the last displacement against the old authority and both observed collision
/// layouts. A valid sample proves neither a stopped robot nor a completed old step.
pub(super) fn validate_stopping_motion(
    skill: &SceneSkill,
    previous: &SceneSnapshot,
    next: &SceneSnapshot,
    elapsed: Duration,
) -> Result<()> {
    check_dependencies(skill, previous, &skill.goal)?;
    next.validate()?;
    ensure!(
        previous.scene_instance_id == next.scene_instance_id
            && previous.surface == next.surface
            && previous.robot.radius == next.robot.radius,
        "scene_step_dependencies"
    );
    validate_previous_stop_layout(previous, next)?;
    validate_segment_progress(skill, previous, next, elapsed)
}

/// Check the swept displacement against the actual layout before the last edit.
/// When edits continue during stopping this layout can differ from both the
/// original scene at grant and the newest obstacle arrangement.
pub(super) fn validate_previous_stop_layout(
    previous: &SceneSnapshot,
    next: &SceneSnapshot,
) -> Result<()> {
    let from = ScenePoint::robot(&previous.robot);
    let to = ScenePoint::robot(&next.robot);
    ensure!(can_travel(previous, from, to), "scene_step_path");
    Ok(())
}

fn validate_segment_progress(
    skill: &SceneSkill,
    previous: &SceneSnapshot,
    next: &SceneSnapshot,
    elapsed: Duration,
) -> Result<()> {
    ensure!(
        next.observation_seq > previous.observation_seq && next.tick >= previous.tick,
        "scene_step_progress"
    );
    let old = ScenePoint::robot(&previous.robot);
    let current = ScenePoint::robot(&next.robot);
    let root_changed =
        old != current || yaw_delta(previous.robot.yaw_rad, next.robot.yaw_rad) != 0.0;
    ensure!(
        !root_changed || (next.tick > previous.tick && !elapsed.is_zero()),
        "scene_step_progress"
    );
    match skill.command {
        SceneCommand::ApproachEntity { to } => {
            let start = ScenePoint::robot(&skill.start);
            let before = linear_progress(start, to, old)?;
            let after = linear_progress(start, to, current)?;
            ensure!(
                yaw_delta(skill.start.yaw_rad, previous.robot.yaw_rad) == 0.0
                    && yaw_delta(skill.start.yaw_rad, next.robot.yaw_rad) == 0.0
                    && after + ROUNDING >= before
                    && can_travel(next, old, current),
                "scene_step_path"
            );
            ensure!(
                old.distance(current) <= MAX_LINEAR_SPEED_M_S * elapsed.as_secs_f64() + ROUNDING,
                "scene_step_speed"
            );
        }
        SceneCommand::FaceEntity { to_yaw_rad } => {
            let direction = yaw_delta(skill.start.yaw_rad, to_yaw_rad);
            let before = angular_progress(skill.start.yaw_rad, direction, previous.robot.yaw_rad)?;
            let after = angular_progress(skill.start.yaw_rad, direction, next.robot.yaw_rad)?;
            ensure!(
                old == ScenePoint::robot(&skill.start)
                    && current == old
                    && after + ROUNDING >= before,
                "scene_step_path"
            );
            ensure!(
                yaw_delta(previous.robot.yaw_rad, next.robot.yaw_rad).abs()
                    <= MAX_TURN_SPEED_RAD_S * elapsed.as_secs_f64() + ROUNDING,
                "scene_step_speed"
            );
        }
        SceneCommand::Wave => ensure!(
            old == ScenePoint::robot(&skill.start)
                && current == old
                && yaw_delta(skill.start.yaw_rad, previous.robot.yaw_rad) == 0.0
                && yaw_delta(skill.start.yaw_rad, next.robot.yaw_rad) == 0.0
                && next.tick == previous.tick,
            "scene_step_progress"
        ),
    }
    Ok(())
}

#[cfg(test)]
#[path = "scene_skill_tests.rs"]
mod tests;
