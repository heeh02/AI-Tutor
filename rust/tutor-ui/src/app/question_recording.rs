//! Owns answer recording for a single learning question, including its start
//! ticket, server binding, release-before-start, timeout and review lifecycle.
use super::{App, Msg};
use crate::{
    api::{api, ApiResult},
    forget_preview_state::ForgetOwner,
    learning_question::{
        question_voice_supported, AnswerVoice, AnswerVoiceAction, QuestionCapture,
        QuestionRecording,
    },
    model::{AudioTicket, IntentGuard},
    motion_intent::MotionCancelReason,
    preview_browser::hidden,
    recording_draft::RecordingTicket,
};
use gloo_timers::callback::Timeout;
use serde_json::{json, Value};
use std::{cell::RefCell, rc::Rc};
use yew::{html::Scope, Callback, Context};

pub enum QuestionEvent {
    Stop(QuestionCapture),
    Cancel(QuestionCapture),
    Started(
        QuestionCapture,
        AudioTicket,
        Result<PendingRecording, String>,
    ),
    Stopped(QuestionCapture, AudioTicket, RecordingTicket, ApiResult),
    Timeout(QuestionCapture),
}

/// A successful start owns the microphone even if its Yew message is never delivered.
pub struct PendingRecording {
    binding: Option<RecordingTicket>,
    response: Value,
    discard: Callback<RecordingTicket>,
}

impl PendingRecording {
    fn new(response: Value, discard: Callback<RecordingTicket>) -> Self {
        Self {
            binding: RecordingTicket::parse(&response),
            response,
            discard,
        }
    }

    fn accept(mut self, capture: &QuestionCapture) -> Option<RecordingTicket> {
        if capture.matches_start(self.binding.as_ref()?, &self.response) {
            self.binding.take()
        } else {
            None
        }
    }
}

impl Drop for PendingRecording {
    fn drop(&mut self) {
        if let Some(binding) = self.binding.take() {
            self.discard.emit(binding);
        }
    }
}

#[derive(Default)]
pub(crate) struct QuestionRecorder {
    voice: AnswerVoice,
    binding: Option<RecordingTicket>,
    ticket: Option<AudioTicket>,
    timer: Option<Timeout>,
    release_pending: bool,
}

struct Page<'a> {
    link: &'a Scope<App>,
    owner: ForgetOwner,
    data: &'a Value,
    guard: &'a RefCell<IntentGuard>,
    english: bool,
}

fn capture_current(capture: &QuestionCapture, current: &ForgetOwner, data: &Value) -> bool {
    current.namespace == capture.owner.namespace
        && current.learner_id == capture.owner.learner_id
        && current.learner_epoch == capture.owner.learner_epoch
        && current.session_id == capture.owner.session_id
        && current.activity_id == capture.owner.activity_id
        && current.generation >= capture.owner.generation
        && data["session"]["status"] != "finished"
}

fn discard_question_recording(capture: &QuestionCapture, binding: RecordingTicket) {
    let Some(payload) = capture.bound_payload(&binding) else {
        return;
    };
    wasm_bindgen_futures::spawn_local(async move {
        let _ = api("/api/audio/record/discard", "POST", Some(payload)).await;
    });
}

