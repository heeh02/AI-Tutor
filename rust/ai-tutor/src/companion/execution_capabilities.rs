//! What this Core can validate. A registration may declare a smaller subset.
use std::{sync::LazyLock, time::Duration};

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use super::{
    ArmSide, ExecutionRig,
    motion::{
        JOINT_AXES, MAX_AXIS_DEGREES_PER_SECOND, MAX_DURATION_MS, MAX_KEYFRAMES, MAX_TARGETS,
        MIN_DURATION_MS, NAMED_ACTIONS,
    },
    trajectory::START_POSE_FRESHNESS,
};

pub const MOTION_CONTRACT_VERSION: &str = "companion_motion_c1_v1";
pub const MOTION_CONTRACT_V2: &str = "companion_motion_c1_v2";
pub(super) const RIG_ID: &str = "xiaoyu_lite";
const RENDERER_VERSION: &str = "b_renderer_v1";
const V1_REVISION: &str = "1bc9998b301e8b92f8dd75f3c5e967f8395df936";
pub(super) const WAVE_DURATION_MS: u32 = 1_200;
pub(super) const PLANNING_WINDOW: Duration = Duration::from_secs(90);
pub(super) const CANDIDATE_WINDOW: Duration = Duration::from_secs(10);
pub(super) const LEASE: Duration = Duration::from_secs(5);
pub(super) const FRESHNESS: Duration = Duration::from_secs(2);
pub(super) const V2_LEASE_MARGIN_MS: u64 = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MotionContract {
    V1,
    V2,
}

impl MotionContract {
    pub(super) fn parse(name: &str) -> Option<Self> {
        match name {
            MOTION_CONTRACT_VERSION => Some(Self::V1),
            MOTION_CONTRACT_V2 => Some(Self::V2),
            _ => None,
        }
    }

    pub(super) fn wire_name(self) -> &'static str {
        match self {
            Self::V1 => MOTION_CONTRACT_VERSION,
            Self::V2 => MOTION_CONTRACT_V2,
        }
    }

    fn profiles(self) -> &'static [RigProfile] {
        match self {
            Self::V1 => &[RigProfile::WaveStay],
            Self::V2 => &[RigProfile::NamedActions, RigProfile::UpperLimb],
        }
    }

    fn projection(self) -> Value {
        let mut projection = json!({
            "contract_version":self.wire_name(),"renderer_version":RENDERER_VERSION,
            "profiles":self.profiles().iter().map(|profile| profile.projection()).collect::<Vec<_>>(),
            "root_motion":"stay","virtual_only":true,
        });
        match self {
            Self::V1 => {
                projection["default"] = json!(true);
                projection["contract_revision"] = json!(V1_REVISION);
                projection["lease"] = json!({"fixed_ms":LEASE.as_millis()});
                projection["extensions"] = json!([]);
            }
            Self::V2 => {
                projection["default"] = json!(false);
                projection["contract_revision"] = Value::Null;
                projection["release_status"] = json!("implemented_opt_in");
                projection["lease"] = json!({"duration_plus_ms":V2_LEASE_MARGIN_MS});
                projection["extensions"] = json!([{"schema_version":"motion_intent_v1","plan_field":"selection","status":"proposal"}]);
            }
        }
        projection
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RigProfile {
    WaveStay,
    NamedActions,
    UpperLimb,
}

impl RigProfile {
    pub(super) fn wire_name(self) -> &'static str {
        match self {
            Self::WaveStay => "wave_stay_v1",
            Self::NamedActions => "named_actions_v1",
            Self::UpperLimb => "upper_limb_v1",
        }
    }

    pub(super) fn from_name(name: &str) -> Option<Self> {
        [Self::WaveStay, Self::NamedActions, Self::UpperLimb]
            .into_iter()
            .find(|profile| profile.wire_name() == name)
    }

    pub(super) fn contract(self) -> &'static str {
        match self {
            Self::WaveStay => MOTION_CONTRACT_VERSION,
            Self::NamedActions | Self::UpperLimb => MOTION_CONTRACT_V2,
        }
    }

    pub(super) fn named_actions(self) -> &'static [&'static str] {
        match self {
            Self::WaveStay => &["wave"],
            Self::NamedActions | Self::UpperLimb => NAMED_ACTIONS,
        }
    }

    fn projection(self) -> Value {
        let duration = match self {
            Self::WaveStay => [WAVE_DURATION_MS, WAVE_DURATION_MS],
            _ => [MIN_DURATION_MS, MAX_DURATION_MS],
        };
        let local_profile = match self {
            Self::WaveStay => Some("xiaoyu_wave_v1"),
            Self::UpperLimb => Some("xiaoyu_upper_body_v2"),
            // A named-only web implementation can declare its own exact subset.
            Self::NamedActions => None,
        };
        let mut view = json!({"rig_id":RIG_ID,"rig_version":self.wire_name(),
            "local_renderer_profile":local_profile,"named_actions":self.named_actions(),
            "duration_ms_range":duration,"keyframes":null,"named_requires_joint_pose":false});
        if self == Self::UpperLimb {
            let mut limits = serde_json::Map::new();
            for &(joint, axes) in JOINT_AXES {
                if ArmSide::from_joint(joint).is_some() {
                    let axes: serde_json::Map<_, _> = axes
                        .iter()
                        .map(|&(axis, min, max)| (axis.to_owned(), json!([min, max])))
                        .collect();
                    limits.insert(joint.to_owned(), Value::Object(axes));
                }
            }
            view["keyframes"] = json!({"kind":"single_arm_v1","sides":[ArmSide::Left,ArmSide::Right],
                "max_frames":MAX_KEYFRAMES,"max_axis_targets":MAX_TARGETS,
                "max_axis_degrees_per_second":MAX_AXIS_DEGREES_PER_SECOND,"virtual_axis_ranges_deg":limits,
                "start_pose_required":true,"start_pose_window_ms":START_POSE_FRESHNESS.as_millis()});
        }
        view
    }
}

