//! Volatile operational measurements. Only a fixed stage/reason vocabulary, boot-local
//! opaque tags, bounded virtual-schema locations and monotonic clocks enter this module.
use std::collections::{BTreeMap, VecDeque};

use sha2::{Digest, Sha256};

use super::*;
use crate::companion::motion_compiler::MotionRejection;

const EVENT_LIMIT: usize = 64;
const LATENCY_BOUNDS_MS: [u64; 10] = [10, 50, 100, 250, 500, 1_000, 5_000, 10_000, 30_000, 90_000];

#[derive(Debug, Default)]
struct Histogram([u64; LATENCY_BOUNDS_MS.len() + 1]);

impl Histogram {
    fn sample(&mut self, elapsed: Duration) {
        let bucket =
            LATENCY_BOUNDS_MS.partition_point(|upper| elapsed > Duration::from_millis(*upper));
        self.0[bucket] = self.0[bucket].saturating_add(1);
    }
}

/// Each grant occupies exactly one bucket, including a revoked grant for which an accepted
/// interruption later supplies the missing proof. Read-only expiry uses the same clock as claim.
#[derive(Debug, Clone, Default)]
struct OutcomeCounts {
    authorized: u64,
    started: u64,
    completed: u64,
    interrupted: u64,
    revoked: u64,
    expired: u64,
    unknown_reasons: BTreeMap<&'static str, u64>,
}

impl OutcomeCounts {
    fn include_issued(&mut self, outcome: Outcome) {
        if matches!(outcome, Outcome::Expired | Outcome::Revoked(_)) {
            let count = self
                .unknown_reasons
                .entry(outcome.reason().expect("unconfirmed reason"))
                .or_default();
            *count = count.saturating_add(1);
        }
        let count = match outcome {
            Outcome::Authorized => &mut self.authorized,
            Outcome::Started => &mut self.started,
            Outcome::Completed => &mut self.completed,
            Outcome::Interrupted(_) => &mut self.interrupted,
            Outcome::Revoked(_) => &mut self.revoked,
            Outcome::Expired => &mut self.expired,
        };
        *count = count.saturating_add(1);
    }

    fn include_mount(&mut self, mount: &Mount, now: Instant) {
        for request in mount.requests.values() {
            if let Request::Claimed(exec) = request {
                self.include_issued(exec.outcome_at(now));
            }
        }
    }

    fn projection(self) -> Value {
        let unknown = self.expired.saturating_add(self.revoked);
        let issued = [
            self.authorized,
            self.started,
            self.completed,
            self.interrupted,
            unknown,
        ]
        .into_iter()
        .fold(0u64, u64::saturating_add);
        json!({"authorized":self.authorized,"started":self.started,"completed":self.completed,
            "interrupted":self.interrupted,"revoked_unconfirmed":self.revoked,"expired_unconfirmed":self.expired,
            "issued":issued,"unconfirmed":unknown,"unconfirmed_reasons":self.unknown_reasons,"unconfirmed_fraction":(issued>0).then(|| unknown as f64 / issued as f64)})
    }
}

#[derive(Debug)]
struct Event {
    when: Instant,
    stage: &'static str,
    reason: &'static str,
    tag: Option<String>,
    receipt_seq: Option<u64>,
    active_mount_epoch: Option<u64>,
    location: Option<MotionRejection>,
}

#[derive(Debug)]
pub(super) struct ExecutionDiagnostics {
    salt: [u8; 16],
    active_mount_epoch: Option<u64>,
    plan_latency: Histogram,
    receipt_latency: Histogram,
    claim_rejections: BTreeMap<&'static str, u64>,
    archived: OutcomeCounts,
    events: VecDeque<Event>,
    events_total: u64,
}

impl Default for ExecutionDiagnostics {
    fn default() -> Self {
        Self {
            salt: rand::random(),
            active_mount_epoch: None,
            plan_latency: Histogram::default(),
            receipt_latency: Histogram::default(),
            claim_rejections: BTreeMap::new(),
            archived: OutcomeCounts::default(),
            events: VecDeque::new(),
            events_total: 0,
        }
    }
}

