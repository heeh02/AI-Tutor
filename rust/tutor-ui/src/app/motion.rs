//! Browser adapter for C1 execution and legacy plan-only services. The session
//! validates server replies. This adapter binds its effects to the mounted robot,
//! schedules deadlines, and retires requests when the page context changes.
use super::{App, Msg};
use crate::{
    api::{api, ApiResult},
    motion_adapter,
    motion_intent::{
        MotionCancelReason, MotionCancellation, MotionIntent, MotionPhase, MotionProtocol,
        MotionScope, MotionTicket,
    },
    motion_session::{self, FrozenMotionContract, MotionEffect, MotionJob, MotionSession},
    preview_browser::hidden,
    product_workflow,
};
use gloo_timers::callback::Timeout;
use serde_json::Value;
use std::{cell::Cell, rc::Rc};
use yew::{html::Scope, NodeRef};

const WAVE: &str = "Plan a virtual wave while staying in place for 1200 milliseconds.";

pub(super) struct MotionContext<'a> {
    pub(super) link: &'a Scope<App>,
    pub(super) scope: Option<MotionScope>,
    pub(super) world: &'a Value,
    pub(super) state_seq: u64,
}

pub enum MotionEvent {
    Plan,
    Cancel,
    Planned(MotionTicket, ApiResult),
    Expired(MotionTicket),
    Cancelled(MotionCancellation, bool),
    Bridge(MotionScope, Value),
    HttpResult(
        MotionJob,
        Option<product_workflow::MotionMutation>,
        Option<crate::api::MotionApiResult>,
    ),
    Tick,
}

pub(crate) struct PageMotion {
    intent: MotionIntent,
    pub(crate) session: MotionSession,
    readiness: product_workflow::MotionReadiness,
    pub(crate) node: NodeRef,
    session_timer: Option<Timeout>,
    mount: Option<String>,
    revision: Rc<Cell<u64>>,
    plan_timer: Option<Timeout>,
}

pub(super) fn now() -> u64 {
    web_sys::window()
        .and_then(|window| window.performance())
        .map(|clock| clock.now())
        .filter(|now| now.is_finite() && *now >= 0.0)
        .map(|now| now as u64)
        .unwrap_or(u64::MAX)
}

pub(super) fn installed_contract(data: &Value) -> Option<FrozenMotionContract> {
    let advertised = &data["capabilities"]["companion_motion"];
    if !advertised.is_null() {
        return FrozenMotionContract::advertised(advertised);
    }
    FrozenMotionContract::verify(
        option_env!("AI_TUTOR_C1_PM_CONTRACT_SHA"),
        option_env!("AI_TUTOR_INSTALLED_CONTRACT_SHA").unwrap_or(""),
        motion_adapter::C1_VERSION,
        option_env!("AI_TUTOR_B_RENDERER_VERSION").unwrap_or(""),
        option_env!("AI_TUTOR_C1_ROUTES_ASSETS_READY") == Some("1"),
    )
}

impl Default for PageMotion {
    fn default() -> Self {
        Self {
            intent: MotionIntent::default(),
            session: MotionSession::default(),
            readiness: product_workflow::MotionReadiness::default(),
            node: NodeRef::default(),
            session_timer: None,
            mount: motion_adapter::new_request_id(),
            revision: Rc::new(Cell::new(0)),
            plan_timer: None,
        }
    }
}

