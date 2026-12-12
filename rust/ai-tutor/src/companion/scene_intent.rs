//! One bounded teaching selection. Registration, source lookup, D's acceptance and
//! step leases belong to their existing owners; parsing a proposal performs no I/O.
use anyhow::{Result, anyhow, bail, ensure};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::scene_contract::{
    EntityKind, SceneEntity, SceneGoal, SceneOwner, SceneSnapshot, SceneSurface, SceneTaskIntent,
    counter, fields, id,
};
use super::scene_task::{MAX_SCENE_REPLANS, MAX_SCENE_STEPS, SCENE_TASK_LIFETIME};

pub const SCENE_PROPOSAL_VERSION: &str = "companion_scene_proposal_v1";
pub const ACTIVITY_SCENE_INTENT_VERSION: &str = "companion_activity_scene_intent_v1";

/// References an existing accepted input. The host must verify it in the live Store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SceneIntentSource {
    pub client_submission_id: String,
    pub original_generation: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SceneIntentBudget {
    pub max_steps: usize,
    pub max_replans: usize,
    pub timeout_ms: u64,
}

impl SceneIntentBudget {
    fn from_wire(value: &Value) -> Result<Self> {
        fields(value, &["max_steps", "max_replans", "timeout_ms"], &[])?;
        let bounded = |key: &str, min, max| {
            value[key]
                .as_u64()
                .filter(|n| (min..=max).contains(n))
                .ok_or_else(|| anyhow!("scene_intent_budget"))
        };
        Ok(Self {
            max_steps: bounded("max_steps", 1, MAX_SCENE_STEPS as u64)? as usize,
            max_replans: bounded("max_replans", 0, MAX_SCENE_REPLANS as u64)? as usize,
            timeout_ms: bounded("timeout_ms", 1, SCENE_TASK_LIFETIME.as_millis() as u64)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum SceneTargetSelector {
    EntityId(String),
    OnlyTarget(bool),
}

impl SceneTargetSelector {
    fn from_wire(value: &Value) -> Result<Self> {
        if value.get("only_target").is_some() {
            fields(value, &["only_target"], &[])?;
            ensure!(value["only_target"] == true, "scene_intent_target");
            Ok(Self::OnlyTarget(true))
        } else {
            fields(value, &["entity_id"], &[])?;
            Ok(Self::EntityId(id(&value["entity_id"])?))
        }
    }

    fn resolve<'a>(&self, snapshot: &'a SceneSnapshot) -> Result<&'a SceneEntity> {
        match self {
            Self::EntityId(id) => snapshot
                .entity(id)
                .filter(|entity| entity.kind == EntityKind::Target)
                .ok_or_else(|| anyhow!("scene_target_missing")),
            Self::OnlyTarget(_) => {
                let mut targets = snapshot
                    .entities
                    .iter()
                    .filter(|e| e.kind == EntityKind::Target);
                let target = targets
                    .next()
                    .ok_or_else(|| anyhow!("scene_target_missing"))?;
                ensure!(targets.next().is_none(), "scene_target_ambiguous");
                Ok(target)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum SceneSelection {
    ApproachFace,
    ApproachFaceWave,
}

/// C can parse the model's read-only choice without constructing a SceneTaskIntent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SceneProposal {
    schema_version: &'static str,
    skill: SceneSelection,
    target: SceneTargetSelector,
    budget: SceneIntentBudget,
}

impl SceneProposal {
    pub fn from_wire(value: &Value) -> Result<Self> {
        fields(value, &["schema_version", "skill", "target", "budget"], &[])?;
        ensure!(
            value["schema_version"] == SCENE_PROPOSAL_VERSION,
            "scene_intent_version"
        );
        let skill = match value["skill"].as_str() {
            Some("approach_face") => SceneSelection::ApproachFace,
            Some("approach_face_wave") => SceneSelection::ApproachFaceWave,
            _ => bail!("scene_intent_skill"),
        };
        Ok(Self {
            schema_version: SCENE_PROPOSAL_VERSION,
            skill,
            target: SceneTargetSelector::from_wire(&value["target"])?,
            budget: SceneIntentBudget::from_wire(&value["budget"])?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct ExpectedTarget {
    entity_id: String,
    revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivitySceneCreate {
    pub owner: SceneOwner,
    pub opportunity_id: String,
    pub source: SceneIntentSource,
    expected_target: ExpectedTarget,
    proposal: SceneProposal,
}

impl ActivitySceneCreate {
    pub fn from_wire(value: &Value) -> Result<Self> {
        let owner = SceneOwner::from_envelope(value, &["activity_intent"])?;
        let intent = &value["activity_intent"];
        fields(
            intent,
            &[
                "schema_version",
                "opportunity_id",
                "source",
                "expected_target",
                "proposal",
            ],
            &[],
        )?;
        ensure!(
            intent["schema_version"] == ACTIVITY_SCENE_INTENT_VERSION,
            "scene_intent_version"
        );
        let source = &intent["source"];
        fields(
            source,
            &["client_submission_id", "original_generation"],
            &[],
        )?;
        let target = &intent["expected_target"];
        fields(target, &["entity_id", "revision"], &[])?;
        Ok(Self {
            owner,
            opportunity_id: id(&intent["opportunity_id"])?,
            source: SceneIntentSource {
                client_submission_id: id(&source["client_submission_id"])?,
                original_generation: counter(&source["original_generation"], 0)? as i64,
            },
            expected_target: ExpectedTarget {
                entity_id: id(&target["entity_id"])?,
                revision: counter(&target["revision"], 1)?,
            },
            proposal: SceneProposal::from_wire(&intent["proposal"])?,
        })
    }

    pub fn task_id(&self) -> String {
        Self::task_id_for_opportunity(&self.opportunity_id)
    }

    pub(crate) fn task_id_for_opportunity(opportunity_id: &str) -> String {
        format!("activity-{:x}", Sha256::digest(opportunity_id.as_bytes()))
    }

    /// Only A computes this digest. Typed field order is fixed and JSON object key order
    /// from B, current coordinates, observation sequence, and remaining lease are irrelevant.
    pub fn content_digest(&self) -> String {
        let content = (
            ACTIVITY_SCENE_INTENT_VERSION,
            SCENE_PROPOSAL_VERSION,
            &self.opportunity_id,
            &self.source,
            &self.expected_target,
            &self.proposal,
        );
        let canonical =
            serde_json::to_vec(&content).expect("bounded IDs, enums and integers serialize");
        format!("{:x}", Sha256::digest(canonical))
    }

    pub fn requires_wave(&self) -> bool {
        self.proposal.skill == SceneSelection::ApproachFaceWave
    }

    pub fn budget(&self) -> SceneIntentBudget {
        self.proposal.budget
    }

    /// Call once at first admission using the current owner's fresh, accepted observation.
    /// Replays of that opportunity are handled by the existing task registry at the original budget.
    pub fn resolve(&self, snapshot: &SceneSnapshot) -> Result<SceneTaskIntent> {
        ensure!(
            snapshot.surface == SceneSurface::ProductRug,
            "scene_intent_surface"
        );
        ensure!(
            snapshot.scene_instance_id == self.owner.backend.instance_id,
            "scene_backend_mismatch"
        );
        snapshot.validate()?;
        let target = self.proposal.target.resolve(snapshot)?;
        ensure!(
            target.entity_id == self.expected_target.entity_id,
            "scene_target_changed"
        );
        ensure!(
            target.revision == self.expected_target.revision,
            "scene_target_revision"
        );
        let goal = SceneGoal {
            target_entity_id: target.entity_id.clone(),
            max_distance: snapshot.robot.radius + 0.12,
            yaw_tolerance_rad: 0.08,
            wave: self.requires_wave(),
        };
        goal.validate()?;
        Ok(SceneTaskIntent {
            owner: self.owner.clone(),
            task_id: self.task_id(),
            goal,
        })
    }
}

#[cfg(test)]
#[path = "scene_intent_tests.rs"]
mod tests;
