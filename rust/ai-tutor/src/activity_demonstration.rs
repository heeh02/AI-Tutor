//! Store adapter for the A-owned scene gateway. Only live Core/C1 state can
//! supply the execution fact; the gateway's existing response is unchanged.
use super::*;
use crate::companion::{MotionExecutionKernel, SceneOwner, SceneRuntime};

impl Workstation {
    pub(in crate::server) fn bind_teaching_scene_step(
        &self,
        scenes: &mut SceneRuntime,
        c1: &mut MotionExecutionKernel,
        owner: &SceneOwner,
        task_id: &str,
        at: Instant,
    ) -> Result<()> {
        self.with_recovery_evidence_store(&owner.learning_identity()?, |store| {
            store.bind_teaching_scene_step(scenes, c1, owner, task_id, at)
        })
    }
    /// Caller holds control, then the C1 and scene locks in the gateway's order.
    /// A successful motion remains successful if persistence fails. Repeating a
    /// status read retries this idempotent projection without issuing any motion.
    pub(in crate::server) fn persist_scene_demonstration(
        &self,
        scenes: &mut SceneRuntime,
        c1: &mut MotionExecutionKernel,
        owner: &SceneOwner,
        task_id: &str,
        at: Instant,
    ) -> Result<Option<Value>> {
        self.with_recovery_evidence_store(&owner.learning_identity()?, |store| {
            store.project_scene_demonstration(scenes, c1, owner, task_id, at)
        })
    }
}
