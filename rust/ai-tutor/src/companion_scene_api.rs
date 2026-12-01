//! Scene gateway for the single Workstation-owned execution registry.
//! Public advertisements and selection of the optional activity adapter belong to PM.
use super::*;
use crate::companion::{
    ActivitySceneCreate, SceneOwner, SceneRuntime, SceneSnapshot, SceneTaskIntent, SceneTaskKey,
};
use crate::store::{AnswerIdentity, SubmissionLookupV2};

enum SceneOperation {
    Bind(SceneOwner, Option<SceneOwner>, bool),
    Observe(SceneOwner, SceneSnapshot),
    Create(SceneTaskIntent),
    Claim(SceneTaskKey),
    Status(SceneTaskKey),
    Cancel(SceneTaskKey),
    Finish(SceneTaskKey, String),
    Recover(SceneTaskKey, SceneOwner),
}

impl SceneOperation {
    fn parse(operation: &str, data: &Value) -> Result<Self> {
        Ok(match operation {
            "bind" => {
                let owner = SceneOwner::from_envelope(
                    data,
                    if data.get("replaces_backend").is_some() {
                        &["replaces_backend"]
                    } else if data.get("replace_retired_renderer").is_some() {
                        ensure!(
                            data["replace_retired_renderer"] == true,
                            "scene_predecessor_mismatch"
                        );
                        &["replace_retired_renderer"]
                    } else {
                        &[]
                    },
                )?;
                let previous = data
                    .get("replaces_backend")
                    .map(SceneOwner::from_wire)
                    .transpose()?;
                Self::Bind(owner, previous, data["replace_retired_renderer"] == true)
            }
            "observe" => Self::Observe(
                SceneOwner::from_envelope(data, &["snapshot"])?,
                SceneSnapshot::from_wire(&data["snapshot"])?,
            ),
            "create" => Self::Create(SceneTaskIntent::from_wire(data)?),
            "claim" => Self::Claim(SceneTaskKey::from_wire(data)?),
            "status" => Self::Status(SceneTaskKey::from_wire(data)?),
            "cancel" => Self::Cancel(SceneTaskKey::from_wire(data)?),
            "finish" | "recover" => {
                let field = if operation == "finish" {
                    "step_id"
                } else {
                    "previous_owner"
                };
                SceneOwner::from_envelope(data, &["task_id", field])?;
                let mut key = data.clone();
                key.as_object_mut()
                    .expect("verified envelope")
                    .remove(field);
                let key = SceneTaskKey::from_wire(&key)?;
                if operation == "finish" {
                    let id = data[field]
                        .as_str()
                        .ok_or_else(|| anyhow!("scene_step_id"))?;
                    validate_request_id(id).map_err(|_| anyhow!("scene_step_id"))?;
                    Self::Finish(key, id.into())
                } else {
                    Self::Recover(key, SceneOwner::from_wire(&data[field])?)
                }
            }
            _ => bail!("scene_operation"),
        })
    }

    fn owner(&self) -> &SceneOwner {
        match self {
            Self::Bind(owner, _, _) | Self::Observe(owner, _) => owner,
            Self::Create(intent) => &intent.owner,
            Self::Claim(key)
            | Self::Status(key)
            | Self::Cancel(key)
            | Self::Finish(key, _)
            | Self::Recover(key, _) => &key.owner,
        }
    }
}

