//! Page-level C1 transport coordination. RobotCompanion exclusively owns the local renderer.
//! Time and deadlines use floor(performance.now()) in milliseconds.
use crate::api::MotionApiError;
use crate::motion_adapter::{
    new_request_id, CoreMotionEnd, MotionGrant, MotionPost, RendererBinding, WaveRegistration,
    C1_VERSION, WORLD_PATH,
};
use crate::motion_intent::{
    MotionCancelReason, MotionCancellation, MotionIntent, MotionPhase, MotionProtocol, MotionScope,
    MotionTicket, MOTION_PLAN_TIMEOUT_MS,
};
use serde_json::{json, Value};
use std::{cell::Cell, collections::VecDeque, rc::Rc};

const CONTROL_MS: u64 = 3_000;
const RECEIPT_MS: u64 = 1_200;
const MAX_SAFE: u64 = (1 << 53) - 1;
const MAX_RETAINED_GRANTS: usize = 4;

/// The installed service advertises the frozen contract blob before the UI binds a renderer.
#[derive(Clone, Copy)]
pub struct FrozenMotionContract(());
impl FrozenMotionContract {
    pub fn advertised(value: &Value) -> Option<Self> {
        Self::verify(
            Some("1bc9998b301e8b92f8dd75f3c5e967f8395df936"),
            value["contract_revision"].as_str()?,
            value["contract_version"].as_str()?,
            value["renderer_version"].as_str()?,
            value["available"] == true,
        )
    }
    pub fn verify(
        pm_pin: Option<&str>,
        installed_sha: &str,
        wire_version: &str,
        local_version: &str,
        routes_and_assets_ready: bool,
    ) -> Option<Self> {
        let pin = pm_pin?;
        (pin.len() == 40
            && pin
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && pin != "0000000000000000000000000000000000000000"
            && pin == installed_sha
            && wire_version == C1_VERSION
            && local_version == "b_renderer_v1"
            && routes_and_assets_ready)
            .then_some(Self(()))
    }
}

#[derive(Clone, Debug)]
pub struct MotionJob(u64, Rc<Cell<bool>>, DispatchWindow);
#[derive(Clone, Copy, Debug)]
struct DispatchWindow {
    issued: u64,
    until: Option<u64>,
    visible_only: bool,
}
impl MotionJob {
    /// Consume immediately before the first actual HTTP send / DOM sample, without an
    /// intervening await. A retired job already in a Yew future is no longer admissible.
    pub fn take_dispatch(&self, now_ms: u64, visible: bool) -> bool {
        self.1.replace(false)
            && (!self.2.visible_only || visible)
            && self
                .2
                .until
                .is_none_or(|until| now_ms >= self.2.issued && now_ms < until)
    }
    pub fn take_timeout_ms(&self, now_ms: u64, visible: bool, cap_ms: u32) -> Option<u32> {
        if !self.take_dispatch(now_ms, visible) || cap_ms == 0 {
            return None;
        }
        let remaining = self
            .2
            .until
            .map_or(u64::from(cap_ms), |until| until - now_ms);
        Some(remaining.min(u64::from(cap_ms)) as u32)
    }
}
impl PartialEq for MotionJob {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 && Rc::ptr_eq(&self.1, &other.1)
    }
}
impl Eq for MotionJob {}
struct DispatchOwner(Rc<Cell<bool>>);
impl Drop for DispatchOwner {
    fn drop(&mut self) {
        self.0.set(false);
    }
}
#[derive(Debug)]
pub enum MotionEffect {
    Post {
        job: MotionJob,
        request: MotionPost,
        timeout_ms: u32,
    },
    ReadSnapshot {
        job: MotionJob,
        page_mount_id: String,
        binding: Value,
    },
}
struct Timed<T> {
    _dispatch: Option<DispatchOwner>,
    job: MotionJob,
    until: u64,
    value: T,
}
enum Primary {
    ReadPredecessor {
        capture: WaveRegistration,
        started_at: u64,
    },
    Register {
        capture: WaveRegistration,
        retry: bool,
    },
    Plan(MotionTicket),
    Snapshot(MotionTicket),
    Observe {
        ticket: MotionTicket,
        post: MotionPost,
        sampled_at: u64,
    },
    Claim(MotionTicket),
    Status(MotionTicket),
}
struct Click {
    until: u64,
    owner: MotionScope,
    intent_id: u64,
    instruction: String,
    at: u64,
}
struct GrantRecord {
    grant: MotionGrant,
    deadline: u64,
    last_seq: u64,
    terminal_seen: bool,
}
struct Report {
    grant: MotionGrant,
    post: MotionPost,
    attempt: u8,
}
struct HeldCancel {
    cancellation: MotionCancellation,
    due: u64,
}

