//! Session-bound planning and admission of candidates for a registered virtual renderer.
#[path = "companion_motion_api.rs"]
mod execution_api;

use super::*;
use crate::companion::{
    CompanionContextSnapshot, CompanionIdentity, ExecutionRig, MOTION_CONTRACT_V2,
    MOTION_CONTRACT_VERSION, MotionExecutionKernel, RendererBinding, world_snapshot,
    world_snapshot_with_execution,
};
use serde::Deserialize;

struct ExecutionRequest {
    contract_version: &'static str,
    expected_identity: CompanionIdentity,
    renderer: RendererBinding,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanRequest {
    #[serde(default = "new_request_id")]
    request_id: String,
    learner_id: String,
    instruction: String,
    #[serde(default)]
    allow_remote_fallback: bool,
    #[serde(skip)]
    execution: Option<ExecutionRequest>,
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
        let mut fields = data
            .as_object()
            .cloned()
            .ok_or_else(|| anyhow!("动作规划请求格式无效"))?;
        // Presence matters: an explicit null or a partial envelope must never select legacy mode.
        let execution = match (
            fields.remove("contract_version"),
            fields.remove("expected_identity"),
            fields.remove("renderer"),
        ) {
            (None, None, None) => None,
            (Some(version), Some(owner), Some(renderer)) => {
                let contract_version = match version.as_str() {
                    Some(MOTION_CONTRACT_VERSION) => MOTION_CONTRACT_VERSION,
                    Some(MOTION_CONTRACT_V2) => MOTION_CONTRACT_V2,
                    _ => bail!("motion_contract_version"),
                };
                ensure!(
                    fields.contains_key("request_id"),
                    "motion_request_id_required"
                );
                let renderer = RendererBinding::from_wire(&renderer)?;
                ensure!(
                    ExecutionRig::contract_for_rig_version(&renderer.rig_version)
                        == Some(contract_version),
                    "motion_contract_version"
                );
                Some(ExecutionRequest {
                    contract_version,
                    expected_identity: CompanionIdentity::from_wire(&owner)?,
                    renderer,
                })
            }
            _ => bail!("motion_execution_envelope"),
        };
        let mut request: Self = serde_json::from_value(Value::Object(fields))
            .map_err(|_| anyhow!("动作规划请求格式无效"))?;
        request.execution = execution;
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

/// The kernel owns the request ID once admitted, including when the caller drops its future.
struct PlanReservation<'a> {
    runtime: &'a Mutex<MotionExecutionKernel>,
    execution: &'a ExecutionRequest,
    request_id: &'a str,
    pending: bool,
}

impl Drop for PlanReservation<'_> {
    fn drop(&mut self) {
        if self.pending
            && let Ok(mut kernel) = self.runtime.lock()
        {
            kernel.retire_plan(
                &self.execution.expected_identity,
                &self.execution.renderer,
                self.request_id,
                "planning_failed",
                Instant::now(),
            );
        }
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
        self.plan_companion_motion_inner(None, data).await
    }

    pub(super) async fn plan_companion_motion_with_execution(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        data: &Value,
    ) -> Result<Value> {
        self.plan_companion_motion_inner(Some(runtime), data).await
    }

