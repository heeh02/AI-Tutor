//! Ordered interleavings on independent SQLite connections. Provider contexts
//! come from the production builder. Model transport and hardware are unused.
use ai_tutor::{
    context::build_context,
    memory_embedding::EmbeddingProfile,
    store::{
        AnswerIdentity, ConfirmedInputSource, ForgetConfirmationIntentV2, MemoryJobLimits, Store,
        SubmissionLookupV2, SubmissionOriginV2, TurnSubmissionV2, s,
    },
};
use anyhow::Result;
use rusqlite::params;
use serde_json::{Value, json};

struct Setup {
    dir: tempfile::TempDir,
    store: Store,
    worker: Store,
    id: AnswerIdentity,
}

impl Setup {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("race.db");
        let store = Store::open(&path, "simulator")?;
        let worker = Store::open(&path, "simulator")?;
        let learner = store.create_learner("synthetic", "zh", "guided")?;
        let lid = s(&learner, "learner_id");
        let session = store.create_session_with_kind(lid, "story")?;
        let id = AnswerIdentity {
            namespace: "simulator".into(),
            learner_id: lid.into(),
            session_id: s(&session, "session_id").into(),
            activity_id: s(&session, "activity_id").into(),
            learner_epoch: 0,
            generation: 0,
        };
        Ok(Self {
            dir,
            store,
            worker,
            id,
        })
    }

    fn source(&self, text: &str) -> Result<String> {
        let e = self.store.record_education_event(
            &self.id.learner_id,
            &self.id.session_id,
            "simulated",
            "learner_statement",
            &json!({"text":text}),
        )?;
        Ok(s(&e, "event_id").to_owned())
    }

    fn memory(&self, raw: &str, words: &str) -> Result<String> {
        Ok(self
            .store
            .add_memory(
                &self.id.learner_id,
                &json!({"kind":"reported_progress","scope":"current_activity",
            "content":words,"source_event_ids":[raw]}),
                0,
            )?
            .unwrap())
    }

    fn intent(&self, mode: &str, target: &str) -> Result<ForgetConfirmationIntentV2> {
        let preview = self
            .store
            .preview_selective_forget(&self.id.learner_id, mode, target)?;
        let mut identity = self.id.clone();
        identity.generation = self.store.session(&self.id.session_id)?["generation"]
            .as_i64()
            .unwrap();
        Ok(ForgetConfirmationIntentV2 {
            schema_version: 2,
            confirmation_id: "one-reviewed-graph".into(),
            identity,
            mode: mode.into(),
            target_id: target.into(),
            preview_digest: s(&preview, "preview_digest").into(),
        })
    }

    fn stale(&self, old: &ForgetConfirmationIntentV2) {
        let err = self.store.commit_forget_confirmation_v2(old).unwrap_err();
        let reason = Store::selective_forget_repreview(&err).unwrap();
        assert_eq!(reason["code"], "stale_preview");
        assert_ne!(reason["preview"]["preview_digest"], old.preview_digest);
        assert_eq!(
            self.store.lookup_forget_confirmation_v2(old).unwrap()["status"],
            "not_found"
        );
    }

    fn submit(&self, words: &str) -> Result<(TurnSubmissionV2, Value)> {
        let intent = TurnSubmissionV2 {
            schema_version: 2,
            identity: self.id.clone(),
            client_submission_id: "lost-submit".into(),
            text: words.into(),
            input_origin: SubmissionOriginV2::Typed {},
            auto_speak: false,
        };
        let receipt =
            self.store
                .commit_turn_submission(&intent, None, ConfirmedInputSource::Typed)?;
        Ok((intent, receipt))
    }

    fn request(&self, words: &str, receipt: &Value) -> Result<Value> {
        let rid = s(receipt, "request_id");
        let sid = &self.id.session_id;
        let lid = &self.id.learner_id;
        let session = self.worker.session(sid)?;
        let context = build_context(
            &self.worker,
            &session,
            &self.worker.learner(lid)?,
            words,
            s(receipt, "event_id"),
            &json!({}),
        )?;
        self.worker.start_run(rid, lid, sid, 0)?;
        Ok(
            json!({"request_id":rid,"session_id":sid,"learner_id":lid,"generation":receipt["generation"],"context":context}),
        )
    }
}