pub struct MotionSession {
    enabled: bool,
    make_id: fn() -> Option<String>,
    owner: Option<MotionScope>,
    local: Option<Value>,
    predecessor: Option<Value>,
    binding: Option<RendererBinding>,
    registered_at: Option<u64>,
    latest_world_poll: Option<u64>,
    explicit_registration: bool,
    command: Option<Value>,
    next_id: u64,
    click: Option<Click>,
    click_feedback: Option<MotionPhase>,
    intent: MotionIntent,
    primary: Option<Timed<Primary>>,
    observation_seq: u64,
    status_at: Option<u64>,
    grants: Vec<GrantRecord>,
    reports: VecDeque<Report>,
    uploading: Option<Timed<()>>,
    held: Option<HeldCancel>,
    cancellation: Option<Timed<MotionCancellation>>,
    effects: Vec<MotionEffect>,
}
impl Default for MotionSession {
    fn default() -> Self {
        Self::new(None)
    }
}
impl MotionSession {
    pub fn new(contract: Option<FrozenMotionContract>) -> Self {
        Self {
            enabled: contract.is_some(),
            make_id: new_request_id,
            owner: None,
            local: None,
            predecessor: None,
            binding: None,
            registered_at: None,
            latest_world_poll: None,
            explicit_registration: false,
            command: None,
            next_id: 0,
            click: None,
            click_feedback: None,
            intent: MotionIntent::default(),
            primary: None,
            observation_seq: 0,
            status_at: None,
            grants: Vec::new(),
            reports: VecDeque::new(),
            uploading: None,
            held: None,
            cancellation: None,
            effects: Vec::new(),
        }
    }
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    pub fn motion_identity(&self) -> Option<Value> {
        self.owner.as_ref().map(|owner| owner.identity.value())
    }
    pub fn motion_command(&self) -> Option<Value> {
        self.command.clone()
    }
    pub fn phase(&self) -> MotionPhase {
        if self.click.is_some() {
            MotionPhase::Planning
        } else {
            self.click_feedback.unwrap_or(self.intent.phase())
        }
    }
    /// Stable product projection. A claim, a locally rendered terminal, and a
    /// Core-confirmed terminal remain separate facts. No status read initiates motion.
    pub fn state(&self) -> Value {
        let phase = self.phase();
        let lifecycle = if !self.enabled || self.owner.is_none() {
            "retired"
        } else if matches!(
            self.primary.as_ref().map(|p| &p.value),
            Some(Primary::Register { .. } | Primary::ReadPredecessor { .. })
        ) {
            "registering"
        } else {
            match phase {
                MotionPhase::Idle if self.binding.is_none() => "registering",
                MotionPhase::Idle => "ready",
                MotionPhase::Planning | MotionPhase::PlannedOnly | MotionPhase::Claiming => {
                    "planning"
                }
                MotionPhase::Authorized => "claimed",
                MotionPhase::Started => "executing",
                _ => "terminal",
            }
        };
        let outcome = match phase {
            MotionPhase::Completed => Some("completed"),
            MotionPhase::Interrupted => Some("interrupted"),
            MotionPhase::Unconfirmed
            | MotionPhase::RevokedUnconfirmed
            | MotionPhase::ExpiredUnconfirmed
            | MotionPhase::Cancelling => Some("unknown"),
            _ => None,
        };
        json!({"version":"b_product_motion_state_v1", "contract_version":C1_VERSION,
            "phase":lifecycle, "detail":phase.id(), "outcome":outcome,
            "can_start":self.can_start(), "registered":self.binding.is_some(),
            "binding":self.local, "request_id":if self.click.is_some() { None } else { self.intent.ticket().map(|t| &t.request_id) },
            "pending_receipts":self.reports.len()})
    }
    pub fn busy(&self) -> bool {
        self.click.is_some() || self.intent.busy()
    }
    pub fn can_start(&self) -> bool {
        self.enabled
            && self.local.is_some()
            && self.click.is_none()
            && !self.intent.busy()
            && self.held.is_none()
            && self.primary.is_none()
            && self.grants.len() < MAX_RETAINED_GRANTS
    }
    pub fn take_effects(&mut self) -> Vec<MotionEffect> {
        let mut effects = std::mem::take(&mut self.effects);
        effects.retain(|effect| {
            let job = match effect {
                MotionEffect::Post { request, .. }
                    if request.path == "/api/companion/motion/execution/cancel" =>
                {
                    return true
                }
                MotionEffect::Post { job, .. } | MotionEffect::ReadSnapshot { job, .. } => job,
            };
            self.primary.as_ref().is_some_and(|p| &p.job == job)
                || self.uploading.as_ref().is_some_and(|p| &p.job == job)
        });
        effects
    }
    /// The host may use a one-shot timer or its existing low-frequency page scheduler.
    pub fn next_deadline(&self) -> Option<u64> {
        [
            self.click.as_ref().map(|c| c.until),
            self.intent.deadline(),
            self.primary.as_ref().map(|j| j.until),
            self.uploading.as_ref().map(|j| j.until),
            self.status_at,
            self.held.as_ref().map(|c| c.due),
            self.cancellation.as_ref().map(|j| j.until),
            self.grants.iter().map(|g| g.deadline).min(),
        ]
        .into_iter()
        .flatten()
        .min()
    }
    fn serial(&mut self) -> u64 {
        self.next_id = self
            .next_id
            .checked_add(1)
            .expect("motion job counter exhausted");
        self.next_id
    }
    fn new_job(&mut self, issued: u64, until: Option<u64>, visible_only: bool) -> MotionJob {
        MotionJob(
            self.serial(),
            Rc::new(Cell::new(true)),
            DispatchWindow {
                issued,
                until,
                visible_only,
            },
        )
    }
    fn post(
        &mut self,
        value: MotionPost,
        timeout: u64,
        now: u64,
        until: Option<u64>,
        visible_only: bool,
    ) -> MotionJob {
        let job = self.new_job(now, until, visible_only);
        self.effects.push(MotionEffect::Post {
            job: job.clone(),
            request: value,
            timeout_ms: timeout as u32,
        });
        job
    }
    fn start_primary(&mut self, op: Primary, request: MotionPost, now: u64, timeout: u64) {
        let nominal = now.saturating_add(timeout);
        let until = if matches!(
            &op,
            Primary::Register { .. } | Primary::ReadPredecessor { .. }
        ) {
            nominal
        } else {
            self.intent
                .deadline()
                .map_or(nominal, |lease| lease.min(nominal))
        };
        let job = self.post(request, until.saturating_sub(now), now, Some(until), true);
        self.primary = Some(Timed {
            _dispatch: Some(DispatchOwner(job.1.clone())),
            job,
            until,
            value: op,
        });
    }
    fn same_page(&self, owner: &MotionScope) -> bool {
        self.owner.as_ref().is_some_and(|current| {
            current.identity == owner.identity
                && current.activity_id == owner.activity_id
                && current.activity_kind == owner.activity_kind
                && current.mount_id == owner.mount_id
        })
    }
    /// Pass only a live/visible page. The predecessor is the actual current wire binding
    /// from A's world projection. A new scope includes an independent page mount ID.
    pub fn set_context(
        &mut self,
        mut owner: Option<MotionScope>,
        predecessor: Option<&Value>,
        now: u64,
    ) {
        if !self.enabled {
            return;
        }
        if let Some(scope) = owner.as_mut() {
            scope.renderer = None;
        }
        if self.owner == owner {
            return;
        }
        // A recent registration ACK precedes the next periodic state poll. Carry
        // that exact wire predecessor across navigation within the same identity.
        let same_identity = self
            .owner
            .as_ref()
            .zip(owner.as_ref())
            .is_some_and(|(old, new)| old.identity == new.identity);
        let predecessor = if same_identity {
            self.predecessor.take().or_else(|| predecessor.cloned())
        } else {
            predecessor.cloned()
        };
        if self.owner.is_some() {
            self.stop_owned(MotionCancelReason::Unmounted, now, false);
        }
        self.command = None;
        self.click_feedback = None;
        self.registered_at = None;
        self.latest_world_poll = None;
        // A page that already knows about another wire mount waits for the
        // user's click. Rendering or navigating alone cannot displace it.
        self.explicit_registration = predecessor.is_some();
        self.owner = owner;
        self.local = None;
        self.binding = None;
        self.primary = None;
        self.predecessor = predecessor;
        self.observation_seq = 0;
        self.intent = MotionIntent::default();
    }
    /// Only a state GET that started after register was acknowledged can retire that
    /// binding. Supply the full companion.world from an accepted, ordered state result.
    pub fn observe_world(&mut self, world: &Value, poll_started_at_ms: u64, now: u64) {
        if !self.enabled
            || poll_started_at_ms > now
            || self
                .latest_world_poll
                .is_some_and(|old| poll_started_at_ms <= old)
            || self
                .owner
                .as_ref()
                .is_none_or(|o| world["identity"] != o.identity.value())
        {
            return;
        }
        let virtual_state = &world["virtual"];
        let Some(wire) = virtual_state
            .get("renderer_binding")
            .filter(|v| crate::motion_adapter::valid_wire_renderer(v))
        else {
            return;
        };
        let Some(state @ ("active" | "retired")) = virtual_state["mount_state"].as_str() else {
            return;
        };
        if self
            .registered_at
            .is_some_and(|at| poll_started_at_ms <= at)
        {
            return;
        }
        self.latest_world_poll = Some(poll_started_at_ms);
        self.predecessor = Some(wire.clone());
        let Some(binding) = self.binding.as_ref() else {
            return;
        };
        if wire != &binding.value() || state == "retired" {
            // A already revoked this registration. Retire its pending first-dispatch token
            // and stop B immediately. A fresh B descriptor is stored until a user asks again.
            if let Some(c) = self.intent.cancel(MotionCancelReason::Preempted) {
                self.intent.cancelled(&c, true);
            }
            self.primary = None;
            self.click = None;
            self.click_feedback = None;
            self.status_at = None;
            self.binding = None;
            self.local = None;
            self.registered_at = None;
            self.explicit_registration = true;
            self.command = Some(json!({"kind":"invalidate","reason":"profile_changed"}));
        } else if let Some(ticket) = self.intent.ticket().cloned() {
            if let Some(end) = CoreMotionEnd::from_reply(&ticket, &virtual_state["active_plan"]) {
                if self.intent.core_ended(&end) {
                    self.primary = None;
                    self.status_at = None;
                    self.command = Some(json!({"kind":"cancel","request_id":ticket.request_id}));
                }
            }
        }
    }
    fn register(&mut self, local: Value, now: u64) {
        if self
            .owner
            .as_ref()
            .is_none_or(|o| o.identity.value() != local["identity"])
        {
            return;
        }
        let Some(id) = (self.make_id)() else {
            return;
        };
        let Some(capture) = WaveRegistration::capture(&local, &id, self.predecessor.as_ref())
        else {
            return;
        };
        self.local = Some(local);
        let request = capture.request();
        self.start_primary(
            Primary::Register {
                capture,
                retry: true,
            },
            request,
            now,
            CONTROL_MS,
        );
    }
    /// Only call this from the explicit user gesture. B creates the sole motion request ID.
    pub fn start(&mut self, instruction: &str, now: u64) -> bool {
        self.tick(now);
        let instruction = instruction.trim();
        if !self.can_start()
            || !(1..=300).contains(&instruction.chars().count())
            || now > MAX_SAFE
            || self.next_id >= MAX_SAFE
        {
            return false;
        }
        let Some(owner) = self.owner.clone() else {
            return false;
        };
        let intent_id = self.serial();
        let registration_needed = self.binding.is_none();
        if registration_needed {
            let Some(local) = self.local.clone() else {
                return false;
            };
            self.explicit_registration = false;
            self.register(local, now);
            if self.primary.is_none() {
                return false;
            }
            self.command = None;
        } else {
            self.command = self
                .binding
                .as_ref()
                .and_then(|b| b.request_command(intent_id));
            if self.command.is_none() {
                return false;
            }
        }
        self.click = Some(Click {
            until: now.saturating_add(if registration_needed {
                3 * CONTROL_MS
            } else {
                CONTROL_MS
            }),
            owner,
            intent_id,
            instruction: instruction.to_owned(),
            at: now,
        });
        self.click_feedback = None;
        true
    }
    /// B's binding:null event has no mount key. Sample the live custom element in the
    /// owning page before accepting it, including for reorders of two valid descriptors.
    /// None means unreadable. Some(Null) means a confirmed absent or unavailable element.
    pub fn binding_event(
        &mut self,
        owner: &MotionScope,
        event: &Value,
        live: Option<&Value>,
        now: u64,
    ) {
        if !self.enabled || !self.same_page(owner) || event["kind"] != "binding" {
            return;
        }
        self.tick(now);
        let Some(actual) = live else {
            return;
        };
        let Some(reported) = event.get("binding") else {
            return;
        };
        if reported.is_null() {
            if !actual.is_null() && !actual.get("identity").is_some_and(Value::is_null) {
                return;
            }
        } else if actual != reported {
            return;
        }
        let descriptor = reported;
        if self.local.as_ref() == Some(descriptor) {
            return;
        }
        if !descriptor.is_null() && descriptor["identity"] != owner.identity.value() {
            return;
        }
        if self.local.is_some() {
            self.stop_owned(MotionCancelReason::Unmounted, now, false);
            self.command = None;
            self.binding = None;
            self.local = None;
            self.primary = None;
        }
        if !descriptor.is_null() {
            if self.explicit_registration {
                if crate::motion_adapter::supported_local_wave(descriptor) {
                    self.local = Some(descriptor.clone());
                }
            } else {
                self.register(descriptor.clone(), now);
            }
        }
    }
    /// Capture the original page in the Yew callback. Teardown receipts may still reach their
    /// own saved grant, but previous pages cannot clear the current binding or start a request.
    pub fn bridge_event(&mut self, owner: &MotionScope, event: &Value, now: u64) {
        if !self.enabled {
            return;
        }
        self.tick(now);
        if event["kind"] == "receipt" {
            self.queue_report(owner, event, now);
            return;
        }
        if !self.same_page(owner) {
            return;
        }
        match event["kind"].as_str() {
            Some("request") => self.on_request(event, now),
            Some("cancel") => {
                let Some(ticket) = self.intent.ticket().cloned() else {
                    return;
                };
                if event["request_id"] != ticket.request_id
                    || self.local.as_ref() != event.get("binding")
                {
                    return;
                }
                let reason = match event["reason"].as_str() {
                    Some("hidden" | "offscreen") => MotionCancelReason::Hidden,
                    Some("unmounted" | "disposed") => MotionCancelReason::Unmounted,
                    Some("character_changed") => MotionCancelReason::CharacterChanged,
                    Some("reduced_motion") => MotionCancelReason::ReducedMotion,
                    Some("context_lost" | "renderer_error") => MotionCancelReason::ContextLost,
                    Some("start_pose_unreachable" | "unreachable_pose" | "rig_unavailable") => {
                        MotionCancelReason::StartPoseUnreachable
                    }
                    Some("request_timeout" | "lease_expired" | "lease_too_short") => {
                        MotionCancelReason::LeaseExpired
                    }
                    Some("explicit_cancel" | "stop") => MotionCancelReason::ExplicitCancel,
                    _ => MotionCancelReason::Preempted,
                };
                if let Some(c) = self.intent.cancel(reason) {
                    self.retire(c, now, false);
                }
            }
            Some("rejected") => {
                // B may reject an obsolete command with a null request ID. It conveys no
                // ownership: the bounded click timer will release the matching pending edge.
                if let Some(ticket) = self.intent.ticket().cloned() {
                    if event["request_id"] == ticket.request_id && self.intent.busy() {
                        self.fail(&ticket, now);
                    }
                }
            }
            _ => {}
        }
    }
    fn on_request(&mut self, event: &Value, now: u64) {
        let (Some(click), Some(binding)) = (&self.click, &self.binding) else {
            return;
        };
        let Some((id, at)) = binding.confirmed_request(click.intent_id, event) else {
            return;
        };
        let at = at as u64;
        if !self.same_page(&click.owner) || at < click.at || at > now {
            return;
        }
        let click = self.click.take().expect("validated click");
        self.click_feedback = None;
        let mut scope = click.owner;
        scope.renderer = Some(binding.clone());
        let Some(ticket) =
            self.intent
                .begin(scope, MotionProtocol::ProposalV1, id.into(), click.at)
        else {
            return;
        };
        let Some(post) = ticket.plan_request(&click.instruction) else {
            self.fail(&ticket, now);
            return;
        };
        let timeout =
            u64::from(MOTION_PLAN_TIMEOUT_MS).saturating_sub(now.saturating_sub(click.at));
        self.start_primary(Primary::Plan(ticket), post, now, timeout);
    }
    pub fn stop(&mut self, reason: MotionCancelReason, now: u64) {
        self.stop_owned(reason, now, true);
    }
    fn stop_owned(&mut self, reason: MotionCancelReason, now: u64, notify_bridge: bool) {
        if !self.enabled {
            return;
        }
        self.status_at = None;
        let pending_click = self.click.take().is_some();
        let registering = self.primary.as_ref().is_some_and(|p| {
            matches!(
                &p.value,
                Primary::Register { .. } | Primary::ReadPredecessor { .. }
            )
        });
        if registering {
            self.primary = None;
        }
        if let Some(c) = self.intent.cancel(reason) {
            self.retire(c, now, notify_bridge);
        } else {
            if pending_click || registering {
                if pending_click {
                    self.click_feedback = Some(MotionPhase::Unconfirmed);
                }
                if notify_bridge {
                    self.command = Some(json!({"kind":"invalidate","reason":"stop"}));
                }
                if !reason.retires_mount() {
                    // Without B's returned request ID the only safe local stop is to retire
                    // the binding. A later click needs the replacement registration.
                    self.local = None;
                    self.binding = None;
                    self.observation_seq = 0;
                }
            }
            let already_retiring = self.held.as_ref().is_some_and(|c| {
                c.cancellation.ticket.scope.renderer.as_ref() == self.binding.as_ref()
            }) || self.cancellation.as_ref().is_some_and(|c| {
                c.value.reason.retires_mount()
                    && c.value.ticket.scope.renderer.as_ref() == self.binding.as_ref()
            });
            if reason.retires_mount() && !already_retiring {
                if let (Some(binding), Some(id)) = (&self.binding, (self.make_id)()) {
                    if let Some(post) = binding.retire_mount(reason, &id) {
                        self.post(post, CONTROL_MS, now, None, false);
                    }
                }
            }
        }
        if reason.retires_mount() {
            if notify_bridge {
                self.command = Some(json!({"kind":"invalidate","reason":"profile_changed"}));
            }
            self.local = None;
            self.binding = None;
            self.primary = None;
            self.observation_seq = 0;
        }
    }
    fn fail(&mut self, ticket: &MotionTicket, now: u64) {
        if let Some(c) = self.intent.failed(ticket, MotionCancelReason::Preempted) {
            self.retire(c, now, true);
        }
    }
    fn retire(&mut self, c: MotionCancellation, now: u64, notify_bridge: bool) {
        self.primary = None;
        self.status_at = None;
        if notify_bridge {
            self.command = Some(json!({"kind":"cancel","request_id":c.ticket.request_id}));
        }
        if c.execution_id.is_some() && c.reason.retires_mount() {
            // Let a real B interruption generated by local teardown reach A before retiring
            // the whole mount. Keep the wait bounded even if the renderer never reports.
            if let Some(previous) = self.held.take() {
                self.send_cancel(previous.cancellation, now);
            }
            let observed_terminal = self
                .reports
                .iter()
                .any(|r| r.grant.ticket() == &c.ticket && r.post.body["status"] != "started");
            let wait = if observed_terminal { RECEIPT_MS } else { 180 };
            self.held = Some(HeldCancel {
                cancellation: c,
                due: now.saturating_add(wait),
            });
        } else {
            self.send_cancel(c, now);
        }
    }
    fn send_cancel(&mut self, c: MotionCancellation, now: u64) {
        if let Some(post) = c.requests().into_iter().next() {
            let job = self.post(post, CONTROL_MS, now, None, false);
            self.cancellation = Some(Timed {
                _dispatch: None,
                job,
                until: now.saturating_add(CONTROL_MS),
                value: c,
            });
        }
    }
    fn lookup_snapshot(&mut self, ticket: MotionTicket, now: u64) {
        let Some(binding) = self.local.clone() else {
            self.fail(&ticket, now);
            return;
        };
        let until = self
            .intent
            .deadline()
            .unwrap_or(u64::MAX)
            .min(now.saturating_add(CONTROL_MS));
        let job = self.new_job(now, Some(until), true);
        self.effects.push(MotionEffect::ReadSnapshot {
            job: job.clone(),
            page_mount_id: ticket.scope.mount_id.clone(),
            binding,
        });
        self.primary = Some(Timed {
            _dispatch: Some(DispatchOwner(job.1.clone())),
            job,
            until,
            value: Primary::Snapshot(ticket),
        });
    }
    pub fn snapshot_result(&mut self, job: MotionJob, snapshot: Option<&Value>, now: u64) {
        self.tick(now);
        if !self
            .primary
            .as_ref()
            .is_some_and(|p| p.job == job && matches!(p.value, Primary::Snapshot(_)))
        {
            return;
        }
        let Some(Timed {
            value: Primary::Snapshot(ticket),
            ..
        }) = self.primary.take()
        else {
            return;
        };
        self.observation_seq = self.observation_seq.saturating_add(1);
        let Some(post) =
            snapshot.and_then(|s| self.binding.as_ref()?.observation(s, self.observation_seq))
        else {
            self.fail(&ticket, now);
            return;
        };
        self.start_primary(
            Primary::Observe {
                ticket,
                post: post.clone(),
                sampled_at: now,
            },
            post,
            now,
            2_000,
        );
    }
    pub fn http_result(&mut self, job: MotionJob, reply: Result<&Value, MotionApiError>, now: u64) {
        self.tick(now);
        if self.cancellation.as_ref().is_some_and(|c| c.job == job) {
            let c = self.cancellation.take().expect("matched cancel").value;
            self.intent
                .cancelled(&c, reply.is_ok_and(|v| c.confirmed(v)));
        } else if self.uploading.as_ref().is_some_and(|c| c.job == job) {
            self.uploading = None;
            self.report_reply(reply, now);
        } else if self.primary.as_ref().is_some_and(|p| p.job == job) {
            let op = self.primary.take().expect("matched main request").value;
            if let (Primary::Register { capture, retry }, Err(MotionApiError::PredecessorChanged)) =
                (&op, reply)
            {
                self.explicit_registration = true;
                if *retry && self.click.is_some() {
                    // Only a live user click may recover a conflict. A delayed passive
                    // registration must never look up and replace another page's owner.
                    self.start_primary(
                        Primary::ReadPredecessor {
                            capture: capture.clone(),
                            started_at: now,
                        },
                        MotionPost {
                            path: WORLD_PATH,
                            body: Value::Null,
                        },
                        now,
                        CONTROL_MS,
                    );
                } else if self.click.take().is_some() {
                    self.click_feedback = Some(MotionPhase::Unconfirmed);
                }
                return;
            }
            if let (Primary::Status(ticket), Err(error)) = (&op, reply) {
                if let Some(end) = self
                    .grants
                    .iter()
                    .find(|g| g.grant.ticket() == ticket)
                    .and_then(|g| rejected_grant(&g.grant, error))
                {
                    self.apply_core_stop(&end);
                }
            }
            self.primary_reply(op, reply.ok(), now);
        }
    }
    fn primary_reply(&mut self, op: Primary, reply: Option<&Value>, now: u64) {
        match op {
            Primary::ReadPredecessor {
                capture: original,
                started_at,
            } => {
                if self.click.is_none() {
                    return;
                }
                let capture = reply
                    .filter(|world| {
                        self.latest_world_poll.is_none_or(|at| at <= started_at)
                            || self.predecessor.as_ref() == world["virtual"].get("renderer_binding")
                    })
                    .and_then(|world| original.against_world(self.local.as_ref()?, world));
                if let Some(capture) = capture {
                    let post = capture.request();
                    self.predecessor = Some(post.body["replaces_renderer"].clone());
                    self.latest_world_poll =
                        Some(started_at.max(self.latest_world_poll.unwrap_or(0)));
                    self.start_primary(
                        Primary::Register {
                            capture,
                            retry: false,
                        },
                        post,
                        now,
                        CONTROL_MS,
                    );
                } else {
                    self.click = None;
                    self.click_feedback = Some(MotionPhase::Unconfirmed);
                }
            }
            Primary::Register { capture, retry } => {
                if let Some(local) = &self.local {
                    self.binding = reply.and_then(|v| capture.accept(local, v));
                    if let Some(binding) = &self.binding {
                        self.predecessor = Some(binding.value());
                        self.explicit_registration = false;
                        self.registered_at = Some(now);
                        if let Some(click) = self.click.as_mut() {
                            click.until = now.saturating_add(CONTROL_MS);
                            self.command = binding.request_command(click.intent_id);
                        } else {
                            // This acknowledgement is what makes a registered owner
                            // ready. Renderer construction alone cannot assert it.
                            self.command = Some(json!({"kind":"state", "binding":local,
                                "state":{"phase":"ready"}}));
                        }
                    } else if retry && reply.is_none() {
                        let post = capture.request();
                        self.start_primary(
                            Primary::Register {
                                capture,
                                retry: false,
                            },
                            post,
                            now,
                            CONTROL_MS,
                        );
                    } else if self.click.take().is_some() {
                        self.click_feedback = Some(MotionPhase::Unconfirmed);
                    }
                }
            }
            Primary::Plan(ticket) => {
                if !self.intent.plan_result(&ticket, reply.ok_or(()), now) {
                    return;
                }
                if let Some(c) = self.intent.expire(now) {
                    self.retire(c, now, true);
                } else if self.intent.phase() == MotionPhase::PlannedOnly {
                    if self.intent.busy() {
                        self.lookup_snapshot(ticket, now);
                    } else {
                        self.command =
                            Some(json!({"kind":"cancel","request_id":ticket.request_id}));
                    }
                }
            }
            Primary::Snapshot(t) => self.fail(&t, now),
            Primary::Observe {
                ticket,
                post,
                sampled_at,
            } => {
                if !reply.is_some_and(|v| observation_accepted(&post, v)) {
                    self.fail(&ticket, now);
                    return;
                }
                if let Some(claim) = self.intent.begin_claim(now) {
                    if let Some(post) = claim.claim_request() {
                        let fresh_until = sampled_at.saturating_add(2_000);
                        self.start_primary(
                            Primary::Claim(claim),
                            post,
                            now,
                            CONTROL_MS.min(fresh_until.saturating_sub(now)),
                        );
                    }
                } else if let Some(c) = self.intent.expire(now) {
                    self.retire(c, now, true);
                }
            }
            Primary::Claim(ticket) => {
                let Some(grant) = reply.and_then(|v| MotionGrant::from_reply(&ticket, v)) else {
                    self.fail(&ticket, now);
                    return;
                };
                if !self.intent.accept_grant(&ticket, &grant, now) {
                    self.fail(&ticket, now);
                    return;
                }
                let payload = self
                    .local
                    .as_ref()
                    .and_then(|b| self.intent.take_bridge_grant(&ticket, b, now));
                if let Some(payload) = payload {
                    let deadline = self.intent.deadline().expect("admitted lease");
                    self.grants.push(GrantRecord {
                        grant,
                        deadline,
                        last_seq: 0,
                        terminal_seen: false,
                    });
                    self.status_at = Some(now.saturating_add(1_650).min(deadline));
                    self.command = Some(json!({"kind":"authorize","grant":payload}));
                } else if let Some(c) = self.intent.expire(now) {
                    self.retire(c, now, true);
                }
            }
            Primary::Status(ticket) => {
                if let Some(end) = reply.and_then(|v| CoreMotionEnd::from_reply(&ticket, v)) {
                    if self.intent.core_ended(&end) {
                        self.command =
                            Some(json!({"kind":"cancel","request_id":ticket.request_id}));
                    }
                }
            }
        }
    }
    fn queue_report(&mut self, owner: &MotionScope, event: &Value, now: u64) {
        for record in &mut self.grants {
            let original = &record.grant.ticket().scope;
            if original.mount_id != owner.mount_id
                || original.identity != owner.identity
                || original.activity_id != owner.activity_id
                || original.activity_kind != owner.activity_kind
                || record.terminal_seen
                || now >= record.deadline
            {
                continue;
            }
            let Some(post) = record.grant.receipt_request(event) else {
                if record.grant.local_timing_interruption(event) == Some(record.last_seq + 1) {
                    // B did stop, but A has no matching reported reason. Retire authority
                    // without inventing a renderer receipt or a Core-confirmed terminal.
                    record.terminal_seen = true;
                    let ticket = record.grant.ticket().clone();
                    self.fail(&ticket, now);
                    return;
                }
                continue;
            };
            let seq = post.body["receipt_seq"]
                .as_u64()
                .expect("validated sequence");
            if seq != record.last_seq + 1 {
                return;
            }
            record.last_seq = seq;
            record.terminal_seen = post.body["status"] != "started";
            if record.terminal_seen {
                if let Some(held) = self
                    .held
                    .as_mut()
                    .filter(|c| c.cancellation.ticket == *record.grant.ticket())
                {
                    held.due = held
                        .due
                        .max(now.saturating_add(RECEIPT_MS))
                        .min(record.deadline);
                }
            }
            self.reports.push_back(Report {
                grant: record.grant.clone(),
                post,
                attempt: 0,
            });
            self.pump_reports(now);
            break;
        }
    }
    fn pump_reports(&mut self, now: u64) {
        if self.uploading.is_some() {
            return;
        }
        let Some(report) = self.reports.front() else {
            return;
        };
        let post = if report.attempt == 1 {
            report.grant.ticket().status_request()
        } else {
            Some(report.post.clone())
        };
        if let Some(post) = post {
            let job = self.post(
                post,
                RECEIPT_MS,
                now,
                Some(now.saturating_add(RECEIPT_MS)),
                false,
            );
            self.uploading = Some(Timed {
                _dispatch: Some(DispatchOwner(job.1.clone())),
                job,
                until: now.saturating_add(RECEIPT_MS),
                value: (),
            });
        }
    }
    fn apply_core_stop(&mut self, end: &CoreMotionEnd) {
        if self.intent.core_ended(end) && self.click.is_none() {
            self.status_at = None;
            self.command = Some(json!({"kind":"cancel","request_id":end.ticket.request_id}));
        }
    }
    fn report_reply(&mut self, reply: Result<&Value, MotionApiError>, now: u64) {
        let Some(report) = self.reports.front() else {
            return;
        };
        let ticket = report.grant.ticket().clone();
        let end = match reply {
            Ok(v) => CoreMotionEnd::from_reply(&ticket, v)
                .filter(|end| end.execution_id.as_deref() == Some(report.grant.execution_id())),
            Err(error) => rejected_grant(&report.grant, error),
        };
        if let Some(end) = &end {
            self.apply_core_stop(end);
        }
        let report = self.reports.front_mut().expect("current receipt");
        if let Some(accepted) = reply.ok().filter(|v| {
            (if report.attempt == 1 {
                v.get("replay").is_none()
            } else {
                v["replay"].is_boolean()
            }) && report.grant.confirmed_report(&report.post, v).is_some()
        }) {
            let applied = self
                .intent
                .accepted_receipt(&ticket, &report.post, accepted, now);
            let terminal = report.post.body["status"] != "started";
            if applied
                && terminal
                && self.click.is_none()
                && self.local.as_ref().is_some_and(|local| {
                    ticket
                        .scope
                        .renderer
                        .as_ref()
                        .is_some_and(|renderer| renderer.local_value() == *local)
                })
            {
                // Preserve the original request and actual terminal; a delayed ACK
                // for an earlier page or intention cannot update the next owner.
                self.command = Some(json!({"kind":"state","binding":self.local,
                    "state":{"phase":"terminal","request_id":ticket.request_id,
                        "execution_id":report.grant.execution_id(), "outcome":report.post.body["status"],
                        "reason":report.post.body["reason"]}}));
            }
            self.reports.pop_front();
            if terminal {
                self.grants
                    .retain(|record| record.grant.ticket() != &ticket);
                if self
                    .held
                    .as_ref()
                    .is_some_and(|c| c.cancellation.ticket == ticket)
                {
                    let c = self
                        .held
                        .take()
                        .expect("matched held cancellation")
                        .cancellation;
                    self.send_cancel(c, now);
                }
            }
        } else if let Some(end) = end {
            let terminal = report.post.body["status"] != "started";
            self.reports.pop_front();
            if terminal || end.phase != MotionPhase::RevokedUnconfirmed {
                self.grants
                    .retain(|record| record.grant.ticket() != &ticket);
                self.reports.retain(|r| r.grant.ticket() != &ticket);
            }
        } else if report.attempt < 2 {
            // One status read for a lost ACK, then at most one exact idempotent repeat.
            report.attempt += 1;
        } else {
            self.reports.retain(|r| r.grant.ticket() != &ticket);
            self.grants.retain(|r| r.grant.ticket() != &ticket);
            self.fail(&ticket, now);
        }
        self.pump_reports(now);
    }
    pub fn tick(&mut self, now: u64) {
        if !self.enabled {
            return;
        }
        if self.click.as_ref().is_some_and(|c| now >= c.until) {
            self.click = None;
            self.primary = None;
            self.click_feedback = Some(MotionPhase::ExpiredUnconfirmed);
            self.local = None;
            self.binding = None;
            self.observation_seq = 0;
            self.command = Some(json!({"kind":"invalidate","reason":"stop"}));
        }
        if let Some(c) = self.intent.expire(now) {
            self.retire(c, now, true);
        }
        if self.primary.as_ref().is_some_and(|p| now >= p.until) {
            let expired = self.primary.take().expect("expired request").value;
            self.primary_reply(expired, None, now);
        }
        if self.cancellation.as_ref().is_some_and(|c| now >= c.until) {
            let c = self.cancellation.take().expect("expired cancel").value;
            self.intent.cancelled(&c, false);
        }
        if self.uploading.as_ref().is_some_and(|r| now >= r.until) {
            self.uploading = None;
            self.report_reply(Err(MotionApiError::Unknown), now);
        }
        if self.held.as_ref().is_some_and(|c| now >= c.due) {
            let c = self.held.take().expect("bounded cancellation").cancellation;
            self.send_cancel(c, now);
        }
        if self.status_at.is_some_and(|at| now >= at) {
            self.status_at = None;
            if matches!(
                self.intent.phase(),
                MotionPhase::Authorized | MotionPhase::Started
            ) && self.primary.is_none()
                && self.uploading.is_none()
            {
                if let Some(ticket) = self.intent.ticket().cloned() {
                    if let Some(post) = ticket.status_request() {
                        self.start_primary(Primary::Status(ticket), post, now, CONTROL_MS);
                    }
                }
            }
        }
        self.grants.retain(|g| now < g.deadline);
    }
}

