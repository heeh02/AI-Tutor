//! Observe the mounted tutor text. The caller owns delivery requests and retries.
use crate::preview_browser::{hidden, PaintOpportunity};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use wasm_bindgen::{closure::Closure, JsCast};
use web_sys::{Element, Event, Window};
use yew::prelude::*;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct WholeReplyKey {
    pub session: String,
    pub turn: String,
    pub generation: u64,
}
impl WholeReplyKey {
    pub fn from_turn(session: &Value, turn: &Value) -> Option<Self> {
        let session_id = session["session_id"].as_str()?;
        let generation = session["generation"].as_u64()?;
        let turn_id = turn["turn_id"].as_str()?;
        if session_id.is_empty()
            || turn_id.is_empty()
            || turn["session_id"] != session_id
            || turn["generation"].as_u64() != Some(generation)
            || turn["role"] != "assistant"
            || turn["status"] != "generated"
            || !(turn["delivery_mode"].is_null() || turn["delivery_mode"] == "whole_reply")
            || turn["content"].as_str()?.trim().is_empty()
        {
            return None;
        }
        Some(Self {
            session: session_id.to_owned(),
            turn: turn_id.to_owned(),
            generation,
        })
    }
}

#[derive(Clone, Copy)]
struct DisplayRect {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}
impl DisplayRect {
    fn from_dom(rect: web_sys::DomRect) -> Self {
        Self {
            left: rect.left(),
            top: rect.top(),
            right: rect.right(),
            bottom: rect.bottom(),
        }
    }
    fn nonempty(self) -> bool {
        self.left < self.right && self.top < self.bottom
    }
    fn clip(self, other: Self, horizontal: bool, vertical: bool) -> Self {
        Self {
            left: if horizontal {
                self.left.max(other.left)
            } else {
                self.left
            },
            right: if horizontal {
                self.right.min(other.right)
            } else {
                self.right
            },
            top: if vertical {
                self.top.max(other.top)
            } else {
                self.top
            },
            bottom: if vertical {
                self.bottom.min(other.bottom)
            } else {
                self.bottom
            },
        }
    }
}

fn clipping(value: &str) -> bool {
    matches!(value, "hidden" | "clip" | "auto" | "scroll")
}

fn paints(display: &str, opacity: &str, content_visibility: &str) -> bool {
    display != "none"
        && content_visibility != "hidden"
        && opacity
            .parse::<f64>()
            .is_ok_and(|value| value.is_finite() && value > 0.0)
}

fn computed_style(window: &Window, element: &Element) -> Option<wasm_bindgen::JsValue> {
    // Keep the existing F-owned web-sys feature set. This is the browser's
    // computed style, never a copy of stylesheet rules or a cached DOM flag.
    let method = js_sys::Reflect::get(window.as_ref(), &"getComputedStyle".into())
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()?;
    method.call1(window.as_ref(), element.as_ref()).ok()
}

fn style_property(style: &wasm_bindgen::JsValue, name: &str) -> Option<String> {
    js_sys::Reflect::get(style, &name.into()).ok()?.as_string()
}
fn intersects_display(text: DisplayRect, viewport: DisplayRect, screen: DisplayRect) -> bool {
    [text, viewport, screen].iter().all(|r| r.nonempty())
        && text.left.max(viewport.left).max(screen.left)
            < text.right.min(viewport.right).min(screen.right)
        && text.top.max(viewport.top).max(screen.top)
            < text.bottom.min(viewport.bottom).min(screen.bottom)
}