impl QuestionRecorder {
    pub(crate) fn active(&self) -> bool {
        matches!(
            self.voice,
            AnswerVoice::Starting(_) | AnswerVoice::Recording(_) | AnswerVoice::Finalizing(_)
        )
    }
    pub(crate) fn voice(&self) -> &AnswerVoice {
        &self.voice
    }
    pub(super) fn reviewing(&self) -> bool {
        matches!(self.voice, AnswerVoice::Review(_))
    }
    pub(super) fn cancel(&mut self, guard: &RefCell<IntentGuard>) {
        let capture = self.voice.capture().cloned();
        if self.ticket.take().is_some() {
            guard.borrow_mut().invalidate();
        }
        self.timer = None;
        self.release_pending = false;
        if let Some(binding) = self.binding.take() {
            if let Some(capture) = capture {
                discard_question_recording(&capture, binding);
            }
        }
        self.voice = AnswerVoice::Idle;
    }
    pub(super) fn observe(
        &mut self,
        owner: &ForgetOwner,
        data: &Value,
        language: &str,
        guard: &RefCell<IntentGuard>,
    ) {
        if let Some(capture) = self.voice.capture() {
            let media_retired = self.binding.as_ref().is_some_and(|binding| {
                data["audio"]["recording_generation"]
                    .as_u64()
                    .is_some_and(|generation| {
                        generation > binding.recording_generation
                            || (generation == binding.recording_generation
                                && language != binding.language)
                    })
            });
            let expected_max = self
                .binding
                .as_ref()
                .and_then(|binding| i64::try_from(binding.session_generation).ok())
                .unwrap_or_else(|| capture.owner.generation.saturating_add(1));
            if !capture_current(capture, owner, data)
                || owner.generation > expected_max
                || media_retired
            {
                self.cancel(guard);
            }
        }
    }
    fn start(
        &mut self,
        link: &Scope<App>,
        guard: Rc<RefCell<IntentGuard>>,
        capture: QuestionCapture,
        microphone: Option<u32>,
    ) {
        guard.borrow_mut().invalidate();
        let ticket = guard.borrow().capture();
        self.ticket = Some(ticket.clone());
        self.voice = AnswerVoice::Starting(capture.clone());
        self.release_pending = false;
        let payload = capture.start_payload(microphone);
        link.send_future(async move {
            let result = async {
                api("/api/audio/playback/stop", "POST", Some(json!({}))).await?;
                if !guard.borrow().valid(&ticket) {
                    return Err(String::new());
                }
                api("/api/audio/record/start", "POST", Some(payload)).await
            }
            .await
            .and_then(|response| {
                let owner = capture.clone();
                let pending = PendingRecording::new(
                    response,
                    Callback::from(move |binding| {
                        discard_question_recording(&owner, binding);
                    }),
                );
                if guard.borrow().valid(&ticket) {
                    Ok(pending)
                } else {
                    Err(String::new())
                }
            });
            Msg::QuestionRecording(QuestionEvent::Started(capture, ticket, result))
        });
    }
    fn update(&mut self, page: &Page, event: QuestionEvent) -> Result<bool, String> {
        match event {
            QuestionEvent::Stop(capture) => {
                if self.voice.capture() != Some(&capture) {
                    return Ok(false);
                }
                if matches!(self.voice, AnswerVoice::Starting(_)) {
                    self.release_pending = true;
                    return Ok(false);
                }
                if !matches!(self.voice, AnswerVoice::Recording(_)) {
                    return Ok(false);
                }
                let (Some(ticket), Some(binding)) = (self.ticket.clone(), self.binding.clone())
                else {
                    return Ok(false);
                };
                if !page.guard.borrow().valid(&ticket)
                    || !capture_current(&capture, &page.owner, page.data)
                {
                    self.cancel(page.guard);
                    return Ok(true);
                }
                self.voice = AnswerVoice::Finalizing(capture.clone());
                self.timer = None;
                let Some(payload) = capture.bound_payload(&binding) else {
                    self.cancel(page.guard);
                    return Ok(true);
                };
                page.link.send_future(async move {
                    let result = api("/api/audio/record/stop", "POST", Some(payload)).await;
                    Msg::QuestionRecording(QuestionEvent::Stopped(capture, ticket, binding, result))
                });
            }
            QuestionEvent::Cancel(capture) => {
                if self.voice.capture() != Some(&capture) {
                    return Ok(false);
                }
                self.cancel(page.guard);
            }
            QuestionEvent::Started(capture, ticket, result) => {
                let same_capture = self.ticket.as_ref() == Some(&ticket)
                    && self.voice == AnswerVoice::Starting(capture.clone());
                if !same_capture
                    || !page.guard.borrow().valid(&ticket)
                    || !capture_current(&capture, &page.owner, page.data)
                    || hidden()
                {
                    if same_capture {
                        self.cancel(page.guard);
                    }
                    return Ok(same_capture);
                }
                match result {
                    Ok(pending) => {
                        let Some(binding) = pending.accept(&capture) else {
                            self.cancel(page.guard);
                            self.voice = AnswerVoice::Unavailable(capture);
                            return Ok(true);
                        };
                        self.binding = Some(binding);
                        self.voice = AnswerVoice::Recording(capture.clone());
                        let timeout_capture = capture.clone();
                        let link = page.link.clone();
                        self.timer = Some(Timeout::new(20_000, move || {
                            link.send_message(Msg::QuestionRecording(QuestionEvent::Timeout(
                                timeout_capture,
                            )))
                        }));
                        if self.release_pending {
                            page.link
                                .send_message(Msg::QuestionVoice(AnswerVoiceAction::Stop(capture)));
                        }
                        page.link.send_message(Msg::FetchState(true));
                    }
                    Err(error) => {
                        self.cancel(page.guard);
                        self.voice = AnswerVoice::Unavailable(capture);
                        return Err(error);
                    }
                }
            }
            QuestionEvent::Timeout(capture) => {
                if self.voice == AnswerVoice::Recording(capture.clone()) {
                    page.link
                        .send_message(Msg::QuestionVoice(AnswerVoiceAction::Stop(capture)));
                }
                return Ok(false);
            }
            QuestionEvent::Stopped(capture, ticket, binding, result) => {
                let same_capture = self.ticket.as_ref() == Some(&ticket)
                    && self.binding.as_ref() == Some(&binding)
                    && self.voice == AnswerVoice::Finalizing(capture.clone());
                if !same_capture
                    || !page.guard.borrow().valid(&ticket)
                    || !capture_current(&capture, &page.owner, page.data)
                    || hidden()
                {
                    if same_capture {
                        self.cancel(page.guard);
                    }
                    return Ok(same_capture);
                }
                let review = result
                    .as_ref()
                    .ok()
                    .and_then(|value| QuestionRecording::from_final(&capture, &binding, value));
                if let Some(review) = review {
                    self.ticket = None;
                    self.voice = AnswerVoice::Review(review);
                } else {
                    self.cancel(page.guard);
                    self.voice = AnswerVoice::Unavailable(capture);
                    let error = result.err().filter(|message| !message.is_empty()).unwrap_or_else(|| if page.english {
                        "This recording could not be confirmed for the current question. Your text draft is kept."
                    } else { "未能确认这段录音属于当前题目，文字草稿仍保留。" }.into());
                    page.link.send_message(Msg::FetchState(true));
                    return Err(error);
                }
                page.link.send_message(Msg::FetchState(true));
            }
        }
        Ok(true)
    }
}