impl Workstation {
    /// Caller holds control. The opportunity names an accepted, live ordinary
    /// input in this exact activity, not a model-created identity or a copied
    /// answer receipt. Source words never enter the motion registry or reply.
    fn verify_scene_activity_source(&self, request: &ActivitySceneCreate) -> Result<Value> {
        let wire = request.owner.identity.as_value();
        let identity = AnswerIdentity {
            namespace: request.owner.identity.namespace().into(),
            learner_id: request.owner.identity.learner_id().into(),
            session_id: request.owner.identity.session_id().into(),
            learner_epoch: wire["learner_epoch"].as_i64().expect("validated identity"),
            generation: request.source.original_generation,
            activity_id: request.owner.activity_id.clone(),
        };
        // The caller already checked the selected session under control. Use
        // the Store's public transactional receipt API; do not bypass its live
        // event/turn and original-generation checks with a parallel SQL lookup.
        let stores = self.stores.lock().unwrap();
        let store = stores
            .get(&identity.namespace)
            .ok_or_else(|| anyhow!("scene_intent_source_unavailable"))?;
        let receipt = store
            .lookup_submission(&SubmissionLookupV2 {
                schema_version: 2,
                identity,
                client_submission_id: request.source.client_submission_id.clone(),
            })
            .map_err(|error| {
                if Store::submission_conflict(&error).is_some() {
                    anyhow!("scene_intent_source_unavailable")
                } else {
                    // A busy/corrupt/unavailable Store is not evidence that the
                    // source was revoked. Refuse fresh work without rewriting
                    // the task's last established execution outcome.
                    anyhow!("scene_intent_source_lookup_failed")
                }
            })?
            .ok_or_else(|| anyhow!("scene_intent_source_unavailable"))?;
        ensure!(
            receipt["status"] == "accepted"
                && receipt["kind"] == "turn"
                && receipt["request_id"] == request.opportunity_id
                && receipt["generation"] == wire["generation"],
            "scene_intent_source_unavailable"
        );
        Ok(json!({
            "request_id": receipt["request_id"],
            "event_id": receipt["event_id"],
            "event_version": receipt["event_version"],
        }))
    }

    /// Explicit adapter for the proposed activity-intent extension. The frozen
    /// legacy dispatcher continues to reject its extra fields until PM selects
    /// this helper on the existing create route and advertises the version.
    pub(in crate::server) async fn dispatch_companion_activity_scene_create(
        &self,
        motion: &Mutex<MotionExecutionKernel>,
        scenes: &Mutex<SceneRuntime>,
        data: &Value,
    ) -> Result<Value> {
        let request = ActivitySceneCreate::from_wire(data)?;
        let _control = self.control.lock().await;
        let (current, activity) = self.companion_motion_scope()?;
        ensure!(
            request.owner.identity.matches(&current),
            "motion_identity_mismatch"
        );
        ensure!(
            request.owner.activity_id == activity,
            "scene_activity_mismatch"
        );
        self.ensure_companion_motion_capture_idle()?;
        let source = self.verify_scene_activity_source(&request)?;
        let mut c1 = motion.lock().unwrap();
        let mut scenes = scenes.lock().unwrap();
        scenes.attach_recovery(&self.root.join("runtime/data/companion-scene.sqlite3"))?;
        let now = Instant::now();
        scenes.reconcile_context(&current, &activity, &mut c1, now)?;
        let mut result = scenes.create_activity(&request, &mut c1, now)?;
        result["source_event"] = source;
        Ok(result)
    }

