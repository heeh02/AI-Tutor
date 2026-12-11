//! Desktop WebXR review surface. The room receives previously delivered text.
//! The page owns any new turn, its display receipts, recording and playback.
use crate::{
    app::{Action, App},
    forget_preview_state::ForgetOwner,
    model::text,
    navigation::AppView,
    preview_browser::hidden,
};
use serde_json::{json, Value};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use yew::prelude::*;

#[derive(Clone, PartialEq)]
pub struct RoomIntent {
    action: String,
    scope: String,
    generation: i64,
    draft: String,
}

fn scope(owner: &ForgetOwner) -> String {
    json!([
        owner.namespace,
        owner.learner_id,
        owner.learner_epoch,
        owner.session_id,
        owner.activity_id
    ])
    .to_string()
}

fn replies(turns: &Value) -> Vec<Value> {
    let Some(turns) = turns.as_array() else {
        return Vec::new();
    };
    let mut history: Vec<_> = turns
        .iter()
        .rev()
        .filter(|turn| {
            turn["role"] == "assistant"
                && matches!(
                    turn["status"].as_str(),
                    Some("shown" | "speech_started" | "speech_completed" | "speech_interrupted")
                )
        })
        .filter_map(|turn| {
            let id = turn["turn_id"].as_str()?;
            let body = turn["content"].as_str()?;
            (!id.is_empty() && !body.trim().is_empty()).then(|| json!({"id":id,"text":body}))
        })
        .take(12)
        .collect();
    history.reverse();
    history
}

impl App {
    fn xr_review_available(&self) -> bool {
        self.view == AppView::Voice
            && self.online
            && self.has_session()
            && !self.recording
            && !self.record_start_pending
            && !self.transcribing
            && !self.question_recorder.active()
            && !self.voice_loop.active()
            && !self.teacher
            && self.delete_target.is_none()
            && self.forget_selection.is_none()
            && !self.activity_transition_pending()
            && !self.comparison_saving()
    }

    fn xr_can_send(&self) -> bool {
        !self.input_disabled()
            && !self.sending_request()
            && self.busy.is_empty()
            && !self.input.trim().is_empty()
            && !self.recording_draft.has_reviews()
    }

    pub fn xr_review_state(&self) -> String {
        let owner = self.forget_owner();
        let available = self.xr_review_available();
        json!({
            "lang": self.ui_language, "available": available,
            "scope": scope(&owner), "generation": owner.generation,
            "replies": if available { replies(&self.data["session"]["turns"]) } else { Vec::new() },
            "draft": if available { &self.input } else { "" },
            "canSend": available && self.xr_can_send(), "canStop": available && self.stop_available()
        }).to_string()
    }

    pub fn xr_review_action(&self, intent: &RoomIntent) -> Option<Action> {
        let owner = self.forget_owner();
        if !self.xr_review_available()
            || scope(&owner) != intent.scope
            || owner.generation != intent.generation
        {
            return None;
        }
        match intent.action.as_str() {
            "stop" if self.stop_available() => Some(Action::Stop),
            "send" if !hidden() && self.xr_can_send() && self.input == intent.draft => {
                Some(Action::Send)
            }
            _ => None,
        }
    }
}

fn parse_event(event: web_sys::Event) -> Option<RoomIntent> {
    let detail = js_sys::Reflect::get(event.as_ref(), &JsValue::from_str("detail")).ok()?;
    let raw = js_sys::JSON::stringify(&detail).ok()?.as_string()?;
    let intent: Value = serde_json::from_str(&raw).ok()?;
    Some(RoomIntent {
        action: text(&intent["action"]),
        scope: intent["scope"].as_str()?.to_owned(),
        generation: intent["generation"].as_i64()?,
        draft: intent["draft"].as_str()?.to_owned(),
    })
}

#[derive(Properties, PartialEq)]
pub struct Props {
    pub state: String,
    pub on_action: Callback<RoomIntent>,
}

#[function_component(XrReview)]
pub fn xr_review(props: &Props) -> Html {
    let node = use_node_ref();
    let room = node.clone();
    use_effect_with(props.on_action.clone(), move |action| {
        let element = room.cast::<web_sys::Element>();
        let notify = action.clone();
        let listener = Closure::wrap(Box::new(move |event: web_sys::Event| {
            if let Some(intent) = parse_event(event) {
                notify.emit(intent);
            }
        }) as Box<dyn FnMut(_)>);
        if let Some(element) = &element {
            let _ = element.add_event_listener_with_callback(
                "xr-review-action",
                listener.as_ref().unchecked_ref(),
            );
        }
        move || {
            if let Some(element) = &element {
                let _ = element.remove_event_listener_with_callback(
                    "xr-review-action",
                    listener.as_ref().unchecked_ref(),
                );
            }
        }
    });
    html! { <ai-tutor-xr-room ref={node} state={props.state.clone()} /> }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_excludes_unacknowledged_and_revoked_turns() {
        let turns: Vec<_> = [
            "generated",
            "shown",
            "cancelled",
            "speech_interrupted",
            "failed",
            "speech_completed",
        ]
        .into_iter()
        .map(|s| json!({"role":"assistant","content":"example","turn_id":s,"status":s}))
        .collect();
        let items = replies(&json!(turns));
        let statuses: Vec<_> = items.iter().map(|i| i["id"].as_str().unwrap()).collect();
        assert_eq!(
            statuses,
            ["shown", "speech_interrupted", "speech_completed"]
        );
    }
}
