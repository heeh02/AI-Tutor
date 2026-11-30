//! Bound recording results and two explicit, bounded text-review slots.
use crate::model::{restore_failed_input, AudioTicket};
use serde_json::{json, Value};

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
}
#[derive(Debug, PartialEq)]
pub enum FinalText {
    AutoSubmit(String),
    Held,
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
    review_origin: DraftOrigin,
    composer_origin: DraftOrigin,
    uncertain_submission: Option<String>,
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
    /// This is called only after the matching capture has produced a held ASR final.
    pub fn bind_review_receipt(&mut self, binding: &RecordingTicket, response: &Value) {
        if self.transcript.is_none() {
            return;
        }
        if let (Some(receipt), Some(epoch)) = (
            response["transcript_receipt_id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 96),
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
        // Only a validated speech-end event in the explicit voice loop can
        // grant this permission. Manual recordings always stay in review.
        if continuous_ready
            && start.was_empty
            && start.revision == self.revision
            && current.is_empty()
            && self.uncertain_submission.is_none()
            && !text.trim().is_empty()
            && text.chars().count() <= MAX_DRAFT_CHARS
        {
            FinalText::AutoSubmit(text)
        } else {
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
    pub fn failed_submission(&mut self, submitted: SubmittedDraft, current: &mut String) -> bool {
        if submitted.session != self.session || submitted.owner_revision != self.owner_revision {
            return false;
        }
        if current.is_empty() && self.revision == submitted.revision {
            restore_failed_input(current, submitted.text.clone());
            self.mark_reviewed_text();
            self.edited();
        }
        if self.uncertain_submission.is_none() {
            self.uncertain_submission = Some(submitted.text);
        }
        true
    }
    pub fn review(&self, kind: ReviewKind) -> Option<&str> {
        match kind {
            ReviewKind::Transcript => self.transcript.as_deref(),
            ReviewKind::Submission => self.uncertain_submission.as_deref(),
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
        {
            return false;
        }
        self.transcript = text.map(str::to_owned);
        self.review_origin = DraftOrigin::Reviewed;
        true
    }
    /// Consume the reviewed text for one explicit send. A separate draft
    /// requires its own keep/replace/append choice first.
    pub fn confirm_transcript(&mut self, current: &str) -> Result<Option<String>, ()> {
        if !current.is_empty() || self.uncertain_submission.is_some() {
            return Ok(None);
        }
        self.adopt(ReviewKind::Transcript, false, current)
    }
    pub fn has_reviews(&self) -> bool {
        self.transcript.is_some() || self.uncertain_submission.is_some()
    }
    pub fn blocks_navigation(&self, current: &str) -> bool {
        !current.is_empty() || self.has_reviews()
    }
    pub fn dismiss(&mut self, kind: ReviewKind) {
        match kind {
            ReviewKind::Transcript => {
                self.transcript = None;
                self.review_origin = DraftOrigin::Reviewed;
            }
            ReviewKind::Submission => self.uncertain_submission = None,
        }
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
    fn draft(current: &str) -> RecordingDraft {
        let mut state = RecordingDraft::default();
        state.observe("A", "learner-a", 4, "zh");
        assert!(state.begin(intent(1), current));
        assert!(state.bind(&intent(1), binding(5, 10)));
        state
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
        let submitted = state.submitted("sent".into());
        assert!(state.failed_submission(submitted, &mut String::new()));
        assert!(!state.restore_activity_transcript("B", "learner-a", None));
        assert_eq!(state.review(ReviewKind::Submission), Some("sent"));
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
        recording.bind_review_receipt(
            &binding,
            &json!({"transcript_receipt_id":"r1","transcript_learner_epoch":3}),
        );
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
        recording.bind_review_receipt(
            &binding,
            &json!({"transcript_receipt_id":"r2","transcript_learner_epoch":3}),
        );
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
    fn transcript_and_uncertain_submission_have_independent_review_slots() {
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
        state.failed_submission(submitted, &mut current);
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
    fn an_edited_then_cleared_draft_is_not_restored_over_after_uncertain_send() {
        let mut state = RecordingDraft::default();
        let submitted = state.submitted("原提交".into());
        state.edited();
        state.edited();
        let mut current = String::new();
        state.failed_submission(submitted, &mut current);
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
    fn even_an_untouched_restored_submission_requires_explicit_review_before_resending() {
        let mut state = RecordingDraft::default();
        state.observe("A", "learner-a", 4, "zh");
        let submitted = state.submitted("发送原文".into());
        let mut current = String::new();
        state.failed_submission(submitted, &mut current);
        assert_eq!(current, "发送原文");
        assert_eq!(state.review(ReviewKind::Submission), Some("发送原文"));
        assert!(state.blocks_navigation(""));
        state.failed_submission(state.submitted("迟到的另一错误".into()), &mut current);
        assert_eq!(state.review(ReviewKind::Submission), Some("发送原文"));
        state.dismiss(ReviewKind::Submission);
        assert!(state.blocks_navigation(&current));
        assert!(!state.blocks_navigation(""));
    }
    #[test]
    fn send_then_stop_then_transport_error_preserves_new_edits_and_submitted_text() {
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
        assert!(state.failed_submission(submitted, &mut current));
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
        assert!(!state.failed_submission(submitted, &mut current));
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
        assert!(state.failed_submission(submitted.clone(), &mut current));
        state.observe("A", "learner-b", 5, "zh");
        assert!(!state.has_reviews());
        state.observe("A", "learner-a", 5, "zh");
        current.clear();
        assert!(!state.failed_submission(submitted, &mut current));
        assert!(current.is_empty());
        assert_eq!(state.confirm_transcript(""), Ok(None));
    }
}