    pub(in crate::server) async fn dispatch_companion_scene(
        &self,
        motion: &Mutex<MotionExecutionKernel>,
        scenes: &Mutex<SceneRuntime>,
        operation: &str,
        data: &Value,
    ) -> Result<Value> {
        let request = SceneOperation::parse(operation, data)?;
        // Stop shares the scoped C1 fast path: it does not queue behind model or
        // audio cleanup. The exact owner is still validated before either kernel.
        let _control = if matches!(request, SceneOperation::Cancel(_)) {
            None
        } else {
            Some(self.control.lock().await)
        };
        let (current, activity) = self.companion_motion_scope()?;
        ensure!(
            !activity.is_empty() && activity.len() <= 96,
            "scene_activity_required"
        );
        let owner = request.owner();
        ensure!(owner.identity.matches(&current), "motion_identity_mismatch");
        ensure!(owner.activity_id == activity, "scene_activity_mismatch");
        scenes
            .lock()
            .unwrap()
            .attach_recovery(&self.root.join("runtime/data/companion-scene.sqlite3"))?;
        // Read the retained reference under a short registry lock, then check
        // Store without holding either execution lock. Control prevents a new
        // activity being installed; a concurrent exact stop remains effective.
        let mut source_event = None;
        if let SceneOperation::Claim(key)
        | SceneOperation::Status(key)
        | SceneOperation::Finish(key, _) = &request
        {
            let source_request = scenes
                .lock()
                .unwrap()
                .activity_request(&key.owner, &key.task_id)?
                .cloned();
            if let Some(source_request) = source_request {
                match self.verify_scene_activity_source(&source_request) {
                    Ok(source) => source_event = Some(source),
                    Err(error) => {
                        if error.to_string() == "scene_intent_source_unavailable" {
                            let mut c1 = motion.lock().unwrap();
                            let mut scenes = scenes.lock().unwrap();
                            scenes.cancel(&key.owner, &key.task_id, &mut c1, Instant::now())?;
                        }
                        return Err(error);
                    }
                }
            }
        }
        if matches!(
            request,
            SceneOperation::Create(_) | SceneOperation::Claim(_)
        ) {
            self.ensure_companion_motion_capture_idle()?;
        }
        let mut c1 = motion.lock().unwrap();
        let mut scenes = scenes.lock().unwrap();
        let now = Instant::now();
        // A fast stop may wait while a new activity installs another owner.
        // Its captured scope can cancel only the exactly matching old task.
        if !matches!(request, SceneOperation::Cancel(_)) {
            scenes.reconcile_context(&current, &activity, &mut c1, now)?;
        }
        let mut result = match request {
            SceneOperation::Bind(owner, previous, replace_retired) => {
                // A fresh page cannot know a retired scene's learner or backend IDs.
                // Only a new, currently registered C1 renderer may replace that run.
                let retired = replace_retired
                    .then(|| scenes.current_owner().cloned())
                    .flatten()
                    .filter(|old| {
                        old.renderer != owner.renderer
                            && c1.registered_rig(&old.identity, &old.renderer).is_err()
                    });
                scenes.bind(&owner, previous.as_ref().or(retired.as_ref()), &mut c1, now)
            }
            SceneOperation::Observe(owner, snapshot) => {
                scenes.observe(&owner, snapshot, &mut c1, now)
            }
            SceneOperation::Create(intent) => scenes.create(&intent.owner, &intent, &mut c1, now),
            SceneOperation::Claim(key) => {
                let world =
                    planning_world_with_execution(&current, &self.camera.status(), &mut c1, now);
                let grant_time = Instant::now();
                let mut view = scenes.claim(
                    &key.owner,
                    &key.task_id,
                    &mut c1,
                    s(&world, "world_revision"),
                    s(&world, "rig_version"),
                    grant_time,
                )?;
                scenes.refresh_claim_response(
                    &key.owner,
                    &key.task_id,
                    &mut view,
                    &mut c1,
                    Instant::now(),
                )?;
                Ok(view)
            }
            SceneOperation::Status(key) => {
                let result = scenes.status(&key.owner, &key.task_id, &mut c1, now)?;
                // Recovery/retired-owner reads are technical facts, not fresh
                // learning evidence. Activity intents additionally require a
                // durable link to their originating submission before publishing.
                if result["status"] == "completed"
                    && result["read_only"] != true
                    && source_event.is_none()
                    && scenes.current_owner() == Some(&key.owner)
                {
                    self.persist_scene_demonstration(
                        &mut scenes, &mut c1, &key.owner, &key.task_id, now,
                    )?;
                }
                Ok(result)
            }
            SceneOperation::Cancel(key) => scenes.cancel(&key.owner, &key.task_id, &mut c1, now),
            SceneOperation::Finish(key, step) => {
                let result = scenes.finish(&key.owner, &key.task_id, &step, &mut c1, now)?;
                if result["status"] == "completed"
                    && result["read_only"] != true
                    && source_event.is_none()
                    && scenes.current_owner() == Some(&key.owner)
                {
                    self.persist_scene_demonstration(
                        &mut scenes, &mut c1, &key.owner, &key.task_id, now,
                    )?;
                }
                Ok(result)
            }
            SceneOperation::Recover(key, previous) => {
                scenes.recover(&key.owner, &previous, &key.task_id, now)
            }
        }?;
        if let Some(source) = source_event {
            result["source_event"] = source;
        }
        Ok(result)
    }

