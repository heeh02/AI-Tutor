//! Opt-in evidence checks for an already granted virtual arm step. Only the Scene
//! owner can open this window; the verifier cannot grant motion or advance a task.
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow, ensure};
use serde::Serialize;
use serde_json::{Value, json};

use super::{
    ArmSide, MOTION_CONTRACT_V2, MotionExecutionKernel, MotionIntent,
    scene_contract::{
        EntityKind, SceneGoal, SceneOwner, SceneRobot, SceneSnapshot, SceneSurface, counter,
        fields, scene_id,
    },
    scene_skill::semantic_dependencies,
    scene_task::MAX_SCENE_STEP_LEASE,
    trajectory::{START_POSE_FRESHNESS, observed_age},
};

pub const SCENE_POINTING_EVIDENCE_VERSION: &str = "companion_scene_point_evidence_v1";
const GEOMETRY_VERSION: &str = "b_scene_point_readback_v1";
const HIT_ROUNDING: f64 = 1e-7; // Scene units; matches the mesh ray predicate.
const FINAL_AXIS_TOLERANCE_DEG: f64 = 0.25;

pub struct PointingStepContext<'a> {
    pub owner: &'a SceneOwner,
    pub task_id: &'a str,
    pub step_id: &'a str,
    pub target_entity_id: &'a str,
    pub side: ArmSide,
    /// Last renderer frame already known before this step's authorization.
    pub frame_floor: u64,
    pub issued: Instant,
    pub expires: Instant,
}

pub struct PointingEvidenceWindow {
    owner: SceneOwner,
    task_id: String,
    step_id: String,
    goal: SceneGoal,
    target_revision: u64,
    root: SceneRobot,
    tick: u64,
    scene_seq: u64,
    frame_floor: u64,
    dependency_digest: String,
    execution_id: String,
    ownership_epoch: u64,
    joint_floor: u64,
    last_root_seq: u64,
    root_witness_lost: bool,
    presentation: Option<(PresentedFrame, Instant)>,
    earliest_completion: Instant,
    final_angles: BTreeMap<String, BTreeMap<String, f64>>,
    issued: Instant,
    expires: Instant,
}

/// A single draw record retained by the registered renderer adapter. The
/// Core receipt time is stored separately and never refreshed by replay.
#[derive(Debug, PartialEq)]
struct PresentedFrame {
    first: u64,
    last: u64,
    max_gap_ms: f64,
    scene_seq: u64,
    joint_seq: u64,
    layout_revision: u64,
}

#[derive(Debug, Serialize)]
pub struct PointingEvidenceMatch {
    task_id: String,
    step_id: String,
    target_entity_id: String,
    target_revision: u64,
    c1_execution_id: String,
    c1_receipt_seq: u64,
    scene_observation_seq: u64,
    joint_observation_seq: u64,
    gpu_frame_seq: u64,
    layout_revision: u64,
}

fn c1_status(
    c1: &MotionExecutionKernel,
    owner: &SceneOwner,
    step_id: &str,
    now: Instant,
) -> Result<Value> {
    c1.status(&owner.identity, &json!({"contract_version":MOTION_CONTRACT_V2,
        "expected_identity":owner.identity.as_value(),"renderer":owner.renderer,"request_id":step_id}), now)
}

fn check_c1_root(measured: &Value, root: SceneRobot, owner: &SceneOwner, seq: u64) -> Result<()> {
    let yaw = measured["yaw_deg"]
        .as_f64()
        .ok_or_else(|| anyhow!("scene_point_root"))?
        .to_radians();
    let yaw_error = (yaw - root.yaw_rad)
        .sin()
        .atan2((yaw - root.yaw_rad).cos())
        .abs();
    ensure!(
        measured["position"][0].as_f64() == Some(root.x)
            && measured["position"][1].as_f64() == Some(0.0)
            && measured["position"][2].as_f64() == Some(root.z),
        "scene_point_root"
    );
    ensure!(
        yaw_error <= 16.0 * f64::EPSILON * std::f64::consts::PI
            && measured["fresh"] == true
            && measured["renderer"] == json!(owner.renderer)
            && measured["observation_seq"] == seq,
        "scene_point_root"
    );
    Ok(())
}

