//! Opt-in bounded composition of server-held C1 v2 candidates. A group's next plan is
//! visible so the renderer can measure its starting pose. Only a C1 kernel claim grants it.
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    CompanionIdentity, ExecutionRig, MOTION_CONTRACT_V2, MotionExecutionKernel, RendererBinding,
    execution::StopRule,
    execution_capabilities::CANDIDATE_WINDOW,
    motion::{LITE_RIG_VERSION, valid_motion_id},
    trajectory::{START_POSE_FRESHNESS, observed_age},
};

pub const MOTION_SEQUENCE_VERSION: &str = "companion_motion_sequence_v1";
pub const MIN_SEQUENCE_NODES: usize = 2;
pub const MAX_SEQUENCE_NODES: usize = 4;
pub const MAX_SEQUENCE_DURATION_MS: u32 = 12_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum SequenceState {
    AwaitingObservation,
    Authorized,
    Started,
    Completed,
    Cancelled,
    Interrupted,
    Retired,
    CandidateExpired,
    StartExpired,
    StartRejected,
    RevokedUnconfirmed,
    ExpiredUnconfirmed,
}

impl SequenceState {
    fn live(self) -> bool {
        matches!(self, Self::Authorized | Self::Started)
    }
}

#[derive(Debug)]
struct ActiveSegment {
    index: usize,
    execution_id: String,
    observation_seq: u64,
    receipt_deadline: Instant,
}

#[derive(Debug, Serialize)]
struct SegmentCompletion {
    segment_index: usize,
    request_id: String,
    execution_id: String,
    receipt_seq: u64,
    source: &'static str,
}

#[derive(Debug)]
pub struct MotionSequence {
    id: String,
    identity: CompanionIdentity,
    renderer: RendererBinding,
    world_revision: String,
    nodes: Vec<Value>,
    total_duration_ms: u32,
    state: SequenceState,
    reason: Option<String>,
    ready_since: Instant,
    observation_floor: u64,
    completed: Vec<SegmentCompletion>,
    active: Option<ActiveSegment>,
}