    pub(in crate::server) async fn claim_companion_motion_with_scene(
        &self,
        motion: &Mutex<MotionExecutionKernel>,
        scenes: &Mutex<SceneRuntime>,
        data: &Value,
    ) -> Result<Value> {
        let renderer = RendererBinding::from_wire(&data["renderer"])?;
        let expected = CompanionIdentity::from_wire(&data["expected_identity"])?;
        let id = data["request_id"]
            .as_str()
            .ok_or_else(|| anyhow!("motion_request_id"))?;
        validate_request_id(id)?;
        let _control = self.control.lock().await;
        let (current, activity) = self.companion_motion_scope()?;
        ensure!(expected.matches(&current), "motion_identity_mismatch");
        self.ensure_companion_motion_capture_idle()?;
        // Scene preparation and the actual C1 grant are separate HTTP requests.
        // A source can be withdrawn between them without changing generation.
        // Resolve only this exact prepared wave, never an unrelated C1 owner.
        let scene_source = scenes
            .lock()
            .unwrap()
            .activity_for_c1_step(&current, &renderer, id)
            .map(|(task_id, request)| (task_id.to_owned(), request.clone()));
        if let Some((task_id, request)) = scene_source
            && let Err(error) = self.verify_scene_activity_source(&request)
        {
            if error.to_string() == "scene_intent_source_unavailable" {
                let mut c1 = motion.lock().unwrap();
                let mut scenes = scenes.lock().unwrap();
                scenes.cancel(&request.owner, &task_id, &mut c1, Instant::now())?;
            }
            return Err(error);
        }
        let mut c1 = motion.lock().unwrap();
        c1.registered_rig(&current, &renderer)?;
        let mut scenes = scenes.lock().unwrap();
        scenes.attach_recovery(&self.root.join("runtime/data/companion-scene.sqlite3"))?;
        let now = Instant::now();
        let world = planning_world_with_execution(&current, &self.camera.status(), &mut c1, now);
        // Both kernels evaluate the same final instant after world construction.
        // Waiting for camera/world facts cannot consume an unchecked scene lease.
        let grant_time = Instant::now();
        scenes.reconcile_context(&current, &activity, &mut c1, grant_time)?;
        scenes.check_c1_admission(&current, &activity, &renderer, id, &mut c1, grant_time)?;
        let mut grant = c1.claim(
            &current,
            data,
            s(&world, "world_revision"),
            s(&world, "rig_version"),
            grant_time,
        )?;
        scenes.record_c1_grant(&current, &renderer, &mut grant, &mut c1, grant_time)?;
        Ok(grant)
    }

    pub(in crate::server) async fn observe_companion_renderer_with_scene(
        &self,
        motion: &Mutex<MotionExecutionKernel>,
        scenes: &Mutex<SceneRuntime>,
        data: &Value,
    ) -> Result<Value> {
        let _control = self.control.lock().await;
        let (current, activity) = self.companion_motion_scope()?;
        let mut c1 = motion.lock().unwrap();
        let mut scenes = scenes.lock().unwrap();
        let now = Instant::now();
        // Reject an invalid old identity before touching the current scene task.
        let mut result = c1.observe(&current, data, now)?;
        // Every accepted root sample must reach its matching wave before any
        // fallible recovery checkpoint. A failed, unrelated journal write must
        // not let a later sample overwrite evidence that revoked this wave.
        if scenes.observe_c1_witness(&current, &mut c1, now)? {
            result["scene_wave_revoked"] = json!(true);
        }
        scenes.reconcile_context(&current, &activity, &mut c1, now)?;
        Ok(result)
    }

