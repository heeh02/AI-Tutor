use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::Value;
use std::{collections::BTreeMap, fmt, marker::PhantomData};

// Version of the host's planning limits, independent of any mounted browser rig.
pub(super) const LITE_RIG_VERSION: &str = "lite_motion_v1";
pub(super) const MAX_AXIS_DEGREES_PER_SECOND: f64 = 120.0;
const MAX_DURATION_MS: u32 = 10_000;
pub(super) const MAX_KEYFRAMES: usize = 16;
pub(super) const MAX_TARGETS: usize = 48;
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

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum RootMotionKind {
    Stay,
    WalkTo,
}

impl<'de> Deserialize<'de> for RootMotionKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // A unit enum's derived decoder also accepts {"stay":null}. The wire
        // protocol requires the documented string, without silent normalization.
        match String::deserialize(deserializer)?.as_str() {
            "stay" => Ok(Self::Stay),
            "walk_to" => Ok(Self::WalkTo),
            other => Err(de::Error::unknown_variant(other, &["stay", "walk_to"])),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Keyframe {
    at_ms: u32,
    joints: TargetMap<TargetMap<f64>>,
}

// serde's standard BTreeMap accepts repeated JSON keys with last-write-wins semantics.
// A joint or axis in a keyframe must identify exactly one target.
#[derive(Clone, Debug, Serialize)]
#[serde(transparent)]
struct TargetMap<T>(BTreeMap<String, T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for TargetMap<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Targets<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> de::Visitor<'de> for Targets<T> {
            type Value = TargetMap<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object with distinct motion target names")
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut targets = BTreeMap::new();
                while let Some(key) = map.next_key::<String>()? {
                    if targets.contains_key(&key) || targets.len() >= MAX_TARGETS {
                        return Err(de::Error::custom("duplicate or excessive motion targets"));
                    }
                    targets.insert(key, map.next_value()?);
                }
                Ok(TargetMap(targets))
            }
        }
        deserializer.deserialize_map(Targets(PhantomData))
    }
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
        let mut previous_time = None;
        let mut previous_targets = BTreeMap::new();
        let mut targets = 0;
        for frame in &self.keyframes {
            ensure!(
                previous_time.is_none_or(|previous| frame.at_ms > previous)
                    && frame.at_ms <= self.duration_ms,
                "motion_keyframe_time"
            );
            previous_time = Some(frame.at_ms);
            ensure!(!frame.joints.0.is_empty(), "motion_empty_keyframe");
            for (joint, axes) in &frame.joints.0 {
                ensure!(!axes.0.is_empty(), "motion_empty_joint");
                for (axis, angle) in &axes.0 {
                    let range = joint_axis_range(joint, axis)
                        .ok_or_else(|| anyhow::anyhow!("motion_joint_whitelist"))?;
                    ensure!(
                        angle.is_finite() && range.contains(angle),
                        "motion_joint_limit"
                    );
                    // Sparse plans can skip an axis for several frames. Only the renderer
                    // knows its live starting angle; validate each pair of declared targets.
                    if let Some((at, previous_angle)) = previous_targets
                        .insert((joint.as_str(), axis.as_str()), (frame.at_ms, *angle))
                    {
                        let seconds = f64::from(frame.at_ms - at) / 1000.0;
                        ensure!(
                            (angle - previous_angle).abs() <= MAX_AXIS_DEGREES_PER_SECOND * seconds,
                            "motion_joint_speed"
                        );
                    }
                    targets += 1;
                }
            }
        }
        ensure!(targets <= MAX_TARGETS, "motion_joint_target_count");
        Ok(ValidatedMotionPlan(self))
    }
}

impl ValidatedMotionPlan {
    pub(super) fn keyframe_targets(&self) -> impl Iterator<Item = (u32, &str, &str, f64)> {
        self.0.keyframes.iter().flat_map(|frame| {
            frame.joints.0.iter().flat_map(move |(joint, axes)| {
                axes.0
                    .iter()
                    .map(move |(axis, angle)| (frame.at_ms, joint.as_str(), axis.as_str(), *angle))
            })
        })
    }

    pub fn into_value(self) -> Result<Value> {
        Ok(serde_json::to_value(self.0)?)
    }
}

pub(super) fn joint_axis_range(joint: &str, axis: &str) -> Option<std::ops::RangeInclusive<f64>> {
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

    #[test]
    fn frames_require_distinct_times_and_at_least_one_target_per_joint() {
        let frame = json!({"at_ms":0,"joints":{"neck":{"yaw":0}}});
        for frames in [
            json!([{"at_ms":0,"joints":{}}]),
            json!([{"at_ms":0,"joints":{"neck":{}}}]),
            json!([{"at_ms":0,"joints":{"unregistered":{},"neck":{"yaw":0}}}]),
            json!([frame, frame]),
            json!([{"at_ms":1100,"joints":{"neck":{"yaw":1}}},frame]),
        ] {
            let mut value = serde_json::to_value(plan()).unwrap();
            value["action"] = Value::Null;
            value["keyframes"] = frames;
            assert!(
                serde_json::from_value::<MotionPlan>(value)
                    .unwrap()
                    .validate(MotionCapability::Keyframes)
                    .is_err()
            );
        }
    }

    #[test]
    fn speed_is_bounded_between_targets_of_the_same_axis_in_sparse_plans() {
        let mut value = serde_json::to_value(plan()).unwrap();
        value["action"] = Value::Null;
        value["keyframes"] = json!([
            {"at_ms":0,"joints":{"neck":{"yaw":-45}}},
            {"at_ms":500,"joints":{"wrist_right":{"pitch":10}}},
            {"at_ms":750,"joints":{"neck":{"yaw":45}}}
        ]);
        assert!(
            serde_json::from_value::<MotionPlan>(value.clone())
                .unwrap()
                .validate(MotionCapability::Keyframes)
                .is_ok()
        );
        value["keyframes"][2]["at_ms"] = json!(749);
        let error = serde_json::from_value::<MotionPlan>(value)
            .unwrap()
            .validate(MotionCapability::Keyframes)
            .unwrap_err();
        assert_eq!(error.to_string(), "motion_joint_speed");
    }

    #[test]
    fn repeated_json_joint_or_axis_keys_cannot_shadow_prior_targets() {
        for joints in [
            r#"{"neck":{"yaw":90},"neck":{"yaw":0}}"#,
            r#"{"neck":{"yaw":90,"yaw":0}}"#,
        ] {
            let raw = format!(
                r#"{{"protocol_version":1,"plan_id":"a","duration_ms":1000,"root_motion":{{"kind":"stay"}},"keyframes":[{{"at_ms":0,"joints":{joints}}}]}}"#
            );
            assert!(serde_json::from_str::<MotionPlan>(&raw).is_err());
        }
    }

    #[test]
    fn root_motion_kind_requires_the_wire_string_representation() {
        let mut value = serde_json::to_value(plan()).unwrap();
        assert!(serde_json::from_value::<MotionPlan>(value.clone()).is_ok());
        for invalid in [
            json!({"stay":null}),
            json!({"walk_to":null}),
            Value::Null,
            json!(1),
        ] {
            value["root_motion"]["kind"] = invalid;
            assert!(serde_json::from_value::<MotionPlan>(value.clone()).is_err());
        }
    }
}
