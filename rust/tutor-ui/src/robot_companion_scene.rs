//! Product container for the one renderer owned by the formal B scene element.
use crate::{
    api,
    scene_evidence::{Check, EvidenceScope, Outcome, SceneDisplay, SceneEvidence, SceneHold},
    scene_proposal::{self, Choice, Review},
    scene_workflow::{self, ReadRequest, SceneBlock, TaskRef},
};
use gloo_timers::callback::Interval;
use js_sys::{Function, Reflect, JSON};
use serde_json::Value;
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{Event, EventTarget, HtmlElement};
use yew::prelude::*;

#[derive(Properties, PartialEq)]
pub struct SceneProps {
    pub identity: Value,
    pub activity_id: String,
    pub ui_language: String,
    pub blocked: bool,
    pub on_close: Callback<()>,
    #[prop_or_default]
    pub block_reason: Option<SceneBlock>,
    #[prop_or_default]
    pub scene_capability: Value,
    #[prop_or_default]
    pub teaching_proposal: Value,
    #[prop_or_default]
    pub teaching_request_id: Option<String>,
    #[prop_or_default]
    pub teaching_input_source: Value,
    #[prop_or_default]
    pub prepare_request: Option<String>,
    #[prop_or_default]
    pub on_ask: Option<Callback<()>>,
    #[prop_or_default]
    pub on_voice: Option<Callback<()>>,
}

fn field(value: &JsValue, name: &str) -> Option<JsValue> {
    let result = Reflect::get(value, &name.into()).ok()?;
    (!result.is_null() && !result.is_undefined()).then_some(result)
}

fn json(value: &JsValue) -> Option<Value> {
    // Only serialize a Core response or a small plain DTO. The renderer and active
    // controller contain cyclic state and private tokens and must never be copied.
    serde_json::from_str(&JSON::stringify(value).ok()?.as_string()?).ok()
}

fn method(value: &JsValue, name: &str) -> Option<Function> {
    field(value, name)?.dyn_into().ok()
}

fn retained_task(element: &HtmlElement, identity: &Value, activity_id: &str) -> Option<TaskRef> {
    let activity = field(element, "activity")?;
    let run = field(&activity, "active").or_else(|| field(&activity, "lastStop"))?;
    // B sets this flag after bind/observe, immediately before the first create can leave.
    if field(&run, "mayHaveTask")?.as_bool() != Some(true) {
        return None;
    }
    TaskRef::from_parts(
        &json(&field(&run, "owner")?)?,
        &Value::String(field(&run, "id")?.as_string()?),
        identity,
        activity_id,
    )
}

fn evidence_object(element: &HtmlElement) -> Option<JsValue> {
    field(&field(element, "state")?, "evidence")
}

fn terminal_reference(element: &HtmlElement, view: &Value, props: &SceneProps) -> Option<TaskRef> {
    let room = field(&field(element, "activity")?, "runtimeId")?.as_string()?;
    let ticket = TaskRef::from_view(view, &props.identity, &props.activity_id)?;
    (ticket.owner["backend"]["instance_id"] == room).then_some(ticket)
}

/// Read the registration of this element. B sets its cached connection only after Core bind.
fn bound_read_owner(
    element: &HtmlElement,
    props: &SceneProps,
    original: &TaskRef,
) -> Option<Value> {
    let activity = field(element, "activity")?;
    let room = field(&activity, "runtimeId")?.as_string()?;
    let validated = |owner: &Value| {
        if owner["backend"]["instance_id"] != room {
            return None;
        }
        TaskRef::from_parts(
            owner,
            &Value::String(original.task_id.clone()),
            &props.identity,
            &props.activity_id,
        )
        .map(|task| task.owner)
    };
    if let Some(owner) = field(&activity, "connection")
        .and_then(|connection| json(&connection))
        .and_then(|owner| validated(&owner))
    {
        return Some(owner);
    }
    if let Some(task) = retained_task(element, &props.identity, &props.activity_id) {
        if let Some(owner) = validated(&task.owner) {
            return Some(owner);
        }
    }
    if let Some(task) = evidence_object(element)
        .and_then(|v| json(&v))
        .and_then(|v| terminal_reference(element, &v, props))
    {
        return Some(task.owner);
    }
    let exposed = json(&method(element, "getSceneReadOwner")?.call0(element).ok()?)?;
    if exposed["schema_version"] != scene_proposal::BRIDGE_VERSION {
        return None;
    }
    validated(&exposed["owner"])
}

fn clock() -> f64 {
    crate::preview_browser::now()
}

