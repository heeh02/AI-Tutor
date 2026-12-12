//! Adapt scene goals to the existing execution authority. Spatial steps come from
//! the local compiler; a wave enters C1 custody without another model invocation.
use std::time::Instant;

use anyhow::{Result, ensure};
use serde_json::{Value, json};

use super::execution_capabilities::{MOTION_CONTRACT_V2, WAVE_DURATION_MS};
use super::scene_contract::{SceneOwner, SceneSnapshot, SceneTaskIntent};
use super::scene_intent::ActivitySceneCreate;
use super::scene_task::SceneTaskKernel;
use super::trajectory::observed_age;
use super::{
    CompanionIdentity, ExecutionRig, MotionExecutionKernel, MotionIntent, RendererBinding,
};

#[derive(Default)]
pub struct SceneRuntime {
    tasks: SceneTaskKernel,
    prepared_wave: Option<(SceneOwner, String)>,
}

impl SceneRuntime {
    /// Attach once before the first scene operation under the Workstation's scene lock.
    pub fn attach_recovery(&mut self, path: &std::path::Path) -> Result<()> {
        self.tasks.attach_recovery(path, Instant::now())
    }

    pub fn check_c1_request(
        &self,
        identity: &CompanionIdentity,
        renderer: &RendererBinding,
        id: &str,
    ) -> Result<()> {
        self.tasks
            .c1_recovery()
            .check_c1_key(identity, renderer, id)
    }

    pub fn recover_c1(
        &self,
        identity: &CompanionIdentity,
        renderer: &RendererBinding,
        id: &str,
    ) -> Result<Option<Value>> {
        self.tasks.c1_recovery().c1(identity, renderer, id)
    }

