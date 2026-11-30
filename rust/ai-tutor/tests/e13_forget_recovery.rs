//! A real process exits with the SQLite transaction open or immediately after
//! COMMIT, before it sends a response. All learner text belongs to this fixture.
use ai_tutor::store::{
    AnswerIdentity, AnswerRevision, AnswerSourceRef, AnswerSubmissionV2, ConfirmedInputSource,
    ForgetConfirmationIntentV2, QuestionIntent, Store, SubmissionLookupV2, SubmissionOriginV2,
    TurnSubmissionV2, s,
};
use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use serde_json::json;
use std::{path::Path, process::Command};

const CASE: &str = "a_process_exit_before_and_after_consent_recovers_only_the_original_intent";

fn connection(path: &Path, flags: OpenFlags) -> Result<Store> {
    Ok(Store {
        db: Connection::open_with_flags(path, flags)?,
        namespace: "simulator".into(),
    })
}

fn child(path: &Path, intent: &ForgetConfirmationIntentV2, before_commit: bool) -> Result<()> {
    // Opening another Workstation would perform startup recovery on a live owner.
    // This client writes through the exact Store transaction used by the handler.
    let store = connection(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    if before_commit {
        store.db.execute_batch("BEGIN IMMEDIATE")?;
    }
    let receipt = store.commit_forget_confirmation_v2(intent)?;
    assert_eq!(receipt["replayed"], false);
    assert_eq!(
        store.lookup_forget_confirmation_v2(intent)?["committed"],
        true
    );
    // Skip every Rust destructor, including the open transaction's rollback.
    std::process::exit(if before_commit { 71 } else { 72 });
}

#[test]
fn a_process_exit_before_and_after_consent_recovers_only_the_original_intent() -> Result<()> {
    if let Some(dir) = std::env::var_os("E13_FORGET_CHILD_DIR") {
        let dir = Path::new(&dir);
        let intent = serde_json::from_slice(&std::fs::read(dir.join("consent.json"))?)?;
        return child(
            &dir.join("lesson.db"),
            &intent,
            std::env::var_os("E13_FORGET_BEFORE").is_some(),
        );
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("lesson.db");
    let store = Store::open(&path, "simulator")?;
    let learner = store.create_learner("synthetic rollback", "en", "guided")?;
    let lid = s(&learner, "learner_id");
    let session = store.create_session_with_kind(lid, "curiosity")?;
    let sid = s(&session, "session_id");
    let id = AnswerIdentity {
        namespace: "simulator".into(),
        learner_epoch: 0,
        learner_id: lid.into(),
        session_id: sid.into(),
        activity_id: s(&session, "activity_id").into(),
        generation: 0,
    };
    let question = store.record_learning_question(&QuestionIntent {
        identity: id.clone(),
        text: "Which letter?".into(),
    })?;
    let exact_words = "  B — 🐋\n";
    let answer = store.commit_answer_submission(
        &AnswerSubmissionV2 {
            schema_version: 2,
            identity: id.clone(),
            client_submission_id: "independent-answer".into(),
            text: exact_words.into(),
            input_origin: SubmissionOriginV2::Typed {},
            question: AnswerSourceRef {
                event_id: s(&question, "event_id").into(),
                event_version: question["event_version"].as_i64().unwrap(),
            },
            revision: AnswerRevision::Initial {},
            hint: None,
        },
        ConfirmedInputSource::Typed,
    )?;
    let turn = store.commit_turn_submission(
        &TurnSubmissionV2 {
            schema_version: 2,
            identity: id.clone(),
            client_submission_id: "withdrawn-input".into(),
            text: "Synthetic input to withdraw".into(),
            input_origin: SubmissionOriginV2::Typed {},
            auto_speak: false,
        },
        None,
        ConfirmedInputSource::Typed,
    )?;
    let generation = turn["generation"].as_i64().unwrap();
    let target = s(&turn, "event_id");
    let preview = store.preview_selective_forget(lid, "withdraw_source", target)?;
    let intent = ForgetConfirmationIntentV2 {
        schema_version: 2,
        confirmation_id: "consent-tab-one".into(),
        identity: AnswerIdentity {
            generation,
            ..id.clone()
        },
        mode: "withdraw_source".into(),
        target_id: target.into(),
        preview_digest: s(&preview, "preview_digest").into(),
    };
    std::fs::write(
        dir.path().join("consent.json"),
        serde_json::to_vec(&intent)?,
    )?;
    drop(store);
    let run = |before: bool| -> Result<()> {
        let mut command = Command::new(std::env::current_exe()?);
        command
            .args(["--exact", CASE])
            .env("E13_FORGET_CHILD_DIR", dir.path())
            .env_remove("E13_FORGET_BEFORE");
        if before {
            command.env("E13_FORGET_BEFORE", "1");
        }
        let output = command.output()?;
        assert_eq!(
            output.status.code(),
            Some(if before { 71 } else { 72 }),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    };
    run(true)?;
    let reader = connection(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(
        reader.lookup_forget_confirmation_v2(&intent)?["status"],
        "not_found"
    );
    let stored_generation = || {
        reader.db.query_row(
            "SELECT generation FROM sessions WHERE session_id=?",
            [sid],
            |r| r.get::<_, i64>(0),
        )
    };
    assert_eq!(stored_generation()?, generation);
    assert_eq!(reader.source_events(lid, &[target.to_owned()])?.len(), 1);
    let lookup = |nonce: &str| SubmissionLookupV2 {
        schema_version: 2,
        identity: id.clone(),
        client_submission_id: nonce.into(),
    };
    assert_eq!(
        reader
            .lookup_submission(&lookup("withdrawn-input"))?
            .unwrap()["status"],
        "accepted"
    );
    run(false)?;
    let original = reader.lookup_forget_confirmation_v2(&intent)?;
    assert_eq!(original["impact"], preview["impact"]);
    assert_eq!(original["identity"]["generation"], generation);
    assert_eq!(original["generation_after"], generation + 1);
    assert_eq!(original["replayed"], true);
    assert_eq!(
        reader
            .lookup_submission(&lookup("withdrawn-input"))?
            .unwrap()["status"],
        "revoked"
    );
    let other = reader
        .lookup_submission(&lookup("independent-answer"))?
        .unwrap();
    assert_eq!(other["event_id"], answer["event_id"]);
    assert_eq!(other["teaching"]["state"], "not_requested");
    assert_eq!(
        reader.source_events(lid, &[s(&answer, "event_id").into()])?[0]["content"]["text"],
        exact_words
    );
    let wrong_id = ForgetConfirmationIntentV2 {
        confirmation_id: "consent-tab-two".into(),
        ..intent.clone()
    };
    let bad_digest = ForgetConfirmationIntentV2 {
        preview_digest: "0".repeat(64),
        ..intent.clone()
    };
    let before = reader.rows("SELECT total_changes() AS writes,(SELECT COUNT(*) FROM teaching_outbox_v2) AS outbox,
        (SELECT COUNT(*) FROM provider_runs) AS calls,(SELECT COUNT(*) FROM forget_confirmation_receipts_v2) AS receipts",[])?;
    for _ in 0..2 {
        let reopened = Store::open(&path, "simulator")?;
        assert_eq!(reader.lookup_forget_confirmation_v2(&intent)?, original);
        assert_eq!(reopened.commit_forget_confirmation_v2(&intent)?, original);
        assert_eq!(
            reader.lookup_forget_confirmation_v2(&wrong_id)?["status"],
            "not_found"
        );
        assert_eq!(
            Store::selective_forget_repreview(
                &reader
                    .lookup_forget_confirmation_v2(&bad_digest)
                    .unwrap_err()
            )
            .unwrap()["code"],
            "confirmation_payload_mismatch"
        );
        assert!(reopened.commit_forget_confirmation_v2(&wrong_id).is_err());
        assert_eq!(stored_generation()?, generation + 1);
    }
    let after = reader.rows("SELECT total_changes() AS writes,(SELECT COUNT(*) FROM teaching_outbox_v2) AS outbox,
        (SELECT COUNT(*) FROM provider_runs) AS calls,(SELECT COUNT(*) FROM forget_confirmation_receipts_v2) AS receipts",[])?;
    assert_eq!(before, after);
    assert_eq!(
        before,
        vec![json!({"writes":0,"outbox":1,"calls":0,"receipts":1})]
    );
    assert_eq!(
        reader
            .db
            .query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))?,
        "ok"
    );
    assert!(reader.source_events(lid, &[target.to_owned()])?.is_empty());
    Ok(())
}
