//! Adapt scene goals to the existing execution authority. Spatial steps come from
//! the local compiler; a wave enters C1 custody without another model invocation.
use std::time::Instant;

use anyhow::{Result, ensure};
use serde_json::{Value, json};

use super::execution_capabilities::{MOTION_CONTRACT_V2, WAVE_DURATION_MS};
use super::scene_contract::{SceneOwner, SceneSnapshot, SceneTaskIntent};
use super::scene_task::SceneTaskKernel;
use super::{
    CompanionIdentity, ExecutionRig, MotionExecutionKernel, MotionIntent, RendererBinding,
};

#[derive(Default)]
pub struct SceneRuntime {
    tasks: SceneTaskKernel,
    prepared_wave: Option<(SceneOwner, String)>,
}

impl SceneRuntime {
    pub fn current_owner(&self) -> Option<&SceneOwner> {
        self.tasks.current_owner()
    }

    fn c1_request(owner: &SceneOwner, id: &str) -> Value {
        json!({"contract_version":ExecutionRig::contract_for_rig_version(&owner.renderer.rig_version),
            "expected_identity":owner.identity.as_value(),"renderer":owner.renderer,"request_id":id})
    }

    fn envelope(owner: &SceneOwner, mut result: Value) -> Value {
        result["protocol_version"] = json!(super::scene_contract::SCENE_TASK_VERSION);
        result["identity"] = owner.identity.as_value();
        result["renderer"] = json!(owner.renderer);
        result["scope"] = json!({"activity_id":owner.activity_id});
        result["backend"] = json!(owner.backend);
        result["virtual_only"] = json!(true);
        result["actuator_execution"] = json!(false);
        result
    }

    fn stop_wave(c1: &mut MotionExecutionKernel, owner: &SceneOwner, id: &str, now: Instant) {
        // A replaced binding already lost its authority. Never borrow a new mount
        // just to stop an old task, even if the external task IDs were reused.
        if c1.registered_rig(&owner.identity, &owner.renderer).is_ok() {
            let mut request = Self::c1_request(owner, id);
            request["reason"] = json!("explicit_cancel");
            let _ = c1.cancel(&owner.identity, &request, now);
        }
    }

    pub fn preempt(&mut self, c1: &mut MotionExecutionKernel, now: Instant) -> Result<()> {
        if let Some(owner) = self.tasks.current_owner().cloned() {
            for result in self.tasks.preempt(&owner, now)? {
                if let Some(id) = result["c1_request_id"].as_str() {
                    Self::stop_wave(c1, &owner, id, now);
                }
            }
        }
        Ok(())
    }

    pub fn reconcile(&mut self, c1: &mut MotionExecutionKernel, now: Instant) -> Result<()> {
        if self
            .tasks
            .current_owner()
            .is_some_and(|owner| c1.registered_rig(&owner.identity, &owner.renderer).is_err())
        {
            self.preempt(c1, now)?;
        }
        if let Some((owner, id)) = self.prepared_wave.clone() {
            let active = if self.tasks.current_owner() == Some(&owner) {
                self.tasks.active_step(&owner, now)?
            } else {
                None
            };
            if active
                .as_ref()
                .and_then(|step| step["c1_request_id"].as_str())
                != Some(id.as_str())
            {
                Self::stop_wave(c1, &owner, &id, now);
                self.prepared_wave = None;
            }
        }
        if let Some(owner) = self.tasks.current_owner().cloned() {
            self.tasks.reconcile_c1(&owner, c1, now)?;
        }
        Ok(())
    }