/// Geometry can refer only to a frame the dedicated presentation callback already recorded.
pub struct PointingReadback<'a> {
    pub owner: &'a SceneOwner,
    pub scene: &'a SceneSnapshot,
    /// Core receipt time of that accepted scene observation.
    pub scene_received: Instant,
    pub geometry: &'a Value,
}

impl PointingEvidenceWindow {
    /// Call directly after the kernel grants the existing task's dedicated C1 child.
    /// Starting from the live C1 plan prevents a client from substituting endpoint angles.
    pub fn capture(
        version: &str,
        step: PointingStepContext<'_>,
        scene: &SceneSnapshot,
        c1: &MotionExecutionKernel,
        now: Instant,
    ) -> Result<Self> {
        ensure!(
            version == SCENE_POINTING_EVIDENCE_VERSION,
            "scene_point_version"
        );
        scene_id(step.task_id)?;
        scene_id(step.step_id)?;
        scene_id(step.target_entity_id)?;
        ensure!(
            step.frame_floor < (1u64 << 53)
                && step.issued <= now
                && now < step.expires
                && step.expires.duration_since(step.issued) <= MAX_SCENE_STEP_LEASE,
            "scene_point_window"
        );
        ensure!(
            scene.surface == SceneSurface::ProductRug
                && scene.scene_instance_id == step.owner.backend.instance_id,
            "scene_point_owner"
        );
        let goal = SceneGoal {
            target_entity_id: step.target_entity_id.into(),
            max_distance: scene.robot.radius + 0.12,
            yaw_tolerance_rad: 0.08,
            wave: false,
        };
        let dependency_digest = semantic_dependencies(scene, &goal)?;
        let target_revision = scene
            .entity(step.target_entity_id)
            .expect("verified target")
            .revision;
        let rig = c1.registered_rig(&step.owner.identity, &step.owner.renderer)?;
        let plan = c1.authorized_arm_plan(
            &step.owner.identity,
            &step.owner.renderer,
            step.step_id,
            now,
        )?;
        let compiled = rig.compile_candidate(plan)?;
        ensure!(
            compiled.intent() == MotionIntent::SingleArm(step.side),
            "scene_point_arm_grant"
        );
        let grant = c1_status(c1, step.owner, step.step_id, now)?;
        let start_binding = &grant["pose_binding"];
        ensure!(
            grant["status"] == "authorized"
                && start_binding["side"] == step.side.as_str()
                && start_binding["source"] == "browser_renderer_report",
            "scene_point_arm_grant"
        );
        let joint_floor = counter(&start_binding["observation_seq"], 1)?;
        let (seq, received, _) =
            c1.sequence_observation(&step.owner.identity, &step.owner.renderer, now)?;
        ensure!(
            seq == joint_floor
                && observed_age(now, received).is_some_and(|age| age <= START_POSE_FRESHNESS),
            "scene_point_observation"
        );
        check_c1_root(
            &c1.world_projection(&step.owner.identity, now)["observation"],
            scene.robot,
            step.owner,
            seq,
        )?;
        let duration = plan["duration_ms"]
            .as_u64()
            .ok_or_else(|| anyhow!("scene_point_arm_grant"))?;
        let earliest_completion = now + Duration::from_millis(duration);
        ensure!(earliest_completion < step.expires, "scene_point_window");
        let mut final_angles: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
        for (_, _, joint, axis, degrees) in compiled.plan.keyframe_targets() {
            final_angles
                .entry(joint.into())
                .or_default()
                .insert(axis.into(), degrees);
        }
        // An idle ray already on the target cannot establish an actively executed pose change.
        ensure!(
            final_angles
                .iter()
                .any(|(joint, axes)| axes.iter().any(|(axis, target)| {
                    start_binding["start_angles"][joint][axis]
                        .as_f64()
                        .is_some_and(|start| {
                            (target - start).abs() > FINAL_AXIS_TOLERANCE_DEG * 2.0
                        })
                })),
            "scene_point_no_motion"
        );
        Ok(Self {
            owner: step.owner.clone(),
            task_id: step.task_id.into(),
            step_id: step.step_id.into(),
            goal,
            target_revision,
            root: scene.robot,
            tick: scene.tick,
            scene_seq: scene.observation_seq,
            frame_floor: step.frame_floor,
            dependency_digest,
            execution_id: grant["execution_id"]
                .as_str()
                .ok_or_else(|| anyhow!("scene_point_arm_grant"))?
                .into(),
            ownership_epoch: counter(&start_binding["ownership_epoch"], 1)?,
            joint_floor,
            last_root_seq: joint_floor,
            root_witness_lost: false,
            presentation: None,
            earliest_completion,
            final_angles,
            issued: step.issued,
            expires: step.expires,
        })
    }