fn live_context(element: &HtmlElement, props: &SceneProps) -> Option<Value> {
    if !scene_proposal::advertised(&props.scene_capability)
        || props.teaching_proposal.is_null()
        || method(element, "acceptTeachingSceneProposal").is_none()
    {
        return None;
    }
    json(
        &method(element, "getTeachingSceneContext")?
            .call0(element)
            .ok()?,
    )
}

fn legal_review(props: &SceneProps, context: &Value) -> Review {
    scene_proposal::review(
        &props.teaching_proposal,
        &props.scene_capability,
        context,
        &scene_proposal::TeachingActivity {
            identity: &props.identity,
            activity: &props.activity_id,
            confirmed_request: props.teaching_request_id.as_deref(),
            source: &props.teaching_input_source,
        },
        js_sys::Date::now() as u64,
    )
}

/// The page may navigate between two polls or reload while create is awaiting its reply.
/// Capture only the exact recovery reference before the B element retires.
struct Capture {
    target: EventTarget,
    name: &'static str,
    callback: Closure<dyn FnMut(Event)>,
}

impl Capture {
    fn new(
        target: EventTarget,
        name: &'static str,
        element: HtmlElement,
        identity: Value,
        activity: String,
    ) -> Option<Self> {
        let callback = Closure::<dyn FnMut(Event)>::new(move |_| {
            if let Some(task) = retained_task(&element, &identity, &activity) {
                scene_workflow::remember_task(&task);
            }
        });
        target
            .add_event_listener_with_callback_and_bool(
                name,
                callback.as_ref().unchecked_ref(),
                true,
            )
            .ok()?;
        Some(Self {
            target,
            name,
            callback,
        })
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.target.remove_event_listener_with_callback_and_bool(
            self.name,
            self.callback.as_ref().unchecked_ref(),
            true,
        );
    }
}

/// Observe exactly the attributes B publishes. Delivery is a DOM microtask, before the next
/// user click or key activation. The slower timer is for expiring leases and proposal clocks.
struct PhaseObserver {
    observer: JsValue,
    _callback: Closure<dyn FnMut()>,
}

impl PhaseObserver {
    fn new(node: &HtmlElement, changed: Callback<()>) -> Option<Self> {
        let callback = Closure::<dyn FnMut()>::new(move || changed.emit(()));
        let constructor = method(&js_sys::global(), "MutationObserver")?;
        let observer =
            Reflect::construct(&constructor, &js_sys::Array::of1(callback.as_ref())).ok()?;
        let config=JSON::parse(r#"{"attributes":true,"attributeFilter":["data-scene-phase","data-completed-steps","data-scene-reason"]}"#).ok()?;
        method(&observer, "observe")?
            .call2(&observer, node, &config)
            .ok()?;
        Some(Self {
            observer,
            _callback: callback,
        })
    }
}

impl Drop for PhaseObserver {
    fn drop(&mut self) {
        if let Some(stop) = method(&self.observer, "disconnect") {
            let _ = stop.call0(&self.observer);
        }
    }
}

pub enum Msg {
    Ask,
    Prepared(Value, String, Option<String>, bool),
    Sample,
    Check,
    Checked(u64, TaskRef, ReadRequest, api::ApiResult),
    ChooseNew,
    KeyboardStop,
    Decide(Value, Choice),
    DecisionRecorded(Value, Choice, api::ApiResult),
}

pub struct CompanionScene {
    node: NodeRef,
    phase: Option<String>,
    bridge_wait: bool,
    last_evidence: Option<JsValue>,
    ticket: Option<TaskRef>,
    display: SceneDisplay,
    recovering: bool,
    hold: SceneHold,
    holding: bool,
    focus_after_action: Option<&'static str>,
    storage_failed: bool,
    review: Review,
    choice: Option<Choice>,
    reviewed_request: Option<String>,
    preparing: bool,
    prepared_request: Option<String>,
    prepare_failed: bool,
    captures: Vec<Capture>,
    observer: Option<PhaseObserver>,
    _sample: Interval,
}

impl CompanionScene {
    fn prepare(&mut self, ctx: &Context<Self>, request: Option<String>) -> bool {
        let props=ctx.props();
        if self.preparing || self.recovering || self.holding || self.bridge_wait
            || !scene_proposal::advertised(&props.scene_capability)
            || (props.blocked && !(request.is_some() && props.block_reason==Some(SceneBlock::Busy))) {
            return false;
        }
        let Some(node)=self.node.cast::<HtmlElement>() else {return false;};
        // changed() may queue a sample before Yew has applied the attributes.
        // Mark this request attempted only after B sees the same owner and gate.
        if node.get_attribute("identity").as_deref() != Some(props.identity.to_string().as_str())
            || node.get_attribute("activity-id").as_deref() != Some(props.activity_id.as_str())
            || (node.get_attribute("blocked").as_deref() == Some("true")
                && (request.is_none() || node.get_attribute("teaching-preparation").as_deref() != Some("true"))) {
            return false;
        }
        let Some(prepare)=method(&node,"prepareTeachingScene") else {return false;};
        let Ok(promise)=prepare.call0(&node).and_then(|v|v.dyn_into::<js_sys::Promise>()) else {return false;};
        self.preparing=true;
        self.prepare_failed=false;
        self.prepared_request=request.clone();
        let identity=props.identity.clone();
        let activity=props.activity_id.clone();
        ctx.link().send_future(async move {
            let ok=wasm_bindgen_futures::JsFuture::from(promise).await.is_ok();
            Msg::Prepared(identity,activity,request,ok)
        });
        true
    }
    fn restore_action_focus(&self, preferred: &str) {
        let Some(node) = self.node.cast::<HtmlElement>() else {
            return;
        };
        let Some(document) = node.owner_document() else {
            return;
        };
        if document.hidden()
            || document.active_element().is_some_and(|active| {
                !matches!(active.tag_name().as_str(), "BODY" | "HTML")
                    && !(node.contains(Some(&active))
                        && active.has_attribute("data-scene-stop")
                        && active.has_attribute("hidden"))
            })
        {
            // A user who already moved to another control keeps that focus.
            return;
        }
        let Some(section) = node.parent_element() else {
            return;
        };
        // A repeated Enter after Stop must not activate Start or navigate away.
        let control = section
            .query_selector(preferred)
            .ok()
            .flatten()
            .or_else(|| {
                node.query_selector("[data-scene-layout]:enabled")
                    .ok()
                    .flatten()
            })
            .unwrap_or(section);
        if let Ok(control) = control.dyn_into::<HtmlElement>() {
            let _ = control.focus();
        }
    }

