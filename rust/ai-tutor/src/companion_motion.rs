//! Session-bound planning only. No plan here is a renderer or device command.
use super::*;
use crate::companion::{CompanionContextSnapshot, CompanionIdentity, world_snapshot};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanRequest {
    #[serde(default = "new_request_id")]
    request_id: String,
    learner_id: String,
    instruction: String,
    #[serde(default)]
    allow_remote_fallback: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelRequest {
    request_id: String,
}

fn new_request_id() -> String {
    uid("motion")
}

fn validate_request_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 96
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte)),
        "动作请求编号无效"
    );
    Ok(())
}

impl PlanRequest {
    fn parse(data: &Value) -> Result<Self> {
        let mut request: Self =
            serde_json::from_value(data.clone()).map_err(|_| anyhow!("动作规划请求格式无效"))?;
        validate_request_id(&request.request_id)?;
        request.instruction = request.instruction.trim().to_owned();
        ensure!(
            (1..=300).contains(&request.instruction.chars().count()),
            "动作说明长度不符合要求"
        );
        ensure!(
            !request.learner_id.is_empty() && request.learner_id.len() <= 128,
            "动作请求学习者无效"
        );
        Ok(request)
    }
}

impl Workstation {
    // Call with control held so a profile/session transition cannot race the
    // identity read, provider registration or final stale-result check.
    fn companion_motion_identity(&self) -> Result<CompanionIdentity> {
        ensure!(!self.shutting_down.load(Ordering::SeqCst), "应用正在关闭");
        let (namespace, sid) = self
            .current
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow!("请先选择当前学习活动"))?;
        let stores = self.stores.lock().unwrap();
        let store = &stores[&namespace];
        let session = store.session(&sid)?;
        ensure!(s(&session, "status") != "finished", "当前活动已经结束");
        let learner = store.learner(s(&session, "learner_id"))?;
        CompanionIdentity::from_session(&namespace, &session, &learner)
    }

    pub(super) async fn plan_companion_motion(&self, data: &Value) -> Result<Value> {
        let request = PlanRequest::parse(data)?;
        let (identity, world_revision, rig_version, operation, _foreground) = {
            let _guard = self.control.lock().await;
            let identity = self.companion_motion_identity()?;
            ensure!(
                request.learner_id == identity.learner_id(),
                "动作请求只能使用当前学习者档案"
            );
            let preferences = {
                let stores = self.stores.lock().unwrap();
                stores[identity.namespace()]
                    .explicit_help_preferences_for_session(identity.session_id())?
                    .into_iter()
                    .take(3)
                    .map(|memory| json!({"content":s(&memory,"content")}))
                    .collect::<Vec<_>>()
            };
            let world = world_snapshot(Some(&identity), &self.camera.status(), "lite");
            let world_revision = world["world_revision"].clone();
            let rig_version = world["rig_version"].clone();
            let snapshot = CompanionContextSnapshot::new(
                &identity,
                "motion_plan",
                json!({"world":world,"companion_preferences":preferences}),
            )?;
            // Registration is synchronous and participates in cancel_turn's
            // control lock. A new session cannot miss this in-flight call.
            let operation = self.provider.start_motion(
                &request.request_id,
                &request.instruction,
                snapshot,
                request.allow_remote_fallback,
            )?;
            // Shutdown can set its flag while this control guard is held. If
            // its early cancellation ran before registration, retire the new
            // unpolled request before it can invoke either provider.
            ensure!(!self.shutting_down.load(Ordering::SeqCst), "应用正在关闭");
            let foreground = self.memory_worker.foreground();
            (identity, world_revision, rig_version, operation, foreground)
        };

        // Network/gate waits must never block profile changes or cancellation.
        let mut receipt = operation.await?;
        // Cleanup may hold control while waiting for the cancelled provider to
        // drain. Release this registered receipt on cancellation without first
        // acquiring that same lock.
        let _guard = receipt.wait_while_current(self.control.lock()).await?;
        let current = self.companion_motion_identity()?;
        ensure!(identity.matches(&current), "motion_result_stale_identity");
        let current_world = world_snapshot(Some(&current), &self.camera.status(), "lite");
        ensure!(
            current_world["world_revision"] == world_revision
                && current_world["rig_version"] == rig_version,
            "motion_result_stale_world"
        );
        let mut response = receipt.finish()?;
        response["identity"] = identity.as_value();
        response["world_revision"] = world_revision;
        response["rig_version"] = rig_version;
        response["execution"] = json!({
            "status":"planned_only", "executed":false,
            "virtual_only":true, "actuator_execution":false,
            "requires_renderer_binding":true
        });
        Ok(response)
    }

    pub(super) async fn cancel_companion_motion(&self, data: &Value) -> Result<Value> {
        let request: CancelRequest =
            serde_json::from_value(data.clone()).map_err(|_| anyhow!("动作取消请求格式无效"))?;
        validate_request_id(&request.request_id)?;
        let _guard = self.control.lock().await;
        let identity = self.companion_motion_identity()?;
        let cancelled = self.provider.cancel_motion(&request.request_id, &identity);
        Ok(json!({"cancelled":cancelled,"request_id":request.request_id}))
    }
}

#[cfg(test)]
#[path = "companion_motion_tests.rs"]
mod tests;