    async fn plan_companion_motion_inner(
        &self,
        runtime: Option<&Mutex<MotionExecutionKernel>>,
        data: &Value,
    ) -> Result<Value> {
        let request = PlanRequest::parse(data)?;
        let execution = match &request.execution {
            Some(owner) => Some((
                owner,
                runtime.ok_or_else(|| anyhow!("motion_execution_runtime_required"))?,
            )),
            None => None,
        };
        let (identity, world_revision, rig_version, operation, _foreground, mut reservation) = {
            let _guard = self.control.lock().await;
            let identity = self.companion_motion_identity()?;
            if let Some((owner, _)) = execution {
                ensure!(
                    identity.matches(&owner.expected_identity)
                        && request.learner_id == identity.learner_id(),
                    "motion_identity_mismatch"
                );
            } else {
                ensure!(
                    request.learner_id == identity.learner_id(),
                    "动作请求只能使用当前学习者档案"
                );
                if let Some(runtime) = runtime {
                    // A cancelled future can free its provider slot just before its kernel
                    // reservation retires. Keep a legacy call out of bound cancellation's scope.
                    ensure!(
                        !runtime.lock().unwrap().is_plan_pending(
                            &identity,
                            &request.request_id,
                            Instant::now()
                        ),
                        "motion_request_in_flight"
                    );
                }
            }
            let preferences = {
                let stores = self.stores.lock().unwrap();
                stores[identity.namespace()]
                    .explicit_help_preferences_for_session(identity.session_id())?
                    .into_iter()
                    .take(3)
                    .map(|memory| json!({"content":s(&memory,"content")}))
                    .collect::<Vec<_>>()
            };
            let camera = self.camera.status();
            let (world, reservation) = match execution {
                Some((owner, runtime)) => {
                    let mut kernel = runtime.lock().unwrap();
                    let now = Instant::now();
                    kernel.reserve_plan(&identity, &owner.renderer, &request.request_id, now)?;
                    let world = world_snapshot_with_execution(&identity, &camera, &mut kernel, now);
                    let reservation = PlanReservation {
                        runtime,
                        execution: owner,
                        request_id: &request.request_id,
                        pending: true,
                    };
                    (world, Some(reservation))
                }
                None => (world_snapshot(Some(&identity), &camera, "lite"), None),
            };
            let world_revision = s(&world, "world_revision").to_owned();
            let rig_version = s(&world, "rig_version").to_owned();
            let mut context = json!({"world":world,"companion_preferences":preferences});
            if let Some(reservation) = &reservation {
                context["motion_execution_contract"] = if reservation.execution.contract_version
                    == MOTION_CONTRACT_VERSION
                {
                    json!({"contract_version":MOTION_CONTRACT_VERSION,"action":"wave","duration_ms":1200,
                        "root_motion":{"kind":"stay"},"keyframes":[]})
                } else {
                    let hint_age = context["world"]["virtual"]["observation"]["age_ms"].as_u64();
                    let starting_pose_hint = hint_age
                        .filter(|age| *age <= 250)
                        .map(|_| context["world"]["virtual"]["observation"]["joint_pose"].clone())
                        .unwrap_or(Value::Null);
                    json!({"contract_version":MOTION_CONTRACT_V2,
                        "named_actions":context["world"]["virtual"]["rig"]["named_actions"],
                        "keyframes":context["world"]["virtual"]["rig"]["keyframes"],
                        "duration_ms_range":[100,10000], "max_axis_degrees_per_second":120,
                        "root_motion":{"kind":"stay"},
                        "starting_pose_hint":starting_pose_hint,"starting_pose_hint_age_ms":hint_age,
                        "starting_pose_hint_advisory":true,"starting_pose_max_age_ms":250,
                        "starting_pose_source":"browser_renderer_report", "revalidate_live_start_on_claim":true})
                };
            }
            let snapshot = CompanionContextSnapshot::new(&identity, "motion_plan", context)?;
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
            (
                identity,
                world_revision,
                rig_version,
                operation,
                foreground,
                reservation,
            )
        };

        // Network/gate waits must never block profile changes or cancellation.
        let mut receipt = operation.await?;
        // Cleanup may hold control while waiting for the cancelled provider to
        // drain. Release this registered receipt on cancellation without first
        // acquiring that same lock.
        let _guard = receipt.wait_while_current(self.control.lock()).await?;
        let current = self.companion_motion_identity()?;
        ensure!(identity.matches(&current), "motion_result_stale_identity");
        let camera = self.camera.status();
        let mut delivery = reservation.as_mut().map(|reservation| {
            let runtime = reservation.runtime;
            (runtime.lock().unwrap(), reservation)
        });
        let current_world = match &mut delivery {
            Some((kernel, _)) => {
                world_snapshot_with_execution(&current, &camera, kernel, Instant::now())
            }
            None => world_snapshot(Some(&current), &camera, "lite"),
        };
        ensure!(
            current_world["world_revision"] == world_revision
                && current_world["rig_version"] == rig_version,
            "motion_result_stale_world"
        );
        let mut response = receipt.finish()?;
        let execution = match delivery {
            Some((mut kernel, reservation)) => {
                let execution = kernel.store_candidate(
                    &current,
                    &reservation.execution.renderer,
                    reservation.request_id,
                    response["plan"].clone(),
                    &world_revision,
                    &rig_version,
                    Instant::now(),
                )?;
                reservation.pending = false;
                execution
            }
            None => json!({
                "status":"planned_only", "executed":false,
                "virtual_only":true, "actuator_execution":false,
                "requires_renderer_binding":true
            }),
        };
        response["identity"] = identity.as_value();
        response["world_revision"] = world_revision.into();
        response["rig_version"] = rig_version.into();
        response["execution"] = execution;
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