    fn attach(&mut self, ctx: &Context<Self>) {
        self.captures.clear();
        let Some(node) = self.node.cast::<HtmlElement>() else {
            return;
        };
        let Some(window) = web_sys::window() else {
            return;
        };
        let props = ctx.props();
        self.observer = PhaseObserver::new(&node, ctx.link().callback(|_| Msg::Sample));
        if let Some(doc) = window.document() {
            self.captures.extend(Capture::new(
                doc.into(),
                "click",
                node.clone(),
                props.identity.clone(),
                props.activity_id.clone(),
            ));
        }
        self.captures.extend(Capture::new(
            window.clone().into(),
            "hashchange",
            node.clone(),
            props.identity.clone(),
            props.activity_id.clone(),
        ));
        self.captures.extend(Capture::new(
            window.into(),
            "pagehide",
            node,
            props.identity.clone(),
            props.activity_id.clone(),
        ));
    }

    fn remember(&mut self, task: TaskRef) -> bool {
        if self.ticket.as_ref() == Some(&task) {
            return false;
        }
        self.display.clear();
        self.storage_failed = !scene_workflow::remember_task(&task);
        self.ticket = Some(task);
        self.recovering = false;
        self.hold = SceneHold::default();
        self.holding = false;
        true
    }

    fn sample(&mut self, ctx: &Context<Self>) -> bool {
        let Some(node) = self.node.cast::<HtmlElement>() else {
            return false;
        };
        let props = ctx.props();
        let phase = node.get_attribute("data-scene-phase");
        let activity = field(&node, "activity");
        let wait = activity
            .as_ref()
            .and_then(|activity| {
                method(activity, "waitingForRelease")?
                    .call0(activity)
                    .ok()?
                    .as_bool()
            })
            .unwrap_or(false);
        let mut changed = phase != self.phase || self.bridge_wait != wait;
        let object = evidence_object(&node);
        if let Some(activity) = activity.as_ref() {
            let room = field(activity, "runtimeId").and_then(|v| v.as_string());
            let run = field(activity, "active").or_else(|| field(activity, "lastStop"));
            let lookup = run
                .as_ref()
                .and_then(|r| field(r, "lookup"))
                .and_then(|v| v.as_bool())
                == Some(true);
            let run_id = run
                .as_ref()
                .filter(|_| !lookup)
                .and_then(|r| field(r, "id"))
                .and_then(|v| v.as_string())
                .filter(|s| crate::motion_adapter::valid_identifier(s, 96, true));
            // Even a run retired before the observer samples its ID invalidates a displayed result.
            // An explicit read of the retained ticket remains available after a pre-create failure.
            let lost = run_id.is_none()
                && !lookup
                && object.is_none()
                && (self.display.evidence.is_some() || self.display.check == Check::Reading)
                && phase != self.phase
                && self.phase.as_deref() != Some("checking")
                && matches!(
                    phase.as_deref(),
                    Some("starting" | "stopping" | "unknown" | "cancelled")
                );
            if let Some(room) =
                room.filter(|s| crate::motion_adapter::valid_identifier(s, 96, true))
            {
                changed |= self.display.observe(&room, run_id.as_deref(), lost);
            }
        }
        self.phase = phase;
        self.bridge_wait = wait;
        if !self.recovering {
            if let Some(task) = retained_task(&node, &props.identity, &props.activity_id) {
                if self.display.matches(&task) {
                    changed |= self.remember(task);
                }
            }
        }
        if object != self.last_evidence {
            self.last_evidence = object.clone();
            if let Some(view) = object.as_ref().and_then(json) {
                if let Some(ticket) = terminal_reference(&node, &view, props) {
                    if let Some(evidence) = SceneEvidence::parse(&view, &ticket) {
                        // A new binding may be the reader for the predecessor. Only the
                        // original result may resolve a read-only recovery already in progress.
                        if self.display.matches(&ticket)
                            && (!self.recovering || self.ticket.as_ref() == Some(&ticket))
                        {
                            self.remember(ticket);
                            self.hold.observe(
                                evidence.outcome,
                                evidence.remaining_lease_ms,
                                clock(),
                            );
                            self.display
                                .show_live(evidence, self.phase.as_deref() == Some("unknown"));
                            self.recovering = false;
                            changed = true;
                        }
                    }
                }
            }
        }
        if let Some(task) = self
            .ticket
            .as_ref()
            .filter(|task| activity.is_some() && self.display.completed_target(task).is_some())
        {
            if let Some(targets) = method(&node, "getSceneTargets")
                .and_then(|get| get.call0(&node).ok())
                .and_then(|value| json(&value))
            {
                changed |= self.display.observe_targets(task, &targets);
            }
        }
        let holding = self.hold.waiting(clock());
        changed |= self.holding != holding;
        self.holding = holding;
        let review =
            live_context(&node, props).map_or(Review::Absent, |ctx| legal_review(props, &ctx));
        let request = props.teaching_request_id.as_ref();
        if self.reviewed_request.as_ref() != request {
            self.reviewed_request = request.cloned();
            self.choice = None;
            changed = true;
        }
        if !matches!(review, Review::Absent) && self.choice.is_none() {
            self.choice = scene_proposal::recalled(&props.teaching_proposal);
            changed |= self.choice.is_some();
            if self.choice.is_none()
                && (props.blocked
                    || props.block_reason.is_some()
                    || crate::preview_browser::hidden())
            {
                self.choice = Some(Choice::Interrupted);
                scene_proposal::remember(&props.teaching_proposal, Choice::Interrupted);
                changed = true;
            }
        }
        changed |= self.review != review;
        self.review = review;
        changed
    }

