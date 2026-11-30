//! Existing planning protocol and isolated C1 adapters for A b9c3797 and B 21f88fc.
//! This module constructs values only. The host chooses the deployed protocol and performs I/O.
use crate::motion_intent::{
    MotionCancelReason, MotionCancellation, MotionIdentity, MotionPhase, MotionProtocol,
    MotionTicket,
};
use serde_json::{json, Value};
use wasm_bindgen::JsCast;

pub const PLAN_PATH: &str = "/api/companion/motion/plan";
pub const PLAN_CANCEL_PATH: &str = "/api/companion/motion/cancel";
pub const C1_VERSION: &str = "companion_motion_c1_v1";
pub(crate) const WORLD_PATH: &str = "/api/companion/world";
const REGISTER_PATH: &str = "/api/companion/renderer/register";
const OBSERVE_PATH: &str = "/api/companion/renderer/observe";
const RECEIPT_PATH: &str = "/api/companion/motion/receipt";
const CLAIM_PATH: &str = "/api/companion/motion/claim";
const EXECUTION_CANCEL_PATH: &str = "/api/companion/motion/execution/cancel";
const EXECUTION_STATUS_PATH: &str = "/api/companion/motion/execution/status";
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
const EXECUTION_LEASE_MS: u64 = 5_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MotionPost {
    pub path: &'static str,
    pub body: Value,
}

/// Random per intent, including across tabs and remounts. Fail closed if Web Crypto is unavailable.
pub fn new_request_id() -> Option<String> {
    use js_sys::{Function, Reflect, Uint8Array};
    use std::fmt::Write;
    if !cfg!(target_arch = "wasm32") {
        return None;
    }
    let window = web_sys::window()?;
    let crypto = Reflect::get(window.as_ref(), &"crypto".into()).ok()?;
    let fill = Reflect::get(&crypto, &"getRandomValues".into())
        .ok()?
        .dyn_into::<Function>()
        .ok()?;
    let bytes = Uint8Array::new_with_length(16);
    fill.call1(&crypto, &bytes).ok()?;
    let mut id = String::from("motion-");
    for byte in bytes.to_vec() {
        write!(id, "{byte:02x}").ok()?;
    }
    Some(id)
}

pub(crate) fn valid_identifier(value: &str, limit: usize, token: bool) -> bool {
    !value.trim().is_empty()
        && value.len() <= limit
        && !value.chars().any(char::is_control)
        && (!token
            || value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)))
}
fn safe_counter(value: &Value) -> Option<u64> {
    value.as_u64().filter(|v| *v <= MAX_SAFE_INTEGER)
}
fn exact_keys(value: &Value, keys: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.len() == keys.len() && keys.iter().all(|key| map.contains_key(*key)))
}

impl MotionIdentity {
    pub(crate) fn from_fields(
        namespace: &str,
        learner: &str,
        epoch: u64,
        session: &str,
        generation: u64,
    ) -> Option<Self> {
        (matches!(namespace, "real" | "simulator")
            && valid_identifier(learner, 128, false)
            && valid_identifier(session, 128, false)
            && epoch <= MAX_SAFE_INTEGER
            && generation <= MAX_SAFE_INTEGER)
            .then(|| Self {
                namespace: namespace.into(),
                learner_id: learner.into(),
                learner_epoch: epoch,
                session_id: session.into(),
                generation,
            })
    }
    fn parse(value: &Value) -> Option<Self> {
        let identity = Self::from_fields(
            value["namespace"].as_str()?,
            value["learner_id"].as_str()?,
            safe_counter(&value["learner_epoch"])?,
            value["session_id"].as_str()?,
            safe_counter(&value["generation"])?,
        )?;
        (identity.value() == *value).then_some(identity)
    }
    pub fn value(&self) -> Value {
        json!({"namespace":self.namespace,"learner_id":self.learner_id,"learner_epoch":self.learner_epoch,"session_id":self.session_id,"generation":self.generation})
    }
}

fn wave_rig_declaration() -> Value {
    json!({"rig_id":"xiaoyu_lite","rig_version":"wave_stay_v1","named_actions":["wave"]})
}

