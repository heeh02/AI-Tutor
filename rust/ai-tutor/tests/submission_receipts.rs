//! Actual SQLite and Store lifecycles. No provider is invoked by these tests.
use ai_tutor::{
    context::build_context,
    store::{
        AnswerIdentity, ConfirmedInputSource, Store, SubmissionLookupV2, SubmissionOriginV2,
        TurnSubmissionV2, s,
    },
};
use anyhow::Result;
use serde_json::{Value, json};
use std::sync::{Arc, Barrier};

struct Lesson {
    dir: tempfile::TempDir,
    store: Store,
    intent: TurnSubmissionV2,
}

impl Lesson {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("submissions.db"), "simulator")?;
        let learner = store.create_learner("Synthetic", "zh", "guided")?;
        let session = store.create_session_with_kind(s(&learner, "learner_id"), "story")?;
        let identity = AnswerIdentity {
            namespace: "simulator".into(),
            learner_id: s(&learner, "learner_id").into(),
            learner_epoch: 0,
            session_id: s(&session, "session_id").into(),
            activity_id: s(&session, "activity_id").into(),
            generation: 0,
        };
        let intent = TurnSubmissionV2 {
            schema_version: 2,
            identity,
            client_submission_id: "same-click".into(),
            text: "  鲸鱼🌙\n".into(),
            input_origin: SubmissionOriginV2::Typed {},
            auto_speak: false,
        };
        Ok(Self { dir, store, intent })
    }

    fn second(&self) -> Result<Store> {
        Store::open(self.dir.path().join("submissions.db"), "simulator")
    }
}

fn lookup(intent: &TurnSubmissionV2) -> SubmissionLookupV2 {
    SubmissionLookupV2 {
        schema_version: 2,
        identity: intent.identity.clone(),
        client_submission_id: intent.client_submission_id.clone(),
    }
}

fn counts(store: &Store) -> Result<Vec<i64>> {
    [
        "SELECT count(*) FROM education_event_meta WHERE kind='learner_statement' AND status='active'",
        "SELECT count(*) FROM turns WHERE role='user'",
        "SELECT count(*) FROM submission_receipts_v2",
        "SELECT count(*) FROM teaching_outbox_v2",
        "SELECT count(*) FROM provider_runs",
    ].iter().map(|query|Ok(store.db.query_row(query,[],|r|r.get(0))?)).collect()
}

fn provider_request(store: &Store, intent: &TurnSubmissionV2, receipt: &Value) -> Result<Value> {
    let id = &intent.identity;
    let context = build_context(
        store,
        &store.session(&id.session_id)?,
        &store.learner(&id.learner_id)?,
        &intent.text,
        s(receipt, "event_id"),
        &json!({}),
    )?;
    store.start_run(s(receipt, "request_id"), &id.learner_id, &id.session_id, 0)?;
    Ok(
        json!({"request_id":receipt["request_id"],"learner_id":id.learner_id,"session_id":id.session_id,
        "generation":receipt["generation"],"context":context}),
    )
}

fn code(error: &anyhow::Error) -> Value {
    Store::submission_conflict(error).unwrap()["code"].clone()
}