    fn start_read(&mut self, ctx: &Context<Self>) -> bool {
        let props = ctx.props();
        if props.block_reason == Some(SceneBlock::Offline)
            || !scene_workflow::scene_capable(&props.scene_capability)
        {
            return false;
        }
        let Some(ticket) = self.ticket.clone() else {
            return false;
        };
        let bound = self
            .node
            .cast::<HtmlElement>()
            .and_then(|el| bound_read_owner(&el, props, &ticket));
        let Some(read) = ticket.read(bound.as_ref()) else {
            return false;
        };
        let Some(seq) = self.display.begin_read() else {
            return false;
        };
        ctx.link().send_future(async move {
            let reply = api::api(read.path, "POST", Some(read.body.clone())).await;
            Msg::Checked(seq, ticket, read, reply)
        });
        true
    }

    fn record_read(
        &mut self,
        seq: u64,
        ticket: &TaskRef,
        read: &ReadRequest,
        reply: api::ApiResult,
    ) -> bool {
        if !self.display.accepts_read(seq) || self.ticket.as_ref() != Some(ticket) {
            return false;
        }
        let evidence = reply
            .ok()
            .and_then(|v| SceneEvidence::readback(&v, ticket, read));
        if let Some(e) = &evidence {
            self.hold.observe(e.outcome, e.remaining_lease_ms, clock());
            self.holding = self.hold.waiting(clock());
            if matches!(
                e.outcome,
                Outcome::Completed | Outcome::Cancelled | Outcome::Blocked
            ) && !self.holding
            {
                self.recovering = false;
            }
        } else if self.recovering {
            self.hold.unavailable(clock());
            self.holding = self.hold.waiting(clock());
        }
        self.display.finish_read(evidence);
        true
    }

