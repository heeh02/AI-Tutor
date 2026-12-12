//! Exercise the integrated production router and SQLite transactions. Providers
//! and devices are not required; fixture rows are explicitly synthetic.
use super::*;
use tower::ServiceExt;

struct Fixture {
    _directory: tempfile::TempDir,
    app: Arc<Workstation>,
    lid: String,
    sid: String,
}

impl Fixture {
    fn new() -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let app = Workstation::new(directory.path().into(), "integration-contract".into())?;
        let (lid, sid) = {
            let stores = app.stores.lock().unwrap();
            let store = &stores["simulator"];
            let learner = store.create_learner("集成合成档案", "zh", "guided")?;
            let lid = s(&learner, "learner_id").to_owned();
            let session = store.create_session_with_kind(&lid, "story")?;
            (lid, s(&session, "session_id").to_owned())
        };
        *app.current.lock().unwrap() = Some(("simulator".into(), sid.clone()));
        Ok(Self {
            _directory: directory,
            app,
            lid,
            sid,
        })
    }

    fn identity(&self) -> Result<Value> {
        let (_, sid) = self.app.current.lock().unwrap().clone().unwrap();
        let stores = self.app.stores.lock().unwrap();
        let store = &stores["simulator"];
        let session = store.session(&sid)?;
        Ok(json!({"namespace":"simulator", "learner_id":self.lid,
            "session_id":sid, "activity_id":session["activity_id"],
            "learner_epoch":store.learner(&self.lid)?["epoch"],
            "generation":session["generation"]}))
    }

    async fn http(&self, method: &str, path: &str, body: Value) -> Result<(StatusCode, Value)> {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "127.0.0.1:8765")
            .header("cookie", "ai_tutor_local=integration-contract")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))?;
        let response = router(self.app.clone()).oneshot(request).await?;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 2 * 1024 * 1024).await?;
        Ok((status, serde_json::from_slice(&bytes)?))
    }

    fn alive(&self, mid: &str) -> bool {
        self.app.stores.lock().unwrap()["simulator"]
            .memory_evidence(&self.lid, mid)
            .is_ok()
    }
}

#[tokio::test]
async fn activity_http_start_replays_one_instance_and_rejects_stale_selection() -> Result<()> {
    let f = Fixture::new()?;
    let identity = f.identity()?;
    let intent = json!({"namespace":"simulator", "learner_id":f.lid,
        "learner_epoch":identity["learner_epoch"],
        "expected_current_session_id":f.sid, "expected_generation":0,
        "client_submission_id":"activity-once", "activity_kind":"curiosity"});
    let (status, started) = f
        .http("POST", "/api/activities/start", intent.clone())
        .await?;
    assert_eq!(status, StatusCode::OK, "{started}");
    assert_eq!(started["activity_kind"], "curiosity");
    assert_ne!(started["session_id"], f.sid);
    assert_ne!(started["activity_id"], identity["activity_id"]);
    let (status, replay) = f
        .http("POST", "/api/activities/start", intent.clone())
        .await?;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(replay["session_id"], started["session_id"]);
    assert_eq!(replay["replayed"], true);
    let before = f.identity()?;
    let mut wrong = intent;
    wrong["activity_kind"] = json!("story");
    assert_eq!(
        f.http("POST", "/api/activities/start", wrong).await?.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(f.identity()?, before);
    let (status, state) = f.http("GET", "/api/state", json!({})).await?;
    assert_eq!(status, StatusCode::OK);
    for (capability, contract) in [
        ("activity_start", "c2_activity_start_v1"),
        ("selective_forget", "selective_forget_v1"),
        ("confirmed_input", "confirmed_input_v1"),
    ] {
        assert_eq!(state["capabilities"][capability]["available"], true);
        assert_eq!(
            state["capabilities"][capability]["contract_version"],
            contract
        );
    }
    let count: i64 = f.app.stores.lock().unwrap()["simulator"].db.query_row(
        "SELECT COUNT(*) FROM sessions WHERE learner_id=?",
        [&f.lid],
        |row| row.get(0),
    )?;
    assert_eq!(count, 2);
    f.app.close().await;
    Ok(())
}

#[tokio::test]
async fn confirmed_input_http_keeps_verbatim_words_and_rejects_fabricated_receipts() -> Result<()> {
    let f = Fixture::new()?;
    let path = format!("/api/sessions/{}/turns", f.sid);
    let before = f.identity()?;
    let fabricated = json!({"text":"不能冒充真实转写", "expected_generation":0,
        "input_origin":{"kind":"confirmed_transcript", "receipt_id":"not-issued"}});
    let (status, _) = f.http("POST", &path, fabricated).await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(f.identity()?, before);
    let words = "  让小鲸鱼去找月亮。\n保留我的空白。  ";
    let (status, submitted) = f
        .http(
            "POST",
            &path,
            json!({"text":words,
        "expected_generation":0, "input_origin":{"kind":"typed"}}),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{submitted}");
    {
        let stores = f.app.stores.lock().unwrap();
        let store = &stores["simulator"];
        let session = store.session(&f.sid)?;
        let turns: Vec<_> = session["turns"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|turn| turn["role"] == "user")
            .collect();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0]["content"], words);
        let ids = strings(&turns[0]["evidence"]);
        let sources = store.source_events(&f.lid, &ids)?;
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0]["content"]["text"], words);
        assert_eq!(sources[0]["content"]["input_source"], "typed");
        assert!(sources[0]["content"]["asr_transcript"].is_null());
    }
    f.app.close().await;
    Ok(())
}