fn error_reason(error: &anyhow::Error) -> &'static str {
    if let Some(rejection) = error.downcast_ref::<MotionRejection>() {
        return rejection.code;
    }
    // Never retain a foreign error message, guessed identifier, or request field.
    const CODES: &[&str] = &[
        "motion_request_id",
        "motion_execution_body",
        "motion_execution_fields",
        "motion_contract_version",
        "companion_identity_fields",
        "motion_identity_mismatch",
        "motion_renderer_binding",
        "motion_renderer_unregistered",
        "motion_renderer_mismatch",
        "motion_candidate_unknown",
        "motion_candidate_pending",
        "motion_candidate_retired",
        "motion_planning_expired",
        "motion_candidate_expired",
        "motion_candidate_unsupported",
        "motion_intent_mismatch",
        "motion_result_stale_world",
        "motion_execution_expired",
        "motion_execution_revoked",
        "motion_execution_terminal",
        "motion_execution_busy",
        "motion_observation_required",
        "motion_start_pose_missing",
        "motion_start_pose_preempted",
        "motion_start_pose_stale",
        "motion_start_pose_future",
        "motion_start_pose_binding",
        "motion_start_pose_identity",
        "motion_start_pose_epoch",
        "motion_start_pose_missing_joint",
        "motion_start_pose_missing_axis",
        "motion_start_pose_not_owned",
        "motion_start_pose_speed",
        "motion_start_pose_changed",
        "motion_sequence",
        "motion_receipt_status",
        "motion_receipt_reason",
        "motion_execution_unknown",
        "motion_receipt_out_of_order",
        "motion_receipt_clock_regressed",
        "motion_receipt_conflict",
        "motion_completed_before_started",
        "motion_receipt_transition",
    ];
    let message = error.to_string();
    CODES
        .iter()
        .copied()
        .find(|&code| code == message)
        .unwrap_or("motion_rejected")
}

impl ExecutionDiagnostics {
    pub(super) fn bind(&mut self, epoch: u64) {
        self.active_mount_epoch = Some(epoch);
    }

    pub(super) fn archive(&mut self, mount: &Mount, now: Instant) {
        self.archived.include_mount(mount, now);
    }

    fn request_tag(&self, identity: &CompanionIdentity, id: &str) -> String {
        let mut digest = Sha256::new();
        digest.update(self.salt);
        digest.update(self.active_mount_epoch.unwrap_or(0).to_be_bytes());
        digest.update(identity.as_value().to_string().as_bytes());
        digest.update([0]);
        digest.update(id.as_bytes());
        format!("{:x}", digest.finalize())[..16].to_owned()
    }

