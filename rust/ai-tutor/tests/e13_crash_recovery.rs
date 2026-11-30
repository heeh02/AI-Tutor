//! Exercise the actual Workstation startup and authenticated product routes.
#[path = "support/e13_recovery_process.rs"]
mod crash;
#[path = "support/e13_recovery_http.rs"]
mod local_http;
use ai_tutor::{
    context::build_context,
    server::Workstation,
    store::{Store, SubmissionLookupV2},
};
use anyhow::Result;
use local_http::post_json as api;
use rusqlite::{Connection, params};
use serde_json::{Value, json};

#[tokio::test]
async fn process_death_and_two_exclusive_startups_preserve_only_proven_transitions() -> Result<()> {
    crash::check_matrix(
        "process_death_and_two_exclusive_startups_preserve_only_proven_transitions",
        |root, intent, _, _| async move {
            let app = Workstation::new(root, "e13-product-restore".into())?;
            api(
                &app,
                "/api/sessions",
                &json!({"learner_id":intent.identity.learner_id,"resume":true}),
            )
            .await?;
            let lookup = SubmissionLookupV2 {
                schema_version: 2,
                identity: intent.identity.clone(),
                client_submission_id: intent.client_submission_id.clone(),
            };
            let reply = api(
                &app,
                "/api/learning/submissions/status",
                &serde_json::to_value(lookup)?,
            )
            .await?;
            let receipt = if reply["status"] == "not_found" {
                None
            } else {
                let replay = api(
                    &app,
                    &format!("/api/sessions/{}/turns", intent.identity.session_id),
                    &serde_json::to_value(intent)?,
                )
                .await?;
                assert_eq!(reply, replay);
                Some(reply)
            };
            assert_eq!(app.provider.status()["metrics"]["requests"], 0);
            assert_eq!(app.state()?["metrics"]["requests"], 0);
            Ok(receipt)
        },
    )
    .await
}

#[path = "support/e13_recovery_archive.rs"]
mod archive;
#[tokio::test]
async fn a_shown_segment_retains_its_turn_and_sequence_but_a_stale_cached_tail_never_enters_context()
-> Result<()> {
    use ai_tutor::{
        server::Workstation,
        store::{
            AnswerIdentity, AnswerInput, AnswerIntent, AnswerRevision, AnswerSourceRef,
            HintReceiptRef, s,
        },
    };
    use archive::copy_published;
    use std::fs;
    const SID: &str = "fixture-session";
    const LID: &str = "fixture-learner";
    let dir = tempfile::tempdir()?;
    let data = dir.path().join("runtime/data");
    fs::create_dir_all(&data)?;
    let path = data.join("real.sqlite3");
    copy_published("before-withdrawal.sqlite3", &path)?;
    let db = Connection::open(&path)?;
    let prefix = "第一段确已显示。";
    let hidden = "第二段隐藏尾文◇";
    let rid = "segment-request";
    let tid = "segment-turn";
    // Seed only a model's generated, undelivered segments in the released schema.
    // The route below creates every shown flag and the question's receipt.
    db.execute("UPDATE sessions SET generation=7 WHERE session_id=?", [SID])?;
    db.execute(
        "INSERT INTO turns VALUES(?1,?2,?3,?4,7,'assistant','','streaming','[]','fixture')",
        params![tid, LID, SID, rid],
    )?;
    db.execute("INSERT INTO tutor_streams(request_id,turn_id,session_id,learner_id,generation,learner_epoch,phase,created_at)
        VALUES(?,?,?,?,7,0,'failed','fixture')",params![rid,tid,SID,LID])?;
    for (index, words) in [prefix, hidden].iter().enumerate() {
        db.execute("INSERT INTO tutor_segments(request_id,sequence,text,evidence) VALUES(?,?,?,'[\"v1-second\"]')",
            params![rid,index as i64,words])?;
    }
    assert_eq!(
        db.query_row("SELECT sum(shown) FROM tutor_segments", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    drop(db);
    let app = Workstation::new(dir.path().into(), "e13-segment".into())?;
    local_http::post_json(
        &app,
        "/api/sessions",
        &json!({"learner_id":LID,"resume":true}),
    )
    .await?;
    let display = local_http::post_json(
        &app,
        &format!("/api/sessions/{SID}/streams/{rid}/display"),
        &json!({"generation":7,"sequence":0}),
    )
    .await?;
    assert_eq!(display["turn_id"], tid);
    assert_eq!(display["shown_through"], 0);
    drop(app);
    let store = Store::open(&path, "real")?;
    let words = "  我现在这样回答。\n";
    let answer = store.record_learner_answer(&AnswerIntent {
        identity: AnswerIdentity {
            namespace: "real".into(),
            learner_id: LID.into(),
            session_id: SID.into(),
            activity_id: "fixture-activity".into(),
            learner_epoch: 0,
            generation: 7,
        },
        request_id: "answer-after-display".into(),
        question: AnswerSourceRef {
            event_id: "v1-second".into(),
            event_version: 1,
        },
        text: words.into(),
        input: AnswerInput::Typed {},
        revision: AnswerRevision::Initial {},
        hint: Some(HintReceiptRef {
            turn_id: tid.into(),
            generation: 7,
            sequence: Some(0),
        }),
    })?;
    let eid = s(&answer, "event_id");
    let facts = |store: &Store| {
        store.rows(
            "SELECT e.event_id,e.content,m.version FROM events e
        JOIN education_event_meta m USING(event_id) ORDER BY e.event_id",
            [],
        )
    };
    let baseline = facts(&store)?;
    drop(store);
    for corrupted in [false, true] {
        if corrupted {
            let db = Connection::open(&path)?;
            let stale = format!("{prefix}{hidden}");
            db.execute(
                "UPDATE turns SET content=? WHERE turn_id=?",
                params![stale, tid],
            )?;
            db.execute("UPDATE sessions SET state=json_set(state,'$.last_delivered_hint',?) WHERE session_id=?",
                params![stale,SID])?;
        }
        for _ in 0..2 {
            let store = Store::open(&path, "real")?;
            let ctx = build_context(
                &store,
                &store.session(SID)?,
                &store.learner(LID)?,
                words,
                eid,
                &json!({}),
            )?;
            assert_eq!(ctx["learning_answer"]["hint"]["turn_id"], tid);
            assert_eq!(ctx["learning_answer"]["hint"]["generation"], 7);
            assert_eq!(ctx["learning_answer"]["hint"]["sequence"], 0);
            assert_eq!(ctx["learning_answer"]["hint"]["text"], prefix);
            if !corrupted {
                assert_eq!(ctx["task"]["last_delivered_hint"], prefix);
                assert_eq!(ctx["task"]["last_delivered_turn_id"], tid);
            }
            assert!(!ctx.to_string().contains(hidden), "{ctx}");
            assert_eq!(facts(&store)?, baseline);
            let marks = store.rows(
                "SELECT sequence,shown,text FROM tutor_segments ORDER BY sequence",
                [],
            )?;
            assert_eq!(
                marks,
                vec![
                    json!({"sequence":0,"shown":1,"text":prefix}),
                    json!({"sequence":1,"shown":0,"text":hidden})
                ]
            );
            assert_eq!(
                store.rows(
                    "SELECT turn_id,sequence FROM learner_answer_shown_turns WHERE turn_id=?",
                    [tid]
                )?,
                vec![json!({"turn_id":tid,"sequence":0})]
            );
        }
    }
    Ok(())
}