    fn decide(&mut self, ctx: &Context<Self>, shown: Value, choice: Choice) -> bool {
        let props = ctx.props();
        if props.teaching_proposal != shown
            || self.choice.is_some()
            || self.recovering
            || (choice == Choice::Accepted && self.hold.waiting(clock()))
            || props.blocked
            || props.block_reason.is_some()
            || crate::preview_browser::hidden()
        {
            return false;
        }
        let Some(node) = self.node.cast::<HtmlElement>() else {
            return false;
        };
        if !matches!(
            live_context(&node, props).map(|surface| legal_review(props, &surface)),
            Some(Review::Preview { .. })
        ) {
            return self.sample(ctx);
        }
        if let Some(previous) = scene_proposal::recalled(&shown) {
            self.choice = Some(previous);
            return true;
        }
        if choice == Choice::Accepted
            && (node.get_attribute("blocked").as_deref() == Some("true")
                || node
                    .query_selector("[data-scene-start]:enabled")
                    .ok()
                    .flatten()
                    .is_none())
        {
            return self.sample(ctx);
        }
        let saved = scene_proposal::remember(&shown, choice);
        if !saved {
            self.storage_failed = true;
            // A blocked storage write cannot safely reserve a proposal for execution.
            self.choice = Some(if choice == Choice::Accepted {
                Choice::Interrupted
            } else {
                choice
            });
            return true;
        }
        self.choice = Some(choice);
        let link = ctx.link().clone();
        wasm_bindgen_futures::spawn_local(async move {
            let decision = if choice == Choice::Accepted { "accepted" } else { "rejected" };
            let result = api::api("/api/companion/scene/decision", "POST",
                Some(serde_json::json!({"offer":shown,"decision":decision}))).await;
            link.send_message(Msg::DecisionRecorded(shown, choice, result));
        });
        true
    }

    fn finish_decision(&mut self, ctx: &Context<Self>, shown: Value, choice: Choice, result: api::ApiResult) -> bool {
        if choice != Choice::Accepted || self.choice != Some(choice) || ctx.props().teaching_proposal != shown {
            return false;
        }
        let Some(node) = self.node.cast::<HtmlElement>() else { return false; };
        if result.as_ref().is_err() || result.as_ref().is_ok_and(|receipt|
                receipt["decision"] != "accepted" || receipt["opportunity_id"] != shown["activity_intent"]["opportunity_id"])
            || ctx.props().blocked || ctx.props().block_reason.is_some() || crate::preview_browser::hidden()
            || !matches!(live_context(&node, ctx.props()).map(|surface| legal_review(ctx.props(), &surface)),
                Some(Review::Preview { .. })) {
            self.choice = Some(Choice::Interrupted);
            return true;
        }
        {
            let mut guard = shown.clone();
            let intent = guard
                .as_object_mut()
                .and_then(|value| value.remove("activity_intent"));
            if let (Some(accept), Some(intent), Ok(guard)) = (
                method(&node, "acceptTeachingSceneProposal"),
                intent,
                JSON::parse(&guard.to_string()),
            ) {
                // This is an explicit user decision into B's current formal element. Any return
                // value or thrown exception is not a Core result and never triggers another send.
                if let Ok(dto) = JSON::parse(&intent.to_string()) {
                    let _ = accept.call2(&node, &dto, &guard);
                }
            }
        }
        true
    }

    fn can_choose_new(&self) -> bool {
        self.recovering
            && !self.holding
            && !self.bridge_wait
            && (self.display.check == Check::Unavailable
                || self.display.check == Check::Read
                    && self
                        .display
                        .evidence
                        .as_ref()
                        .is_some_and(|e| e.outcome == Outcome::Unknown))
    }
}

impl Component for CompanionScene {
    type Message = Msg;
    type Properties = SceneProps;
    fn create(ctx: &Context<Self>) -> Self {
        let props = ctx.props();
        let ticket = scene_workflow::saved_task(&props.identity, &props.activity_id);
        let recovering = ticket.is_some();
        let mut display = SceneDisplay::default();
        if recovering {
            display.need_read();
        }
        let link = ctx.link().clone();
        Self {
            node: NodeRef::default(),
            phase: None,
            bridge_wait: false,
            last_evidence: None,
            ticket,
            display,
            recovering,
            hold: SceneHold::default(),
            holding: false,
            focus_after_action: None,
            storage_failed: false,
            review: Review::Absent,
            choice: None,
            reviewed_request: None,
            preparing: false,
            prepared_request: None,
            prepare_failed: false,
            captures: Vec::new(),
            observer: None,
            _sample: Interval::new(250, move || link.send_message(Msg::Sample)),
        }
    }