#[tokio::test]
async fn forget_http_conflict_preserves_shared_sources_then_withdraws_only_dependencies()
-> Result<()> {
    let f = Fixture::new()?;
    let (x, y, a, b, c) = {
        let stores = f.app.stores.lock().unwrap();
        let store = &stores["simulator"];
        let event = |text| -> Result<String> {
            Ok(s(
                &store.record_education_event(
                    &f.lid,
                    &f.sid,
                    "simulated",
                    "learner_statement",
                    &json!({"text":text}),
                )?,
                "event_id",
            )
            .into())
        };
        let x = event("我写下了灯塔。").unwrap();
        let y = event("我画了一条鲸鱼。").unwrap();
        let memory = |text, ids: &[&str]| -> Result<String> {
            Ok(store
                .add_memory(
                    &f.lid,
                    &json!({"kind":"reported_progress", "scope":"current_activity",
                "content":text, "source_event_ids":ids}),
                    0,
                )?
                .unwrap())
        };
        let a = memory("灯塔独立记录", &[&x])?;
        let b = memory("灯塔和鲸鱼记录", &[&x, &y])?;
        let c = memory("鲸鱼独立记录", &[&y])?;
        (x, y, a, b, c)
    };
    let preview_body = json!({"identity":f.identity()?, "mode":"forget_summary", "target_id":a});
    let (status, preview) = f
        .http("POST", "/api/learning/forget/preview", preview_body.clone())
        .await?;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["identity"], f.identity()?);
    assert_eq!(preview["impact"]["source_event_ids"], json!([]));
    assert_eq!(preview["impact"]["memories"].as_array().unwrap().len(), 1);
    let derived = {
        let stores = f.app.stores.lock().unwrap();
        let store = &stores["simulator"];
        let derived = store.add_memory(&f.lid, &json!({"kind":"reported_progress",
            "scope":"current_activity", "content":"引用灯塔摘要的鲸鱼记录", "source_event_ids":[y]}), 0)?.unwrap();
        store.register_memory_dependency(&f.lid, &derived, &a)?;
        derived
    };
    let mut commit = preview_body.clone();
    commit["learner_epoch"] = preview["learner_epoch"].clone();
    commit["preview_digest"] = preview["preview_digest"].clone();
    let (status, conflict) = f
        .http("POST", "/api/learning/forget/commit", commit.clone())
        .await?;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(conflict["code"], "stale_preview");
    assert!(f.alive(&a) && f.alive(&derived) && f.alive(&b) && f.alive(&c));
    let legacy = format!("/api/learners/{}/memories/{a}", f.lid);
    assert_eq!(
        f.http("DELETE", &legacy, json!({})).await?.0,
        StatusCode::BAD_REQUEST
    );
    let (_, fresh) = f
        .http("POST", "/api/learning/forget/preview", preview_body)
        .await?;
    commit["preview_digest"] = fresh["preview_digest"].clone();
    let (status, result) = f
        .http("POST", "/api/learning/forget/commit", commit)
        .await?;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert!(!f.alive(&a) && !f.alive(&derived));
    assert!(f.alive(&b) && f.alive(&c));
    assert_eq!(
        f.app.stores.lock().unwrap()["simulator"]
            .source_events(&f.lid, &[x.clone(), y.clone()])?
            .len(),
        2
    );
    let mut withdrawal = json!({"identity":f.identity()?, "mode":"withdraw_source", "target_id":x});
    let (status, preview) = f
        .http("POST", "/api/learning/forget/preview", withdrawal.clone())
        .await?;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert!(preview["target_event_version"].as_i64().is_some());
    withdrawal["learner_epoch"] = preview["learner_epoch"].clone();
    withdrawal["preview_digest"] = preview["preview_digest"].clone();
    let (status, result) = f
        .http("POST", "/api/learning/forget/commit", withdrawal)
        .await?;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert!(!f.alive(&b) && f.alive(&c));
    assert_eq!(
        f.app.stores.lock().unwrap()["simulator"]
            .source_events(&f.lid, &[y])?
            .len(),
        1
    );
    f.app.close().await;
    Ok(())
}

