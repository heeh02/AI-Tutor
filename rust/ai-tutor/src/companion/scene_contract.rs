//! Versioned inputs for a virtual scene. The C1 identity and renderer formats stay separate
//! from the activity and the single backend instance that authored an observation.
use std::collections::HashSet;
use std::f64::consts::PI;

use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::execution::RendererBinding;
use super::identity::CompanionIdentity;
use super::motion::valid_motion_id;
use super::scene_skill::validate_scene_pose;

pub const SCENE_TASK_VERSION: &str = "companion_scene_task_v1";
pub const SCENE_SNAPSHOT_VERSION: &str = "companion_scene_snapshot_v1";
pub const ROOM_SNAPSHOT_VERSION: &str = "companion_scene_snapshot_room_v1";

/// The old laboratory rectangle supported the entire robot. In the product room
/// it bounds the root, while the measured rug supports the whole footprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneSurface {
    Legacy,
    ProductRug,
}

impl SceneSurface {
    pub fn version(self) -> &'static str {
        match self {
            Self::Legacy => SCENE_SNAPSHOT_VERSION,
            Self::ProductRug => ROOM_SNAPSHOT_VERSION,
        }
    }

    fn support(self) -> (f64, f64, f64, f64) {
        match self {
            Self::Legacy => (X_MIN, X_MAX, Z_MIN, Z_MAX),
            Self::ProductRug => (-2.45, 2.45, -0.75, 2.45),
        }
    }

    pub fn centre_bounds(self, radius: f64) -> (f64, f64, f64, f64) {
        let (left, right, back, front) = self.support();
        (
            X_MIN.max(left + radius),
            X_MAX.min(right - radius),
            Z_MIN.max(back + radius),
            Z_MAX.min(front - radius),
        )
    }
}

pub const MAX_SCENE_ENTITIES: usize = 128;
pub const X_MIN: f64 = -1.25;
pub const X_MAX: f64 = 1.25;
pub const Z_MIN: f64 = -0.25;
pub const Z_MAX: f64 = 1.5;
const JS_SAFE_MAX: u64 = (1 << 53) - 1;
const EDGE_ROUNDING: f64 = 8.0 * f64::EPSILON;
const OWNER_FIELDS: &[&str] = &[
    "protocol_version",
    "expected_identity",
    "renderer",
    "scope",
    "backend",
];

pub(super) fn fields(value: &Value, required: &[&str], extra: &[&str]) -> Result<()> {
    ensure!(
        value
            .as_object()
            .is_some_and(|o| o.len() == required.len() + extra.len()
                && required.iter().chain(extra).all(|key| o.contains_key(*key))),
        "scene_fields"
    );
    Ok(())
}

pub(super) fn scene_id(value: &str) -> Result<()> {
    ensure!(valid_motion_id(value), "scene_identifier");
    Ok(())
}

pub(super) fn id(value: &Value) -> Result<String> {
    let value = value.as_str().ok_or_else(|| anyhow!("scene_identifier"))?;
    scene_id(value)?;
    Ok(value.into())
}

