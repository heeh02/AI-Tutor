//! C1 virtual single-arm trajectories. Static model validation covers successive
//! targets; authorization also needs a fresh, owned starting angle for each axis.
use std::{
    collections::{BTreeMap, btree_map::Entry},
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow, bail, ensure};
use serde::Serialize;
use serde_json::Value;

use super::{
    CompanionIdentity, RendererBinding,
    motion::{axis_reachable, joint_axis_range},
    motion_compiler::{MotionRejection, compile_arm},
    rig::{ArmSide, ExecutionRig},
};

const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
pub const START_POSE_FRESHNESS: Duration = Duration::from_millis(250);

/// Windows may tolerate a small reversed Instant in checked_duration_since.
/// A Core sample from the future has no age, even at a one-nanosecond offset.
pub(super) fn observed_age(now: Instant, received: Instant) -> Option<Duration> {
    (received <= now).then(|| now.duration_since(received))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum JointOwner {
    Motion,
    Speech,
    Idle,
    Attention,
    User,
}

impl JointOwner {
    fn from_wire(value: &Value) -> Result<Self> {
        match value.as_str() {
            Some("motion") => Ok(Self::Motion),
            Some("speech") => Ok(Self::Speech),
            Some("idle") => Ok(Self::Idle),
            Some("attention") => Ok(Self::Attention),
            Some("user") => Ok(Self::User),
            _ => bail!("motion_joint_pose_owner"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct ReportedJoint {
    owner: JointOwner,
    axes: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReportedJointPose {
    ownership_epoch: u64,
    joints: BTreeMap<String, ReportedJoint>,
}

fn exact_fields(value: &Value, first: &str, second: &str) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == 2 && object.contains_key(first) && object.contains_key(second)
    })
}

fn positive_sequence(value: u64) -> bool {
    (1..=MAX_SAFE_INTEGER).contains(&value)
}

fn observation_angle(joint: &str, axis: &str, angle: Option<f64>) -> Result<f64> {
    let limit = joint_axis_range(joint, axis).ok_or_else(|| anyhow!("motion_joint_pose_axis"))?;
    angle
        .filter(|degrees| degrees.is_finite() && limit.contains(degrees))
        .ok_or_else(|| anyhow!("motion_joint_pose_angle"))
}

impl ReportedJointPose {
    /// Parse the renderer's joint-to-owner table and reported angles. The enclosing
    /// accepted observation supplies the mount, sequence and Core receipt time.
    pub fn from_wire(value: &Value) -> Result<Self> {
        ensure!(
            exact_fields(value, "ownership_epoch", "joints"),
            "motion_joint_pose_schema"
        );
        let ownership_epoch = value["ownership_epoch"]
            .as_u64()
            .filter(|n| positive_sequence(*n))
            .ok_or_else(|| anyhow!("motion_joint_pose_epoch"))?;
        let reported = value["joints"]
            .as_object()
            .filter(|table| (1..=6).contains(&table.len()))
            .ok_or_else(|| anyhow!("motion_joint_pose_schema"))?;
        let mut joints = BTreeMap::new();
        for (name, data) in reported {
            ensure!(
                ArmSide::from_joint(name).is_some(),
                "motion_joint_pose_joint"
            );
            ensure!(
                exact_fields(data, "owner", "axes"),
                "motion_joint_pose_schema"
            );
            let owner = JointOwner::from_wire(&data["owner"])?;
            let reported_axes = data["axes"]
                .as_object()
                .filter(|axes| (1..=3).contains(&axes.len()))
                .ok_or_else(|| anyhow!("motion_joint_pose_schema"))?;
            let mut axes = BTreeMap::new();
            for (axis, sample) in reported_axes {
                let degrees = observation_angle(name, axis, sample.as_f64())?;
                axes.insert(axis.clone(), degrees);
            }
            joints.insert(name.clone(), ReportedJoint { owner, axes });
        }
        Ok(Self {
            ownership_epoch,
            joints,
        })
    }

    /// Verify the report against the mount's registration before the kernel accepts its sequence.
    pub fn from_wire_for_rig(value: &Value, rig: &ExecutionRig) -> Result<Self> {
        let pose = Self::from_wire(value)?;
        ensure!(
            pose.joints.keys().all(|joint| ArmSide::from_joint(joint)
                .is_some_and(|side| rig.allowed_sides().contains(&side))),
            "motion_joint_pose_side_unsupported"
        );
        Ok(pose)
    }

    /// Before the first positive frame, every sealed axis and its owner must still match
    /// the original sample. Untargeted axes may change independently.
    pub(super) fn matches_binding(&self, binding: &PoseBinding) -> bool {
        self.ownership_epoch == binding.ownership_epoch
            && binding.start_angles.iter().all(|(joint, axes)| {
                self.joints.get(joint).is_some_and(|sample| {
                    sample.owner == JointOwner::Motion
                        && axes
                            .iter()
                            .all(|(axis, expected)| sample.axes.get(axis) == Some(expected))
                })
            })
    }

    pub fn ownership_epoch(&self) -> u64 {
        self.ownership_epoch
    }

    /// A report may update or sparsely sample angles within an ownership epoch. Changing
    /// the joint-to-owner table requires a new epoch, including removing/reintroducing a joint.
    pub fn same_owners(&self, other: &Self) -> bool {
        self.joints.len() == other.joints.len()
            && self.joints.iter().all(|(name, joint)| {
                other
                    .joints
                    .get(name)
                    .is_some_and(|observed| observed.owner == joint.owner)
            })
    }
}

#[derive(Clone, Debug)]
pub struct StartPoseSnapshot {
    identity: CompanionIdentity,
    binding: RendererBinding,
    observation_seq: u64,
    pose: ReportedJointPose,
    received_at: Instant,
}

impl StartPoseSnapshot {
    /// Construct only from an accepted observation, using the host clock and binding.
    /// The browser cannot supply received_at or choose another observation's source.
    pub fn new(
        identity: &CompanionIdentity,
        binding: &RendererBinding,
        observation_seq: u64,
        pose: ReportedJointPose,
        received_at: Instant,
    ) -> Result<Self> {
        ensure!(positive_sequence(observation_seq), "motion_sequence");
        Ok(Self {
            identity: identity.clone(),
            binding: binding.clone(),
            observation_seq,
            pose,
            received_at,
        })
    }

    pub fn pose(&self) -> &ReportedJointPose {
        &self.pose
    }

    pub fn observation_seq(&self) -> u64 {
        self.observation_seq
    }
}

/// Browser frame zero must recheck these axes, owners and generations against its actual state.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PoseBinding {
    pub source: &'static str,
    pub side: ArmSide,
    pub observation_seq: u64,
    pub ownership_epoch: u64,
    pub sample_age_ms: u64,
    pub required_joints: Vec<String>,
    pub start_angles: BTreeMap<String, BTreeMap<String, f64>>,
    pub first_frame_ms: u32,
}

/// Admission can check the stored plan before a pose is available. The same static
/// validator is used on claim, including time, angle and sparse subsequent-target limits.
pub fn validate_arm_plan(plan: &Value, allowed_sides: &[ArmSide]) -> Result<ArmSide> {
    Ok(compile_arm(plan, allowed_sides)?.1)
}

pub fn validate_arm_start(
    plan: &Value,
    identity: &CompanionIdentity,
    binding: &RendererBinding,
    rig: &ExecutionRig,
    expected_ownership_epoch: u64,
    sample: &StartPoseSnapshot,
    now: Instant,
) -> Result<PoseBinding> {
    ensure!(
        identity.matches(&sample.identity),
        "motion_start_pose_identity"
    );
    ensure!(
        binding == &sample.binding && binding.rig_version == rig.rig_version(),
        "motion_start_pose_binding"
    );
    let age =
        observed_age(now, sample.received_at).ok_or_else(|| anyhow!("motion_start_pose_future"))?;
    ensure!(age <= START_POSE_FRESHNESS, "motion_start_pose_stale");
    ensure!(
        expected_ownership_epoch == sample.pose.ownership_epoch,
        "motion_start_pose_epoch"
    );

    let (validated, side) = compile_arm(plan, rig.allowed_sides())?;
    let mut start_angles: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    let mut first_frame_ms = None;
    for (index, at_ms, joint, axis, target) in validated.keyframe_targets() {
        let error = |code| MotionRejection::at(code, index, Some(joint), Some(axis));
        first_frame_ms.get_or_insert(at_ms);
        let reported = sample
            .pose
            .joints
            .get(joint)
            .ok_or_else(|| error("motion_start_pose_missing_joint"))?;
        if reported.owner != JointOwner::Motion {
            return Err(error("motion_start_pose_not_owned").into());
        }
        let axes = start_angles.entry(joint.to_owned()).or_default();
        if let Entry::Vacant(first_target) = axes.entry(axis.to_owned()) {
            let start = *reported
                .axes
                .get(axis)
                .ok_or_else(|| error("motion_start_pose_missing_axis"))?;
            if !axis_reachable(start, target, at_ms) {
                return Err(error("motion_start_pose_speed").into());
            }
            first_target.insert(start);
        }
    }
    Ok(PoseBinding {
        source: "browser_renderer_report",
        side,
        observation_seq: sample.observation_seq,
        ownership_epoch: sample.pose.ownership_epoch,
        sample_age_ms: age.as_millis() as u64,
        required_joints: start_angles.keys().cloned().collect(),
        start_angles,
        first_frame_ms: first_frame_ms.ok_or_else(|| anyhow!("motion_arm_keyframes_required"))?,
    })
}

#[cfg(test)]
#[path = "trajectory_tests.rs"]
mod tests;
