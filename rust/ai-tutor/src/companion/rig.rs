//! Versioned capabilities declared by an individual virtual renderer mount.
use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    MOTION_CONTRACT_V2, MOTION_CONTRACT_VERSION,
    execution_capabilities::{RIG_ID, RigProfile},
    motion_compiler::{CompiledMotion, MotionRejection, compile_candidate},
};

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
        let named_actions =
            declared_subset(&rig["named_actions"], profile.named_actions(), |name| name)?;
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

    pub(super) fn profile(&self) -> RigProfile {
        self.profile
    }

    pub fn compile_candidate(&self, plan: &Value) -> Result<CompiledMotion, MotionRejection> {
        compile_candidate(plan, self)
    }

    /// Preserve the C1 public error while retaining its bounded diagnostic for the host.
    pub fn validates_candidate(&self, plan: &Value) -> Result<()> {
        self.compile_candidate(plan)
            .map(|_| ())
            .map_err(|error| anyhow::Error::new(error).context("motion_candidate_unsupported"))
    }
}

#[cfg(test)]
#[path = "rig_tests.rs"]
mod tests;