    /// Called under the same locks as the kernel claim, before exposing the plan.
    /// Only the matching live C1 record can contribute a durable execution fact.
    pub fn record_c1_grant(
        &mut self,
        identity: &CompanionIdentity,
        renderer: &RendererBinding,
        grant: &mut Value,
        c1: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<()> {
        let id = grant["request_id"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("motion_request_id"))?;
        let (execution, facts, bound) = c1.recovery_fact(identity, renderer, id, now)?;
        ensure!(
            grant["execution_id"] == execution
                && grant["renderer"] == json!(renderer)
                && grant["identity"] == identity.as_value(),
            "motion_execution_unknown"
        );
        let mut request = json!({"contract_version":ExecutionRig::contract_for_rig_version(&renderer.rig_version),
            "expected_identity":identity.as_value(),"renderer":renderer,"request_id":id});
        if let Err(error) = self.tasks.recovery().record_c1(
            identity,
            renderer,
            id,
            &execution,
            &facts,
            bound,
            grant["replay"] == false,
        ) {
            if grant["replay"] == false {
                request["reason"] = json!("explicit_cancel");
                let _ = c1.cancel(identity, &request, now);
            }
            return Err(error);
        }
        // SQLite can consume the renderer's original start/lease window.
        let after = Instant::now().max(now);
        let current = c1.status(identity, &request, after)?;
        ensure!(
            matches!(current["status"].as_str(), Some("authorized" | "started")),
            "motion_execution_expired"
        );
        grant["lease_remaining_ms"] = current["lease_remaining_ms"].clone();
        if let Some(binding) = current.get("pose_binding") {
            grant["pose_binding"] = binding.clone();
        }
        Ok(())
    }

    pub fn activity_for_c1_step(
        &self,
        identity: &CompanionIdentity,
        renderer: &RendererBinding,
        id: &str,
    ) -> Option<(&str, &ActivitySceneCreate)> {
        self.tasks.activity_for_c1_step(identity, renderer, id)
    }

    pub fn activity_request(
        &self,
        owner: &SceneOwner,
        id: &str,
    ) -> Result<Option<&ActivitySceneCreate>> {
        self.tasks.activity_request(owner, id)
    }

    /// A retry may only inspect a previously created task. The durable journal
    /// returns read-only facts when the original renderer or process has gone.
    pub(crate) fn replay_teaching_activity(
        &mut self, request: &ActivitySceneCreate, c1: &mut MotionExecutionKernel, now: Instant,
    ) -> Result<Option<Value>> {
        let owner = &request.owner;
        c1.registered_rig(&owner.identity, &owner.renderer)?;
        ensure!(self.current_owner() == Some(owner), "scene_owner_mismatch");
        self.reconcile(c1, now)?;
        let id = request.task_id();
        if let Some(previous) = self.tasks.activity_request(owner, &id)? {
            ensure!(previous == request, "scene_task_conflict");
            return Ok(Some(Self::envelope(owner, self.tasks.status(owner, &id, now)?)));
        }
        Ok(self.tasks.recovery().opportunity(owner, &id, &request.content_digest(), false)?
            .map(|facts| Self::envelope(owner, facts)))
    }

    pub fn create_activity(
        &mut self,
        request: &ActivitySceneCreate,
        c1: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<Value> {
        let owner = &request.owner;
        let rig = c1.registered_rig(&owner.identity, &owner.renderer)?;
        self.reconcile(c1, now)?;
        self.tasks
            .create_activity(request, &rig, now)
            .map(|view| Self::envelope(owner, view))
    }

    pub fn current_owner(&self) -> Option<&SceneOwner> {
        self.tasks.current_owner()
    }

    /// Only the registered product room can identify a target. Initial binding and
    /// creation require a fresh observation. A preview can outlive the sample.
    pub(crate) fn teaching_red_block(
        &self, identity: &Value, activity: &str, c1: &MotionExecutionKernel, fresh_at: Option<Instant>,
    ) -> Option<Value> {
        use super::scene_contract::{EntityKind, SceneSurface};
        let owner = self.current_owner()?;
        if owner.identity.as_value() != *identity || owner.activity_id != activity {
            return None;
        }
        c1.registered_rig(&owner.identity, &owner.renderer).ok()?;
        let world = self.tasks.owner_observed_snapshot(owner)?;
        if world.surface != SceneSurface::ProductRug {
            return None;
        }
        if let Some(now) = fresh_at {
            let received = self.tasks.accepted_observation_time(owner).ok()??;
            if observed_age(now, received)? > super::scene_task::SCENE_OBSERVATION_FRESHNESS {
                return None;
            }
        }
        let target = world.entities.iter().find(|entity|
            entity.kind == EntityKind::Target && entity.entity_id == "red-block" && entity.revision > 0)?;
        Some(json!({"identity":identity,"activity_id":activity,"renderer":owner.renderer,"backend":owner.backend,
            "scene_instance_id":world.scene_instance_id,"layout_revision":world.layout_revision,
            "expected_target":{"entity_id":target.entity_id,"revision":target.revision}}))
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
            if let Some(id) = self.tasks.active_wave_id(&owner)? {
                Self::stop_wave(c1, &owner, id, now);
            }
            self.tasks.preempt(&owner, now)?;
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
        let renderer = RendererBinding::from_wire(&result["renderer"])?;
        let id = result["request_id"]
            .as_str()
            .expect("C1 returned its own request");
        let (execution, facts, bound) = c1.recovery_fact(identity, &renderer, id, now)?;
        self.tasks
            .recovery()
            .record_c1(identity, &renderer, id, &execution, &facts, bound, false)?;
        if let Some(owner) = self.tasks.current_owner().cloned().filter(|owner| {
            owner.identity.matches(identity)
                && owner.activity_id == activity_id
                && result["renderer"] == json!(owner.renderer)
        }) {
            self.tasks.remember_c1_receipt(&owner, &result)?;
        }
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
                || observed_age(now, received)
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
        let Some((owner, id)) = self.prepared_wave.clone().filter(|(owner, _)| {
            owner.identity.matches(identity)
                && self.tasks.current_owner() == Some(owner)
                && c1.registered_rig(identity, &owner.renderer).is_ok()
        }) else {
            return Ok(false);
        };
        // The caller has just accepted this exact renderer's sample. Compare it
        // before any unrelated journal write can interrupt or mask the evidence.
        self.tasks.advance_clock(now)?;
        if self.tasks.active_wave_id(&owner)? != Some(id.as_str()) {
            return Ok(false);
        }
        if self.check_wave_root_values(&owner, c1, now, false).is_err() {
            Self::stop_wave(c1, &owner, &id, now);
            self.prepared_wave = None;
            self.tasks.reject_wave_root(&owner, &id, now)?;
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
        // The kernel validates the full predecessor before exchanging owners. A
        // final archive write can fail after that exchange. Retire the old C1
        // at the exchange itself, independently of that write's outcome.
        let prepared = &mut self.prepared_wave;
        let view = self
            .tasks
            .bind_retiring(owner, predecessor, now, |old, wave| {
                if let Some(id) = wave {
                    Self::stop_wave(c1, old, id, now);
                }
                if prepared.as_ref().is_some_and(|(source, _)| source == old) {
                    *prepared = None;
                }
            })?;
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
        let still_live = self.tasks.active_wave_id(owner)?.map(str::to_owned);
        if let Some(id) = wave
            && still_live.as_deref() != Some(id.as_str())
        {
            let unissued = c1
                .status(&owner.identity, &Self::c1_request(owner, &id), now)
                .is_ok_and(|status| status["executed"] == false);
            Self::stop_wave(c1, owner, &id, now);
            if unissued {
                self.tasks.unclaimed_wave_stopped(owner, &id)?;
            }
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
                    c1.bind_scene_deadline(
                        &owner.identity,
                        &owner.renderer,
                        &request_id,
                        self.tasks.active_deadline(owner, id)?,
                        now,
                    )?;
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

    /// Re-read the issued step at the transport boundary after the durable write.
    pub fn refresh_claim_response(
        &mut self,
        owner: &SceneOwner,
        id: &str,
        view: &mut Value,
        c1: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<()> {
        let Some(original) = view["step"]["step_id"].as_str() else {
            return Ok(());
        };
        let current = self.status(owner, id, c1, now)?;
        if current["step"]["step_id"].as_str() != Some(original) {
            *view = current;
        } else {
            view["step"]["lease_remaining_ms"] = current["step"]["lease_remaining_ms"].clone();
            view["task_remaining_ms"] = current["task_remaining_ms"].clone();
        }
        Ok(())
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
        if let Some(wave_id) = self.tasks.stop_wave_id(owner, id)? {
            Self::stop_wave(c1, owner, wave_id, now);
        }
        let view = self.tasks.cancel(owner, id, now)?;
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
        self.tasks.check_restart_c1(c1, now)?;
        self.check_c1_request(identity, renderer, request_id)?;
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
        self.tasks.check_restart_c1(c1, now)?;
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
