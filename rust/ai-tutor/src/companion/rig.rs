//! Versioned capabilities declared by an individual virtual renderer mount.
use anyhow::{Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    MOTION_CONTRACT_V2, MOTION_CONTRACT_VERSION, MotionCapability, MotionPlan,
    trajectory::validate_arm_plan,
};

const RIG_ID: &str = "xiaoyu_lite";
const NAMED_ACTIONS: [&str; 5] = ["rest", "wave", "nod", "listen", "think"];

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ArmSide {
    Left,
    Right,
}

impl ArmSide {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    pub fn from_joint(joint: &str) -> Option<Self> {
        match joint {
            "shoulder_left" | "elbow_left" | "wrist_left" => Some(Self::Left),
            "shoulder_right" | "elbow_right" | "wrist_right" => Some(Self::Right),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RigProfile {
    WaveStay,
    NamedActions,
    UpperLimb,
}

impl RigProfile {
    fn wire_name(self) -> &'static str {
        match self {
            Self::WaveStay => "wave_stay_v1",
            Self::NamedActions => "named_actions_v1",
            Self::UpperLimb => "upper_limb_v1",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [Self::WaveStay, Self::NamedActions, Self::UpperLimb]
            .into_iter()
            .find(|profile| profile.wire_name() == name)
    }

    fn contract(self) -> &'static str {
        match self {
            Self::WaveStay => MOTION_CONTRACT_VERSION,
            Self::NamedActions | Self::UpperLimb => MOTION_CONTRACT_V2,
        }
    }
}

/// Keep the protocol order so a re-registration with equivalent sets compares equal.
fn declared_subset<T: Copy>(
    value: &Value,
    allowed: &[T],
    wire_name: impl Fn(T) -> &'static str,
) -> Result<Vec<T>> {
    let declared = value
        .as_array()
        .filter(|items| items.len() <= allowed.len())
        .ok_or_else(|| anyhow!("motion_renderer_rig"))?;
    let selected: Vec<_> = allowed
        .iter()
        .copied()
        .filter(|item| declared.iter().any(|v| v == wire_name(*item)))
        .collect();
    // Each requested item must match a distinct allowed capability.
    ensure!(selected.len() == declared.len(), "motion_renderer_rig");
    Ok(selected)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutionRig {
    profile: RigProfile,
    named_actions: Vec<&'static str>,
    sides: Vec<ArmSide>,
}

impl ExecutionRig {
    pub fn contract_for_rig_version(rig_version: &str) -> Option<&'static str> {
        RigProfile::from_name(rig_version).map(RigProfile::contract)
    }

    pub fn from_wire(contract_version: &str, rig: &Value) -> Result<Self> {
        ensure!(
            matches!(
                contract_version,
                MOTION_CONTRACT_VERSION | MOTION_CONTRACT_V2
            ),
            "motion_contract_version"
        );
        let profile = rig["rig_version"]
            .as_str()
            .and_then(RigProfile::from_name)
            .ok_or_else(|| anyhow!("motion_renderer_rig"))?;
        let upper_limb = profile == RigProfile::UpperLimb;
        // Each required key is also validated below, so an unknown key cannot replace one.
        ensure!(
            profile.contract() == contract_version
                && rig["rig_id"] == RIG_ID
                && rig
                    .as_object()
                    .is_some_and(|m| m.len() == if upper_limb { 4 } else { 3 }),
            "motion_renderer_rig"
        );
        let named_actions = declared_subset(&rig["named_actions"], &NAMED_ACTIONS, |name| name)?;
        if profile == RigProfile::WaveStay {
            ensure!(named_actions == ["wave"], "motion_renderer_rig");
        }
        let sides = if upper_limb {
            let keyframes = &rig["keyframes"];
            ensure!(
                keyframes.as_object().is_some_and(|m| m.len() == 2)
                    && keyframes["kind"] == "single_arm_v1",
                "motion_renderer_rig"
            );
            let sides = declared_subset(
                &keyframes["sides"],
                &[ArmSide::Left, ArmSide::Right],
                ArmSide::as_str,
            )?;
            ensure!(!sides.is_empty(), "motion_renderer_rig");
            sides
        } else {
            ensure!(!named_actions.is_empty(), "motion_renderer_rig");
            Vec::new()
        };
        Ok(Self {
            profile,
            named_actions,
            sides,
        })
    }

    pub fn as_value(&self) -> Value {
        let mut rig = json!({
            "rig_id":RIG_ID, "rig_version":self.rig_version(), "named_actions":self.named_actions
        });
        if self.supports_keyframes() {
            rig["keyframes"] = json!({"kind":"single_arm_v1", "sides":self.sides});
        }
        rig
    }

    pub fn rig_version(&self) -> &'static str {
        self.profile.wire_name()
    }

    pub fn named_actions(&self) -> &[&'static str] {
        &self.named_actions
    }

    pub fn allowed_sides(&self) -> &[ArmSide] {
        &self.sides
    }

    pub fn supports_keyframes(&self) -> bool {
        !self.sides.is_empty()
    }

    /// Admit only a router-normalized plan supported by this mount. The kernel checks its request ID.
    pub fn validates_candidate(&self, plan: &Value) -> Result<()> {
        let unsupported = || anyhow!("motion_candidate_unsupported");
        ensure!(
            plan.as_object().is_some_and(|m| m.len() == 6),
            "motion_candidate_unsupported"
        );
        let frames = plan["keyframes"].as_array().ok_or_else(unsupported)?;
        match plan.get("action") {
            Some(Value::String(action)) if frames.is_empty() => {
                ensure!(
                    self.named_actions.contains(&action.as_str())
                        && (self.profile != RigProfile::WaveStay || plan["duration_ms"] == 1200),
                    "motion_candidate_unsupported"
                );
                let candidate = MotionPlan::deserialize(plan).map_err(|_| unsupported())?;
                candidate
                    .validate(MotionCapability::NamedActions)
                    .map_err(|_| unsupported())?;
            }
            Some(Value::Null) if !frames.is_empty() && self.supports_keyframes() => {
                validate_arm_plan(plan, &self.sides).map_err(|_| unsupported())?;
            }
            _ => bail!("motion_candidate_unsupported"),
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "rig_tests.rs"]
mod tests;