/// A separate, explicitly versioned plan selection. Reading a natural-language instruction
/// cannot prove which renderer action the user selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionIntent {
    Named(&'static str),
    SingleArm(ArmSide),
}

impl MotionIntent {
    pub fn from_wire(value: &Value) -> Result<Self> {
        let fields = value
            .as_object()
            .filter(|fields| fields.len() == 1)
            .ok_or_else(|| anyhow::anyhow!("motion_intent_schema"))?;
        if let Some(name) = fields.get("named") {
            let name = name
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("motion_intent_schema"))?;
            return NAMED_ACTIONS
                .iter()
                .copied()
                .find(|action| *action == name)
                .map(Self::Named)
                .ok_or_else(|| anyhow::anyhow!("motion_intent_unsupported"));
        }
        if let Some(side) = fields.get("single_arm") {
            return match side.as_str() {
                Some("left") => Ok(Self::SingleArm(ArmSide::Left)),
                Some("right") => Ok(Self::SingleArm(ArmSide::Right)),
                Some(_) => bail!("motion_intent_unsupported"),
                None => bail!("motion_intent_schema"),
            };
        }
        bail!("motion_intent_schema")
    }

    pub fn check_rig(self, rig: &ExecutionRig) -> Result<()> {
        ensure!(
            match self {
                Self::Named(action) => rig.named_actions().contains(&action),
                Self::SingleArm(side) => rig.allowed_sides().contains(&side),
            },
            "motion_intent_unsupported"
        );
        Ok(())
    }
}

impl<'de> Deserialize<'de> for MotionIntent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_wire(&Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// Static prompt facts for this registration. The caller may attach its current
/// advisory sample; claim always uses a fresh fact held by the execution kernel.
pub fn planning_contract_for_rig(rig: &ExecutionRig) -> Value {
    let profile = rig.profile();
    if profile == RigProfile::WaveStay {
        return json!({"contract_version":profile.contract(),"action":rig.named_actions()[0],
            "duration_ms":WAVE_DURATION_MS,"root_motion":{"kind":"stay"},"keyframes":[]});
    }
    let registration = rig.as_value();
    json!({"contract_version":profile.contract(),"named_actions":rig.named_actions(),
        "keyframes":registration["keyframes"],"duration_ms_range":[MIN_DURATION_MS,MAX_DURATION_MS],
        "max_axis_degrees_per_second":MAX_AXIS_DEGREES_PER_SECOND,"root_motion":{"kind":"stay"},
        "starting_pose_hint_advisory":true,"starting_pose_max_age_ms":START_POSE_FRESHNESS.as_millis(),
        "starting_pose_source":"browser_renderer_report","revalidate_live_start_on_claim":true})
}

/// Frozen v1 state advertisement, including the contract *document* Git blob.
pub fn legacy_motion_capability() -> Value {
    json!({"available":true,"contract_version":MOTION_CONTRACT_VERSION,
        "contract_revision":V1_REVISION,"renderer_version":RENDERER_VERSION})
}

pub fn motion_execution_capabilities() -> Value {
    static CAPABILITIES: LazyLock<Value> = LazyLock::new(|| {
        json!({"schema_version":"motion_execution_capabilities_v1","default_contract":MOTION_CONTRACT_VERSION,
        "contracts":[MotionContract::V1.projection(), MotionContract::V2.projection()],
        "planning_window_ms":PLANNING_WINDOW.as_millis(),"candidate_window_ms":CANDIDATE_WINDOW.as_millis(),
        "root_observation_max_age_ms":FRESHNESS.as_millis(),"actuator_execution":false})
    });
    CAPABILITIES.clone()
}

#[cfg(test)]
#[path = "execution_capabilities_tests.rs"]
mod tests;