pub(crate) fn valid_wire_renderer(renderer: &Value) -> bool {
    exact_keys(
        renderer,
        &["renderer_instance_id", "execution_epoch", "rig_version"],
    ) && renderer["renderer_instance_id"]
        .as_str()
        .is_some_and(|id| valid_identifier(id, 96, true))
        && safe_counter(&renderer["execution_epoch"]).is_some_and(|n| n > 0)
        && renderer["rig_version"] == "wave_stay_v1"
}

pub(crate) fn supported_local_wave(local: &Value) -> bool {
    exact_keys(
        local,
        &[
            "identity",
            "renderer_instance_id",
            "execution_epoch",
            "rig_version",
        ],
    ) && MotionIdentity::parse(&local["identity"]).is_some()
        && local["renderer_instance_id"]
            .as_str()
            .is_some_and(|id| valid_identifier(id, 96, true))
        && safe_counter(&local["execution_epoch"]).is_some()
        && local["rig_version"] == "xiaoyu_wave_v1"
}

/// Explicit proposal-only mapping. The mounted Xiao Yu descriptor is sampled *before*
/// registration. The wire mount ID is fresh for each local instance/epoch (including resume).
#[derive(Clone, Debug)]
pub struct WaveRegistration {
    local: Value,
    wire_id: String,
    predecessor: Option<Value>,
}

