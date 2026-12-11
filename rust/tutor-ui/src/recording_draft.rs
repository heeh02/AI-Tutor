//! Bound recording results and two explicit, bounded text-review slots.
use crate::model::{restore_failed_input, AudioTicket};
use serde_json::{json, Value};
use yew::Callback;

pub const MAX_DRAFT_CHARS: usize = 4000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordingTicket {
    pub session_id: String,
    pub session_generation: u64,
    pub language: String,
    pub recording_generation: u64,
}
impl RecordingTicket {
    pub fn parse(value: &Value) -> Option<Self> {
        let session_id = value["session_id"].as_str()?.to_owned();
        let language = value["language"].as_str()?.to_owned();
        let recording_generation = value["recording_generation"].as_u64()?;
        if session_id.is_empty()
            || !matches!(language.as_str(), "zh" | "zh-CN" | "en" | "en-US")
            || recording_generation == 0
        {
            return None;
        }
        Some(Self {
            session_id,
            session_generation: value["session_generation"].as_u64()?,
            language,
            recording_generation,
        })
    }
    pub fn payload(&self) -> Value {
        json!({"session_id":self.session_id,"session_generation":self.session_generation,
            "language":self.language,"recording_generation":self.recording_generation})
    }
}
/// Owns a successful microphone start until the active page claims the response.
pub struct PendingRecording {
    binding: Option<RecordingTicket>,
    response: Value,
    discard: Callback<RecordingTicket>,
}

impl PendingRecording {
    pub fn receive(
        response: Value,
        current: bool,
        discard: Callback<RecordingTicket>,
    ) -> Result<Self, String> {
        let pending = Self {
            binding: RecordingTicket::parse(&response),
            response,
            discard,
        };
        if current {
            Ok(pending)
        } else {
            Err(String::new())
        }
    }

    pub fn claim(mut self) -> Option<(RecordingTicket, Value)> {
        Some((self.binding.take()?, self.response.take()))
    }

