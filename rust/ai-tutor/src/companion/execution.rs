//! Per-workstation custody and authorization for C1's virtual, in-place wave.
//! The caller serializes transitions under its control and execution locks and supplies the clock.
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    CompanionIdentity, ExecutionRig, ReportedJointPose, StartPoseSnapshot,
    motion::LITE_RIG_VERSION, trajectory::START_POSE_FRESHNESS, validate_arm_start,
};

pub const MOTION_CONTRACT_VERSION: &str = "companion_motion_c1_v1";
pub const MOTION_CONTRACT_V2: &str = "companion_motion_c1_v2";
const JS_SAFE_MAX: u64 = (1 << 53) - 1;
const MAX_MOUNTS: usize = 1024;
const MAX_REQUESTS_PER_MOUNT: usize = 256;
const PLANNING_WINDOW: Duration = Duration::from_secs(90);
const CANDIDATE_WINDOW: Duration = Duration::from_secs(10);
const LEASE: Duration = Duration::from_secs(5);
const FRESHNESS: Duration = Duration::from_secs(2);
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
        matches!(
            data["contract_version"].as_str(),
            Some(MOTION_CONTRACT_VERSION | MOTION_CONTRACT_V2)
        ),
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

fn reported_reason(value: &Value) -> Result<&'static str> {
    const REASONS: &[&str] = &[
        "explicit_cancel",
        "preempted",
        "hidden",
        "unmounted",
        "reduced_motion",
        "context_lost",
        "character_changed",
        "start_pose_unreachable",
        "lease_expired",
    ];
    REASONS
        .iter()
        .copied()
        .find(|&reason| value == reason)
        .ok_or_else(|| anyhow!("motion_receipt_reason"))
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
    receipt["fresh"] = json!(age <= FRESHNESS);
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
            "age_ms":age_ms(age), "fresh":current && age <= FRESHNESS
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
    lease: Duration,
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
            Some("interrupted") => Outcome::Interrupted(reported_reason(&data["reason"])?),
            _ => bail!("motion_receipt_status"),
        };
        Ok(Self { sequence, reported })
    }
}

#[derive(Debug)]
struct Execution {
    candidate: Candidate,
    granted: Instant,
    outcome: Outcome,
    last_receipt: Option<(Receipt, Instant)>,
    pose_binding: Option<Value>,
    start_received: Option<Instant>,
}

impl Execution {
    fn receipt(&mut self, receipt: Receipt, now: Instant) -> Result<bool> {
        if let Some((previous, _)) = self.last_receipt {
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
                if elapsed(now, self.granted) < self.candidate.lease => {}
            (Outcome::Revoked(_), _) => bail!("motion_execution_revoked"),
            (Outcome::Expired, _) => bail!("motion_execution_expired"),
            (Outcome::Completed | Outcome::Interrupted(_), _) => bail!("motion_execution_terminal"),
            _ => bail!("motion_receipt_transition"),
        }
        self.outcome = receipt.reported;
        self.last_receipt = Some((receipt, now));
        Ok(false)
    }
}

#[derive(Debug)]
enum Request {
    Planning(Instant),
    Ready(Candidate),
    Claimed(Execution),
    Retired(&'static str),
}

impl Request {
    fn advance(&mut self, now: Instant) {
        match self {
            Self::Planning(time) if elapsed(now, *time) >= PLANNING_WINDOW => {
                *self = Self::Retired("planning_expired");
            }
            Self::Ready(candidate) if elapsed(now, candidate.ready) >= CANDIDATE_WINDOW => {
                *self = Self::Retired("candidate_expired");
            }
            Self::Claimed(exec)
                if exec.outcome.live() && elapsed(now, exec.granted) >= exec.candidate.lease =>
            {
                exec.outcome = Outcome::Expired;
            }
            _ => {}
        }
    }

