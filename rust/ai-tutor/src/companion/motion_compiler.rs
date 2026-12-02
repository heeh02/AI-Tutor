//! Compile a canonical, server-held plan against this mount's registered virtual rig.
//! Model schema validation also serves planning-only callers, which cannot acquire a grant.
use std::{error::Error, fmt};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    ArmSide, ExecutionRig, MotionCapability, MotionPlan, ValidatedMotionPlan,
    execution_capabilities::{MotionIntent, RigProfile, WAVE_DURATION_MS},
    motion::{JOINT_AXES, MAX_KEYFRAMES, MAX_TARGETS, joint_axis_range},
};

/// All locations are zero-based. Joint and axis names come exclusively from the
/// host schema; an unknown or oversized model-supplied key never enters telemetry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MotionRejection {
    pub code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segment_index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joint: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub axis: Option<&'static str>,
}

impl MotionRejection {
    pub(super) fn new(code: &'static str) -> Self {
        Self {
            code,
            segment_index: None,
            frame_index: None,
            joint: None,
            axis: None,
        }
    }

    pub(super) fn at(
        code: &'static str,
        index: usize,
        joint: Option<&str>,
        axis: Option<&str>,
    ) -> Self {
        let known_joint = JOINT_AXES.iter().find(|(name, _)| Some(*name) == joint);
        let known_axis = JOINT_AXES
            .iter()
            .flat_map(|(_, axes)| axes.iter())
            .find(|(name, _, _)| Some(*name) == axis);
        Self {
            frame_index: Some(index),
            joint: known_joint.map(|(name, _)| *name),
            axis: known_axis.map(|(name, _, _)| *name),
            ..Self::new(code)
        }
    }

    pub(super) fn in_segment(mut self, index: usize) -> Self {
        self.segment_index = Some(index);
        self
    }
}

impl fmt::Display for MotionRejection {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(self.code)
    }
}

impl Error for MotionRejection {}

#[derive(Clone, Debug)]
pub struct CompiledMotion {
    pub(super) plan: ValidatedMotionPlan,
    intent: MotionIntent,
}

impl CompiledMotion {
    pub fn intent(&self) -> MotionIntent {
        self.intent
    }

    pub fn into_value(self) -> anyhow::Result<Value> {
        self.plan.into_value()
    }
}

/// Admit canonical candidates only. Legacy planner responses may omit action or
/// keyframes, but the trusted router fills these fields before reaching this boundary.
pub(super) fn compile_candidate(
    plan: &Value,
    rig: &ExecutionRig,
) -> Result<CompiledMotion, MotionRejection> {
    const FIELDS: [&str; 6] = [
        "protocol_version",
        "plan_id",
        "duration_ms",
        "root_motion",
        "action",
        "keyframes",
    ];
    if !plan.as_object().is_some_and(|object| {
        object.len() == FIELDS.len() && FIELDS.iter().all(|field| object.contains_key(*field))
    }) {
        return Err(MotionRejection::new("motion_candidate_schema"));
    }
    let frames = plan["keyframes"]
        .as_array()
        .ok_or_else(|| MotionRejection::new("motion_candidate_schema"))?;
    match &plan["action"] {
        Value::String(name) if frames.is_empty() => {
            let action = rig
                .named_actions()
                .iter()
                .copied()
                .find(|known| *known == name)
                .ok_or_else(|| MotionRejection::new("motion_named_action_unsupported"))?;
            if rig.profile() == RigProfile::WaveStay && plan["duration_ms"] != WAVE_DURATION_MS {
                return Err(MotionRejection::new("motion_duration"));
            }
            let candidate = MotionPlan::deserialize(plan)
                .map_err(|_| MotionRejection::new("motion_candidate_schema"))?;
            Ok(CompiledMotion {
                plan: candidate.validate_detailed(MotionCapability::NamedActions)?,
                intent: MotionIntent::Named(action),
            })
        }
        Value::Null if !frames.is_empty() => {
            let (plan, side) = compile_arm(plan, rig.allowed_sides())?;
            Ok(CompiledMotion {
                plan,
                intent: MotionIntent::SingleArm(side),
            })
        }
        _ => Err(MotionRejection::new("motion_action_or_keyframes")),
    }
}

/// Check the frame/target budgets on borrowed data before decoding owned maps.
/// Target order, numeric ranges and speed then pass through the same host validator as named plans.
pub(super) fn compile_arm(
    plan: &Value,
    allowed_sides: &[ArmSide],
) -> Result<(ValidatedMotionPlan, ArmSide), MotionRejection> {
    let frames = plan["keyframes"]
        .as_array()
        .ok_or_else(|| MotionRejection::new("motion_arm_plan"))?;
    if frames.len() > MAX_KEYFRAMES {
        return Err(MotionRejection::new("motion_keyframe_count"));
    }
    let mut first_joint: Option<(ArmSide, usize, &str)> = None;
    let mut targets = 0;
    for (index, frame) in frames.iter().enumerate() {
        let error = |code, joint, axis| MotionRejection::at(code, index, joint, axis);
        if !frame
            .as_object()
            .is_some_and(|f| f.len() == 2 && f.contains_key("at_ms") && f.contains_key("joints"))
        {
            return Err(error("motion_arm_plan", None, None));
        }
        let joints = frame["joints"]
            .as_object()
            .ok_or_else(|| error("motion_arm_plan", None, None))?;
        if joints.is_empty() {
            return Err(error("motion_empty_keyframe", None, None));
        }
        for (joint, axes) in joints {
            let current = ArmSide::from_joint(joint)
                .ok_or_else(|| error("motion_arm_joint", Some(joint), None))?;
            if first_joint.is_some_and(|(side, _, _)| side != current) {
                return Err(error("motion_arm_mixed_sides", Some(joint), None));
            }
            first_joint.get_or_insert((current, index, joint));
            let axes = axes
                .as_object()
                .ok_or_else(|| error("motion_arm_plan", Some(joint), None))?;
            if axes.is_empty() {
                return Err(error("motion_empty_joint", Some(joint), None));
            }
            if axes.len() > MAX_TARGETS - targets {
                return Err(error("motion_joint_target_count", Some(joint), None));
            }
            for (axis, value) in axes {
                if joint_axis_range(joint, axis).is_none() {
                    return Err(error("motion_joint_whitelist", Some(joint), Some(axis)));
                }
                if !value.is_number() {
                    return Err(error("motion_arm_plan", Some(joint), Some(axis)));
                }
            }
            targets += axes.len();
        }
    }
    let (side, index, joint) =
        first_joint.ok_or_else(|| MotionRejection::new("motion_arm_keyframes_required"))?;
    if !allowed_sides.contains(&side) {
        return Err(MotionRejection::at(
            "motion_arm_side_unsupported",
            index,
            Some(joint),
            None,
        ));
    }
    let candidate =
        MotionPlan::deserialize(plan).map_err(|_| MotionRejection::new("motion_arm_plan"))?;
    Ok((
        candidate.validate_detailed(MotionCapability::Keyframes)?,
        side,
    ))
}

#[cfg(test)]
#[path = "motion_compiler_tests.rs"]
mod tests;
