//! One manual capture belongs to the question and preceding answer selected at Start.
use super::{reference, report_matches};
use crate::{forget_preview_state::ForgetOwner, recording_draft::RecordingTicket};
use serde_json::{json, Value};

pub fn question_voice_supported(capabilities: &Value) -> bool {
    capabilities["learning_answers"]["voice_input_contract"] == "voice_answer_v1"
        && [
            ("learning_answers", "learning_answers_v1"),
            ("confirmed_input", "confirmed_input_v1"),
        ]
        .iter()
        .all(|(key, version)| {
            capabilities[*key]["available"] == true
                && capabilities[*key]["contract_version"].as_str() == Some(*version)
        })
}

pub(super) fn question_voice_recovery_supported(capabilities: &Value) -> bool {
    question_voice_supported(capabilities)
        && capabilities["learning_answers"]["voice_submission_contract"] == "learning_submission_v2"
        && crate::submission_recovery::available(&capabilities["submission_recovery"])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionCapture {
    pub owner: ForgetOwner,
    pub question: Value,
    pub previous: Option<Value>,
    pub capture_id: String,
}

impl QuestionCapture {
    pub(super) fn for_report(
        owner: &ForgetOwner,
        report: &Value,
        capture_id: String,
    ) -> Option<Self> {
        if !owner.valid()
            || !report_matches(report, owner)
            || report["can_answer"] != true
            || capture_id.is_empty()
            || capture_id.len() > 96
        {
            return None;
        }
        let attempts = report["attempts"].as_array()?;
        let previous = match attempts.last() {
            Some(answer) => Some(reference(answer)?),
            None => None,
        };
        Some(Self {
            owner: owner.clone(),
            question: reference(&report["question"])?,
            previous,
            capture_id,
        })
    }

    pub fn context(&self) -> Value {
        json!({"contract_version":"voice_answer_v1","identity":self.owner.wire(),"question":self.question})
    }

    pub fn start_payload(&self, microphone: Option<u32>) -> Value {
        let mut body = json!({"session_id":self.owner.session_id,"expected_generation":self.owner.generation,"answer_target":self.context()});
        if let Some(device) = microphone {
            body["device_id"] = json!(device);
        }
        body
    }

    pub fn bound_payload(&self, binding: &RecordingTicket) -> Option<Value> {
        let generation = self.owner.generation.checked_add(1)?;
        if binding.session_id != self.owner.session_id
            || i64::try_from(binding.session_generation).ok() != Some(generation)
        {
            return None;
        }
        let mut target = self.context();
        target["identity"]["generation"] = json!(generation);
        let mut ticket = binding.payload();
        ticket["answer_target"] = target;
        Some(ticket)
    }

    pub fn matches_start(&self, binding: &RecordingTicket, response: &Value) -> bool {
        self.bound_payload(binding)
            .is_some_and(|bound| bound["answer_target"] == response["answer_target"])
            && RecordingTicket::parse(response).as_ref() == Some(binding)
    }

    pub(super) fn matches_report(&self, owner: &ForgetOwner, report: &Value) -> bool {
        self.owner.same_scope(owner)
            && owner.generation >= self.owner.generation
            && Self::for_report(owner, report, self.capture_id.clone()).is_some_and(|current| {
                current.question == self.question && current.previous == self.previous
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionRecording {
    pub capture: QuestionCapture,
    pub binding: RecordingTicket,
    pub transcript: String,
    receipt_id: String,
}

impl QuestionRecording {
    pub fn from_final(
        capture: &QuestionCapture,
        binding: &RecordingTicket,
        response: &Value,
    ) -> Option<Self> {
        if !capture.matches_start(binding, response)
            || response["requires_confirmation"] != true
            || response["transcript_learner_epoch"].as_i64()? != capture.owner.learner_epoch
            || !response["error"].is_null()
        {
            return None;
        }
        let text = response["text"].as_str()?;
        let receipt = response["transcript_receipt_id"].as_str()?;
        if text.trim().is_empty()
            || text.chars().count() > 4000
            || receipt.trim().is_empty()
            || receipt.len() > 96
        {
            return None;
        }
        Some(Self {
            capture: capture.clone(),
            binding: binding.clone(),
            transcript: text.into(),
            receipt_id: receipt.into(),
        })
    }

    pub(super) fn matches_submission(
        &self,
        owner: &ForgetOwner,
        report: &Value,
        body: &Value,
    ) -> bool {
        (body.get("contract_version").is_none() || body["contract_version"] == "voice_answer_v1")
            && body["identity"] == owner.wire()
            && body["question"] == self.capture.question
            && reference(&body["revision"]["previous"]) == self.capture.previous
            && self.input(owner, report).as_ref() == Some(&body["input"])
    }

    pub(super) fn input(&self, owner: &ForgetOwner, report: &Value) -> Option<Value> {
        (self.capture.matches_report(owner, report)
            && i64::try_from(self.binding.session_generation).ok() == Some(owner.generation))
        .then(|| json!({"kind":"confirmed_transcript","receipt_id":self.receipt_id}))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AnswerVoice {
    #[default]
    Idle,
    Starting(QuestionCapture),
    Recording(QuestionCapture),
    Finalizing(QuestionCapture),
    Review(QuestionRecording),
    Unavailable(QuestionCapture),
}

impl AnswerVoice {
    pub fn capture(&self) -> Option<&QuestionCapture> {
        match self {
            Self::Idle => None,
            Self::Starting(capture)
            | Self::Recording(capture)
            | Self::Finalizing(capture)
            | Self::Unavailable(capture) => Some(capture),
            Self::Review(recording) => Some(&recording.capture),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnswerVoiceAction {
    Start(QuestionCapture),
    Stop(QuestionCapture),
    Cancel(QuestionCapture),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn question_recording_recovery_requires_the_server_to_bind_question_tickets_to_v2() {
        let mut caps = json!({
            "learning_answers":{"available":true, "contract_version":"learning_answers_v1","voice_input_contract":"voice_answer_v1"},
            "confirmed_input":{"available":true,"contract_version":"confirmed_input_v1"},
            "submission_recovery":{"available":true,"contract_version":"learning_submission_v2"}
        });
        assert!(question_voice_supported(&caps));
        assert!(!question_voice_recovery_supported(&caps));
        caps["learning_answers"]["voice_submission_contract"] = json!("learning_submission_v2");
        assert!(question_voice_recovery_supported(&caps));
        caps["submission_recovery"]["available"] = json!(false);
        assert!(!question_voice_recovery_supported(&caps));
    }

    #[test]
    fn final_receipt_tracks_one_capture_and_question_even_when_wording_matches() {
        let mut owner = ForgetOwner {
            namespace: "real".into(),
            learner_id: "l".into(),
            session_id: "s".into(),
            activity_id: "a".into(),
            learner_epoch: 4,
            generation: 2,
        };
        let mut report = json!({"schema_version":1,"identity":owner.wire(),"question":{"event_id":"q","event_version":1,"text":"Same?"},"attempts":[],"hints":[],"has_older":false,"unavailable_attempts":0,"latest_request_id":null,"can_answer":true});
        let capture = QuestionCapture::for_report(&owner, &report, "capture-a".into()).unwrap();
        let binding = RecordingTicket {
            session_id: "s".into(),
            session_generation: 3,
            recording_generation: 5,
            language: "en".into(),
        };
        let mut result = capture.bound_payload(&binding).unwrap();
        assert_eq!(result["answer_target"]["identity"]["generation"], 3);
        assert_eq!(
            capture.start_payload(None)["answer_target"]["identity"]["generation"],
            2
        );
        result["requires_confirmation"] = json!(true);
        result["text"] = json!("  two\n");
        result["transcript_receipt_id"] = json!("receipt-r");
        result["transcript_learner_epoch"] = json!(4);
        let recording = QuestionRecording::from_final(&capture, &binding, &result).unwrap();
        assert_eq!(recording.transcript, "  two\n");
        assert!(recording.input(&owner, &report).is_none());
        owner.generation = 3;
        report["identity"] = owner.wire();
        assert_eq!(
            recording.input(&owner, &report),
            Some(json!({"kind":"confirmed_transcript","receipt_id":"receipt-r"}))
        );
        let matched = json!({"identity":owner.wire(),"contract_version":"voice_answer_v1","question":capture.question,"revision":{"kind":"initial"},"input":{"kind":"confirmed_transcript","receipt_id":"receipt-r"}});
        assert!(recording.matches_submission(&owner, &report, &matched));
        let mut other = matched.clone();
        other["input"]["receipt_id"] = json!("other");
        assert!(!recording.matches_submission(&owner, &report, &other));
        other = matched.clone();
        other["revision"]["previous"] = json!({"event_id":"other","event_version":2});
        assert!(!recording.matches_submission(&owner, &report, &other));
        report["question"]["event_id"] = json!("q-identical-words");
        assert!(!recording.matches_submission(&owner, &report, &matched));
        assert!(recording.input(&owner, &report).is_none());
        for (field, value) in [
            ("transcript_receipt_id", Value::Null),
            ("requires_confirmation", json!(false)),
            ("requires_confirmation", Value::Null),
            ("answer_target", Value::Null),
            ("answer_target", capture.context()),
            ("transcript_learner_epoch", json!(3)),
            ("recording_generation", json!(6)),
            ("language", json!("zh")),
            ("text", json!("  ")),
        ] {
            let mut stale = result.clone();
            stale[field] = value;
            assert!(QuestionRecording::from_final(&capture, &binding, &stale).is_none());
        }
        let mut another = capture.clone();
        another.question["event_id"] = json!("other-question");
        assert!(QuestionRecording::from_final(&another, &binding, &result).is_none());
    }

    #[test]
    fn voice_needs_the_explicit_versions_of_all_three_contracts() {
        let mut caps = json!({"learning_answers":{"available":true,"contract_version":"learning_answers_v1"},"confirmed_input":{"available":true,"contract_version":"confirmed_input_v1"}});
        assert!(!question_voice_supported(&caps));
        caps["voice_answer"] = json!({"available":true,"contract_version":"voice_answer_v1"});
        assert!(!question_voice_supported(&caps));
        caps["learning_answers"]["voice_input_contract"] = json!("voice_answer_v1");
        assert!(question_voice_supported(&caps));
        caps["learning_answers"]["voice_input_contract"] = json!("voice_answer_v2");
        assert!(!question_voice_supported(&caps));
    }
}