    fn revoke(&mut self, reason: &'static str) -> bool {
        match self {
            Self::Planning(_) | Self::Ready(_) => {
                *self = Self::Retired(reason);
                true
            }
            Self::Claimed(exec) if exec.outcome.live() => {
                exec.outcome = Outcome::Revoked(reason);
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
        let mut view = match request {
            Request::Planning(_) => json!({"status":"planning","executed":false}),
            Request::Ready(candidate) => json!({
                "status":"candidate_ready","executed":false,
                "candidate_remaining_ms":remaining_ms(CANDIDATE_WINDOW, candidate.ready, now)
            }),
            Request::Retired(reason) => {
                json!({"status":"retired","reason":reason,"executed":false})
            }
            Request::Claimed(exec) => {
                let last_receipt = exec.last_receipt.map(|(r, time)| {
                    let mut report = json!({"source":"browser_renderer_report", "receipt_seq":r.sequence,
                        "status":r.reported.status(), "reason":r.reported.reason()});
                    mark_receipt_age(&mut report, time, now);
                    report
                });
                let pose_binding = exec.pose_binding.as_ref().map(|binding| {
                    let mut binding = binding.clone();
                    let age = exec
                        .start_received
                        .and_then(|received| now.checked_duration_since(received))
                        .unwrap_or(Duration::MAX);
                    binding["start_window_remaining_ms"] =
                        json!(age_ms(START_POSE_FRESHNESS.saturating_sub(age)));
                    binding
                });
                let mut report = json!({
                    "status":exec.outcome.status(),"reason":exec.outcome.reason(),
                    "source":exec.outcome.source(),"request_id":id,"execution_id":self.execution_id(id),
                    "action":exec.candidate.plan["action"],"duration_ms":exec.candidate.plan["duration_ms"],
                    "receipt_seq":exec.last_receipt.map_or(0, |(r, _)| r.sequence),"last_receipt":last_receipt,
                    "lease_remaining_ms":remaining_ms(exec.candidate.lease, exec.granted, now)
                });
                if let Some(binding) = pose_binding {
                    report["pose_binding"] = binding;
                }
                report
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
        matches!(record, Request::Planning(_))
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
            .filter(|(_, record)| matches!(record, Request::Planning(_)))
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
        let contract_version = match data["contract_version"].as_str() {
            Some(MOTION_CONTRACT_VERSION) => MOTION_CONTRACT_VERSION,
            Some(MOTION_CONTRACT_V2) => MOTION_CONTRACT_V2,
            _ => bail!("motion_contract_version"),
        };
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
            (Some(mount), Some(binding)) if binding == &mount.binding => {}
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
        Ok(reply)
    }

    fn remember_replaced(&mut self, mut old: Mount, current: &CompanionIdentity, now: Instant) {
        let same_owner = old.identity.matches(current);
        if !same_owner {
            self.previous_action = None;
        }
        let Some(id) = old.last_execution.take() else {
            return;
        };
        let Some(record) = old.requests.get_mut(&id) else {
            return;
        };
        record.advance(now);
        record.revoke("renderer_replaced");
        let Request::Claimed(exec) = record else {
            return;
        };
        let granted = exec.granted;
        let lease = exec.candidate.lease;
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

    fn registered(
        &mut self,
        current: &CompanionIdentity,
        binding: &RendererBinding,
        now: Instant,
    ) -> Result<&mut Mount> {
        let mount = self
            .mount
            .as_mut()
            .ok_or_else(|| anyhow!("motion_renderer_unregistered"))?;
        ensure!(mount.identity.matches(current), "motion_identity_mismatch");
        ensure!(
            !mount.retired && mount.binding == *binding,
            "motion_renderer_mismatch"
        );
        mount.advance(now);
        Ok(mount)
    }

    fn message(
        &mut self,
        current: &CompanionIdentity,
        data: &Value,
        fields: &[&str],
        now: Instant,
    ) -> Result<&mut Mount> {
        check_fields(data, COMMON_FIELDS, fields)?;
        check_identity(current, data)?;
        let binding = RendererBinding::from_wire(&data["renderer"])?;
        let mount = self.registered(current, &binding, now)?;
        ensure!(
            data["contract_version"] == mount.contract_version,
            "motion_contract_version"
        );
        Ok(mount)
    }

    pub fn reserve_plan(
        &mut self,
        identity: &CompanionIdentity,
        binding: &RendererBinding,
        id: &str,
        now: Instant,
    ) -> Result<()> {
        ensure!(valid_id(id), "motion_request_id");
        let mount = self.registered(identity, binding, now)?;
        ensure!(
            !matches!(mount.requests.get(id), Some(Request::Planning(_))),
            "motion_request_in_flight"
        );
        ensure!(!mount.requests.contains_key(id), "motion_request_id_used");
        ensure!(
            mount.requests.len() < MAX_REQUESTS_PER_MOUNT,
            "motion_request_capacity"
        );
        mount.requests.insert(id.into(), Request::Planning(now));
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
        ensure!(
            matches!(record, Request::Planning(_)),
            "motion_candidate_retired"
        );
        if plan["plan_id"] != id {
            *record = Request::Retired("plan_rejected");
            bail!("motion_candidate_unsupported");
        }
        if let Err(error) = mount.rig.validates_candidate(&plan) {
            *record = Request::Retired("plan_rejected");
            return Err(error);
        }
        if rig_version != LITE_RIG_VERSION
            || world_revision.is_empty()
            || world_revision.len() > 128
        {
            *record = Request::Retired("world_changed");
            bail!("motion_result_stale_world");
        }
        let lease = if mount.contract_version == MOTION_CONTRACT_VERSION {
            LEASE
        } else {
            Duration::from_millis(plan["duration_ms"].as_u64().expect("validated duration") + 2_000)
        };
        *record = Request::Ready(Candidate {
            lease,
            plan,
            world_revision: world_revision.into(),
            ready: now,
        });
        mount.request_view(id, now)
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
            if let Some(record @ Request::Planning(_)) = mount.requests.get_mut(id) {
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
        let id = request_id(data)?;
        let replaced_grant = self.replaced_grant;
        let previous_lease_live =
            replaced_grant.is_some_and(|(grant, lease)| elapsed(now, grant) < lease);
        let mount = self.message(current, data, &["request_id"], now)?;
        let record = mount
            .requests
            .get_mut(id)
            .ok_or_else(|| anyhow!("motion_candidate_unknown"))?;
        let replay = matches!(&*record, Request::Claimed(_));
        let candidate = match record {
            Request::Ready(candidate) => &*candidate,
            Request::Claimed(exec) if exec.outcome.live() => &exec.candidate,
            Request::Claimed(exec) => match exec.outcome {
                Outcome::Expired => bail!("motion_execution_expired"),
                Outcome::Revoked(_) => bail!("motion_execution_revoked"),
                _ => bail!("motion_execution_terminal"),
            },
            Request::Planning(_) => bail!("motion_candidate_pending"),
            Request::Retired(reason) => return Err(Mount::retired_claim(reason)),
        };
        if candidate.world_revision != world_revision || rig_version != LITE_RIG_VERSION {
            record.revoke("world_changed");
            bail!("motion_result_stale_world");
        }
        let pose_binding = if !replay
            && candidate.plan["keyframes"]
                .as_array()
                .is_some_and(|frames| !frames.is_empty())
        {
            let observation = mount
                .observation
                .as_ref()
                .ok_or_else(|| anyhow!("motion_start_pose_missing"))?;
            ensure!(
                observation.sequence > mount.pose_sequence_floor,
                "motion_start_pose_preempted"
            );
            let pose = observation
                .joint_pose
                .clone()
                .ok_or_else(|| anyhow!("motion_start_pose_missing"))?;
            let sample = StartPoseSnapshot::new(
                current,
                &mount.binding,
                observation.sequence,
                pose,
                observation.received,
            )?;
            Some(serde_json::to_value(validate_arm_start(
                &candidate.plan,
                current,
                &mount.binding,
                &mount.rig,
                mount.ownership_epoch,
                &sample,
                now,
            )?)?)
        } else {
            None
        };
        if !replay {
            ensure!(
                mount
                    .observation
                    .as_ref()
                    .is_some_and(|o| elapsed(now, o.received) <= FRESHNESS),
                "motion_observation_required"
            );
            ensure!(!previous_lease_live, "motion_execution_busy");
            if pose_binding.is_some()
                && let Some((grant, lease)) = replaced_grant
            {
                // A report captured before the retired page's unconfirmed lease ended
                // cannot establish the starting pose of the subsequent takeover.
                ensure!(
                    mount
                        .observation
                        .as_ref()
                        .is_some_and(|observation| observation
                            .received
                            .checked_duration_since(grant)
                            .is_some_and(|age| age >= lease)),
                    "motion_start_pose_preempted"
                );
            }
            if let Some(Request::Claimed(other)) = mount
                .last_execution
                .as_ref()
                .and_then(|prior| mount.requests.get(prior))
            {
                // Revocation does not prove that the first page-local wave stopped. Hold its
                // original lease until an interruption is accepted or the deadline passes.
                ensure!(
                    !other.outcome.live()
                        && !(matches!(other.outcome, Outcome::Revoked(_))
                            && elapsed(now, other.granted) < other.candidate.lease),
                    "motion_execution_busy"
                );
                if pose_binding.is_some()
                    && matches!(other.outcome, Outcome::Expired | Outcome::Revoked(_))
                {
                    ensure!(
                        mount
                            .observation
                            .as_ref()
                            .is_some_and(|observation| observation
                                .received
                                .checked_duration_since(other.granted)
                                .is_some_and(|age| age >= other.candidate.lease)),
                        "motion_start_pose_preempted"
                    );
                }
            }
            let Some(Request::Ready(candidate)) = mount.requests.remove(id) else {
                unreachable!("claim checked ready")
            };
            let start_received = pose_binding.as_ref().and_then(|_| {
                mount
                    .observation
                    .as_ref()
                    .map(|observation| observation.received)
            });
            mount.requests.insert(
                id.into(),
                Request::Claimed(Execution {
                    candidate,
                    granted: now,
                    outcome: Outcome::Authorized,
                    last_receipt: None,
                    pose_binding,
                    start_received,
                }),
            );
            mount.last_execution = Some(id.into());
        }
        let mut reply = mount.request_view(id, now)?;
        if let Request::Claimed(exec) = &mount.requests[id] {
            reply["plan"] = exec.candidate.plan.clone();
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
                Some(ReportedJointPose::from_wire(pose)?)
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
        if receipt.reported == Outcome::Started
            && exec.outcome == Outcome::Authorized
            && let Some(binding) = &exec.pose_binding
        {
            if binding["ownership_epoch"].as_u64() != Some(mount.ownership_epoch) {
                exec.outcome = Outcome::Revoked("ownership_changed");
                bail!("motion_start_pose_epoch");
            }
            if !exec
                .start_received
                .and_then(|received| now.checked_duration_since(received))
                .is_some_and(|age| age <= START_POSE_FRESHNESS)
            {
                exec.outcome = Outcome::Revoked("start_pose_expired");
                bail!("motion_start_pose_stale");
            }
        }
        let replay = exec.receipt(receipt, now)?;
        if !replay && !receipt.reported.live() {
            mount.pose_sequence_floor = mount.observation.as_ref().map_or(0, |o| o.sequence);
        }
        let mut view = mount.request_view(id, now)?;
        view["replay"] = json!(replay);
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
        let reason = reported_reason(&data["reason"])?;
        let planning_cancel_required = matches!(mount.requests.get(id), Some(Request::Planning(_)));
        let renderer_retired = matches!(
            reason,
            "hidden" | "unmounted" | "reduced_motion" | "context_lost" | "character_changed"
        );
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
        Ok(view)
    }

    pub fn status(
        &mut self,
        current: &CompanionIdentity,
        data: &Value,
        now: Instant,
    ) -> Result<Value> {
        let mount = self.message(current, data, &["request_id"], now)?;
        mount.request_view(request_id(data)?, now)
    }

    /// Host lifecycle hook. Retain the last outcome for a same-identity world read, but
    /// require a fresh mount ID after host invalidation and reject every old authorization.
    pub fn invalidate(&mut self, reason: &str, now: Instant) {
        if let Some(mount) = &mut self.mount {
            let reason = match reason {
                "new_input" => "new_input",
                "session_changed" => "session_changed",
                "profile_changed" => "profile_changed",
                "identity_changed" => "identity_changed",
                "shutdown" => "shutdown",
                "preference_changed" => "preference_changed",
                "preempted" => "preempted",
                _ => "host_invalidated",
            };
            mount.advance(now);
            mount.retire(reason);
        }
    }

    /// Low-frequency virtual projection. The pose clock is Core receipt time.
    pub fn world_projection(&mut self, current: &CompanionIdentity, now: Instant) -> Value {
        let Some(mount) = self
            .mount
            .as_mut()
            .filter(|mount| mount.identity.matches(current))
        else {
            return Value::Null;
        };
        mount.advance(now);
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