pub(super) fn counter(value: &Value, min: u64) -> Result<u64> {
    value
        .as_u64()
        .filter(|n| (min..=JS_SAFE_MAX).contains(n))
        .ok_or_else(|| anyhow!("scene_counter"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    KinematicV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SceneBackend {
    pub kind: BackendKind,
    pub instance_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneOwner {
    pub identity: CompanionIdentity,
    pub renderer: RendererBinding,
    pub activity_id: String,
    pub backend: SceneBackend,
}

impl SceneOwner {
    pub fn from_wire(value: &Value) -> Result<Self> {
        Self::from_envelope(value, &[])
    }

    /// An operation specifies exactly its additional fields. Unknown root or nested fields
    /// are rejected, including an activity masquerading as part of the strict C1 identity.
    pub fn from_envelope(value: &Value, extra: &[&str]) -> Result<Self> {
        fields(value, OWNER_FIELDS, extra)?;
        ensure!(
            value["protocol_version"].as_str() == Some(SCENE_TASK_VERSION),
            "scene_protocol_version"
        );
        fields(&value["scope"], &["activity_id"], &[])?;
        fields(&value["backend"], &["kind", "instance_id"], &[])?;
        ensure!(
            value["backend"]["kind"].as_str() == Some("kinematic_v1"),
            "scene_backend_unsupported"
        );
        Ok(Self {
            identity: CompanionIdentity::from_wire(&value["expected_identity"])?,
            renderer: RendererBinding::from_wire(&value["renderer"])?,
            activity_id: id(&value["scope"]["activity_id"])?,
            backend: SceneBackend {
                kind: BackendKind::KinematicV1,
                instance_id: id(&value["backend"]["instance_id"])?,
            },
        })
    }

    pub fn validate(&self) -> Result<()> {
        scene_id(&self.activity_id)?;
        scene_id(&self.backend.instance_id)?;
        RendererBinding::from_wire(&json!(self.renderer))?;
        CompanionIdentity::from_wire(&self.identity.as_value())?;
        Ok(())
    }

    pub fn as_value(&self) -> Value {
        json!({"protocol_version":SCENE_TASK_VERSION,"expected_identity":self.identity.as_value(),
            "renderer":self.renderer,"scope":{"activity_id":self.activity_id},"backend":self.backend})
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SceneGoal {
    pub target_entity_id: String,
    pub max_distance: f64,
    pub yaw_tolerance_rad: f64,
    pub wave: bool,
}

impl SceneGoal {
    pub fn from_wire(value: &Value) -> Result<Self> {
        fields(
            value,
            &[
                "target_entity_id",
                "max_distance",
                "yaw_tolerance_rad",
                "wave",
            ],
            &[],
        )?;
        let goal = Self::deserialize(value).map_err(|_| anyhow!("scene_goal"))?;
        goal.validate()?;
        Ok(goal)
    }

    pub fn validate(&self) -> Result<()> {
        scene_id(&self.target_entity_id)?;
        ensure!(
            (0.0..=(X_MAX - X_MIN).hypot(Z_MAX - Z_MIN)).contains(&self.max_distance)
                && (0.0..=PI).contains(&self.yaw_tolerance_rad),
            "scene_goal_bounds"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneTaskIntent {
    pub owner: SceneOwner,
    pub task_id: String,
    pub goal: SceneGoal,
}

impl SceneTaskIntent {
    pub fn from_wire(value: &Value) -> Result<Self> {
        Ok(Self {
            owner: SceneOwner::from_envelope(value, &["task_id", "goal"])?,
            task_id: id(&value["task_id"])?,
            goal: SceneGoal::from_wire(&value["goal"])?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneTaskKey {
    pub owner: SceneOwner,
    pub task_id: String,
}

impl SceneTaskKey {
    pub fn from_wire(value: &Value) -> Result<Self> {
        Ok(Self {
            owner: SceneOwner::from_envelope(value, &["task_id"])?,
            task_id: id(&value["task_id"])?,
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SceneRobot {
    pub x: f64,
    pub z: f64,
    pub yaw_rad: f64,
    pub radius: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Target,
    Obstacle,
    Decoration,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SceneEntity {
    pub entity_id: String,
    pub revision: u64,
    pub kind: EntityKind,
    pub x: f64,
    pub z: f64,
    pub half_x: f64,
    pub half_z: f64,
}

impl SceneEntity {
    fn from_wire(value: &Value) -> Result<Self> {
        fields(
            value,
            &[
                "entity_id",
                "revision",
                "kind",
                "x",
                "z",
                "half_x",
                "half_z",
            ],
            &[],
        )?;
        let number = |key: &str| {
            value[key]
                .as_f64()
                .filter(|n| n.is_finite())
                .ok_or_else(|| anyhow!("scene_entity_bounds"))
        };
        let kind = match value["kind"].as_str() {
            Some("target") => EntityKind::Target,
            Some("obstacle") => EntityKind::Obstacle,
            Some("decoration") => EntityKind::Decoration,
            _ => return Err(anyhow!("scene_entity_kind")),
        };
        Ok(Self {
            entity_id: id(&value["entity_id"])?,
            revision: counter(&value["revision"], 1)?,
            kind,
            x: number("x")?,
            z: number("z")?,
            half_x: number("half_x")?,
            half_z: number("half_z")?,
        })
    }

    pub(super) fn same_geometry(&self, other: &Self) -> bool {
        self.entity_id == other.entity_id
            && self.kind == other.kind
            && self.x == other.x
            && self.z == other.z
            && self.half_x == other.half_x
            && self.half_z == other.half_z
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SceneSnapshot {
    #[serde(skip)]
    pub surface: SceneSurface,
    pub scene_instance_id: String,
    pub layout_revision: u64,
    pub observation_seq: u64,
    pub tick: u64,
    pub robot: SceneRobot,
    pub entities: Vec<SceneEntity>,
}

impl SceneSnapshot {
    pub fn from_wire(value: &Value) -> Result<Self> {
        fields(
            value,
            &[
                "schema_version",
                "scene_instance_id",
                "layout_revision",
                "observation_seq",
                "tick",
                "robot",
                "entities",
            ],
            &[],
        )?;
        let surface = match value["schema_version"].as_str() {
            Some(SCENE_SNAPSHOT_VERSION) => SceneSurface::Legacy,
            Some(ROOM_SNAPSHOT_VERSION) => SceneSurface::ProductRug,
            _ => return Err(anyhow!("scene_snapshot_version")),
        };
        let instances = value["entities"]
            .as_array()
            .filter(|a| a.len() <= MAX_SCENE_ENTITIES)
            .ok_or_else(|| anyhow!("scene_entity_limit"))?;
        fields(&value["robot"], &["x", "z", "yaw_rad", "radius"], &[])?;
        let mut entities: Vec<_> = instances
            .iter()
            .map(SceneEntity::from_wire)
            .collect::<Result<_>>()?;
        entities.sort_by(|a, b| a.entity_id.cmp(&b.entity_id));
        let snapshot = Self {
            surface,
            scene_instance_id: id(&value["scene_instance_id"])?,
            layout_revision: counter(&value["layout_revision"], 1)?,
            observation_seq: counter(&value["observation_seq"], 1)?,
            tick: counter(&value["tick"], 0)?,
            robot: SceneRobot::deserialize(&value["robot"]).map_err(|_| anyhow!("scene_robot"))?,
            entities,
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    pub fn validate(&self) -> Result<()> {
        scene_id(&self.scene_instance_id)?;
        ensure!(
            (1..=JS_SAFE_MAX).contains(&self.layout_revision)
                && (1..=JS_SAFE_MAX).contains(&self.observation_seq)
                && self.tick <= JS_SAFE_MAX,
            "scene_counter"
        );
        ensure!(
            self.entities.len() <= MAX_SCENE_ENTITIES,
            "scene_entity_limit"
        );
        let mut ids = HashSet::with_capacity(self.entities.len());
        let (left, right, back, front) = self.surface.support();
        for entity in &self.entities {
            scene_id(&entity.entity_id)?;
            ensure!(ids.insert(&entity.entity_id), "scene_entity_duplicate");
            ensure!(
                (1..=JS_SAFE_MAX).contains(&entity.revision),
                "scene_counter"
            );
            ensure!(
                entity.x.is_finite()
                    && entity.z.is_finite()
                    && entity.half_x.is_finite()
                    && entity.half_z.is_finite()
                    && entity.half_x > 0.0
                    && entity.half_z > 0.0
                    && entity.x - entity.half_x >= left - EDGE_ROUNDING
                    && entity.x + entity.half_x <= right + EDGE_ROUNDING
                    && entity.z - entity.half_z >= back - EDGE_ROUNDING
                    && entity.z + entity.half_z <= front + EDGE_ROUNDING,
                "scene_entity_bounds"
            );
        }
        let r = &self.robot;
        ensure!(
            r.x.is_finite()
                && r.z.is_finite()
                && (-PI..=PI).contains(&r.yaw_rad)
                && r.radius.is_finite()
                && r.radius > 0.0,
            "scene_robot_bounds"
        );
        validate_scene_pose(self)
    }

    pub fn entity(&self, id: &str) -> Option<&SceneEntity> {
        self.entities.iter().find(|entity| entity.entity_id == id)
    }

    pub fn as_value(&self) -> Value {
        let mut value = json!(self);
        value["schema_version"] = json!(self.surface.version());
        value
    }
}

#[cfg(test)]
#[path = "scene_contract_tests.rs"]
mod tests;