#[test]
fn lease_send_embedding_overwrite_and_late_result_each_test_the_reviewed_version() -> Result<()> {
    let f = Setup::new()?;
    let eid = f.source("  合成源🛰  ")?;
    let mid = f.memory(&eid, "合成源阶段记录")?;
    let limits = MemoryJobLimits::default();
    let job = f.store.enqueue_memory_job(
        &f.id.learner_id,
        &f.id.session_id,
        std::slice::from_ref(&eid),
        "synthetic",
        &limits,
        1000,
    )?;
    let before_claim = f.intent("withdraw_source", &eid)?;
    let claim = f
        .worker
        .claim_memory_job_for("worker", &limits, 1010, s(&job, "job_id"))?
        .unwrap();
    f.stale(&before_claim);
    let before_send = f.intent("withdraw_source", &eid)?;
    f.worker.mark_memory_job_started(&claim["receipt"], 1011)?;
    f.stale(&before_send);
    let profile = EmbeddingProfile::E5NativeFp32;
    let key = profile.model_key();
    let snap = f
        .worker
        .embedding_work(&f.id.learner_id, &key, 8)?
        .into_iter()
        .find(|s| s.memory_id == mid)
        .unwrap();
    let mut vector = vec![0.0; profile.dimension()];
    vector[0] = 1.0;
    let unindexed = f.intent("withdraw_source", &eid)?;
    assert!(f.worker.commit_memory_embedding(&snap, &key, &vector)?);
    f.stale(&unindexed);
    let first_vector = f.intent("withdraw_source", &eid)?;
    vector.swap(0, 1);
    assert!(f.worker.commit_memory_embedding(&snap, &key, &vector)?);
    f.stale(&first_vector);

    let current = f.intent("withdraw_source", &eid)?;
    let receipt = f.store.commit_forget_confirmation_v2(&current)?;
    assert_eq!(
        receipt["impact"]["active_job_attempts"][0]["status"],
        "started"
    );
    assert!(
        f.worker
            .mark_memory_job_started(&claim["receipt"], 1012)
            .is_err()
    );
    assert!(
        f.worker
            .stage_memory_candidates(&claim["receipt"], &[], 1013)
            .is_err()
    );
    assert!(!f.worker.commit_memory_embedding(&snap, &key, &vector)?);
    assert_eq!(
        f.worker
            .memory_job_status(&f.id.learner_id, s(&job, "job_id"))?["status"],
        "invalidated"
    );
    assert_eq!(
        f.worker.db.query_row(
            "SELECT count(*) FROM selective_embedding_revisions",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    Ok(())
}

#[test]
fn source_revision_invalidates_consent_and_preserves_the_new_independent_revision() -> Result<()> {
    let f = Setup::new()?;
    let raw = f.source("old words")?;
    let old = f.intent("withdraw_source", &raw)?;
    // Inject a revision without changing scope to isolate digest comparison.
    f.worker.db.execute(
        "UPDATE education_event_meta SET version=version+1 WHERE event_id=?",
        [&raw],
    )?;
    f.stale(&old);
    let refreshed = f.intent("withdraw_source", &raw)?;
    // The public correction removes the old source and advances the learner
    // epoch. Even an exact old intent cannot read or commit in the new scope.
    let corrected = f.worker.revise_education_event(
        &f.id.learner_id,
        &f.id.session_id,
        &raw,
        "simulated",
        &json!({"text":"corrected words"}),
    )?;
    let err = f
        .store
        .commit_forget_confirmation_v2(&refreshed)
        .unwrap_err();
    assert_eq!(
        Store::selective_forget_repreview(&err).unwrap()["code"],
        "confirmation_scope_changed"
    );
    assert!(
        f.store
            .preview_selective_forget(&f.id.learner_id, "withdraw_source", &raw)
            .is_err()
    );
    let evidence = f
        .store
        .source_events(&f.id.learner_id, &[s(&corrected, "event_id").into()])?;
    assert_eq!(evidence[0]["content"]["text"], "corrected words");
    Ok(())
}

#[test]
fn generated_shown_and_completed_updates_each_stale_consent_then_late_delivery_is_rejected()
-> Result<()> {
    let f = Setup::new()?;
    let (input, receipt) = f.submit("lighthouse test")?;
    let request = f.request(&input.text, &receipt)?;
    let rid = s(&receipt, "request_id");
    let eid = s(&receipt, "event_id");
    let sid = &f.id.session_id;
    let before_context = f.intent("withdraw_source", eid)?;
    f.worker.bind_tutor_context(&request)?;
    f.stale(&before_context);
    let before_reply = f.intent("withdraw_source", eid)?;
    let tid = f.worker.add_turn(
        sid,
        rid,
        1,
        "assistant",
        "synthetic response",
        "generated",
        &[],
    )?;
    f.stale(&before_reply);
    let before_shown = f.intent("withdraw_source", eid)?;
    f.worker.acknowledge(sid, &tid, "shown")?;
    f.stale(&before_shown);
    let before_done = f.intent("withdraw_source", eid)?;
    f.worker.end_run(rid, "completed", 7)?;
    f.stale(&before_done);
    f.store
        .commit_forget_confirmation_v2(&f.intent("withdraw_source", eid)?)?;
    assert!(f.worker.end_run(rid, "completed", 20).is_err());
    assert!(f.worker.acknowledge(sid, &tid, "shown").is_err());
    assert!(
        f.worker
            .acknowledge_speech(sid, &tid, "speech_started")
            .is_err()
    );
    assert!(
        f.worker
            .add_turn(sid, rid, 1, "assistant", "late response", "generated", &[])
            .is_err()
    );
    assert!(f.worker.start_run(rid, &f.id.learner_id, sid, 0).is_err());
    assert!(
        f.worker.session(sid)?["state"]["last_delivered_hint"]
            .as_str()
            .unwrap_or_default()
            .is_empty()
    );
    Ok(())
}

#[test]
fn repeated_terminal_notifications_preserve_the_first_status_and_latency() -> Result<()> {
    let f = Setup::new()?;
    let sid = &f.id.session_id;
    for rid in ["cancelled-first", "completed-first"] {
        f.store.start_run(rid, &f.id.learner_id, sid, 0)?;
    }

    f.store.end_run("cancelled-first", "cancelled", 7)?;
    assert!(
        f.worker
            .end_run("cancelled-first", "completed", 31)
            .is_err()
    );
    f.worker.end_run("cancelled-first", "cancelled", 32)?;
    f.worker.end_run("completed-first", "completed", 11)?;
    f.store.end_run("completed-first", "completed", 33)?;
    assert!(f.store.end_run("completed-first", "failed", 34).is_err());

    for (rid, status, latency) in [
        ("cancelled-first", "cancelled", 7),
        ("completed-first", "completed", 11),
    ] {
        let saved = f
            .store
            .one(
                "SELECT status,latency_ms FROM provider_runs WHERE request_id=?",
                [rid],
            )?
            .unwrap();
        assert_eq!(saved["status"], status);
        assert_eq!(saved["latency_ms"], latency);
    }
    Ok(())
}

#[test]
fn lost_submission_then_withdrawal_scrubs_the_receipt_and_all_three_precompletion_states()
-> Result<()> {
    for state in ["pending", "claimed", "sending"] {
        let f = Setup::new()?;
        let words = "  🪼秘密潜艇\n";
        let (input, receipt) = f.submit(words)?;
        let rid = s(&receipt, "request_id");
        let eid = s(&receipt, "event_id");
        let mut token = None;
        // Pending/claimed work can be withdrawn before any provider run exists.
        let request = if state == "sending" {
            f.request(words, &receipt)?
        } else {
            json!({"request_id":rid})
        };
        if state != "pending" {
            let previous = f.intent("withdraw_source", eid)?;
            token = f.worker.claim_teaching_task(rid)?;
            assert!(token.is_some());
            f.stale(&previous);
        }
        if state == "sending" {
            let previous = f.intent("withdraw_source", eid)?;
            f.worker
                .begin_teaching_send(&request, token.as_deref().unwrap())?;
            f.stale(&previous);
        }
        let withdrawn = f
            .store
            .commit_forget_confirmation_v2(&f.intent("withdraw_source", eid)?)?;
        assert_eq!(
            withdrawn["impact"]["submission_receipts"][0]["client_submission_id"],
            input.client_submission_id
        );
        assert_eq!(withdrawn["impact"]["teaching_outbox"][0]["status"], state);
        assert_eq!(withdrawn["generation_after"], 2);
        assert_eq!(f.worker.session(&f.id.session_id)?["status"], "idle");
        assert!(f.worker.claim_teaching_task(rid)?.is_none());
        if let Some(token) = token {
            assert!(f.worker.begin_teaching_send(&request, &token).is_err());
            assert!(
                f.worker
                    .finish_teaching_task(rid, &token, "completed")
                    .is_err()
            );
        }
        let restored = Store::open(f.dir.path().join("race.db"), "simulator")?;
        restored.recover_teaching_outbox()?;
        let original = restored
            .lookup_submission(&SubmissionLookupV2 {
                schema_version: 2,
                identity: input.identity.clone(),
                client_submission_id: input.client_submission_id.clone(),
            })?
            .unwrap();
        assert_eq!(original["status"], "revoked");
        assert_eq!(original["teaching"]["state"], "revoked");
        assert_eq!(
            restored.commit_turn_submission(&input, None, ConfirmedInputSource::Typed)?,
            original
        );
        assert!(restored.claim_teaching_task(rid)?.is_none());
        assert!(
            !json!([withdrawn, original])
                .to_string()
                .contains("秘密潜艇")
        );
        assert_eq!(
            restored
                .db
                .query_row("SELECT count(*) FROM events WHERE event_id=?", [eid], |r| r
                    .get::<_, i64>(0))?,
            0
        );
        assert_eq!(
            restored.db.query_row(
                "SELECT count(*) FROM turns WHERE request_id=?",
                [rid],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
    }
    Ok(())
}

#[test]
fn forgetting_a_consumed_summary_retires_only_teaching_and_preserves_the_submitted_words()
-> Result<()> {
    let f = Setup::new()?;
    let x = f.source("lighthouse original")?;
    let a = f.memory(&x, "lighthouse summary")?;
    let (input, receipt) = f.submit("lighthouse")?;
    let rid = s(&receipt, "request_id");
    let request = f.request(&input.text, &receipt)?;
    assert!(
        request["context"]["slow_memory"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["memory_id"] == a)
    );
    let token = f.worker.claim_teaching_task(rid)?.unwrap();
    f.worker.begin_teaching_send(&request, &token)?;
    let r = f
        .store
        .commit_forget_confirmation_v2(&f.intent("forget_summary", &a)?)?;
    assert_eq!(r["impact"]["submission_receipts"], json!([]));
    assert_eq!(r["impact"]["teaching_outbox"][0]["request_id"], rid);
    let saved = f.store.replay_turn_submission(&input)?.unwrap();
    assert_eq!(saved["status"], "accepted");
    assert_eq!(saved["teaching"]["state"], "revoked");
    assert_eq!(
        f.store
            .source_events(&f.id.learner_id, &[x, s(&receipt, "event_id").into()])?
            .len(),
        2
    );
    assert!(
        f.worker
            .finish_teaching_task(rid, &token, "completed")
            .is_err()
    );
    Ok(())
}

#[test]
fn exceeding_the_complete_graph_limit_cannot_return_or_commit_a_partial_preview() -> Result<()> {
    let f = Setup::new()?;
    let x = f.source("large fixture")?;
    let old = f.intent("withdraw_source", &x)?;
    f.worker.db.execute(
        "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<4097)
         INSERT INTO turns SELECT 'dependent-'||i,?1,?2,'r-'||i,0,'assistant','typed fixture','shown',json_array(?3),'now' FROM n",
        params![f.id.learner_id,f.id.session_id,x])?;
    for err in [
        f.store
            .preview_selective_forget(&f.id.learner_id, "withdraw_source", &x)
            .unwrap_err(),
        f.store.commit_forget_confirmation_v2(&old).unwrap_err(),
    ] {
        let reason = Store::selective_forget_repreview(&err).unwrap();
        assert_eq!(reason["code"], "impact_limit_exceeded");
        assert_eq!(reason["max_records"], 4096);
        assert_eq!(reason["preview"], Value::Null);
    }
    assert_eq!(
        f.store
            .db
            .query_row("SELECT count(*) FROM turns", [], |r| r.get::<_, i64>(0))?,
        4097
    );
    assert_eq!(
        f.store.lookup_forget_confirmation_v2(&old)?["status"],
        "not_found"
    );
    let y = f.source("unrelated smaller target")?;
    assert_eq!(
        f.store
            .preview_selective_forget(&f.id.learner_id, "withdraw_source", &y)?["impact"]["turn_ids"],
        json!([])
    );
    Ok(())
}

#[test]
fn speech_only_or_unwitnessed_legacy_hint_stays_out_until_a_real_whole_display() -> Result<()> {
    let f = Setup::new()?;
    let sid = &f.id.session_id;
    let lid = &f.id.learner_id;
    let question = f
        .store
        .record_learning_question(&ai_tutor::store::QuestionIntent {
            identity: f.id.clone(),
            text: "synthetic question?".into(),
        })?;
    let tid = f.store.add_turn(
        sid,
        "audio-only",
        0,
        "assistant",
        "audible words",
        "generated",
        &[s(&question, "event_id").to_owned()],
    )?;
    f.store.acknowledge(sid, &tid, "speech_started")?;
    let eid = f.source("this is my input")?;
    let context = || -> Result<Value> {
        build_context(
            &f.store,
            &f.store.session(sid)?,
            &f.store.learner(lid)?,
            "this is my input",
            &eid,
            &json!({}),
        )
    };
    let has_turn = |ctx: &Value| {
        ctx["recent_delivered_dialogue"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["turn_id"] == tid)
    };
    let audio_only = context()?;
    assert_ne!(audio_only["task"]["last_delivered_hint"], "audible words");
    assert!(!has_turn(&audio_only));
    // The legacy scalar without a turn ID cannot conjure another witness.
    let mut state = f.store.session(sid)?["state"].clone();
    state
        .as_object_mut()
        .unwrap()
        .remove("last_delivered_turn_id");
    f.store.checkpoint(sid, &state)?;
    assert_ne!(context()?["task"]["last_delivered_hint"], "audible words");
    f.store.acknowledge(sid, &tid, "shown")?;
    assert_eq!(context()?["task"]["last_delivered_hint"], "audible words");
    assert!(has_turn(&context()?));
    let revision = f.store.state_revision(sid)?;
    f.store.acknowledge(sid, &tid, "shown")?;
    assert_eq!(f.store.state_revision(sid)?, revision);
    let preview =
        f.store
            .preview_selective_forget(lid, "withdraw_source", s(&question, "event_id"))?;
    assert_eq!(preview["impact"]["hint_receipts"][0]["turn_id"], tid);
    assert_eq!(
        f.store
            .one("SELECT status FROM turns WHERE turn_id=?", [&tid])?
            .unwrap()["status"],
        "speech_started"
    );
    Ok(())
}

#[test]
fn budgeted_selection_binds_only_the_needed_ancestor_links_and_never_sibling_sessions() -> Result<()>
{
    let f = Setup::new()?;
    let store = &f.store;
    let lid = &f.id.learner_id;
    let aid = &f.id.session_id;
    let goal = "synthetic historical goal ".repeat(35);
    let fact = f.source(&goal)?;
    let mut state = store.session(aid)?["state"].clone();
    state["goal"] = json!(goal);
    state["field_evidence"]["goal"] = json!({"source_event_ids":[fact]});
    store.checkpoint(aid, &state)?;
    let resume = |sid: &str, tag: &str| -> Result<Value> {
        store.finish_session(sid)?;
        let generation = store.session(sid)?["generation"].as_i64().unwrap();
        let after = store.bump(sid, "idle")?;
        Ok(
            store.continue_finished_session(lid, sid, tag, sid, generation, after)?["session"]
                .clone(),
        )
    };
    let b = resume(aid, "B")?;
    let c = resume(s(&b, "session_id"), "C")?;
    let older = s(&b["continuation"], "selection_event_id");
    let immediate = s(&c["continuation"], "selection_event_id");
    let sid = s(&c, "session_id");
    assert!(!older.is_empty() && !immediate.is_empty());
    for i in 0..14 {
        store.record_education_event(
            lid,
            sid,
            "simulated",
            "learner_statement",
            &json!({"text":format!("unrelated-{i}")}),
        )?;
    }
    let learner = store.learner(lid)?;
    let bind = |rid: &str, body: &str, eid: &str, ctx: &Value| -> Result<()> {
        store.add_turn(sid, rid, 0, "user", body, "shown", &[eid.to_owned()])?;
        store.start_run(rid, lid, sid, 0)?;
        store.bind_tutor_context(&json!({"request_id":rid,"session_id":sid,"learner_id":lid,"generation":0,"context":ctx}))?;
        store.end_run(rid, "completed", 1)
    };
    let full_words = "new purpose";
    let full_event = store.record_education_event(
        lid,
        sid,
        "simulated",
        "learner_statement",
        &json!({"text":full_words}),
    )?;
    let full_id = s(&full_event, "event_id");
    let full = build_context(
        store,
        &store.session(sid)?,
        &learner,
        full_words,
        full_id,
        &json!({}),
    )?;
    assert_eq!(full["continuation"]["ancestor_count"], 2);
    bind("full", full_words, full_id, &full)?;

    // Find the real production budget's compact branch. Event IDs and
    // timestamps may vary, so the test locates rather than guesses its margin.
    let (mut low, mut high) = (6000usize, 17999usize);
    let mut compact_bound = false;
    while low <= high {
        let size = (low + high) / 2;
        let words = "x".repeat(size);
        let e = store.record_education_event(
            lid,
            sid,
            "simulated",
            "learner_statement",
            &json!({"text":words}),
        )?;
        let id = s(&e, "event_id");
        let ctx = build_context(
            store,
            &store.session(sid)?,
            &learner,
            &words,
            id,
            &json!({}),
        );
        match ctx {
            Ok(ctx) if ctx["continuation"]["summaries_omitted_for_budget"] == true => {
                assert!(
                    ctx["evidence"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|v| v["session_id"] == sid
                            && v["event_id"] != older
                            && v["event_id"] != immediate)
                );
                bind("compact", &words, id, &ctx)?;
                compact_bound = true;
                break;
            }
            Ok(ctx) if ctx["continuation"].is_object() => low = size + 1,
            _ => high = size - 1,
        }
    }
    assert!(
        compact_bound,
        "production compact continuation must be exercised"
    );
    let old = store.preview_selective_forget(lid, "withdraw_source", older)?;
    assert_eq!(old["impact"]["provider_request_ids"], json!(["full"]));
    let current = store.preview_selective_forget(lid, "withdraw_source", immediate)?;
    assert_eq!(
        current["impact"]["provider_request_ids"],
        json!(["compact", "full"])
    );
    Ok(())
}

#[test]
fn damaged_reverse_source_links_neither_hide_owned_summary_text_nor_erase_an_independent_summary()
-> Result<()> {
    let f = Setup::new()?;
    let x = f.source("first raw fixture")?;
    let y = f.source("second raw fixture")?;
    let a = f.memory(&x, "summary using first")?;
    let c = f.memory(&y, "summary using second")?;
    let before = f.intent("withdraw_source", &x)?;
    f.worker.db.execute("INSERT INTO memory_source_links(memory_id,event_id,learner_id,namespace,event_version,status)
        VALUES(?,?,?,'simulator',1,'active')",params![c,x,f.id.learner_id])?;
    let err = f.store.commit_forget_confirmation_v2(&before).unwrap_err();
    let conflict = Store::selective_forget_repreview(&err).unwrap();
    assert_eq!(conflict["code"], "inconsistent_source_links");
    assert_eq!(conflict["preview"], Value::Null);
    assert_eq!(
        f.store.lookup_forget_confirmation_v2(&before)?["status"],
        "not_found"
    );
    f.worker
        .db
        .execute("DELETE FROM memory_source_links WHERE event_id=?", [&x])?;
    // The stored source_event_ids on A is still direct evidence that A used x.
    f.stale(&before);
    let corrected = f.intent("withdraw_source", &x)?;
    let receipt = f.store.commit_forget_confirmation_v2(&corrected)?;
    assert_eq!(
        receipt["impact"]["memories"],
        json!([{"id":a,"reason":"cites_source"}])
    );
    assert_eq!(
        f.worker
            .one("SELECT content FROM memories WHERE memory_id=?", [a])?
            .unwrap()["content"],
        ""
    );
    assert_eq!(
        f.worker.memory_evidence(&f.id.learner_id, &c)?["memory"]["content"],
        "summary using second"
    );
    assert_eq!(f.worker.source_events(&f.id.learner_id, &[y])?.len(), 1);
    Ok(())
}

#[test]
fn oversized_legacy_identifiers_cannot_make_an_unbounded_wire_preview() -> Result<()> {
    let f = Setup::new()?;
    let x = f.source("legacy attachment")?;
    let intent = f.intent("withdraw_source", &x)?;
    let large = "a".repeat(2 * 1024 * 1024);
    f.worker.add_turn(
        &f.id.session_id,
        &large,
        0,
        "assistant",
        "fixture",
        "shown",
        &[x],
    )?;
    let err = f.store.commit_forget_confirmation_v2(&intent).unwrap_err();
    let conflict = Store::selective_forget_repreview(&err).unwrap();
    assert_eq!(conflict["code"], "impact_limit_exceeded");
    assert_eq!(conflict["max_preview_bytes"], 2 * 1024 * 1024);
    assert!(conflict.to_string().len() < 200);
    assert_eq!(
        f.store.lookup_forget_confirmation_v2(&intent)?["status"],
        "not_found"
    );
    Ok(())
}