    pub fn reconcile_context(
        &mut self,
        identity: &CompanionIdentity,
        activity_id: &str,
        c1: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<()> {
        if self.tasks.current_owner().is_some_and(|owner| {
            !owner.identity.matches(identity) || owner.activity_id != activity_id
        }) {
            self.preempt(c1, now)?;
        }
        self.reconcile(c1, now)
    }

    /// A receipt may be the first network operation after a step's original
    /// deadline. Revoke expired scene authority before C1 accepts a new fact.
    pub fn accept_c1_receipt(
        &mut self,
        identity: &CompanionIdentity,
        activity_id: &str,
        c1: &mut MotionExecutionKernel,
        data: &Value,
        now: Instant,
    ) -> Result<Value> {
        self.reconcile_context(identity, activity_id, c1, now)?;
        let result = c1.receipt(identity, data, now)?;
        self.reconcile_context(identity, activity_id, c1, now)?;
        Ok(result)
    }

    /// The C1 cancel was validated and applied while the caller holds both locks.
    /// Never use a stale session read to preempt a newer scene owner.
    pub fn after_c1_cancel(
        &mut self,
        identity: &CompanionIdentity,
        renderer: &RendererBinding,
        request_id: Option<&str>,
        renderer_retired: bool,
        c1: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<()> {
        let Some(owner) = self
            .tasks
            .current_owner()
            .filter(|owner| owner.identity.matches(identity) && owner.renderer == *renderer)
            .cloned()
        else {
            return Ok(());
        };
        if renderer_retired {
            self.preempt(c1, now)?;
        } else if let Some(id) = request_id {
            self.tasks.cancel_c1_request(&owner, id, now)?;
        }
        if self.prepared_wave.as_ref().is_some_and(|(prepared, id)| {
            *prepared == owner && (renderer_retired || Some(id.as_str()) == request_id)
        }) {
            self.prepared_wave = None;
        }
        Ok(())
    }

    fn check_wave_root(
        &self,
        owner: &SceneOwner,
        c1: &MotionExecutionKernel,
        now: Instant,
    ) -> Result<()> {
        self.check_wave_root_values(owner, c1, now, true)
    }

    fn check_wave_root_values(
        &self,
        owner: &SceneOwner,
        c1: &MotionExecutionKernel,
        now: Instant,
        require_scene_fresh: bool,
    ) -> Result<()> {
        let snapshot = self
            .tasks
            .accepted_snapshot(owner)?
            .ok_or_else(|| anyhow::anyhow!("scene_observation_required"))?;
        let received = self
            .tasks
            .accepted_observation_time(owner)?
            .expect("snapshot has its Core clock");
        ensure!(
            !require_scene_fresh
                || now
                    .checked_duration_since(received)
                    .is_some_and(|age| age <= super::scene_task::SCENE_OBSERVATION_FRESHNESS),
            "scene_observation_stale"
        );
        let projection = c1.world_projection(&owner.identity, now);
        let sample = &projection["observation"];
        ensure!(sample["fresh"] == true, "scene_c1_observation_stale");
        ensure!(
            projection["renderer_binding"] == json!(owner.renderer),
            "scene_c1_root_mismatch"
        );
        ensure!(
            sample["position"][0].as_f64() == Some(snapshot.robot.x)
                && sample["position"][1].as_f64() == Some(0.0)
                && sample["position"][2].as_f64() == Some(snapshot.robot.z),
            "scene_c1_root_mismatch"
        );
        let yaw = sample["yaw_deg"]
            .as_f64()
            .ok_or_else(|| anyhow::anyhow!("scene_c1_root_mismatch"))?;
        let difference = (yaw.to_radians() - snapshot.robot.yaw_rad)
            .sin()
            .atan2((yaw.to_radians() - snapshot.robot.yaw_rad).cos())
            .abs();
        // This only absorbs radian/degree arithmetic rounding in the new spatial
        // adapter. Existing C1 joint/start-pose equality is completely unchanged.
        ensure!(
            difference <= 16.0 * f64::EPSILON * std::f64::consts::PI,
            "scene_c1_root_mismatch"
        );
        Ok(())
    }

    /// Call immediately after an accepted C1 observation, while both registries
    /// remain locked. A contradictory intermediate sample cannot disappear when
    /// the renderer later returns to the original root pose.
    pub fn observe_c1_witness(
        &mut self,
        identity: &CompanionIdentity,
        c1: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<bool> {
        self.reconcile(c1, now)?;
        let Some((owner, id)) = self.prepared_wave.clone().filter(|(owner, _)| {
            owner.identity.matches(identity) && self.tasks.current_owner() == Some(owner)
        }) else {
            return Ok(false);
        };
        if self
            .tasks
            .active_step(&owner, now)?
            .as_ref()
            .and_then(|step| step["c1_request_id"].as_str())
            != Some(id.as_str())
        {
            return Ok(false);
        }
        if self.check_wave_root_values(&owner, c1, now, false).is_err() {
            self.tasks.reject_wave_root(&owner, &id, now)?;
            Self::stop_wave(c1, &owner, &id, now);
            self.prepared_wave = None;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn bind(
        &mut self,
        owner: &SceneOwner,
        predecessor: Option<&SceneOwner>,
        c1: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<Value> {
        c1.registered_rig(&owner.identity, &owner.renderer)?;
        let old = self.tasks.current_owner().cloned();
        let old_step = old
            .as_ref()
            .map(|previous| self.tasks.active_step(previous, now))
            .transpose()?
            .flatten();
        let view = self.tasks.bind(owner, predecessor, now)?;
        if view["replay"] == false
            && let (Some(old), Some(id)) = (
                old,
                old_step
                    .as_ref()
                    .and_then(|step| step["c1_request_id"].as_str()),
            )
        {
            Self::stop_wave(c1, &old, id, now);
        }
        Ok(Self::envelope(owner, view))
    }

    pub fn observe(
        &mut self,
        owner: &SceneOwner,
        snapshot: SceneSnapshot,
        c1: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<Value> {
        c1.registered_rig(&owner.identity, &owner.renderer)?;
        self.reconcile(c1, now)?;
        let wave = self
            .tasks
            .active_step(owner, now)?
            .and_then(|step| step["c1_request_id"].as_str().map(str::to_owned));
        let result = self.tasks.observe(owner, snapshot, now);
        // A valid scene edit or rejected motion sample can revoke the current
        // step. Its C1 candidate/grant must lose authority in the same lock scope.
        let still_live = self
            .tasks
            .active_step(owner, now)?
            .and_then(|step| step["c1_request_id"].as_str().map(str::to_owned));
        if let Some(id) = wave
            && still_live.as_deref() != Some(id.as_str())
        {
            Self::stop_wave(c1, owner, &id, now);
        }
        result.map(|view| Self::envelope(owner, view))
    }

    pub fn create(
        &mut self,
        owner: &SceneOwner,
        intent: &SceneTaskIntent,
        c1: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<Value> {
        let rig = c1.registered_rig(&owner.identity, &owner.renderer)?;
        if intent.goal.wave {
            MotionIntent::Named("wave").check_rig(&rig)?;
        }
        self.reconcile(c1, now)?;
        self.tasks
            .create(owner, intent, now)
            .map(|view| Self::envelope(owner, view))
    }

    pub fn claim(
        &mut self,
        owner: &SceneOwner,
        id: &str,
        c1: &mut MotionExecutionKernel,
        world_revision: &str,
        rig_version: &str,
        now: Instant,
    ) -> Result<Value> {
        let rig = c1.registered_rig(&owner.identity, &owner.renderer)?;
        self.reconcile(c1, now)?;
        let previous = self.tasks.status(owner, id, now)?;
        if matches!(
            previous["status"].as_str(),
            Some("completed" | "cancelled" | "blocked" | "unknown")
        ) {
            // Reading a retained terminal result grants no new motion resources.
            return Ok(Self::envelope(owner, previous));
        }
        let own_wave = previous["step"]["c1_request_id"].as_str();
        if let Some(deadline) = c1.original_execution_deadline(own_wave) {
            ensure!(now >= deadline, "scene_c1_resources_busy");
            ensure!(
                self.tasks
                    .accepted_observation_time(owner)?
                    .is_some_and(|received| received >= deadline),
                "scene_observation_after_c1_required"
            );
        }
        let mut view = self.tasks.claim(owner, id, now)?;
        if view["step"]["kind"] == "wave" {
            let request_id = view["step"]["c1_request_id"]
                .as_str()
                .expect("server issued wave id")
                .to_owned();
            let request = Self::c1_request(owner, &request_id);
            let local_plan = rig.compile_candidate(&json!({"protocol_version":1,"plan_id":request_id,
                "duration_ms":WAVE_DURATION_MS,"action":"wave","root_motion":{"kind":"stay"},"keyframes":[]}))?.into_value()?;

            let preparation = match c1.status(&owner.identity, &request, now) {
                Ok(status) => {
                    ensure!(
                        matches!(
                            status["status"].as_str(),
                            Some("candidate_ready" | "authorized" | "started" | "completed")
                        ),
                        "scene_wave_candidate_retired"
                    );
                    Ok(status)
                }
                Err(error) if error.to_string() == "motion_candidate_unknown" => {
                    let intent = MotionIntent::Named("wave");
                    let selected =
                        (ExecutionRig::contract_for_rig_version(&owner.renderer.rig_version)
                            == Some(MOTION_CONTRACT_V2))
                        .then_some(&intent);
                    c1.reserve_plan_with_intent(
                        &owner.identity,
                        &owner.renderer,
                        &request_id,
                        selected,
                        now,
                    )
                    .and_then(|_| {
                        c1.store_candidate(
                            &owner.identity,
                            &owner.renderer,
                            &request_id,
                            local_plan.clone(),
                            world_revision,
                            rig_version,
                            now,
                        )
                    })
                }
                Err(error) => Err(error),
            };
            match preparation {
                Ok(candidate) => {
                    view = self.tasks.mark_wave_prepared(owner, id, &request_id, now)?;
                    view["step"]["requires_c1_claim"] =
                        json!(candidate["status"] == "candidate_ready");
                    view["step"]["c1_candidate"] = candidate;
                    view["step"]["c1_plan"] = local_plan;
                    self.prepared_wave = Some((owner.clone(), request_id));
                }
                Err(error) => {
                    c1.retire_plan(
                        &owner.identity,
                        &owner.renderer,
                        &request_id,
                        "scene_wave_prepare_failed",
                        now,
                    );
                    // Once a previous response may have left Core this compensation
                    // is refused; its original unknown lease remains authoritative.
                    let _ = self
                        .tasks
                        .reject_undelivered_step(owner, id, &request_id, now);
                    return Err(error);
                }
            }
        }
        Ok(Self::envelope(owner, view))
    }

    pub fn status(
        &mut self,
        owner: &SceneOwner,
        id: &str,
        c1: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<Value> {
        self.reconcile(c1, now)?;
        self.tasks
            .status(owner, id, now)
            .map(|view| Self::envelope(owner, view))
    }

    pub fn cancel(
        &mut self,
        owner: &SceneOwner,
        id: &str,
        c1: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<Value> {
        let view = self.tasks.cancel(owner, id, now)?;
        if let Some(id) = view["c1_request_id"].as_str() {
            Self::stop_wave(c1, owner, id, now);
        }
        Ok(Self::envelope(owner, view))
    }

    pub fn finish(
        &mut self,
        owner: &SceneOwner,
        id: &str,
        step_id: &str,
        c1: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<Value> {
        c1.registered_rig(&owner.identity, &owner.renderer)?;
        self.reconcile(c1, now)?;
        let view = self.tasks.status(owner, id, now)?;
        let result = if view["step"]["kind"] == "wave" && view["step"]["step_id"] == step_id {
            self.check_wave_root(owner, c1, now)?;
            self.tasks.finish_wave(owner, id, step_id, c1, now)
        } else {
            // Repeated already-proved steps are recognized by the task kernel.
            self.tasks.finish_spatial(owner, id, step_id, now)
        }?;
        self.reconcile(c1, now)?;
        Ok(Self::envelope(owner, result))
    }

    pub fn recover(
        &mut self,
        current: &SceneOwner,
        previous: &SceneOwner,
        id: &str,
        now: Instant,
    ) -> Result<Value> {
        self.tasks
            .recover(current, previous, id, now)
            .map(|view| Self::envelope(current, view))
    }

    /// Apply to both ordinary and sequence C1 claims under the same C1 + scene
    /// lock pair. Only this exact prepared wave can use the shared C1 executor.
    pub fn check_c1_admission(
        &mut self,
        identity: &CompanionIdentity,
        activity_id: &str,
        renderer: &RendererBinding,
        request_id: &str,
        c1: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<()> {
        self.reconcile(c1, now)?;
        let owner = self
            .tasks
            .current_owner()
            .filter(|owner| {
                owner.identity.matches(identity)
                    && owner.activity_id == activity_id
                    && owner.renderer == *renderer
            })
            .cloned();
        let blocked = if let Some(owner) = owner {
            let blocked = self
                .tasks
                .motion_admission_blocked(&owner, request_id, now)?;
            if !blocked
                && self
                    .tasks
                    .active_step(&owner, now)?
                    .as_ref()
                    .and_then(|step| step["c1_request_id"].as_str())
                    == Some(request_id)
            {
                self.check_wave_root(&owner, c1, now)?;
            }
            blocked
        } else {
            self.tasks.competing_motion_blocked(request_id, now)?
        };
        ensure!(!blocked, "scene_resources_busy");
        Ok(())
    }

    pub fn check_sequence_admission(
        &mut self,
        c1: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<()> {
        self.reconcile(c1, now)?;
        ensure!(
            !self.tasks.competing_motion_blocked("", now)?,
            "scene_resources_busy"
        );
        Ok(())
    }
}

#[cfg(test)]
#[path = "scene_runtime_tests.rs"]
mod tests;