    /// Call after each accepted C1 observation while this step owns the arm. A
    /// contradictory root or a missing intermediate sample cannot be erased by
    /// a later return to the starting pose.
    pub fn observe_c1_root(&mut self, c1: &MotionExecutionKernel, now: Instant) -> Result<()> {
        ensure!(!self.root_witness_lost, "scene_point_root");
        let checked = (|| {
            ensure!(
                self.issued <= now && now < self.expires,
                "scene_point_window"
            );
            let (seq, received, _) =
                c1.sequence_observation(&self.owner.identity, &self.owner.renderer, now)?;
            ensure!(
                seq >= self.last_root_seq
                    && seq - self.last_root_seq <= 1
                    && observed_age(now, received).is_some_and(|age| age <= START_POSE_FRESHNESS),
                "scene_point_root"
            );
            check_c1_root(
                &c1.world_projection(&self.owner.identity, now)["observation"],
                self.root,
                &self.owner,
                seq,
            )?;
            Ok(seq)
        })();
        match checked {
            Ok(seq) => {
                self.last_root_seq = seq;
                Ok(())
            }
            Err(error) => {
                self.root_witness_lost = true;
                Err(error)
            }
        }
    }

    /// Feed this only from the bound renderer's independently completed GPU draw callback.
    /// Neither a CPU ray report nor a task finish body can install presentation evidence.
    pub fn record_presentation(
        &mut self,
        owner: &SceneOwner,
        gpu: &Value,
        received: Instant,
    ) -> Result<()> {
        ensure!(owner == &self.owner, "scene_point_owner");
        ensure!(
            self.issued <= received && received < self.expires,
            "scene_point_window"
        );
        fields(
            gpu,
            &[
                "schema_version",
                "source",
                "task_id",
                "step_id",
                "execution_id",
                "scene_instance_id",
                "renderer",
                "target_entity_id",
                "target_revision",
                "layout_revision",
                "scene_observation_seq",
                "joint_observation_seq",
                "tick",
                "first_frame_seq",
                "frame_seq",
                "frames_presented",
                "max_gap_ms",
                "target_drawn",
                "fingertip_drawn",
            ],
            &[],
        )?;
        ensure!(
            gpu["schema_version"] == SCENE_POINTING_EVIDENCE_VERSION
                && gpu["source"] == "webgl_gpu_completed"
                && gpu["task_id"] == self.task_id
                && gpu["step_id"] == self.step_id
                && gpu["execution_id"] == self.execution_id
                && gpu["scene_instance_id"] == self.owner.backend.instance_id
                && gpu["renderer"] == json!(self.owner.renderer)
                && gpu["target_entity_id"] == self.goal.target_entity_id
                && gpu["target_revision"] == self.target_revision
                && gpu["tick"] == self.tick,
            "scene_point_presentation_binding"
        );
        let first = counter(&gpu["first_frame_seq"], 1)?;
        let last = counter(&gpu["frame_seq"], 1)?;
        let frames = counter(&gpu["frames_presented"], 2)?;
        let max_gap_ms = gpu["max_gap_ms"]
            .as_f64()
            .ok_or_else(|| anyhow!("scene_point_presentation"))?;
        ensure!(
            first == self.frame_floor + 1
                && last > first
                && last - first + 1 == frames
                && frames <= 4096
                && max_gap_ms > 0.0
                && max_gap_ms <= START_POSE_FRESHNESS.as_secs_f64() * 1000.0
                && gpu["target_drawn"] == true
                && gpu["fingertip_drawn"] == true,
            "scene_point_presentation"
        );
        let frame = PresentedFrame {
            first,
            last,
            max_gap_ms,
            scene_seq: counter(&gpu["scene_observation_seq"], 1)?,
            joint_seq: counter(&gpu["joint_observation_seq"], 1)?,
            layout_revision: counter(&gpu["layout_revision"], 1)?,
        };
        ensure!(
            frame.scene_seq > self.scene_seq && frame.joint_seq > self.joint_floor,
            "scene_point_presentation_binding"
        );
        if let Some((previous, original_time)) = &self.presentation {
            ensure!(
                received >= *original_time && frame.last >= previous.last,
                "scene_point_frame_order"
            );
            if frame.last == previous.last {
                ensure!(frame == *previous, "scene_point_frame_conflict");
                return Ok(());
            }
            ensure!(
                frame.scene_seq >= previous.scene_seq
                    && frame.joint_seq >= previous.joint_seq
                    && frame.layout_revision >= previous.layout_revision,
                "scene_point_frame_order"
            );
        }
        self.presentation = Some((frame, received));
        Ok(())
    }