    fn rendered(&mut self, ctx: &Context<Self>, first: bool) {
        if first || self.captures.is_empty() {
            self.attach(ctx);
            ctx.link().send_message(Msg::Sample);
            if self.display.check == Check::Needed {
                ctx.link().send_message(Msg::Check);
            }
        }
        if let Some(selector) = self.focus_after_action.take() {
            self.restore_action_focus(selector);
        }
    }

    fn changed(&mut self, ctx: &Context<Self>, old: &Self::Properties) -> bool {
        let props = ctx.props();
        if props.identity != old.identity || props.activity_id != old.activity_id {
            self.captures.clear();
            self.observer = None;
            self.preparing = false;
            self.prepared_request = None;
            self.prepare_failed = false;
            self.display.reset();
            self.phase = None;
            self.bridge_wait = false;
            self.last_evidence = None;
            self.choice = None;
            self.review = Review::Absent;
            self.reviewed_request = None;
            self.holding = false;
            self.hold = SceneHold::default();
            self.focus_after_action = None;
            self.storage_failed = false;
            self.ticket = scene_workflow::saved_task(&props.identity, &props.activity_id);
            self.recovering = self.ticket.is_some();
            if self.recovering {
                self.display.need_read();
            }
        } else if props.block_reason == Some(SceneBlock::Offline)
            && old.block_reason != Some(SceneBlock::Offline)
        {
            // Capture an in-flight create before the blocked attribute stops the renderer.
            self.sample(ctx);
            if self.ticket.is_some() {
                self.display.need_read();
                self.recovering = true;
            }
        } else if old.block_reason == Some(SceneBlock::Offline)
            && props.block_reason != Some(SceneBlock::Offline)
            && self.ticket.is_some()
        {
            ctx.link().send_message(Msg::Check);
        }
        // The owner remains mounted across ordinary updates. Re-check a shown proposal
        // synchronously so a short recording/teacher transition cannot resurrect it.
        if self.choice.is_none()
            && matches!(self.review, Review::Preview { .. })
            && (props.blocked || props.block_reason.is_some())
            && old.teaching_request_id == props.teaching_request_id
            && old.teaching_proposal == props.teaching_proposal
        {
            self.choice = Some(Choice::Interrupted);
            scene_proposal::remember(&old.teaching_proposal, Choice::Interrupted);
        }
        ctx.link().send_message(Msg::Sample);
        true
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        match msg {
            Msg::Sample => {
                let changed=self.sample(ctx);
                let request=ctx.props().prepare_request.clone();
                if request.is_some() && request!=self.prepared_request
                    && matches!(self.phase.as_deref(), Some("ready" | "paused" | "warming")) {
                    return self.prepare(ctx,request) || changed;
                }
                changed
            }
            Msg::Ask => {
                if ctx.props().on_ask.is_some() && !ctx.props().blocked {self.prepare(ctx,None)} else {false}
            }
            Msg::Prepared(identity,activity,request,ok) => {
                if ctx.props().identity!=identity || ctx.props().activity_id!=activity {return false;}
                self.preparing=false;
                self.prepare_failed=!ok;
                if request.is_none() && ok && !ctx.props().blocked {
                    if let Some(ask)=&ctx.props().on_ask {ask.emit(());}
                }
                true
            }
            Msg::Check => self.start_read(ctx),
            Msg::Checked(seq, ticket, read, reply) => self.record_read(seq, &ticket, &read, reply),
            Msg::ChooseNew if self.can_choose_new() => {
                self.recovering = false;
                self.focus_after_action = Some("[data-scene-layout]:enabled");
                true
            }
            Msg::ChooseNew => false,
            Msg::KeyboardStop => {
                self.sample(ctx);
                self.focus_after_action = Some("[data-scene-recovery='check']");
                true
            }
            Msg::Decide(shown, choice) => self.decide(ctx, shown, choice),
            Msg::DecisionRecorded(shown, choice, result) => self.finish_decision(ctx, shown, choice, result),
        }
    }