fn rejected_grant(grant: &MotionGrant, error: MotionApiError) -> Option<CoreMotionEnd> {
    let phase = match error {
        MotionApiError::Unknown | MotionApiError::PredecessorChanged => return None,
        MotionApiError::OwnerLost => MotionPhase::Unconfirmed,
        MotionApiError::Revoked => MotionPhase::RevokedUnconfirmed,
        MotionApiError::Expired => MotionPhase::ExpiredUnconfirmed,
    };
    Some(CoreMotionEnd {
        ticket: grant.ticket().clone(),
        execution_id: Some(grant.execution_id().into()),
        phase,
    })
}

fn observation_accepted(sent: &MotionPost, reply: &Value) -> bool {
    let body = &sent.body;
    let observation = &reply["observation"];
    reply["contract_version"] == C1_VERSION
        && reply["identity"] == body["expected_identity"]
        && reply["renderer"] == body["renderer"]
        && reply["replay"].is_boolean()
        && observation["source"] == "browser_renderer_report"
        && observation["coordinate_space"] == "virtual_scene_root"
        && observation["renderer"] == body["renderer"]
        && observation["observation_seq"] == body["observation_seq"]
        && observation["position"]
            .as_array()
            .is_some_and(|v| v.len() == 3)
        && (0..3).all(|i| observation["position"][i].as_f64() == body["position"][i].as_f64())
        && observation["yaw_deg"].as_f64() == body["yaw_deg"].as_f64()
        && observation["fresh"] == true
        && observation["age_ms"].as_u64().is_some_and(|ms| ms <= 2_000)
}