impl PageMotion {
    pub(super) fn remount(&mut self) {
        self.mount = motion_adapter::new_request_id();
    }
    pub(super) fn mount_id(&self) -> Option<&str> {
        self.mount.as_deref()
    }
    pub(super) fn refresh_contract(
        &mut self,
        page: &MotionContext,
        contract: Option<FrozenMotionContract>,
    ) {
        if self.session.enabled() != contract.is_some() {
            self.stop(page, MotionCancelReason::Preempted);
            self.session = MotionSession::new(contract);
            self.remount();
        }
    }
    pub fn phase(&self) -> MotionPhase {
        if self.session.enabled() {
            self.session.phase()
        } else {
            self.intent.phase()
        }
    }
    pub fn pending(&self) -> bool {
        if self.session.enabled() {
            self.session.busy()
        } else {
            self.intent.busy()
        }
    }
    pub fn lease_wait(&self) -> bool {
        self.session.enabled() && self.readiness.lease_wait(now())
    }
    pub(super) fn can_start(&self) -> bool {
        !self.intent.busy()
            && (!self.session.enabled()
                || (self.session.can_start() && self.readiness.ready(now())))
            && self.intent.phase() != MotionPhase::Cancelling
    }
    fn mounted_motion_robot(&self) -> Option<web_sys::Element> {
        let host = self.node.cast::<web_sys::Element>()?;
        host.is_connected().then_some(())?;
        host.query_selector("ai-tutor-robot").ok().flatten()
    }
    fn live_motion_binding(&self) -> Option<Value> {
        let host = self.node.cast::<web_sys::Element>()?;
        host.is_connected().then_some(())?;
        match host.query_selector("ai-tutor-robot").ok()? {
            Some(robot) => motion_session::read_robot_binding(&robot),
            None => Some(Value::Null),
        }
    }
    fn drive(&mut self, page: &MotionContext) {
        loop {
            let effects = self.session.take_effects();
            if effects.is_empty() {
                break;
            }
            for effect in effects {
                match effect {
                    MotionEffect::Post {
                        job,
                        request,
                        timeout_ms,
                    } => {
                        let mutation =
                            self.readiness
                                .begin(request.path, &request.body, page.state_seq);
                        page.link.send_future(async move {
                            let result = if let Some(budget) =
                                job.take_timeout_ms(now(), !hidden(), timeout_ms)
                            {
                                Some(crate::api::motion_api(request, budget).await)
                            } else {
                                None
                            };
                            Msg::Motion(MotionEvent::HttpResult(job, mutation, result))
                        });
                    }
                    MotionEffect::ReadSnapshot {
                        job,
                        page_mount_id,
                        binding,
                    } => {
                        if !job.take_dispatch(now(), !hidden()) {
                            continue;
                        }
                        let snapshot = if page
                            .scope
                            .as_ref()
                            .is_some_and(|scope| scope.mount_id == page_mount_id)
                        {
                            self.mounted_motion_robot().and_then(|robot| {
                                motion_session::read_robot_snapshot(&robot, &binding)
                            })
                        } else {
                            None
                        };
                        self.session.snapshot_result(job, snapshot.as_ref(), now());
                    }
                }
            }
        }
        self.session_timer = None;
        if let Some(deadline) = self.session.next_deadline() {
            let delay = deadline
                .saturating_sub(now())
                .saturating_add(1)
                .min(u32::MAX as u64) as u32;
            let link = page.link.clone();
            self.session_timer = Some(Timeout::new(delay, move || {
                link.send_message(Msg::Motion(MotionEvent::Tick))
            }));
        }
    }
    fn dispatch_plan_cancel(&mut self, page: &MotionContext, cancellation: MotionCancellation) {
        self.plan_timer = None;
        self.revision.set(self.revision.get().wrapping_add(1));
        page.link.send_future(async move {
            let mut confirmed = false;
            for request in cancellation.requests() {
                confirmed = api(request.path, "POST", Some(request.body))
                    .await
                    .is_ok_and(|reply| cancellation.confirmed(&reply));
            }
            Msg::Motion(MotionEvent::Cancelled(cancellation, confirmed))
        });
    }
    pub(super) fn stop(&mut self, page: &MotionContext, reason: MotionCancelReason) {
        self.session.stop(reason, now());
        self.drive(page);
        self.plan_timer = None;
        self.revision.set(self.revision.get().wrapping_add(1));
        if let Some(cancellation) = self.intent.cancel(reason) {
            self.dispatch_plan_cancel(page, cancellation);
        }
    }
    pub(super) fn rebind(&mut self, page: &MotionContext) {
        let scope = page.scope.clone();
        let world = page.world;
        let predecessor = scope
            .as_ref()
            .filter(|scope| world["identity"] == scope.identity.value())
            .and_then(|_| world["virtual"]["renderer_binding"].as_object())
            .map(|object| Value::Object(object.clone()));
        self.session
            .set_context(scope.clone(), predecessor.as_ref(), now());
        self.drive(page);
        if let Some(cancellation) = self.intent.rebind(scope.as_ref()) {
            self.dispatch_plan_cancel(page, cancellation);
        }
    }
    fn schedule_plan_deadline(&mut self, page: &MotionContext) {
        self.plan_timer = None;
        if let (Some(deadline), Some(ticket)) =
            (self.intent.deadline(), self.intent.ticket().cloned())
        {
            let wait = deadline
                .saturating_sub(now())
                .saturating_add(1)
                .min(u32::MAX as u64) as u32;
            let link = page.link.clone();
            self.plan_timer = Some(Timeout::new(wait, move || {
                link.send_message(Msg::Motion(MotionEvent::Expired(ticket)))
            }));
        }
    }
    pub(super) fn observe_state(&mut self, page: &MotionContext, seq: u64, started_at: u64) {
        self.rebind(page);
        self.session.observe_world(page.world, started_at, now());
        self.drive(page);
        self.readiness.observe_state(
            seq,
            page.world,
            self.session.motion_identity().as_ref(),
            now(),
        );
    }
    pub(super) fn update(&mut self, page: &MotionContext, event: MotionEvent) -> bool {
        match event {
            MotionEvent::Plan => {
                if self.session.enabled() {
                    self.session.start(WAVE, now());
                    self.drive(page);
                    return true;
                }
                let (Some(scope), Some(request_id)) =
                    (page.scope.clone(), motion_adapter::new_request_id())
                else {
                    return false;
                };
                let now = now();
                if now == u64::MAX {
                    return false;
                }
                let Some(ticket) =
                    self.intent
                        .begin(scope, MotionProtocol::LegacyPlanOnly, request_id, now)
                else {
                    return false;
                };
                let Some(request) = ticket.plan_request(WAVE) else {
                    return false;
                };
                self.revision.set(self.revision.get().wrapping_add(1));
                let revision = self.revision.get();
                let live = self.revision.clone();
                self.schedule_plan_deadline(page);
                page.link.send_future(async move {
                    let result = if live.get() == revision {
                        api(request.path, "POST", Some(request.body)).await
                    } else {
                        Err(String::new())
                    };
                    Msg::Motion(MotionEvent::Planned(ticket, result))
                });
            }
            MotionEvent::Cancel => self.stop(page, MotionCancelReason::ExplicitCancel),
            MotionEvent::Planned(ticket, result) => {
                self.rebind(page);
                let now = now();
                if !self
                    .intent
                    .plan_result(&ticket, result.as_ref().map_err(|_| ()), now)
                {
                    return false;
                }
                if let Some(cancellation) = self.intent.expire(now) {
                    self.dispatch_plan_cancel(page, cancellation);
                }
                self.schedule_plan_deadline(page);
            }
            MotionEvent::Expired(ticket) => {
                if self.intent.ticket() != Some(&ticket) {
                    return false;
                }
                if let Some(cancellation) = self.intent.expire(now()) {
                    self.dispatch_plan_cancel(page, cancellation);
                }
                self.schedule_plan_deadline(page);
            }
            MotionEvent::Cancelled(cancellation, confirmed) => {
                return self.intent.cancelled(&cancellation, confirmed);
            }
            MotionEvent::Bridge(scope, event) => {
                let now = now();
                if event["kind"] == "binding" {
                    let live = self.live_motion_binding();
                    self.session
                        .binding_event(&scope, &event, live.as_ref(), now);
                } else {
                    self.session.bridge_event(&scope, &event, now);
                }
                self.drive(page);
            }
            MotionEvent::HttpResult(job, mutation, result) => {
                if let Some(mutation) = mutation {
                    self.readiness.settle(
                        mutation,
                        result.is_some(),
                        result.as_ref().and_then(|reply| reply.as_ref().ok()),
                        page.state_seq,
                        now(),
                    );
                }
                if let Some(result) = result {
                    self.session
                        .http_result(job, result.as_ref().map_err(|err| *err), now());
                    self.drive(page);
                }
                if self.readiness.needs_refresh() {
                    page.link.send_message(Msg::FetchState(true));
                }
            }
            MotionEvent::Tick => {
                self.session.tick(now());
                self.drive(page);
            }
        }
        true
    }
}
