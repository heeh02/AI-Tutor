//! Upgrade the released E12 test databases in disposable copies; compare source bytes
//! and event versions before/after both starts. Every learner in these files is synthetic.
#[path = "support/e13_recovery_archive.rs"]
mod archive;

use ai_tutor::{
    context::build_context,
    store::{AnswerIdentity, Store, SubmissionLookupV2},
};
use anyhow::{Context, Result};
use archive::copy_published;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};

const LID: &str = "fixture-learner";
const SID: &str = "fixture-session";

fn facts(db: &Connection) -> Result<Vec<(String, String, i64)>> {
    let mut statement = db.prepare(
        "SELECT e.event_id,e.content,m.version FROM events e
        JOIN education_event_meta m USING(event_id) ORDER BY e.event_id",
    )?;
    let rows = statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[test]
fn legacy_scalar_or_audio_only_stays_out_and_existing_whole_display_survives_two_opens()
-> Result<()> {
    for (mode, shown) in [
        ("scalar", false),
        ("audio_started", false),
        ("whole_shown", true),
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("legacy.sqlite3");
        copy_published("legacy.sqlite3", &path)?;
        let db = Connection::open(&path)?;
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name='submission_receipts_v2'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        let hint = format!("{mode} 合成提示 ◇");
        let tid = "legacy-hint";
        if mode != "scalar" {
            let status = if shown { "shown" } else { "speech_started" };
            db.execute("INSERT INTO turns VALUES(?1,?2,?3,'old-hint-run',0,'assistant',?4,?5,'[\"v1-second\"]','before-upgrade')",
                params![tid,LID,SID,&hint,status])?;
        }
        let state: String = db.query_row(
            "SELECT state FROM sessions WHERE session_id=?",
            [SID],
            |r| r.get(0),
        )?;
        let mut state: Value = serde_json::from_str(&state)?;
        state["last_delivered_hint"] = json!(&hint);
        if mode != "scalar" {
            state["last_delivered_turn_id"] = json!(tid);
        }
        let raw_state = state.to_string();
        db.execute(
            "UPDATE sessions SET state=? WHERE session_id=?",
            params![raw_state, SID],
        )?;
        let original = facts(&db)?;
        let old_words: String = db.query_row(
            "SELECT content FROM events WHERE event_id='fixture-event'",
            [],
            |r| r.get(0),
        )?;
        drop(db);
        for _ in 0..2 {
            let store = Store::open(&path, "real")?;
            assert_eq!(
                store
                    .db
                    .query_row("SELECT count(*) FROM submission_receipts_v2", [], |r| r
                        .get::<_, i64>(0))?,
                0
            );
            let context = build_context(
                &store,
                &store.session(SID)?,
                &store.learner(LID)?,
                "  我画了鲸。🐋\n",
                "fixture-event",
                &json!({}),
            )?;
            assert_eq!(
                context["task"]["last_delivered_hint"],
                if shown { hint.as_str() } else { "" }
            );
            assert_eq!(
                context["task"]["last_delivered_turn_id"].as_str(),
                shown.then_some(tid)
            );
            assert_eq!(
                context["recent_delivered_dialogue"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["turn_id"] == tid),
                shown
            );
            assert_eq!(context.to_string().contains(&hint), shown);
            assert_eq!(
                store.db.query_row(
                    "SELECT count(*) FROM tutor_context_whole_displays WHERE turn_id=?",
                    [tid],
                    |r| r.get::<_, i64>(0)
                )?,
                i64::from(shown)
            );
            assert_eq!(
                store.db.query_row(
                    "SELECT state FROM sessions WHERE session_id=?",
                    [SID],
                    |r| r.get::<_, String>(0)
                )?,
                raw_state
            );
            assert_eq!(
                store.db.query_row(
                    "SELECT content FROM events WHERE event_id='fixture-event'",
                    [],
                    |r| r.get::<_, String>(0)
                )?,
                old_words
            );
            for (event, words, version) in &original {
                assert_eq!(store.db.query_row("SELECT e.content,m.version FROM events e JOIN education_event_meta m USING(event_id)
                    WHERE e.event_id=?",[event],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?)))?,(words.clone(),*version));
            }
        }
    }
    Ok(())
}

#[test]
fn released_typed_answer_knowledge_revision_and_transcription_correction_retain_exact_provenance()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("existing-v2.sqlite3");
    copy_published("parent-evidence.sqlite3", &path)?;
    // Inspect the release's own rows before Store::open can migrate the copy.
    let archived = Store {
        db: Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?,
        namespace: "simulator".into(),
    };
    let db = &archived.db;
    let original = facts(db)?;
    let (lid, sid, activity): (String, String, String) = db.query_row(
        "SELECT learner_id,session_id,activity_id FROM sessions",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let scope = AnswerIdentity {
        namespace: archived.namespace.clone(),
        learner_id: lid.clone(),
        session_id: sid.clone(),
        activity_id: activity,
        learner_epoch: 0,
        generation: 0,
    };
    let receipts_sql = "SELECT * FROM submission_receipts_v2 ORDER BY rowid";
    let released_receipts = archived.rows(receipts_sql, [])?;
    let teaching_sql = "SELECT (SELECT count(*) FROM teaching_outbox_v2) AS outbox,
                        (SELECT count(*) FROM provider_runs) AS provider_runs";
    let released_teaching = archived.rows(teaching_sql, [])?;
    assert_eq!(
        released_teaching,
        vec![json!({"outbox":0,"provider_runs":0})]
    );
    let nonces = ["original", "knowledge", "spoken", "transcript"];
    assert_eq!(released_receipts.len(), nonces.len());
    let old_words:Vec<(String,String,String)> = db.prepare(
        "SELECT a.answer_event_id,a.revision_kind,t.content FROM learner_answer_records a JOIN turns t USING(turn_id) ORDER BY a.rowid"
    )?.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    assert_eq!(
        old_words
            .iter()
            .map(|r| (r.1.as_str(), r.2.as_str()))
            .collect::<Vec<_>>(),
        [
            ("initial", " 2/5 "),
            ("knowledge_revision", "5/6"),
            ("initial", " 蓝进 "),
            ("transcript_correction", " 蓝鲸 🐋 \n")
        ]
    );
    let shown: (String, i64) = db.query_row(
        "SELECT turn_id,sequence FROM learner_answer_shown_turns",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    drop(archived);
    for _ in 0..2 {
        let store = Store::open(&path, "simulator")?;
        for (index, (eid, kind, words)) in old_words.iter().enumerate() {
            let evidence = store.learner_answer_evidence(&lid, &sid, eid)?;
            let nonce = nonces[index];
            let saved = &released_receipts[index];
            assert_eq!(saved["client_submission_id"], nonce);
            assert_eq!(saved["kind"], "answer");
            assert_eq!(saved["status"], "accepted");
            assert_eq!(saved["payload_digest"].as_str().map(str::len), Some(64));
            assert_eq!(saved["event_id"], *eid);
            assert_eq!(saved["turn_id"], evidence["turn_id"]);
            assert_eq!(saved["event_version"], evidence["event_version"]);
            assert_eq!(saved["generation"], evidence["generation"]);
            assert_eq!(
                saved["recording_digest"].as_str().map(str::len),
                (nonce == "spoken").then_some(64)
            );
            let receipt = store
                .lookup_submission(&SubmissionLookupV2 {
                    schema_version: 2,
                    identity: scope.clone(),
                    client_submission_id: nonce.into(),
                })?
                .context("published answer receipt missing after upgrade")?;
            for field in [
                "submission_id",
                "request_id",
                "kind",
                "payload_digest",
                "original_generation",
                "generation",
                "event_id",
                "turn_id",
                "event_version",
                "status",
            ] {
                assert_eq!(receipt[field], saved[field], "{nonce} / {field}");
            }
            assert_eq!(receipt["teaching"]["state"], "not_requested");
            assert_eq!(receipt["replayed"], true);
            assert_eq!(evidence["answer_text"], *words);
            assert_eq!(evidence["revision_kind"], *kind);
            assert_eq!(evidence["event_version"], 1);
            let ctx = build_context(
                &store,
                &store.session(&sid)?,
                &store.learner(&lid)?,
                words,
                eid,
                &json!({}),
            )?;
            assert_eq!(ctx["user_input"], *words);
            assert!(!ctx.to_string().contains("raw-ASR-fault-canary"));
            assert_eq!(ctx["learning_answer"]["hint"], evidence["hint"]);
            if index == 1 {
                assert_eq!(evidence["previous_answer"]["event_id"], old_words[0].0);
                assert_eq!(evidence["hint"]["turn_id"], shown.0);
                assert_eq!(shown.1, -1);
                assert_eq!(evidence["hint"]["sequence"], Value::Null);
                assert_eq!(evidence["hint"]["text"], "可见提示：先通分。");
            } else {
                assert!(evidence["hint"].is_null());
            }
            if index == 3 {
                assert_eq!(evidence["previous_answer"]["event_id"], old_words[2].0);
            }
        }
        assert_eq!(facts(&store.db)?, original);
        assert_eq!(store.rows(receipts_sql, [])?, released_receipts);
        assert_eq!(store.rows(teaching_sql, [])?, released_teaching);
    }
    Ok(())
}

#[test]
fn two_opens_of_an_empty_database_invent_no_learning_or_display_records() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("new.sqlite3");
    for _ in 0..2 {
        let store = Store::open(&path, "simulator")?;
        assert_eq!(store.learners()?.len(), 0);
        assert!(facts(&store.db)?.is_empty());
        assert_eq!(store.db.query_row("SELECT (SELECT count(*) FROM turns)+(SELECT count(*) FROM learner_answer_shown_turns)
            +(SELECT count(*) FROM tutor_context_whole_displays)+(SELECT count(*) FROM question_lifecycle_v2)",[],|r|r.get::<_,i64>(0))?,0);
    }
    Ok(())
}