#[test]
fn two_connections_commit_and_claim_once_then_a_lost_post_send_result_stays_unknown() -> Result<()>
{
    let lesson = Lesson::new()?;
    let second = lesson.second()?;
    let Lesson { dir, store, intent } = lesson;
    let gate = Arc::new(Barrier::new(2));
    let peer_gate = Arc::clone(&gate);
    let peer_intent = intent.clone();
    let peer = std::thread::spawn(move || -> Result<_> {
        peer_gate.wait();
        let receipt =
            second.commit_turn_submission(&peer_intent, None, ConfirmedInputSource::Typed)?;
        Ok((second, receipt))
    });
    gate.wait();
    let local = store.commit_turn_submission(&intent, None, ConfirmedInputSource::Typed)?;
    let (second, remote) = peer.join().unwrap()?;
    assert_eq!(local["submission_id"], remote["submission_id"]);
    assert_eq!(local["request_id"], remote["request_id"]);
    assert_ne!(local["replayed"], remote["replayed"]);
    assert_eq!(local["original_generation"], 0);
    assert_eq!(local["generation"], 1);
    assert_eq!(local["teaching"]["state"], "pending");
    assert_eq!(counts(&store)?, [1, 1, 1, 1, 0]);
    assert!(!local.to_string().contains("鲸鱼"));
    let stored = store
        .one(
            "SELECT content,evidence FROM turns WHERE turn_id=?",
            [s(&local, "turn_id")],
        )?
        .unwrap();
    assert_eq!(stored["content"], intent.text);
    assert_eq!(
        serde_json::from_str::<Value>(s(&stored, "evidence"))?,
        json!([local["event_id"]])
    );

    let rid = s(&local, "request_id");
    let gate = Arc::new(Barrier::new(2));
    let peer_gate = Arc::clone(&gate);
    let peer_rid = rid.to_owned();
    let peer = std::thread::spawn(move || -> Result<_> {
        peer_gate.wait();
        let token = second.claim_teaching_task(&peer_rid)?;
        Ok((second, token))
    });
    gate.wait();
    let token = store.claim_teaching_task(rid)?;
    let (second, peer_token) = peer.join().unwrap()?;
    assert_ne!(token.is_some(), peer_token.is_some());
    let token = token.or(peer_token).unwrap();
    let request = provider_request(&store, &intent, &local)?;
    assert_eq!(
        code(
            &store
                .begin_teaching_send(&request, "stale-claim")
                .unwrap_err()
        ),
        "teaching_claim_unavailable"
    );
    let mut changed_request = request.clone();
    changed_request["context"]["user_input"] = json!("fabricated");
    assert!(store.begin_teaching_send(&changed_request, &token).is_err());
    assert_eq!(
        store.lookup_submission(&lookup(&intent))?.unwrap()["teaching"]["state"],
        "claimed"
    );
    store.begin_teaching_send(&request, &token)?;
    assert_eq!(
        code(&second.begin_teaching_send(&request, &token).unwrap_err()),
        "teaching_claim_unavailable"
    );
    assert_eq!(
        second.lookup_submission(&lookup(&intent))?.unwrap()["teaching"]["state"],
        "sending"
    );
    drop(second);
    drop(store);

    let store = Store::open(dir.path().join("submissions.db"), "simulator")?;
    let recovered = store.recover_teaching_outbox()?;
    assert_eq!(recovered["unknown"], 1);
    assert_eq!(store.recover_teaching_outbox()?["unknown"], 0);
    let replay = store.replay_turn_submission(&intent)?.unwrap();
    assert_eq!(replay["status"], "accepted");
    assert_eq!(replay["request_id"], local["request_id"]);
    assert_eq!(replay["generation"], 1);
    assert_eq!(replay["teaching"]["state"], "unknown");
    assert!(!replay.to_string().contains(&token));
    assert!(store.claim_teaching_task(rid)?.is_none());
    assert!(
        store
            .finish_teaching_task(rid, &token, "completed")
            .is_err()
    );
    assert_eq!(counts(&store)?, [1, 1, 1, 1, 1]);
    Ok(())
}

#[test]
fn a_failed_outbox_write_rolls_back_the_generation_words_receipt_and_recording_consumption()
-> Result<()> {
    let Lesson {
        dir: _dir,
        store,
        mut intent,
    } = Lesson::new()?;
    intent.input_origin = SubmissionOriginV2::ConfirmedTranscript {
        receipt_id: "recording-alpha".into(),
    };
    let voice = || ConfirmedInputSource::AsrConfirmed {
        transcript: " 本机原转写 ".into(),
    };
    store.db.execute_batch(
        "CREATE TEMP TRIGGER break_outbox BEFORE INSERT ON teaching_outbox_v2
        BEGIN SELECT RAISE(ABORT,'injected write interruption'); END;",
    )?;
    let error = store
        .commit_turn_submission(&intent, None, voice())
        .unwrap_err();
    assert!(error.to_string().contains("injected write interruption"));
    assert_eq!(counts(&store)?, [0, 0, 0, 0, 0]);
    assert_eq!(store.session(&intent.identity.session_id)?["generation"], 0);
    assert!(store.lookup_submission(&lookup(&intent))?.is_none());
    store.db.execute_batch("DROP TRIGGER break_outbox")?;
    let accepted = store.commit_turn_submission(&intent, None, voice())?;
    // Simulates the resolver having already cleared its volatile copy. Existing success is consulted first.
    let replay = store.commit_turn_submission(&intent, None, ConfirmedInputSource::Unspecified)?;
    assert_eq!(replay["submission_id"], accepted["submission_id"]);
    assert_eq!(replay["replayed"], true);
    let mut other = intent.clone();
    other.client_submission_id = "second-intent".into();
    other.identity.generation = 1;
    assert_eq!(
        code(
            &store
                .commit_turn_submission(&other, None, voice())
                .unwrap_err()
        ),
        "recording_receipt_used"
    );
    assert_eq!(counts(&store)?, [1, 1, 1, 1, 0]);
    Ok(())
}

