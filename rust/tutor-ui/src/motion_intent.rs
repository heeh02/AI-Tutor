//! Page-owned lifecycle for one virtual motion intent. Time is monotonic milliseconds.
use crate::{
    companion_activity::ActivityKind,
    model::session_learner,
    motion_adapter::{
        accepts_plan, candidate_remaining, valid_identifier, CoreMotionEnd, MotionGrant,
        MotionPost, MotionReport, RendererBinding,
    },
};
use serde_json::Value;

pub const MOTION_PLAN_TIMEOUT_MS: u32 = 95_000;
const B_CAPTURE_BUDGET_MS: u64 = 90_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MotionIdentity {
    pub namespace: String,
    pub learner_id: String,
    pub learner_epoch: u64,
    pub session_id: String,
    pub generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MotionScope {
    pub identity: MotionIdentity,
    pub activity_id: String,
    pub activity_kind: Option<ActivityKind>,
    pub mount_id: String,
    pub renderer: Option<RendererBinding>,
}
impl MotionScope {
    pub fn capture(
        data: &Value,
        selected: Option<ActivityKind>,
        mount_id: &str,
        renderer: Option<RendererBinding>,
    ) -> Option<Self> {
        let session = &data["session"];
        let learner = session_learner(data);
        let namespace = session["namespace"].as_str()?;
        let identity = MotionIdentity::from_fields(
            namespace,
            session["learner_id"].as_str()?,
            learner["epoch"].as_u64()?,
            session["session_id"].as_str()?,
            session["generation"].as_u64()?,
        )?;
        let activity_id = session["activity_id"].as_str()?;
        if session["status"] == "finished"
            || learner["namespace"] != namespace
            || !valid_identifier(activity_id, 128, false)
            || !valid_identifier(mount_id, 96, true)
            || renderer
                .as_ref()
                .is_some_and(|binding| !binding.belongs_to(&identity))
        {
            return None;
        }
        Some(Self {
            identity,
            activity_id: activity_id.into(),
            activity_kind: selected,
            mount_id: mount_id.into(),
            renderer,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionProtocol {
    LegacyPlanOnly,
    ProposalV1,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MotionTicket {
    pub request_id: String,
    pub scope: MotionScope,
    pub protocol: MotionProtocol,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MotionPhase {
    #[default]
    Idle,
    Planning,
    PlannedOnly,
    Claiming,
    Authorized,
    Started,
    Completed,
    Interrupted,
    Cancelling,
    ExpiredUnconfirmed,
    RevokedUnconfirmed,
    Unconfirmed,
}
impl MotionPhase {
    pub fn id(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Planning => "planning",
            Self::PlannedOnly => "planned_only",
            Self::Claiming => "claiming",
            Self::Authorized => "authorized",
            Self::Started => "started",
            Self::Completed => "completed",
            Self::Interrupted => "interrupted",
            Self::Cancelling => "cancelling",
            Self::ExpiredUnconfirmed => "expired_unconfirmed",
            Self::RevokedUnconfirmed => "revoked_unconfirmed",
            Self::Unconfirmed => "unconfirmed",
        }
    }
    pub fn label(self, english: bool) -> &'static str {
        let (zh, en) = match self {
            Self::Idle => ("", ""),
            Self::Planning => ("正在规划虚拟动作…", "Planning the virtual motion…"),
            Self::PlannedOnly => ("已规划，尚未执行", "Planned. Execution has not started."),
            Self::Claiming => (
                "正在请求执行授权…",
                "Requesting permission to run the motion…",
            ),
            Self::Authorized => (
                "已授权，等待角色开始",
                "Authorized. Waiting for the character to start.",
            ),
            Self::Started => (
                "角色已报告动作开始",
                "The character reported that the motion started.",
            ),
            Self::Completed => (
                "角色已报告动作完成",
                "The character reported that the motion finished.",
            ),
            Self::Interrupted => (
                "角色已报告动作中断",
                "The character reported that the motion was interrupted.",
            ),
            Self::Cancelling => (
                "正在取消，等待确认…",
                "Cancellation requested. Waiting for confirmation…",
            ),
            Self::ExpiredUnconfirmed => (
                "等待已超时，动作结果未确认",
                "Timed out. The motion outcome is unconfirmed.",
            ),
            Self::RevokedUnconfirmed => (
                "请求已撤销，动作结果未确认",
                "Request revoked. The motion outcome is unconfirmed.",
            ),
            Self::Unconfirmed => (
                "未能确认动作结果",
                "The motion outcome could not be confirmed.",
            ),
        };
        if english {
            en
        } else {
            zh
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionCancelReason {
    ExplicitCancel,
    Preempted,
    Hidden,
    Unmounted,
    ReducedMotion,
    ContextLost,
    CharacterChanged,
    StartPoseUnreachable,
    LeaseExpired,
}

#[derive(Clone, Debug)]
pub struct MotionCancellation {
    pub ticket: MotionTicket,
    pub reason: MotionCancelReason,
    /// The bridge can stop this grant locally before sending any network request.
    pub execution_id: Option<String>,
    pub(crate) was_planning: bool,
}

#[derive(Default)]
pub struct MotionIntent {
    phase: MotionPhase,
    captured_at_ms: u64,
    ticket: Option<MotionTicket>,
    deadline: Option<u64>,
    claim_sent_at: Option<u64>,
    grant: Option<MotionGrant>,
    grant_deadline: Option<u64>,
    receipt_seq: u64,
    bridge_dispatched: bool,
    pending_cancel: Option<MotionCancellation>,
}
impl MotionIntent {
    pub fn phase(&self) -> MotionPhase {
        self.phase
    }
    pub fn ticket(&self) -> Option<&MotionTicket> {
        self.ticket.as_ref()
    }
    pub fn deadline(&self) -> Option<u64> {
        self.deadline
    }
    pub fn busy(&self) -> bool {
        matches!(
            self.phase,
            MotionPhase::Planning
                | MotionPhase::Claiming
                | MotionPhase::Authorized
                | MotionPhase::Started
        ) || (self.phase == MotionPhase::PlannedOnly && self.deadline.is_some())
    }
    pub fn begin(
        &mut self,
        scope: MotionScope,
        protocol: MotionProtocol,
        request_id: String,
        now_ms: u64,
    ) -> Option<MotionTicket> {
        if now_ms > (1u64 << 53) - 1
            || self.busy()
            || self.pending_cancel.is_some()
            || self
                .ticket
                .as_ref()
                .is_some_and(|old| old.request_id == request_id)
            || !valid_identifier(&request_id, 96, true)
            || (protocol == MotionProtocol::ProposalV1
                && scope
                    .renderer
                    .as_ref()
                    .is_none_or(|binding| !binding.belongs_to(&scope.identity)))
        {
            return None;
        }
        let ticket = MotionTicket {
            request_id,
            scope,
            protocol,
        };
        *self = Self {
            phase: MotionPhase::Planning,
            captured_at_ms: now_ms,
            ticket: Some(ticket.clone()),
            deadline: Some(now_ms.saturating_add(u64::from(MOTION_PLAN_TIMEOUT_MS))),
            ..Self::default()
        };
        Some(ticket)
    }
    fn current(&self, ticket: &MotionTicket, phase: MotionPhase) -> bool {
        self.phase == phase && self.ticket.as_ref() == Some(ticket)
    }
    fn queue_cancel(&mut self, phase: MotionPhase, reason: MotionCancelReason) {
        if !self.busy() {
            return;
        }
        let Some(ticket) = self.ticket.clone() else {
            return;
        };
        self.pending_cancel = Some(MotionCancellation {
            ticket,
            reason,
            execution_id: self
                .grant
                .as_ref()
                .map(|grant| grant.execution_id().to_owned()),
            was_planning: self.phase == MotionPhase::Planning,
        });
        self.phase = phase;
        self.deadline = None;
    }
    fn check_deadline(&mut self, now_ms: u64) {
        if self.deadline.is_some_and(|deadline| now_ms >= deadline) {
            self.queue_cancel(
                MotionPhase::ExpiredUnconfirmed,
                MotionCancelReason::LeaseExpired,
            );
        }
    }
    /// Also drain cancellations generated by a response that arrived after its deadline.
    pub fn expire(&mut self, now_ms: u64) -> Option<MotionCancellation> {
        self.check_deadline(now_ms);
        self.pending_cancel.take()
    }
    pub fn failed(
        &mut self,
        ticket: &MotionTicket,
        reason: MotionCancelReason,
    ) -> Option<MotionCancellation> {
        if self.ticket.as_ref() != Some(ticket) {
            return None;
        }
        self.queue_cancel(MotionPhase::Unconfirmed, reason);
        self.pending_cancel.take()
    }
    pub fn cancel(&mut self, reason: MotionCancelReason) -> Option<MotionCancellation> {
        self.queue_cancel(MotionPhase::Cancelling, reason);
        self.pending_cancel.take()
    }
    pub fn rebind(&mut self, next: Option<&MotionScope>) -> Option<MotionCancellation> {
        let old = self.ticket.as_ref()?;
        if next == Some(&old.scope) {
            return None;
        }
        let reason = if next.is_none_or(|scope| scope.mount_id != old.scope.mount_id) {
            MotionCancelReason::Unmounted
        } else {
            MotionCancelReason::Preempted
        };
        let cancel = self.cancel(reason);
        // Old feedback cannot appear under a new learner or new mount.
        *self = Self::default();
        cancel
    }
    /// A plan never authorizes a bridge command. Dispatch `expire(now_ms)` after this event.
    pub fn plan_result(
        &mut self,
        ticket: &MotionTicket,
        result: Result<&Value, ()>,
        now_ms: u64,
    ) -> bool {
        if !self.current(ticket, MotionPhase::Planning) {
            return false;
        }
        self.check_deadline(now_ms);
        if self.phase == MotionPhase::ExpiredUnconfirmed {
            return true;
        }
        if let Ok(reply) = result {
            if let Some(remaining) = candidate_remaining(ticket, reply) {
                self.phase = MotionPhase::PlannedOnly;
                self.deadline = Some(now_ms.saturating_add(remaining));
                return true;
            }
            if accepts_plan(ticket, reply) {
                // A legacy plan, even in response to a C1 request, carries no claim right.
                self.phase = MotionPhase::PlannedOnly;
                self.deadline = None;
                return true;
            }
        }
        self.queue_cancel(MotionPhase::Unconfirmed, MotionCancelReason::Preempted);
        true
    }
    fn capture_expired(&self, now_ms: u64) -> bool {
        now_ms < self.captured_at_ms || now_ms - self.captured_at_ms >= B_CAPTURE_BUDGET_MS
    }
    pub fn begin_claim(&mut self, now_ms: u64) -> Option<MotionTicket> {
        self.check_deadline(now_ms);
        let ticket = self.ticket.as_ref()?;
        if self.phase != MotionPhase::PlannedOnly
            || self.deadline.is_none()
            || ticket.protocol != MotionProtocol::ProposalV1
        {
            return None;
        }
        if self.capture_expired(now_ms) {
            self.queue_cancel(
                MotionPhase::ExpiredUnconfirmed,
                MotionCancelReason::LeaseExpired,
            );
            return None;
        }
        self.phase = MotionPhase::Claiming;
        self.claim_sent_at = Some(now_ms);
        Some(ticket.clone())
    }
    /// A true result permits one delivery of the verified grant to B. It is not a start receipt.
    pub fn accept_grant(
        &mut self,
        ticket: &MotionTicket,
        grant: &MotionGrant,
        now_ms: u64,
    ) -> bool {
        if !self.current(ticket, MotionPhase::Claiming) || grant.ticket() != ticket {
            return false;
        }
        self.check_deadline(now_ms);
        if self.phase != MotionPhase::Claiming {
            return false;
        }
        let Some(sent) = self.claim_sent_at else {
            return false;
        };
        // Charge the full round trip against the reported remaining lease.
        let deadline = sent.saturating_add(grant.remaining_lease_ms());
        self.grant = Some(grant.clone());
        self.grant_deadline = Some(deadline);
        self.deadline = Some(deadline);
        self.check_deadline(now_ms);
        if self.phase != MotionPhase::Claiming {
            return false;
        }
        self.phase = MotionPhase::Authorized;
        true
    }
    /// Take the normalized grant at most once. The actual renderer owns presenting it.
    pub fn take_bridge_grant(
        &mut self,
        ticket: &MotionTicket,
        local_binding: &Value,
        now_ms: u64,
    ) -> Option<Value> {
        if !self.current(ticket, MotionPhase::Authorized) || self.bridge_dispatched {
            return None;
        }
        self.check_deadline(now_ms);
        if self.phase != MotionPhase::Authorized {
            return None;
        }
        let deadline = self.deadline?;
        let grant = self.grant.as_ref()?;
        if self.capture_expired(now_ms) || deadline.saturating_sub(now_ms) < 1_200 {
            self.queue_cancel(MotionPhase::Unconfirmed, MotionCancelReason::LeaseExpired);
            return None;
        }
        let Some(payload) = grant.bridge_value(local_binding, deadline) else {
            self.queue_cancel(MotionPhase::Unconfirmed, MotionCancelReason::Preempted);
            return None;
        };
        self.bridge_dispatched = true;
        Some(payload)
    }
    /// Apply the ordered receipt after acceptance by Core, using the original ticket.
    pub fn accepted_receipt(
        &mut self,
        ticket: &MotionTicket,
        sent: &MotionPost,
        reply: &Value,
        now_ms: u64,
    ) -> bool {
        if self.ticket.as_ref() != Some(ticket)
            || !self.bridge_dispatched
            || self
                .grant_deadline
                .is_none_or(|deadline| now_ms >= deadline)
        {
            return false;
        }
        self.check_deadline(now_ms);
        let Some(grant) = self.grant.as_ref() else {
            return false;
        };
        let Some((sequence, report)) = grant.confirmed_report(sent, reply) else {
            return false;
        };
        if sequence <= self.receipt_seq {
            return false;
        }
        let locally_retired = matches!(
            self.phase,
            MotionPhase::Cancelling | MotionPhase::Unconfirmed | MotionPhase::RevokedUnconfirmed
        );
        if locally_retired && report == MotionReport::Started && self.receipt_seq == 0 {
            // A real earlier start can support the next accepted terminal without reopening
            // joystick/animation authority during an already requested stop.
            self.receipt_seq = sequence;
            return true;
        }
        self.phase = match (self.phase, report) {
            (MotionPhase::Authorized, MotionReport::Started) => MotionPhase::Started,
            (MotionPhase::Started, MotionReport::Completed) => MotionPhase::Completed,
            (_, MotionReport::Completed) if locally_retired && self.receipt_seq > 0 => {
                MotionPhase::Completed
            }
            (
                MotionPhase::Authorized
                | MotionPhase::Started
                | MotionPhase::Cancelling
                | MotionPhase::RevokedUnconfirmed
                | MotionPhase::Unconfirmed,
                MotionReport::Interrupted,
            ) => MotionPhase::Interrupted,
            _ => return false,
        };
        self.receipt_seq = sequence;
        if self.phase != MotionPhase::Started {
            self.deadline = None;
        }
        true
    }
    /// Stop the bound local bridge immediately when this returns true. The status
    /// is already authoritative on Core, so there is no second HTTP cancellation.
    pub fn core_ended(&mut self, end: &CoreMotionEnd) -> bool {
        if self.ticket.as_ref() != Some(&end.ticket)
            || (!self.busy() && self.phase != MotionPhase::Cancelling)
            || self
                .grant
                .as_ref()
                .is_some_and(|grant| Some(grant.execution_id()) != end.execution_id.as_deref())
        {
            return false;
        }
        self.phase = end.phase;
        self.deadline = None;
        self.pending_cancel = None;
        true
    }
    /// Even an accepted cancellation confirms no renderer terminal outcome.
    pub fn cancelled(
        &mut self,
        cancellation: &MotionCancellation,
        confirmed_revocation: bool,
    ) -> bool {
        if !self.current(&cancellation.ticket, MotionPhase::Cancelling) {
            return false;
        }
        self.phase = if confirmed_revocation {
            MotionPhase::RevokedUnconfirmed
        } else {
            MotionPhase::Unconfirmed
        };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion_adapter::{C1_VERSION, PLAN_CANCEL_PATH, PLAN_PATH};
    use serde_json::json;

    fn identity() -> Value {
        json!({"namespace":"simulator","learner_id":"learner-a","learner_epoch":2,"session_id":"session-a","generation":1})
    }
    use crate::motion_adapter::WaveRegistration;

    fn renderer(mount: &str, epoch: u64) -> Value {
        json!({"renderer_instance_id": mount,"execution_epoch":epoch,"rig_version":"wave_stay_v1"})
    }
    fn local_at(mount: &str, epoch: u64) -> Value {
        json!({"identity":identity(),"renderer_instance_id":mount,"execution_epoch":epoch,"rig_version":"xiaoyu_wave_v1"})
    }
    fn local() -> Value {
        local_at("mount-a", 3)
    }
    fn registration_reply(mount: &str, epoch: u64) -> Value {
        json!({"contract_version":C1_VERSION,"identity":identity(),"renderer":renderer(mount,epoch),
            "rig":{"rig_id":"xiaoyu_lite","rig_version":"wave_stay_v1","named_actions":["wave"]},"replay":false})
    }
    fn registered(mount: &str, epoch: u64) -> RendererBinding {
        let local = local_at(mount, 3);
        let wire = format!("wire-{mount}");
        WaveRegistration::capture(&local, &wire, None)
            .unwrap()
            .accept(&local, &registration_reply(&wire, epoch))
            .unwrap()
    }
    fn scope(mount: &str) -> MotionScope {
        let data = json!({"session":{"namespace":"simulator","learner_id":"learner-a","session_id":"session-a","generation":1,"activity_id":"story-instance","status":"idle"},"learners":[{"namespace":"simulator","learner_id":"learner-a","epoch":2}]});
        MotionScope::capture(
            &data,
            Some(ActivityKind::Story),
            mount,
            Some(registered(mount, 7)),
        )
        .unwrap()
    }
    fn start(protocol: MotionProtocol) -> (MotionIntent, MotionTicket) {
        let mut intent = MotionIntent::default();
        let ticket = intent
            .begin(scope("mount-a"), protocol, "wave-a".into(), 100)
            .unwrap();
        (intent, ticket)
    }
    fn wave() -> Value {
        json!({"protocol_version":1,"plan_id":"wave-a","duration_ms":1200,"action":"wave","root_motion":{"kind":"stay","target":null},"keyframes":[]})
    }
    fn plan_reply() -> Value {
        json!({"request_id":"wave-a","identity": identity(),"plan":wave(),"execution":{"status":"planned_only","executed":false,"virtual_only":true,"actuator_execution":false,"requires_renderer_binding":true}})
    }
    fn core_record(status: &str) -> Value {
        json!({"contract_version":C1_VERSION,"identity":identity(),"renderer":renderer("wire-mount-a",7),"request_id":"wave-a","status":status,"virtual_only":true,"actuator_execution":false})
    }
    fn candidate() -> Value {
        let mut reply = plan_reply();
        let mut record = core_record("candidate_ready");
        record["candidate_remaining_ms"] = json!(10_000);
        record["executed"] = json!(false);
        reply["execution"] = record;
        reply
    }
    fn claim_reply(lease: u64) -> Value {
        let mut reply = core_record("authorized");
        let fields = json!({"source":"server_authorization","reason":null,"execution_id":"execution-a","plan":wave(),"action":"wave","duration_ms":1200,
            "lease_remaining_ms":lease,"receipt_seq":0,"last_receipt":null,"replay":false});
        reply
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        reply
    }
    fn grant(ticket: &MotionTicket, lease: u64) -> MotionGrant {
        MotionGrant::from_reply(ticket, &claim_reply(lease)).unwrap()
    }
    fn claiming() -> (MotionIntent, MotionTicket) {
        let (mut intent, ticket) = start(MotionProtocol::ProposalV1);
        assert!(intent.plan_result(&ticket, Ok(&candidate()), 500));
        assert_eq!(intent.phase(), MotionPhase::PlannedOnly);
        assert_eq!(intent.begin_claim(600), Some(ticket.clone()));
        assert_eq!(intent.begin_claim(601), None);
        (intent, ticket)
    }
    fn renderer_report(status: &str, seq: u64) -> Value {
        let mut local = local();
        let (reason, elapsed) = match status {
            "started" => (Value::Null, 20),
            "completed" => (Value::Null, 1200),
            _ => (json!("offscreen"), 0),
        };
        let extra = json!({"bridge_version":"b_renderer_v1","source":"browser_renderer","request_id":"wave-a",
            "execution_id":"execution-a","receipt_seq":seq,"status":status,"reason":reason,"elapsed_ms":elapsed});
        local
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({"kind":"receipt","receipt":local})
    }
    fn receipt_ack(sent: &MotionPost) -> Value {
        let body = &sent.body;
        let mut ack = core_record(body["status"].as_str().unwrap());
        let extra = json!({"source":"browser_renderer_report","receipt_seq":body["receipt_seq"],
            "reason":body["reason"],"execution_id":body["execution_id"], "replay":false,
            "last_receipt":{"source":"browser_renderer_report","status":body["status"],"reason":body["reason"],"receipt_seq":body["receipt_seq"]}});
        ack.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        ack
    }
    fn deliver(
        intent: &mut MotionIntent,
        ticket: &MotionTicket,
        status: &str,
        seq: u64,
        now: u64,
    ) -> bool {
        let Some(sent) = grant(ticket, 5000).receipt_request(&renderer_report(status, seq)) else {
            return false;
        };
        intent.accepted_receipt(ticket, &sent, &receipt_ack(&sent), now)
    }
    #[test]
    fn registration_pairs_only_the_echoed_wire_mount_with_the_captured_robot() {
        let prior = renderer("retired-wire", 55);
        let capture = WaveRegistration::capture(&local(), "new-wire", Some(&prior)).unwrap();
        assert_eq!(capture.request().body["replaces_renderer"], prior);
        assert_eq!(capture.request().body["renderer_instance_id"], "new-wire");
        assert_eq!(capture.request().body["rig"]["rig_version"], "wave_stay_v1");
        let reply = registration_reply("new-wire", 56);
        assert!(capture.accept(&local_at("mount-a", 4), &reply).is_none());
        assert!(capture.accept(&local_at("mount-b", 3), &reply).is_none());
        assert!(capture
            .accept(&local(), &registration_reply("elsewhere", 56))
            .is_none());
        assert!(capture
            .accept(&local(), &registration_reply("new-wire", 0))
            .is_none());
        let mut invalid_local = local();
        invalid_local["rig_version"] = json!("wave_stay_v1");
        assert!(WaveRegistration::capture(&invalid_local, "new-wire", None).is_none());
        assert!(WaveRegistration::capture(&local(), "retired-wire", Some(&prior)).is_none());
        let binding = capture.accept(&local(), &reply).unwrap();
        assert_eq!(binding.value(), renderer("new-wire", 56));
        let command = binding.request_command(4).unwrap();
        assert_eq!(command["binding"], local());
        let event = json!({"kind":"request","intent_id":4,"request_id":"wave-blue","binding":local(),"captured_at_ms":1240.75});
        assert_eq!(
            binding.confirmed_request(4, &event),
            Some(("wave-blue", 1240.75))
        );
        assert!(binding.confirmed_request(5, &event).is_none());
        assert!(binding.request_command(0).is_none());
        let mut stale = event.clone();
        stale["binding"]["execution_epoch"] = json!(56);
        assert!(binding.confirmed_request(4, &stale).is_none());
    }
    #[test]
    fn observations_preserve_the_reported_root_and_use_the_server_epoch() {
        let binding = registered("mount-a", 7);
        let snapshot = json!({"mount":local(),"binding":local(),"unavailable_reason":null,
            "rig":{"root":{"x":0.75,"y":0.0,"z":0.25,"yaw_deg":322.0}}});
        let first = binding.observation(&snapshot, 1).unwrap();
        assert_eq!(first.path, "/api/companion/renderer/observe");
        assert_eq!(first.body["renderer"], renderer("wire-mount-a", 7));
        assert_eq!(first.body["position"], json!([0.75, 0.0, 0.25]));
        assert_eq!(first.body["yaw_deg"], json!(-38.0));
        assert!(binding.observation(&snapshot, 0).is_none());
        for (field, value) in [
            ("unavailable_reason", json!("hidden")),
            ("mount", local_at("mount-a", 4)),
            ("binding", Value::Null),
            ("rig", json!({"root":{"x":0,"y":1,"z":0.25,"yaw_deg":0}})),
        ] {
            let mut invalid = snapshot.clone();
            invalid[field] = value;
            assert!(binding.observation(&invalid, 2).is_none());
        }
    }
    #[test]
    fn c1_cancels_only_the_scoped_reservation_and_confirms_the_original_record() {
        let (mut intent, ticket) = start(MotionProtocol::ProposalV1);
        let cancel = intent.cancel(MotionCancelReason::Hidden).unwrap();
        let posts = cancel.requests();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].path, "/api/companion/motion/execution/cancel");
        assert_eq!(posts[0].body["request_id"], ticket.request_id);
        assert_eq!(posts[0].body["renderer"], renderer("wire-mount-a", 7));
        let mut reply = core_record("retired");
        reply["executed"] = json!(false);
        reply["reason"] = json!("hidden");
        reply["planning_cancelled"] = json!(true);
        reply["renderer_retired"] = json!(true);
        assert!(cancel.confirmed(&reply));
        reply["request_id"] = json!("other");
        assert!(!cancel.confirmed(&reply));
        assert!(!cancel.confirmed(&json!({"request_id":"wave-a","cancelled":true})));
    }
    #[test]
    fn late_candidate_cannot_reopen_bs_local_capture_or_extend_its_claim_window() {
        let (mut intent, ticket) = start(MotionProtocol::ProposalV1);
        assert!(intent.plan_result(&ticket, Ok(&candidate()), 90_200));
        assert!(intent.begin_claim(90_201).is_none());
        assert_eq!(intent.phase(), MotionPhase::ExpiredUnconfirmed);
        let (mut next, ticket) = start(MotionProtocol::ProposalV1);
        let mut partial = candidate();
        partial["execution"]["candidate_remaining_ms"] = json!(6);
        assert!(next.plan_result(&ticket, Ok(&partial), 500));
        assert!(next.begin_claim(506).is_none());
        assert_eq!(next.phase(), MotionPhase::ExpiredUnconfirmed);
    }
    #[test]
    fn renderer_report_requires_the_original_core_ack_and_no_synthetic_terminal() {
        let (mut intent, ticket) = claiming();
        let grant = grant(&ticket, 5000);
        assert!(intent.accept_grant(&ticket, &grant, 700));
        assert!(intent.take_bridge_grant(&ticket, &local(), 701).is_some());
        let valid = renderer_report("started", 1);
        let post = grant.receipt_request(&valid).unwrap();
        assert_eq!(post.path, "/api/companion/motion/receipt");
        assert!(post.body.get("reason").is_none() && post.body.get("request_id").is_none());
        for (field, value) in [
            ("status", json!("completed")),
            ("receipt_seq", json!(2)),
            ("source", json!("server_authorization")),
            ("execution_id", json!("different")),
            ("last_receipt", Value::Null),
        ] {
            let mut wrong = receipt_ack(&post);
            wrong[field] = value;
            assert!(!intent.accepted_receipt(&ticket, &post, &wrong, 750));
        }
        for (field, value) in [
            ("source", json!("local_greet")),
            ("execution_epoch", json!(7)),
            ("elapsed_ms", json!(0)),
        ] {
            let mut wrong = valid.clone();
            wrong["receipt"][field] = value;
            assert!(grant.receipt_request(&wrong).is_none());
        }
        let mut unknown = renderer_report("interrupted", 2);
        unknown["receipt"]["reason"] = json!("free_form_reason");
        assert!(grant.receipt_request(&unknown).is_none());
        assert_eq!(intent.phase(), MotionPhase::Authorized);
    }
    #[test]
    fn planning_uses_its_own_budget_and_legacy_never_claims() {
        let (mut intent, ticket) = start(MotionProtocol::LegacyPlanOnly);
        let post = ticket.plan_request("  原地轻轻挥手  ").unwrap();
        assert_eq!(post.path, PLAN_PATH);
        assert_eq!(
            post.body,
            json!({"request_id":"wave-a","learner_id":"learner-a","instruction":"原地轻轻挥手","allow_remote_fallback":false})
        );
        assert!(ticket.plan_request(" ").is_none());
        assert!(ticket.plan_request(&"鲸".repeat(301)).is_none());
        assert!(intent.expire(20_101).is_none());
        assert_eq!(intent.phase(), MotionPhase::Planning);
        assert!(intent
            .begin(
                scope("mount-a"),
                MotionProtocol::LegacyPlanOnly,
                "new-double-click".into(),
                21_000
            )
            .is_none());
        assert!(intent.plan_result(&ticket, Ok(&plan_reply()), 95_099));
        assert_eq!(intent.phase(), MotionPhase::PlannedOnly);
        assert!(!intent.plan_result(&ticket, Ok(&plan_reply()), 95_099));
        assert!(intent.begin_claim(95_100).is_none());
        assert!(ticket.claim_request().is_none() && ticket.status_request().is_none());
        assert!(intent.expire(200_000).is_none());
    }
    #[test]
    fn an_overdue_reply_retires_before_it_can_replace_the_deadline_timer() {
        let (mut intent, ticket) = start(MotionProtocol::LegacyPlanOnly);
        assert!(intent.plan_result(&ticket, Ok(&plan_reply()), 95_100));
        assert_eq!(intent.phase(), MotionPhase::ExpiredUnconfirmed);
        let cancel = intent.expire(95_101).unwrap();
        let requests = cancel.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].path, PLAN_CANCEL_PATH);
        assert_eq!(requests[0].body, json!({"request_id":"wave-a"}));
        assert!(!intent.cancelled(&cancel, true));
        assert!(intent.expire(150_000).is_none());
        assert!(!intent.plan_result(&ticket, Ok(&plan_reply()), 150_001));
    }
    #[test]
    fn owner_activity_and_renderer_changes_discard_old_tickets_including_aba() {
        let original = scope("mount-a");
        let mut changes = Vec::new();
        let mut other = original.clone();
        other.identity.namespace = "real".into();
        changes.push(other);
        let mut other = original.clone();
        other.identity.learner_id = "learner-b".into();
        changes.push(other);
        let mut other = original.clone();
        other.identity.learner_epoch += 1;
        changes.push(other);
        let mut other = original.clone();
        other.identity.session_id = "new-session".into();
        changes.push(other);
        let mut other = original.clone();
        other.identity.generation += 1;
        changes.push(other);
        let mut other = original.clone();
        other.activity_id = "other-story".into();
        changes.push(other);
        let mut other = original.clone();
        other.activity_kind = Some(ActivityKind::Play);
        changes.push(other);
        let mut other = original.clone();
        other.renderer = Some(registered("mount-a", 8));
        changes.push(other);
        changes.push(scope("mount-b"));
        for other in changes {
            let (mut intent, old) = start(MotionProtocol::LegacyPlanOnly);
            assert!(intent.rebind(Some(&original)).is_none());
            let stopped = intent.rebind(Some(&other)).unwrap();
            assert_eq!(stopped.ticket, old);
            let current = intent
                .begin(
                    original.clone(),
                    MotionProtocol::LegacyPlanOnly,
                    "fresh-id".into(),
                    110,
                )
                .unwrap();
            assert!(!intent.cancelled(&stopped, true));
            assert!(!intent.plan_result(&old, Ok(&plan_reply()), 112));
            assert_eq!(intent.ticket(), Some(&current));
            assert_eq!(intent.phase(), MotionPhase::Planning);
        }
    }
    #[test]
    fn explicit_cancel_and_transport_failure_do_not_assert_a_renderer_outcome() {
        let (mut intent, ticket) = start(MotionProtocol::LegacyPlanOnly);
        let cancel = intent.cancel(MotionCancelReason::Hidden).unwrap();
        assert_eq!(intent.phase(), MotionPhase::Cancelling);
        assert!(!intent.plan_result(&ticket, Ok(&plan_reply()), 501));
        assert!(intent.cancel(MotionCancelReason::ExplicitCancel).is_none());
        assert!(!cancel.planning_cancel_confirmed(&json!({"request_id":"other","cancelled":true})));
        assert!(
            !cancel.planning_cancel_confirmed(&json!({"request_id":"wave-a","cancelled":false}))
        );
        assert!(intent.cancelled(
            &cancel,
            cancel.planning_cancel_confirmed(&json!({"request_id":"wave-a","cancelled":true}))
        ));
        assert_eq!(intent.phase(), MotionPhase::RevokedUnconfirmed);
        let (mut next, ticket) = start(MotionProtocol::LegacyPlanOnly);
        assert!(next.plan_result(&ticket, Err(()), 650));
        assert_eq!(next.phase(), MotionPhase::Unconfirmed);
        assert!(next.expire(650).is_some());
    }
    #[test]
    fn unbound_plan_responses_and_unverified_candidates_cannot_claim() {
        let (mut intent, ticket) = start(MotionProtocol::ProposalV1);
        let expected = json!({"contract_version":C1_VERSION,"expected_identity":identity(),"renderer":renderer("wire-mount-a",7),"request_id":"wave-a"});
        assert_eq!(ticket.claim_request().unwrap().body, expected);
        let mut request = expected.clone();
        request["instruction"] = json!("wave");
        request["allow_remote_fallback"] = json!(false);
        request["learner_id"] = json!("learner-a");
        assert_eq!(ticket.plan_request("wave").unwrap().body, request);
        for (field, value) in [
            ("renderer", renderer("wire-mount-b", 7)),
            ("identity", json!({"learner_epoch":8})),
            ("request_id", json!("other")),
            ("actuator_execution", json!(true)),
            ("contract_version", json!("old")),
        ] {
            let mut candidate = candidate();
            candidate["execution"][field] = value.clone();
            assert!(candidate_remaining(&ticket, &candidate).is_none());
            let mut claim = claim_reply(5000);
            claim[field] = value;
            assert!(MotionGrant::from_reply(&ticket, &claim).is_none());
        }
        for (field, replacement) in [
            ("plan_id", json!("other")),
            ("duration_ms", json!(1199)),
            ("action", json!("nod")),
            ("root_motion", json!({"kind":"stay","target":[0,0]})),
            ("root_motion", json!({"kind":"walk_to"})),
            ("keyframes", json!([{"at_ms":0}])),
            ("surprise", json!(true)),
        ] {
            let mut invalid = candidate();
            invalid["plan"][field] = replacement.clone();
            assert!(candidate_remaining(&ticket, &invalid).is_none());
            let mut claim = claim_reply(5000);
            claim["plan"][field] = replacement;
            assert!(MotionGrant::from_reply(&ticket, &claim).is_none());
        }
        assert!(intent.plan_result(&ticket, Ok(&plan_reply()), 300));
        assert!(intent.begin_claim(301).is_none());
        assert_eq!(intent.phase(), MotionPhase::PlannedOnly);
    }
    #[test]
    fn only_a_bound_grant_and_ordered_receipts_can_report_completion() {
        let (mut intent, ticket) = claiming();
        let grant = grant(&ticket, 5000);
        assert!(intent.accept_grant(&ticket, &grant, 1100));
        assert_eq!(intent.phase(), MotionPhase::Authorized);
        assert!(!intent.accept_grant(&ticket, &grant, 1200));
        assert!(!deliver(&mut intent, &ticket, "started", 1, 1201));
        let dispatch = intent.take_bridge_grant(&ticket, &local(), 1202).unwrap();
        assert_eq!(dispatch["deadline_ms"], 5600); // claim was sent at 600, not 1100
        assert_eq!(dispatch["status"], "authorized");
        assert_eq!(dispatch["plan"]["root_motion"], wave()["root_motion"]);
        assert_eq!(dispatch["rig_version"], "xiaoyu_wave_v1");
        assert_eq!(dispatch["renderer_instance_id"], "mount-a");
        assert_eq!(dispatch["execution_epoch"], 3);
        assert!(intent.take_bridge_grant(&ticket, &local(), 1203).is_none());
        assert!(!deliver(&mut intent, &ticket, "completed", 2, 1300));
        assert!(deliver(&mut intent, &ticket, "started", 1, 1301));
        assert!(!deliver(&mut intent, &ticket, "started", 1, 1302));
        assert_eq!(intent.phase(), MotionPhase::Started);
        let final_post = grant
            .receipt_request(&renderer_report("completed", 2))
            .unwrap();
        let mut wrong = receipt_ack(&final_post);
        wrong["renderer"] = renderer("wire-mount-b", 7);
        assert!(!intent.accepted_receipt(&ticket, &final_post, &wrong, 2501));
        assert_eq!(intent.phase(), MotionPhase::Started);
        assert!(deliver(&mut intent, &ticket, "completed", 2, 2502));
        assert!(!deliver(&mut intent, &ticket, "completed", 2, 2503));
        assert_eq!(intent.phase(), MotionPhase::Completed);
        assert!(intent.expire(100_000).is_none());
    }
    #[test]
    fn short_lease_or_conflicting_actual_rig_never_reaches_the_bridge() {
        for (lease, now, rig) in [(5000, 650, "wave_stay_v1"), (2000, 1500, "xiaoyu_wave_v1")] {
            let (mut intent, ticket) = claiming();
            assert!(intent.accept_grant(&ticket, &grant(&ticket, lease), now));
            let mut actual = local();
            actual["rig_version"] = json!(rig);
            assert!(intent.take_bridge_grant(&ticket, &actual, now).is_none());
            assert_eq!(intent.phase(), MotionPhase::Unconfirmed);
            let cancel = intent.expire(now).unwrap();
            assert_eq!(cancel.execution_id.as_deref(), Some("execution-a"));
            let posts = cancel.requests();
            assert_eq!(posts.len(), 1);
            assert_eq!(posts[0].path, "/api/companion/motion/execution/cancel");
            assert_eq!(posts[0].body["renderer"], renderer("wire-mount-a", 7));
        }
    }
    #[test]
    fn elapsed_duration_is_not_completion_and_expiry_rejects_late_receipts() {
        let (mut intent, ticket) = claiming();
        assert!(intent.accept_grant(&ticket, &grant(&ticket, 5000), 650));
        assert!(intent.take_bridge_grant(&ticket, &local(), 650).is_some());
        assert!(deliver(&mut intent, &ticket, "started", 1, 700));
        assert!(intent.expire(2000).is_none());
        assert_eq!(intent.phase(), MotionPhase::Started);
        assert!(intent.expire(5600).is_some());
        assert!(!deliver(&mut intent, &ticket, "completed", 2, 5601));
        assert_eq!(intent.phase(), MotionPhase::ExpiredUnconfirmed);
        let (mut intent, ticket) = claiming();
        assert!(intent.accept_grant(&ticket, &grant(&ticket, 5000), 680));
        assert!(intent.take_bridge_grant(&ticket, &local(), 690).is_some());
        let mut bad = renderer_report("interrupted", 1);
        bad["receipt"]["reason"] = Value::Null;
        assert!(grant(&ticket, 5000).receipt_request(&bad).is_none());
        let interrupted = grant(&ticket, 5000)
            .receipt_request(&renderer_report("interrupted", 1))
            .unwrap();
        assert_eq!(interrupted.body["reason"], "hidden");
        assert!(intent.accepted_receipt(&ticket, &interrupted, &receipt_ack(&interrupted), 701));
        assert_eq!(intent.phase(), MotionPhase::Interrupted);
        assert!(!deliver(&mut intent, &ticket, "started", 2, 704));
    }
    #[test]
    fn revoked_status_is_scoped_to_the_core_grant_and_never_confirms_stop() {
        let (mut intent, ticket) = claiming();
        assert!(intent.accept_grant(&ticket, &grant(&ticket, 5_000), 800));
        assert!(intent.take_bridge_grant(&ticket, &local(), 801).is_some());
        let mut status = core_record("revoked_unconfirmed");
        status["source"] = json!("server_revocation");
        status["execution_id"] = json!("execution-a");
        let mut wrong = status.clone();
        wrong["renderer"] = renderer("wire-mount-b", 7);
        assert!(CoreMotionEnd::from_reply(&ticket, &wrong).is_none());
        wrong = status.clone();
        wrong["execution_id"] = json!("other-grant");
        assert!(!intent.core_ended(&CoreMotionEnd::from_reply(&ticket, &wrong).unwrap()));
        let end = CoreMotionEnd::from_reply(&ticket, &status).unwrap();
        assert!(intent.core_ended(&end));
        assert_eq!(intent.phase(), MotionPhase::RevokedUnconfirmed);
        assert!(!deliver(&mut intent, &ticket, "completed", 2, 1000));
        assert!(!intent.core_ended(&end));
        assert!(intent.expire(20_500).is_none());
    }
}