/// Hold concrete elements across frames. A reused NodeRef must never turn a
/// receipt for a detached body into a receipt for its replacement.
#[derive(Clone)]
pub struct DisplaySurface {
    viewport: Element,
    body: Element,
}
impl DisplaySurface {
    pub(crate) fn mounted(viewport: &NodeRef, body: &NodeRef) -> Option<Self> {
        Some(Self {
            viewport: viewport.cast()?,
            body: body.cast()?,
        })
    }
    pub(crate) fn visible(&self) -> bool {
        if hidden()
            || !self.body.is_connected()
            || !self.viewport.contains(Some(&self.body))
            || !matches!(self.body.closest("details:not([open]), [hidden]"), Ok(None))
        {
            return false;
        }
        let Some(window) = web_sys::window() else {
            return false;
        };
        let Some(document) = window.document() else {
            return false;
        };
        // A full-page confirmation dialog can cover a geometrically visible
        // reply. Recheck it here as well as in the parent's delivery permission.
        if !matches!(
            document.query_selector(".modal-backdrop, [aria-modal=\"true\"]"),
            Ok(None)
        ) {
            return false;
        }

        let (Some(width), Some(height)) = (
            window.inner_width().ok().and_then(|v| v.as_f64()),
            window.inner_height().ok().and_then(|v| v.as_f64()),
        ) else {
            return false;
        };
        let mut text = DisplayRect::from_dom(self.body.get_bounding_client_rect());
        let mut node = Some(self.body.clone());
        let mut first = true;
        while let Some(element) = node {
            let Some(style) = computed_style(&window, &element) else {
                return false;
            };
            let Some(opacity) = style_property(&style, "opacity") else {
                return false;
            };
            let Some(display) = style_property(&style, "display") else {
                return false;
            };
            if !paints(
                &display,
                &opacity,
                style_property(&style, "contentVisibility")
                    .as_deref()
                    .unwrap_or("visible"),
            ) {
                return false;
            }
            if first {
                if style_property(&style, "visibility").as_deref() != Some("visible") {
                    return false;
                }
                first = false;
            } else {
                text = text.clip(
                    DisplayRect::from_dom(element.get_bounding_client_rect()),
                    style_property(&style, "overflowX").is_some_and(|value| clipping(&value)),
                    style_property(&style, "overflowY").is_some_and(|value| clipping(&value)),
                );
                if !text.nonempty() {
                    return false;
                }
            }
            node = element.parent_element();
        }
        intersects_display(
            text,
            DisplayRect::from_dom(self.viewport.get_bounding_client_rect()),
            DisplayRect {
                left: 0.0,
                top: 0.0,
                right: width,
                bottom: height,
            },
        )
    }
}

/// rAF runs before paint. Require the same visible body in two successive
/// frames, giving the browser an intervening opportunity to present the text.
pub(crate) struct VisiblePaint {
    _first: PaintOpportunity,
    _second: Rc<RefCell<Option<PaintOpportunity>>>,
}
impl VisiblePaint {
    pub(crate) fn new(
        surface: DisplaySurface,
        done: Callback<Option<DisplaySurface>>,
    ) -> Option<Self> {
        let second = Rc::new(RefCell::new(None));
        let slot = second.clone();
        let first = PaintOpportunity::new(Callback::from(move |_| {
            if !surface.visible() {
                done.emit(None);
                return;
            }
            let surface = surface.clone();
            let painted = done.clone();
            let frame = PaintOpportunity::new(Callback::from(move |_| {
                painted.emit(surface.visible().then(|| surface.clone()));
            }));
            if frame.is_none() {
                done.emit(None);
            }
            *slot.borrow_mut() = frame;
        }))?;
        Some(Self {
            _first: first,
            _second: second,
        })
    }
}