    fn destroy(&mut self, ctx: &Context<Self>) {
        if let Some(task) = self
            .node
            .cast::<HtmlElement>()
            .and_then(|el| retained_task(&el, &ctx.props().identity, &ctx.props().activity_id))
        {
            scene_workflow::remember_task(&task);
        }
        self.captures.clear();
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let props = ctx.props();
        let en = props.ui_language == "en";
        let t = |zh: &'static str, english: &'static str| if en { english } else { zh };
        let reason = props
            .block_reason
            .or_else(|| props.blocked.then_some(SceneBlock::Busy));
        let blocked = reason.is_some() || self.recovering || self.holding;
        // The B element reads this attribute synchronously when blocked first becomes true.
        // Both are ordinary attributes. Yew applies their changes in the order below.
        let bridge_reason = reason.and_then(SceneBlock::bridge_reason);
        let identity = props.identity.to_string();
        let context = if let Some(reason) = reason {
            Some((reason.id(), reason.message(en)))
        } else if self.holding || self.bridge_wait {
            Some(("lease",t("小宇已暂停。上一份动作许可释放后可以选择下一次演示。",
                "Xiao Yu is paused. Choose the next demonstration after the previous motion permission is released.")))
        } else if self.phase.is_none() {
            Some((
                "loading",
                t(
                    "正在加载本次活动的场景控件…",
                    "Loading the scene controls for this activity…",
                ),
            ))
        } else {
            None
        };
        let proposal = match (self.review, self.choice) {
            (Review::Absent, _) => Html::default(),
            (_, Some(Choice::Accepted)) => {
                html! {<p data-scene-proposal="accepted" role="status">{t("已选择这次演示。动作结果以服务核对为准。","You chose this demonstration. Its result will appear after the service checks it.")}</p>}
            }
            (_, Some(Choice::Rejected)) => {
                html! {<p data-scene-proposal="rejected" role="status">{t("已跳过这条建议。可以继续当前活动。","You skipped this suggestion. You can continue the activity.")}</p>}
            }
            (_, Some(Choice::Interrupted)) | (Review::Unavailable, _) => {
                html! {<p data-scene-proposal="unavailable" role="status">{t("这条建议已无法使用。可以选择布局，或返回活动继续交流。","This suggestion is no longer available. Choose a layout or return to the activity.")}</p>}
            }
            (Review::Preview { wave, red_block }, None) => {
                let yes = props.teaching_proposal.clone();
                let no = yes.clone();
                html! {<section class="scene-proposal" aria-label={t("小宇的建议","Xiao Yu’s suggestion")} data-scene-proposal="preview">
                    <p>{match (wave,red_block) { (true,true)=>t("小宇想走近红积木，转向它，再挥挥手。","Xiao Yu would like to walk to the red block, turn toward it and wave."),
                        (false,true)=>t("小宇想走近红积木，再转向它。","Xiao Yu would like to walk to the red block and turn toward it."),
                        (true,false)=>t("小宇想走近选中的目标，转向它，再挥挥手。","Xiao Yu would like to walk to the selected object, turn toward it and wave."),
                        (false,false)=>t("小宇想走近选中的目标，再转向它。","Xiao Yu would like to walk to the selected object and turn toward it.")}}</p>
                    <button class="primary" type="button" data-scene-proposal-accept="true" disabled={blocked || self.bridge_wait || self.phase.as_deref().is_none_or(|p| !matches!(p,"ready"|"completed"|"cancelled"|"blocked"|"unknown"))}
                        onclick={ctx.link().callback(move |_|Msg::Decide(yes.clone(),Choice::Accepted))}>{t("看这次演示","Watch this demonstration")}</button>
                    <button class="text-button" type="button" data-scene-proposal-reject="true"
                        onclick={ctx.link().callback(move |_|Msg::Decide(no.clone(),Choice::Rejected))}>{t("跳过建议","Skip suggestion")}</button>
                </section>}
            }
        };
        let scope = self
            .ticket
            .as_ref()
            .map_or(EvidenceScope::Current, |ticket| self.display.scope(ticket));
        let result_text = self.display.evidence.as_ref().map(|e| scope.message(e, en));
        let facts=self.display.evidence.as_ref().map(|ev|html!{
            <details class="scene-evidence" data-scene-evidence="true" data-scene-evidence-scope={scope.id()}><summary>{match scope {
                EvidenceScope::Current => t("查看演示依据","Check the demonstration evidence"),
                EvidenceScope::EarlierTask => t("查看上一次已登记任务的依据","Check the previous task’s evidence"),
                EvidenceScope::OriginalTarget => t("查看原目标当时的观测","Check the earlier observation of the original target")
            }}</summary>
                <p>{result_text.as_deref().unwrap_or_default()}</p>
                {ev.observation_revision.map(|revision|html!{<p>{if en {format!("Scene observation in layout revision {revision}.")} else {format!("已核对的场景观察来自第 {revision} 版布局。")}}</p>}).unwrap_or_default()}
                {if ev.arrived || ev.facing || ev.waved {html!{<ul>
                    {ev.arrived.then(||html!{<li>{t("观察时小宇在目标附近。","Xiao Yu was near the target in the observation.")}</li>}).unwrap_or_default()}
                    {ev.facing.then(||html!{<li>{t("观察时小宇面向目标。","Xiao Yu was facing the target in the observation.")}</li>}).unwrap_or_default()}
                    {ev.waved.then(||html!{<li>{t("渲染器回执确认了小宇挥手。","The renderer confirmed that Xiao Yu waved.")}</li>}).unwrap_or_default()}
                </ul>}}else{Html::default()}}
                <p>{if en {format!("The service confirmed {} steps.",ev.steps)} else {format!("服务已核对 {} 个动作步骤。",ev.steps)}}</p>
                {if ev.replans>0 {html!{<p>{t("服务根据新观察调整过路线。","The service adjusted the route after a new observation.")}</p>}}else{Html::default()}}
                <p>{t("孩子提交的回答可以在学习记录中单独查看。","The child’s submitted answers are available separately in Learning records.")}</p>
            </details>}).unwrap_or_default();
        let read_message=match self.display.check {
            Check::Needed=>Some(t("有上一次演示待核对。","The previous demonstration is waiting to be checked.")),
            Check::Reading=>Some(t("正在核对原来的演示…","Checking the original demonstration…")),
            Check::Unavailable=>Some(t("服务暂时无法核对上一次演示。可以稍后再查，也可以返回活动。","The service could not verify the previous demonstration. Check again later or return to the activity.")),
            Check::Read=>result_text.as_deref(),
            _=>None
        };
        html! {<section class="companion-scene-activity" tabindex="-1" data-scene-gated={blocked.to_string()} aria-label={t("场景活动","Scene activity")}>
            {proposal}
            {context.map(|(key,text)|html!{<p data-scene-availability={key} role="status">{text}</p>}).unwrap_or_default()}
            <ai-tutor-scene-demo ref={self.node.clone()} identity={identity} activity-id={props.activity_id.clone()}
                teaching-preparation={(props.prepare_request.is_some() && reason==Some(SceneBlock::Busy)).to_string()}
                scene-capability={props.scene_capability.to_string()}
                lang={props.ui_language.clone()} blocked-reason={bridge_reason} blocked={blocked.to_string()}
                onclick={ctx.link().batch_callback(|event:MouseEvent|{
                    (event.detail() == 0 && event.target_dyn_into::<HtmlElement>().is_some_and(|target| target.has_attribute("data-scene-stop")))
                        .then_some(Msg::KeyboardStop)
                })}/>
            {props.on_ask.as_ref().map(|_|html!{<button type="button" class="secondary" data-scene-ask="true"
                disabled={blocked || self.preparing || self.bridge_wait || self.phase.as_deref().is_none_or(|p| !matches!(p,"ready"|"completed"|"cancelled"|"blocked"))}
                onclick={ctx.link().callback(|_|Msg::Ask)}>{if self.preparing {t("正在核对场景…","Checking scene…")} else {t("请导师演示红积木","Ask about the red block")}}</button>}).unwrap_or_default()}
            {if self.prepare_failed {html!{<p role="status">{t("场景暂时无法核对，准备好后可以再试。","The scene could not be checked. Try again when it is ready.")}</p>}} else {Html::default()}}
            {read_message.map(|text| html!{<p data-scene-readback-status="true" role="status">{text}</p>}).unwrap_or_default()}
            {if self.ticket.is_some() {html!{<button type="button" class="text-button" data-scene-recovery="check"
                    aria-disabled={(self.display.check==Check::Reading || reason==Some(SceneBlock::Offline)).to_string()} onclick={ctx.link().callback(|_|Msg::Check)}>
                    {t("核对上一次演示","Check the last demonstration")}</button>}}else{Html::default()}}
            {if self.can_choose_new() {html!{<button type="button" class="secondary" data-scene-recovery="new" disabled={reason.is_some()}
                onclick={ctx.link().callback(|_|Msg::ChooseNew)}>{t("选择一次新的演示","Choose a new demonstration")}</button>}}else{Html::default()}}
            {if self.storage_failed {html!{<p role="status">{t("本页无法保存核对信息。离页前可在这里查看结果。","This page could not save the reference. Check the result here before leaving.")}</p>}}else{Html::default()}}
            {facts}
            {props.on_voice.as_ref().map(|callback|html!{<button type="button" class="secondary" data-scene-voice="true" onclick={callback.reform(|_:MouseEvent|())}>
                {t("返回当前活动","Return to this activity")}</button>}).unwrap_or_default()}
            <button type="button" class="text-button" onclick={props.on_close.reform(|_:MouseEvent|())} data-scene-close="true">
                {t("返回首页","Return home")}
            </button>
        </section>}
    }
}
