//! C1 handlers over one explicitly supplied Workstation-owned execution kernel.
//!
//! These methods are connected to the production Workstation/router in the v1.2
//! baseline. The explicitly supplied runtime also supports deterministic tests.
use super::*;
use crate::companion::{MotionExecutionKernel, planning_world_with_execution};

impl Workstation {
    async fn with_companion_execution<F>(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        data: &Value,
        operation: F,
    ) -> Result<Value>
    where
        F: FnOnce(&mut MotionExecutionKernel, &CompanionIdentity, &Value, Instant) -> Result<Value>,
    {
        let _guard = self.control.lock().await;
        let identity = self.companion_motion_identity()?;
        let mut kernel = runtime.lock().unwrap();
        operation(&mut kernel, &identity, data, Instant::now())
    }

    pub(in crate::server) async fn register_companion_renderer(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        data: &Value,
    ) -> Result<Value> {
        let _guard = self.control.lock().await;
        let identity = self.companion_motion_identity()?;
        let (result, pending) = {
            let mut kernel = runtime.lock().unwrap();
            let pending = kernel.pending_plans();
            // Validate identity, rig and predecessor before cancelling anything.
            let result = kernel.register(&identity, data, Instant::now())?;
            (result, pending)
        };
        if result["replay"] == false {
            for (owner, request_id) in pending {
                // A remount must also prevent a cancelled local attempt from
                // starting a permitted remote fallback on the retired binding.
                self.provider.cancel_motion(&request_id, &owner);
            }
        }
        Ok(result)
    }

    pub(in crate::server) async fn claim_companion_motion(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        data: &Value,
    ) -> Result<Value> {
        self.with_companion_execution(runtime, data, |kernel, identity, data, now| {
            self.ensure_companion_motion_capture_idle()?;
            let world = planning_world_with_execution(identity, &self.camera.status(), kernel, now);
            kernel.claim(
                identity,
                data,
                s(&world, "world_revision"),
                s(&world, "rig_version"),
                Instant::now(),
            )
        })
        .await
    }

    pub(in crate::server) async fn observe_companion_renderer(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        data: &Value,
    ) -> Result<Value> {
        self.with_companion_execution(runtime, data, |kernel, identity, data, now| {
            kernel.observe(identity, data, now)
        })
        .await
    }

    pub(in crate::server) async fn receipt_companion_motion(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        data: &Value,
    ) -> Result<Value> {
        self.with_companion_execution(runtime, data, |kernel, identity, data, now| {
            kernel.receipt(identity, data, now)
        })
        .await
    }

    pub(in crate::server) async fn cancel_companion_execution(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        data: &Value,
    ) -> Result<Value> {
        self.cancel_companion_execution_inner(runtime, None, data)
            .await
    }

    pub(in crate::server) async fn cancel_companion_execution_with_scene(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        scenes: &Mutex<crate::companion::SceneRuntime>,
        data: &Value,
    ) -> Result<Value> {
        self.cancel_companion_execution_inner(runtime, Some(scenes), data)
            .await
    }

    async fn cancel_companion_execution_inner(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        scenes: Option<&Mutex<crate::companion::SceneRuntime>>,
        data: &Value,
    ) -> Result<Value> {
        let identity = self.companion_motion_identity()?;
        // Validate the full identity/mount envelope before touching the provider.
        // Cancellation cannot wait behind asynchronous control cleanup: a local
        // failure could otherwise start remote fallback before we retire it.
        // Keep the kernel guard until synchronous provider cancellation finishes.
        // Admission also checks this guard, preventing a reused legacy request ID
        // from entering the gap between revocation and provider cancellation.
        let mut kernel = runtime.lock().unwrap();
        let mut scenes = scenes.map(|runtime| runtime.lock().unwrap());
        let now = Instant::now();
        let pending = kernel.pending_plans();
        let mut result = kernel.cancel(&identity, data, now)?;
        // A legacy planner can reuse a retired provider request ID. Only the
        // transition of this bound planning reservation may cancel that slot.
        let cancel_provider = result
            .as_object_mut()
            .and_then(|value| value.remove("planning_cancel_required"))
            == Some(Value::Bool(true));
        let cancelled = if result["renderer_retired"] == true {
            let mut cancelled = false;
            for (owner, request_id) in pending {
                cancelled |= self.provider.cancel_motion(&request_id, &owner);
            }
            cancelled
        } else {
            cancel_provider
                && self
                    .provider
                    .cancel_motion(s(data, "request_id"), &identity)
        };
        result["planning_cancelled"] = json!(cancelled);
        if let Some(scenes) = &mut scenes {
            scenes.after_c1_cancel(
                &identity,
                &RendererBinding::from_wire(&data["renderer"])?,
                data["request_id"].as_str(),
                result["renderer_retired"] == true,
                &mut kernel,
                now,
            )?;
        }
        Ok(result)
    }

    pub(in crate::server) async fn companion_execution_status(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        data: &Value,
    ) -> Result<Value> {
        self.with_companion_execution(runtime, data, |kernel, identity, data, now| {
            kernel.status(identity, data, now)
        })
        .await
    }

    /// Host invalidation hook: call at lifecycle boundaries before asynchronous
    /// cleanup. It revokes authority; it does not assert the browser has stopped.
    pub(in crate::server) fn invalidate_companion_execution(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        reason: &str,
    ) {
        runtime.lock().unwrap().invalidate(reason, Instant::now());
    }
}
