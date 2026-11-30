// The adapter consumes two E callbacks. These tests use an actual temporary SQLite
// file plus production answer rows. The receipt table here is a test dependency.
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

fn fixture_lookup(
    store: &Store,
    identity: &AnswerIdentity,
    nonce: &str,
    digest: &str,
) -> Result<Option<Value>> {
    use rusqlite::OptionalExtension;
    let existing = store
        .db
        .query_row(
            "SELECT digest,event_id FROM fixture_answer_receipts WHERE nonce=?",
            [nonce],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    existing
        .map(|(old, event_id)| {
            ensure!(old == digest, "voice_answer_nonce_conflict");
            store.learner_answer_evidence(&identity.learner_id, &identity.session_id, &event_id)
        })
        .transpose()
}

fn fixture_write(
    store: &Store,
    wire: VoiceAnswerSubmission,
    source: ConfirmedInputSource,
    digest: &str,
    ticket: Option<&str>,
) -> Result<Value> {
    use crate::store::AnswerInput;
    let input = match source {
        ConfirmedInputSource::AsrConfirmed { transcript } => {
            AnswerInput::AsrConfirmed { transcript }
        }
        ConfirmedInputSource::Typed => AnswerInput::Typed {},
        _ => bail!("test fixture only writes confirmed/typed source"),
    };
    let intent = wire.into_intent(input);
    let result = store.record_learner_answer(&intent)?;
    store.db.execute(
        "INSERT INTO fixture_answer_receipts VALUES(?,?,?,?)",
        rusqlite::params![
            intent.request_id,
            digest,
            ticket,
            result["event_id"].as_str().unwrap()
        ],
    )?;
    Ok(result)
}

#[tokio::test]
async fn answer_ticket_replays_committed_sqlite_receipt_before_live_ticket_and_preserves_exact_words()
-> Result<()> {
    let (dir, app, sid, lid, mut owner) = fixture().await?;
    app.stores.lock().unwrap()["simulator"].db.execute_batch(
        "CREATE TABLE fixture_answer_receipts(nonce TEXT PRIMARY KEY,digest TEXT,ticket TEXT UNIQUE,event_id TEXT)")?;
    let target = question_target(&app, &sid, &lid, "海里的是谁？")?;
    let original = "  小金鱼\n";
    let ready = question_final(&app, &mut owner, &target, original).await?;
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
    let submission = confirmed_answer(&ready);
    // Roll back a real answer + receipt write. The child can still confirm.
    assert!(
        app.with_voice_answer_v1(
            &submission,
            fixture_lookup,
            |store, wire, source, digest, ticket| {
                fixture_write(store, wire, source, digest, ticket)?;
                bail!("injected_rollback")
            }
        )
        .await
        .is_err()
    );
    let before: i64 = app.stores.lock().unwrap()["simulator"].db.query_row(
        "SELECT count(*) FROM learner_answer_records",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(before, 0);
    let saved = app
        .with_voice_answer_v1(&submission, fixture_lookup, fixture_write)
        .await?;
    assert!(app.completed_transcript.lock().unwrap().is_none());
    assert_eq!(saved["answer_text"], submission["text"]);
    assert_eq!(saved["input_source"], "asr_confirmed");
    assert!(saved.get("asr_transcript").is_none());
    let facts = app.stores.lock().unwrap()["simulator"]
        .source_events(&lid, &[s(&saved, "event_id").to_owned()])?;
    assert_eq!(facts[0]["content"]["asr_transcript"], original);
    let mut another = submission.clone();
    another["request_id"] = json!("answer-2");
    assert!(
        app.with_voice_answer_v1(&another, fixture_lookup, fixture_write)
            .await
            .is_err()
    );
    drop(app);
    // Simulate a lost HTTP reply plus service restart. No RAM ticket or model exists.
    let app = Workstation::new(dir.path().into(), "reopened-voice-answer".into())?;
    *app.current.lock().unwrap() = Some(("simulator".into(), sid.clone()));
    assert_eq!(
        app.with_voice_answer_v1(&submission, fixture_lookup, |_, _, _, _, _| panic!(
            "second write"
        ))
        .await?,
        saved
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
        let mut changed_wire = submission.clone();
        changed_wire[field] = changed;
        assert!(
            app.with_voice_answer_v1(&changed_wire, fixture_lookup, fixture_write)
                .await
                .is_err()
        );
    }
    let count: i64 = app.stores.lock().unwrap()["simulator"].db.query_row(
        "SELECT count(*) FROM learner_answer_records",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(count, 1);
    app.close().await;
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
    assert!(
        app.with_voice_answer_v1(
            &wire,
            |_, _, _, _| Ok(None),
            |_, _, _, _, _| panic!("stale question saved")
        )
        .await
        .is_err()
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
    let projection = app
        .with_voice_answer_v1(
            &wire,
            |_, _, _, _| Ok(None),
            |_, answer, source, _, ticket| {
                assert!(matches!(source, ConfirmedInputSource::ReviewedText));
                assert!(ticket.is_none());
                Ok(json!({"reviewed":answer.text}))
            },
        )
        .await?;
    assert_eq!(projection["reviewed"], wire["text"]);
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
