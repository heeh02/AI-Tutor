//! Per-workstation custody, execution ownership and recovery for C1 virtual motion.
//! The caller serializes transitions under its control and execution locks and supplies the clock.
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    CompanionIdentity, ExecutionRig, MotionIntent, PoseBinding, ReportedJointPose,
    StartPoseSnapshot,
    execution_capabilities::{
        CANDIDATE_WINDOW, FRESHNESS, LEASE, MotionContract, PLANNING_WINDOW, V2_LEASE_MARGIN_MS,
    },
    motion::LITE_RIG_VERSION,
    trajectory::{START_POSE_FRESHNESS, observed_age},
    validate_arm_start,
};

pub use super::execution_capabilities::{MOTION_CONTRACT_V2, MOTION_CONTRACT_VERSION};

#[path = "execution_diagnostics.rs"]
mod diagnostics;
use diagnostics::ExecutionDiagnostics;
const JS_SAFE_MAX: u64 = (1 << 53) - 1;
const MAX_MOUNTS: usize = 1024;
const MAX_REQUESTS_PER_MOUNT: usize = 256;
const COMMON_FIELDS: &[&str] = &["contract_version", "expected_identity", "renderer"];

fn valid_id(id: &str) -> bool {
    (1..=96).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

fn valid_seq(number: &Value) -> Result<u64> {
    number
        .as_u64()
        .filter(|n| (1..=JS_SAFE_MAX).contains(n))
        .ok_or_else(|| anyhow!("motion_sequence"))
}

fn check_fields(value: &Value, common: &[&str], extra: &[&str]) -> Result<()> {
    let object = value
        .as_object()
        .ok_or_else(|| anyhow!("motion_execution_body"))?;
    ensure!(
        object
            .keys()
            .all(|key| common.contains(&key.as_str()) || extra.contains(&key.as_str())),
        "motion_execution_fields"
    );
    Ok(())
}

fn check_identity(current: &CompanionIdentity, data: &Value) -> Result<()> {
    ensure!(
        data["contract_version"]
            .as_str()
            .and_then(MotionContract::parse)
            .is_some(),
        "motion_contract_version"
    );
    let expected = CompanionIdentity::from_wire(&data["expected_identity"])?;
    ensure!(expected.matches(current), "motion_identity_mismatch");
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RendererBinding {
    pub renderer_instance_id: String,
    pub execution_epoch: u64,
    pub rig_version: String,
}

impl RendererBinding {
    pub fn from_wire(data: &Value) -> Result<Self> {
        ensure!(
            data["renderer_instance_id"].as_str().is_some_and(valid_id)
                && data["execution_epoch"]
                    .as_u64()
                    .is_some_and(|n| (1..=JS_SAFE_MAX).contains(&n))
                && data["rig_version"]
                    .as_str()
                    .and_then(ExecutionRig::contract_for_rig_version)
                    .is_some(),
            "motion_renderer_binding"
        );
        Self::deserialize(data).map_err(|_| anyhow!("motion_renderer_binding"))
    }
}

/// The renderer may retire its complete matching mount on a lifecycle event. All other
/// renderer cancellations have exactly one request owner. Host lifecycle events retire the mount.
pub(super) struct StopRule {
    pub(super) reason: &'static str,
    pub(super) retire_mount: bool,
}

impl StopRule {
    pub(super) fn reported(value: &Value) -> Result<Self> {
        let (reason, retire_mount) = match value.as_str() {
            Some("explicit_cancel") => ("explicit_cancel", false),
            Some("preempted") => ("preempted", false),
            Some("start_pose_unreachable") => ("start_pose_unreachable", false),
            Some("lease_expired") => ("lease_expired", false),
            Some("hidden") => ("hidden", true),
            Some("unmounted") => ("unmounted", true),
            Some("reduced_motion") => ("reduced_motion", true),
            Some("context_lost") => ("context_lost", true),
            Some("character_changed") => ("character_changed", true),
            _ => bail!("motion_receipt_reason"),
        };
        Ok(Self {
            reason,
            retire_mount,
        })
    }

    fn host(reason: &str) -> Self {
        let reason = match reason {
            "new_input" => "new_input",
            "explicit_stop" => "explicit_stop",
            "teaching_started" => "teaching_started",
            "recording_started" => "recording_started",
            "session_changed" => "session_changed",
            "profile_changed" => "profile_changed",
            "identity_changed" => "identity_changed",
            "shutdown" => "shutdown",
            "preference_changed" => "preference_changed",
            "preempted" => "preempted",
            _ => "host_invalidated",
        };
        Self {
            reason,
            retire_mount: true,
        }
    }
}

fn request_id(data: &Value) -> Result<&str> {
    data["request_id"]
        .as_str()
        .filter(|id| valid_id(id))
        .ok_or_else(|| anyhow!("motion_request_id"))
}

fn elapsed(now: Instant, origin: Instant) -> Duration {
    now.saturating_duration_since(origin)
}

fn remaining_ms(window: Duration, origin: Instant, now: Instant) -> u64 {
    window.saturating_sub(elapsed(now, origin)).as_millis() as u64
}

fn age_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn mark_receipt_age(receipt: &mut Value, received: Instant, now: Instant) {
    let age = elapsed(now, received);
    receipt["age_ms"] = json!(age_ms(age));
    receipt["fresh"] = json!(received <= now && age <= FRESHNESS);
}

#[derive(Debug)]
struct Observation {
    sequence: u64,
    position: [f64; 3],
    yaw_deg: f64,
    received: Instant,
    joint_pose: Option<ReportedJointPose>,
}

impl Observation {
    fn projection(&self, binding: &RendererBinding, current: bool, now: Instant) -> Value {
        let age = elapsed(now, self.received);
        let mut view = json!({
            "source":"browser_renderer_report", "renderer":binding,
            "coordinate_space":"virtual_scene_root", "observation_seq":self.sequence,
            "position":self.position, "yaw_deg":self.yaw_deg,
            "age_ms":age_ms(age), "fresh":current && self.received <= now && age <= FRESHNESS
        });
        if let Some(pose) = &self.joint_pose {
            view["joint_pose"] = json!(pose);
        }
        view
    }
}

#[derive(Debug)]
struct Candidate {
    plan: Value,
    world_revision: String,
    ready: Instant,
    observation_floor: u64,
    first_capture: Option<Instant>,
    lease: Duration,
    scene_deadline: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Authorized,
    Started,
    Completed,
    Interrupted(&'static str),
    Revoked(&'static str),
    Expired,
}

impl Outcome {
    fn status(self) -> &'static str {
        match self {
            Self::Authorized => "authorized",
            Self::Started => "started",
            Self::Completed => "completed",
            Self::Interrupted(_) => "interrupted",
            Self::Revoked(_) => "revoked_unconfirmed",
            Self::Expired => "expired_unconfirmed",
        }
    }

    fn source(self) -> &'static str {
        match self {
            Self::Authorized => "server_authorization",
            Self::Started | Self::Completed | Self::Interrupted(_) => "browser_renderer_report",
            Self::Revoked(_) => "server_revocation",
            Self::Expired => "server_lease_expiry",
        }
    }

    fn reason(self) -> Option<&'static str> {
        match self {
            Self::Interrupted(reason) | Self::Revoked(reason) => Some(reason),
            Self::Expired => Some("lease_expired"),
            _ => None,
        }
    }

    fn live(self) -> bool {
        matches!(self, Self::Authorized | Self::Started)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Receipt {
    sequence: u64,
    reported: Outcome,
}

impl Receipt {
    fn parse(data: &Value) -> Result<Self> {
        let sequence = valid_seq(&data["receipt_seq"])?;
        let reported = match data["status"].as_str() {
            Some("started") if data.get("reason").is_none() => Outcome::Started,
            Some("completed") if data.get("reason").is_none() => Outcome::Completed,
            Some("interrupted") => {
                Outcome::Interrupted(StopRule::reported(&data["reason"])?.reason)
            }
            _ => bail!("motion_receipt_status"),
        };
        Ok(Self { sequence, reported })
    }
}

#[derive(Debug)]
struct Execution {
    candidate: Option<Candidate>,
    action: Option<String>,
    duration_ms: u64,
    lease: Duration,
    scene_limited: bool,
    granted: Instant,
    outcome: Outcome,
    last_receipt: Option<(Receipt, Instant)>,
    pose_binding: Option<PoseBinding>,
    start_received: Option<Instant>,
}

impl Execution {
    fn outcome_at(&self, now: Instant) -> Outcome {
        if self.outcome == Outcome::Authorized
            && self
                .start_received
                .is_some_and(|origin| elapsed(now, origin) > START_POSE_FRESHNESS)
        {
            Outcome::Revoked("start_pose_expired")
        } else if self.outcome.live() && elapsed(now, self.granted) >= self.lease {
            if self.scene_limited {
                Outcome::Revoked("scene_lease_expired")
            } else {
                Outcome::Expired
            }
        } else {
            self.outcome
        }
    }

    fn set_outcome(&mut self, outcome: Outcome) {
        self.outcome = outcome;
        if !outcome.live() {
            // Terminal status and exact receipt replay only require metadata. No transition
            // from a terminal record can reissue the stored plan.
            self.candidate = None;
        }
    }

    fn receipt(&mut self, receipt: Receipt, now: Instant) -> Result<bool> {
        ensure!(now >= self.granted, "motion_receipt_clock_regressed");
        if let Some((previous, received)) = self.last_receipt {
            ensure!(now >= received, "motion_receipt_clock_regressed");
            ensure!(
                receipt.sequence >= previous.sequence,
                "motion_receipt_out_of_order"
            );
            if receipt.sequence == previous.sequence {
                ensure!(receipt == previous, "motion_receipt_conflict");
                return Ok(true);
            }
        }
        match (self.outcome, receipt.reported) {
            (Outcome::Authorized, Outcome::Completed) => bail!("motion_completed_before_started"),
            (Outcome::Authorized, Outcome::Started)
            | (Outcome::Started, Outcome::Completed)
            | (Outcome::Authorized | Outcome::Started, Outcome::Interrupted(_)) => {}
            (Outcome::Revoked(_), Outcome::Interrupted(_))
                if elapsed(now, self.granted) < self.lease => {}
            (Outcome::Revoked(_), _) => bail!("motion_execution_revoked"),
            (Outcome::Expired, _) => bail!("motion_execution_expired"),
            (Outcome::Completed | Outcome::Interrupted(_), _) => bail!("motion_execution_terminal"),
            _ => bail!("motion_receipt_transition"),
        }
        self.set_outcome(receipt.reported);
        self.last_receipt = Some((receipt, now));
        Ok(false)
    }
}

#[derive(Debug)]
enum Request {
    Planning {
        since: Instant,
        intent: Option<MotionIntent>,
    },
    Ready(Candidate),
    Claimed(Execution),
    Retired(&'static str),
}

impl Request {
    fn retirement_at(&self, now: Instant) -> Option<&'static str> {
        match self {
            Self::Planning { since, .. } if elapsed(now, *since) >= PLANNING_WINDOW => {
                Some("planning_expired")
            }
            Self::Ready(candidate)
                if candidate
                    .first_capture
                    .is_some_and(|origin| elapsed(now, origin) > START_POSE_FRESHNESS) =>
            {
                Some("start_pose_expired")
            }
            Self::Ready(candidate) if elapsed(now, candidate.ready) >= CANDIDATE_WINDOW => {
                Some("candidate_expired")
            }
            Self::Retired(reason) => Some(*reason),
            _ => None,
        }
    }

    fn advance(&mut self, now: Instant) {
        if let Some(reason) = self.retirement_at(now) {
            *self = Self::Retired(reason);
        } else if let Self::Claimed(exec) = self {
            exec.set_outcome(exec.outcome_at(now));
        }
    }

    fn revoke(&mut self, reason: &'static str) -> bool {
        match self {
            Self::Planning { .. } | Self::Ready(_) => {
                *self = Self::Retired(reason);
                true
            }
            Self::Claimed(exec) if exec.outcome.live() => {
                exec.set_outcome(Outcome::Revoked(reason));
                true
            }
            _ => false,
        }
    }
}

#[derive(Debug)]
struct Mount {
    identity: CompanionIdentity,
    binding: RendererBinding,
    replaces: Option<RendererBinding>,
    contract_version: &'static str,
    rig: ExecutionRig,
    pose_sequence_floor: u64,
    ownership_epoch: u64,
    last_joint_pose: Option<ReportedJointPose>,
    retired: bool,
    observation: Option<Observation>,
    requests: BTreeMap<String, Request>,
    last_execution: Option<String>,
}

impl Mount {
    fn register_reply(&self, replay: bool) -> Value {
        json!({"contract_version":self.contract_version,"identity":self.identity.as_value(),
            "renderer":self.binding,"rig":self.rig.as_value(),"replay":replay})
    }

    fn advance(&mut self, now: Instant) {
        for request in self.requests.values_mut() {
            request.advance(now);
        }
    }

    fn retire(&mut self, reason: &'static str) {
        for record in self.requests.values_mut() {
            record.revoke(reason);
        }
        self.retired = true;
    }

    fn execution_id(&self, request_id: &str) -> String {
        format!(
            "{}-{}-{request_id}",
            if self.contract_version == MOTION_CONTRACT_VERSION {
                "wave"
            } else {
                "motion"
            },
            self.binding.execution_epoch
        )
    }

    fn request_view(&self, id: &str, now: Instant) -> Result<Value> {
        let request = self
            .requests
            .get(id)
            .ok_or_else(|| anyhow!("motion_candidate_unknown"))?;
        Ok(self.record_view(id, request, now))
    }

    fn record_view(&self, id: &str, request: &Request, now: Instant) -> Value {
        let mut view = if let Some(reason) = request.retirement_at(now) {
            json!({"status":"retired","reason":reason,"executed":false})
        } else {
            match request {
                Request::Planning { .. } => json!({"status":"planning","executed":false}),
                Request::Ready(candidate) => json!({
                    "status":"candidate_ready","executed":false,
                    "candidate_remaining_ms":remaining_ms(CANDIDATE_WINDOW, candidate.ready, now)
                }),
                Request::Retired(_) => unreachable!("retirement projected above"),
                Request::Claimed(exec) => {
                    let last_receipt = exec.last_receipt.map(|(r, time)| {
                    let mut report = json!({"source":"browser_renderer_report", "receipt_seq":r.sequence,
                        "status":r.reported.status(), "reason":r.reported.reason()});
                    mark_receipt_age(&mut report, time, now);
                    report
                });
                    let pose_binding = exec.pose_binding.as_ref().map(|binding| {
                        let mut binding = json!(binding);
                        let age = exec
                            .start_received
                            .and_then(|received| observed_age(now, received))
                            .unwrap_or(Duration::MAX);
                        binding["start_window_remaining_ms"] =
                            json!(age_ms(START_POSE_FRESHNESS.saturating_sub(age)));
                        binding
                    });
                    let outcome = exec.outcome_at(now);
                    let mut report = json!({
                        "status":outcome.status(),"reason":outcome.reason(),
                        "source":outcome.source(),"request_id":id,"execution_id":self.execution_id(id),
                        "action":exec.action,"duration_ms":exec.duration_ms,
                        "receipt_seq":exec.last_receipt.map_or(0, |(r, _)| r.sequence),"last_receipt":last_receipt,
                        "lease_remaining_ms":remaining_ms(exec.lease, exec.granted, now)
                    });
                    if let Some(binding) = pose_binding {
                        report["pose_binding"] = binding;
                    }
                    report
                }
            }
        };
        view["contract_version"] = json!(self.contract_version);
        view["identity"] = self.identity.as_value();
        view["renderer"] = json!(self.binding);
        view["request_id"] = json!(id);
        view["virtual_only"] = json!(true);
        view["actuator_execution"] = json!(false);
        view
    }

    fn retired_claim(reason: &str) -> anyhow::Error {
        match reason {
            "candidate_expired" => anyhow!("motion_candidate_expired"),
            "planning_expired" => anyhow!("motion_planning_expired"),
            "start_pose_expired" => anyhow!("motion_start_pose_stale"),
            "world_changed" => anyhow!("motion_result_stale_world"),
            _ => anyhow!("motion_candidate_retired"),
        }
    }
}

// A read-only fact for the most recent previous mount of the same owner. No
// model plan, request table, or receipt endpoint survives the mount replacement.
#[derive(Debug)]
struct PreviousMountAction {
    summary: Value,
    granted: Instant,
    lease: Duration,
    receipt_time: Option<Instant>,
}

impl PreviousMountAction {
    fn projection(&self, now: Instant) -> Value {
        let mut view = self.summary.clone();
        if view["pose_binding"].is_object() {
            view["pose_binding"]["start_window_remaining_ms"] = json!(0);
        }
        view["lease_remaining_ms"] = json!(remaining_ms(self.lease, self.granted, now));
        if let Some(time) = self.receipt_time {
            mark_receipt_age(&mut view["last_receipt"], time, now);
        }
        view
    }
}

#[derive(Debug)]
pub struct MotionExecutionKernel {
    // Never forget a registered mount in this workstation. A delayed registration cannot reclaim it.
    mount_ids: BTreeSet<String>,
    last_epoch: u64,
    mount: Option<Mount>,
    previous_action: Option<PreviousMountAction>,
    replaced_grant: Option<(Instant, Duration)>,
    diagnostics: ExecutionDiagnostics,
}

impl Default for MotionExecutionKernel {
    fn default() -> Self {
        // Independent workstation boots should not issue the same epoch to a reconnecting page.
        // Leave 2^52 JS-safe values of headroom for the bounded monotonically increasing counter.
        Self {
            mount_ids: BTreeSet::new(),
            last_epoch: rand::random::<u64>() & ((1 << 52) - 1),
            mount: None,
            previous_action: None,
            replaced_grant: None,
            diagnostics: ExecutionDiagnostics::default(),
        }
    }
}

impl MotionExecutionKernel {
    /// The model router shares its ID namespace with the legacy planning path.
    /// Keep that path from taking over a slot between provider and reservation cleanup.
    pub fn is_plan_pending(&mut self, current: &CompanionIdentity, id: &str, now: Instant) -> bool {
        let Some(mount) = self
            .mount
            .as_mut()
            .filter(|mount| mount.identity.matches(current))
        else {
            return false;
        };
        let Some(record) = mount.requests.get_mut(id) else {
            return false;
        };
        record.advance(now);
        matches!(record, Request::Planning { .. })
    }

    /// Capture before replacing a mount while Workstation control is held.
    /// Only these slots still belong to a registered model call.
    pub fn pending_plans(&self) -> Vec<(CompanionIdentity, String)> {
        let Some(mount) = &self.mount else {
            return Vec::new();
        };
        mount
            .requests
            .iter()
            .filter(|(_, record)| matches!(record, Request::Planning { .. }))
            .map(|(id, _)| (mount.identity.clone(), id.clone()))
            .collect()
    }

    pub fn register(
        &mut self,
        current: &CompanionIdentity,
        data: &Value,
        now: Instant,
    ) -> Result<Value> {
        check_fields(
            data,
            &["contract_version", "expected_identity"],
            &["renderer_instance_id", "rig", "replaces_renderer"],
        )?;
        check_identity(current, data)?;
        let id = data["renderer_instance_id"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or_else(|| anyhow!("motion_renderer_id"))?;
        let contract_version = data["contract_version"]
            .as_str()
            .and_then(MotionContract::parse)
            .ok_or_else(|| anyhow!("motion_contract_version"))?
            .wire_name();
        let rig = ExecutionRig::from_wire(contract_version, &data["rig"])?;
        let replaces = data
            .get("replaces_renderer")
            .map(RendererBinding::from_wire)
            .transpose()?;
        if let Some(mount) = &mut self.mount {
            if !mount.retired
                && mount.identity == *current
                && mount.binding.renderer_instance_id == id
            {
                ensure!(
                    mount.contract_version == contract_version && mount.rig == rig,
                    "motion_renderer_rig"
                );
                ensure!(
                    replaces.is_none() || mount.replaces == replaces,
                    "motion_renderer_replace_mismatch"
                );
                mount.advance(now);
                return Ok(mount.register_reply(true));
            }
        }
        ensure!(!self.mount_ids.contains(id), "motion_renderer_retired");
        ensure!(self.mount_ids.len() < MAX_MOUNTS, "motion_mount_capacity");
        match (&self.mount, &replaces) {
            (Some(mount), Some(binding))
                if mount.identity.matches(current) && binding == &mount.binding => {}
            (_, Some(_)) => bail!("motion_renderer_replace_mismatch"),
            (Some(mount), None) if mount.identity.matches(current) => {
                bail!("motion_renderer_replace_required")
            }
            _ => {}
        }
        self.last_epoch += 1;
        let mount = Mount {
            identity: current.clone(),
            binding: RendererBinding {
                renderer_instance_id: id.into(),
                execution_epoch: self.last_epoch,
                rig_version: rig.rig_version().into(),
            },
            replaces,
            contract_version,
            rig,
            pose_sequence_floor: 0,
            ownership_epoch: 0,
            last_joint_pose: None,
            retired: false,
            observation: None,
            requests: BTreeMap::new(),
            last_execution: None,
        };
        let reply = mount.register_reply(false);
        self.mount_ids.insert(id.into());
        // Only this mount's binding can access its request table. Replacing it retires all of
        // the previous mount's IDs at once; its registration tombstone survives the replacement.
        if let Some(previous) = self.mount.replace(mount) {
            self.remember_replaced(previous, current, now);
        }
        self.diagnostics.bind(self.last_epoch);
        Ok(reply)
    }

    fn remember_replaced(&mut self, mut old: Mount, current: &CompanionIdentity, now: Instant) {
        old.advance(now);
        old.retire("renderer_replaced");
        let same_owner = old.identity.matches(current);
        if same_owner {
            self.diagnostics.archive(&old, now);
        } else {
            self.diagnostics = ExecutionDiagnostics::default();
            self.previous_action = None;
        }
        let Some(id) = old.last_execution.take() else {
            return;
        };
        let Some(record) = old.requests.get_mut(&id) else {
            return;
        };
        let Request::Claimed(exec) = record else {
            return;
        };
        let granted = exec.granted;
        let lease = exec.lease;
        let receipt_time = exec.last_receipt.map(|(_, time)| time);
        if matches!(exec.outcome, Outcome::Revoked(_)) && elapsed(now, granted) < lease {
            // The next authenticated mount may belong to another tab or identity.
            // Carry only the original deadline across that boundary.
            self.replaced_grant = Some((granted, lease));
        }
        if same_owner {
            self.previous_action = Some(PreviousMountAction {
                summary: old.request_view(&id, now).expect("claimed record present"),
                granted,
                lease,
                receipt_time,
            });
        }
    }

    fn registered_read(
        &self,
        current: &CompanionIdentity,
        binding: &RendererBinding,
    ) -> Result<&Mount> {
        let mount = self
            .mount
            .as_ref()
            .ok_or_else(|| anyhow!("motion_renderer_unregistered"))?;
        ensure!(mount.identity.matches(current), "motion_identity_mismatch");
        ensure!(
            !mount.retired && mount.binding == *binding,
            "motion_renderer_mismatch"
        );
        Ok(mount)
    }

    fn registered(
        &mut self,
        current: &CompanionIdentity,
        binding: &RendererBinding,
        now: Instant,
    ) -> Result<&mut Mount> {
        self.registered_read(current, binding)?;
        let mount = self.mount.as_mut().expect("checked mount");
        mount.advance(now);
        Ok(mount)
    }

    fn read_message(
        &self,
        current: &CompanionIdentity,
        data: &Value,
        fields: &[&str],
    ) -> Result<&Mount> {
        check_fields(data, COMMON_FIELDS, fields)?;
        check_identity(current, data)?;
        let binding = RendererBinding::from_wire(&data["renderer"])?;
        let mount = self.registered_read(current, &binding)?;
        ensure!(
            data["contract_version"] == mount.contract_version,
            "motion_contract_version"
        );
        Ok(mount)
    }

    fn message(
        &mut self,
        current: &CompanionIdentity,
        data: &Value,
        fields: &[&str],
        now: Instant,
    ) -> Result<&mut Mount> {
        self.read_message(current, data, fields)?;
        let mount = self.mount.as_mut().expect("checked envelope");
        mount.advance(now);
        Ok(mount)
    }

    pub fn registered_rig(
        &self,
        current: &CompanionIdentity,
        binding: &RendererBinding,
    ) -> Result<ExecutionRig> {
        Ok(self.registered_read(current, binding)?.rig.clone())
    }

    /// Project only original execution facts. Persisted results never carry a
    /// candidate plan, a pose binding or an execution credential.
    pub(super) fn recovery_fact(
        &self,
        identity: &CompanionIdentity,
        renderer: &RendererBinding,
        id: &str,
        now: Instant,
    ) -> Result<(String, Value, u64)> {
        let mount = self
            .mount
            .as_ref()
            .filter(|m| m.identity.matches(identity) && &m.binding == renderer)
            .ok_or_else(|| anyhow!("motion_renderer_mismatch"))?;
        let Some(Request::Claimed(exec)) = mount.requests.get(id) else {
            bail!("motion_execution_unknown");
        };
        ensure!(now >= exec.granted, "motion_receipt_clock_regressed");
        let outcome = exec.outcome_at(now);
        let proved = matches!(outcome, Outcome::Completed | Outcome::Interrupted(_));
        let stop_wait_ms = if !proved && elapsed(now, exec.granted) < exec.lease {
            // A duration bound may cross a process boundary, an Instant cannot.
            exec.lease.as_nanos().div_ceil(1_000_000) as u64
        } else {
            0
        };
        let receipt = exec.last_receipt.map(|(r, _)| {
            json!({"receipt_seq":r.sequence,"status":r.reported.status(),
            "reason":r.reported.reason(),"source":"browser_renderer_report"})
        });
        let view = json!({"status":if proved {outcome.status()} else {"unknown"},
            "reason":if proved {outcome.reason()} else {Some("motion_core_restarted")},
            "source":if proved {"browser_renderer_report"} else {"core_recovery"},
            "contract_version":mount.contract_version,"action":exec.action,
            "receipt_seq":exec.last_receipt.map_or(0, |(r,_)|r.sequence),"last_receipt":receipt,
            "read_only":true,"can_execute":false,"automatic_replay":false,"lease_remaining_ms":0,
            "virtual_only":true,"actuator_execution":false});
        Ok((mount.execution_id(id), view, stop_wait_ms))
    }

    pub(super) fn observed_since(&self, floor: Instant, now: Instant) -> bool {
        self.mount
            .as_ref()
            .filter(|m| !m.retired)
            .and_then(|m| m.observation.as_ref())
            .is_some_and(|o| floor <= o.received && o.received <= now)
    }

    /// Returns the already authorized, pose-bound plan without claiming a resource.
    pub(super) fn authorized_arm_plan(
        &self,
        identity: &CompanionIdentity,
        renderer: &RendererBinding,
        id: &str,
        now: Instant,
    ) -> Result<&Value> {
        let mount = self.registered_read(identity, renderer)?;
        let Some(Request::Claimed(exec)) = mount.requests.get(id) else {
            bail!("scene_point_arm_grant");
        };
        ensure!(
            now >= exec.granted
                && exec.outcome_at(now) == Outcome::Authorized
                && exec.pose_binding.is_some(),
            "scene_point_arm_grant"
        );
        exec.candidate
            .as_ref()
            .map(|candidate| &candidate.plan)
            .ok_or_else(|| anyhow!("scene_point_arm_grant"))
    }

    /// The C1 receipt clock is more precise than the public millisecond age projection.
    /// A sequence may retain its completed prefix even if that exact owner just retired.
    pub(super) fn sequence_completed_at(
        &self,
        current: &CompanionIdentity,
        binding: &RendererBinding,
        id: &str,
    ) -> Option<Instant> {
        let mount = self
            .mount
            .as_ref()
            .filter(|mount| mount.identity.matches(current))?;
        if &mount.binding == binding {
            let Request::Claimed(exec) = mount.requests.get(id)? else {
                return None;
            };
            let (receipt, when) = exec.last_receipt?;
            return (exec.outcome == Outcome::Completed && receipt.reported == Outcome::Completed)
                .then_some(when);
        }
        let previous = self.previous_action.as_ref()?;
        let summary = &previous.summary;
        if summary["renderer"] == json!(binding)
            && summary["identity"] == current.as_value()
            && summary["request_id"] == id
            && summary["status"] == "completed"
            && summary["last_receipt"]["status"] == "completed"
        {
            previous.receipt_time
        } else {
            None
        }
    }

    pub(super) fn sequence_observation(
        &self,
        current: &CompanionIdentity,
        binding: &RendererBinding,
        _now: Instant,
    ) -> Result<(u64, Instant, u64)> {
        let mount = self.registered_read(current, binding)?;
        let observation = mount
            .observation
            .as_ref()
            .ok_or_else(|| anyhow!("motion_observation_required"))?;
        Ok((
            observation.sequence,
            observation.received,
            mount.pose_sequence_floor,
        ))
    }

    pub fn reserve_plan(
        &mut self,
        identity: &CompanionIdentity,
        binding: &RendererBinding,
        id: &str,
        now: Instant,
    ) -> Result<()> {
        self.reserve_plan_with_intent(identity, binding, id, None, now)
    }

    pub fn reserve_plan_with_intent(
        &mut self,
        identity: &CompanionIdentity,
        binding: &RendererBinding,
        id: &str,
        intent: Option<&MotionIntent>,
        now: Instant,
    ) -> Result<()> {
        ensure!(valid_id(id), "motion_request_id");
        let mount = self.registered(identity, binding, now)?;
        if let Some(intent) = intent {
            ensure!(
                mount.contract_version == MOTION_CONTRACT_V2,
                "motion_intent_version"
            );
            intent.check_rig(&mount.rig)?;
        }
        ensure!(
            !matches!(mount.requests.get(id), Some(Request::Planning { .. })),
            "motion_request_in_flight"
        );
        ensure!(!mount.requests.contains_key(id), "motion_request_id_used");
        ensure!(
            mount.requests.len() < MAX_REQUESTS_PER_MOUNT,
            "motion_request_capacity"
        );
        mount.requests.insert(
            id.into(),
            Request::Planning {
                since: now,
                intent: intent.copied(),
            },
        );
        Ok(())
    }

    pub fn store_candidate(
        &mut self,
        identity: &CompanionIdentity,
        binding: &RendererBinding,
        id: &str,
        plan: Value,
        world_revision: &str,
        rig_version: &str,
        now: Instant,
    ) -> Result<Value> {
        let mount = self.registered(identity, binding, now)?;
        let record = mount
            .requests
            .get_mut(id)
            .ok_or_else(|| anyhow!("motion_candidate_unknown"))?;
        let Request::Planning { since, intent } = *record else {
            bail!("motion_candidate_retired")
        };
        let admission = (|| {
            ensure!(plan["plan_id"] == id, "motion_candidate_unsupported");
            let compiled = mount.rig.compile_candidate(&plan).map_err(|error| {
                anyhow::Error::new(error).context("motion_candidate_unsupported")
            })?;
            ensure!(
                intent.is_none_or(|expected| expected == compiled.intent()),
                "motion_intent_mismatch"
            );
            Ok(())
        })();
        if let Err(error) = admission {
            *record = Request::Retired("plan_rejected");
            self.diagnostics
                .plan(identity, id, now, since, Some(&error));
            return Err(error);
        }
        if rig_version != LITE_RIG_VERSION
            || world_revision.is_empty()
            || world_revision.len() > 128
        {
            *record = Request::Retired("world_changed");
            let error = anyhow!("motion_result_stale_world");
            self.diagnostics
                .plan(identity, id, now, since, Some(&error));
            return Err(error);
        }
        let lease = if mount.contract_version == MOTION_CONTRACT_VERSION {
            LEASE
        } else {
            Duration::from_millis(
                plan["duration_ms"].as_u64().expect("validated duration") + V2_LEASE_MARGIN_MS,
            )
        };
        *record = Request::Ready(Candidate {
            lease,
            scene_deadline: None,
            plan,
            world_revision: world_revision.to_owned(),
            ready: now,
            observation_floor: mount
                .observation
                .as_ref()
                .map_or(0, |observation| observation.sequence),
            first_capture: None,
        });
        let result = mount.request_view(id, now);
        self.diagnostics.plan(identity, id, now, since, None);
        result
    }

    /// Seal the enclosing scene's original deadline before exposing a wave to its owner.
    /// A replay keeps the same candidate and execution expiry.
    pub(super) fn bind_scene_deadline(
        &mut self,
        identity: &CompanionIdentity,
        renderer: &RendererBinding,
        id: &str,
        deadline: Instant,
        now: Instant,
    ) -> Result<()> {
        let mount = self.registered(identity, renderer, now)?;
        match mount.requests.get_mut(id) {
            Some(Request::Ready(candidate)) => {
                ensure!(
                    candidate
                        .scene_deadline
                        .is_none_or(|original| original == deadline),
                    "scene_step_mismatch"
                );
                candidate.scene_deadline = Some(deadline);
            }
            Some(Request::Claimed(_)) => {}
            _ => bail!("scene_wave_candidate_retired"),
        }
        Ok(())
    }

    /// Move a trusted model result into the caller's sequence while it still holds workstation
    /// control and the kernel lock. Its former single-action ID can never be claimed or reused.
    pub fn take_candidate_for_sequence(
        &mut self,
        identity: &CompanionIdentity,
        binding: &RendererBinding,
        id: &str,
        now: Instant,
    ) -> Result<Value> {
        let mount = self.registered(identity, binding, now)?;
        ensure!(
            mount.contract_version == MOTION_CONTRACT_V2,
            "motion_contract_version"
        );
        let record = mount
            .requests
            .get_mut(id)
            .ok_or_else(|| anyhow!("motion_candidate_unknown"))?;
        match record {
            Request::Ready(_) => {}
            Request::Retired(reason) => return Err(Mount::retired_claim(reason)),
            Request::Planning { .. } => bail!("motion_candidate_pending"),
            Request::Claimed(_) => bail!("motion_candidate_retired"),
        }
        let Request::Ready(candidate) =
            std::mem::replace(record, Request::Retired("sequence_custody"))
        else {
            unreachable!("checked ready")
        };
        Ok(candidate.plan)
    }

    // Scoped drop/early-error cleanup. A late drop must never overwrite a stored candidate,
    // execution, or cancellation, even if a different mount has since reserved the same ID.
    pub fn retire_plan(
        &mut self,
        identity: &CompanionIdentity,
        binding: &RendererBinding,
        id: &str,
        reason: &str,
        now: Instant,
    ) {
        if let Ok(mount) = self.registered(identity, binding, now) {
            if let Some(record @ Request::Planning { .. }) = mount.requests.get_mut(id) {
                *record = Request::Retired(if reason == "planning_cancelled" {
                    "planning_cancelled"
                } else {
                    "planning_failed"
                });
            }
        }
    }

    pub fn claim(
        &mut self,
        current: &CompanionIdentity,
        data: &Value,
        world_revision: &str,
        rig_version: &str,
        now: Instant,
    ) -> Result<Value> {
        self.claim_checked(current, data, world_revision, rig_version, now, None)
    }

    pub(super) fn claim_sequence_segment(
        &mut self,
        current: &CompanionIdentity,
        data: &Value,
        world_revision: &str,
        rig_version: &str,
        now: Instant,
        validated_observation_seq: u64,
    ) -> Result<Value> {
        self.claim_checked(
            current,
            data,
            world_revision,
            rig_version,
            now,
            Some(validated_observation_seq),
        )
    }

    fn claim_checked(
        &mut self,
        current: &CompanionIdentity,
        data: &Value,
        world_revision: &str,
        rig_version: &str,
        now: Instant,
        sequence_observation: Option<u64>,
    ) -> Result<Value> {
        let result = self.claim_inner(
            current,
            data,
            world_revision,
            rig_version,
            now,
            sequence_observation,
        );
        if self
            .mount
            .as_ref()
            .is_some_and(|mount| mount.identity.matches(current))
        {
            self.diagnostics
                .claim(current, request_id(data).ok(), now, &result);
        }
        result
    }

    fn claim_inner(
        &mut self,
        current: &CompanionIdentity,
        data: &Value,
        world_revision: &str,
        rig_version: &str,
        now: Instant,
        sequence_observation: Option<u64>,
    ) -> Result<Value> {
        let id = request_id(data)?;
        let replaced_grant = self.replaced_grant;
        let mount = self.message(current, data, &["request_id"], now)?;
        let previous = mount
            .last_execution
            .as_ref()
            .filter(|prior| prior.as_str() != id)
            .and_then(|prior| mount.requests.get(prior))
            .and_then(|record| match record {
                Request::Claimed(exec) => Some((exec.outcome, exec.granted, exec.lease)),
                _ => None,
            });
        let record = mount
            .requests
            .get_mut(id)
            .ok_or_else(|| anyhow!("motion_candidate_unknown"))?;
        let replay = matches!(record, Request::Claimed(_));
        let candidate = match record {
            Request::Ready(candidate) => candidate,
            Request::Claimed(exec) if exec.outcome.live() => {
                exec.candidate.as_mut().expect("live plan retained")
            }
            Request::Claimed(exec) => match exec.outcome {
                Outcome::Expired => bail!("motion_execution_expired"),
                Outcome::Revoked("start_pose_expired") => bail!("motion_start_pose_stale"),
                Outcome::Revoked(_) => bail!("motion_execution_revoked"),
                _ => bail!("motion_execution_terminal"),
            },
            Request::Planning { .. } => bail!("motion_candidate_pending"),
            Request::Retired(reason) => return Err(Mount::retired_claim(reason)),
        };
        if candidate.world_revision != world_revision || rig_version != LITE_RIG_VERSION {
            record.revoke("world_changed");
            bail!("motion_result_stale_world");
        }
        if !replay {
            let arm = candidate.plan["keyframes"]
                .as_array()
                .is_some_and(|frames| !frames.is_empty());
            let observation = mount.observation.as_ref().ok_or_else(|| {
                if arm {
                    anyhow!("motion_start_pose_missing")
                } else {
                    anyhow!("motion_observation_required")
                }
            })?;
            if let Some(sequence) = sequence_observation {
                ensure!(
                    observation.sequence == sequence && sequence > mount.pose_sequence_floor,
                    "motion_start_pose_preempted"
                );
            }
            if arm {
                ensure!(
                    observation.sequence > mount.pose_sequence_floor,
                    "motion_start_pose_preempted"
                );
            }
            ensure!(
                !replaced_grant.is_some_and(|(grant, lease)| elapsed(now, grant) < lease),
                "motion_execution_busy"
            );
            if let Some((outcome, granted, lease)) = previous {
                ensure!(
                    !outcome.live()
                        && !(matches!(outcome, Outcome::Revoked(_))
                            && elapsed(now, granted) < lease),
                    "motion_execution_busy"
                );
            }
            if arm || sequence_observation.is_some() {
                let prior_unknown = previous
                    .filter(|(outcome, _, _)| {
                        matches!(outcome, Outcome::Expired | Outcome::Revoked(_))
                    })
                    .map(|(_, grant, lease)| (grant, lease));
                for (grant, lease) in replaced_grant.into_iter().chain(prior_unknown) {
                    ensure!(
                        observation
                            .received
                            .checked_duration_since(grant)
                            .is_some_and(|age| age >= lease),
                        "motion_start_pose_preempted"
                    );
                }
            }
            let mut start_received = None;
            let mut pose_binding = None;
            if arm {
                let pose = observation
                    .joint_pose
                    .as_ref()
                    .ok_or_else(|| anyhow!("motion_start_pose_missing"))?;
                // Before capture, a model-prompt pose is advisory. Old renderers cannot attach
                // a request ID to observe; associate only the sample this request actually claims.
                // Sequence children are derived and admitted under this same lock *after* the
                // caller has verified the group's post-receipt sample and its exact deadline.
                let age = observed_age(now, observation.received)
                    .ok_or_else(|| anyhow!("motion_start_pose_future"))?;
                if sequence_observation.is_none()
                    && (observation.sequence <= candidate.observation_floor
                        || observation.received < candidate.ready)
                {
                    ensure!(age <= START_POSE_FRESHNESS, "motion_start_pose_stale");
                    bail!("motion_start_pose_preempted");
                }
                let origin = *candidate.first_capture.get_or_insert(observation.received);
                let original_age =
                    observed_age(now, origin).ok_or_else(|| anyhow!("motion_start_pose_future"))?;
                if original_age > START_POSE_FRESHNESS {
                    *record = Request::Retired("start_pose_expired");
                    bail!("motion_start_pose_stale");
                }
                let snapshot = StartPoseSnapshot::new(
                    current,
                    &mount.binding,
                    observation.sequence,
                    pose.clone(),
                    observation.received,
                )?;
                pose_binding = Some(validate_arm_start(
                    &candidate.plan,
                    current,
                    &mount.binding,
                    &mount.rig,
                    mount.ownership_epoch,
                    &snapshot,
                    now,
                )?);
                start_received = Some(origin);
            } else if sequence_observation.is_some() {
                let age = observed_age(now, observation.received)
                    .ok_or_else(|| anyhow!("motion_start_pose_future"))?;
                ensure!(age <= START_POSE_FRESHNESS, "motion_start_pose_stale");
                start_received = Some(observation.received);
            }
            ensure!(
                observed_age(now, observation.received).is_some_and(|age| age <= FRESHNESS),
                "motion_observation_required"
            );
            let lease = candidate.scene_deadline.map_or(candidate.lease, |end| {
                candidate.lease.min(end.saturating_duration_since(now))
            });
            if candidate.scene_deadline.is_some() {
                let duration = Duration::from_millis(
                    candidate.plan["duration_ms"]
                        .as_u64()
                        .expect("validated duration"),
                );
                ensure!(lease >= duration, "scene_resources_busy");
            }
            let Some(Request::Ready(candidate)) = mount.requests.remove(id) else {
                unreachable!("checked ready")
            };
            let action = candidate.plan["action"].as_str().map(str::to_owned);
            let duration_ms = candidate.plan["duration_ms"]
                .as_u64()
                .expect("validated duration");
            mount.requests.insert(
                id.into(),
                Request::Claimed(Execution {
                    action,
                    duration_ms,
                    lease,
                    scene_limited: lease < candidate.lease,
                    candidate: Some(candidate),
                    granted: now,
                    outcome: Outcome::Authorized,
                    last_receipt: None,
                    pose_binding,
                    start_received,
                }),
            );
            mount.last_execution = Some(id.to_owned());
        }
        let mut reply = mount.request_view(id, now)?;
        if let Request::Claimed(exec) = &mount.requests[id] {
            reply["plan"] = exec.candidate.as_ref().expect("live grant").plan.clone();
        }
        reply["replay"] = json!(replay);
        Ok(reply)
    }

    pub fn observe(
        &mut self,
        current: &CompanionIdentity,
        data: &Value,
        now: Instant,
    ) -> Result<Value> {
        let mount = self.message(
            current,
            data,
            &["observation_seq", "position", "yaw_deg", "joint_pose"],
            now,
        )?;
        let sequence = valid_seq(&data["observation_seq"])?;
        let position = <[f64; 3]>::deserialize(&data["position"])
            .map_err(|_| anyhow!("motion_observation_pose"))?;
        let yaw_deg = data["yaw_deg"]
            .as_f64()
            .filter(|v| (-180.0..=180.0).contains(v))
            .ok_or_else(|| anyhow!("motion_observation_pose"))?;
        let [x, y, z] = position;
        ensure!(
            (-1.25..=1.25).contains(&x) && y == 0.0 && (-0.25..=1.5).contains(&z),
            "motion_observation_pose"
        );
        let joint_pose = match data.get("joint_pose") {
            Some(pose) => {
                ensure!(
                    mount.rig.supports_keyframes(),
                    "motion_joint_pose_unsupported"
                );
                Some(ReportedJointPose::from_wire_for_rig(pose, &mount.rig)?)
            }
            None => None,
        };
        let mut replay = false;
        if let Some(previous) = &mount.observation {
            ensure!(
                sequence >= previous.sequence,
                "motion_observation_out_of_order"
            );
            if sequence == previous.sequence {
                ensure!(
                    position == previous.position
                        && yaw_deg == previous.yaw_deg
                        && joint_pose == previous.joint_pose,
                    "motion_observation_conflict"
                );
                replay = true;
            }
        }
        if !replay {
            ensure!(
                mount
                    .observation
                    .as_ref()
                    .is_none_or(|old| old.received <= now),
                "motion_observation_clock_regressed"
            );
            if let Some(pose) = &joint_pose {
                let epoch = pose.ownership_epoch();
                ensure!(epoch >= mount.ownership_epoch, "motion_joint_pose_epoch");
                if epoch == mount.ownership_epoch
                    && let Some(previous) = &mount.last_joint_pose
                {
                    ensure!(pose.same_owners(previous), "motion_joint_pose_owner_epoch");
                }
                if epoch > mount.ownership_epoch {
                    // A changed arbiter ownership generation invalidates a checked start.
                    for record in mount.requests.values_mut() {
                        if matches!(record, Request::Claimed(exec) if exec.pose_binding.is_some()) {
                            record.revoke("ownership_changed");
                        }
                    }
                    mount.pose_sequence_floor =
                        mount.observation.as_ref().map_or(0, |o| o.sequence);
                }
                if let Some(Request::Claimed(exec)) = mount
                    .last_execution
                    .as_ref()
                    .and_then(|id| mount.requests.get_mut(id))
                    && exec.outcome == Outcome::Authorized
                    && let Some(proof) = &exec.pose_binding
                    && !pose.matches_binding(proof)
                {
                    exec.set_outcome(Outcome::Revoked("start_pose_changed"));
                }
                mount.ownership_epoch = epoch;
                mount.last_joint_pose = Some(pose.clone());
            }
            mount.observation = Some(Observation {
                sequence,
                position,
                yaw_deg,
                received: now,
                joint_pose,
            });
        }
        let observation = mount
            .observation
            .as_ref()
            .unwrap()
            .projection(&mount.binding, true, now);
        Ok(
            json!({"contract_version":mount.contract_version,"identity":current.as_value(),
            "renderer":mount.binding,"observation":observation,"replay":replay}),
        )
    }

    pub fn receipt(
        &mut self,
        current: &CompanionIdentity,
        data: &Value,
        now: Instant,
    ) -> Result<Value> {
        let result = self.receipt_inner(current, data, now);
        if let Err(error) = &result
            && self
                .mount
                .as_ref()
                .is_some_and(|m| m.identity.matches(current))
        {
            let mount = self.mount.as_ref();
            let id = mount
                .and_then(|m| {
                    data["execution_id"]
                        .as_str()
                        .and_then(|s| s.strip_prefix(&m.execution_id("")))
                })
                .filter(|id| valid_id(id));
            self.diagnostics.rejected_receipt(
                current,
                id,
                valid_seq(&data["receipt_seq"]).ok(),
                now,
                error,
            );
        }
        result
    }

    fn receipt_inner(
        &mut self,
        current: &CompanionIdentity,
        data: &Value,
        now: Instant,
    ) -> Result<Value> {
        let mount = self.message(
            current,
            data,
            &["execution_id", "receipt_seq", "status", "reason"],
            now,
        )?;
        let receipt = Receipt::parse(data)?;
        let id = data["execution_id"]
            .as_str()
            .and_then(|s| s.strip_prefix(&mount.execution_id("")))
            .filter(|id| valid_id(id))
            .ok_or_else(|| anyhow!("motion_execution_unknown"))?;
        let Some(Request::Claimed(exec)) = mount.requests.get_mut(id) else {
            bail!("motion_execution_unknown")
        };
        ensure!(now >= exec.granted, "motion_receipt_clock_regressed");
        if receipt.reported == Outcome::Started && exec.last_receipt.is_none() {
            match exec.outcome {
                Outcome::Revoked("start_pose_expired") => bail!("motion_start_pose_stale"),
                Outcome::Revoked("start_pose_changed") => bail!("motion_start_pose_changed"),
                _ => {}
            }
            if exec.outcome == Outcome::Authorized {
                if exec
                    .pose_binding
                    .as_ref()
                    .is_some_and(|binding| binding.ownership_epoch != mount.ownership_epoch)
                {
                    exec.set_outcome(Outcome::Revoked("ownership_changed"));
                    bail!("motion_start_pose_epoch");
                }
                if exec.start_received.is_some_and(|origin| {
                    !observed_age(now, origin).is_some_and(|age| age <= START_POSE_FRESHNESS)
                }) {
                    exec.set_outcome(Outcome::Revoked("start_pose_expired"));
                    bail!("motion_start_pose_stale");
                }
            }
        }
        let since = exec.granted;
        let replay = exec.receipt(receipt, now)?;
        if !replay && !receipt.reported.live() {
            mount.pose_sequence_floor = mount.observation.as_ref().map_or(0, |o| o.sequence);
        }
        let mut view = mount.request_view(id, now)?;
        view["replay"] = json!(replay);
        if !replay {
            self.diagnostics.receipt(current, id, now, since, receipt);
        }
        Ok(view)
    }

    pub fn cancel(
        &mut self,
        current: &CompanionIdentity,
        data: &Value,
        now: Instant,
    ) -> Result<Value> {
        let mount = self.message(current, data, &["request_id", "reason"], now)?;
        let id = request_id(data)?;
        let rule = StopRule::reported(&data["reason"])?;
        let reason = rule.reason;
        let planning_cancel_required =
            matches!(mount.requests.get(id), Some(Request::Planning { .. }));
        let renderer_retired = rule.retire_mount;
        let mut view = if renderer_retired {
            // A hidden or lost renderer cannot accept a different delayed request. The mount
            // tombstone also covers unknown request IDs when its table is already at capacity.
            mount.pose_sequence_floor = mount.observation.as_ref().map_or(0, |o| o.sequence);
            mount.retire(reason);
            let unknown = Request::Retired(reason);
            mount.record_view(id, mount.requests.get(id).unwrap_or(&unknown), now)
        } else {
            let changed = if let Some(request) = mount.requests.get_mut(id) {
                request.revoke(reason)
            } else {
                // An explicit cancellation may overtake the original planning request in transit.
                ensure!(
                    mount.requests.len() < MAX_REQUESTS_PER_MOUNT,
                    "motion_request_capacity"
                );
                mount.requests.insert(id.into(), Request::Retired(reason));
                true
            };
            if changed {
                mount.pose_sequence_floor = mount.observation.as_ref().map_or(0, |o| o.sequence);
            }
            mount.request_view(id, now)?
        };
        view["planning_cancel_required"] = json!(planning_cancel_required);
        view["renderer_retired"] = json!(renderer_retired);
        self.diagnostics.stop(current, Some(id), now, &rule);
        Ok(view)
    }

    pub fn status(&self, current: &CompanionIdentity, data: &Value, now: Instant) -> Result<Value> {
        self.read_message(current, data, &["request_id"])?
            .request_view(request_id(data)?, now)
    }

    /// Host lifecycle hook. Retain the last outcome for a same-identity world read, but
    /// require a fresh mount ID after host invalidation and reject every old authorization.
    pub fn invalidate(&mut self, reason: &str, now: Instant) {
        if let Some(mount) = &mut self.mount {
            let rule = StopRule::host(reason);
            if !mount.retired {
                mount.advance(now);
                mount.retire(rule.reason);
                self.diagnostics.stop(&mount.identity, None, now, &rule);
            }
        }
    }

    /// The binding and outcome here are observations. No field in this projection is a grant.
    pub fn recovery_projection(&self, current: &CompanionIdentity, now: Instant) -> Value {
        let mount = self.mount.as_ref().filter(|m| m.identity.matches(current));
        let last = mount
            .and_then(|m| m.last_execution.as_ref().and_then(|id| m.requests.get(id)))
            .and_then(|record| match record {
                Request::Claimed(exec) => Some(exec),
                _ => None,
            });
        let previous = mount.and(self.previous_action.as_ref());
        let last_outcome = last
            .map(|exec| exec.outcome_at(now).status())
            .or_else(|| previous.and_then(|action| action.summary["status"].as_str()))
            .unwrap_or("unknown");
        let last_reason = last.and_then(|e| e.outcome_at(now).reason()).or_else(|| {
            if last.is_none() {
                previous.and_then(|p| p.summary["reason"].as_str())
            } else {
                None
            }
        });
        let pending = mount.is_some_and(|m| {
            m.requests.values().any(|request| {
                matches!(request, Request::Planning { .. } | Request::Ready(_))
                    && request.retirement_at(now).is_none()
            })
        });
        let mut barrier = self
            .replaced_grant
            .filter(|_| mount.is_some())
            .map_or(Duration::ZERO, |(grant, lease)| {
                lease.saturating_sub(elapsed(now, grant))
            });
        if let Some(exec) = last {
            if matches!(
                exec.outcome_at(now),
                Outcome::Authorized | Outcome::Started | Outcome::Revoked(_)
            ) {
                barrier = barrier.max(exec.lease.saturating_sub(elapsed(now, exec.granted)));
            }
        }
        let (state, action) = match mount {
            None => ("unregistered", "register_fresh"),
            Some(m) if m.retired => ("retired", "replace_renderer"),
            Some(_) if last.is_some_and(|e| e.outcome_at(now).live()) => {
                ("active", "read_execution_status")
            }
            Some(_) if !barrier.is_zero() => ("active", "wait_for_original_lease"),
            Some(_) if pending => ("active", "inspect_request"),
            Some(_) => ("active", "new_intent"),
        };
        json!({"schema_version":"motion_execution_recovery_v1","read_only":true,"custody":"core_process",
            "mount_state":state,"renderer":mount.map(|m|&m.binding),"contract_version":mount.map(|m|m.contract_version),
            "last_outcome":last_outcome,"last_reason":last_reason,"next_action":action,"automatic_replay":false,
            "lease_barrier_active":!barrier.is_zero(),"lease_barrier_remaining_ms":barrier.as_nanos().div_ceil(1_000_000)})
    }

    /// Cross-kernel resource barrier. A scene adapter may start after an uncertain
    /// C1 lease only from a scene sample accepted at or after this original deadline.
    /// The caller validates the current identity/binding before using an exception.
    pub fn original_execution_deadline(&self, except_request_id: Option<&str>) -> Option<Instant> {
        let replaced = self
            .replaced_grant
            .and_then(|(granted, lease)| granted.checked_add(lease));
        let current = self
            .mount
            .iter()
            .flat_map(|mount| mount.requests.iter())
            .filter_map(|(id, request)| {
                if Some(id.as_str()) == except_request_id {
                    return None;
                }
                let Request::Claimed(execution) = request else {
                    return None;
                };
                if matches!(
                    execution.outcome,
                    Outcome::Completed | Outcome::Interrupted(_)
                ) {
                    return None;
                }
                execution.granted.checked_add(execution.lease)
            });
        replaced.into_iter().chain(current).max()
    }

    /// Process diagnostics for an operator. A learner-facing projection requires a matching owner.
    pub fn diagnostics_projection(&self, now: Instant) -> Value {
        self.diagnostics
            .projection(self.mount.as_ref(), self.mount_ids.len(), now)
    }

    pub fn diagnostics_for(&self, current: &CompanionIdentity, now: Instant) -> Value {
        if self
            .mount
            .as_ref()
            .is_some_and(|mount| mount.identity.matches(current))
        {
            self.diagnostics_projection(now)
        } else {
            Value::Null
        }
    }

    /// Low-frequency virtual projection. The pose clock is Core receipt time.
    pub fn world_projection(&self, current: &CompanionIdentity, now: Instant) -> Value {
        let Some(mount) = self
            .mount
            .as_ref()
            .filter(|mount| mount.identity.matches(current))
        else {
            return Value::Null;
        };
        let observation = mount
            .observation
            .as_ref()
            .map(|o| o.projection(&mount.binding, !mount.retired, now));
        let action = mount.last_execution.as_ref().map(|id| {
            mount
                .request_view(id, now)
                .expect("execution record retained for mount")
        });
        let mut projection = json!({
            "renderer_binding":mount.binding,"rig":mount.rig.as_value(),
            "mount_state":if mount.retired {"retired"} else {"active"},
            "position":mount.observation.as_ref().map(|o| o.position), "yaw_deg":mount.observation.as_ref().map(|o| o.yaw_deg),
            "observation":observation,"active_plan":action,
            "previous_mount_action":self.previous_action.as_ref().map(|action| action.projection(now))
        });
        if mount.contract_version != MOTION_CONTRACT_VERSION {
            projection["contract_version"] = json!(mount.contract_version);
        }
        projection
    }
}

#[cfg(test)]
#[path = "execution_tests.rs"]
mod tests;