impl MotionSequence {
    /// The caller holds the workstation's control and kernel locks and supplies only
    /// normalized plans taken from server-side model reservations. Client input is never a plan.
    pub fn compile(
        sequence_id: &str,
        model_plans: Vec<Value>,
        identity: &CompanionIdentity,
        renderer: &RendererBinding,
        rig: &ExecutionRig,
        world_revision: &str,
        kernel: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<Self> {
        ensure!(valid_motion_id(sequence_id), "motion_sequence_id");
        ensure!(
            (MIN_SEQUENCE_NODES..=MAX_SEQUENCE_NODES).contains(&model_plans.len()),
            "motion_sequence_node_count"
        );
        ensure!(
            !world_revision.is_empty() && world_revision.len() <= 128,
            "motion_result_stale_world"
        );
        let registered = kernel.registered_rig(identity, renderer)?;
        ensure!(&registered == rig, "motion_sequence_rig_mismatch");
        ensure!(
            ExecutionRig::contract_for_rig_version(registered.rig_version())
                == Some(MOTION_CONTRACT_V2),
            "motion_sequence_contract"
        );

        let digest = Sha256::digest(sequence_id.as_bytes());
        let mut nodes = Vec::with_capacity(model_plans.len());
        let mut total_duration_ms = 0;
        for (index, source) in model_plans.iter().enumerate() {
            let compiled = registered.compile_candidate(source).map_err(|rejection| {
                anyhow::Error::new(rejection.in_segment(index))
                    .context("motion_sequence_segment_invalid")
            })?;
            let mut plan = compiled.into_value()?;
            let duration = plan["duration_ms"]
                .as_u64()
                .expect("compiled duration is a u32") as u32;
            total_duration_ms += duration;
            ensure!(
                total_duration_ms <= MAX_SEQUENCE_DURATION_MS,
                "motion_sequence_duration"
            );
            // A planning request is already tombstoned. The child gets a fresh, bounded
            // identifier on this mount, independent of an untrusted model's temporary ID.
            plan["plan_id"] = json!(format!("seq-{digest:x}-{index}"));
            nodes.push(plan);
        }
        // An observation used while the models were planning is never a segment capture.
        let observation_floor = match kernel.sequence_observation(identity, renderer, now) {
            Ok((seq, _, _)) => seq,
            Err(error) if error.to_string() == "motion_observation_required" => 0,
            Err(error) => return Err(error),
        };
        Ok(Self {
            id: sequence_id.to_owned(),
            identity: identity.clone(),
            renderer: renderer.clone(),
            world_revision: world_revision.to_owned(),
            nodes,
            total_duration_ms,
            state: SequenceState::AwaitingObservation,
            reason: None,
            ready_since: now,
            observation_floor,
            completed: Vec::new(),
            active: None,
        })
    }

    fn check_owner(&self, current: &CompanionIdentity, renderer: &RendererBinding) -> Result<()> {
        ensure!(self.identity.matches(current), "motion_identity_mismatch");
        ensure!(self.renderer == *renderer, "motion_renderer_mismatch");
        Ok(())
    }

    /// The gateway checks the durable C1 tombstone for this already compiled child
    /// before granting it. Looking up its ID does not select or advance a segment.
    pub fn segment_request_id(&self, index: usize) -> Result<&str> {
        let node = self
            .nodes
            .get(index)
            .ok_or_else(|| anyhow!("motion_sequence_segment_order"))?;
        Ok(node["plan_id"].as_str().expect("compiled child id"))
    }

    fn child_request(&self, index: usize) -> Value {
        json!({"contract_version":MOTION_CONTRACT_V2, "expected_identity":self.identity.as_value(),
            "renderer":self.renderer, "request_id":self.nodes[index]["plan_id"]})
    }

    fn stop(&mut self, state: SequenceState, reason: &str) {
        self.state = state;
        self.reason = Some(reason.to_owned());
    }

    fn accept_kernel_fact(&mut self, kernel: &MotionExecutionKernel, fact: &Value) -> Result<()> {
        let active = self
            .active
            .as_ref()
            .ok_or_else(|| anyhow!("motion_sequence_execution_mismatch"))?;
        let index = active.index;
        ensure!(
            index == self.completed.len()
                && fact["request_id"] == self.nodes[index]["plan_id"]
                && fact["execution_id"] == active.execution_id
                && fact["renderer"] == json!(self.renderer)
                && fact["identity"] == self.identity.as_value(),
            "motion_sequence_execution_mismatch"
        );
        self.reason = fact["reason"].as_str().map(str::to_owned);
        self.state = match fact["status"].as_str() {
            Some("authorized") => SequenceState::Authorized,
            Some("started") => SequenceState::Started,
            Some("revoked_unconfirmed") => SequenceState::RevokedUnconfirmed,
            Some("expired_unconfirmed") => SequenceState::ExpiredUnconfirmed,
            Some("interrupted") => SequenceState::Interrupted,
            Some("completed") => {
                let receipt = &fact["last_receipt"];
                let seq = receipt["receipt_seq"]
                    .as_u64()
                    .filter(|value| *value > 0)
                    .ok_or_else(|| anyhow!("motion_sequence_receipt_unconfirmed"))?;
                ensure!(
                    receipt["status"] == "completed"
                        && receipt["source"] == "browser_renderer_report"
                        && fact["source"] == "browser_renderer_report"
                        && fact["receipt_seq"] == seq,
                    "motion_sequence_receipt_unconfirmed"
                );
                let request_id = self.nodes[index]["plan_id"]
                    .as_str()
                    .expect("compiled child id");
                let completed_at = kernel
                    .sequence_completed_at(&self.identity, &self.renderer, request_id)
                    .ok_or_else(|| anyhow!("motion_sequence_receipt_unconfirmed"))?;
                self.completed.push(SegmentCompletion {
                    segment_index: index,
                    request_id: request_id.to_owned(),
                    execution_id: active.execution_id.clone(),
                    receipt_seq: seq,
                    source: "browser_renderer_report",
                });
                self.observation_floor = active.observation_seq;
                self.active = None;
                if self.completed.len() == self.nodes.len() {
                    SequenceState::Completed
                } else {
                    // A delayed status read must not open a fresh ten-second candidate window.
                    self.ready_since = completed_at;
                    SequenceState::AwaitingObservation
                }
            }
            _ => bail!("motion_sequence_execution_mismatch"),
        };
        Ok(())
    }

    fn sync(&mut self, kernel: &mut MotionExecutionKernel, now: Instant) -> Result<()> {
        if let Some(active) = &self.active
            && (self.state.live() || self.state == SequenceState::RevokedUnconfirmed)
        {
            let request = self.child_request(active.index);
            match kernel.status(&self.identity, &request, now) {
                Ok(fact) => self.accept_kernel_fact(kernel, &fact)?,
                Err(error)
                    if matches!(
                        error.to_string().as_str(),
                        "motion_renderer_mismatch"
                            | "motion_renderer_unregistered"
                            | "motion_renderer_retired"
                            | "motion_candidate_unknown"
                    ) =>
                {
                    // An immediately preceding same-identity mount can still have an exact
                    // read-only receipt. Later replacements may retain no fact for this execution.
                    let world = kernel.world_projection(&self.identity, now);
                    let fact = [&world["active_plan"], &world["previous_mount_action"]]
                        .into_iter()
                        .find(|v| {
                            v["request_id"] == request["request_id"]
                                && v["execution_id"] == active.execution_id
                                && v["renderer"] == request["renderer"]
                                && v["identity"] == self.identity.as_value()
                        });
                    if let Some(fact) = fact {
                        self.accept_kernel_fact(kernel, fact)?;
                    } else {
                        self.stop(SequenceState::RevokedUnconfirmed, "renderer_unavailable");
                    }
                }
                Err(error) => return Err(error),
            }
        }
        if self.state == SequenceState::AwaitingObservation {
            if kernel
                .registered_rig(&self.identity, &self.renderer)
                .is_err()
            {
                self.stop(SequenceState::Retired, "renderer_unavailable");
            } else if now.saturating_duration_since(self.ready_since) >= CANDIDATE_WINDOW {
                self.stop(SequenceState::CandidateExpired, "candidate_expired");
            }
        }
        Ok(())
    }

    fn view(&self) -> Value {
        let next =
            (self.state == SequenceState::AwaitingObservation).then_some(self.completed.len());
        let live = self.active.as_ref().filter(|_| self.state.live());
        let last_execution = self
            .active
            .as_ref()
            .map(|child| &child.execution_id)
            .or_else(|| self.completed.last().map(|segment| &segment.execution_id));
        json!({
            "sequence_version":MOTION_SEQUENCE_VERSION, "sequence_id":self.id,
            "identity":self.identity.as_value(), "renderer":self.renderer, "status":self.state,
            "completed_prefix":self.completed.len(), "completed_segments":self.completed,
            "segment_count":self.nodes.len(), "total_duration_ms":self.total_duration_ms,
            "next_segment_index":next, "next_plan":next.map(|index| &self.nodes[index]),
            "active_segment_index":live.map(|child|child.index),
            "active_execution_id":live.map(|child|&child.execution_id), "last_execution_id":last_execution,
            "reason":self.reason, "virtual_only":true, "actuator_execution":false
        })
    }

    /// Snapshot a retired mount when its kernel records have already been replaced.
    /// Only previously accepted receipts survive. An outstanding child has an unknown outcome.
    pub fn archived_view(&self) -> Value {
        let mut view = self.view();
        match self.state {
            SequenceState::AwaitingObservation => {
                view["status"] = json!(SequenceState::Retired);
                view["reason"] = json!("renderer_unavailable");
            }
            SequenceState::Authorized | SequenceState::Started => {
                view["status"] = json!(SequenceState::RevokedUnconfirmed);
                view["reason"] = json!("renderer_unavailable");
            }
            _ => {}
        }
        view["next_plan"] = Value::Null;
        view["next_segment_index"] = Value::Null;
        view["active_segment_index"] = Value::Null;
        view["active_execution_id"] = Value::Null;
        view
    }

    /// A receipt adapter uses the Core-issued ID to reconcile its group under the same lock
    /// that accepted the receipt. The status path can also reconcile after a lost HTTP response.
    pub fn observes_execution(&self, execution_id: &str) -> bool {
        self.active
            .as_ref()
            .is_some_and(|child| child.execution_id == execution_id)
    }

    /// Reconcile status first. A revoked child's actual interruption can still be reported
    /// during its original lease; retaining the group briefly lets that fact refine the outcome.
    pub fn can_archive(&self, now: Instant) -> bool {
        match self.state {
            SequenceState::AwaitingObservation
            | SequenceState::Authorized
            | SequenceState::Started => false,
            SequenceState::RevokedUnconfirmed => self
                .active
                .as_ref()
                .is_none_or(|child| now >= child.receipt_deadline),
            _ => true,
        }
    }

    pub fn status(
        &mut self,
        kernel: &mut MotionExecutionKernel,
        current: &CompanionIdentity,
        renderer: &RendererBinding,
        now: Instant,
    ) -> Result<Value> {
        self.check_owner(current, renderer)?;
        self.sync(kernel, now)?;
        Ok(self.view())
    }

    pub fn claim(
        &mut self,
        kernel: &mut MotionExecutionKernel,
        current: &CompanionIdentity,
        renderer: &RendererBinding,
        segment_index: usize,
        world_revision: &str,
        rig_version: &str,
        now: Instant,
    ) -> Result<Value> {
        self.check_owner(current, renderer)?;
        self.sync(kernel, now)?;
        ensure!(
            segment_index == self.completed.len() && segment_index < self.nodes.len(),
            "motion_sequence_segment_order"
        );
        if self.state == SequenceState::StartExpired
            || (self.state == SequenceState::RevokedUnconfirmed
                && self.reason.as_deref() == Some("start_pose_expired"))
        {
            bail!("motion_sequence_start_expired");
        }
        ensure!(
            self.state == SequenceState::AwaitingObservation || self.state.live(),
            "motion_sequence_closed"
        );
        let request = self.child_request(segment_index);
        if world_revision != self.world_revision || rig_version != LITE_RIG_VERSION {
            if let Some(child) = &self.active {
                // The authoritative kernel also retires the outstanding child on stale world.
                let _ = kernel.claim_sequence_segment(
                    current,
                    &request,
                    world_revision,
                    rig_version,
                    now,
                    child.observation_seq,
                );
                self.sync(kernel, now)?;
            } else {
                self.stop(SequenceState::Retired, "world_changed");
            }
            bail!("motion_result_stale_world");
        }

        let grant = if let Some(child) = &self.active {
            kernel.claim_sequence_segment(
                current,
                &request,
                world_revision,
                rig_version,
                now,
                child.observation_seq,
            )?
        } else {
            let (seq, received, floor) = match kernel.sequence_observation(current, renderer, now) {
                Err(error) if error.to_string() == "motion_observation_required" => {
                    bail!("motion_sequence_observation_required")
                }
                other => other?,
            };
            ensure!(
                seq > self.observation_floor.max(floor) && received >= self.ready_since,
                "motion_sequence_observation_required"
            );
            let age =
                observed_age(now, received).ok_or_else(|| anyhow!("motion_start_pose_future"))?;
            if age > START_POSE_FRESHNESS {
                self.stop(SequenceState::StartExpired, "start_pose_expired");
                bail!("motion_sequence_start_expired");
            }
            let id = request["request_id"].as_str().expect("compiled child id");
            // No child is public before its turn. Failure after installing a candidate
            // must consume that candidate under the same lock, without touching accepted pose facts.
            if let Err(error) = kernel.reserve_plan(current, renderer, id, now) {
                self.stop(SequenceState::StartRejected, "reservation_rejected");
                return Err(error);
            }
            if let Err(error) = kernel.store_candidate(
                current,
                renderer,
                id,
                self.nodes[segment_index].clone(),
                world_revision,
                rig_version,
                now,
            ) {
                self.stop(SequenceState::StartRejected, "candidate_rejected");
                return Err(error);
            }
            let grant = match kernel.claim_sequence_segment(
                current,
                &request,
                world_revision,
                rig_version,
                now,
                seq,
            ) {
                Ok(grant) => grant,
                Err(error) => {
                    // Already-retired records cannot be taken or claimed.
                    let _ = kernel.take_candidate_for_sequence(current, renderer, id, now);
                    self.stop(SequenceState::StartRejected, "claim_rejected");
                    return Err(error);
                }
            };
            self.active = Some(ActiveSegment {
                index: segment_index,
                execution_id: grant["execution_id"]
                    .as_str()
                    .expect("kernel grant has execution id")
                    .to_owned(),
                observation_seq: seq,
                receipt_deadline: now
                    + Duration::from_millis(
                        grant["lease_remaining_ms"]
                            .as_u64()
                            .expect("new kernel grant has a bounded full lease"),
                    ),
            });
            grant
        };
        self.accept_kernel_fact(kernel, &grant)?;
        let mut result = self.view();
        result["segment_index"] = json!(segment_index);
        result["segment"] = grant;
        Ok(result)
    }

    /// Group cancellation is request-scoped. A renderer reports a mount-wide lifecycle
    /// event once at its C1 endpoint; every group observes the single kernel invalidation.
    pub fn validate_cancel_reason(reason: &str) -> Result<&'static str> {
        let rule = StopRule::reported(&json!(reason))?;
        ensure!(!rule.retire_mount, "motion_sequence_cancel_scope");
        Ok(rule.reason)
    }

    pub fn cancel(
        &mut self,
        kernel: &mut MotionExecutionKernel,
        current: &CompanionIdentity,
        renderer: &RendererBinding,
        reason: &str,
        now: Instant,
    ) -> Result<Value> {
        self.check_owner(current, renderer)?;
        let reason = Self::validate_cancel_reason(reason)?;
        self.sync(kernel, now)?;
        if self.state.live() {
            let mut child = self.child_request(self.completed.len());
            child["reason"] = json!(reason);
            let fact = kernel.cancel(current, &child, now)?;
            self.accept_kernel_fact(kernel, &fact)?;
        } else if self.state == SequenceState::AwaitingObservation {
            self.stop(SequenceState::Cancelled, reason);
        }
        Ok(self.view())
    }
}

#[cfg(test)]
#[path = "sequence_tests.rs"]
mod tests;
