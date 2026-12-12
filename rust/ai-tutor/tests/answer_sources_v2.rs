//! Synthetic text from the trusted server boundary. No ASR, microphone or provider performance is implied.
use ai_tutor::{
    context::build_context,
    store::{
        AnswerIdentity, AnswerRevision, AnswerSourceRef, AnswerSubmissionV2, ConfirmedInputSource,
        QuestionIntent, Store, SubmissionLookupV2, SubmissionOriginV2, TurnSubmissionV2, s,
    },
};
use anyhow::Result;
use serde_json::{Value, json};

struct Lesson {
    dir: tempfile::TempDir,
    store: Store,
    answer: AnswerSubmissionV2,
}
impl Lesson {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("voice-answers.db"), "simulator")?;
        let learner = store.create_learner("Synthetic", "zh", "guided")?;
        let session = store.create_session_with_kind(s(&learner, "learner_id"), "curiosity")?;
        let identity = AnswerIdentity {
            namespace: "simulator".into(),
            learner_id: s(&learner, "learner_id").into(),
            learner_epoch: 0,
            session_id: s(&session, "session_id").into(),
            activity_id: s(&session, "activity_id").into(),
            generation: 0,
        };
        let q = store.record_learning_question(&QuestionIntent {
            identity: identity.clone(),
            text: " 先读第几个字？".into(),
        })?;
        let answer = AnswerSubmissionV2 {
            schema_version: 2,
            identity,
            client_submission_id: "voice-answer-one".into(),
            text: "  第二个 🌙\n".into(),
            input_origin: SubmissionOriginV2::ConfirmedTranscript {
                receipt_id: "completed-at-server-1".into(),
            },
            question: reference(&q),
            revision: AnswerRevision::Initial {},
            hint: None,
        };
        Ok(Self { dir, store, answer })
    }
}
fn reference(row: &Value) -> AnswerSourceRef {
    AnswerSourceRef {
        event_id: s(row, "event_id").into(),
        event_version: row["event_version"].as_i64().unwrap(),
    }
}
fn no_teaching(store: &Store) -> Result<()> {
    for table in [
        "teaching_outbox_v2",
        "provider_runs",
        "tutor_request_contexts",
    ] {
        let count: i64 = store
            .db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
        assert_eq!(count, 0, "{table}");
    }
    Ok(())
}

#[test]
fn strict_version_two_wire_cannot_declare_a_raw_transcript_or_a_server_request_id() -> Result<()> {
    let f = Lesson::new()?;
    let valid = serde_json::to_value(&f.answer)?;
    assert!(serde_json::from_value::<AnswerSubmissionV2>(valid.clone()).is_ok());
    for origin in [
        json!({"kind":"confirmed_transcript","receipt_id":"genuine","transcript":"my fabricated sentence"}),
        json!({"kind":"confirmed_transcript","transcript":"no server ticket"}),
        json!({"kind":"asr_confirmed","transcript":"legacy self-attribution"}),
        json!({"kind":"typed","receipt_id":"genuine"}),
        json!({"kind":"reviewed_text","transcript":"wrong"}),
        json!({"kind":"unspecified"}),
    ] {
        let mut payload = valid.clone();
        payload["input_origin"] = origin;
        assert!(serde_json::from_value::<AnswerSubmissionV2>(payload).is_err());
    }
    for key in [
        "request_id",
        "transcript",
        "asr_transcript",
        "claim_token",
        "input",
        "support_level",
        "auto_speak",
    ] {
        let mut payload = valid.clone();
        payload[key] = json!("client-supplied");
        assert!(
            serde_json::from_value::<AnswerSubmissionV2>(payload).is_err(),
            "{key}"
        );
    }
    for (field, key) in [
        ("identity", "extra"),
        ("revision", "hinted"),
        ("question", "text"),
    ] {
        let mut payload = valid.clone();
        payload[field][key] = json!(true);
        assert!(serde_json::from_value::<AnswerSubmissionV2>(payload).is_err());
    }
    let mut absent = valid.clone();
    absent.as_object_mut().unwrap().remove("hint");
    assert!(serde_json::from_value::<AnswerSubmissionV2>(absent).is_err());
    let mut incomplete = valid.clone();
    incomplete["hint"] = json!({"turn_id":"hint-turn","generation":0});
    assert!(serde_json::from_value::<AnswerSubmissionV2>(incomplete.clone()).is_err());
    incomplete["hint"]["sequence"] = Value::Null;
    assert!(serde_json::from_value::<AnswerSubmissionV2>(incomplete).is_ok());
    let mut turn = valid;
    for field in ["revision", "hint", "question"] {
        turn.as_object_mut().unwrap().remove(field);
    }
    turn["auto_speak"] = json!(false);
    assert!(serde_json::from_value::<TurnSubmissionV2>(turn.clone()).is_ok());
    turn["input_origin"]["transcript"] = json!("forged raw ASR");
    assert!(serde_json::from_value::<TurnSubmissionV2>(turn).is_err());
    no_teaching(&f.store)?;
    Ok(())
}