/// A read-only sample from the existing custom element. D never calls executeMotion here.
/// The host resolves the node strictly inside the requested, current page mount.
pub fn read_robot_snapshot(robot: &web_sys::Element, expected: &Value) -> Option<Value> {
    if read_robot_binding(robot)?.ne(expected) {
        return None;
    }
    let snapshot = read_port(robot, "getMotionSnapshot")?;
    (&snapshot["mount"] == expected && &snapshot["binding"] == expected).then_some(snapshot)
}
pub fn read_robot_binding(robot: &web_sys::Element) -> Option<Value> {
    read_port(robot, "getMotionBinding")
}
fn read_port(robot: &web_sys::Element, name: &str) -> Option<Value> {
    use js_sys::{Function, Reflect, JSON};
    use wasm_bindgen::JsCast;
    let method = Reflect::get(robot.as_ref(), &name.into())
        .ok()?
        .dyn_into::<Function>()
        .ok()?;
    let result = method.call0(robot.as_ref()).ok()?;
    serde_json::from_str(&JSON::stringify(&result).ok()?.as_string()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion_intent::MotionIdentity;
    const PIN: &str = "0123456789abcdef0123456789abcdef01234567";
    const PLAN: &str = "/api/companion/motion/plan";
    const REGISTER: &str = "/api/companion/renderer/register";
    const OBSERVE: &str = "/api/companion/renderer/observe";
    const CLAIM: &str = "/api/companion/motion/claim";
    const CANCEL: &str = "/api/companion/motion/execution/cancel";
    const RECEIPT: &str = "/api/companion/motion/receipt";
    const STATUS: &str = "/api/companion/motion/execution/status";

    fn scope(page: &str) -> MotionScope {
        MotionScope {
            identity: MotionIdentity::from_fields("simulator", "learner", 2, "session", 3).unwrap(),
            activity_id: "story-instance".into(),
            activity_kind: None,
            mount_id: page.into(),
            renderer: None,
        }
    }
    fn local() -> Value {
        json!({"identity":scope("page").identity.value(),"renderer_instance_id":"robot-actual","execution_epoch":4,"rig_version":"xiaoyu_wave_v1"})
    }
    fn wire() -> Value {
        json!({"renderer_instance_id":"wire-remote","execution_epoch":39,"rig_version":"wave_stay_v1"})
    }
    fn enabled() -> MotionSession {
        let contract =
            FrozenMotionContract::verify(Some(PIN), PIN, C1_VERSION, "b_renderer_v1", true)
                .unwrap();
        let mut s = MotionSession::new(Some(contract));
        s.make_id = || Some("wire-remote".into());
        s
    }
    fn take(s: &mut MotionSession, path: &str) -> (MotionJob, MotionPost) {
        let mut effects = s.take_effects();
        assert_eq!(effects.len(), 1, "{path}: {effects:?}");
        let MotionEffect::Post { job, request, .. } = effects.pop().unwrap() else {
            panic!("missing POST {path}");
        };
        assert_eq!(request.path, path);
        assert!(
            job.take_dispatch(job.2.issued, true),
            "live job may be sent exactly once"
        );
        (job, request)
    }
    fn setup() -> MotionSession {
        let mut s = enabled();
        s.set_context(Some(scope("page")), None, 1);
        s.binding_event(
            &scope("page"),
            &json!({"kind":"binding","binding":local()}),
            Some(&local()),
            2,
        );
        let (job, post) = take(&mut s, REGISTER);
        let reply = json!({"contract_version":C1_VERSION,"identity":post.body["expected_identity"],
            "rig":post.body["rig"],"renderer":wire(),"replay":false});
        s.http_result(job, Ok(&reply), 3);
        assert!(s.can_start());
        s
    }
    fn begin(s: &mut MotionSession, id: &str, now: u64) -> MotionJob {
        assert!(s.start("wave", now));
        assert!(!s.start("duplicate", now));
        let mut event = s.motion_command().unwrap();
        assert_eq!(event["kind"], "request");
        assert_eq!(event["binding"], local());
        event["request_id"] = json!(id);
        event["captured_at_ms"] = json!(now as f64 + 0.25);
        s.bridge_event(&scope("page"), &event, now + 1);
        s.bridge_event(&scope("page"), &event, now + 1);
        let (job, post) = take(s, PLAN);
        assert_eq!(post.body["request_id"], id);
        assert_eq!(post.body["renderer"], wire());
        assert!(!post.body["allow_remote_fallback"].as_bool().unwrap());
        job
    }
    fn wave(id: &str) -> Value {
        json!({"protocol_version":1,"plan_id":id,"action":"wave","duration_ms":1200,"root_motion":{"kind":"stay","target":null},"keyframes":[]})
    }
    fn record(id: &str, status: &str) -> Value {
        json!({"contract_version":C1_VERSION,"identity":scope("page").identity.value(),"renderer":wire(),"request_id":id,
            "status":status,"virtual_only":true,"actuator_execution":false})
    }
    fn candidate(id: &str) -> Value {
        let mut inner = record(id, "candidate_ready");
        inner["candidate_remaining_ms"] = json!(10000);
        inner["executed"] = json!(false);
        json!({"request_id":id,"identity":scope("page").identity.value(),"plan":wave(id),"execution":inner})
    }
    fn claim(id: &str) -> Value {
        let mut r = record(id, "authorized");
        let extra = json!({"source":"server_authorization","execution_id":format!("wave-39-{id}"),"plan":wave(id),"action":"wave","duration_ms":1200,
            "receipt_seq":0,"last_receipt":null,"lease_remaining_ms":5000,"replay":false,"reason":null});
        r.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        r
    }
    fn observed(post: &MotionPost) -> Value {
        let b = &post.body;
        json!({"contract_version":C1_VERSION,"identity":b["expected_identity"],"renderer":b["renderer"],"replay":false,
            "observation":{"source":"browser_renderer_report","coordinate_space":"virtual_scene_root","renderer":b["renderer"],
                "observation_seq":b["observation_seq"],"position":b["position"],"yaw_deg":b["yaw_deg"],"fresh":true,"age_ms":0}})
    }
    fn until_claim(s: &mut MotionSession, id: &str, job: MotionJob) -> MotionJob {
        s.http_result(job, Ok(&candidate(id)), 500);
        let effects = s.take_effects();
        let [MotionEffect::ReadSnapshot {
            job,
            page_mount_id,
            binding,
        }] = effects.as_slice()
        else {
            panic!("candidate must request local pose");
        };
        assert_eq!(page_mount_id, "page");
        assert_eq!(binding, &local());
        let snapshot = json!({"mount":local(),"binding":local(),"unavailable_reason":null,"rig":{"root":{"x":0,"y":0,"z":0.25,"yaw_deg":310}}});
        assert!(job.take_dispatch(job.2.issued, true));
        s.snapshot_result(job.clone(), Some(&snapshot), 501);
        let (observe, post) = take(s, OBSERVE);
        s.http_result(observe, Ok(&observed(&post)), 505);
        let (claim, post) = take(s, CLAIM);
        assert!(post.body.get("plan").is_none());
        claim
    }
    fn authorized() -> MotionSession {
        let mut s = setup();
        let job = begin(&mut s, "wave-blue", 100);
        let job = until_claim(&mut s, "wave-blue", job);
        s.http_result(job, Ok(&claim("wave-blue")), 600);
        let command = s.motion_command().unwrap();
        assert_eq!(command["kind"], "authorize");
        assert_eq!(command["grant"]["execution_epoch"], 4);
        assert_eq!(command["grant"]["deadline_ms"], 5505);
        assert_eq!(s.phase(), MotionPhase::Authorized);
        assert!(s.take_effects().is_empty());
        s
    }
    fn real_event(status: &str, seq: u64) -> Value {
        let mut b = local();
        let (reason, elapsed) = match status {
            "started" => (Value::Null, 20),
            "completed" => (Value::Null, 1200),
            _ => (json!("offscreen"), 30),
        };
        let extras = json!({"bridge_version":"b_renderer_v1","source":"browser_renderer","request_id":"wave-blue",
            "execution_id":"wave-39-wave-blue","status":status,"receipt_seq":seq,"elapsed_ms":elapsed,"reason":reason});
        b.as_object_mut()
            .unwrap()
            .extend(extras.as_object().unwrap().clone());
        json!({"kind":"receipt","receipt":b})
    }
    fn confirmed(post: &MotionPost, from_status: bool) -> Value {
        let b = &post.body;
        let mut r = record("wave-blue", b["status"].as_str().unwrap());
        let fields = json!({"source":"browser_renderer_report","execution_id":b["execution_id"],"receipt_seq":b["receipt_seq"],"reason":b["reason"],
            "last_receipt":{"source":"browser_renderer_report","status":b["status"],"receipt_seq":b["receipt_seq"],"reason":b["reason"]}});
        r.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        if !from_status {
            r["replay"] = json!(false);
        }
        r
    }
    #[test]
    fn default_and_mismatched_pins_never_use_a_renderer_or_http() {
        assert!(
            FrozenMotionContract::verify(None, PIN, C1_VERSION, "b_renderer_v1", true).is_none()
        );
        assert!(
            FrozenMotionContract::verify(Some(PIN), PIN, "other", "b_renderer_v1", true).is_none()
        );
        assert!(FrozenMotionContract::verify(Some(PIN), PIN, C1_VERSION, "other", true).is_none());
        assert!(
            FrozenMotionContract::verify(Some(PIN), PIN, C1_VERSION, "b_renderer_v1", false)
                .is_none()
        );
        let mut s = MotionSession::default();
        s.set_context(Some(scope("page")), None, 0);
        s.binding_event(
            &scope("page"),
            &json!({"kind":"binding","binding":local()}),
            Some(&local()),
            2,
        );
        assert!(s.motion_identity().is_none() && s.motion_command().is_none());
        assert!(!s.start("wave", 3));
        assert!(s.take_effects().is_empty());
    }
    #[test]
    fn expired_registration_retries_once_with_same_id_and_obsolete_reply_cannot_bind() {
        let mut s = enabled();
        s.set_context(Some(scope("page")), None, 1);
        s.binding_event(
            &scope("page"),
            &json!({"kind":"binding","binding":local()}),
            Some(&local()),
            10,
        );
        let (old, post) = take(&mut s, REGISTER);
        s.tick(3010);
        let (retry, second) = take(&mut s, REGISTER);
        assert_eq!(post, second);
        let reply = json!({"contract_version":C1_VERSION,"identity":post.body["expected_identity"],"rig":post.body["rig"],"renderer":wire(),"replay":true});
        s.http_result(old, Ok(&reply), 3012);
        assert!(!s.can_start());
        s.set_context(Some(scope("new-page")), None, 3013);
        s.http_result(retry, Ok(&reply), 3014);
        assert!(!s.can_start() && s.take_effects().is_empty());
        s.tick(100000);
        assert!(s.take_effects().is_empty());
    }
    #[test]
    fn long_planning_stays_live_while_a_bare_planned_only_never_authorizes() {
        let mut s = setup();
        let job = begin(&mut s, "wave-blue", 100);
        s.tick(22000);
        assert_eq!(s.phase(), MotionPhase::Planning);
        assert!(s.take_effects().is_empty());
        let bare = json!({"request_id":"wave-blue","identity":scope("page").identity.value(),"plan":wave("wave-blue"),
            "execution":{"status":"planned_only","executed":false,"virtual_only":true,"actuator_execution":false,"requires_renderer_binding":true}});
        s.http_result(job.clone(), Ok(&bare), 22010);
        assert_eq!(s.phase(), MotionPhase::PlannedOnly);
        assert_eq!(s.motion_command().unwrap()["kind"], "cancel");
        assert!(s.take_effects().is_empty());
        s.http_result(job, Ok(&candidate("wave-blue")), 22015);
        assert!(s.take_effects().is_empty());
    }
    #[test]
    fn correct_click_observation_and_grant_with_ordered_real_started_then_completed() {
        let mut s = authorized();
        let started = real_event("started", 1);
        let completed = real_event("completed", 2);
        s.bridge_event(&scope("page"), &started, 650);
        let (start_post, start_body) = take(&mut s, RECEIPT);
        s.bridge_event(&scope("page"), &completed, 1900);
        s.bridge_event(&scope("page"), &completed, 1900);
        // The 1.2s start-ACK budget elapsed. Query once for that same ordered packet.
        let (verify, _) = take(&mut s, STATUS);
        s.http_result(start_post, Ok(&confirmed(&start_body, false)), 1901);
        assert_eq!(s.phase(), MotionPhase::Authorized);
        s.http_result(verify, Ok(&confirmed(&start_body, true)), 1902);
        assert_eq!(s.phase(), MotionPhase::Started);
        let (done, body) = take(&mut s, RECEIPT);
        assert_eq!(body.body["receipt_seq"], 2);
        s.http_result(done, Ok(&confirmed(&body, false)), 1905);
        assert_eq!(s.phase(), MotionPhase::Completed);
        s.tick(20000);
        assert!(s.take_effects().is_empty());
    }

    #[test]
    fn product_state_reports_registration_permission_and_confirmed_outcome_separately() {
        let disabled = MotionSession::default();
        assert_eq!(disabled.state()["phase"], "retired");
        assert_eq!(disabled.state()["can_start"], false);
        let mut session = enabled();
        session.set_context(Some(scope("page")), None, 1);
        assert_eq!(session.state()["phase"], "registering");
        assert_eq!(session.state()["registered"], false);
        let ready = setup();
        assert_eq!(ready.state()["phase"], "ready");
        assert_eq!(ready.state()["registered"], true);
        assert_eq!(
            ready.motion_command().unwrap(),
            json!({"kind":"state",
            "binding":local(), "state":{"phase":"ready"}})
        );

        let mut session = authorized();
        assert_eq!(session.state()["phase"], "claimed");
        assert!(session.state()["outcome"].is_null());
        session.bridge_event(&scope("page"), &real_event("started", 1), 650);
        let (job, post) = take(&mut session, RECEIPT);
        assert_eq!(session.state()["phase"], "claimed");
        assert_eq!(session.state()["pending_receipts"], 1);
        session.http_result(job, Ok(&confirmed(&post, false)), 660);
        assert_eq!(session.state()["phase"], "executing");
        session.bridge_event(&scope("page"), &real_event("completed", 2), 1700);
        let (job, post) = take(&mut session, RECEIPT);
        assert!(session.state()["outcome"].is_null());
        session.http_result(job, Ok(&confirmed(&post, false)), 1701);
        assert_eq!(session.state()["phase"], "terminal");
        assert_eq!(session.state()["outcome"], "completed");
        assert_eq!(session.state()["pending_receipts"], 0);
        let terminal = session.motion_command().unwrap();
        assert_eq!(terminal["kind"], "state");
        assert_eq!(terminal["state"]["outcome"], "completed");
        assert_eq!(terminal["state"]["execution_id"], "wave-39-wave-blue");
        assert_eq!(terminal["binding"], local());
    }

    #[test]
    fn product_state_preserves_unknown_and_a_retired_page_cannot_restore_ready() {
        let mut session = authorized();
        session.tick(5505);
        assert_eq!(session.state()["phase"], "terminal");
        assert_eq!(session.state()["detail"], "expired_unconfirmed");
        assert_eq!(session.state()["outcome"], "unknown");
        session.set_context(None, None, 5506);
        assert_eq!(session.state()["phase"], "retired");
        session.binding_event(
            &scope("page"),
            &json!({"kind":"binding","binding":local()}),
            Some(&local()),
            5507,
        );
        assert_eq!(session.state()["phase"], "retired");
        assert_eq!(session.state()["can_start"], false);
    }
    #[test]
    fn definitive_start_loss_stops_the_same_local_grant_immediately() {
        for (error, phase) in [
            (MotionApiError::OwnerLost, MotionPhase::Unconfirmed),
            (MotionApiError::Revoked, MotionPhase::RevokedUnconfirmed),
            (MotionApiError::Expired, MotionPhase::ExpiredUnconfirmed),
        ] {
            let mut s = authorized();
            s.bridge_event(&scope("page"), &real_event("started", 1), 620);
            let (post, _) = take(&mut s, RECEIPT);
            s.http_result(post, Err(error), 635);
            assert_eq!(s.phase(), phase);
            assert_eq!(
                s.motion_command(),
                Some(json!({"kind":"cancel","request_id":"wave-blue"}))
            );
            assert!(s.take_effects().is_empty());
        }
    }
    #[test]
    fn historical_first_frame_acknowledges_only_the_frame_and_stops_the_grant() {
        let mut s = authorized();
        s.bridge_event(&scope("page"), &real_event("started", 1), 620);
        let (job, post) = take(&mut s, RECEIPT);
        s.http_result(job, Err(MotionApiError::Unknown), 630);
        let (status, _) = take(&mut s, STATUS);
        let mut historical = confirmed(&post, true);
        historical["status"] = json!("revoked_unconfirmed");
        historical["source"] = json!("server_revocation");
        historical["reason"] = json!("preempted");
        s.http_result(status, Ok(&historical), 641);
        assert_eq!(s.phase(), MotionPhase::RevokedUnconfirmed);
        assert_eq!(
            s.motion_command(),
            Some(json!({"kind":"cancel","request_id":"wave-blue"}))
        );
        assert!(s.reports.is_empty() && s.take_effects().is_empty());
        s.bridge_event(&scope("page"), &real_event("interrupted", 2), 650);
        let (job, terminal) = take(&mut s, RECEIPT);
        s.http_result(job, Ok(&confirmed(&terminal, false)), 659);
        assert_eq!(s.phase(), MotionPhase::Interrupted);
    }
    #[test]
    fn explicit_cancel_and_page_swap_reject_previously_sent_plan_and_cached_commands() {
        let mut s = setup();
        let old = begin(&mut s, "wave-old", 100);
        s.stop(MotionCancelReason::ExplicitCancel, 200);
        let (_, cancel) = take(&mut s, CANCEL);
        assert_eq!(cancel.body["request_id"], "wave-old");
        assert_eq!(s.phase(), MotionPhase::Cancelling);
        let new = begin(&mut s, "wave-new", 205);
        s.http_result(old, Ok(&candidate("wave-old")), 209);
        assert!(s.take_effects().is_empty());
        s.set_context(Some(scope("other-page")), None, 215);
        let (_, cancel) = take(&mut s, CANCEL);
        assert_eq!(cancel.body["request_id"], "wave-new");
        s.http_result(new, Ok(&candidate("wave-new")), 220);
        s.binding_event(
            &scope("page"),
            &json!({"kind":"binding","binding":local()}),
            Some(&local()),
            222,
        );
        assert_eq!(s.phase(), MotionPhase::Idle);
        assert!(s.take_effects().is_empty());
    }
    #[test]
    fn hidden_stops_locally_then_delivers_actual_interruption_before_scoped_mount_cancel() {
        let mut s = authorized();
        s.stop(MotionCancelReason::Hidden, 650);
        assert_eq!(s.phase(), MotionPhase::Cancelling);
        assert_eq!(s.motion_command().unwrap()["kind"], "invalidate");
        assert!(s.take_effects().is_empty());
        s.bridge_event(&scope("page"), &real_event("interrupted", 1), 680);
        let (job, post) = take(&mut s, RECEIPT);
        assert_eq!(post.body["reason"], "hidden");
        s.http_result(job, Ok(&confirmed(&post, false)), 710);
        let (_, cancel) = take(&mut s, CANCEL);
        assert_eq!(cancel.body["request_id"], "wave-blue");
        assert_eq!(cancel.body["reason"], "hidden");
        assert_eq!(s.phase(), MotionPhase::Interrupted);
    }
    #[test]
    fn status_and_timers_cannot_infer_a_terminal_and_lost_acks_have_a_finite_budget() {
        let mut s = authorized();
        s.tick(2260);
        let (status, _) = take(&mut s, STATUS);
        s.http_result(status, Ok(&record("wave-blue", "completed")), 2261);
        assert_eq!(s.phase(), MotionPhase::Authorized);
        s.tick(5505);
        let (_, cancel) = take(&mut s, CANCEL);
        assert_eq!(cancel.body["request_id"], "wave-blue");
        assert_eq!(s.phase(), MotionPhase::ExpiredUnconfirmed);
        s.tick(20000);
        assert!(s.take_effects().is_empty());
        let mut lost = authorized();
        lost.bridge_event(&scope("page"), &real_event("started", 1), 650);
        let (one, first) = take(&mut lost, RECEIPT);
        lost.http_result(one, Err(MotionApiError::Unknown), 660);
        let (verify, _) = take(&mut lost, STATUS);
        lost.http_result(verify, Err(MotionApiError::Unknown), 661);
        let (last, retry) = take(&mut lost, RECEIPT);
        assert_eq!(first, retry);
        lost.http_result(last, Err(MotionApiError::Unknown), 662);
        let (_, post) = take(&mut lost, CANCEL);
        assert_eq!(post.body["request_id"], "wave-blue");
        assert_eq!(lost.phase(), MotionPhase::Unconfirmed);
        lost.tick(22000);
        assert!(lost.take_effects().is_empty());
    }
    #[test]
    fn drained_but_unsent_jobs_are_one_shot_and_retired_before_the_yew_future_runs() {
        let mut s = setup();
        assert!(s.start("wave", 10));
        let mut event = s.motion_command().unwrap();
        event["request_id"] = json!("wave-delayed");
        event["captured_at_ms"] = json!(11);
        s.bridge_event(&scope("page"), &event, 12);
        let mut effects = s.take_effects();
        let MotionEffect::Post {
            job: old, request, ..
        } = effects.pop().unwrap()
        else {
            panic!()
        };
        assert_eq!(request.path, PLAN);
        s.stop(MotionCancelReason::ExplicitCancel, 13);
        assert!(!old.take_dispatch(13, true));
        let mut detached = s.take_effects();
        let MotionEffect::Post {
            job: cancel,
            request,
            ..
        } = detached.pop().unwrap()
        else {
            panic!()
        };
        assert_eq!(request.path, CANCEL);
        s.set_context(None, None, 14);
        assert!(cancel.take_dispatch(15000, false));
        assert!(!cancel.take_dispatch(15000, false));
        s.http_result(old, Ok(&candidate("wave-delayed")), 15);
        assert_eq!(s.phase(), MotionPhase::Idle);
    }
    fn world(wire: &Value, state: &str) -> Value {
        json!({"identity":scope("page").identity.value(),"virtual":{"renderer_binding":wire,"mount_state":state}})
    }
    #[test]
    fn home_to_voice_keeps_the_acknowledged_predecessor_only_for_the_same_identity() {
        let mut s = setup();
        s.stop(MotionCancelReason::Unmounted, 10);
        take(&mut s, CANCEL);
        s.set_context(Some(scope("voice")), None, 11);
        let mut next = local();
        next["renderer_instance_id"] = json!("voice-robot");
        s.binding_event(
            &scope("voice"),
            &json!({"kind":"binding","binding":next}),
            Some(&next),
            12,
        );
        assert!(s.take_effects().is_empty() && s.can_start());
        s.make_id = || Some("voice-wire".into());
        assert!(s.start("wave", 13));
        let (_, register) = take(&mut s, REGISTER);
        assert_eq!(register.body["replaces_renderer"], wire());
        let mut foreign = scope("other-session");
        foreign.identity.generation += 1;
        s.set_context(Some(foreign), None, 14);
        assert!(s.predecessor.is_none());
    }
    #[test]
    fn only_a_current_explicit_click_can_read_and_replace_the_authoritative_predecessor() {
        let mut s = enabled();
        let here = scope("voice");
        s.set_context(Some(here.clone()), None, 1);
        s.binding_event(
            &here,
            &json!({"kind":"binding","binding":local()}),
            Some(&local()),
            2,
        );
        let (passive, _) = take(&mut s, REGISTER);
        s.http_result(passive, Err(MotionApiError::PredecessorChanged), 3);
        assert!(s.take_effects().is_empty());
        s.make_id = || Some("voice-wire".into());
        assert!(s.start("wave", 4));
        let (register, _) = take(&mut s, REGISTER);
        s.http_result(register, Err(MotionApiError::PredecessorChanged), 5);
        let (read, _) = take(&mut s, WORLD_PATH);
        s.http_result(read, Ok(&world(&wire(), "retired")), 6);
        let (retry, post) = take(&mut s, REGISTER);
        assert_eq!(post.body["replaces_renderer"], wire());
        assert_eq!(post.body["renderer_instance_id"], "voice-wire");
        s.http_result(retry, Err(MotionApiError::PredecessorChanged), 7);
        assert!(s.take_effects().is_empty() && s.can_start());
        assert_eq!(s.phase(), MotionPhase::Unconfirmed);

        assert!(s.start("wave", 8));
        let (register, _) = take(&mut s, REGISTER);
        s.http_result(register, Err(MotionApiError::PredecessorChanged), 9);
        let (old, _) = take(&mut s, WORLD_PATH);
        s.set_context(Some(scope("other-page")), None, 10);
        s.http_result(old, Ok(&world(&wire(), "active")), 11);
        assert!(s.take_effects().is_empty() && s.binding.is_none());
    }
    #[test]
    fn only_a_new_authoritative_world_can_revoke_the_mount_and_never_auto_reclaim_it() {
        let mut s = authorized();
        let foreign = json!({"renderer_instance_id":"other-tab","execution_epoch":40,"rig_version":"wave_stay_v1"});
        s.observe_world(&world(&foreign, "active"), 2, 630);
        assert_eq!(s.phase(), MotionPhase::Authorized);
        s.observe_world(&world(&wire(), "active"), 620, 640);
        assert_eq!(s.phase(), MotionPhase::Authorized);
        s.observe_world(&world(&foreign, "active"), 641, 650);
        assert_eq!(s.phase(), MotionPhase::RevokedUnconfirmed);
        assert_eq!(s.motion_command().unwrap()["kind"], "invalidate");
        assert!(s.take_effects().is_empty());
        let mut next = local();
        next["execution_epoch"] = json!(5);
        let announce = json!({"kind":"binding","binding":next});
        s.binding_event(&scope("page"), &announce, Some(&next), 660);
        assert!(s.take_effects().is_empty() && s.can_start());
        s.make_id = || Some("new-wire".into());
        assert!(s.start("wave", 662));
        let (_, reg) = take(&mut s, REGISTER);
        assert_eq!(reg.body["renderer_instance_id"], "new-wire");
        assert_eq!(reg.body["replaces_renderer"], foreign);
        let mut own_retired = authorized();
        own_retired.observe_world(&world(&wire(), "retired"), 620, 650);
        assert_eq!(own_retired.phase(), MotionPhase::RevokedUnconfirmed);
    }
    #[test]
    fn a_failed_registration_can_recover_on_one_explicit_click_against_the_latest_predecessor() {
        let mut s = enabled();
        s.set_context(Some(scope("page")), None, 1);
        s.binding_event(
            &scope("page"),
            &json!({"kind":"binding","binding":local()}),
            Some(&local()),
            2,
        );
        let (old, first) = take(&mut s, REGISTER);
        let foreign = json!({"renderer_instance_id":"competitor","execution_epoch":36,"rig_version":"wave_stay_v1"});
        s.observe_world(&world(&foreign, "active"), 4, 5);
        s.http_result(old, Err(MotionApiError::Unknown), 6);
        let (retry, again) = take(&mut s, REGISTER);
        assert_eq!(again, first);
        s.http_result(retry, Err(MotionApiError::Unknown), 7);
        assert!(s.take_effects().is_empty() && s.can_start());
        assert_eq!(s.state()["phase"], "registering");
        assert_eq!(s.state()["registered"], false);
        assert_eq!(s.state()["can_start"], true);
        s.make_id = || Some("fresh-registration".into());
        assert!(s.start("wave", 10));
        assert!(!s.start("duplicate", 10));
        let (reg, post) = take(&mut s, REGISTER);
        assert_eq!(post.body["replaces_renderer"], foreign);
        let newer = json!({"renderer_instance_id":"fresh-registration","execution_epoch":37,"rig_version":"wave_stay_v1"});
        let reply = json!({"contract_version":C1_VERSION,"identity":post.body["expected_identity"],"rig":post.body["rig"],"renderer":newer,"replay":false});
        s.http_result(reg, Ok(&reply), 12);
        assert_eq!(s.motion_command().unwrap()["kind"], "request");
        assert!(s.take_effects().is_empty());
    }
    #[test]
    fn stale_null_or_descriptor_cannot_displace_a_live_renderer_and_uncertain_cancel_can_be_corrected(
    ) {
        let mut s = authorized();
        let mut old = local();
        old["execution_epoch"] = json!(2);
        s.binding_event(
            &scope("page"),
            &json!({"kind":"binding","binding":null}),
            Some(&local()),
            608,
        );
        s.binding_event(
            &scope("page"),
            &json!({"kind":"binding","binding":old}),
            Some(&local()),
            609,
        );
        assert_eq!(s.phase(), MotionPhase::Authorized);
        assert!(s.take_effects().is_empty());
        s.stop(MotionCancelReason::ExplicitCancel, 620);
        let (cancel, _) = take(&mut s, CANCEL);
        s.bridge_event(&scope("page"), &real_event("interrupted", 1), 630);
        let (receipt, post) = take(&mut s, RECEIPT);
        s.http_result(cancel, Err(MotionApiError::Unknown), 640);
        assert_eq!(s.phase(), MotionPhase::Unconfirmed);
        s.http_result(receipt, Ok(&confirmed(&post, false)), 650);
        assert_eq!(s.phase(), MotionPhase::Interrupted);
    }
    #[test]
    fn a_late_terminal_ack_cannot_replace_the_next_click_before_its_bridge_request() {
        let mut s = authorized();
        s.stop(MotionCancelReason::ExplicitCancel, 620);
        let (cancel, _) = take(&mut s, CANCEL);
        s.bridge_event(&scope("page"), &real_event("interrupted", 1), 630);
        let (report, post) = take(&mut s, RECEIPT);
        s.http_result(cancel, Err(MotionApiError::Unknown), 640);
        assert_eq!(s.phase(), MotionPhase::Unconfirmed);
        assert!(s.start("next click", 645));
        let next = s.motion_command().unwrap();
        assert_eq!(next["kind"], "request");
        assert_eq!(s.state()["request_id"], Value::Null);
        s.http_result(report, Ok(&confirmed(&post, false)), 650);
        assert_eq!(s.motion_command(), Some(next));
        assert_eq!(s.phase(), MotionPhase::Planning);
        assert!(s.reports.is_empty());
    }

    #[test]
    fn a_late_core_revocation_cannot_cancel_the_next_click_before_its_bridge_request() {
        let mut s = authorized();
        s.stop(MotionCancelReason::ExplicitCancel, 620);
        let _ = take(&mut s, CANCEL);
        s.bridge_event(&scope("page"), &real_event("interrupted", 1), 630);
        let (report, _) = take(&mut s, RECEIPT);
        assert!(s.start("next click", 645));
        let next = s.motion_command().unwrap();
        assert_eq!(next["kind"], "request");
        s.http_result(report, Err(MotionApiError::Revoked), 650);
        assert_eq!(s.motion_command(), Some(next));
        assert_eq!(s.phase(), MotionPhase::Planning);
        assert_eq!(s.state()["request_id"], Value::Null);
        assert!(s.reports.is_empty());
    }

    #[test]
    fn a_real_unrepresentable_timing_interruption_retires_the_grant_without_a_fake_core_receipt() {
        for reason in ["frame_gap", "invalid_clock", "clock_regression"] {
            let mut s = authorized();
            let mut event = real_event("interrupted", 1);
            event["receipt"]["reason"] = json!(reason);
            s.bridge_event(&scope("page"), &event, 640);
            let (_, post) = take(&mut s, CANCEL);
            assert_eq!(post.body["request_id"], "wave-blue");
            assert_eq!(s.phase(), MotionPhase::Unconfirmed);
            s.bridge_event(&scope("page"), &event, 641);
            assert!(s.take_effects().is_empty());
        }
    }
    #[test]
    fn suspended_first_poll_checks_page_visibility_absolute_deadline_and_remaining_http_budget() {
        fn unsent() -> (MotionSession, MotionJob) {
            let mut s = setup();
            assert!(s.start("wave", 10));
            let mut event = s.motion_command().unwrap();
            event["request_id"] = json!("late-wave");
            event["captured_at_ms"] = json!(11);
            s.bridge_event(&scope("page"), &event, 12);
            let mut effects = s.take_effects();
            let MotionEffect::Post { job, .. } = effects.pop().unwrap() else {
                panic!()
            };
            (s, job)
        }
        let (_held, late) = unsent();
        assert!(late.take_timeout_ms(95_010, true, 95_000).is_none());
        let (_held, hidden) = unsent();
        assert!(hidden.take_timeout_ms(13, false, 95_000).is_none());
        let (_held, still_live) = unsent();
        assert_eq!(still_live.take_timeout_ms(95_000, true, 95_000), Some(10));
        assert!(still_live.take_timeout_ms(95_001, true, 95_000).is_none());
        let mut s = authorized();
        s.bridge_event(&scope("page"), &real_event("started", 1), 640);
        let mut effects = s.take_effects();
        let MotionEffect::Post { job, .. } = effects.pop().unwrap() else {
            panic!()
        };
        assert_eq!(job.take_timeout_ms(641, false, 1200), Some(1199));
    }
    #[test]
    fn a_delayed_observation_ack_cannot_make_an_old_dom_sample_fresh_for_claim() {
        let mut s = setup();
        let plan = begin(&mut s, "wave-blue", 100);
        s.http_result(plan, Ok(&candidate("wave-blue")), 500);
        let mut effects = s.take_effects();
        let MotionEffect::ReadSnapshot { job, .. } = effects.pop().unwrap() else {
            panic!()
        };
        assert!(job.take_dispatch(501, true));
        let snapshot = json!({"mount":local(),"binding":local(),"unavailable_reason":null,"rig":{"root":{"x":0,"y":0,"z":0.25,"yaw_deg":0}}});
        s.snapshot_result(job, Some(&snapshot), 501);
        let (observe, post) = take(&mut s, OBSERVE);
        s.http_result(observe, Ok(&observed(&post)), 3001);
        let (_, cancel) = take(&mut s, CANCEL);
        assert_eq!(cancel.body["request_id"], "wave-blue");
        assert_eq!(s.phase(), MotionPhase::Unconfirmed);
    }
}