#[test]
fn conflicts_check_the_entire_payload_and_recovery_keeps_scope_before_reading_receipts()
-> Result<()> {
    let Lesson {
        dir: _dir,
        store,
        intent,
    } = Lesson::new()?;
    let accepted = store.commit_turn_submission(&intent, None, ConfirmedInputSource::Typed)?;
    for mut changed in [
        intent.clone(),
        intent.clone(),
        intent.clone(),
        intent.clone(),
    ]
    .into_iter()
    .enumerate()
    {
        match changed.0 {
            0 => changed.1.text.push(' '),
            1 => changed.1.input_origin = SubmissionOriginV2::ReviewedText {},
            2 => changed.1.auto_speak = true,
            _ => changed.1.identity.generation += 1,
        }
        assert_eq!(
            code(&store.replay_turn_submission(&changed.1).unwrap_err()),
            "submission_payload_conflict"
        );
    }
    let mut status = lookup(&intent);
    status.identity.generation = 1;
    assert_eq!(
        code(&store.lookup_submission(&status).unwrap_err()),
        "submission_generation_changed"
    );
    status.identity = intent.identity.clone();
    status.identity.learner_epoch = 1;
    assert_eq!(
        code(&store.lookup_submission(&status).unwrap_err()),
        "submission_scope_unavailable"
    );
    let next = store.create_session_with_kind(&intent.identity.learner_id, "story")?;
    assert_eq!(
        code(&store.lookup_submission(&lookup(&intent)).unwrap_err()),
        "submission_scope_unavailable"
    );
    status.identity = intent.identity.clone();
    status.identity.session_id = s(&next, "session_id").into();
    status.identity.activity_id = s(&next, "activity_id").into();
    assert_eq!(
        code(&store.lookup_submission(&status).unwrap_err()),
        "submission_scope_unavailable"
    );
    assert!(
        store
            .claim_teaching_task(s(&accepted, "request_id"))?
            .is_none()
    );
    assert_eq!(counts(&store)?, [1, 1, 1, 1, 0]);
    Ok(())
}

#[test]
fn only_the_exact_cancelled_idle_generation_can_create_the_single_new_turn() -> Result<()> {
    let Lesson {
        dir: _dir,
        store,
        intent,
    } = Lesson::new()?;
    let sid = &intent.identity.session_id;
    assert_eq!(
        code(
            &store
                .commit_turn_submission(&intent, Some(1), ConfirmedInputSource::Typed)
                .unwrap_err()
        ),
        "submission_generation_changed"
    );
    let cancelled = store.bump(sid, "idle")?;
    store.set_status(sid, "generating")?;
    assert_eq!(
        code(
            &store
                .commit_turn_submission(&intent, Some(cancelled), ConfirmedInputSource::Typed)
                .unwrap_err()
        ),
        "submission_generation_changed"
    );
    store.set_status(sid, "idle")?;
    assert_eq!(
        code(
            &store
                .commit_turn_submission(&intent, Some(cancelled + 1), ConfirmedInputSource::Typed)
                .unwrap_err()
        ),
        "submission_generation_changed"
    );
    let receipt =
        store.commit_turn_submission(&intent, Some(cancelled), ConfirmedInputSource::Typed)?;
    assert_eq!(receipt["generation"], 2);
    let token = store
        .claim_teaching_task(s(&receipt, "request_id"))?
        .unwrap();
    let recovered = store.recover_teaching_outbox()?;
    assert_eq!(recovered["released_pending"], 1);
    let new_token = store
        .claim_teaching_task(s(&receipt, "request_id"))?
        .unwrap();
    assert_ne!(new_token, token);
    assert!(
        store
            .finish_teaching_task(s(&receipt, "request_id"), &token, "failed")
            .is_err()
    );
    store.finish_teaching_task(s(&receipt, "request_id"), &new_token, "failed")?;
    assert_eq!(
        store.lookup_submission(&lookup(&intent))?.unwrap()["teaching"]["state"],
        "failed"
    );
    assert_eq!(counts(&store)?, [1, 1, 1, 1, 0]);
    Ok(())
}