#[test]
fn only_accepted_unicode_words_reach_context_the_single_raw_server_transcript_remains_local()
-> Result<()> {
    let f = Lesson::new()?;
    let id = &f.answer.identity;
    let raw = "  本机声学原始转写绝密 token-73\n";
    let wrong = f
        .store
        .commit_answer_submission(&f.answer, ConfirmedInputSource::ReviewedText)
        .unwrap_err();
    assert_eq!(
        Store::submission_conflict(&wrong).unwrap()["code"],
        "input_origin_mismatch"
    );
    let accepted = f.store.commit_answer_submission(
        &f.answer,
        ConfirmedInputSource::AsrConfirmed {
            transcript: raw.into(),
        },
    )?;
    assert_eq!(accepted["teaching"]["state"], "not_requested");
    let event = s(&accepted, "event_id");
    let row = f
        .store
        .source_events(&id.learner_id, &[event.to_owned()])?
        .remove(0);
    assert_eq!(row["content"]["text"], f.answer.text);
    assert_eq!(row["content"]["input_source"], "asr_confirmed");
    assert_eq!(row["content"]["asr_transcript"], raw);
    let context = build_context(
        &f.store,
        &f.store.session(&id.session_id)?,
        &f.store.learner(&id.learner_id)?,
        &f.answer.text,
        event,
        &json!({}),
    )?;
    assert_eq!(context["user_input"], f.answer.text);
    assert!(!context.to_string().contains("token-73"));
    assert!(!context.to_string().contains("asr_transcript"));
    // Lost response. Now the recording resolver has no final but the verified earlier success remains.
    let replay = f
        .store
        .commit_answer_submission(&f.answer, ConfirmedInputSource::Unspecified)?;
    assert_eq!(replay["submission_id"], accepted["submission_id"]);
    assert_eq!(replay["replayed"], true);
    let mut correction = f.answer.clone();
    correction.client_submission_id = "correct-a-transcript".into();
    correction.text = "  第三个 🍀\n".into();
    correction.input_origin = SubmissionOriginV2::ReviewedText {};
    correction.revision = AnswerRevision::TranscriptCorrection {
        previous: reference(&accepted),
    };
    let fixed = f
        .store
        .commit_answer_submission(&correction, ConfirmedInputSource::ReviewedText)?;
    let detail =
        f.store
            .learner_answer_evidence(&id.learner_id, &id.session_id, s(&fixed, "event_id"))?;
    assert_eq!(detail["answer_text"], correction.text);
    assert_eq!(detail["input_source"], "reviewed_text");
    assert_eq!(detail["previous_answer"]["text"], f.answer.text);
    assert_eq!(detail["revision_kind"], "transcript_correction");
    assert_eq!(detail["support_level"], "unknown");
    assert_eq!(detail["assessment"], "ungraded");
    let history =
        f.store
            .learner_answer_history(&id.learner_id, &id.session_id, &f.answer.question)?;
    assert_eq!(history["attempts"].as_array().unwrap().len(), 2);
    assert_eq!(history["attempts"][0]["answer_text"], f.answer.text);
    assert_eq!(history["attempts"][1]["answer_text"], correction.text);
    let context = build_context(
        &f.store,
        &f.store.session(&id.session_id)?,
        &f.store.learner(&id.learner_id)?,
        &correction.text,
        s(&fixed, "event_id"),
        &json!({}),
    )?;
    assert_eq!(context["user_input"], correction.text);
    assert!(!context.to_string().contains("token-73"));
    assert!(
        f.store
            .claim_teaching_task(s(&fixed, "request_id"))?
            .is_none()
    );
    no_teaching(&f.store)?;
    Ok(())
}

