// Exercise the production recording owner, SQLite ledger, and authenticated learning routes.
// Only the microphone boundary and ASR final are controlled by the fixture.
use crate::server::activity_history::LiveHttp;

fn question_target(app: &Workstation, sid: &str, lid: &str, text: &str) -> Result<Value> {
    let stores = app.stores.lock().unwrap();
    let store = &stores["simulator"];
    let session = store.session(sid)?;
    let identity = json!({"namespace":"simulator","learner_id":lid,"session_id":sid,
        "learner_epoch":store.learner(lid)?["epoch"],"generation":session["generation"],"activity_id":session["activity_id"]});
    let question = store.record_learning_question(&serde_json::from_value(
        json!({"identity":identity,"text":text}),
    )?)?;
    Ok(
        json!({"contract_version":"voice_answer_v1","identity":identity,
        "question":{"event_id":question["event_id"],"event_version":question["event_version"]}}),
    )
}

fn answer_start(target: &Value) -> Value {
    json!({"session_id":target["identity"]["session_id"],"expected_generation":target["identity"]["generation"],"answer_target":target})
}

async fn question_final(
    app: &Workstation,
    owner: &mut TestRecordingOwner,
    target: &Value,
    original: &str,
) -> Result<Value> {
    let started = pump(owner, app.start_bound_recording(&answer_start(target))).await?;
    let binding = app.recording.lock().unwrap().clone().unwrap();
    let unscoped = json!({"session_id":binding.session_id,"recording_generation":binding.recording_generation});
    assert!(app.stop_bound_recording(&unscoped).await.is_err());
    assert!(app.discard_bound_recording(&unscoped).await.is_err());
    pump(
        owner,
        app.audio
            .stop_recording_expected(&binding.language, binding.recording_generation),
    )
    .await?;
    let final_text = app.finish_bound_recording(&binding, json!({"text":original}))?;
    assert_eq!(final_text["answer_target"], started["answer_target"]);
    assert_eq!(
        final_text["answer_target"]["identity"]["generation"],
        target["identity"]["generation"].as_i64().unwrap() + 1
    );
    Ok(final_text)
}

fn confirmed_answer(final_text: &Value) -> Value {
    json!({"contract_version":"voice_answer_v1","identity":final_text["answer_target"]["identity"],
        "request_id":"answer-1","question":final_text["answer_target"]["question"],"text":"  小鲸鱼 🐳\n",
        "input":{"kind":"confirmed_transcript","receipt_id":final_text["transcript_receipt_id"]},
        "revision":{"kind":"initial"},"hint":null})
}

