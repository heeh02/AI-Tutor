//! Proposed scene gateway. PM supplies the single Workstation-owned registry;
//! no route in this file changes the existing public capability advertisement.
use super::*;
use crate::companion::{SceneOwner, SceneRuntime, SceneSnapshot, SceneTaskIntent, SceneTaskKey};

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
        match request {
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
                scenes.claim(
                    &key.owner,
                    &key.task_id,
                    &mut c1,
                    s(&world, "world_revision"),
                    s(&world, "rig_version"),
                    grant_time,
                )
            }
            SceneOperation::Status(key) => scenes.status(&key.owner, &key.task_id, &mut c1, now),
            SceneOperation::Cancel(key) => scenes.cancel(&key.owner, &key.task_id, &mut c1, now),
            SceneOperation::Finish(key, step) => {
                scenes.finish(&key.owner, &key.task_id, &step, &mut c1, now)
            }
            SceneOperation::Recover(key, previous) => {
                scenes.recover(&key.owner, &previous, &key.task_id, now)
            }
        }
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
        let mut c1 = motion.lock().unwrap();
        c1.registered_rig(&current, &renderer)?;
        let mut scenes = scenes.lock().unwrap();
        let now = Instant::now();
        let world = planning_world_with_execution(&current, &self.camera.status(), &mut c1, now);
        // Both kernels evaluate the same final instant after world construction.
        // Waiting for camera/world facts cannot consume an unchecked scene lease.
        let grant_time = Instant::now();
        scenes.reconcile_context(&current, &activity, &mut c1, grant_time)?;
        scenes.check_c1_admission(&current, &activity, &renderer, id, &mut c1, grant_time)?;
        c1.claim(
            &current,
            data,
            s(&world, "world_revision"),
            s(&world, "rig_version"),
            grant_time,
        )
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
        scenes.reconcile_context(&current, &activity, &mut c1, now)?;
        if scenes.observe_c1_witness(&current, &mut c1, now)? {
            result["scene_wave_revoked"] = json!(true);
        }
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
        let now = Instant::now();
        // Parsing status first prevents stale or malformed clients from mutating
        // a newer owner. Read again after reconcile to expose current authority.
        c1.status(&current, data, now)?;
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
