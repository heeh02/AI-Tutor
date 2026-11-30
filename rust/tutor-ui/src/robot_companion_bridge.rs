//! Home/Voice's local renderer port. Time is measured on the performance.now() clock.
use js_sys::{Function, Reflect, JSON};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap, fmt::Write, rc::Rc};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{Event, HtmlElement};
use yew::Callback;

const VERSION: &str = "b_renderer_v1";
const OWNER_VERSION: &str = "b_motion_owner_v1";
pub(super) const DEFAULT_PROFILE: &str = "xiaoyu_wave_v1";
const UPPER_BODY_PROFILE: &str = "xiaoyu_upper_body_v2";
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
const REQUEST_BUDGET_MS: f64 = 90_000.0;

fn counter(value: &Value) -> Option<u64> {
    value.as_u64().filter(|n| *n <= MAX_SAFE_INTEGER)
}

fn token(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        (1..=96).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    })
}

fn has_fields(value: &Value, fields: &[&str]) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == fields.len() && fields.iter().all(|field| object.contains_key(*field))
    })
}

fn valid_identity(identity: &Value) -> bool {
    has_fields(
        identity,
        &[
            "namespace",
            "learner_id",
            "learner_epoch",
            "session_id",
            "generation",
        ],
    ) && matches!(identity["namespace"].as_str(), Some("real" | "simulator"))
        && ["learner_id", "session_id"].iter().all(|field| {
            identity[*field].as_str().is_some_and(|id| {
                (1..=128).contains(&id.len()) && !id.chars().any(char::is_control)
            })
        })
        && counter(&identity["learner_epoch"]).is_some()
        && counter(&identity["generation"]).is_some()
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Profile {
    Wave,
    UpperBody,
}

impl Profile {
    fn parse(value: &str) -> Option<Self> {
        match value {
            DEFAULT_PROFILE => Some(Self::Wave),
            UPPER_BODY_PROFILE => Some(Self::UpperBody),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Wave => DEFAULT_PROFILE,
            Self::UpperBody => UPPER_BODY_PROFILE,
        }
    }

    fn supports(self, action: &Value) -> bool {
        action == "wave"
            || (self == Self::UpperBody
                && (action.is_null()
                    || matches!(action.as_str(), Some("rest" | "nod" | "listen" | "think"))))
    }

    fn contract(self) -> &'static str {
        match self {
            Self::Wave => "companion_motion_c1_v1",
            Self::UpperBody => "companion_motion_c1_v2",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Binding {
    identity: Value,
    instance: String,
    epoch: u64,
    profile: Profile,
}

impl Binding {
    // Only the robot's available, unbound descriptor may initially have a null identity.
    fn candidate(descriptor: &Value, identity: &Value) -> Option<Self> {
        if !has_fields(
            descriptor,
            &[
                "identity",
                "renderer_instance_id",
                "execution_epoch",
                "rig_version",
            ],
        ) || !valid_identity(identity)
            || !(descriptor["identity"].is_null() || &descriptor["identity"] == identity)
        {
            return None;
        }
        Some(Self {
            identity: identity.clone(),
            instance: token(&descriptor["renderer_instance_id"])?.to_owned(),
            epoch: counter(&descriptor["execution_epoch"])?,
            profile: Profile::parse(descriptor["rig_version"].as_str()?)?,
        })
    }

    fn matches(&self, envelope: &Value) -> bool {
        envelope["identity"] == self.identity
            && envelope["renderer_instance_id"] == self.instance
            && counter(&envelope["execution_epoch"]) == Some(self.epoch)
            && envelope["rig_version"] == self.profile.name()
    }

    fn switched_to(&self, after: &Value, profile: Profile) -> bool {
        after["rig_version"] == profile.name()
            && after["renderer_instance_id"] == self.instance
            && counter(&after["execution_epoch"]).is_some_and(|epoch| epoch > self.epoch)
    }

    fn value(&self) -> Value {
        json!({"identity":self.identity, "renderer_instance_id":self.instance,
               "execution_epoch":self.epoch, "rig_version":self.profile.name()})
    }
}

struct Request {
    binding: Binding,
    id: String,
    action: Value,
    captured_at: f64,
    execution: Option<Execution>,
    sink: Callback<Value>,
}

struct Execution {
    id: String,
    duration_ms: u64,
    receipt_seq: u64,
    last_elapsed_ms: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RequestOwner {
    binding: Binding,
    request_id: String,
    execution_id: Option<String>,
}

fn axis_range(joint: &str, axis: &str) -> Option<std::ops::RangeInclusive<f64>> {
    Some(match (joint, axis) {
        ("shoulder", "lift") => -20.0..=110.0,
        ("shoulder", "swing") => -60.0..=60.0,
        ("shoulder", "twist") => -45.0..=45.0,
        ("elbow", "bend") => 0.0..=125.0,
        ("wrist", "pitch") => -50.0..=50.0,
        ("wrist", "yaw") => -35.0..=35.0,
        _ => return None,
    })
}

fn check_arm_keyframes(frames: &[Value], duration: u64) -> Option<()> {
    if !(1..=16).contains(&frames.len()) {
        return None;
    }
    let mut last_time = None;
    let mut side = None;
    let mut count = 0;
    let mut previous = BTreeMap::new();
    for frame in frames {
        let at = counter(&frame["at_ms"])?;
        let joints = frame["joints"].as_object()?;
        if !has_fields(frame, &["at_ms", "joints"])
            || joints.is_empty()
            || at > duration
            || last_time.is_some_and(|time| at <= time)
        {
            return None;
        }
        last_time = Some(at);
        for (joint, targets) in joints {
            let (part, joint_side) = joint.split_once('_')?;
            let axes = targets.as_object()?;
            if !matches!(joint_side, "left" | "right")
                || side.is_some_and(|s| s != joint_side)
                || axes.is_empty()
            {
                return None;
            }
            side = Some(joint_side);
            for (axis, raw) in axes {
                let angle = raw.as_f64()?;
                count += 1;
                if count > 48 || !axis_range(part, axis)?.contains(&angle) {
                    return None;
                }
                // Every declared pair on this axis counts, even across omitted frames.
                // Only the rig can check its first target against the actual live pose.
                if let Some((time, before)) = previous.insert((part, axis.as_str()), (at, angle)) {
                    if (angle - before).abs() > 120.0 * ((at - time) as f64 / 1000.0) {
                        return None;
                    }
                }
            }
        }
    }
    Some(())
}

impl Request {
    fn within_budget(&self, now: f64) -> bool {
        (0.0..REQUEST_BUDGET_MS).contains(&(now - self.captured_at))
    }

    fn validate_grant(
        &self,
        grant: &Value,
        live: &Value,
        now: f64,
    ) -> Result<Execution, &'static str> {
        if !self.binding.matches(live) || !self.binding.matches(grant) {
            return Err("stale_binding");
        }
        if !self.within_budget(now) {
            return Err("request_timeout");
        }
        if grant["status"] != "authorized"
            || grant["bridge_version"] != VERSION
            || grant["source"] != "explicit_user"
            || !has_fields(
                grant,
                &[
                    "bridge_version",
                    "status",
                    "identity",
                    "renderer_instance_id",
                    "execution_epoch",
                    "rig_version",
                    "request_id",
                    "execution_id",
                    "deadline_ms",
                    "source",
                    "plan",
                ],
            )
        {
            return Err("unauthorized");
        }
        let execution = token(&grant["execution_id"]).ok_or("invalid_execution_id")?;
        let plan = &grant["plan"];
        let root = &plan["root_motion"];
        if !has_fields(
            plan,
            &[
                "protocol_version",
                "plan_id",
                "duration_ms",
                "action",
                "root_motion",
                "keyframes",
            ],
        ) || counter(&plan["protocol_version"]) != Some(1)
            || plan["plan_id"] != self.id
            || plan["action"] != self.action
            || !(has_fields(root, &["kind"]) || has_fields(root, &["kind", "target"]))
            || root["kind"] != "stay"
            || !root["target"].is_null()
        {
            return Err("unsupported_plan");
        }
        let frames = plan["keyframes"].as_array().ok_or("unsupported_plan")?;
        let duration = counter(&plan["duration_ms"]).ok_or("unsupported_plan")?;
        let min_duration = match self.binding.profile {
            Profile::Wave => 1200,
            Profile::UpperBody => 100,
        };
        if !(min_duration..=10_000).contains(&duration) {
            return Err("unsupported_plan");
        }
        if self.action.is_null() {
            if self.binding.profile != Profile::UpperBody
                || check_arm_keyframes(frames, duration).is_none()
            {
                return Err("unsupported_plan");
            }
        } else if !frames.is_empty() {
            return Err("unsupported_plan");
        }
        if !grant["deadline_ms"].as_f64().is_some_and(|deadline| {
            deadline <= MAX_SAFE_INTEGER as f64 && deadline - now >= duration as f64
        }) {
            return Err("lease_too_short");
        }
        Ok(Execution {
            id: execution.to_owned(),
            duration_ms: duration,
            receipt_seq: 0,
            last_elapsed_ms: 0.0,
        })
    }

    fn cancellation(&self, reason: &str) -> Notification {
        (
            self.sink.clone(),
            json!({"kind":"cancel","request_id":self.id,"binding":self.binding.value(),"reason":reason}),
        )
    }
}

type Notification = (Callback<Value>, Value);

fn emit(event: Option<Notification>) {
    if let Some((sink, value)) = event {
        sink.emit(value);
    }
}

#[derive(Default)]
struct Gate {
    binding: Option<Binding>,
    retired: Option<(String, u64)>,
    last_intent: u64,
    request: Option<Request>,
    last_terminal: Option<Value>,
}

impl Gate {
    fn request_owner(&self) -> Option<RequestOwner> {
        self.request.as_ref().map(|request| RequestOwner {
            binding: request.binding.clone(),
            request_id: request.id.clone(),
            execution_id: request
                .execution
                .as_ref()
                .map(|execution| execution.id.clone()),
        })
    }

    fn owns_request(&self, owner: &RequestOwner, live: &Value) -> bool {
        self.request_owner().as_ref() == Some(owner)
            && self.binding.as_ref() == Some(&owner.binding)
            && owner.binding.matches(live)
    }

    fn cancel_owner(&mut self, owner: &RequestOwner, reason: &str) -> Option<Notification> {
        if self.request_owner().as_ref() == Some(owner) {
            self.cancel(reason)
        } else {
            None
        }
    }

    fn owns(&self, controller_binding: &Value) -> bool {
        self.binding
            .as_ref()
            .is_some_and(|b| b.matches(controller_binding))
    }

    fn candidate(&self, descriptor: &Value, identity: &Value) -> Option<Binding> {
        // A matching identity can belong to a different coordinator on the same element.
        if !descriptor["identity"].is_null() && !self.owns(descriptor) {
            return None;
        }
        Binding::candidate(descriptor, identity)
    }

    fn may_bind(&self, next: &Binding) -> bool {
        self.retired
            .as_ref()
            .is_none_or(|(instance, epoch)| &next.instance != instance || next.epoch > *epoch)
    }

    fn may_select_profile(&self, live: &Value, current: &Binding) -> bool {
        // The setter retires an epoch. It may only act on an available, unclaimed mount.
        live["identity"].is_null() && self.may_bind(current)
    }

    fn retire(&mut self) {
        self.last_terminal = None;
        if let Some(binding) = self.binding.take() {
            self.retired = Some((binding.instance, binding.epoch));
        }
    }

    fn begin(
        &mut self,
        command: &Value,
        live: &Value,
        now: f64,
        new_id: impl FnOnce() -> Option<String>,
        sink: Callback<Value>,
    ) -> Result<Value, &'static str> {
        let intent = counter(&command["intent_id"]).ok_or("invalid_intent")?;
        if intent <= self.last_intent {
            return Err("old_intent");
        }
        // A rejected/cancelled edge cannot be replayed after a lifecycle transition.
        self.last_intent = intent;
        let binding = self.binding.as_ref().ok_or("renderer_unavailable")?;
        if command["binding"] != binding.value() || !binding.matches(live) {
            return Err("stale_binding");
        }
        if self.request.is_some() {
            return Err("request_busy");
        }
        let action = command
            .get("action")
            .cloned()
            .unwrap_or_else(|| json!("wave"));
        if !binding.profile.supports(&action) {
            return Err("unsupported_action");
        }
        if !now.is_finite() || now < 0.0 {
            return Err("clock_unavailable");
        }
        let id = new_id().ok_or("request_id_unavailable")?;
        let event = json!({"kind":"request","intent_id":intent,"binding":binding.value(),
            "request_id":id,"captured_at_ms":now,"action":action});
        self.request = Some(Request {
            binding: binding.clone(),
            id,
            action,
            captured_at: now,
            execution: None,
            sink,
        });
        self.last_terminal = None;
        Ok(event)
    }

    fn accepts_state(&self, command: &Value, live: &Value) -> bool {
        if self.request.is_some()
            || !self.binding.as_ref().is_some_and(|binding| {
                command["binding"] == binding.value() && binding.matches(live)
            })
        {
            return false;
        }
        let state = &command["state"];
        match state["phase"].as_str() {
            Some("ready") => self.last_terminal.is_none(),
            Some("terminal") => self.last_terminal.as_ref().is_some_and(|receipt| {
                receipt["request_id"] == state["request_id"]
                    && receipt["execution_id"] == state["execution_id"]
                    && receipt["status"] == state["outcome"]
            }),
            _ => false,
        }
    }

    fn authorize(
        &mut self,
        grant: &Value,
        live: &Value,
        now: f64,
    ) -> Result<(), (&'static str, Option<Notification>)> {
        let request = self.request.as_mut().ok_or(("unknown_request", None))?;
        if grant["request_id"] != request.id {
            return Err(("unknown_request", None));
        }
        if request.execution.is_some() {
            return Err(("duplicate_grant", None));
        }
        match request.validate_grant(grant, live, now) {
            Ok(execution) => {
                // Reserve before entering JS. Only this request can forward receipts.
                request.execution = Some(execution);
                Ok(())
            }
            // A rejected first claim consumes the request. Replaying it with a fresh lease
            // cannot revive it or erase an unrelated pending/admitted action.
            Err(reason) => Err((reason, self.cancel(reason))),
        }
    }

    fn cancel(&mut self, reason: &str) -> Option<Notification> {
        self.request.take().map(|r| r.cancellation(reason))
    }

    fn receipt(&mut self, receipt: Value) -> Option<Notification> {
        let request = self.request.as_mut()?;
        let execution = request.execution.as_mut()?;
        if !has_fields(
            &receipt,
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
        ) || receipt["bridge_version"] != VERSION
            || receipt["source"] != "browser_renderer"
            || receipt["request_id"] != request.id
            || receipt["execution_id"] != execution.id
            || !request.binding.matches(&receipt)
        {
            return None;
        }
        let seq = counter(&receipt["receipt_seq"])?;
        let elapsed = receipt["elapsed_ms"].as_f64()?;
        let reason = receipt.get("reason")?;
        if seq != execution.receipt_seq + 1
            || !(execution.last_elapsed_ms..=execution.duration_ms as f64).contains(&elapsed)
        {
            return None;
        }
        let terminal = match (receipt["status"].as_str()?, seq) {
            ("started", 1) if elapsed > 0.0 && reason.is_null() => false,
            ("completed", 2) if elapsed == execution.duration_ms as f64 && reason.is_null() => true,
            ("interrupted", 1 | 2) if token(reason).is_some() => true,
            _ => return None,
        };
        execution.receipt_seq = seq;
        execution.last_elapsed_ms = elapsed;
        let sink = request.sink.clone();
        if terminal {
            self.request = None;
            self.last_terminal = Some(receipt.clone());
        }
        Some((sink, json!({"kind":"receipt","receipt":receipt})))
    }
}

fn json_value(value: JsValue) -> Option<Value> {
    serde_json::from_str(&JSON::stringify(&value).ok()?.as_string()?).ok()
}

fn method(target: &JsValue, name: &str) -> Option<Function> {
    Reflect::get(target, &name.into()).ok()?.dyn_into().ok()
}

fn new_request_id() -> Option<String> {
    let crypto = Reflect::get(web_sys::window()?.as_ref(), &"crypto".into()).ok()?;
    let bytes = js_sys::Uint8Array::new_with_length(16);
    method(&crypto, "getRandomValues")?
        .call1(&crypto, &bytes)
        .ok()?;
    let mut id = String::from("wave-");
    for byte in bytes.to_vec() {
        write!(&mut id, "{byte:02x}").ok()?;
    }
    Some(id)
}

struct Listener {
    node: HtmlElement,
    name: &'static str,
    callback: Closure<dyn FnMut(Event)>,
}

impl Listener {
    fn new(node: &HtmlElement, name: &'static str, f: impl FnMut(Event) + 'static) -> Option<Self> {
        let callback = Closure::<dyn FnMut(Event)>::new(f);
        node.add_event_listener_with_callback(name, callback.as_ref().unchecked_ref())
            .ok()?;
        Some(Self {
            node: node.clone(),
            name,
            callback,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self
            .node
            .remove_event_listener_with_callback(self.name, self.callback.as_ref().unchecked_ref());
    }
}

fn detail(event: &Event) -> Option<Value> {
    if event.composed_path().get(0) != JsValue::from(event.current_target()?) {
        return None;
    }
    json_value(Reflect::get(event.as_ref(), &"detail".into()).ok()?)
}

struct Mounted {
    node: HtmlElement,
    owner: Rc<RefCell<Option<String>>>,
    _receipts: Listener,
    _changes: Listener,
    _owner_changes: Listener,
    _readiness: Listener,
}

impl Mounted {
    fn new(node: HtmlElement, gate: Rc<RefCell<Gate>>, changed: Callback<String>) -> Option<Self> {
        let owner = Rc::new(RefCell::new(None::<String>));
        let receipt_owner = owner.clone();
        let receipt_node = node.clone();
        let receipts = Listener::new(&node, "motion-receipt", move |event| {
            // A synchronous terminal inside invalidateMotion must survive Yew teardown.
            let notification =
                detail(&event).and_then(|receipt| gate.borrow_mut().receipt(receipt));
            if let Some((_, value)) = &notification {
                let receipt = &value["receipt"];
                let started = receipt["status"] == "started";
                let state = json!({"phase":if started {"executing"} else {"terminal"},
                    "request_id":receipt["request_id"],"execution_id":receipt["execution_id"],
                    "outcome":if started {Value::Null} else {json!("unknown")},"reason":receipt["reason"]});
                let capability = receipt_owner.borrow().clone();
                if let (Some(capability), Some(update), Ok(state)) = (
                    capability,
                    method(receipt_node.as_ref(), "updateMotionOwner"),
                    JSON::parse(&state.to_string()),
                ) {
                    let _ = update.call2(receipt_node.as_ref(), &capability.into(), &state);
                }
            }
            emit(notification);
        })?;
        let binding_changed = changed.clone();
        let changes = Listener::new(&node, "motion-binding-change", move |event| {
            let Some(value) = detail(&event) else { return };
            binding_changed.emit(
                value["reason"]
                    .as_str()
                    .unwrap_or("binding_changed")
                    .to_owned(),
            );
        })?;
        let owner_changed = changed.clone();
        let owner_changes = Listener::new(&node, "motion-owner-state", move |event| {
            if detail(&event).is_some() {
                owner_changed.emit("owner_state".into());
            }
        })?;
        let readiness = Listener::new(&node, "renderer-readiness", move |event| {
            if detail(&event).is_some() {
                changed.emit("renderer_readiness".into());
            }
        })?;
        Some(Self {
            node,
            owner,
            _receipts: receipts,
            _changes: changes,
            _owner_changes: owner_changes,
            _readiness: readiness,
        })
    }

    fn live_token(&self) -> Option<String> {
        let token = self.owner.borrow().clone()?;
        let node = self.node.as_ref();
        method(node, "ownsMotionOwner")?
            .call1(node, &token.clone().into())
            .ok()?
            .as_bool()
            .filter(|owned| *owned)
            .map(|_| token)
    }

    fn acquire(&self, binding: &Binding) -> Option<bool> {
        if let Some(acquired) = self.live_token() {
            let valid = self.acquired_matches(&acquired, binding);
            if !valid {
                self.release_token(&acquired, "binding_changed");
            }
            return Some(valid);
        }
        self.owner.borrow_mut().take();
        let node = self.node.as_ref();
        let request = json!({"owner_version": OWNER_VERSION,
            "owner_id": new_request_id()?, "contract_version": binding.profile.contract(),
            "rig_version": binding.profile.name(), "binding": binding.value()});
        let reply = json_value(
            method(node, "acquireMotionOwner")?
                .call1(node, &JSON::parse(&request.to_string()).ok()?)
                .ok()?,
        )?;
        if reply["ok"] != true || reply["status"] != "bound" {
            return Some(false);
        }
        // The acquisition event may synchronously retire the just-created owner.
        // Its public binding is not a replacement for the private capability.
        let acquired = token(&reply["token"])?.to_owned();
        *self.owner.borrow_mut() = Some(acquired.clone());
        let valid = self.acquired_matches(&acquired, binding);
        if !valid {
            self.release_token(&acquired, "binding_changed");
        }
        Some(valid)
    }

    fn acquired_matches(&self, acquired: &str, binding: &Binding) -> bool {
        self.live_token().as_deref() == Some(acquired)
            && self.controller_binding().as_ref() == Some(&binding.value())
            && self.descriptor().as_ref() == Some(&binding.value())
            && self.live_token().as_deref() == Some(acquired)
    }

    fn release(&self, reason: &str) {
        let token = self.owner.borrow().clone();
        let Some(token) = token else { return };
        self.release_token(&token, reason);
    }

    fn release_token(&self, token: &str, reason: &str) {
        if self.owner.borrow().as_deref() == Some(token) {
            self.owner.borrow_mut().take();
        }
        let node = self.node.as_ref();
        if let Some(release) = method(node, "releaseMotionOwner") {
            let _ = release.call2(node, &token.into(), &reason.into());
        }
    }

    fn update_owner(&self, state: &Value) -> Option<bool> {
        let token = self.live_token()?;
        let node = self.node.as_ref();
        method(node, "updateMotionOwner")?
            .call2(node, &token.into(), &JSON::parse(&state.to_string()).ok()?)
            .ok()?
            .as_bool()
    }

    fn read(&self, name: &str) -> Option<Value> {
        let node = self.node.as_ref();
        json_value(method(node, name)?.call0(node).ok()?)
    }

    fn descriptor(&self) -> Option<Value> {
        if self.owner.borrow().is_some() && self.live_token().is_none() {
            // Lifecycle may already have retired this capability and made a
            // fresh unbound epoch available in the same readiness event.
            self.owner.borrow_mut().take();
        }
        json_value(
            method(self.node.as_ref(), "getMotionBinding")?
                .call0(self.node.as_ref())
                .ok()?,
        )
    }

    // Eligibility may already be false (e.g. document.hidden) while the old controller
    // still owns the action. Read its actual registration independently of the ready descriptor.
    fn controller_binding(&self) -> Option<Value> {
        let node = self.node.as_ref();
        let state = method(node, "getMotionSnapshot")?.call0(node).ok()?;
        json_value(Reflect::get(&state, &"binding".into()).ok()?)
    }

    fn apply(&self, name: &str, arg: &Value, expected_status: &str) -> Option<bool> {
        let target = self.node.as_ref();
        let token = self.live_token()?;
        let arg = JSON::parse(&arg.to_string()).ok()?;
        let reply = json_value(
            method(target, name)?
                .call2(target, &arg, &token.into())
                .ok()?,
        )?;
        match (reply["ok"].as_bool()?, reply["status"].as_str()?) {
            (true, status) if status == expected_status => Some(true),
            (false, "rejected") | (true, "duplicate") => Some(false),
            _ => None,
        }
    }

    fn select_profile(&self, profile: Profile) -> Option<()> {
        let node = self.node.as_ref();
        let token = self
            .live_token()
            .map(JsValue::from)
            .unwrap_or(JsValue::UNDEFINED);
        let reply = method(node, "setMotionProfile")?
            .call2(node, &profile.name().into(), &token)
            .ok()?;
        (reply.as_bool() == Some(true)).then_some(())
    }

    fn stop(&self, name: &str, reason: &str) {
        let Some(token) = self.live_token() else {
            return;
        };
        let target = self.node.as_ref();
        if let Some(f) = method(target, name) {
            let _ = f.call2(target, &reason.into(), &token.into());
        }
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        // Drop runs before the receipt listener's fields are released.
        self.release("unmounted");
    }
}

#[derive(Default)]
pub(super) struct MotionBridge {
    gate: Rc<RefCell<Gate>>,
    mounted: Option<Mounted>,
    published: Option<Value>,
}

impl MotionBridge {
    pub(super) fn attach(
        &mut self,
        host: Option<HtmlElement>,
        changed: Callback<String>,
        sink: &Callback<Value>,
    ) {
        if self.mounted.as_ref().map(|m| &m.node) == host.as_ref() {
            return;
        }
        self.invalidate("unmounted", sink);
        self.mounted = host.and_then(|node| Mounted::new(node, self.gate.clone(), changed));
    }

    fn descriptor(&self) -> Value {
        self.mounted
            .as_ref()
            .and_then(Mounted::descriptor)
            .unwrap_or_default()
    }

    pub(super) fn renderer_state(&self) -> Value {
        let diagnostics = self
            .mounted
            .as_ref()
            .and_then(|m| m.read("getRendererDiagnostics"));
        diagnostics
            .map(|v| json!({"state":v["state"],"reason":v["reason"]}))
            .unwrap_or_else(|| json!({"state":"loading","reason":null}))
    }

    pub(super) fn owner_state(&self) -> Value {
        self.mounted
            .as_ref()
            .and_then(|m| m.read("getMotionOwnerState"))
            .unwrap_or_default()
    }

    fn selected_descriptor(&self, identity: &Value, profile: Profile) -> Option<Value> {
        let mount = self.mounted.as_ref()?;
        let live = mount.descriptor()?;
        if live["rig_version"] == profile.name() {
            return Some(live);
        }
        let current = self.gate.borrow().candidate(&live, identity)?;
        if !self.gate.borrow().may_select_profile(&live, &current) {
            return None;
        }
        mount.select_profile(profile)?;
        let after = mount.descriptor()?;
        // Selection is synchronous but its event can retire or transfer the mount.
        // Re-read the real post-selection epoch; never manufacture a descriptor here.
        current.switched_to(&after, profile).then_some(after)
    }

    fn publish(&mut self, sink: &Callback<Value>) {
        let value = self
            .gate
            .borrow()
            .binding
            .as_ref()
            .map_or(Value::Null, Binding::value);
        if self.published.as_ref() != Some(&value) {
            self.published = Some(value.clone());
            sink.emit(json!({"kind":"binding","binding":value}));
        }
    }

    fn forget(&mut self, reason: &str) {
        let event = {
            let mut gate = self.gate.borrow_mut();
            gate.retire();
            gate.cancel(reason)
        };
        emit(event);
    }

    pub(super) fn refresh(
        &mut self,
        identity: Option<&Value>,
        profile: &str,
        reason: &str,
        sink: &Callback<Value>,
    ) {
        let live = identity
            .and_then(|id| self.selected_descriptor(id, Profile::parse(profile)?))
            .unwrap_or_default();
        let next = identity.and_then(|id| self.gate.borrow().candidate(&live, id));
        let current = self.gate.borrow().binding.clone();
        if next != current || current.as_ref().is_some_and(|b| !b.matches(&live)) {
            if let Some(mount) = &self.mounted {
                // A lost eligibility epoch must not leave an inaccessible capability
                // holding the element forever. A stale release is harmless.
                mount.release(reason);
            }
            self.forget(reason);
            // Releasing the previous capability rotates the actual epoch.
            let live = identity
                .and_then(|id| self.selected_descriptor(id, Profile::parse(profile)?))
                .unwrap_or_default();
            let next = identity.and_then(|id| self.gate.borrow().candidate(&live, id));
            if let (Some(binding), Some(mount)) = (next, &self.mounted) {
                let may_bind = self.gate.borrow().may_bind(&binding);
                if may_bind && mount.acquire(&binding) == Some(true) {
                    self.gate.borrow_mut().binding = Some(binding);
                }
            }
        }
        self.publish(sink);
    }

    fn stop(&self, method: &str, reason: &str) -> Option<Notification> {
        let event = self
            .gate
            .borrow()
            .request
            .as_ref()
            .map(|r| r.cancellation(reason));
        let was_bound = self.gate.borrow().binding.is_some();
        if was_bound {
            if let Some(mount) = &self.mounted {
                let actual = mount.controller_binding();
                let owned = actual.as_ref().is_some_and(|b| self.gate.borrow().owns(b));
                if owned {
                    // Keep the original request through synchronous terminal delivery. A
                    // queued barrier in an old component must never cancel a newer owner.
                    mount.stop(method, reason);
                }
            }
        }
        self.gate.borrow_mut().request = None;
        event
    }

    pub(super) fn invalidate(&mut self, reason: &str, sink: &Callback<Value>) {
        let event = self.stop("invalidateMotion", reason);
        if let Some(mount) = &self.mounted {
            mount.release(reason);
        }
        self.gate.borrow_mut().retire();
        emit(event);
        if self.mounted.is_some() {
            self.publish(sink);
        }
    }

    pub(super) fn expire(&self, now: f64) {
        let expired = self
            .gate
            .borrow()
            .request
            .as_ref()
            .is_some_and(|r| r.execution.is_none() && !r.within_budget(now));
        if expired {
            let event = self.gate.borrow_mut().cancel("request_timeout");
            emit(event);
        }
    }

    pub(super) fn command(&mut self, command: &Value, now: f64, sink: &Callback<Value>) {
        let result = match command["kind"].as_str() {
            Some("request") => {
                let live = self.descriptor();
                let event =
                    self.gate
                        .borrow_mut()
                        .begin(command, &live, now, new_request_id, sink.clone());
                event.and_then(|value| {
                    let captured = self.gate.borrow().request_owner().ok_or("owner_lost")?;
                    let capability = self.mounted.as_ref().and_then(Mounted::live_token);
                    let updated = self.mounted.as_ref().and_then(|mount| {
                        mount.update_owner(
                            &json!({"phase":"planning","request_id":value["request_id"]}),
                        )
                    });
                    let live = self.descriptor();
                    if updated != Some(true)
                        || capability.is_none()
                        || self.mounted.as_ref().and_then(Mounted::live_token) != capability
                        || !self.gate.borrow().owns_request(&captured, &live)
                    {
                        let cancel = self.gate.borrow_mut().cancel_owner(&captured, "owner_lost");
                        emit(cancel);
                        return Err("owner_lost");
                    }
                    sink.emit(value);
                    Ok(())
                })
            }
            Some("authorize") => {
                let grant = &command["grant"];
                let live = self.descriptor();
                let checked = self.gate.borrow_mut().authorize(grant, &live, now);
                match checked {
                    Err((reason, cancel)) => {
                        emit(cancel);
                        Err(reason)
                    }
                    Ok(()) => {
                        let captured = self.gate.borrow().request_owner();
                        let capability = self.mounted.as_ref().and_then(Mounted::live_token);
                        let updated = self.mounted.as_ref().and_then(|mount| {
                            mount.update_owner(
                                &json!({"phase":"claimed", "request_id":grant["request_id"],
                                "execution_id":grant["execution_id"]}),
                            )
                        });
                        let live = self.descriptor();
                        let still_owned = updated == Some(true)
                            && capability.is_some()
                            && self.mounted.as_ref().and_then(Mounted::live_token) == capability
                            && captured
                                .as_ref()
                                .is_some_and(|owner| self.gate.borrow().owns_request(owner, &live));
                        if !still_owned {
                            let cancel = captured.as_ref().and_then(|owner| {
                                self.gate.borrow_mut().cancel_owner(owner, "owner_lost")
                            });
                            emit(cancel);
                            Err("owner_lost")
                        } else {
                            let captured = captured.expect("checked live request");
                            match self
                                .mounted
                                .as_ref()
                                .and_then(|m| m.apply("executeMotion", grant, "accepted"))
                            {
                                Some(true) => Ok(()),
                                Some(false) => {
                                    let event = self
                                        .gate
                                        .borrow_mut()
                                        .cancel_owner(&captured, "renderer_rejected");
                                    emit(event);
                                    Err("renderer_rejected")
                                }
                                None => {
                                    // A synchronous callback may transfer the slot before the
                                    // method throws. Retire only the capability we entered with.
                                    if self.mounted.as_ref().and_then(Mounted::live_token)
                                        == capability
                                        && self.gate.borrow().request_owner().as_ref()
                                            == Some(&captured)
                                    {
                                        self.invalidate("renderer_error", sink);
                                    } else {
                                        let cancel = self
                                            .gate
                                            .borrow_mut()
                                            .cancel_owner(&captured, "owner_lost");
                                        emit(cancel);
                                    }
                                    Err("renderer_error")
                                }
                            }
                        }
                    }
                }
            }
            Some("state") => {
                let live = self.descriptor();
                let checked = self.gate.borrow().accepts_state(command, &live);
                if !checked {
                    Err("stale_binding")
                } else if self
                    .mounted
                    .as_ref()
                    .and_then(|m| m.update_owner(&command["state"]))
                    == Some(true)
                {
                    Ok(())
                } else {
                    Err("owner_lost")
                }
            }
            Some("cancel") => {
                let matches = self
                    .gate
                    .borrow()
                    .request
                    .as_ref()
                    .is_some_and(|r| command["request_id"] == r.id);
                if matches {
                    let event = self.stop("cancelMotion", "explicit_cancel");
                    emit(event);
                    Ok(())
                } else {
                    Err("unknown_request")
                }
            }
            Some("invalidate") => match command["reason"].as_str() {
                Some(reason @ ("stop" | "privacy" | "profile_changed")) => {
                    self.invalidate(reason, sink);
                    Ok(())
                }
                _ => Err("invalid_reason"),
            },
            _ => Err("unknown_command"),
        };
        if let Err(reason) = result {
            let id = token(
                command
                    .get("request_id")
                    .unwrap_or(&command["grant"]["request_id"]),
            );
            sink.emit(json!({"kind":"rejected","request_id":id,"reason":reason}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_three_joint_degrees_survive_rust_json_with_identical_ieee754_bits() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../frontend/tests/fixtures/b-v12-rig-coordinates.json"
        ))
        .unwrap();
        assert_eq!(fixture["version"], "b_v12_measured_rig_v1");
        let samples = fixture["samples"].as_array().unwrap();
        assert_eq!(samples.len(), 4);
        let mut checked = 0;
        for sample in samples {
            let coordinates = &sample["coordinates"];
            assert_eq!(coordinates["space"], "parent_local");
            assert_eq!(coordinates["euler_order"], "XYZ");
            assert_eq!(coordinates["wire_angle_unit"], "degree");
            let roundtrip: Value =
                serde_json::from_str(&serde_json::to_string(coordinates).unwrap()).unwrap();
            for (joint, axes) in sample["degree_bits"].as_object().unwrap() {
                for (axis, bits) in axes.as_object().unwrap() {
                    let expected = u64::from_str_radix(bits.as_str().unwrap(), 16).unwrap();
                    let original = coordinates["joints"][joint][axis]["degrees"]
                        .as_f64()
                        .unwrap();
                    let echoed = roundtrip["joints"][joint][axis]["degrees"]
                        .as_f64()
                        .unwrap();
                    assert_eq!(
                        original.to_bits(),
                        expected,
                        "{} {joint}.{axis}",
                        sample["scene"]
                    );
                    assert_eq!(echoed.to_bits(), expected, "JSON echo {joint}.{axis}");
                    assert!(original.is_finite());
                    if original == 0.0 {
                        assert_eq!(expected, 0, "Wire zero is canonical positive zero");
                    }
                    checked += 1;
                }
            }
            let elbow = format!("elbow_{}", sample["side"].as_str().unwrap());
            assert_eq!(
                coordinates["joints"][&elbow]["bend"]["degrees"]
                    .as_f64()
                    .unwrap()
                    .to_bits(),
                2.0053522829578814_f64.to_bits()
            );
        }
        assert_eq!(checked, 24);
    }

    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../frontend/tests/fixtures/b-renderer-wave-v1.json"
        ))
        .unwrap()
    }

    fn upper_fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../frontend/tests/fixtures/b-renderer-upper-body-v2.json"
        ))
        .unwrap()
    }

    fn gate_with(live: &Value) -> Gate {
        Gate {
            binding: Binding::candidate(live, &live["identity"]),
            ..Gate::default()
        }
    }

    #[test]
    fn registration_and_stop_require_ownership_of_the_exact_controller_tuple() {
        let live = fixture()["binding"].clone();
        let identity = &live["identity"];
        let unowned = Gate::default();
        let mut free = live.clone();
        free["identity"] = Value::Null;
        assert!(unowned.candidate(&free, identity).is_some());
        assert!(unowned.candidate(&live, identity).is_none());
        assert!(!unowned.owns(&live));

        let owner = gate_with(&live);
        assert!(owner.candidate(&live, identity).is_some());
        // Visibility can suppress the public mount before the controller is interrupted.
        let hidden_snapshot = json!({"mount":null, "binding":live});
        assert!(!owner.owns(&hidden_snapshot["mount"]));
        assert!(owner.owns(&hidden_snapshot["binding"]));
        let mut next_session = identity.clone();
        next_session["session_id"] = json!("other-session-same-learner");
        for (field, value) in [
            ("renderer_instance_id", json!("new-mount")),
            ("execution_epoch", json!(2)),
            ("identity", next_session),
        ] {
            let mut newer = live.clone();
            newer[field] = value;
            assert!(!owner.owns(&newer));
            assert!(owner.candidate(&newer, &newer["identity"]).is_none());
        }
    }

    fn intent(id: u64, live: &Value) -> Value {
        json!({"kind":"request","intent_id":id,"binding":live})
    }

    fn capture_plan(live: &Value, requested: Option<&Value>, plan: &Value) -> (Gate, Value) {
        let mut gate = gate_with(live);
        let mut command = intent(1, live);
        if let Some(action) = requested {
            command["action"] = action.clone();
        }
        let mut grant = fixture()["authorization"].clone();
        for (field, value) in live.as_object().unwrap() {
            grant[field] = value.clone();
        }
        grant["plan"] = plan.clone();
        grant["request_id"] = plan["plan_id"].clone();
        grant["deadline_ms"] = json!(11_000);
        let event = gate
            .begin(
                &command,
                live,
                0.0,
                || Some(plan["plan_id"].as_str().unwrap().into()),
                Callback::default(),
            )
            .unwrap();
        assert_eq!(
            event["action"],
            requested.cloned().unwrap_or_else(|| json!("wave"))
        );
        (gate, grant)
    }

    #[test]
    fn upper_profile_authorizes_each_shared_named_and_single_arm_example() {
        let upper = upper_fixture();
        let live = &upper["binding"];
        for plan in upper["plans"].as_array().unwrap() {
            let (mut gate, grant) = capture_plan(live, Some(&plan["action"]), plan);
            assert!(
                gate.authorize(&grant, live, 1.0).is_ok(),
                "{}",
                plan["plan_id"]
            );
            let started = receipt(&grant, "started", 1);
            let mut other = started.clone();
            other["rig_version"] = json!(DEFAULT_PROFILE);
            assert!(gate.receipt(other).is_none());
            assert_eq!(gate.receipt(started.clone()).unwrap().1["receipt"], started);
        }
        let wave = fixture()["authorization"]["plan"].clone();
        let (mut gate, grant) = capture_plan(live, None, &wave);
        assert!(gate.authorize(&grant, live, 1.0).is_ok());
    }

    #[test]
    fn named_duration_limits_follow_the_captured_rig() {
        let upper = upper_fixture();
        let live = &upper["binding"];
        let proposal: Value = serde_json::from_str(include_str!(
            "../../../frontend/tests/fixtures/b-c1-proposal-upper-v2.json"
        ))
        .unwrap();
        let accepts = |rig: &Value, plan: &Value| {
            let (mut gate, grant) = capture_plan(rig, Some(&plan["action"]), plan);
            gate.authorize(&grant, rig, 1.0).is_ok()
        };
        for original in proposal["named_plans"].as_array().unwrap() {
            assert!(accepts(live, original));
            for (duration, valid) in [
                (99, false),
                (100, true),
                (1199, true),
                (10_000, true),
                (10_001, false),
            ] {
                let mut plan = original.clone();
                plan["duration_ms"] = json!(duration);
                assert_eq!(
                    accepts(live, &plan),
                    valid,
                    "{} at {duration}",
                    plan["action"]
                );
            }
        }
        let wave = fixture();
        let mut plan = wave["authorization"]["plan"].clone();
        for (duration, valid) in [(100, false), (1199, false), (1200, true), (10_000, true)] {
            plan["duration_ms"] = json!(duration);
            assert_eq!(
                accepts(&wave["binding"], &plan),
                valid,
                "default wave at {duration}"
            );
        }
    }

    #[test]
    fn default_profile_and_captured_action_prevent_widening_a_wave_request() {
        let wave = fixture()["binding"].clone();
        for (index, action) in [json!("nod"), Value::Null, json!("walk")]
            .into_iter()
            .enumerate()
        {
            let mut gate = gate_with(&wave);
            let mut command = intent(index as u64 + 1, &wave);
            command["action"] = action;
            assert_eq!(
                gate.begin(
                    &command,
                    &wave,
                    0.0,
                    || Some("wave".into()),
                    Callback::default()
                ),
                Err("unsupported_action")
            );
            assert!(gate.request.is_none());
        }
        let upper = upper_fixture();
        let live = &upper["binding"];
        let nod = &upper["plans"][1];
        for expected in [None, Some(&Value::Null), Some(&json!("listen"))] {
            let (mut gate, grant) = capture_plan(live, expected, nod);
            assert_eq!(
                gate.authorize(&grant, live, 1.0).unwrap_err().0,
                "unsupported_plan"
            );
        }
        let mut command = intent(1, live);
        command["action"] = json!({"name":"wave"});
        assert_eq!(
            gate_with(live).begin(
                &command,
                live,
                0.0,
                || Some("wrong".into()),
                Callback::default()
            ),
            Err("unsupported_action")
        );
    }

    #[test]
    fn single_arm_limits_apply_to_each_axis_across_sparse_frames() {
        let upper = upper_fixture();
        let live = &upper["binding"];
        let mut plan = upper["plans"][4].clone();
        let frames = json!([
            {"at_ms":0,"joints":{"shoulder_left":{"lift":0}}},
            {"at_ms":100,"joints":{"wrist_left":{"pitch":0}}},
            {"at_ms":250,"joints":{"shoulder_left":{"lift":30}}}
        ]);
        plan["keyframes"] = frames.clone();
        let accepted = |value: &Value| {
            let (mut gate, grant) = capture_plan(live, Some(&Value::Null), value);
            gate.authorize(&grant, live, 1.0).is_ok()
        };
        assert!(accepted(&plan)); // 30 degrees over 250 ms is exactly the static limit.
        for (path, bad) in [
            ("/keyframes/2/joints/shoulder_left/lift", json!(30.001)),
            ("/keyframes/1/joints", json!({"wrist_right":{"pitch":0}})),
            ("/keyframes/1/joints", json!({"neck_left":{"pitch":0}})),
            ("/keyframes/1/joints", json!({"wrist_left":{"roll":0}})),
            ("/keyframes/1/joints", json!({"elbow_left":{"bend":-1}})),
            ("/keyframes/1/joints", json!({"wrist_left":{"yaw":36}})),
            ("/keyframes/1/joints", json!({"wrist_left":{"pitch":null}})),
            ("/keyframes/1/joints", json!({"shoulder_left":{}})),
            ("/keyframes/1/joints", json!({})),
            ("/keyframes/1/at_ms", json!(0)),
            ("/keyframes/1/at_ms", json!(1.25)),
            ("/keyframes/2/at_ms", json!(1501)),
            ("/keyframes", json!([])),
            (
                "/keyframes/1",
                json!({"at_ms":100,"joints":{"wrist_left":{"pitch":0}},"unknown":1}),
            ),
            ("/duration_ms", json!(99)),
            ("/duration_ms", json!(10_001)),
            ("/root_motion", json!({"kind":"walk_to","target":[0,0]})),
        ] {
            let mut invalid = plan.clone();
            *invalid.pointer_mut(path).unwrap() = bad;
            assert!(!accepted(&invalid), "{path}");
        }
        plan["keyframes"] = json!((0..17)
            .map(|at| json!({"at_ms":at,"joints":{"wrist_left":{"pitch":0}}}))
            .collect::<Vec<_>>());
        assert!(!accepted(&plan));
        let full = json!({"shoulder_left":{"lift":0,"swing":0,"twist":0},"elbow_left":{"bend":0},"wrist_left":{"pitch":0,"yaw":0}});
        plan["keyframes"] = json!((0..8)
            .map(|at| json!({"at_ms":at,"joints":full}))
            .collect::<Vec<_>>());
        assert!(accepted(&plan)); // 48 scalar targets.
        plan["keyframes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"at_ms":8,"joints":{"wrist_left":{"pitch":0}}}));
        assert!(!accepted(&plan));
    }

    #[test]
    fn profile_switch_requires_a_free_renderer_and_a_fresh_epoch_and_rejects_a_late_grant() {
        let wave = fixture()["binding"].clone();
        let upper = upper_fixture();
        let first = gate_with(&wave).binding.unwrap();
        let mut free = wave.clone();
        free["identity"] = Value::Null;
        let mut gate = gate_with(&wave);
        assert!(!gate.may_select_profile(&wave, &first));
        assert!(Gate::default().may_select_profile(&free, &first));
        gate.retire();
        assert!(!gate.may_select_profile(&free, &first));
        let mut switched = wave.clone();
        switched["rig_version"] = json!(UPPER_BODY_PROFILE);
        assert!(!first.switched_to(&switched, Profile::UpperBody));
        switched["execution_epoch"] = json!(2);
        assert!(first.switched_to(&switched, Profile::UpperBody));
        assert!(Profile::parse("lite_motion_v1").is_none());
        let (mut gate, grant) = capture_plan(&switched, Some(&json!("nod")), &upper["plans"][1]);
        let mut next = wave;
        next["execution_epoch"] = json!(3);
        assert_eq!(
            gate.authorize(&grant, &next, 1.0).unwrap_err().0,
            "stale_binding"
        );
        assert!(gate.request.is_none());
    }

    fn captured(sink: Callback<Value>) -> (Gate, Value, Value) {
        let example = fixture();
        let live = example["binding"].clone();
        let grant = example["authorization"].clone();
        let mut gate = gate_with(&live);
        let id = grant["request_id"].as_str().unwrap().to_owned();
        let request = gate
            .begin(&intent(1, &live), &live, 1000.0, || Some(id), sink)
            .unwrap();
        assert_eq!(
            request,
            json!({"kind":"request", "intent_id":1, "binding":live,
            "request_id":grant["request_id"], "captured_at_ms":1000.0,"action":"wave"})
        );
        (gate, live, grant)
    }

    fn receipt(grant: &Value, status: &str, seq: u64) -> Value {
        json!({"bridge_version":VERSION,"identity":grant["identity"],
            "renderer_instance_id":grant["renderer_instance_id"],"execution_epoch":grant["execution_epoch"],
            "rig_version":grant["rig_version"],"source":"browser_renderer","request_id":grant["request_id"],
            "execution_id":grant["execution_id"],"receipt_seq":seq,"status":status,
            "elapsed_ms":if status == "completed" {1200.0} else {1000.0/120.0},"reason":Value::Null})
    }

    #[test]
    fn current_renderer_must_supply_the_mount_epoch_and_actual_rig() {
        let live = fixture()["binding"].clone();
        let id = &live["identity"];
        let make = |field: &str, value: Value| {
            let mut descriptor = live.clone();
            descriptor[field] = value;
            Binding::candidate(&descriptor, id)
        };
        assert_eq!(make("identity", Value::Null).unwrap().value(), live);
        assert!(make("rig_version", json!("lite_motion_v1")).is_none());
        assert!(make("renderer_instance_id", json!("")).is_none());
        assert!(make("execution_epoch", json!(MAX_SAFE_INTEGER)).is_some());
        for value in [
            json!(-1),
            json!(MAX_SAFE_INTEGER + 1),
            json!(1.5),
            json!("1"),
        ] {
            assert!(make("execution_epoch", value).is_none());
        }
        let mut wrong = id.clone();
        wrong["session_id"] = json!("same-learner-other-session");
        assert!(make("identity", wrong).is_none());
        assert!(Binding::candidate(&Value::Null, id).is_none());
    }

    #[test]
    fn identity_requires_all_five_fields_and_exactly_representable_counters() {
        let id = fixture()["binding"]["identity"].clone();
        for field in [
            "namespace",
            "learner_id",
            "learner_epoch",
            "session_id",
            "generation",
        ] {
            let mut missing = id.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(!valid_identity(&missing), "{field}");
        }
        for (field, value) in [
            ("namespace", json!("other")),
            ("session_id", json!("")),
            ("learner_id", json!("a\u{85}b")),
            ("learner_id", json!("宇".repeat(43))),
            ("learner_epoch", json!("4")),
            ("generation", json!(MAX_SAFE_INTEGER + 1)),
            ("extra", json!(1)),
        ] {
            let mut malformed = id.clone();
            malformed[field] = value;
            assert!(!valid_identity(&malformed), "{field}");
        }
    }

    #[test]
    fn intent_echo_and_monotonic_number_survive_lifecycle_changes() {
        let (mut gate, old, grant) = captured(Callback::default());
        assert_eq!(gate.cancel("profile_changed").unwrap().1["binding"], old);
        gate.retire();
        let old_binding = Binding::candidate(&old, &old["identity"]).unwrap();
        assert!(!gate.may_bind(&old_binding));
        let mut live = old.clone();
        live["execution_epoch"] = json!(2);
        live["identity"]["session_id"] = json!("same-learner-new-session");
        live["identity"]["generation"] = json!(2);
        let new_binding = Binding::candidate(&live, &live["identity"]).unwrap();
        assert!(gate.may_bind(&new_binding));
        gate.binding = Some(new_binding);
        let begin = |g: &mut Gate, c: Value| {
            g.begin(
                &c,
                &live,
                1001.0,
                || Some("fresh-wave".into()),
                Callback::default(),
            )
        };
        assert_eq!(begin(&mut gate, intent(1, &live)), Err("old_intent"));
        assert_eq!(begin(&mut gate, intent(2, &old)), Err("stale_binding"));
        assert_eq!(
            begin(&mut gate, json!({"intent_id":3})),
            Err("stale_binding")
        );
        assert_eq!(begin(&mut gate, intent(3, &live)), Err("old_intent"));
        assert_eq!(
            begin(&mut gate, intent(MAX_SAFE_INTEGER + 1, &live)),
            Err("invalid_intent")
        );
        assert_eq!(
            begin(&mut gate, intent(4, &live)).unwrap()["request_id"],
            "fresh-wave"
        );
        assert_eq!(
            gate.authorize(&grant, &live, 1005.0).unwrap_err().0,
            "unknown_request"
        );
        assert_eq!(gate.request.unwrap().id, "fresh-wave");
    }

    #[test]
    fn a_candidate_or_out_of_scope_grant_cannot_raise_the_arm() {
        for (path, replacement) in [
            ("/status", json!("planned_only")),
            ("/bridge_version", json!("other")),
            ("/identity/generation", json!(0)),
            ("/identity/session_id", json!("previous")),
            ("/execution_epoch", json!(0)),
            ("/renderer_instance_id", json!("other-mount")),
            ("/rig_version", json!("lite_motion_v1")),
            ("/source", json!("ai")),
            ("/plan/plan_id", json!("unrelated")),
            ("/plan/action", json!("nod")),
            ("/plan/root_motion", json!({"kind":"stay","target":[0,0]})),
            ("/plan/root_motion/kind", json!("walk_to")),
            ("/plan/keyframes", json!([{"at_ms":0}])),
            ("/plan/duration_ms", json!(1199)),
            ("/plan/duration_ms", json!(10001)),
            ("/deadline_ms", json!(MAX_SAFE_INTEGER + 1)),
        ] {
            let (mut gate, live, original) = captured(Callback::default());
            let mut grant = original.clone();
            *grant.pointer_mut(path).unwrap() = replacement;
            assert!(gate.authorize(&grant, &live, 1010.0).is_err(), "{path}");
            assert!(gate.request.is_none(), "{path}");
            assert_eq!(
                gate.authorize(&original, &live, 1011.0).unwrap_err().0,
                "unknown_request"
            );
        }
    }

    #[test]
    fn claim_rechecks_live_mount_the_full_lease_and_original_ninety_second_budget() {
        for remaining in [0.0, 1199.99] {
            let (mut gate, live, mut grant) = captured(Callback::default());
            grant["deadline_ms"] = json!(2000.0 + remaining);
            assert_eq!(
                gate.authorize(&grant, &live, 2000.0).unwrap_err().0,
                "lease_too_short"
            );
        }
        let (mut gate, live, mut grant) = captured(Callback::default());
        grant["deadline_ms"] = json!(90_500.0 + 1200.0);
        assert!(gate.authorize(&grant, &live, 90_500.0).is_ok()); // 89.5 s after the click
        for now in [999.0, 91_000.0, f64::NAN] {
            let (mut gate, live, mut grant) = captured(Callback::default());
            grant["deadline_ms"] = json!(100_000.0);
            assert_eq!(
                gate.authorize(&grant, &live, now).unwrap_err().0,
                "request_timeout"
            );
        }
        let (mut gate, mut actual, grant) = captured(Callback::default());
        actual["renderer_instance_id"] = json!("reconnected-actual-node");
        assert_eq!(
            gate.authorize(&grant, &actual, 1010.0).unwrap_err().0,
            "stale_binding"
        );
    }

    #[test]
    fn forward_only_the_actual_ordered_receipts_for_the_captured_execution() {
        let (mut gate, live, grant) = captured(Callback::default());
        let started = receipt(&grant, "started", 1);
        let completed = receipt(&grant, "completed", 2);
        assert!(gate.receipt(started.clone()).is_none());
        assert!(gate.authorize(&grant, &live, 1010.0).is_ok());
        assert_eq!(
            gate.authorize(&grant, &live, 1011.0).unwrap_err().0,
            "duplicate_grant"
        );
        assert!(gate.receipt(completed.clone()).is_none());
        for (field, value) in [
            ("execution_id", json!("other")),
            ("execution_epoch", json!(0)),
            ("request_id", json!("other")),
            ("source", json!("local_greet")),
            ("receipt_seq", json!(2)),
            ("elapsed_ms", json!(0)),
            ("reason", json!("wrong")),
            ("unexpected", json!("untrusted")),
        ] {
            let mut wrong = started.clone();
            wrong[field] = value;
            assert!(gate.receipt(wrong).is_none());
        }
        assert_eq!(
            gate.receipt(started.clone()).unwrap().1,
            json!({"kind":"receipt","receipt":started})
        );
        assert!(gate.receipt(started).is_none());
        let mut regressive = receipt(&grant, "interrupted", 2);
        regressive["reason"] = json!("offscreen");
        regressive["elapsed_ms"] = json!(0);
        assert!(gate.receipt(regressive).is_none());
        let mut early = completed.clone();
        early["elapsed_ms"] = json!(1100);
        assert!(gate.receipt(early).is_none());
        assert_eq!(
            gate.receipt(completed.clone()).unwrap().1,
            json!({"kind":"receipt","receipt":completed})
        );
        assert!(gate.receipt(completed).is_none());
        assert!(gate.request.is_none());
    }

    #[test]
    fn an_interruption_before_first_paint_has_only_its_actual_terminal() {
        let (mut gate, live, grant) = captured(Callback::default());
        assert!(gate.authorize(&grant, &live, 1001.0).is_ok());
        let mut interrupted = receipt(&grant, "interrupted", 1);
        interrupted["reason"] = json!("unmounted");
        interrupted["elapsed_ms"] = json!(0);
        assert_eq!(
            gate.receipt(interrupted.clone()).unwrap().1["receipt"],
            interrupted
        );
        assert!(gate.receipt(receipt(&grant, "completed", 2)).is_none());
        assert!(gate.request.is_none());
    }

    #[test]
    fn owner_confirmation_requires_the_actual_terminal_and_cannot_overwrite_a_new_request() {
        let (mut gate, live, grant) = captured(Callback::default());
        let confirmed = json!({"kind":"state","binding":live,
            "state":{"phase":"terminal","request_id":grant["request_id"],
                "execution_id":grant["execution_id"],"outcome":"completed","reason":null}});
        let ready = json!({"kind":"state","binding":live,"state":{"phase":"ready"}});
        assert!(!gate.accepts_state(&confirmed, &live));
        assert!(!gate.accepts_state(&ready, &live));
        assert!(gate.authorize(&grant, &live, 1001.0).is_ok());
        assert!(gate.receipt(receipt(&grant, "started", 1)).is_some());
        assert!(!gate.accepts_state(&confirmed, &live));
        assert!(gate.receipt(receipt(&grant, "completed", 2)).is_some());
        assert!(gate.accepts_state(&confirmed, &live));
        assert!(!gate.accepts_state(&ready, &live));
        let mut forged = confirmed.clone();
        forged["state"]["execution_id"] = json!("another-execution");
        assert!(!gate.accepts_state(&forged, &live));
        forged = confirmed.clone();
        forged["state"]["outcome"] = json!("interrupted");
        assert!(!gate.accepts_state(&forged, &live));
        let next = intent(2, &live);
        assert!(gate
            .begin(
                &next,
                &live,
                2400.0,
                || Some("next-request".into()),
                Callback::default()
            )
            .is_ok());
        assert!(!gate.accepts_state(&confirmed, &live));
    }

    #[test]
    fn reentrant_state_callbacks_must_leave_the_captured_request_and_execution_owned() {
        let (mut gate, live, grant) = captured(Callback::default());
        let planning = gate.request_owner().unwrap();
        assert!(gate.owns_request(&planning, &live));
        assert!(!gate.owns_request(&planning, &Value::Null));
        assert!(gate.authorize(&grant, &live, 1001.0).is_ok());
        let claimed = gate.request_owner().unwrap();
        assert!(!gate.owns_request(&planning, &live));
        assert!(gate.cancel_owner(&planning, "old_planning").is_none());
        assert!(gate.owns_request(&claimed, &live));

        // A synchronous claimed listener can retire the element and mount a
        // successor. The returning old call must neither execute nor cancel it.
        assert!(gate.cancel_owner(&claimed, "unmounted").is_some());
        gate.retire();
        let mut next = live.clone();
        next["execution_epoch"] = json!(live["execution_epoch"].as_u64().unwrap() + 1);
        gate.binding = Binding::candidate(&next, &next["identity"]);
        assert!(gate
            .begin(
                &intent(2, &next),
                &next,
                1002.0,
                || Some("successor-request".into()),
                Callback::default()
            )
            .is_ok());
        let successor = gate.request_owner().unwrap();
        assert!(!gate.owns_request(&claimed, &next));
        assert!(gate.cancel_owner(&claimed, "renderer_error").is_none());
        assert!(gate.owns_request(&successor, &next));
        assert!(gate.cancel_owner(&successor, "explicit_cancel").is_some());
        assert!(gate.cancel_owner(&successor, "duplicate").is_none());
    }

    #[test]
    fn cancellation_and_timeout_target_the_original_callback_without_a_success_receipt() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let received = events.clone();
        let (gate, live, grant) = captured(Callback::from(move |v| received.borrow_mut().push(v)));
        let mut bridge = MotionBridge {
            gate: Rc::new(RefCell::new(gate)),
            ..Default::default()
        };
        bridge.command(
            &json!({"kind":"cancel","request_id":"already-retired"}),
            1002.0,
            &Callback::default(),
        );
        assert!(bridge.gate.borrow().request.is_some());
        bridge.expire(90_999.99);
        assert!(events.borrow().is_empty());
        bridge.expire(91_000.0);
        bridge.invalidate("unmounted", &Callback::default());
        assert_eq!(
            events.borrow().as_slice(),
            &[json!({"kind":"cancel","request_id":grant["request_id"],
            "binding":live,"reason":"request_timeout"})]
        );
        assert!(bridge
            .gate
            .borrow_mut()
            .authorize(&grant, &live, 91_001.0)
            .is_err());
    }
}