#[tokio::test]
async fn answer_ticket_replays_committed_sqlite_receipt_before_live_ticket_and_preserves_exact_words()
-> Result<()> {
    let (dir, app, sid, lid, mut owner) = fixture().await?;
    let target = question_target(&app, &sid, &lid, "海里的是谁？")?;
    let original = "  小金鱼\n";
    let ready = question_final(&app, &mut owner, &target, original).await?;
    let submission = confirmed_answer(&ready);
    let http = LiveHttp::new(&app).await?;
    let path = "/api/learning/answers";
    let original_ticket = s(&ready, "transcript_receipt_id").to_owned();
    assert!(
        app.confirmed_turn_source(
            &sid,
            Some(&TurnInputOrigin::ConfirmedTranscript {
                receipt_id: original_ticket
            })
        )
        .is_err()
    );

    app.stores.lock().unwrap()["simulator"].db.execute_batch(
        "CREATE TEMP TRIGGER fail_answer_receipt BEFORE INSERT ON submission_receipts_v2
         BEGIN SELECT RAISE(ABORT,'injected answer receipt failure'); END;",
    )?;
    assert_ne!(http.request("POST", path, &submission).await?.0, 200);
    assert!(app.completed_transcript.lock().unwrap().is_some());
    {
        let stores = app.stores.lock().unwrap();
        let store = &stores["simulator"];
        assert_eq!(
            store
                .one("SELECT count(*) AS n FROM learner_answer_records", [])?
                .unwrap()["n"],
            0
        );
        store.db.execute_batch("DROP TRIGGER fail_answer_receipt")?;
    }
    let (status, saved) = http.request("POST", path, &submission).await?;
    assert_eq!(status, 200, "{saved}");
    assert!(app.completed_transcript.lock().unwrap().is_none());
    assert_eq!(saved["answer_text"], submission["text"]);
    assert_eq!(saved["asr_edit"], "corrected");
    assert_eq!(saved["input_source"], "asr_confirmed");
    assert!(saved.get("asr_transcript").is_none());
    let facts = app.stores.lock().unwrap()["simulator"]
        .source_events(&lid, &[s(&saved, "event_id").to_owned()])?;
    assert_eq!(facts[0]["content"]["asr_transcript"], original);
    let mut another = submission.clone();
    another["request_id"] = json!("answer-2");
    assert_eq!(
        http.request("POST", path, &another).await?.1["code"],
        "voice_answer_ticket_stale"
    );
    drop(http);
    drop(app);

    let app = Workstation::new(dir.path().into(), "reopened-voice-answer".into())?;
    *app.current.lock().unwrap() = Some(("simulator".into(), sid.clone()));
    let http = LiveHttp::new(&app).await?;
    assert_eq!(
        http.request("POST", path, &submission).await?,
        (200, saved.clone())
    );
    for (field, changed) in [
        ("text", json!("小鲸鱼")),
        ("input", json!({"kind":"typed"})),
        ("question", json!({"event_id":"another","event_version":1})),
        (
            "revision",
            json!({"kind":"knowledge_revision","previous":{"event_id":"x","event_version":1}}),
        ),
    ] {
        let mut wrong = submission.clone();
        wrong[field] = changed;
        let (status, body) = http.request("POST", path, &wrong).await?;
        assert_eq!(
            (status, s(&body, "code")),
            (409, "voice_answer_nonce_conflict")
        );
    }
    let id = serde_json::from_value::<AnswerIdentity>(submission["identity"].clone())?;
    let question = app.current_learning_question(&id).await?;
    assert_eq!(question["latest_request_id"], submission["request_id"]);
    {
        let stores = app.stores.lock().unwrap();
        let store = &stores["simulator"];
        let info = store
            .one(
                "SELECT (SELECT count(*) FROM learner_answer_records) AS answers,
            (SELECT count(*) FROM submission_receipts_v2) AS receipts,
            (SELECT count(*) FROM teaching_outbox_v2) AS tasks,
            (SELECT count(*) FROM provider_runs) AS runs",
                [],
            )?
            .unwrap();
        assert_eq!(info, json!({"answers":1,"receipts":1,"tasks":0,"runs":0}));
    }
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn v2_question_recording_recovers_unread_http_answer_after_restart_without_resending()
-> Result<()> {
    let (dir, app, sid, lid, mut owner) = fixture().await?;
    let target = question_target(&app, &sid, &lid, "What did you see?")?;
    let original = "  a blue wail\n";
    let ready = question_final(&app, &mut owner, &target, original).await?;
    let (wire, _) = VoiceAnswerSubmission::parse(&confirmed_answer(&ready))?;
    let intent = wire.into_submission();
    let body = serde_json::to_value(&intent)?;
    let lookup = json!({"schema_version":2,"identity":intent.identity,"client_submission_id":intent.client_submission_id});
    let http = LiveHttp::new(&app).await?;
    let path = "/api/learning/answers";
    let socket = http.unread_post(path, &body).await?;
    // Wait for the separate SQLite commit before dropping the unread response.
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let (_, row) = http
                .request("POST", "/api/learning/submissions/status", &lookup)
                .await?;
            if row["status"] == "accepted" {
                break;
            }
            tokio::task::yield_now().await;
        }
        Ok::<(), anyhow::Error>(())
    })
    .await??;
    drop(socket);
    drop(http);
    drop(app);

    let app = Workstation::new(dir.path().into(), "reopened-question-ticket".into())?;
    *app.current.lock().unwrap() = Some(("simulator".into(), sid.clone()));
    let http = LiveHttp::new(&app).await?;
    let (code, receipt) = http
        .request("POST", "/api/learning/submissions/status", &lookup)
        .await?;
    assert_eq!(code, 200, "{receipt}");
    assert_eq!(receipt["kind"], "answer");
    assert_eq!(receipt["teaching"]["state"], "not_requested");
    assert_eq!(receipt["replayed"], true);
    assert_eq!(
        http.request("POST", path, &body).await?,
        (200, receipt.clone())
    );
    let mut wrong = body.clone();
    wrong["client_submission_id"] = json!("other-intent");
    let (code, error) = http.request("POST", path, &wrong).await?;
    assert_eq!((code, s(&error, "code")), (409, "recording_receipt_used"));
    {
        let stores = app.stores.lock().unwrap();
        let store = &stores["simulator"];
        let source = store.source_events(&lid, &[s(&receipt, "event_id").into()])?;
        assert_eq!(source[0]["content"]["asr_transcript"], original);
        assert_eq!(source[0]["content"]["text"], intent.text);
        assert_eq!(source[0]["content"]["asr_edit"], "corrected");
        let counts = store.one("SELECT (SELECT count(*) FROM learner_answer_records) AS answers,
            (SELECT count(*) FROM submission_receipts_v2 WHERE recording_digest IS NOT NULL) AS consumed,
            (SELECT count(*) FROM teaching_outbox_v2) AS tasks, (SELECT count(*) FROM provider_runs) AS runs", [])?.unwrap();
        assert_eq!(counts, json!({"answers":1,"consumed":1,"tasks":0,"runs":0}));
    }
    let preview = app
        .preview_selective_forget(&intent.identity, "withdraw_source", s(&receipt, "event_id"))
        .await?;
    let forgotten = json!({"schema_version":2,"confirmation_id":"forget-voice","mode":"withdraw_source",
        "identity":intent.identity,"target_id":receipt["event_id"],"preview_digest":preview["preview_digest"]});
    let (code, result) = http
        .request("POST", "/api/learning/forget/commit", &forgotten)
        .await?;
    assert_eq!(
        (code, result["committed"].as_bool()),
        (200, Some(true)),
        "{result}"
    );
    let (code, revoked) = http
        .request("POST", "/api/learning/submissions/status", &lookup)
        .await?;
    assert_eq!((code, s(&revoked, "status")), (200, "revoked"), "{revoked}");
    assert_eq!(revoked["submission_id"], receipt["submission_id"]);
    assert!(
        app.stores.lock().unwrap()["simulator"]
            .source_events(&lid, &[s(&receipt, "event_id").into()])?
            .is_empty()
    );
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn v2_answer_rejects_a_chat_ticket_a_changed_language_and_a_replaced_question() -> Result<()>
{
    let (_dir, app, sid, lid, mut owner) = fixture().await?;
    start(&app, &sid, &mut owner).await?;
    let ordinary_binding = app.recording.lock().unwrap().clone().unwrap();
    pump(
        &mut owner,
        app.audio.stop_recording_expected(
            &ordinary_binding.language,
            ordinary_binding.recording_generation,
        ),
    )
    .await?;
    let mut ordinary =
        app.finish_bound_recording(&ordinary_binding, json!({"text":"ordinary original"}))?;
    let ordinary_id = s(&ordinary, "transcript_receipt_id").to_owned();
    let target = question_target(&app, &sid, &lid, "First question")?;
    ordinary["answer_target"] = target.clone();
    let as_answer = |final_text: &Value| -> Result<AnswerSubmissionV2> {
        Ok(VoiceAnswerSubmission::parse(&confirmed_answer(final_text))?
            .0
            .into_submission())
    };
    let error = app
        .submit_answer_v2(&as_answer(&ordinary)?)
        .await
        .unwrap_err();
    assert_eq!(
        Workstation::learning_recovery_conflict(&error).unwrap()["code"],
        "recording_receipt_unavailable"
    );
    assert!(
        app.confirmed_turn_source(
            &sid,
            Some(&TurnInputOrigin::ConfirmedTranscript {
                receipt_id: ordinary_id
            })
        )
        .is_ok()
    );

    let ready = question_final(&app, &mut owner, &target, "answer original").await?;
    let mut intent = as_answer(&ready)?;
    {
        let stores = app.stores.lock().unwrap();
        stores["simulator"].db.execute(
            "UPDATE learners SET language='en' WHERE learner_id=?",
            [&lid],
        )?;
    }
    let error = app.submit_answer_v2(&intent).await.unwrap_err();
    assert_eq!(
        Workstation::learning_recovery_conflict(&error).unwrap()["code"],
        "recording_receipt_unavailable"
    );
    {
        let stores = app.stores.lock().unwrap();
        stores["simulator"].db.execute(
            "UPDATE learners SET language='zh' WHERE learner_id=?",
            [&lid],
        )?;
    }
    let next = question_target(
        &app,
        &sid,
        &lid,
        "Different question in the same generation",
    )?;
    assert_eq!(next["identity"]["generation"], intent.identity.generation);
    intent.question = serde_json::from_value(next["question"].clone())?;
    let error = app.submit_answer_v2(&intent).await.unwrap_err();
    assert_eq!(
        Workstation::learning_recovery_conflict(&error).unwrap()["code"],
        "recording_receipt_unavailable"
    );
    assert!(app.completed_transcript.lock().unwrap().is_some());
    assert_eq!(
        app.stores.lock().unwrap()["simulator"]
            .one("SELECT count(*) AS n FROM submission_receipts_v2", [])?
            .unwrap()["n"],
        0
    );
    pump(&mut owner, app.close()).await;
    Ok(())
}

#[tokio::test]
async fn current_question_version_and_all_identity_fields_gate_capture_before_side_effects()
-> Result<()> {
    let (_dir, app, sid, lid, mut owner) = fixture().await?;
    let target = question_target(&app, &sid, &lid, "当前问题")?;
    for (field, value) in [
        ("namespace", json!("real")),
        ("learner_id", json!("other")),
        ("session_id", json!("other")),
        ("activity_id", json!("other")),
        ("learner_epoch", json!(95)),
        ("generation", json!(99)),
    ] {
        let mut wrong = target.clone();
        wrong["identity"][field] = value;
        assert!(
            app.start_bound_recording(&answer_start(&wrong))
                .await
                .is_err()
        );
    }
    let mut version = target.clone();
    version["question"]["event_version"] = json!(99);
    assert!(
        app.start_bound_recording(&answer_start(&version))
            .await
            .is_err()
    );
    let mut missing_version = target.clone();
    missing_version
        .as_object_mut()
        .unwrap()
        .remove("contract_version");
    assert!(
        app.start_bound_recording(&answer_start(&missing_version))
            .await
            .is_err()
    );
    let newer = question_target(&app, &sid, &lid, "下一题")?;
    assert!(
        app.start_bound_recording(&answer_start(&target))
            .await
            .is_err()
    );
    assert_eq!(owner.starts, 0);
    let ready = question_final(&app, &mut owner, &newer, "answer").await?;
    let wire = confirmed_answer(&ready);
    // A question can be replaced without changing session generation.
    question_target(&app, &sid, &lid, "替代题目")?;
    let error = app.submit_voice_answer_v1(&wire).await.unwrap_err();
    assert_eq!(
        Workstation::learning_recovery_conflict(&error).unwrap()["code"],
        "voice_answer_question_stale"
    );
    pump(&mut owner, app.close()).await;
    Ok(())
}

#[tokio::test]
async fn answer_sources_reject_client_original_and_ticket_bearing_mixed_text() -> Result<()> {
    let (_dir, app, sid, lid, mut owner) = fixture().await?;
    let target = question_target(&app, &sid, &lid, "Answer?")?;
    let blank = question_final(&app, &mut owner, &target, "  \n").await?;
    assert!(blank.get("transcript_receipt_id").is_none());
    let mut wire = confirmed_answer(&blank);
    for input in [
        json!({"kind":"asr_confirmed","transcript":"invented"}),
        json!({"kind":"confirmed_transcript","receipt_id":"transcript_x","transcript":"invented"}),
        json!({"kind":"typed","receipt_id":"transcript_x"}),
        json!({"kind":"reviewed_text","receipt_id":"transcript_x"}),
    ] {
        wire["input"] = input;
        assert!(VoiceAnswerSubmission::parse(&wire).is_err());
    }
    wire["input"] = json!({"kind":"reviewed_text"});
    let projection = app.submit_voice_answer_v1(&wire).await?;
    assert_eq!(projection["answer_text"], wire["text"]);
    assert_eq!(projection["input_source"], "reviewed_text");
    assert!(projection.get("asr_edit").is_none());
    wire["text"] = json!("  \n");
    assert!(VoiceAnswerSubmission::parse(&wire).is_err());
    pump(&mut owner, app.close()).await;
    Ok(())
}

#[test]
fn shared_voice_answer_fixture_pins_exact_unicode_payload_digest_and_rejected_sources() -> Result<()>
{
    let fixture: Value =
        serde_json::from_str(include_str!("../tests/fixtures/voice_answer_v1.json"))?;
    let (_, digest) = VoiceAnswerSubmission::parse(&fixture["submit"])?;
    assert_eq!(fixture["payload_sha256"], digest);
    assert!(
        RecordingTicket::parse(&fixture["stop"])?
            .answer_target
            .is_some()
    );
    for invalid in fixture["rejected_inputs"].as_array().unwrap() {
        let mut request = fixture["submit"].clone();
        request["input"] = invalid.clone();
        assert!(VoiceAnswerSubmission::parse(&request).is_err());
    }
    Ok(())
}