/// Scroll and native details toggle do not bubble. Capture them so both the
/// page and its nested scrollports can offer a new visible frame.
pub(crate) struct DisplayEvents {
    window: Window,
    listener: Closure<dyn FnMut(Event)>,
}
const DISPLAY_EVENTS: [&str; 4] = ["scroll", "resize", "toggle", "visibilitychange"];
impl DisplayEvents {
    pub(crate) fn new(changed: Callback<bool>) -> Option<Self> {
        let events = Self {
            window: web_sys::window()?,
            listener: Closure::new(move |event: Event| {
                changed.emit(event.type_() == "visibilitychange")
            }),
        };
        for name in DISPLAY_EVENTS {
            events
                .window
                .add_event_listener_with_callback_and_bool(
                    name,
                    events.listener.as_ref().unchecked_ref(),
                    true,
                )
                .ok()?;
        }
        Some(events)
    }
}
impl Drop for DisplayEvents {
    fn drop(&mut self) {
        for name in DISPLAY_EVENTS {
            let _ = self.window.remove_event_listener_with_callback_and_bool(
                name,
                self.listener.as_ref().unchecked_ref(),
                true,
            );
        }
    }
}

#[derive(Default)]
pub(crate) struct DisplayGate {
    pub(crate) epoch: u64,
    pub(crate) active: bool,
}
impl DisplayGate {
    pub(crate) fn bind(&mut self, active: bool, owner_changed: bool) -> bool {
        if active == self.active && !owner_changed {
            return false;
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.active = active;
        true
    }
    pub(crate) fn accepts(&self, epoch: u64) -> bool {
        self.active && self.epoch == epoch
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct AckGate {
    pub(crate) revision: u64,
    pub(crate) allowed: bool,
}
impl AckGate {
    pub(crate) fn bind(&mut self, allowed: bool) {
        if self.allowed != allowed {
            self.revision = self.revision.wrapping_add(1);
            self.allowed = allowed;
        }
    }
    pub(crate) fn accepts(self, revision: u64) -> bool {
        self.allowed && self.revision == revision
    }
}

#[derive(Clone)]
pub struct WholeDisplayOpportunity {
    pub binding: WholeReplyKey,
    surface: DisplaySurface,
    epoch: u64,
    live_epoch: Rc<Cell<u64>>,
}
impl WholeDisplayOpportunity {
    /// Call immediately before starting the HTTP request.
    pub fn still_visible(&self) -> bool {
        self.live_epoch.get() == self.epoch && self.surface.visible()
    }
}

#[derive(Default)]
struct WholeDisplayState {
    gate: DisplayGate,
    live_epoch: Rc<Cell<u64>>,
    requests: AckGate,
    offered: bool,
}
impl WholeDisplayState {
    fn bind(&mut self, visible: bool, owner_changed: bool, requestable: bool) -> bool {
        let visibility_changed = self.gate.bind(visible, owner_changed);
        self.live_epoch.set(self.gate.epoch);
        let changed = visibility_changed || self.requests.allowed != requestable;
        self.requests.bind(requestable);
        if changed {
            self.offered = false;
        }
        changed
    }
    fn needs_paint(&self) -> bool {
        self.requests.allowed && self.gate.active && !self.offered
    }
    fn offer(&mut self, epoch: u64, revision: u64) -> bool {
        if !self.gate.accepts(epoch) || !self.requests.accepts(revision) || self.offered {
            return false;
        }
        self.offered = true;
        true
    }
}

#[derive(Properties, PartialEq)]
pub struct WholeDisplayProps {
    pub binding: WholeReplyKey,
    pub text: String,
    pub viewport: NodeRef,
    pub enabled: bool,
    /// Close to suppress new callbacks while a receipt is in flight or blocked.
    /// Closing this alone leaves its already-issued display proof valid.
    pub requestable: bool,
    pub on_opportunity: Callback<WholeDisplayOpportunity>,
}
pub enum WholeDisplayMsg {
    Layout,
    Painted(u64, u64, Option<DisplaySurface>),
}
pub struct WholeTutorDisplay {
    body: NodeRef,
    state: WholeDisplayState,
    frame: Option<VisiblePaint>,
    _events: Option<DisplayEvents>,
}
impl WholeTutorDisplay {
    fn refresh(&mut self, ctx: &Context<Self>) {
        let props = ctx.props();
        let surface = DisplaySurface::mounted(&props.viewport, &self.body);
        let visible = props.enabled && surface.as_ref().is_some_and(DisplaySurface::visible);
        if self.state.bind(visible, false, props.requestable) {
            self.frame = None;
        }
        if self.frame.is_none() && self.state.needs_paint() {
            let epoch = self.state.gate.epoch;
            let revision = self.state.requests.revision;
            self.frame = surface.and_then(|surface| {
                VisiblePaint::new(
                    surface,
                    ctx.link()
                        .callback(move |body| WholeDisplayMsg::Painted(epoch, revision, body)),
                )
            });
        }
    }
}
impl Component for WholeTutorDisplay {
    type Message = WholeDisplayMsg;
    type Properties = WholeDisplayProps;
    fn create(ctx: &Context<Self>) -> Self {
        Self {
            body: NodeRef::default(),
            state: WholeDisplayState::default(),
            frame: None,
            _events: DisplayEvents::new(ctx.link().callback(|_| WholeDisplayMsg::Layout)),
        }
    }
    fn changed(&mut self, ctx: &Context<Self>, old: &Self::Properties) -> bool {
        let props = ctx.props();
        let owner_changed = old.binding != props.binding
            || old.text != props.text
            || old.viewport != props.viewport;
        if self.state.bind(
            self.state.gate.active && props.enabled && !owner_changed,
            owner_changed,
            props.requestable,
        ) {
            self.frame = None;
        }
        true
    }
    fn rendered(&mut self, ctx: &Context<Self>, _: bool) {
        self.refresh(ctx);
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            WholeDisplayMsg::Layout => self.refresh(ctx),
            WholeDisplayMsg::Painted(epoch, revision, surface) => {
                if !self.state.gate.accepts(epoch) || !self.state.requests.accepts(revision) {
                    return false;
                }
                self.frame = None;
                if let Some(surface) = surface.filter(DisplaySurface::visible) {
                    if self.state.offer(epoch, revision) {
                        ctx.props().on_opportunity.emit(WholeDisplayOpportunity {
                            binding: ctx.props().binding.clone(),
                            surface,
                            epoch,
                            live_epoch: self.state.live_epoch.clone(),
                        });
                    }
                } else {
                    self.refresh(ctx);
                }
            }
        }
        false
    }
    fn destroy(&mut self, _: &Context<Self>) {
        self.state.bind(false, true, false);
        self.frame = None;
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        html! {<span ref={self.body.clone()}>{&ctx.props().text}</span>}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_or_suppressed_ancestors_are_not_display_facts() {
        assert!(paints("block", "1", "visible"));
        assert!(!paints("block", "0", "visible"));
        assert!(!paints("none", "1", "visible"));
        assert!(!paints("block", "1", "hidden"));
        assert!(!paints("block", "NaN", "visible"));
        let body = DisplayRect {
            left: 0.0,
            top: 50.0,
            right: 200.0,
            bottom: 70.0,
        };
        let parent = DisplayRect {
            left: 0.0,
            top: 0.0,
            right: 200.0,
            bottom: 20.0,
        };
        assert!(!body.clip(parent, false, clipping("hidden")).nonempty());
        assert!(body.clip(parent, false, clipping("visible")).nonempty());
    }
    use serde_json::json;

    #[test]
    fn only_current_whole_assistant_text_can_own_a_receipt() {
        let session = json!({"session_id":"s","generation":3});
        // The store's legacy whole-reply rows omit delivery_mode.
        let turn = json!({"session_id":"s","turn_id":"current","generation":3,
            "role":"assistant","status":"generated","content":"The whale looks up."});
        let key = WholeReplyKey::from_turn(&session, &turn).unwrap();
        assert_eq!(key.session, "s");
        assert_eq!(key.turn, "current");
        assert_eq!(key.generation, 3);
        let mut explicit = turn.clone();
        explicit["delivery_mode"] = json!("whole_reply");
        assert_eq!(WholeReplyKey::from_turn(&session, &explicit), Some(key));
        for (field, value) in [
            ("session_id", json!("another-session")),
            ("generation", json!(2)),
            ("generation", Value::Null),
            ("role", json!("user")),
            ("status", json!("shown")),
            ("status", json!("cancelled")),
            ("turn_id", json!("")),
            ("content", json!(" \n ")),
            ("delivery_mode", json!("segments")),
            ("delivery_mode", json!("unknown")),
        ] {
            let mut other = turn.clone();
            other[field] = value;
            assert_eq!(WholeReplyKey::from_turn(&session, &other), None, "{field}");
        }
    }

    #[test]
    fn a_painted_body_offers_once_and_only_retries_with_fresh_permission() {
        let mut display = WholeDisplayState::default();
        display.bind(false, false, true);
        assert!(!display.needs_paint());
        assert!(!display.offer(display.gate.epoch, display.requests.revision));

        display.bind(true, false, true);
        let epoch = display.gate.epoch;
        let first = display.requests.revision;
        assert!(display.needs_paint());
        assert!(display.offer(epoch, first));
        assert!(!display.offer(epoch, first));
        display.bind(true, false, true);
        assert!(!display.needs_paint());

        // The queue can start a request and keep its pre-send proof. A retry
        // must survive a new paint and cannot consume an earlier callback.
        display.bind(true, false, false);
        assert_eq!(display.live_epoch.get(), epoch);
        assert!(!display.needs_paint());
        display.bind(true, false, true);
        assert!(!display.offer(epoch, first));
        assert!(display.offer(epoch, display.requests.revision));
    }

    #[test]
    fn losing_visibility_replacing_the_body_or_unmounting_revokes_late_paint() {
        let mut display = WholeDisplayState::default();
        display.bind(true, false, true);
        let original = display.gate.epoch;
        let issued_to_request = display.live_epoch.clone();
        display.bind(false, false, true);
        assert_ne!(issued_to_request.get(), original);
        display.bind(true, false, true);
        assert!(!display.offer(original, display.requests.revision));
        let resumed = display.gate.epoch;
        display.bind(true, true, true);
        assert!(!display.offer(resumed, display.requests.revision));
        let replacement = display.gate.epoch;
        assert!(display.offer(replacement, display.requests.revision));
        display.bind(false, true, false);
        assert_ne!(issued_to_request.get(), replacement);
        assert!(!display.offer(replacement, display.requests.revision));
    }

    #[test]
    fn display_requires_the_segment_to_intersect_both_scrollport_and_screen() {
        let rect = |left, top, right, bottom| DisplayRect {
            left,
            top,
            right,
            bottom,
        };
        let screen = rect(0.0, 0.0, 800.0, 600.0);
        let conversation = rect(100.0, 100.0, 500.0, 400.0);
        assert!(intersects_display(
            rect(120.0, 300.0, 400.0, 340.0),
            conversation,
            screen
        ));
        assert!(!intersects_display(
            rect(120.0, 410.0, 400.0, 450.0),
            conversation,
            screen
        ));
        assert!(!intersects_display(
            rect(120.0, 50.0, 400.0, 90.0),
            conversation,
            screen
        ));
        assert!(!intersects_display(
            rect(510.0, 300.0, 600.0, 340.0),
            conversation,
            screen
        ));
        assert!(!intersects_display(
            rect(120.0, 700.0, 400.0, 740.0),
            rect(100.0, 650.0, 500.0, 900.0),
            screen
        ));
        assert!(!intersects_display(
            rect(0.0, 0.0, 0.0, 0.0),
            conversation,
            screen
        ));
        // Intersection is only an opportunity to display part of the element;
        // it is deliberately not evidence that the learner read the text.
        assert!(intersects_display(
            rect(120.0, 380.0, 400.0, 450.0),
            conversation,
            screen
        ));
    }
}