    pub fn claim_if(
        self,
        matches: impl FnOnce(&RecordingTicket, &Value) -> bool,
    ) -> Option<(RecordingTicket, Value)> {
        if matches(self.binding.as_ref()?, &self.response) {
            self.claim()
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

#[derive(Clone)]
struct RecordingStart {
    intent: AudioTicket,
    revision: u64,
    was_empty: bool,
}
#[derive(Clone)]
pub struct SubmittedDraft {
    pub text: String,
    revision: u64,
    session: String,
    owner_revision: u64,
}
#[derive(Clone, Copy, PartialEq)]
pub enum ReviewKind {
    Transcript,
    Submission,
    Replaced,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReceiptState {
    Verified,
    Expired,
    #[default]
    Unsupported,
    Unverified,
    Carried,
}

#[derive(Clone)]
struct HeldFinal {
    binding: RecordingTicket,
    original: String,
    expired: bool,
}

#[derive(Debug, PartialEq)]
pub enum FinalText {
    AutoSubmit(String),
    Held,
    Empty,
    Stale,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum DraftOrigin {
    #[default]
    Typed,
    Reviewed,
    Transcript {
        receipt: String,
        binding: RecordingTicket,
        learner_epoch: i64,
    },
}

#[derive(Default)]
pub struct RecordingDraft {
    revision: u64,
    owner_revision: u64,
    session: String,
    learner: String,
    generation: u64,
    language: String,
    start: Option<RecordingStart>,
    binding: Option<RecordingTicket>,
    transcript: Option<String>,
    held_final: Option<HeldFinal>,
    displaced: Option<(String, DraftOrigin)>,
    review_origin: DraftOrigin,
    composer_origin: DraftOrigin,
    unsent_backup: Option<String>,
    pending_copy: Option<(String, SubmittedDraft)>,
}
impl RecordingDraft {
    pub fn reset_composer_origin(&mut self) {
        self.composer_origin = DraftOrigin::Typed;
    }
    pub fn mark_reviewed_text(&mut self) {
        self.composer_origin = DraftOrigin::Reviewed;
    }
    pub fn composer_has_reviewed_text(&self) -> bool {
        self.composer_origin != DraftOrigin::Typed
    }
    pub fn input_origin(&self, sid: &str, generation: u64, learner_epoch: i64) -> Value {
        match &self.composer_origin {
            DraftOrigin::Typed => json!({"kind":"typed"}),
            DraftOrigin::Transcript {
                receipt,
                binding,
                learner_epoch: epoch,
            } if binding.session_id == sid
                && binding.session_generation == generation
                && binding.language == self.language
                && *epoch == learner_epoch =>
            {
                json!({"kind":"confirmed_transcript","receipt_id":receipt})
            }
            _ => json!({"kind":"reviewed_text"}),
        }
    }
    pub fn original_transcript(&self) -> Option<&str> {
        self.held_final.as_ref().map(|held| held.original.as_str())
    }

    pub fn receipt_state(&self, supported: bool, learner_epoch: i64) -> ReceiptState {
        let Some(held) = &self.held_final else {
            return ReceiptState::Carried;
        };
        if held.expired
            || held.binding.session_id != self.session
            || held.binding.session_generation != self.generation
            || held.binding.language != self.language
        {
            return ReceiptState::Expired;
        }
        if !supported {
            return ReceiptState::Unsupported;
        }
        match &self.review_origin {
            DraftOrigin::Transcript {
                learner_epoch: original_epoch,
                ..
            } if *original_epoch == learner_epoch => ReceiptState::Verified,
            DraftOrigin::Transcript { .. } => ReceiptState::Expired,
            _ => ReceiptState::Unverified,
        }
    }

    /// The receipt and the original words must come from the very same
    /// successful stop. A delayed stop cannot stamp another held review.
    pub fn bind_review_receipt(&mut self, binding: &RecordingTicket, response: &Value) {
        let Some(held) = &self.held_final else {
            return;
        };
        if matches!(self.review_origin, DraftOrigin::Transcript { .. })
            || held.expired
            || &held.binding != binding
            || RecordingTicket::parse(response).as_ref() != Some(binding)
            || !response["error"].is_null()
            || response["text"].as_str() != Some(held.original.as_str())
            || held.original.trim().is_empty()
            || held.original.chars().count() > MAX_DRAFT_CHARS
        {
            return;
        }
        if let (Some(receipt), Some(epoch)) = (
            response["transcript_receipt_id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 96 && s.is_ascii()),
            response["transcript_learner_epoch"]
                .as_i64()
                .filter(|e| *e >= 0),
        ) {
            self.review_origin = DraftOrigin::Transcript {
                receipt: receipt.into(),
                binding: binding.clone(),
                learner_epoch: epoch,
            };
        }
    }

    /// Keep accepted draft words editable. A revoked receipt never regains
    /// authority when the same language or generation reappears.
    pub fn revoke_receipts(&mut self) {
        if let Some(held) = self.held_final.as_mut() {
            held.expired = true;
        }
        for origin in [&mut self.review_origin, &mut self.composer_origin] {
            if matches!(origin, DraftOrigin::Transcript { .. }) {
                *origin = DraftOrigin::Reviewed;
            }
        }
        if let Some((_, origin)) = &mut self.displaced {
            if matches!(origin, DraftOrigin::Transcript { .. }) {
                *origin = DraftOrigin::Reviewed;
            }
        }
    }

    /// The stop acknowledgement may lead the next whole-state poll. A lower
    /// observed recording token alone does not revoke a fresh local receipt.
    pub fn observe_receipts(&mut self, learner_epoch: i64, recording_generation: Option<u64>) {
        let stale = |origin: &DraftOrigin| {
            matches!(origin,DraftOrigin::Transcript{binding,learner_epoch:epoch,..}
            if *epoch!=learner_epoch || recording_generation.is_some_and(|recording| recording>binding.recording_generation))
        };
        if stale(&self.review_origin) {
            if let Some(held) = self.held_final.as_mut() {
                held.expired = true;
            }
            self.review_origin = DraftOrigin::Reviewed;
        }
        if stale(&self.composer_origin) {
            self.composer_origin = DraftOrigin::Reviewed;
        }
        if let Some((_, origin)) = &mut self.displaced {
            if stale(origin) {
                *origin = DraftOrigin::Reviewed;
            }
        }
    }
    pub fn edited(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
    /// State can observe our own cancel/bump before the start ACK. Only that
    /// ACK identifies the new recording; a higher generation alone cannot
    /// cancel an as-yet-unbound start.
    pub fn observe(
        &mut self,
        session: &str,
        learner: &str,
        generation: u64,
        language: &str,
    ) -> bool {
        if self.session != session || self.learner != learner {
            let active = self.start.is_some();
            *self = Self {
                revision: self.revision.wrapping_add(1),
                owner_revision: self.owner_revision.wrapping_add(1),
                session: session.into(),
                learner: learner.into(),
                generation,
                language: language.into(),
                ..Self::default()
            };
            return active;
        }
        if generation >= self.generation {
            if generation != self.generation || language != self.language {
                self.revoke_receipts();
            }
            self.generation = generation;
            self.language = language.into();
        }
        let stale = self.binding.as_ref().is_some_and(|binding| {
            binding.session_generation < self.generation
                || (binding.session_generation == self.generation
                    && binding.language != self.language)
        });
        if stale {
            let active = self.start.is_some();
            self.cancel_recording();
            return active;
        }
        false
    }
    pub fn expected_generation(&self, session: &str, snapshot: u64) -> u64 {
        if session == self.session {
            self.generation.max(snapshot)
        } else {
            snapshot
        }
    }
    pub fn begin(&mut self, intent: AudioTicket, current: &str) -> bool {
        if self.start.is_some() || self.transcript.is_some() || intent.session_id != self.session {
            return false;
        }
        self.revoke_receipts();
        self.start = Some(RecordingStart {
            intent,
            revision: self.revision,
            was_empty: current.is_empty(),
        });
        self.binding = None;
        true
    }
    pub fn is_start(&self, intent: &AudioTicket) -> bool {
        self.start
            .as_ref()
            .is_some_and(|start| &start.intent == intent)
    }
    pub fn waiting_for_start(&self, intent: &AudioTicket) -> bool {
        self.binding.is_none() && self.is_start(intent)
    }
    pub fn bind(&mut self, intent: &AudioTicket, binding: RecordingTicket) -> bool {
        if !self.is_start(intent)
            || binding.session_id != self.session
            || binding.session_generation < self.generation
            || (binding.session_generation == self.generation && binding.language != self.language)
        {
            return false;
        }
        self.generation = binding.session_generation;
        self.language = binding.language.clone();
        self.binding = Some(binding);
        true
    }
    pub fn active_binding(&self) -> Option<RecordingTicket> {
        self.start.as_ref()?;
        self.binding.clone()
    }
    pub fn matches(&self, intent: &AudioTicket, binding: &RecordingTicket) -> bool {
        self.is_start(intent) && self.binding.as_ref() == Some(binding)
    }
    pub fn cancel_recording(&mut self) {
        self.start = None;
        self.binding = None;
        // Already accepted text is a user-owned draft, not an active capture.
        // Preserve both review slots until an explicit action or owner change.
    }
    pub fn finish(
        &mut self,
        intent: &AudioTicket,
        binding: &RecordingTicket,
        text: String,
        current: &str,
        continuous_ready: bool,
    ) -> FinalText {
        if !self.matches(intent, binding) {
            return FinalText::Stale;
        }
        let start = self.start.take().unwrap();
        self.binding = None;
        if text.trim().is_empty() {
            return FinalText::Empty;
        }
        // Only a validated speech-end event in the explicit voice loop can
        // grant this permission. Manual recordings always stay in review.
        if continuous_ready
            && start.was_empty
            && start.revision == self.revision
            && current.is_empty()
            && self.unsent_backup.is_none()
            && !text.trim().is_empty()
            && text.chars().count() <= MAX_DRAFT_CHARS
        {
            FinalText::AutoSubmit(text)
        } else {
            self.held_final = Some(HeldFinal {
                binding: binding.clone(),
                original: text.clone(),
                expired: false,
            });
            self.transcript = Some(text);
            self.review_origin = DraftOrigin::Reviewed;
            FinalText::Held
        }
    }
    pub fn submitted(&self, text: String) -> SubmittedDraft {
        SubmittedDraft {
            text,
            revision: self.revision,
            session: self.session.clone(),
            owner_revision: self.owner_revision,
        }
    }
    /// A transport failure does not authorize replay or even displaying a
    /// potentially withdrawn source. This tab keeps an isolated copy until
    /// the original operation is resolved. Independent editor text stays put.
    pub fn failed_bound_submission(
        &mut self,
        nonce: &str,
        submitted: SubmittedDraft,
        _current: &mut String,
    ) -> bool {
        if nonce.is_empty()
            || submitted.session != self.session
            || submitted.owner_revision != self.owner_revision
            || self.pending_copy.is_some()
        {
            return false;
        }
        self.pending_copy = Some((nonce.to_owned(), submitted));
        true
    }

    /// Only a definitive rejection of this exact, original write can return
    /// the words to the editable review. Unknown/duplicate/read errors cannot.
    pub fn restore_rejected_submission(&mut self, nonce: &str, current: &mut String) -> bool {
        if self.pending_copy.as_ref().is_none_or(|(id, _)| id != nonce) {
            return false;
        }
        let (_, submitted) = self.pending_copy.take().expect("matched pending copy");
        self.restore_unsent(submitted, current)
    }

    pub fn retire_submission(&mut self, nonce: &str, _current: &mut String) -> bool {
        if self.pending_copy.as_ref().is_none_or(|(id, _)| id != nonce) {
            return false;
        }
        self.pending_copy = None;
        true
    }

    fn restore_unsent(&mut self, submitted: SubmittedDraft, current: &mut String) -> bool {
        if submitted.session != self.session || submitted.owner_revision != self.owner_revision {
            return false;
        }
        if current.is_empty() && self.revision == submitted.revision {
            restore_failed_input(current, submitted.text);
            self.mark_reviewed_text();
            self.edited();
            return true;
        }
        if self.unsent_backup.is_some() {
            return false;
        }
        self.unsent_backup = Some(submitted.text);
        true
    }
    pub fn review(&self, kind: ReviewKind) -> Option<&str> {
        match kind {
            ReviewKind::Transcript => self.transcript.as_deref(),
            ReviewKind::Submission => self.unsent_backup.as_deref(),
            ReviewKind::Replaced => self.displaced.as_ref().map(|(text, _)| text.as_str()),
        }
    }
    pub fn edit_transcript(&mut self, text: String) -> bool {
        let Some(transcript) = self.transcript.as_mut() else {
            return false;
        };
        *transcript = text;
        true
    }
    /// Carry reviewed text into a verified new activity after its owner reset.
    /// A recording, unknown submission or newly edited review owns its slot.
    pub fn restore_activity_transcript(
        &mut self,
        session: &str,
        learner: &str,
        text: Option<&str>,
    ) -> bool {
        if session.is_empty()
            || self.session != session
            || learner.is_empty()
            || self.learner != learner
            || self.start.is_some()
            || self.binding.is_some()
            || self.has_reviews()
            || self.displaced.is_some()
        {
            return false;
        }
        self.held_final = None;
        self.transcript = text.map(str::to_owned);
        self.review_origin = DraftOrigin::Reviewed;
        true
    }
    /// Consume the reviewed text for one explicit send. A separate draft
    /// requires its own keep/replace/append choice first.
    pub fn confirm_transcript(&mut self, current: &str) -> Result<Option<String>, ()> {
        if !current.is_empty() || self.unsent_backup.is_some() {
            return Ok(None);
        }
        self.adopt(ReviewKind::Transcript, false, current)
    }
    pub fn confirm_review(
        &mut self,
        current: &str,
        supported: bool,
        learner_epoch: i64,
    ) -> Result<Option<String>, ()> {
        if self.receipt_state(supported, learner_epoch) != ReceiptState::Verified {
            return Ok(None);
        }
        self.confirm_transcript(current)
    }
    pub fn has_reviews(&self) -> bool {
        self.transcript.is_some() || self.unsent_backup.is_some()
    }
    pub fn blocks_navigation(&self, current: &str) -> bool {
        !current.is_empty() || self.has_reviews() || self.displaced.is_some()
    }
    pub fn dismiss(&mut self, kind: ReviewKind) {
        match kind {
            ReviewKind::Transcript => {
                self.transcript = None;
                self.held_final = None;
                self.review_origin = DraftOrigin::Reviewed;
            }
            ReviewKind::Submission => self.unsent_backup = None,
            ReviewKind::Replaced => self.displaced = None,
        }
    }
    pub fn adopt_review(
        &mut self,
        kind: ReviewKind,
        append: bool,
        current: &str,
        supported: bool,
        learner_epoch: i64,
    ) -> Result<Option<String>, ()> {
        if kind == ReviewKind::Transcript
            && self.receipt_state(supported, learner_epoch) != ReceiptState::Verified
        {
            self.review_origin = DraftOrigin::Reviewed;
        }
        self.adopt(kind, append, current)
    }

    /// Adoption changes only the editable composer and never submits a turn.
    pub fn adopt(
        &mut self,
        kind: ReviewKind,
        append: bool,
        current: &str,
    ) -> Result<Option<String>, ()> {
        let Some(text) = self.review(kind) else {
            return Ok(None);
        };
        if text.trim().is_empty() {
            return Ok(None);
        }
        let value = if append && !current.is_empty() {
            format!("{current}\n{text}")
        } else {
            text.to_owned()
        };
        if value.chars().count() > MAX_DRAFT_CHARS {
            return Err(());
        }
        if kind == ReviewKind::Replaced {
            let (_, origin) = self.displaced.take().expect("checked the displaced review");
            if append && !current.is_empty() {
                self.composer_origin = DraftOrigin::Reviewed;
            } else {
                let previous_origin = std::mem::replace(&mut self.composer_origin, origin);
                if !current.is_empty() {
                    self.displaced = Some((current.to_owned(), previous_origin));
                }
            }
            return Ok(Some(value));
        }
        if !append && !current.is_empty() {
            if self.displaced.is_some() {
                return Ok(None);
            }
            self.displaced = Some((current.to_owned(), self.composer_origin.clone()));
        }
        self.composer_origin = if kind == ReviewKind::Transcript && (!append || current.is_empty())
        {
            self.review_origin.clone()
        } else {
            DraftOrigin::Reviewed
        };
        self.dismiss(kind);
        Ok(Some(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn intent(epoch: u64) -> AudioTicket {
        AudioTicket {
            epoch,
            session_id: "A".into(),
        }
    }
    fn binding(generation: u64, recording: u64) -> RecordingTicket {
        RecordingTicket {
            session_id: "A".into(),
            session_generation: generation,
            language: "zh".into(),
            recording_generation: recording,
        }
    }
    fn final_response(binding: &RecordingTicket, text: &str, receipt: &str, epoch: i64) -> Value {
        let mut value = binding.payload();
        value["text"] = json!(text);
        value["transcript_receipt_id"] = json!(receipt);
        value["transcript_learner_epoch"] = json!(epoch);
        value
    }
    fn draft(current: &str) -> RecordingDraft {
        let mut state = RecordingDraft::default();
        state.observe("A", "learner-a", 4, "zh");
        assert!(state.begin(intent(1), current));
        assert!(state.bind(&intent(1), binding(5, 10)));
        state
    }
    #[test]
    fn a_late_start_discards_only_its_own_ticket_while_a_new_recording_waits() {
        use std::{cell::RefCell, rc::Rc};
        let discarded = Rc::new(RefCell::new(Vec::new()));
        let discard = Callback::from({
            let discarded = discarded.clone();
            move |ticket: RecordingTicket| discarded.borrow_mut().push(ticket.payload())
        });

        let mut state = RecordingDraft::default();
        state.observe("A", "learner-a", 4, "zh");
        assert!(state.begin(intent(1), ""));
        let first = binding(5, 10);
        let message = PendingRecording::receive(first.payload(), true, discard.clone()).unwrap();
        state.cancel_recording();
        assert!(state.begin(intent(2), ""));
        assert!(!state.waiting_for_start(&intent(1)));
        drop(message);
        assert_eq!(*discarded.borrow(), vec![first.payload()]);
        assert!(state.waiting_for_start(&intent(2)));

        let second = binding(6, 11);
        let mut echo = second.payload();
        echo["voice_loop"] = json!({"loop_epoch": 3});
        let claimed = PendingRecording::receive(echo.clone(), true, discard.clone())
            .unwrap()
            .claim();
        assert_eq!(claimed, Some((second.clone(), echo)));
        assert!(state.bind(&intent(2), second.clone()));
        assert!(!state.waiting_for_start(&intent(2)));
        assert_eq!(state.active_binding(), Some(second.clone()));

        // An HTTP response that arrives after invalidation is discarded before
        // it can be queued to the component (including after unmount).
        let retired = binding(5, 9);
        assert!(PendingRecording::receive(retired.payload(), false, discard).is_err());
        assert_eq!(
            *discarded.borrow(),
            vec![first.payload(), retired.payload()]
        );
        assert_eq!(state.active_binding(), Some(second));
    }

    #[test]
    fn activity_carry_requires_an_observed_empty_owner_and_preserves_review_choices() {
        let mut state = draft("");
        assert!(!state.restore_activity_transcript("A", "learner-a", Some("other")));
        state.observe("B", "learner-a", 0, "zh");
        assert!(!state.restore_activity_transcript("A", "learner-a", Some("wrong session")));
        assert!(!state.restore_activity_transcript("B", "learner-b", Some("wrong owner")));
        assert!(state.restore_activity_transcript("B", "learner-a", Some(" 让小鲸鱼去找月亮\n")));
        assert_eq!(
            state.review(ReviewKind::Transcript),
            Some(" 让小鲸鱼去找月亮\n")
        );
        assert!(state.edit_transcript(String::new()));
        assert!(!state.restore_activity_transcript(
            "B",
            "learner-a",
            Some("must not replace a cleared review")
        ));
        assert_eq!(state.review(ReviewKind::Transcript), Some(""));
        state.dismiss(ReviewKind::Transcript);
        let submitted = state.submitted("unsent".into());
        let mut independent = "my new draft".into();
        assert!(state.restore_unsent(submitted, &mut independent));
        assert!(!state.restore_activity_transcript("B", "learner-a", None));
        assert_eq!(state.review(ReviewKind::Submission), Some("unsent"));
    }
    #[test]
    fn manual_final_in_an_empty_composer_is_editable_and_confirmed_only_once() {
        let mut state = draft("");
        let binding = binding(5, 10);
        let corrected = "让小鲸鱼去找月亮";
        assert_eq!(
            state.finish(&intent(1), &binding, "让小金鱼去找月亮".into(), "", false),
            FinalText::Held
        );
        assert!(!state.begin(intent(2), ""));
        assert!(state.edit_transcript(corrected.into()));
        assert_eq!(
            state.finish(&intent(1), &binding, "迟到的原转写".into(), "", false),
            FinalText::Stale
        );
        assert_eq!(state.review(ReviewKind::Transcript), Some(corrected));
        assert_eq!(state.confirm_transcript(""), Ok(Some(corrected.into())));
        assert_eq!(state.confirm_transcript(""), Ok(None));
        assert!(!state.edit_transcript("迟到的编辑".into()));
    }
    #[test]
    fn corrected_asr_uses_only_its_bound_receipt_and_mixed_or_moved_text_is_reviewed() {
        let mut recording = draft("");
        let binding = binding(5, 10);
        assert_eq!(recording.input_origin("A", 5, 3), json!({"kind":"typed"}));
        assert_eq!(
            recording.finish(&intent(1), &binding, "original".into(), "", false),
            FinalText::Held
        );
        recording.bind_review_receipt(&binding, &final_response(&binding, "original", "r1", 3));
        recording.edit_transcript("  小鲸鱼\n".into());
        assert_eq!(
            recording.confirm_transcript("").unwrap().as_deref(),
            Some("  小鲸鱼\n")
        );
        assert_eq!(
            recording.input_origin("A", 5, 3),
            json!({"kind":"confirmed_transcript","receipt_id":"r1"})
        );
        for (sid, gen_id, epoch) in [("B", 5, 3), ("A", 6, 3), ("A", 5, 4)] {
            assert_eq!(
                recording.input_origin(sid, gen_id, epoch),
                json!({"kind":"reviewed_text"})
            );
        }
        assert!(recording.begin(intent(2), "typed"));
        assert!(recording.bind(&intent(2), binding.clone()));
        recording.finish(&intent(2), &binding, "second".into(), "typed", false);
        recording.bind_review_receipt(&binding, &final_response(&binding, "second", "r2", 3));
        assert_eq!(
            recording
                .adopt(ReviewKind::Transcript, true, "typed")
                .unwrap()
                .as_deref(),
            Some("typed\nsecond")
        );
        assert_eq!(
            recording.input_origin("A", 5, 3),
            json!({"kind":"reviewed_text"})
        );
    }
    #[test]
    fn typed_drafts_survive_recording_edits_and_require_a_choice() {
        let cases: [(&str, &[&str]); 3] = [
            ("原有草稿", &[]),
            ("", &["录音时写的字"]),
            ("原有草稿", &["", "清空后又写的字"]),
        ];
        for (original, edits) in cases {
            let mut state = draft(original);
            let mut current = original.to_owned();
            for &edit in edits {
                state.edited();
                current = edit.to_owned();
            }
            assert_eq!(
                state.finish(&intent(1), &binding(5, 10), "转写".into(), &current, false),
                FinalText::Held
            );
            assert!(state.edit_transcript("改好的转写".into()));
            assert_eq!(state.confirm_transcript(&current), Ok(None));
            assert_eq!(state.review(ReviewKind::Transcript), Some("改好的转写"));
            assert_eq!(
                state.adopt(ReviewKind::Transcript, true, &current),
                Ok(Some(format!("{current}\n改好的转写")))
            );
            assert_eq!(state.confirm_transcript(""), Ok(None));
        }
    }
    #[test]
    fn keeping_or_replacing_a_draft_completes_review_without_submitting_it() {
        let current = "手写草稿";
        let mut kept = draft(current);
        kept.finish(&intent(1), &binding(5, 10), "转写".into(), current, false);
        kept.dismiss(ReviewKind::Transcript);
        assert_eq!(kept.adopt(ReviewKind::Transcript, false, current), Ok(None));
        assert!(kept.begin(intent(2), current)); // Re-record with the same handwritten text.
        assert_eq!(
            kept.finish(&intent(1), &binding(5, 10), "旧转写".into(), current, false),
            FinalText::Stale
        );

        let mut replaced = draft(current);
        replaced.finish(&intent(1), &binding(5, 10), "转写".into(), current, false);
        assert_eq!(
            replaced.adopt(ReviewKind::Transcript, false, current),
            Ok(Some("转写".into()))
        );
        assert_eq!(replaced.confirm_transcript(""), Ok(None));
    }
    #[test]
    fn continuous_speech_end_returns_only_an_unchanged_final_for_auto_submission() {
        let mut state = draft("");
        assert_eq!(
            state.finish(&intent(1), &binding(5, 10), "识别结果".into(), "", true),
            FinalText::AutoSubmit("识别结果".into())
        );
        assert!(!state.has_reviews());
        for original in ["已有草稿", ""] {
            let mut state = draft(original);
            state.edited();
            state.edited(); // Edited, then cleared again.
            assert_eq!(
                state.finish(&intent(1), &binding(5, 10), "识别结果".into(), "", true),
                FinalText::Held
            );
            assert_eq!(state.review(ReviewKind::Transcript), Some("识别结果"));
        }
    }
    #[test]
    fn own_generation_poll_before_start_ack_does_not_revoke_the_recording() {
        let mut state = RecordingDraft::default();
        state.observe("A", "learner-a", 4, "zh");
        state.begin(intent(1), "");
        assert!(!state.observe("A", "learner-a", 5, "zh"));
        assert!(state.bind(&intent(1), binding(5, 10)));
        assert!(!state.observe("A", "learner-a", 4, "zh")); // Late pre-start state cannot roll back the ACK.
        assert_eq!(state.expected_generation("A", 4), 5);
        assert!(state.matches(&intent(1), &binding(5, 10)));
    }
    #[test]
    fn later_generation_language_or_owner_rejects_old_ack_and_final() {
        let mut state = RecordingDraft::default();
        state.observe("A", "learner-a", 4, "zh");
        state.begin(intent(1), "");
        state.observe("A", "learner-a", 6, "en");
        assert!(!state.bind(&intent(1), binding(5, 10)));
        let mut state = draft("");
        assert!(state.observe("A", "learner-a", 6, "en"));
        assert_eq!(
            state.finish(&intent(1), &binding(5, 10), "迟到".into(), "", false),
            FinalText::Stale
        );
        let mut state = draft("");
        assert!(state.observe("B", "learner-b", 5, "zh"));
        state.observe("A", "learner-a", 5, "zh");
        assert!(!state.bind(&intent(1), binding(5, 10)));
    }
    #[test]
    fn old_final_cannot_consume_a_new_capture_and_bound_payload_is_complete() {
        let mut state = draft("");
        state.cancel_recording();
        assert!(state.begin(intent(2), ""));
        assert!(state.bind(&intent(2), binding(6, 11)));
        assert_eq!(
            state.finish(&intent(1), &binding(5, 10), "旧结果".into(), "", false),
            FinalText::Stale
        );
        assert_eq!(
            state.finish(&intent(2), &binding(6, 10), "错误录音代次".into(), "", true),
            FinalText::Stale
        );
        assert!(state.matches(&intent(2), &binding(6, 11)));
        assert_eq!(
            RecordingTicket::parse(&binding(6, 11).payload()),
            Some(binding(6, 11))
        );
        assert!(
            RecordingTicket::parse(&json!({"session_id":"A","recording_generation":11})).is_none()
        );
    }
    #[test]
    fn transcript_and_unsent_backup_have_independent_review_slots() {
        let mut state = draft("已有草稿");
        state.finish(
            &intent(1),
            &binding(5, 10),
            "转写".into(),
            "已有草稿",
            false,
        );
        let submitted = state.submitted("发送原文".into());
        state.edited();
        let mut current = "新编辑".to_owned();
        state.restore_unsent(submitted, &mut current);
        assert_eq!(current, "新编辑");
        assert_eq!(state.review(ReviewKind::Transcript), Some("转写"));
        assert_eq!(state.review(ReviewKind::Submission), Some("发送原文"));
        assert_eq!(state.confirm_transcript(""), Ok(None));
        assert_eq!(state.review(ReviewKind::Transcript), Some("转写"));
        assert!(!state.begin(intent(2), &current));
        assert_eq!(
            state.adopt(ReviewKind::Transcript, true, &current),
            Ok(Some("新编辑\n转写".into()))
        );
        assert_eq!(state.review(ReviewKind::Submission), Some("发送原文"));
        assert!(state.has_reviews());
        state.dismiss(ReviewKind::Submission);
        assert!(!state.has_reviews());
    }
    #[test]
    fn a_cleared_new_draft_is_not_overwritten_by_an_unsent_input() {
        let mut state = RecordingDraft::default();
        let submitted = state.submitted("原提交".into());
        state.edited();
        state.edited();
        let mut current = String::new();
        state.restore_unsent(submitted, &mut current);
        assert!(current.is_empty());
        assert_eq!(state.review(ReviewKind::Submission), Some("原提交"));
        state.observe("another", "other-learner", 0, "en");
        assert!(!state.has_reviews());
    }
    #[test]
    fn adoption_never_truncates_an_existing_draft_to_fit_the_message_limit() {
        let mut state = draft("x");
        state.finish(&intent(1), &binding(5, 10), "转写".into(), "x", false);
        assert_eq!(
            state.adopt(ReviewKind::Transcript, true, &"x".repeat(4000)),
            Err(())
        );
        assert_eq!(state.review(ReviewKind::Transcript), Some("转写"));
        state.edit_transcript("鲸".repeat(MAX_DRAFT_CHARS + 1));
        assert_eq!(state.confirm_transcript(""), Err(()));
        state.edit_transcript("  ".into());
        assert_eq!(state.confirm_transcript(""), Ok(None));
        assert_eq!(
            state.adopt(ReviewKind::Transcript, false, "原有草稿"),
            Ok(None)
        );
        assert_eq!(state.review(ReviewKind::Transcript), Some("  "));
        let at_limit = "鲸".repeat(MAX_DRAFT_CHARS);
        state.edit_transcript(at_limit.clone());
        assert_eq!(state.confirm_transcript(""), Ok(Some(at_limit)));
    }
    #[test]
    fn language_aliases_remain_exact_in_every_bound_request() {
        for language in ["zh", "zh-CN", "en", "en-US"] {
            let mut value = binding(5, 10).payload();
            value["language"] = json!(language);
            let ticket = RecordingTicket::parse(&value).unwrap();
            assert_eq!(ticket.language, language);
            assert_eq!(ticket.payload(), value);
        }
    }
    #[test]
    fn cancelling_before_start_ack_keeps_the_close_intent_after_visibility_returns() {
        let mut state = RecordingDraft::default();
        state.observe("A", "learner-a", 4, "zh");
        state.begin(intent(1), "");
        state.cancel_recording();
        state.observe("A", "learner-a", 5, "zh");
        assert!(!state.bind(&intent(1), binding(5, 10)));
        assert!(state.active_binding().is_none());
        assert!(state.begin(intent(2), ""));
        assert!(state.bind(&intent(2), binding(6, 11)));
        assert!(!state.matches(&intent(1), &binding(5, 10)));
    }
    #[test]
    fn an_untouched_editor_restores_proven_unsent_words_without_a_duplicate_prompt() {
        let mut state = RecordingDraft::default();
        state.observe("A", "learner-a", 4, "zh");
        let submitted = state.submitted("  发送原文\n".into());
        let mut current = String::new();
        assert!(state.failed_bound_submission("original", submitted, &mut current));
        assert!(state.restore_rejected_submission("original", &mut current));
        assert_eq!(current, "  发送原文\n");
        assert!(!state.has_reviews());
        assert!(!state.restore_rejected_submission("original", &mut current));
        assert!(state.blocks_navigation(&current));
        assert!(!state.blocks_navigation(""));
    }
    #[test]
    fn a_definite_rejection_after_stop_preserves_new_edits_and_unsent_text() {
        let mut state = RecordingDraft::default();
        state.observe("A", "learner-a", 4, "zh");
        let mut audio = crate::model::IntentGuard::default();
        audio.set_session("A");
        let original_audio = audio.capture();
        let submitted = state.submitted("已提交的原文".into());
        audio.invalidate();
        state.cancel_recording(); // Stop supersedes audio/action ownership.
        state.edited();
        let mut current = "停止后新写的草稿".to_owned();
        assert!(!audio.valid(&original_audio));
        assert!(state.restore_unsent(submitted, &mut current));
        assert_eq!(current, "停止后新写的草稿");
        assert_eq!(state.review(ReviewKind::Submission), Some("已提交的原文"));
    }
    #[test]
    fn late_send_error_cannot_return_text_after_leaving_and_reentering_the_same_session() {
        let mut state = RecordingDraft::default();
        state.observe("A", "learner-a", 4, "zh");
        let submitted = state.submitted("旧会话原文".into());
        state.observe("B", "learner-b", 0, "en");
        state.observe("A", "learner-a", 5, "zh");
        let mut current = "当前草稿".to_owned();
        assert!(!state.restore_unsent(submitted, &mut current));
        assert_eq!(current, "当前草稿");
        assert!(!state.has_reviews());
    }
    #[test]
    fn a_learner_change_under_the_same_session_key_retires_pending_text_and_capture() {
        let mut state = draft("");
        assert!(state.observe("A", "learner-b", 5, "zh"));
        assert_eq!(
            state.finish(&intent(1), &binding(5, 10), "旧转写".into(), "", false),
            FinalText::Stale
        );

        let mut state = draft("");
        state.finish(&intent(1), &binding(5, 10), "旧转写".into(), "", false);
        let submitted = state.submitted("待核对".into());
        let mut current = String::new();
        assert!(state.restore_unsent(submitted.clone(), &mut current));
        state.observe("A", "learner-b", 5, "zh");
        assert!(!state.has_reviews());
        state.observe("A", "learner-a", 5, "zh");
        current.clear();
        assert!(!state.restore_unsent(submitted, &mut current));
        assert!(current.is_empty());
        assert_eq!(state.confirm_transcript(""), Ok(None));
    }
    #[test]
    fn original_final_is_verbatim_and_one_exact_stop_can_bind_edited_words() {
        let mut state = draft("");
        let ticket = binding(5, 10);
        let original = "  夏天 SEA
";
        assert_eq!(
            state.finish(&intent(1), &ticket, original.into(), "", false),
            FinalText::Held
        );
        let wrong = final_response(&binding(5, 11), original, "wrong", 3);
        state.bind_review_receipt(&ticket, &wrong);
        state.bind_review_receipt(&ticket, &final_response(&ticket, "wrong words", "bad", 3));
        assert_eq!(state.receipt_state(true, 3), ReceiptState::Unverified);
        assert_eq!(state.confirm_review("", true, 3), Ok(None));
        state.bind_review_receipt(&ticket, &final_response(&ticket, original, "correct", 3));
        state.bind_review_receipt(
            &ticket,
            &final_response(&ticket, original, "replacement", 3),
        );
        assert_eq!(state.original_transcript(), Some(original));
        state.edit_transcript(
            "  summer sea 夜
"
            .into(),
        );
        assert_eq!(state.original_transcript(), Some(original));
        assert_eq!(
            state.confirm_review("", true, 3).unwrap().as_deref(),
            Some(
                "  summer sea 夜
"
            )
        );
        assert_eq!(
            state.input_origin("A", 5, 3),
            json!({"kind":"confirmed_transcript","receipt_id":"correct"})
        );
        assert!(state.original_transcript().is_none());
    }

    #[test]
    fn old_language_epoch_token_and_missing_capability_require_explicit_text_adoption() {
        for cause in ["language", "epoch", "recording", "capability", "stop"] {
            let mut state = draft("");
            let ticket = binding(5, 10);
            state.finish(
                &intent(1),
                &ticket,
                "  words
"
                .into(),
                "",
                false,
            );
            state.bind_review_receipt(
                &ticket,
                &final_response(
                    &ticket, "  words
", "current", 3,
                ),
            );
            state.observe_receipts(3, Some(9));
            assert_eq!(state.receipt_state(true, 3), ReceiptState::Verified);
            match cause {
                "language" => {
                    state.observe("A", "learner-a", 5, "en");
                    state.observe("A", "learner-a", 5, "zh");
                }
                "epoch" => state.observe_receipts(4, Some(10)),
                "recording" => state.observe_receipts(3, Some(11)),
                "stop" => state.revoke_receipts(),
                _ => {}
            }
            let supported = cause != "capability";
            assert_ne!(state.receipt_state(supported, 3), ReceiptState::Verified);
            assert_eq!(state.confirm_review("", supported, 3), Ok(None));
            assert_eq!(
                state
                    .adopt_review(ReviewKind::Transcript, false, "", supported, 3)
                    .unwrap()
                    .as_deref(),
                Some(
                    "  words
"
                )
            );
            assert_eq!(
                state.input_origin("A", 5, 3),
                json!({"kind":"reviewed_text"})
            );
        }
        let mut state = draft("");
        assert_eq!(
            state.finish(&intent(1), &binding(5, 10), " \n ".into(), "", true),
            FinalText::Empty
        );
        assert!(state.review(ReviewKind::Transcript).is_none());
        assert!(state.begin(intent(2), ""));
    }

    #[test]
    fn replacing_keeps_the_independent_original_and_restoring_exchanges_the_two_word_for_word() {
        let current = "  Typed 原稿
";
        let transcript = "  Spoken 字
";
        let mut state = draft(current);
        let ticket = binding(5, 10);
        state.finish(&intent(1), &ticket, transcript.into(), current, false);
        state.bind_review_receipt(&ticket, &final_response(&ticket, transcript, "receipt", 3));
        assert_eq!(
            state.adopt_review(ReviewKind::Transcript, false, current, true, 3),
            Ok(Some(transcript.into()))
        );
        assert_eq!(state.review(ReviewKind::Replaced), Some(current));
        let recovered = state
            .adopt(ReviewKind::Replaced, false, transcript)
            .unwrap()
            .unwrap();
        assert_eq!(recovered, current);
        assert_eq!(state.input_origin("A", 5, 3), json!({"kind":"typed"}));
        assert_eq!(state.review(ReviewKind::Replaced), Some(transcript));
        state.observe_receipts(3, Some(11));
        assert_eq!(
            state
                .adopt(ReviewKind::Replaced, false, current)
                .unwrap()
                .as_deref(),
            Some(transcript)
        );
        assert_eq!(
            state.input_origin("A", 5, 3),
            json!({"kind":"reviewed_text"})
        );
    }

    #[test]
    fn a_bound_unknown_and_its_withdrawal_never_display_or_overwrite_independent_edits() {
        let mut state = RecordingDraft::default();
        state.observe("A", "learner-a", 4, "zh");
        let saved = state.submitted("might be withdrawn".into());
        let mut composer = String::new();
        assert!(state.failed_bound_submission("mine", saved, &mut composer));
        assert!(composer.is_empty() && state.review(ReviewKind::Submission).is_none());
        state.edited();
        composer = "unrelated new draft".into();
        assert!(!state.retire_submission("other", &mut composer));
        assert!(state.retire_submission("mine", &mut composer));
        assert_eq!(composer, "unrelated new draft");
        assert!(!state.restore_rejected_submission("mine", &mut composer));
        let saved = state.submitted("definitely refused".into());
        assert!(state.failed_bound_submission("new-nonce", saved, &mut composer));
        assert!(state.restore_rejected_submission("new-nonce", &mut composer));
        assert_eq!(
            state.review(ReviewKind::Submission),
            Some("definitely refused")
        );
        assert_eq!(composer, "unrelated new draft");
        let chosen = state
            .adopt(ReviewKind::Submission, false, &composer)
            .unwrap()
            .unwrap();
        assert_eq!(chosen, "definitely refused");
        assert_eq!(
            state.review(ReviewKind::Replaced),
            Some("unrelated new draft")
        );
        assert!(state.review(ReviewKind::Submission).is_none());
    }
}
