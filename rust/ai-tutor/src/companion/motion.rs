use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

const MAX_DURATION_MS: u32 = 10_000;
const MAX_KEYFRAMES: usize = 16;
const MAX_TARGETS: usize = 48;
const NAMED_ACTIONS: &[&str] = &["rest", "wave", "nod", "listen", "think"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionCapability {
    None,
    NamedActions,
    Keyframes,
    SpatialPlan,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MotionPlan {
    protocol_version: u8,
    plan_id: String,
    duration_ms: u32,
    #[serde(default)]
    action: Option<String>,
    root_motion: RootMotion,
    #[serde(default)]
    keyframes: Vec<Keyframe>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RootMotion {
    kind: RootMotionKind,
    #[serde(default)]
    target: Option<[f64; 2]>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum RootMotionKind {
    Stay,
    WalkTo,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Keyframe {
    at_ms: u32,
    joints: BTreeMap<String, BTreeMap<String, f64>>,
}

#[derive(Clone, Debug)]
pub struct ValidatedMotionPlan(MotionPlan);

impl MotionPlan {
    pub fn belongs_to(&self, request_id: &str) -> bool {
        self.plan_id == request_id
    }

    pub fn validate(self, capability: MotionCapability) -> Result<ValidatedMotionPlan> {
        ensure!(
            capability != MotionCapability::None,
            "motion_capability_unavailable"
        );
        ensure!(self.protocol_version == 1, "motion_protocol_version");
        ensure!(
            !self.plan_id.is_empty()
                && self.plan_id.len() <= 96
                && self
                    .plan_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte)),
            "motion_plan_id"
        );
        ensure!(
            (100..=MAX_DURATION_MS).contains(&self.duration_ms),
            "motion_duration"
        );
        ensure!(
            self.keyframes.len() <= MAX_KEYFRAMES,
            "motion_keyframe_count"
        );
        ensure!(
            self.action.is_some() != !self.keyframes.is_empty(),
            "motion_action_or_keyframes"
        );
        if let Some(action) = &self.action {
            ensure!(
                NAMED_ACTIONS.contains(&action.as_str()),
                "motion_named_action"
            );
        }
        if capability == MotionCapability::NamedActions {
            ensure!(self.action.is_some(), "motion_named_actions_only");
        }
        match self.root_motion.kind {
            RootMotionKind::Stay => {
                ensure!(self.root_motion.target.is_none(), "motion_stay_target")
            }
            RootMotionKind::WalkTo => {
                ensure!(
                    capability == MotionCapability::SpatialPlan,
                    "motion_spatial_capability"
                );
                let [x, z] = self
                    .root_motion
                    .target
                    .ok_or_else(|| anyhow::anyhow!("motion_walk_target"))?;
                ensure!(x.is_finite() && z.is_finite(), "motion_walk_target_finite");
                ensure!(
                    (-1.25..=1.25).contains(&x) && (-0.25..=1.5).contains(&z),
                    "motion_walk_boundary"
                );
            }
        }
        let mut previous = 0;
        let mut targets = 0;
        for frame in &self.keyframes {
            ensure!(
                frame.at_ms >= previous && frame.at_ms <= self.duration_ms,
                "motion_keyframe_time"
            );
            previous = frame.at_ms;
            for (joint, axes) in &frame.joints {
                for (axis, angle) in axes {
                    let range = joint_axis_range(joint, axis)
                        .ok_or_else(|| anyhow::anyhow!("motion_joint_whitelist"))?;
                    ensure!(
                        angle.is_finite() && range.contains(angle),
                        "motion_joint_limit"
                    );
                    targets += 1;
                }
            }
        }
        ensure!(targets <= MAX_TARGETS, "motion_joint_target_count");
        Ok(ValidatedMotionPlan(self))
    }
}

impl ValidatedMotionPlan {
    pub fn into_value(self) -> Result<Value> {
        Ok(serde_json::to_value(self.0)?)
    }
}

fn joint_axis_range(joint: &str, axis: &str) -> Option<std::ops::RangeInclusive<f64>> {
    let range = match joint {
        "spine" => match axis {
            "pitch" => -15.0..=15.0,
            "yaw" => -20.0..=20.0,
            "roll" => -10.0..=10.0,
            _ => return None,
        },
        "neck" => match axis {
            "pitch" => -25.0..=25.0,
            "yaw" => -45.0..=45.0,
            _ => return None,
        },
        "shoulder_left" | "shoulder_right" => match axis {
            "lift" => -20.0..=110.0,
            "swing" => -60.0..=60.0,
            "twist" => -45.0..=45.0,
            _ => return None,
        },
        "elbow_left" | "elbow_right" if axis == "bend" => 0.0..=125.0,
        "wrist_left" | "wrist_right" => match axis {
            "pitch" => -50.0..=50.0,
            "yaw" => -35.0..=35.0,
            _ => return None,
        },
        "hip_left" | "hip_right" => match axis {
            "pitch" => -40.0..=40.0,
            "roll" => -15.0..=15.0,
            _ => return None,
        },
        "knee_left" | "knee_right" if axis == "bend" => 0.0..=85.0,
        "ankle_left" | "ankle_right" if axis == "pitch" => -25.0..=25.0,
        "hand_left" | "hand_right" if axis == "curl" => -10.0..=90.0,
        _ => return None,
    };
    Some(range)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plan() -> MotionPlan {
        serde_json::from_value(json!({
            "protocol_version":1,"plan_id":"plan:a","duration_ms":1200,
            "action":"wave","root_motion":{"kind":"stay"},"keyframes":[]
        }))
        .unwrap()
    }

    #[test]
    fn named_actions_and_keyframes_have_separate_capability_gates() {
        let value = plan()
            .validate(MotionCapability::NamedActions)
            .unwrap()
            .into_value()
            .unwrap();
        assert_eq!(value["action"], "wave");
        assert!(plan().validate(MotionCapability::None).is_err());
        let mut keyframe = serde_json::to_value(plan()).unwrap();
        keyframe["action"] = Value::Null;
        keyframe["keyframes"] = json!([{"at_ms":0,"joints":{"neck":{"yaw":15}}},
            {"at_ms":1200,"joints":{"neck":{"yaw":0}}}]);
        let keyframe: MotionPlan = serde_json::from_value(keyframe).unwrap();
        assert!(
            keyframe
                .clone()
                .validate(MotionCapability::NamedActions)
                .is_err()
        );
        assert!(keyframe.validate(MotionCapability::Keyframes).is_ok());
    }

    #[test]
    fn joint_names_axes_times_and_limits_fail_closed() {
        for (joint, axis, angle) in [
            ("neck", "yaw", 46.0),
            ("neck", "roll", 0.0),
            ("root", "yaw", 0.0),
            ("knee_left", "bend", -1.0),
        ] {
            let mut value = serde_json::to_value(plan()).unwrap();
            value["action"] = Value::Null;
            value["keyframes"] = json!([{"at_ms":100,"joints":{joint:{axis:angle}}}]);
            let candidate: MotionPlan = serde_json::from_value(value).unwrap();
            assert!(candidate.validate(MotionCapability::Keyframes).is_err());
        }
        let mut value = serde_json::to_value(plan()).unwrap();
        value["action"] = Value::Null;
        value["keyframes"] = json!([{"at_ms":900,"joints":{}},{"at_ms":100,"joints":{}}]);
        assert!(
            serde_json::from_value::<MotionPlan>(value)
                .unwrap()
                .validate(MotionCapability::Keyframes)
                .is_err()
        );
        value = serde_json::to_value(plan()).unwrap();
        value["unexpected"] = json!("device_command");
        assert!(serde_json::from_value::<MotionPlan>(value).is_err());
    }

    #[test]
    fn navigation_requires_spatial_capability_and_stays_inside_the_virtual_room() {
        let mut value = serde_json::to_value(plan()).unwrap();
        value["root_motion"] = json!({"kind":"walk_to","target":[0.5,0.8]});
        let candidate: MotionPlan = serde_json::from_value(value.clone()).unwrap();
        assert!(
            candidate
                .clone()
                .validate(MotionCapability::Keyframes)
                .is_err()
        );
        assert!(candidate.validate(MotionCapability::SpatialPlan).is_ok());
        value["root_motion"]["target"] = json!([2.0, 0.8]);
        assert!(
            serde_json::from_value::<MotionPlan>(value)
                .unwrap()
                .validate(MotionCapability::SpatialPlan)
                .is_err()
        );
    }
}