impl App {
    pub(super) fn question_voice_action(
        &mut self,
        ctx: &Context<Self>,
        action: AnswerVoiceAction,
    ) -> bool {
        match action {
            AnswerVoiceAction::Start(capture) => {
                if !question_voice_supported(&self.data["capabilities"])
                    || capture.owner != self.forget_owner()
                    || !self.online
                    || hidden()
                    || !self.busy.is_empty()
                    || self.activity_transition_pending()
                    || self.recording
                    || self.record_start_pending
                    || self.transcribing
                    || self.question_recorder.active()
                    || self.question_recorder.reviewing()
                    || self.sending_request()
                    || self.submission_unresolved()
                    || self.comparison_saving()
                    || self.recording_draft.has_reviews()
                    || self.data["session"]["status"] == "finished"
                {
                    return false;
                }
                self.question_recorder.cancel(&self.guard);
                self.pause_voice_loop(ctx, "user");
                self.stop_motion(ctx, MotionCancelReason::Preempted);
                self.close_segment_speech(ctx, "user");
                self.stop_browser_audio();
                self.recording_draft.revoke_receipts();
                self.error.clear();
                self.question_recorder.start(
                    ctx.link(),
                    self.guard.clone(),
                    capture,
                    self.microphone_id.parse().ok(),
                );
                true
            }
            AnswerVoiceAction::Stop(capture) => {
                self.question_event(ctx, QuestionEvent::Stop(capture))
            }
            AnswerVoiceAction::Cancel(capture) => {
                self.question_event(ctx, QuestionEvent::Cancel(capture))
            }
        }
    }
    pub(super) fn question_event(&mut self, ctx: &Context<Self>, event: QuestionEvent) -> bool {
        let page = Page {
            link: ctx.link(),
            guard: &self.guard,
            owner: self.forget_owner(),
            data: &self.data,
            english: self.ui_language == "en",
        };
        match self.question_recorder.update(&page, event) {
            Ok(render) => render,
            Err(error) => {
                self.error = error;
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_undelivered_start_discards_its_recording_unless_the_question_claims_it() {
        let capture = QuestionCapture {
            owner: ForgetOwner {
                namespace: "real".into(),
                learner_id: "profile".into(),
                learner_epoch: 2,
                session_id: "session".into(),
                activity_id: "activity".into(),
                generation: 5,
            },
            question: json!({"event_id":"q","event_version":1}),
            previous: None,
            capture_id: "capture".into(),
        };
        let binding = RecordingTicket {
            session_id: "session".into(),
            session_generation: 6,
            recording_generation: 8,
            language: "en".into(),
        };
        let response = capture.bound_payload(&binding).unwrap();
        let discarded = Rc::new(RefCell::new(Vec::new()));
        let discard = Callback::from({
            let discarded = discarded.clone();
            move |ticket| discarded.borrow_mut().push(ticket)
        });

        let event = QuestionEvent::Started(
            capture.clone(),
            IntentGuard::default().capture(),
            Ok(PendingRecording::new(response.clone(), discard.clone())),
        );
        drop(event);
        assert_eq!(*discarded.borrow(), vec![binding.clone()]);

        let accepted = PendingRecording::new(response.clone(), discard.clone()).accept(&capture);
        assert_eq!(accepted, Some(binding.clone()));
        assert_eq!(discarded.borrow().len(), 1);

        let mut mismatched = response;
        mismatched["answer_target"]["question"]["event_id"] = json!("different");
        assert!(PendingRecording::new(mismatched, discard)
            .accept(&capture)
            .is_none());
        assert_eq!(*discarded.borrow(), vec![binding.clone(), binding]);
    }

    #[test]
    fn a_starting_capture_accepts_its_own_generation_and_retires_on_the_next_change() {
        let mut owner = ForgetOwner {
            namespace: "real".into(),
            learner_id: "profile".into(),
            learner_epoch: 4,
            session_id: "session".into(),
            activity_id: "activity".into(),
            generation: 10,
        };
        let capture = QuestionCapture {
            owner: owner.clone(),
            question: json!({"id":"question"}),
            previous: None,
            capture_id: "capture".into(),
        };
        let guard = RefCell::new(IntentGuard::default());
        let ticket = guard.borrow().capture();
        let mut recorder = QuestionRecorder {
            voice: AnswerVoice::Starting(capture),
            ticket: Some(ticket.clone()),
            release_pending: true,
            ..Default::default()
        };
        let state = json!({"session":{"status":"active"}});
        owner.generation += 1;
        recorder.observe(&owner, &state, "en", &guard);
        assert!(recorder.active());
        assert!(guard.borrow().valid(&ticket));

        owner.generation += 1;
        recorder.observe(&owner, &state, "en", &guard);
        assert_eq!(recorder.voice(), &AnswerVoice::Idle);
        assert!(!recorder.release_pending);
        assert!(!guard.borrow().valid(&ticket));
    }
}
