//! Two writers and an independent read-only observer of the same durable answer.
#[path = "support/e13_recovery_lesson.rs"]
mod lesson;

use ai_tutor::store::{
    AnswerInput, AnswerIntent, AnswerRevision, AnswerSourceRef, AnswerSubmissionV2,
    ConfirmedInputSource, QuestionIntent, Store, SubmissionLookupV2, SubmissionOriginV2, s,
};
use anyhow::Result;
use lesson::{learner_and_activity, observer};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::sync::{Arc, Barrier};

fn counts(db: &Connection) -> Result<(i64, i64, i64, i64, i64)> {
    Ok(db.query_row(
        "SELECT (SELECT count(*) FROM education_event_meta WHERE kind='learner_answer'),
                (SELECT count(*) FROM turns WHERE role='user'),
                (SELECT count(*) FROM submission_receipts_v2),
                (SELECT count(*) FROM teaching_outbox_v2),
                (SELECT count(*) FROM provider_runs)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?)
}

fn reject(err: anyhow::Error, code: &str) {
    assert_eq!(Store::submission_conflict(&err).unwrap()["code"], code);
}

#[test]
fn two_ticket_holders_commit_one_exact_answer_then_recover_a_lost_result_with_no_live_ticket()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("simulator.sqlite3");
    let store = Store::open(&path, "simulator")?;
    let peer = Store::open(&path, "simulator")?;
    let read = Store {
        db: observer(&path)?,
        namespace: "simulator".into(),
    };
    let mut identity = learner_and_activity(&store)?;
    identity.generation = store.bump(&identity.session_id, "idle")?;
    let question = store.record_learning_question(&QuestionIntent {
        identity: identity.clone(),
        text: "  两种走法有何区别？\n".into(),
    })?;
    let question = AnswerSourceRef {
        event_id: s(&question, "event_id").into(),
        event_version: question["event_version"].as_i64().unwrap(),
    };
    let intent = AnswerSubmissionV2 {
        schema_version: 2,
        identity: identity.clone(),
        client_submission_id: "voice-A".into(),
        text: "  先走两步 👣\r\n".into(),
        input_origin: SubmissionOriginV2::ConfirmedTranscript {
            receipt_id: "question-ticket-A".into(),
        },
        question,
        revision: AnswerRevision::Initial {},
        hint: None,
    };
    let voice = || ConfirmedInputSource::AsrConfirmed {
        transcript: "  先走五步\n".into(),
    };
    let barrier = Arc::new(Barrier::new(2));
    let gate = barrier.clone();
    let other_intent = intent.clone();
    let writer = std::thread::spawn(move || {
        gate.wait();
        peer.commit_answer_submission(&other_intent, voice())
    });
    barrier.wait();
    let a = store.commit_answer_submission(&intent, voice())?;
    let b = writer.join().unwrap()?;
    assert_ne!(a["replayed"], b["replayed"]);
    let mut first = if a["replayed"] == false { a } else { b };
    assert_eq!(first["schema_version"], 2);
    assert_eq!(first["teaching"], json!({"state":"not_requested"}));
    assert_eq!(first["original_generation"], identity.generation);
    assert_eq!(first["generation"], identity.generation);
    let lookup = SubmissionLookupV2 {
        schema_version: 2,
        identity: identity.clone(),
        client_submission_id: intent.client_submission_id.clone(),
    };
    first["replayed"] = json!(true);
    store.db.execute_batch("BEGIN IMMEDIATE")?;
    assert_eq!(read.lookup_submission(&lookup)?, Some(first.clone()));
    assert_eq!(read.replay_answer_submission(&intent)?, Some(first.clone()));
    store.db.execute_batch("ROLLBACK")?;
    assert_eq!(
        store.commit_answer_submission(&intent, ConfirmedInputSource::Unspecified)?,
        first
    );
    let mut changed = intent.clone();
    changed.text.push(' ');
    reject(
        store
            .commit_answer_submission(&changed, ConfirmedInputSource::Unspecified)
            .unwrap_err(),
        "submission_payload_conflict",
    );
    changed.client_submission_id = "different-submission".into();
    reject(
        store
            .commit_answer_submission(&changed, voice())
            .unwrap_err(),
        "recording_receipt_used",
    );
    let row = read
        .one(
            "SELECT e.content,t.content AS words,t.generation,t.request_id,t.evidence,
            r.event_version,r.original_generation,length(r.recording_digest) AS digest_chars
         FROM submission_receipts_v2 r JOIN events e USING(event_id) JOIN turns t USING(turn_id)
         WHERE r.submission_id=? AND r.namespace=? AND r.learner_id=?",
            params![
                s(&first, "submission_id"),
                identity.namespace,
                identity.learner_id
            ],
        )?
        .unwrap();
    let event: Value = serde_json::from_str(s(&row, "content"))?;
    assert_eq!(event["text"], intent.text);
    assert_eq!(event["asr_transcript"], "  先走五步\n");
    assert_eq!(event["asr_edit"], "corrected");
    assert_eq!(row["words"], intent.text);
    assert_eq!(row["generation"], identity.generation);
    assert_eq!(row["original_generation"], identity.generation);
    assert_eq!(row["event_version"], first["event_version"]);
    assert_eq!(row["request_id"], first["request_id"]);
    assert_eq!(row["digest_chars"], 64);
    assert_eq!(
        serde_json::from_str::<Value>(s(&row, "evidence"))?,
        json!([first["event_id"]])
    );
    assert_eq!(counts(&read.db)?, (1, 1, 1, 0, 0));

    let next = store.record_learning_question(&QuestionIntent {
        identity: identity.clone(),
        text: "再试一次？".into(),
    })?;
    let legacy = AnswerIntent {
        identity: identity.clone(),
        request_id: "old-typed".into(),
        question: AnswerSourceRef {
            event_id: s(&next, "event_id").into(),
            event_version: next["event_version"].as_i64().unwrap(),
        },
        input: AnswerInput::Typed {},
        revision: AnswerRevision::Initial {},
        hint: None,
        text: "  旧输入保留\n".into(),
    };
    let saved = store.record_learner_answer(&legacy)?;
    assert_eq!(saved["schema_version"], 1);
    assert_eq!(saved["answer_text"], legacy.text);
    assert_eq!(saved["input_source"], "typed");
    assert_eq!(
        store.learner_answer_evidence(
            &identity.learner_id,
            &identity.session_id,
            s(&saved, "event_id")
        )?,
        saved
    );
    assert!(saved.get("submission_id").is_none());
    assert!(
        read.lookup_submission(&SubmissionLookupV2 {
            client_submission_id: legacy.request_id,
            ..lookup
        })?
        .is_none()
    );
    assert_eq!(counts(&read.db)?, (2, 2, 1, 0, 0));
    Ok(())
}
