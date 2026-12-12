//! Shared companion contracts. No module here opens a model, device or database.
mod capabilities;
mod context;
mod execution;
mod execution_capabilities;
mod identity;
mod motion;
mod motion_compiler;
mod planner;
mod rig;
mod scene_contract;
mod scene_intent;
mod scene_pointing;
mod scene_recovery;
mod scene_runtime;
mod scene_skill;
mod scene_task;
mod sequence;
mod trajectory;
mod world;

pub use capabilities::{RuntimeCapabilities, catalog};
pub use context::CompanionContextSnapshot;
pub use execution::{
    MOTION_CONTRACT_V2, MOTION_CONTRACT_VERSION, MotionExecutionKernel, RendererBinding,
};
pub use execution_capabilities::{
    MotionIntent, legacy_motion_capability, motion_execution_capabilities,
    planning_contract_for_rig,
};
pub use identity::CompanionIdentity;
pub use motion::{MotionCapability, MotionPlan, ValidatedMotionPlan};
pub use motion_compiler::{CompiledMotion, MotionRejection};
pub use planner::{motion_system_prompt, motion_user_prompt, parse_motion_response};
pub use rig::{ArmSide, ExecutionRig};
pub use sequence::{
    MAX_SEQUENCE_DURATION_MS, MAX_SEQUENCE_NODES, MIN_SEQUENCE_NODES, MOTION_SEQUENCE_VERSION,
    MotionSequence,
};
pub use trajectory::{
    PoseBinding, ReportedJointPose, StartPoseSnapshot, validate_arm_plan, validate_arm_start,
};
pub use world::{planning_world_with_execution, world_snapshot, world_snapshot_with_execution};

pub use scene_contract::{
    BackendKind, EntityKind, SCENE_SNAPSHOT_VERSION, SCENE_TASK_VERSION, SceneBackend, SceneEntity,
    SceneGoal, SceneOwner, SceneRobot, SceneSnapshot, SceneTaskIntent, SceneTaskKey,
};
pub use scene_skill::{
    SceneEffects, SceneSkill, SceneSkillKind, compile_next_skill, scene_effects,
};
pub use scene_task::{SceneResource, SceneTaskKernel};

#[cfg(test)]
#[path = "scene_integration_tests.rs"]
mod scene_integration_tests;

pub use scene_runtime::SceneRuntime;

pub use scene_intent::{
    ACTIVITY_SCENE_INTENT_VERSION, ActivitySceneCreate, SCENE_PROPOSAL_VERSION, SceneIntentBudget,
    SceneIntentSource, SceneProposal,
};

pub use scene_pointing::{
    PointingEvidenceMatch, PointingEvidenceWindow, PointingReadback, PointingStepContext,
    SCENE_POINTING_EVIDENCE_VERSION,
};