    fn push(&mut self, event: Event) {
        self.events_total = self.events_total.saturating_add(1);
        if self.events.len() == EVENT_LIMIT {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }

    pub(super) fn plan(
        &mut self,
        identity: &CompanionIdentity,
        id: &str,
        now: Instant,
        since: Instant,
        error: Option<&anyhow::Error>,
    ) {
        self.plan_latency.sample(elapsed(now, since));
        self.push(Event {
            when: now,
            stage: "plan",
            reason: error.map_or("candidate_ready", error_reason),
            tag: Some(self.request_tag(identity, id)),
            receipt_seq: None,
            active_mount_epoch: self.active_mount_epoch,
            location: error
                .and_then(|e| e.downcast_ref::<MotionRejection>())
                .cloned(),
        });
    }

    pub(super) fn claim(
        &mut self,
        identity: &CompanionIdentity,
        id: Option<&str>,
        now: Instant,
        result: &Result<Value>,
    ) {
        let (reason, location) = match result {
            Ok(view) if view["replay"] == true => return,
            Ok(_) => ("authorized", None),
            Err(error) => {
                let reason = error_reason(error);
                let count = self.claim_rejections.entry(reason).or_default();
                *count = count.saturating_add(1);
                (reason, error.downcast_ref::<MotionRejection>().cloned())
            }
        };
        self.push(Event {
            when: now,
            stage: "claim",
            reason,
            tag: id.map(|id| self.request_tag(identity, id)),
            receipt_seq: None,
            active_mount_epoch: self.active_mount_epoch,
            location,
        });
    }

    pub(super) fn receipt(
        &mut self,
        identity: &CompanionIdentity,
        id: &str,
        now: Instant,
        granted: Instant,
        receipt: Receipt,
    ) {
        self.receipt_latency.sample(elapsed(now, granted));
        self.push(Event {
            when: now,
            stage: "receipt",
            reason: receipt.reported.status(),
            tag: Some(self.request_tag(identity, id)),
            receipt_seq: Some(receipt.sequence),
            active_mount_epoch: self.active_mount_epoch,
            location: None,
        });
    }

    pub(super) fn rejected_receipt(
        &mut self,
        identity: &CompanionIdentity,
        id: Option<&str>,
        seq: Option<u64>,
        now: Instant,
        error: &anyhow::Error,
    ) {
        self.push(Event {
            when: now,
            stage: "receipt",
            reason: error_reason(error),
            tag: id.map(|id| self.request_tag(identity, id)),
            receipt_seq: seq,
            active_mount_epoch: self.active_mount_epoch,
            location: None,
        });
    }

    pub(super) fn stop(
        &mut self,
        identity: &CompanionIdentity,
        id: Option<&str>,
        now: Instant,
        rule: &StopRule,
    ) {
        self.push(Event {
            when: now,
            stage: if rule.retire_mount {
                "retire_mount"
            } else {
                "cancel_request"
            },
            reason: rule.reason,
            tag: id.map(|id| self.request_tag(identity, id)),
            receipt_seq: None,
            active_mount_epoch: self.active_mount_epoch,
            location: None,
        });
    }

    pub(super) fn projection(
        &self,
        mount: Option<&Mount>,
        mount_ids: usize,
        now: Instant,
    ) -> Value {
        let mut outcomes = self.archived.clone();
        let mut planning = 0;
        let mut ready = 0;
        let mut replay_barriers = 0;
        let mut observed = 0;
        let mut records = 0;
        if let Some(mount) = mount {
            outcomes.include_mount(mount, now);
            observed = usize::from(mount.observation.is_some());
            records = mount.requests.len();
            for record in mount.requests.values() {
                if record.retirement_at(now).is_some() {
                    replay_barriers += 1;
                } else {
                    match record {
                        Request::Planning { .. } => planning += 1,
                        Request::Ready(_) => ready += 1,
                        Request::Claimed(exec) if !exec.outcome_at(now).live() => {
                            replay_barriers += 1
                        }
                        _ => {}
                    }
                }
            }
        }
        let observation_clock = mount.and_then(|m| {
            m.observation.as_ref().map(|sample| {
            let age = observed_age(now, sample.received);
            json!({"observation_seq":sample.sequence,"active_mount_epoch":m.binding.execution_epoch,
                "age_ms":age.map(age_ms),"clock_ordered":age.is_some(),
                "root_fresh":!m.retired && age.is_some_and(|d| d<=FRESHNESS),
                "joint_pose_present":sample.joint_pose.is_some()})
        })
        });
        let events:Vec<_>=self.events.iter().map(|e| json!({"stage":e.stage,"reason":e.reason,
            "request_tag":e.tag,"active_mount_epoch":e.active_mount_epoch,"receipt_seq":e.receipt_seq,"age_ms":age_ms(elapsed(now,e.when)),"location":e.location})).collect();
        json!({"schema_version":"motion_execution_diagnostics_v1","read_only":true,"last_accepted_observation_clock":observation_clock,
            "capacity":{"mount_ids":mount_ids,"max_mount_ids":MAX_MOUNTS,"request_ids":records,"max_request_ids_per_mount":MAX_REQUESTS_PER_MOUNT,
                "planning":planning,"ready":ready,"replay_barriers":replay_barriers,"observations":observed,"max_observations_per_mount":1,
                "event_limit":EVENT_LIMIT,"events_recorded":self.events_total},
            "outcomes":outcomes.projection(),"claim_rejections":self.claim_rejections,
            "latency_ms":{"inclusive_upper_bounds":LATENCY_BOUNDS_MS,"overflow_bucket":"last","plan_reservation_to_result":self.plan_latency.0,
                "grant_to_accepted_receipt":self.receipt_latency.0},"events":events})
    }
}