    pub fn verify(
        &self,
        report: PointingReadback<'_>,
        c1: &MotionExecutionKernel,
        now: Instant,
    ) -> Result<PointingEvidenceMatch> {
        let scene = report.scene;
        ensure!(
            self.issued <= now && now < self.expires,
            "scene_point_window"
        );
        ensure!(
            report.owner == &self.owner
                && scene.scene_instance_id == self.owner.backend.instance_id,
            "scene_point_owner"
        );
        ensure!(
            scene.observation_seq > self.scene_seq
                && scene.robot == self.root
                && scene.tick == self.tick,
            "scene_point_root"
        );
        ensure!(
            semantic_dependencies(scene, &self.goal)? == self.dependency_digest,
            "scene_point_dependencies"
        );
        let target = scene
            .entity(&self.goal.target_entity_id)
            .expect("verified target");
        let completed = c1
            .sequence_completed_at(&self.owner.identity, &self.owner.renderer, &self.step_id)
            .filter(|at| self.earliest_completion <= *at && *at <= now && *at < self.expires)
            .ok_or_else(|| anyhow!("scene_point_receipt"))?;
        let receipt = c1_status(c1, &self.owner, &self.step_id, now)?;
        ensure!(
            receipt["status"] == "completed"
                && receipt["execution_id"] == self.execution_id
                && receipt["last_receipt"]["status"] == "completed"
                && receipt["last_receipt"]["source"] == "browser_renderer_report",
            "scene_point_receipt"
        );
        let receipt_seq = counter(&receipt["last_receipt"]["receipt_seq"], 1)?;
        let (joint_seq, joint_received, floor) =
            c1.sequence_observation(&self.owner.identity, &self.owner.renderer, now)?;
        ensure!(
            joint_seq > floor
                && joint_received >= completed
                && report.scene_received >= completed
                && [completed, joint_received, report.scene_received]
                    .into_iter()
                    .all(|at| observed_age(now, at).is_some_and(|age| age <= START_POSE_FRESHNESS)),
            "scene_point_observation"
        );
        let world = c1.world_projection(&self.owner.identity, now);
        ensure!(
            world["active_plan"]["request_id"] == self.step_id
                && world["active_plan"]["execution_id"] == self.execution_id,
            "scene_point_receipt"
        );
        ensure!(
            !self.root_witness_lost
                && joint_seq >= self.last_root_seq
                && joint_seq - self.last_root_seq <= 1,
            "scene_point_root"
        );
        let measured = &world["observation"];
        check_c1_root(measured, self.root, &self.owner, joint_seq)?;
        let pose = &measured["joint_pose"];
        ensure!(
            pose["ownership_epoch"] == self.ownership_epoch
                && self.final_angles.iter().all(|(joint, axes)| {
                    let sample = &pose["joints"][joint];
                    sample["owner"] == "motion"
                        && axes.iter().all(|(axis, want)| {
                            sample["axes"][axis]
                                .as_f64()
                                .is_some_and(|got| (got - want).abs() <= FINAL_AXIS_TOLERANCE_DEG)
                        })
                }),
            "scene_point_joints"
        );

        let (frame, received) = self
            .presentation
            .as_ref()
            .ok_or_else(|| anyhow!("scene_point_frame_required"))?;
        ensure!(
            frame.scene_seq == scene.observation_seq
                && frame.joint_seq == joint_seq
                && frame.layout_revision == scene.layout_revision,
            "scene_point_presentation_binding"
        );
        ensure!(
            *received >= completed
                && observed_age(now, *received).is_some_and(|age| age <= START_POSE_FRESHNESS),
            "scene_point_observation"
        );
        let last = frame.last;
        let geometry = report.geometry;
        fields(
            geometry,
            &[
                "schema_version",
                "task_id",
                "step_id",
                "scene_instance_id",
                "renderer",
                "scene_observation_seq",
                "frame_seq",
                "joint_observation_seq",
                "execution_id",
                "pose_status",
                "readback",
            ],
            &[],
        )?;
        ensure!(
            geometry["schema_version"] == SCENE_POINTING_EVIDENCE_VERSION
                && geometry["frame_seq"] == last
                && geometry["task_id"] == self.task_id
                && geometry["step_id"] == self.step_id
                && geometry["renderer"] == json!(self.owner.renderer)
                && geometry["scene_instance_id"] == scene.scene_instance_id
                && geometry["scene_observation_seq"] == scene.observation_seq
                && geometry["joint_observation_seq"] == joint_seq
                && geometry["execution_id"] == self.execution_id
                && geometry["pose_status"] == "aim_pose_reached",
            "scene_point_pose"
        );
        check_ray(&geometry["readback"], target)?;
        Ok(PointingEvidenceMatch {
            task_id: self.task_id.clone(),
            step_id: self.step_id.clone(),
            target_entity_id: target.entity_id.clone(),
            target_revision: self.target_revision,
            c1_execution_id: self.execution_id.clone(),
            c1_receipt_seq: receipt_seq,
            scene_observation_seq: scene.observation_seq,
            joint_observation_seq: joint_seq,
            gpu_frame_seq: last,
            layout_revision: scene.layout_revision,
        })
    }
}