impl WaveRegistration {
    pub fn capture(
        local: &Value,
        wire_id: &str,
        current_wire_predecessor: Option<&Value>,
    ) -> Option<Self> {
        if !supported_local_wave(local)
            || !valid_identifier(wire_id, 96, true)
            || current_wire_predecessor.is_some_and(|prior| {
                !valid_wire_renderer(prior) || prior["renderer_instance_id"] == wire_id
            })
        {
            return None;
        }
        Some(Self {
            local: local.clone(),
            wire_id: wire_id.to_owned(),
            predecessor: current_wire_predecessor.cloned(),
        })
    }
    pub fn request(&self) -> MotionPost {
        let mut body = json!({"contract_version":C1_VERSION,"expected_identity":self.local["identity"],
            "renderer_instance_id":self.wire_id,"rig":wave_rig_declaration()});
        if let Some(prior) = &self.predecessor {
            body["replaces_renderer"] = prior.clone();
        }
        MotionPost {
            path: REGISTER_PATH,
            body,
        }
    }
    pub(crate) fn against_world(&self, local: &Value, world: &Value) -> Option<Self> {
        let state = &world["virtual"];
        if local != &self.local
            || world["identity"] != local["identity"]
            || !matches!(state["mount_state"].as_str(), Some("active" | "retired"))
        {
            return None;
        }
        Self::capture(local, &self.wire_id, Some(&state["renderer_binding"]))
    }
    pub fn accept(&self, current_local: &Value, reply: &Value) -> Option<RendererBinding> {
        let wire = &reply["renderer"];
        (current_local == &self.local
            && reply["contract_version"] == C1_VERSION
            && reply["identity"] == self.local["identity"]
            && reply["rig"] == wave_rig_declaration()
            && reply["replay"].is_boolean()
            && valid_wire_renderer(wire)
            && wire["renderer_instance_id"] == self.wire_id)
            .then(|| RendererBinding {
                wire: wire.clone(),
                local: self.local.clone(),
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RendererBinding {
    wire: Value,
    local: Value,
}

impl RendererBinding {
    pub(crate) fn belongs_to(&self, identity: &MotionIdentity) -> bool {
        self.local["identity"] == identity.value()
    }
    pub fn retire_mount(&self, reason: MotionCancelReason, request_id: &str) -> Option<MotionPost> {
        if !reason.retires_mount() || !valid_identifier(request_id, 96, true) {
            return None;
        }
        Some(MotionPost {
            path: EXECUTION_CANCEL_PATH,
            body: json!({"contract_version":C1_VERSION,"expected_identity":self.local["identity"],
            "renderer":self.wire,"request_id":request_id,"reason":reason.wire()}),
        })
    }
    pub fn value(&self) -> Value {
        self.wire.clone()
    }
    /// Local tuple for the same confirmed registration; never substitute the wire epoch.
    pub(crate) fn local_value(&self) -> Value {
        self.local.clone()
    }
    /// Pass this to the existing RobotCompanion motion_command prop at the explicit click.
    pub fn request_command(&self, intent_id: u64) -> Option<Value> {
        (1..=MAX_SAFE_INTEGER)
            .contains(&intent_id)
            .then(|| json!({"kind":"request","intent_id":intent_id,"binding":self.local}))
    }
    /// B supplies the only request ID for a C1 click. Compare its original intent and mount.
    pub fn confirmed_request<'a>(
        &self,
        intent_id: u64,
        event: &'a Value,
    ) -> Option<(&'a str, f64)> {
        if !(1..=MAX_SAFE_INTEGER).contains(&intent_id)
            || event["kind"] != "request"
            || safe_counter(&event["intent_id"]) != Some(intent_id)
            || event["binding"] != self.local
        {
            return None;
        }
        let id = event["request_id"].as_str()?;
        let at = event["captured_at_ms"].as_f64()?;
        (valid_identifier(id, 96, true) && (0.0..=MAX_SAFE_INTEGER as f64).contains(&at))
            .then_some((id, at))
    }
    /// Construct a low-frequency observation from B's actual getMotionSnapshot(). Never
    /// manufacture a root pose when the mounted character, feedback, or frame is unavailable.
    pub fn observation(&self, snapshot: &Value, seq: u64) -> Option<MotionPost> {
        if !(1..=MAX_SAFE_INTEGER).contains(&seq)
            || snapshot["mount"] != self.local
            || snapshot["binding"] != self.local
            || snapshot.get("unavailable_reason")? != &Value::Null
        {
            return None;
        }
        let root = &snapshot["rig"]["root"];
        let (x, y, z, yaw) = (
            root["x"].as_f64()?,
            root["y"].as_f64()?,
            root["z"].as_f64()?,
            root["yaw_deg"].as_f64()?,
        );
        if !(-1.25..=1.25).contains(&x)
            || y != 0.0
            || !(-0.25..=1.5).contains(&z)
            || !yaw.is_finite()
        {
            return None;
        }
        let mut yaw = yaw % 360.0;
        if yaw > 180.0 {
            yaw -= 360.0;
        } else if yaw < -180.0 {
            yaw += 360.0;
        }
        Some(MotionPost {
            path: OBSERVE_PATH,
            body: json!({"contract_version":C1_VERSION,"expected_identity":self.local["identity"],
            "renderer":self.wire,"observation_seq":seq,"position":[x,y,z],"yaw_deg":yaw}),
        })
    }
}

impl MotionTicket {
    fn matches_core_binding(&self, identity: &Value, renderer: &Value) -> bool {
        self.protocol == MotionProtocol::ProposalV1
            && *identity == self.scope.identity.value()
            && self
                .scope
                .renderer
                .as_ref()
                .is_some_and(|binding| &binding.wire == renderer)
    }
    fn matches_core_record(&self, record: &Value) -> bool {
        record["contract_version"] == C1_VERSION
            && record["request_id"] == self.request_id
            && record["virtual_only"] == true
            && record["actuator_execution"] == false
            && self.matches_core_binding(&record["identity"], &record["renderer"])
    }
    fn envelope(&self) -> Option<Value> {
        if self.protocol != MotionProtocol::ProposalV1 {
            return None;
        }
        let binding = self.scope.renderer.as_ref()?;
        Some(
            json!({"contract_version":C1_VERSION,"expected_identity":self.scope.identity.value(),"renderer":binding.value(),"request_id":self.request_id}),
        )
    }
    pub fn plan_request(&self, instruction: &str) -> Option<MotionPost> {
        let instruction = instruction.trim();
        if !(1..=300).contains(&instruction.chars().count()) {
            return None;
        }
        let mut body = match self.protocol {
            MotionProtocol::LegacyPlanOnly => json!({"request_id":self.request_id}),
            MotionProtocol::ProposalV1 => self.envelope()?,
        };
        body["learner_id"] = json!(self.scope.identity.learner_id);
        body["instruction"] = json!(instruction);
        body["allow_remote_fallback"] = json!(false);
        Some(MotionPost {
            path: PLAN_PATH,
            body,
        })
    }
    pub fn claim_request(&self) -> Option<MotionPost> {
        Some(MotionPost {
            path: CLAIM_PATH,
            body: self.envelope()?,
        })
    }
    pub fn status_request(&self) -> Option<MotionPost> {
        Some(MotionPost {
            path: EXECUTION_STATUS_PATH,
            body: self.envelope()?,
        })
    }
}

pub(crate) fn accepts_plan(ticket: &MotionTicket, reply: &Value) -> bool {
    let execution = &reply["execution"];
    reply["request_id"] == ticket.request_id
        && reply["plan"]["plan_id"] == ticket.request_id
        && reply["plan"]["protocol_version"].as_u64() == Some(1)
        && reply["identity"] == ticket.scope.identity.value()
        && execution["status"] == "planned_only"
        && execution["executed"] == false
        && execution["virtual_only"] == true
        && execution["actuator_execution"] == false
        && execution["requires_renderer_binding"] == true
}

pub(crate) fn candidate_remaining(ticket: &MotionTicket, reply: &Value) -> Option<u64> {
    let record = &reply["execution"];
    let remaining = safe_counter(&record["candidate_remaining_ms"])?;
    (ticket.matches_core_record(record)
        && reply["request_id"] == ticket.request_id
        && reply["identity"] == record["identity"]
        && record["status"] == "candidate_ready"
        && record["executed"] == false
        && eligible_wave(&ticket.request_id, &reply["plan"])
        && (1..=10_000).contains(&remaining))
    .then_some(remaining)
}

impl MotionCancelReason {
    pub fn retires_mount(self) -> bool {
        matches!(
            self,
            Self::Hidden
                | Self::Unmounted
                | Self::ReducedMotion
                | Self::ContextLost
                | Self::CharacterChanged
        )
    }
    pub fn wire(self) -> &'static str {
        match self {
            Self::ExplicitCancel => "explicit_cancel",
            Self::Preempted => "preempted",
            Self::Hidden => "hidden",
            Self::Unmounted => "unmounted",
            Self::ReducedMotion => "reduced_motion",
            Self::ContextLost => "context_lost",
            Self::CharacterChanged => "character_changed",
            Self::StartPoseUnreachable => "start_pose_unreachable",
            Self::LeaseExpired => "lease_expired",
        }
    }
}
impl MotionCancellation {
    /// Only use proposal routes when this ticket was issued on a confirmed C1 integration.
    pub fn requests(&self) -> Vec<MotionPost> {
        let mut requests = Vec::new();
        if self.was_planning && self.ticket.protocol == MotionProtocol::LegacyPlanOnly {
            requests.push(MotionPost {
                path: PLAN_CANCEL_PATH,
                body: json!({"request_id":self.ticket.request_id}),
            });
        }
        if let Some(mut body) = self.ticket.envelope() {
            body["reason"] = json!(self.reason.wire());
            requests.push(MotionPost {
                path: EXECUTION_CANCEL_PATH,
                body,
            });
        }
        requests
    }
    pub fn confirmed(&self, reply: &Value) -> bool {
        if self.ticket.protocol == MotionProtocol::LegacyPlanOnly {
            return self.planning_cancel_confirmed(reply);
        }
        self.ticket.matches_core_record(reply)
            && reply["reason"] == self.reason.wire()
            && reply["renderer_retired"] == self.reason.retires_mount()
            && reply["planning_cancelled"].is_boolean()
            && match reply["status"].as_str() {
                Some("retired") => reply["executed"] == false && self.execution_id.is_none(),
                Some("revoked_unconfirmed") => {
                    reply["source"] == "server_revocation"
                        && reply["execution_id"].as_str().is_some_and(|id| {
                            valid_identifier(id, 96, true)
                                && self
                                    .execution_id
                                    .as_deref()
                                    .is_none_or(|expected| expected == id)
                        })
                }
                _ => false,
            }
    }
    /// A legacy `cancelled: false` is an unknown outcome, not a stopped renderer.
    pub fn planning_cancel_confirmed(&self, reply: &Value) -> bool {
        self.ticket.protocol == MotionProtocol::LegacyPlanOnly
            && reply["request_id"] == self.ticket.request_id
            && reply["cancelled"] == true
    }
}

/// An authoritative status response with no confirmed renderer terminal outcome.
#[derive(Clone, Debug)]
pub struct CoreMotionEnd {
    pub(crate) ticket: MotionTicket,
    pub(crate) execution_id: Option<String>,
    pub(crate) phase: MotionPhase,
}
impl CoreMotionEnd {
    pub fn from_reply(ticket: &MotionTicket, reply: &Value) -> Option<Self> {
        if !ticket.matches_core_record(reply) {
            return None;
        }
        let (phase, execution_id) = match (reply["status"].as_str()?, reply["source"].as_str()) {
            ("expired_unconfirmed", Some("server_lease_expiry")) => (
                MotionPhase::ExpiredUnconfirmed,
                Some(reply["execution_id"].as_str()?),
            ),
            ("revoked_unconfirmed", Some("server_revocation")) => (
                MotionPhase::RevokedUnconfirmed,
                Some(reply["execution_id"].as_str()?),
            ),
            ("retired", None) if reply["executed"] == false && reply["execution_id"].is_null() => {
                let reason = reply["reason"].as_str()?;
                let phase = match reason {
                    "planning_expired" | "candidate_expired" | "lease_expired" => {
                        MotionPhase::ExpiredUnconfirmed
                    }
                    "planning_failed" | "plan_rejected" => MotionPhase::Unconfirmed,
                    "planning_cancelled"
                    | "world_changed"
                    | "renderer_replaced"
                    | "preference_changed"
                    | "host_invalidated"
                    | "preempted"
                    | "hidden"
                    | "unmounted"
                    | "reduced_motion"
                    | "character_changed"
                    | "context_lost"
                    | "start_pose_unreachable"
                    | "explicit_cancel"
                    | "new_input"
                    | "session_changed"
                    | "profile_changed"
                    | "identity_changed"
                    | "shutdown" => MotionPhase::RevokedUnconfirmed,
                    _ => return None,
                };
                (phase, None)
            }
            _ => return None,
        };
        if execution_id.is_some_and(|id| !valid_identifier(id, 96, true)) {
            return None;
        }
        Some(Self {
            ticket: ticket.clone(),
            execution_id: execution_id.map(str::to_owned),
            phase,
        })
    }
}

#[derive(Clone, Debug)]
pub struct MotionGrant {
    ticket: MotionTicket,
    execution_id: String,
    plan: Value,
    remaining_lease_ms: u64,
}
impl MotionGrant {
    pub fn from_reply(ticket: &MotionTicket, reply: &Value) -> Option<Self> {
        let execution_id = reply["execution_id"].as_str()?;
        let remaining_lease_ms = safe_counter(&reply["lease_remaining_ms"])?;
        if !ticket.matches_core_record(reply)
            || reply["status"] != "authorized"
            || reply["source"] != "server_authorization"
            || reply["receipt_seq"].as_u64() != Some(0)
            || reply.get("last_receipt")? != &Value::Null
            || reply["action"] != "wave"
            || reply["duration_ms"].as_u64() != Some(1200)
            || !reply["replay"].is_boolean()
            || !eligible_wave(&ticket.request_id, &reply["plan"])
            || !valid_identifier(execution_id, 96, true)
            || !(1..=EXECUTION_LEASE_MS).contains(&remaining_lease_ms)
        {
            return None;
        }
        Some(Self {
            ticket: ticket.clone(),
            execution_id: execution_id.to_owned(),
            plan: reply["plan"].clone(),
            remaining_lease_ms,
        })
    }
    pub fn ticket(&self) -> &MotionTicket {
        &self.ticket
    }
    pub fn execution_id(&self) -> &str {
        &self.execution_id
    }
    pub fn remaining_lease_ms(&self) -> u64 {
        self.remaining_lease_ms
    }
    /// Only a successful registration pairs these two different mount/epoch namespaces.
    /// The B command carries the original local descriptor; all HTTP calls retain Core's.
    pub(crate) fn bridge_value(&self, local: &Value, deadline_ms: u64) -> Option<Value> {
        let renderer = self.ticket.scope.renderer.as_ref()?;
        if deadline_ms > MAX_SAFE_INTEGER || local != &renderer.local {
            return None;
        }
        let mut grant = local.clone();
        let fields = json!({"bridge_version":"b_renderer_v1","status":"authorized",
            "request_id":self.ticket.request_id,"execution_id":self.execution_id,"deadline_ms":deadline_ms,
            "source":"explicit_user","plan":self.plan});
        grant.as_object_mut()?.extend(fields.as_object()?.clone());
        Some(grant)
    }
    /// Translate a real, validated B component event. Keep root-pose observations and
    /// renderer lifecycle reports independent. An unknown local reason cannot become a receipt.
    fn local_report<'a>(&self, event: &'a Value) -> Option<(u64, &'a str, Option<&'a str>)> {
        let binding = self.ticket.scope.renderer.as_ref()?;
        let report = &event["receipt"];
        if event["kind"] != "receipt"
            || !exact_keys(
                report,
                &[
                    "bridge_version",
                    "source",
                    "identity",
                    "renderer_instance_id",
                    "execution_epoch",
                    "rig_version",
                    "request_id",
                    "execution_id",
                    "receipt_seq",
                    "status",
                    "reason",
                    "elapsed_ms",
                ],
            )
            || report["bridge_version"] != "b_renderer_v1"
            || report["source"] != "browser_renderer"
            || report["request_id"] != self.ticket.request_id
            || report["execution_id"] != self.execution_id
            || [
                "identity",
                "renderer_instance_id",
                "execution_epoch",
                "rig_version",
            ]
            .iter()
            .any(|key| report[*key] != binding.local[*key])
        {
            return None;
        }
        let seq = safe_counter(&report["receipt_seq"])?;
        let elapsed = report["elapsed_ms"].as_f64()?;
        if !(0.0..=1200.0).contains(&elapsed) {
            return None;
        }
        let status = report["status"].as_str()?;
        let reason = match (status, seq) {
            ("started", 1) if elapsed > 0.0 && report["reason"].is_null() => None,
            ("completed", 2) if elapsed == 1200.0 && report["reason"].is_null() => None,
            ("interrupted", 1 | 2) => Some(report["reason"].as_str()?),
            _ => return None,
        };
        Some((seq, status, reason))
    }
    pub(crate) fn local_timing_interruption(&self, event: &Value) -> Option<u64> {
        let (seq, status, reason) = self.local_report(event)?;
        (status == "interrupted"
            && matches!(
                reason,
                Some("frame_gap" | "clock_regression" | "invalid_clock")
            ))
        .then_some(seq)
    }
    pub fn receipt_request(&self, event: &Value) -> Option<MotionPost> {
        let binding = self.ticket.scope.renderer.as_ref()?;
        let (seq, status, local_reason) = self.local_report(event)?;
        let reason = match local_reason {
            Some(raw) => Some(interruption_reason(raw)?),
            None => None,
        };
        let mut body = json!({"contract_version":C1_VERSION, "expected_identity":self.ticket.scope.identity.value(),
            "renderer":binding.wire, "execution_id":self.execution_id,"receipt_seq":seq,"status":status});
        if let Some(reason) = reason {
            body["reason"] = json!(reason);
        }
        Some(MotionPost {
            path: RECEIPT_PATH,
            body,
        })
    }
    pub(crate) fn confirmed_report(
        &self,
        sent: &MotionPost,
        reply: &Value,
    ) -> Option<(u64, MotionReport)> {
        let body = &sent.body;
        let last = &reply["last_receipt"];
        let ordinary = reply["source"] == "browser_renderer_report"
            && reply["status"] == body["status"]
            && reply["reason"] == body["reason"];
        // A status read has no replay field. A replayed receipt or that status
        // can attest an old start even after its execution authority ended.
        let historical = body["status"] == "started"
            && (reply.get("replay").is_none() || reply["replay"] == true)
            && matches!(
                (reply["status"].as_str(), reply["source"].as_str()),
                (Some("revoked_unconfirmed"), Some("server_revocation"))
                    | (Some("expired_unconfirmed"), Some("server_lease_expiry"))
            );
        if sent.path != RECEIPT_PATH
            || !self.ticket.matches_core_record(reply)
            || reply["execution_id"] != self.execution_id
            || !(ordinary || historical)
            || reply.get("replay").is_some_and(|v| !v.is_boolean())
            || reply["receipt_seq"] != body["receipt_seq"]
            || last["source"] != "browser_renderer_report"
            || last["status"] != body["status"]
            || last["reason"] != body["reason"]
            || last["receipt_seq"] != body["receipt_seq"]
        {
            return None;
        }
        self.report(body)
    }
    fn report(&self, value: &Value) -> Option<(u64, MotionReport)> {
        let binding = self.ticket.scope.renderer.as_ref()?;
        if value["contract_version"] != C1_VERSION
            || value["expected_identity"] != self.ticket.scope.identity.value()
            || value["renderer"] != binding.value()
            || value["execution_id"] != self.execution_id
        {
            return None;
        }
        let seq = safe_counter(&value["receipt_seq"]).filter(|n| *n > 0)?;
        let common = [
            "contract_version",
            "expected_identity",
            "renderer",
            "execution_id",
            "receipt_seq",
            "status",
        ];
        let report = match value["status"].as_str()? {
            "started" if exact_keys(value, &common) => MotionReport::Started,
            "completed" if exact_keys(value, &common) => MotionReport::Completed,
            "interrupted" => {
                let mut fields = common.to_vec();
                fields.push("reason");
                if !exact_keys(value, &fields)
                    || !matches!(
                        value["reason"].as_str()?,
                        "explicit_cancel"
                            | "preempted"
                            | "hidden"
                            | "unmounted"
                            | "reduced_motion"
                            | "context_lost"
                            | "character_changed"
                            | "start_pose_unreachable"
                            | "lease_expired"
                    )
                {
                    return None;
                }
                MotionReport::Interrupted
            }
            _ => return None,
        };
        Some((seq, report))
    }
}
fn interruption_reason(local: &str) -> Option<&'static str> {
    Some(match local {
        "explicit_cancel" | "stop" | "cancelled" | "preempted_stop" => "explicit_cancel",
        "preempted"
        | "voice"
        | "preempted_voice"
        | "local_greet"
        | "preempted_explicit_user"
        | "privacy"
        | "preempted_privacy"
        | "profile"
        | "preempted_profile"
        | "profile_changed"
        | "identity_changed"
        | "binding_changed" => "preempted",
        "hidden" | "offscreen" => "hidden",
        "unmounted" | "disposed" => "unmounted",
        "reduced_motion" => "reduced_motion",
        "context_lost" | "renderer_error" => "context_lost",
        "character_changed" => "character_changed",
        "start_pose_unreachable" | "rig_unavailable" | "unreachable_pose" => {
            "start_pose_unreachable"
        }
        "lease_expired" => "lease_expired",
        _ => return None,
    })
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MotionReport {
    Started,
    Completed,
    Interrupted,
}

fn eligible_wave(id: &str, plan: &Value) -> bool {
    let root = &plan["root_motion"];
    exact_keys(
        plan,
        &[
            "protocol_version",
            "plan_id",
            "duration_ms",
            "action",
            "root_motion",
            "keyframes",
        ],
    ) && plan["protocol_version"].as_u64() == Some(1)
        && plan["plan_id"] == id
        && plan["duration_ms"].as_u64() == Some(1_200)
        && plan["action"] == "wave"
        && plan["keyframes"].as_array().is_some_and(Vec::is_empty)
        && root["kind"] == "stay"
        && (exact_keys(root, &["kind"])
            || (exact_keys(root, &["kind", "target"]) && root["target"].is_null()))
}
