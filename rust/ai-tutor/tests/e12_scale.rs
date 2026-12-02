//! SQLite, lexical context, and synthetic vectors. No model or device is invoked.
use ai_tutor::{
    context::build_context,
    memory_embedding::EmbeddingProfile,
    store::{
        AnswerIdentity, ConfirmedInputSource, QuestionIntent, Store, SubmissionOriginV2,
        TurnSubmissionV2, s,
    },
};
use anyhow::{Context, Result};
use rusqlite::params;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};

fn id(store: &Store, learner: &str, sid: &str) -> Result<AnswerIdentity> {
    let session = store.session(sid)?;
    Ok(AnswerIdentity {
        namespace: store.namespace.clone(),
        learner_id: learner.into(),
        session_id: sid.into(),
        activity_id: s(&session, "activity_id").into(),
        learner_epoch: store.learner(learner)?["epoch"].as_i64().unwrap(),
        generation: session["generation"].as_i64().unwrap(),
    })
}

// Bulk-seed the history outside the measured calls. All table triggers run. Alternating
// matching, independent story instances share a learner and have independent evidence.
fn seed_history(
    store: &Store,
    learner: &str,
    active: &str,
    previous: &str,
    events: i64,
) -> Result<()> {
    let tx = store.db.unchecked_transaction()?;
    tx.execute("WITH RECURSIVE seed(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seed WHERE n<?1)
        INSERT INTO events SELECT printf('load-event-%d',n),?2,CASE n%2 WHEN 0 THEN ?3 ELSE ?4 END,
        'simulated',json_object('text',printf('%s %d',CASE n%2 WHEN 0 THEN '本次合成' ELSE 'archived_canary' END,n)),
        '2026-01-01' FROM seed",params![events,learner,active,previous])?;
    tx.execute(
        "UPDATE education_event_meta SET kind='learner_statement' WHERE learner_id=?",
        [learner],
    )?;
    tx.execute("INSERT INTO turns SELECT replace(event_id,'event','user'),learner_id,session_id,
        replace(event_id,'event','request'),0,'user',json_extract(content,'$.text'),'shown',json_array(event_id),'2026-01-01'
        FROM events WHERE learner_id=? ORDER BY rowid",[learner])?;
    tx.execute(
        "INSERT INTO turns SELECT replace(event_id,'event','reply'),learner_id,session_id,
        replace(event_id,'event','request'),0,'assistant','合成工作台回复','shown','[]','2026-01-01'
        FROM events WHERE learner_id=? ORDER BY rowid",
        [learner],
    )?;
    tx.commit()?;
    Ok(())
}

type Samples = BTreeMap<&'static str, Vec<f64>>;

fn timed<T>(
    samples: &mut Samples,
    operation: &'static str,
    run: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let start = Instant::now();
    let result = run()?;
    samples
        .entry(operation)
        .or_default()
        .push(start.elapsed().as_secs_f64() * 1000.0);
    Ok(result)
}

#[test]
#[ignore = "measured local Store baseline; run explicitly with --ignored --nocapture --test-threads=1"]
fn measure_four_thousand_sources_across_two_independent_stories() -> Result<()> {
    const SOURCES: i64 = 4096;
    const TARGET: &str = "load-event-1"; // In the previous, independent story.
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("scale.sqlite3");
    let store = Store::open(&path, "simulator")?;
    let learner = store.create_learner("E12 synthetic scale", "zh", "guided")?;
    let lid = s(&learner, "learner_id");
    let old = store.create_session_with_kind(lid, "story")?;
    let active = store.create_session_with_kind(lid, "story")?;
    let sid = s(&active, "session_id");
    seed_history(&store, lid, sid, s(&old, "session_id"), SOURCES)?;
    let seeded: (i64, i64) = store.db.query_row(
        "SELECT (SELECT count(*) FROM events),(SELECT count(*) FROM turns)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(seeded, (SOURCES, 2 * SOURCES));
    let question = store.record_learning_question(&QuestionIntent {
        identity: id(&store, lid, sid)?,
        text: "  格子有几个？  ".into(),
    })?;
    let memory=store.add_memory(lid,&json!({"kind":"reported_progress","scope":"current_activity","content":"archived_canary 单独归档","source_event_ids":[TARGET]}),0)?.context("seed a real source-linked memory")?;
    let profile = EmbeddingProfile::E5NativeFp32;
    let key = profile.model_key();
    let indexed = store
        .embedding_work(lid, &key, 1)?
        .into_iter()
        .next()
        .context("index snapshot")?;
    assert_eq!(indexed.memory_id, memory);
    let mut vector = vec![0.0; profile.dimension()];
    vector[0] = 1.0;
    let mut samples = Samples::new();
    let mut preview = Value::Null;
    for n in 1..=7 {
        let identity = id(&store, lid, sid)?;
        let current = timed(&mut samples, "current_question", || {
            store.current_learning_question(&identity)
        })?;
        assert_eq!(
            current["question"],
            question_with_activity(&question, &identity)
        );
        let intent = TurnSubmissionV2 {
            schema_version: 2,
            identity,
            client_submission_id: format!("scale-submit-{n}"),
            text: format!("  我数出第 {n} 格。\n"),
            input_origin: SubmissionOriginV2::Typed {},
            auto_speak: false,
        };
        let receipt = timed(&mut samples, "commit_turn_v2", || {
            store.commit_turn_submission(&intent, None, ConfirmedInputSource::Typed)
        })?;
        let replay = timed(&mut samples, "read_same_submission", || {
            store.replay_turn_submission(&intent)
        })?
        .context("stored submission")?;
        assert_eq!(receipt["request_id"], replay["request_id"]);
        assert_eq!(replay["replayed"], true);
        let rid = s(&receipt, "request_id");
        let event = s(&receipt, "event_id");
        let session = store.session(sid)?;
        let context = timed(&mut samples, "build_context", || {
            build_context(&store, &session, &learner, &intent.text, event, &json!({}))
        })?;
        assert_eq!(context["user_input"], intent.text);
        assert_eq!(context["current_user_event_id"], event);
        assert!(!context.to_string().contains("archived_canary"));
        let request = json!({"request_id":rid,"learner_id":lid,"session_id":sid,"generation":receipt["generation"],"context":context});
        store.start_run(rid, lid, sid, 0)?;
        timed(&mut samples, "bind_final_context", || {
            store.bind_tutor_context(&request)
        })?;
        store.end_run(rid, "cancelled", 0)?;
        store.set_status(sid, "idle")?;
        assert!(timed(&mut samples, "index_vector_cas", || store
            .commit_memory_embedding(&indexed, &key, &vector))?);
        preview = timed(&mut samples, "preview_withdrawal", || {
            store.preview_selective_forget(lid, "withdraw_source", TARGET)
        })?;
        assert_eq!(preview["impact"]["source_event_ids"], json!([TARGET]));
        assert_eq!(
            preview["impact"]["turn_ids"],
            json!(["load-reply-1", "load-user-1"])
        );
        assert_eq!(
            preview["impact"]["embedding_indexes"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
    let result = timed(&mut samples, "commit_withdrawal", || {
        store.commit_selective_forget(
            lid,
            "withdraw_source",
            TARGET,
            0,
            s(&preview, "preview_digest"),
        )
    })?;
    assert_eq!(result["impact"], preview["impact"]);
    assert!(!store.commit_memory_embedding(&indexed, &key, &vector)?);
    assert!(store.eligible_memory_embeddings(lid, &key)?.is_empty());
    let new_receipts:(i64,i64)=store.db.query_row("SELECT (SELECT count(*) FROM submission_receipts_v2),(SELECT count(*) FROM tutor_request_contexts)",[],|row|Ok((row.get(0)?,row.get(1)?)))?;
    assert_eq!(new_receipts, (7, 7));
    store.checkpoint_wal()?;
    let capacity = std::fs::metadata(&path)?.len();
    let sqlite_version: String = store
        .db
        .query_row("SELECT sqlite_version()", [], |row| row.get(0))?;
    println!(
        "E12_SCALE {}",
        json!({"sqlite_version":sqlite_version,"events_seeded":SOURCES,"turns_seeded":SOURCES*2,
        "stories":2,"archived_summary_vectors":1,"successful_inputs":7,"database_bytes_after_checkpoint":capacity,"samples_ms":samples})
    );
    Ok(())
}

fn question_with_activity(question: &Value, identity: &AnswerIdentity) -> Value {
    json!({"event_id":question["event_id"],"event_version":question["event_version"],"text":question["text"],"activity_id":identity.activity_id})
}

#[test]
fn graph_over_the_consent_limit_returns_no_partial_preview_and_performs_no_erasure() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::open(dir.path().join("fanout.sqlite3"), "simulator")?;
    let learner = store.create_learner("E12 synthetic fanout", "zh", "guided")?;
    let lid = s(&learner, "learner_id");
    let session = store.create_session_with_kind(lid, "story")?;
    let sid = s(&session, "session_id");
    let event = store.record_education_event(
        lid,
        sid,
        "simulated",
        "learner_statement",
        &json!({"text":"合成示例原话"}),
    )?;
    let eid = s(&event, "event_id");
    let before = store.preview_selective_forget(lid, "withdraw_source", eid)?;
    // An actual cited event may be reused by many delivered replies. Only the
    // load generator uses positional SQL; both consent gates use production Store calls.
    store.db.execute(
        "WITH RECURSIVE seed(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seed WHERE n<4097)
        INSERT INTO turns SELECT printf('fanout-turn-%d',n),?1,?2,printf('fanout-request-%d',n),0,
            'assistant','合成可见回复','shown',json_array(?3),'2026-01-01' FROM seed",
        params![lid, sid, eid],
    )?;
    let preview_error = store
        .preview_selective_forget(lid, "withdraw_source", eid)
        .unwrap_err();
    let commit_error = store
        .commit_selective_forget(lid, "withdraw_source", eid, 0, s(&before, "preview_digest"))
        .unwrap_err();
    for error in [&preview_error, &commit_error] {
        let conflict = Store::selective_forget_repreview(error).context("typed consent limit")?;
        assert_eq!(conflict["code"], "impact_limit_exceeded");
        assert_eq!(conflict["max_records"], 4096);
        assert!(conflict["preview"].is_null());
    }
    assert_eq!(store.source_events(lid, &[eid.into()])?.len(), 1);
    let remaining: i64 = store
        .db
        .query_row("SELECT count(*) FROM turns", [], |row| row.get(0))?;
    assert_eq!(remaining, 4097);
    Ok(())
}