#[test]
fn response_lost_then_raw_source_withdrawn_only_a_revoked_receipt_survives_restart() -> Result<()> {
    let Lesson { dir, store, intent } = Lesson::new()?;
    let accepted = store.commit_turn_submission(&intent, None, ConfirmedInputSource::Typed)?;
    let rid = s(&accepted, "request_id");
    let token = store.claim_teaching_task(rid)?.unwrap();
    let request = provider_request(&store, &intent, &accepted)?;
    store.begin_teaching_send(&request, &token)?;
    let preview = store.preview_selective_forget(
        &intent.identity.learner_id,
        "withdraw_source",
        s(&accepted, "event_id"),
    )?;
    assert_eq!(
        preview["impact"]["submission_receipts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(preview["impact"]["teaching_outbox"][0]["status"], "sending");
    store.commit_selective_forget(
        &intent.identity.learner_id,
        "withdraw_source",
        s(&accepted, "event_id"),
        0,
        s(&preview, "preview_digest"),
    )?;
    assert!(
        store
            .finish_teaching_task(rid, &token, "completed")
            .is_err()
    );
    drop(store);
    let store = Store::open(dir.path().join("submissions.db"), "simulator")?;
    store.recover_teaching_outbox()?;
    let status = store.lookup_submission(&lookup(&intent))?.unwrap();
    assert_eq!(status["status"], "revoked");
    assert_eq!(status["teaching"]["state"], "revoked");
    assert_eq!(status["payload_digest"], accepted["payload_digest"]);
    assert!(!status.to_string().contains("鲸鱼"));
    assert!(store.claim_teaching_task(rid)?.is_none());
    assert_eq!(
        store.commit_turn_submission(&intent, None, ConfirmedInputSource::Typed)?,
        status
    );
    assert_eq!(counts(&store)?, [0, 0, 1, 1, 0]);
    Ok(())
}

#[test]
fn forgetting_a_consumed_summary_retires_only_its_task_and_preserves_the_independent_submission()
-> Result<()> {
    let Lesson {
        dir: _dir,
        store,
        mut intent,
    } = Lesson::new()?;
    let id = intent.identity.clone();
    let source = store.record_education_event(
        &id.learner_id,
        &id.session_id,
        "simulated",
        "learner_statement",
        &json!({"text":"lighthouse story detail"}),
    )?;
    let memory = store
        .add_memory(
            &id.learner_id,
            &json!({"kind":"reported_progress","scope":"current_activity",
        "content":"lighthouse story detail","source_event_ids":[source["event_id"]]}),
            id.learner_epoch,
        )?
        .unwrap();
    intent.text = "  lighthouse  ".into();
    let accepted = store.commit_turn_submission(&intent, None, ConfirmedInputSource::Typed)?;
    let rid = s(&accepted, "request_id");
    let token = store.claim_teaching_task(rid)?.unwrap();
    let request = provider_request(&store, &intent, &accepted)?;
    assert!(
        request["context"]["slow_memory"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["memory_id"] == memory)
    );
    let initial = store.preview_selective_forget(&id.learner_id, "forget_summary", &memory)?;
    assert_eq!(initial["impact"]["teaching_outbox"], json!([]));
    store.begin_teaching_send(&request, &token)?;
    let stale = store
        .commit_selective_forget(
            &id.learner_id,
            "forget_summary",
            &memory,
            id.learner_epoch,
            s(&initial, "preview_digest"),
        )
        .unwrap_err();
    let fresh = &Store::selective_forget_repreview(&stale).unwrap()["preview"];
    assert_eq!(fresh["impact"]["teaching_outbox"][0]["request_id"], rid);
    assert_eq!(fresh["impact"]["submission_receipts"], json!([]));
    store.commit_selective_forget(
        &id.learner_id,
        "forget_summary",
        &memory,
        id.learner_epoch,
        s(fresh, "preview_digest"),
    )?;
    let status = store.lookup_submission(&lookup(&intent))?.unwrap();
    assert_eq!(status["status"], "accepted");
    assert_eq!(status["teaching"]["state"], "revoked");
    let user_turn = store
        .one(
            "SELECT content FROM turns WHERE turn_id=?",
            [s(&accepted, "turn_id")],
        )?
        .unwrap();
    assert_eq!(user_turn["content"], intent.text);
    assert!(
        store
            .finish_teaching_task(rid, &token, "completed")
            .is_err()
    );
    assert!(store.claim_teaching_task(rid)?.is_none());
    Ok(())
}

#[test]
fn fresh_preflight_rejects_invalid_text_ticket_and_generation_before_workstation_cancellation()
-> Result<()> {
    let Lesson {
        dir: _dir,
        store,
        intent,
    } = Lesson::new()?;
    assert!(store.replay_turn_submission(&intent)?.is_none());
    for (i, mut invalid) in std::iter::repeat_n(intent.clone(), 7).enumerate() {
        match i {
            0 => invalid.text = " \n\u{3000}".into(),
            1 => invalid.text = "界".repeat(4001),
            2 => {
                invalid.input_origin = SubmissionOriginV2::ConfirmedTranscript {
                    receipt_id: " ".into(),
                }
            }
            3 => invalid.identity.generation = 1,
            4 => invalid.client_submission_id = "invalid nonce".into(),
            5 => invalid.schema_version = 1,
            _ => invalid.identity.activity_id.push('x'),
        }
        assert!(store.replay_turn_submission(&invalid).is_err(), "{i}");
    }
    assert_eq!(store.session(&intent.identity.session_id)?["generation"], 0);
    assert_eq!(counts(&store)?, [0, 0, 0, 0, 0]);
    Ok(())
}

#[test]
fn only_the_matching_persisted_completion_survives_late_finalization_and_a_crash_gap() -> Result<()>
{
    for restart in [false, true] {
        let Lesson { dir, store, intent } = Lesson::new()?;
        let receipt = store.commit_turn_submission(&intent, None, ConfirmedInputSource::Typed)?;
        let rid = s(&receipt, "request_id");
        let token = store.claim_teaching_task(rid)?.unwrap();
        let request = provider_request(&store, &intent, &receipt)?;
        store.begin_teaching_send(&request, &token)?;
        let sid = &intent.identity.session_id;
        let generation = receipt["generation"].as_i64().unwrap();
        assert!(
            store
                .finish_teaching_task(rid, &token, "completed")
                .is_err()
        );
        store.add_turn(
            sid,
            "unrelated-request",
            generation,
            "assistant",
            "别的真实回复",
            "generated",
            &[],
        )?;
        store.end_run(rid, "completed", 1)?;
        // A provider-run label and an unrelated reply cannot prove this task's outcome.
        assert!(
            store
                .finish_teaching_task(rid, &token, "completed")
                .is_err()
        );
        store.add_turn(
            sid,
            rid,
            generation,
            "assistant",
            "已经保存的本次回复",
            "generated",
            &[s(&receipt, "event_id").to_owned()],
        )?;
        store.bump(sid, "idle")?;
        if restart {
            drop(store);
            let restored = Store::open(dir.path().join("submissions.db"), "simulator")?;
            let report = restored.recover_teaching_outbox()?;
            assert_eq!(report["completed"], 1);
            assert_eq!(report["unknown"], 0);
            assert_eq!(
                restored.lookup_submission(&lookup(&intent))?.unwrap()["teaching"]["state"],
                "completed"
            );
            assert!(restored.claim_teaching_task(rid)?.is_none());
        } else {
            store.finish_teaching_task(rid, &token, "completed")?;
            assert_eq!(
                store.lookup_submission(&lookup(&intent))?.unwrap()["teaching"]["state"],
                "completed"
            );
        }
    }
    Ok(())
}