    pub(in crate::server) async fn register_companion_renderer_with_scene(
        &self,
        motion: &Mutex<MotionExecutionKernel>,
        scenes: &Mutex<SceneRuntime>,
        data: &Value,
    ) -> Result<Value> {
        let _control = self.control.lock().await;
        let (current, activity) = self.companion_motion_scope()?;
        let (result, pending) = {
            let mut c1 = motion.lock().unwrap();
            let mut scenes = scenes.lock().unwrap();
            scenes.attach_recovery(&self.root.join("runtime/data/companion-scene.sqlite3"))?;
            let now = Instant::now();
            let pending = c1.pending_plans();
            let result = c1.register(&current, data, now)?;
            scenes.reconcile_context(&current, &activity, &mut c1, now)?;
            (result, pending)
        };
        if result["replay"] == false {
            for (owner, id) in pending {
                self.provider.cancel_motion(&id, &owner);
            }
        }
        Ok(result)
    }

    /// Polling a C1 wave also enforces the enclosing scene step's original lease.
    pub(in crate::server) async fn companion_execution_status_with_scene(
        &self,
        motion: &Mutex<MotionExecutionKernel>,
        scenes: &Mutex<SceneRuntime>,
        data: &Value,
    ) -> Result<Value> {
        let _control = self.control.lock().await;
        let (current, activity) = self.companion_motion_scope()?;
        let mut c1 = motion.lock().unwrap();
        let mut scenes = scenes.lock().unwrap();
        scenes.attach_recovery(&self.root.join("runtime/data/companion-scene.sqlite3"))?;
        let now = Instant::now();
        // Parsing status first prevents stale or malformed clients from mutating
        // a newer owner. Read again after reconcile to expose current authority.
        if let Err(error) = c1.status(&current, data, now) {
            if matches!(
                error.to_string().as_str(),
                "motion_renderer_unregistered"
                    | "motion_renderer_mismatch"
                    | "motion_candidate_unknown"
            ) {
                // The live parser can stop at an absent mount before checking
                // the original contract/rig pair or request ID. Recovery must
                // perform those checks independently and grants no authority.
                const FIELDS: [&str; 4] = [
                    "contract_version",
                    "expected_identity",
                    "renderer",
                    "request_id",
                ];
                ensure!(
                    data.as_object()
                        .is_some_and(|object| object.len() == FIELDS.len()
                            && FIELDS.iter().all(|key| object.contains_key(*key))),
                    "motion_execution_fields"
                );
                let expected = CompanionIdentity::from_wire(&data["expected_identity"])?;
                ensure!(expected.matches(&current), "motion_identity_mismatch");
                let renderer = RendererBinding::from_wire(&data["renderer"])?;
                ensure!(
                    data["contract_version"].as_str()
                        == ExecutionRig::contract_for_rig_version(&renderer.rig_version),
                    "motion_contract_version"
                );
                let id = data["request_id"]
                    .as_str()
                    .ok_or_else(|| anyhow!("motion_request_id"))?;
                validate_request_id(id)?;
                if let Some(facts) = scenes.recover_c1(&current, &renderer, id)? {
                    return Ok(facts);
                }
            }
            return Err(error);
        }
        scenes.reconcile_context(&current, &activity, &mut c1, now)?;
        c1.status(&current, data, now)
    }

    /// PM/C call at the same host lifecycle boundaries as existing C1 invalidation.
    pub(in crate::server) fn invalidate_companion_execution_with_scene(
        &self,
        motion: &Mutex<MotionExecutionKernel>,
        scenes: &Mutex<SceneRuntime>,
        reason: &str,
    ) {
        let mut c1 = motion.lock().unwrap();
        let mut scenes = scenes.lock().unwrap();
        let now = Instant::now();
        let _ = scenes.preempt(&mut c1, now);
        c1.invalidate(reason, now);
    }
}
