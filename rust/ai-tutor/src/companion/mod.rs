//! Shared companion contracts. No module here opens a model, device or database.
mod capabilities;
mod identity;
mod motion;
mod world;

pub use capabilities::{RuntimeCapabilities, catalog};
pub use identity::CompanionIdentity;
pub use motion::{MotionCapability, MotionPlan, ValidatedMotionPlan};
pub use world::world_snapshot;