#[tokio::test]
async fn evidence_http_rejects_unverified_asr_and_keeps_original_typed_answer() -> Result<()> {
    let f = Fixture::new()?;
    let identity = f.identity()?;
    let (status, question) = f
        .http(
            "POST",
            "/api/learning/questions",
            json!({"identity":identity, "text":"1/2 + 1/3 等于多少？"}),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{question}");
    let mut answer = json!({"identity":identity, "request_id":"answer-one",
        "question":{"event_id":question["event_id"], "event_version":question["event_version"]},
        "text":" 2/5 ", "input":{"kind":"asr_confirmed", "transcript":"5/6"},
        "revision":{"kind":"initial"}, "hint":null});
    assert_eq!(
        f.http("POST", "/api/learning/answers", answer.clone())
            .await?
            .0,
        StatusCode::BAD_REQUEST
    );
    answer["input"] = json!({"kind":"typed"});
    let (status, first) = f
        .http("POST", "/api/learning/answers", answer.clone())
        .await?;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["answer_text"], " 2/5 ");
    let (status, replay) = f.http("POST", "/api/learning/answers", answer).await?;
    // The v1 Store guarantees one write and rejects duplicate request IDs; it
    // does not yet promise response replay after an unknown network result.
    assert_eq!(status, StatusCode::BAD_REQUEST, "{replay}");
    let count: i64 = f.app.stores.lock().unwrap()["simulator"].db.query_row(
        "SELECT COUNT(*) FROM learner_answer_records WHERE request_id='answer-one'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(count, 1);
    f.app.close().await;
    Ok(())
}

#[tokio::test]
async fn integrated_routes_require_authentication_and_allow_owned_audio_blobs() -> Result<()> {
    let f = Fixture::new()?;
    let unauthenticated = Request::builder()
        .method("POST")
        .uri("/api/activities/start")
        .header("host", "127.0.0.1:8765")
        .body(Body::from("{}"))?;
    assert_eq!(
        router(f.app.clone())
            .oneshot(unauthenticated)
            .await?
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let authorized = Request::builder()
        .uri("/api/state")
        .header("host", "127.0.0.1:8765")
        .header("cookie", "ai_tutor_local=integration-contract")
        .body(Body::empty())?;
    let response = router(f.app.clone()).oneshot(authorized).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let csp = response.headers()["content-security-policy"].to_str()?;
    assert!(csp.contains("media-src 'self' blob:"));
    assert!(csp.contains("connect-src 'self'"));
    f.app.close().await;
    Ok(())
}

#[path = "d12_browser_tests.rs"]
mod d12_browser_tests;
