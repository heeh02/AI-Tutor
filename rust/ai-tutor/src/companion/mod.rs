//! Shared companion contracts. No module here opens a model, device or database.
mod capabilities;
mod context;
mod execution;
mod identity;
mod motion;
mod planner;
mod world;

pub use capabilities::{RuntimeCapabilities, catalog};
pub use context::CompanionContextSnapshot;
pub use execution::{MOTION_CONTRACT_VERSION, MotionExecutionKernel, RendererBinding};
pub use identity::CompanionIdentity;
pub use motion::{MotionCapability, MotionPlan, ValidatedMotionPlan};
pub use planner::{motion_system_prompt, motion_user_prompt, parse_motion_response};
pub use world::{world_snapshot, world_snapshot_with_execution};