#[test]
fn same_nonce_different_question_or_source_is_rejected_even_when_the_new_ticket_is_unavailable()
-> Result<()> {
    let f = Lesson::new()?;
    let original = f.store.commit_answer_submission(
        &f.answer,
        ConfirmedInputSource::AsrConfirmed {
            transcript: "first ASR".into(),
        },
    )?;
    for (i, mut other) in std::iter::repeat_n(f.answer.clone(), 6).enumerate() {
        match i {
            0 => {
                other.input_origin = SubmissionOriginV2::ConfirmedTranscript {
                    receipt_id: "replaced".into(),
                }
            }
            1 => other.input_origin = SubmissionOriginV2::Typed {},
            2 => other.text.push_str("更改"),
            3 => other.question.event_version += 1,
            4 => other.question.event_id.push('2'),
            _ => {
                other.revision = AnswerRevision::KnowledgeRevision {
                    previous: reference(&original),
                }
            }
        }
        let error = f
            .store
            .commit_answer_submission(&other, ConfirmedInputSource::Unspecified)
            .unwrap_err();
        assert_eq!(
            Store::submission_conflict(&error).unwrap()["code"],
            "submission_payload_conflict"
        );
    }
    let turn = TurnSubmissionV2 {
        schema_version: 2,
        identity: f.answer.identity.clone(),
        client_submission_id: f.answer.client_submission_id.clone(),
        text: f.answer.text.clone(),
        input_origin: f.answer.input_origin.clone(),
        auto_speak: false,
    };
    let error = f
        .store
        .commit_turn_submission(&turn, None, ConfirmedInputSource::Unspecified)
        .unwrap_err();
    assert_eq!(
        Store::submission_conflict(&error).unwrap()["code"],
        "submission_payload_conflict"
    );
    let mut next = turn.clone();
    next.client_submission_id = "reuse-consumed-ticket".into();
    let error = f
        .store
        .commit_turn_submission(
            &next,
            None,
            ConfirmedInputSource::AsrConfirmed {
                transcript: "old result".into(),
            },
        )
        .unwrap_err();
    assert_eq!(
        Store::submission_conflict(&error).unwrap()["code"],
        "recording_receipt_used"
    );
    let count: i64 =
        f.store
            .db
            .query_row("SELECT count(*) FROM learner_answer_records", [], |r| {
                r.get(0)
            })?;
    assert_eq!(count, 1);
    no_teaching(&f.store)?;
    Ok(())
}

#[test]
fn answer_replay_survives_restart_and_two_connections_see_the_same_single_answer() -> Result<()> {
    let Lesson { dir, store, answer } = Lesson::new()?;
    let path = dir.path().join("voice-answers.db");
    let second = Store::open(&path, "simulator")?;
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let peer_barrier = barrier.clone();
    let peer_answer = answer.clone();
    let peer = std::thread::spawn(move || -> Result<Value> {
        peer_barrier.wait();
        second.commit_answer_submission(
            &peer_answer,
            ConfirmedInputSource::AsrConfirmed {
                transcript: "  第 二 个 ".into(),
            },
        )
    });
    barrier.wait();
    let result = store.commit_answer_submission(
        &answer,
        ConfirmedInputSource::AsrConfirmed {
            transcript: "  第 二 个 ".into(),
        },
    )?;
    let competing = peer.join().unwrap()?;
    assert_eq!(competing["request_id"], result["request_id"]);
    assert_ne!(competing["replayed"], result["replayed"]);
    drop(store);
    let store = Store::open(&path, "simulator")?;
    let status = store
        .lookup_submission(&SubmissionLookupV2 {
            schema_version: 2,
            identity: answer.identity.clone(),
            client_submission_id: answer.client_submission_id.clone(),
        })?
        .unwrap();
    assert_eq!(status["event_id"], result["event_id"]);
    assert_eq!(status["payload_digest"], result["payload_digest"]);
    let counts=store.one("SELECT (SELECT count(*) FROM learner_answer_records) AS answers,
        (SELECT count(*) FROM turns WHERE role='user') AS turns,(SELECT count(*) FROM submission_receipts_v2) AS receipts",[])?.unwrap();
    assert_eq!(counts, json!({"answers":1,"turns":1,"receipts":1}));
    no_teaching(&store)?;
    Ok(())
}
