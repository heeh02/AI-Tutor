//! Real authenticated HTTP reads must remain possible while another SQLite
//! connection has reserved the writer. No model, audio, or browser substitute is
//! needed for this database/handler regression.
use ai_tutor::{
    server::{Workstation, router},
    store::{
        AnswerIdentity, AnswerRevision, AnswerSourceRef, AnswerSubmissionV2, ConfirmedInputSource,
        ForgetConfirmationIntentV2, QuestionIntent, Store, SubmissionLookupV2, SubmissionOriginV2,
        TurnSubmissionV2, s,
    },
};
use anyhow::{Result, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::time::Duration;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receipt_status_http_reads_committed_snapshot_without_writer_reservation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("runtime/data/simulator.sqlite3");
    let store = Store::open(&path, "simulator")?;
    let learner = store.create_learner("E13 HTTP synthetic", "en", "guided")?;
    let session = store.create_session_with_kind(s(&learner, "learner_id"), "curiosity")?;
    let identity = AnswerIdentity {
        namespace: "simulator".into(),
        learner_id: s(&learner, "learner_id").into(),
        learner_epoch: 0,
        session_id: s(&session, "session_id").into(),
        activity_id: s(&session, "activity_id").into(),
        generation: 0,
    };
    let question = store.record_learning_question(&QuestionIntent {
        identity: identity.clone(),
        text: "Which animal lives in the sea?".into(),
    })?;
    let answer = store.commit_answer_submission(
        &AnswerSubmissionV2 {
            schema_version: 2,
            identity: identity.clone(),
            client_submission_id: "readable-answer".into(),
            text: "  Whale 🐋\n".into(),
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
            identity: identity.clone(),
            client_submission_id: "withdrawn-independent-turn".into(),
            text: "A separate synthetic input".into(),
            input_origin: SubmissionOriginV2::Typed {},
            auto_speak: false,
        },
        None,
        ConfirmedInputSource::Typed,
    )?;
    let preview = store.preview_selective_forget(
        &identity.learner_id,
        "withdraw_source",
        s(&turn, "event_id"),
    )?;
    let consent = ForgetConfirmationIntentV2 {
        schema_version: 2,
        confirmation_id: "readable-forget".into(),
        identity: AnswerIdentity {
            generation: turn["generation"].as_i64().unwrap(),
            ..identity.clone()
        },
        mode: "withdraw_source".into(),
        target_id: s(&turn, "event_id").into(),
        preview_digest: s(&preview, "preview_digest").into(),
    };
    let committed = store.commit_forget_confirmation_v2(&consent)?;
    drop(store);

    let token = "e13-status-synthetic-token";
    let app = Workstation::new(root.path().into(), token.into())?;
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = socket.local_addr()?;
    let routes = router(app.clone());
    let server = tokio::spawn(async move { axum::serve(socket, routes).await });
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?;
    let post = |route: &str, body: Value| {
        client
            .post(format!("http://{address}{route}"))
            .header("cookie", format!("ai_tutor_local={token}"))
            .json(&body)
            .send()
    };
    post(
        "/api/sessions",
        json!({"learner_id":identity.learner_id,"resume":true}),
    )
    .await?
    .error_for_status()?;
    let lookup = SubmissionLookupV2 {
        schema_version: 2,
        identity: identity.clone(),
        client_submission_id: "readable-answer".into(),
    };
    let writer = Connection::open(&path)?;
    writer.execute_batch("BEGIN IMMEDIATE")?;
    writer.execute(
        "UPDATE learners SET name='not yet committed' WHERE learner_id=?",
        [&identity.learner_id],
    )?;
    // Keep the lock until both HTTP responses have arrived. A timeout is a real
    // failure; releasing the writer first would hide the original regression.
    let responses = async {
        let answer_read = post(
            "/api/learning/submissions/status",
            serde_json::to_value(&lookup)?,
        )
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
        let forget_read = post(
            "/api/learning/forget/status",
            serde_json::to_value(&consent)?,
        )
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
        ensure!(
            !writer.is_autocommit(),
            "writer reservation was released during recovery reads"
        );
        Ok::<_, anyhow::Error>((answer_read, forget_read))
    }
    .await;
    writer.execute_batch("ROLLBACK")?;
    server.abort();
    let (answer_read, forget_read) = responses?;
    assert_eq!(answer_read["event_id"], answer["event_id"]);
    assert_eq!(answer_read["status"], "accepted");
    assert_eq!(answer_read["teaching"]["state"], "not_requested");
    assert_eq!(forget_read["committed"], true);
    assert_eq!(forget_read["impact"], committed["impact"]);
    assert_eq!(forget_read["identity"], json!(consent.identity));
    assert_eq!(app.provider.status()["metrics"]["requests"], 0);
    assert_eq!(
        writer.query_row(
            "SELECT count(*) FROM forget_confirmation_receipts_v2",
            [],
            |row| row.get::<_, i64>(0)
        )?,
        1
    );
    assert_eq!(
        writer.query_row("SELECT count(*) FROM submission_receipts_v2", [], |row| row
            .get::<_, i64>(0))?,
        2
    );
    drop(writer);
    app.close().await;
    Ok(())
}