fn vector(value: &Value) -> Result<[f64; 3]> {
    fields(value, &["x", "y", "z"], &[])?;
    let number = |key: &str| {
        value[key]
            .as_f64()
            .filter(|v| v.is_finite())
            .ok_or_else(|| anyhow!("scene_point_ray"))
    };
    Ok([number("x")?, number("y")?, number("z")?])
}

fn check_ray(ray: &Value, target: &super::scene_contract::SceneEntity) -> Result<()> {
    ensure!(
        ray["version"] == GEOMETRY_VERSION
            && ray["source"] == "three_scene_geometry"
            && ray["status"] == "ray_target",
        "scene_point_visibility"
    );
    fields(
        ray,
        &[
            "version",
            "source",
            "status",
            "target_id",
            "target_revision",
            "ray",
            "hit",
            "finger_ndc",
            "target_ndc",
        ],
        &[],
    )?;
    ensure!(
        target.kind == EntityKind::Target
            && ray["target_id"] == target.entity_id
            && ray["target_revision"] == target.revision,
        "scene_point_target"
    );
    let direction = &ray["ray"];
    fields(direction, &["origin", "direction", "range"], &[])?;
    fields(&ray["hit"], &["point", "distance"], &[])?;
    let origin = vector(&direction["origin"])?;
    let unit = vector(&direction["direction"])?;
    let hit = vector(&ray["hit"]["point"])?;
    let distance = ray["hit"]["distance"]
        .as_f64()
        .ok_or_else(|| anyhow!("scene_point_ray"))?;
    let range = direction["range"]
        .as_f64()
        .ok_or_else(|| anyhow!("scene_point_ray"))?;
    ensure!(
        range.is_finite()
            && range <= 8.0
            && distance > 0.0
            && distance <= range
            && (unit[0].hypot(unit[1]).hypot(unit[2]) - 1.0).abs() <= HIT_ROUNDING
            && (0..3).all(|i| (origin[i] + distance * unit[i] - hit[i]).abs() <= HIT_ROUNDING)
            && (hit[0] - target.x).abs() <= target.half_x + HIT_ROUNDING
            && (hit[2] - target.z).abs() <= target.half_z + HIT_ROUNDING,
        "scene_point_ray"
    );
    for projection in ["finger_ndc", "target_ndc"] {
        ensure!(
            vector(&ray[projection])?
                .iter()
                .all(|n| (-1.0..=1.0).contains(n)),
            "scene_point_visibility"
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "scene_pointing_tests.rs"]
mod tests;
