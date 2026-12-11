use super::*;

#[tokio::test]
async fn companion_read_apis_share_the_current_identity_without_starting_devices() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let app = Workstation::new(dir.path().into(), "fixture-token".into())?;
    let (lid, sid) = {
        let stores = app.stores.lock().unwrap();
        let learner = stores["real"].create_learner("synthetic companion", "zh", "guided")?;
        let session = stores["real"].create_session(s(&learner, "learner_id"))?;
        (
            s(&learner, "learner_id").to_owned(),
            s(&session, "session_id").to_owned(),
        )
    };
    *app.current.lock().unwrap() = Some(("real".into(), sid.clone()));
    let capabilities = dispatch(
        app.clone(),
        &Method::GET,
        "/api/companion/capabilities",
        &json!({}),
    )
    .await?;
    let world = dispatch(
        app.clone(),
        &Method::GET,
        "/api/companion/world",
        &json!({}),
    )
    .await?;
    assert_eq!(capabilities["protocol_version"], 1);
    assert_eq!(capabilities["actuator_execution"], false);
    assert_eq!(world["identity"]["learner_id"], json!(lid));
    assert_eq!(world["identity"]["session_id"], json!(sid));
    assert_eq!(world["execution"]["virtual_only"], true);
    assert!(world["virtual"]["position"].is_null());
    ensure!(
        dispatch(
            app.clone(),
            &Method::POST,
            "/api/companion/motion/plan",
            &json!({"learner_id":"another-profile","instruction":"wave"})
        )
        .await
        .is_err()
    );
    ensure!(
        dispatch(
            app.clone(),
            &Method::POST,
            "/api/companion/motion/plan",
            &json!({"learner_id":lid,"instruction":"wave","device":"ptz"})
        )
        .await
        .is_err()
    );
    ensure!(
        dispatch(
            app.clone(),
            &Method::POST,
            "/api/companion/motion/plan",
            &json!({"learner_id":lid,"instruction":"wave"})
        )
        .await
        .is_err()
    );
    assert_eq!(app.camera.status()["state"], "closed");
    assert_eq!(app.audio.status()["recording"], false);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn report_sources_and_memory_explanations_keep_owner_and_evidence_type() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = Workstation::new(dir.path().into(), "fixture-token".into())?;
    let (lid, other, sid, aid) = {
        let stores = app.stores.lock().unwrap();
        let store = &stores["real"];
        let learner = store.create_learner("synthetic evidence", "zh", "guided")?;
        let other = store.create_learner("other synthetic profile", "en", "guided")?;
        let sid = store.create_session(s(&learner, "learner_id"))?;
        (
            s(&learner, "learner_id").to_owned(),
            s(&other, "learner_id").to_owned(),
            s(&sid, "session_id").to_owned(),
            s(&sid, "activity_id").to_owned(),
        )
    };
    *app.current.lock().unwrap() = Some(("real".into(), sid.clone()));
    let input = json!({"modules":["motor"],"source_type":"learner_report","report":"我打算明天再试一次，今天没有完成。"});
    let response = dispatch(
        app.clone(),
        &Method::POST,
        &format!("/api/activities/{aid}/events"),
        &input,
    )
    .await?;
    let mid = {
        let stores = app.stores.lock().unwrap();
        let store = &stores["real"];
        let source = store.source_events(&lid, &[s(&response, "event_id").to_owned()])?;
        ensure!(source[0]["event_kind"] == "observation");
        ensure!(source[0]["source_type"] == "learner_report");
        ensure!(source[0]["content"]["report"] == input["report"]);
        store.add_memory(&lid, &json!({"kind":"reported_progress","content":input["report"],"scope":"current_activity","source_event_ids":[response["event_id"]]}), 0)?.unwrap()
    };
    let path = format!("/api/learners/{lid}/memories/{mid}/evidence");
    let explanation = dispatch(app.clone(), &Method::GET, &path, &json!({})).await?;
    ensure!(explanation["sources"][0]["content"]["report"] == input["report"]);
    ensure!(
        dispatch(
            app.clone(),
            &Method::GET,
            &format!("/api/learners/{other}/memories/{mid}/evidence"),
            &json!({})
        )
        .await
        .is_err()
    );
    app.stores.lock().unwrap()["real"].forget(&lid, Some(&mid))?;
    ensure!(
        dispatch(app.clone(), &Method::GET, &path, &json!({}))
            .await
            .is_err()
    );
    app.close().await;
    Ok(())
}
#[tokio::test]
async fn independent_settings_preserve_fields_and_cancel_only_teaching_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = Workstation::new(dir.path().into(), "fixture-token".into())?;
    let (lid, sid) = {
        let stores = app.stores.lock().unwrap();
        let store = &stores["real"];
        let learner = store.create_learner("settings fixture", "zh", "guided")?;
        let lid = s(&learner, "learner_id").to_owned();
        let session = store.create_session(&lid)?;
        (lid, s(&session, "session_id").to_owned())
    };
    *app.current.lock().unwrap() = Some(("real".into(), sid.clone()));
    let path = format!("/api/sessions/{sid}/settings");
    let recording_generation = app.audio.status()["recording_generation"].as_u64().unwrap();
    dispatch(
        app.clone(),
        &Method::POST,
        "/api/ui/preferences",
        &json!({"ui_language":"en"}),
    )
    .await?;
    {
        let stores = app.stores.lock().unwrap();
        assert_eq!(stores["real"].session(&sid)?["generation"], 0);
        assert_eq!(stores["real"].learner(&lid)?["language"], "zh");
    }
    for invalid in [
        json!({}),
        json!({"reading_level":"child"}),
        json!({"speech_speed":null}),
        json!({"language":"en","unexpected":true}),
    ] {
        assert!(
            dispatch(app.clone(), &Method::POST, &path, &invalid)
                .await
                .is_err()
        );
    }
    dispatch(
        app.clone(),
        &Method::POST,
        &path,
        &json!({"speech_speed":"fast"}),
    )
    .await?;
    assert_eq!(
        app.audio.status()["recording_generation"],
        recording_generation
    );
    {
        let stores = app.stores.lock().unwrap();
        assert_eq!(stores["real"].session(&sid)?["generation"], 0);
        assert_eq!(stores["real"].learner(&lid)?["help_style"], "guided");
    }
    dispatch(
        app.clone(),
        &Method::POST,
        &path,
        &json!({"reading_level":"plain"}),
    )
    .await?;
    // Legacy callers send only the two original fields and must not reset newer ones.
    dispatch(
        app.clone(),
        &Method::POST,
        &path,
        &json!({"language":"en","help_style":"one_step"}),
    )
    .await?;
    {
        let stores = app.stores.lock().unwrap();
        let saved = stores["real"].learner(&lid)?;
        assert_eq!(saved["reading_level"], "plain");
        assert_eq!(saved["speech_speed"], "fast");
        assert_eq!(stores["real"].session(&sid)?["generation"], 2);
        let mut state = stores["real"].session(&sid)?["state"].clone();
        state["session_preferences"] = json!({"help_style":"direct","explicit_request":"Show a full explanation this time"});
        stores["real"].checkpoint(&sid, &state)?;
    }
    assert_eq!(
        app.audio.status()["recording_generation"],
        recording_generation + 2
    );
    // Re-selecting the saved value still explicitly clears the current override.
    dispatch(
        app.clone(),
        &Method::POST,
        &path,
        &json!({"help_style":"one_step"}),
    )
    .await?;
    {
        let stores = app.stores.lock().unwrap();
        let session = stores["real"].session(&sid)?;
        assert_eq!(session["generation"], 3);
        assert_eq!(session["state"]["session_preferences"], json!({}));
    }
    let prefs = app.state()?["ui_preferences"].clone();
    assert_eq!(prefs["ui_language"], "en");
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn recording_stop_requires_session_and_generation_before_touching_audio() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = Workstation::new(dir.path().into(), "fixture-token".into())?;
    let sid = {
        let stores = app.stores.lock().unwrap();
        let store = &stores["real"];
        let learner = store.create_learner("A", "zh", "one_step")?;
        s(
            &store.create_session(s(&learner, "learner_id"))?,
            "session_id",
        )
        .to_owned()
    };
    *app.current.lock().unwrap() = Some(("real".into(), sid.clone()));
    let before = app.audio.status();
    for payload in [
        json!({}),
        json!({"session_id":sid}),
        json!({"session_id":sid,"recording_generation":-1}),
        json!({"session_id":"previous-session","recording_generation":before["recording_generation"]}),
    ] {
        for path in ["/api/audio/record/stop", "/api/audio/record/discard"] {
            ensure!(
                dispatch(app.clone(), &Method::POST, path, &payload)
                    .await
                    .is_err()
            );
        }
        let after = app.audio.status();
        ensure!(after["recording_generation"] == before["recording_generation"]);
        ensure!(after["recording"] == false && after["state"] != "transcribing");
    }
    app.close().await;
    Ok(())
}
#[tokio::test]
async fn failed_delivery_retains_pending_and_retry_commits_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = Workstation::new(dir.path().into(), "fixture-token".into())?;
    let (sid, lid, tid) = {
        let stores = app.stores.lock().unwrap();
        let store = &stores["real"];
        let learner = store.create_learner("A", "zh", "one_step")?;
        let lid = s(&learner, "learner_id").to_owned();
        let session = store.create_session(&lid)?;
        let sid = s(&session, "session_id").to_owned();
        let event = store.event(&lid, &sid, "learner_report", &json!({"text":"停车成功"}))?;
        let tid = store.add_turn(
            &sid,
            "r",
            0,
            "assistant",
            "已记录观察",
            "generated",
            &[event.clone()],
        )?;
        let reply = json!({"task_update_candidates":[{"field":"reported_result","value":"停车成功","source_event_ids":[event]}],"memory_candidates":[{"kind":"reported_progress","content":"停车成功","scope":"current_activity","source_event_ids":[event]}]});
        app.pending.lock().unwrap().insert(
            tid.clone(),
            Pending {
                sid: sid.clone(),
                generation: 0,
                epoch: 0,
                reply,
                _foreground: None,
            },
        );
        store.db.execute_batch("CREATE TEMP TRIGGER fail_memory BEFORE INSERT ON memories BEGIN SELECT RAISE(ABORT,'synthetic storage failure'); END;")?;
        (sid, lid, tid)
    };
    *app.current.lock().unwrap() = Some(("real".into(), sid.clone()));
    ensure!(app.deliver(&sid, &tid).await.is_err());
    ensure!(app.pending.lock().unwrap().contains_key(&tid));
    {
        let stores = app.stores.lock().unwrap();
        let store = &stores["real"];
        let session = store.session(&sid)?;
        ensure!(session["turns"][0]["status"] == "generated");
        ensure!(
            session["state"]["last_delivered_hint"] == ""
                && session["state"]["reported_result"] == ""
        );
        ensure!(store.memories(&lid)?.is_empty());
        store.db.execute_batch("DROP TRIGGER fail_memory;")?;
    }
    app.deliver(&sid, &tid).await?;
    app.deliver(&sid, &tid).await?;
    ensure!(!app.pending.lock().unwrap().contains_key(&tid));
    {
        let stores = app.stores.lock().unwrap();
        let store = &stores["real"];
        let session = store.session(&sid)?;
        ensure!(session["turns"][0]["status"] == "shown");
        ensure!(session["state"]["reported_result"] == "停车成功");
        ensure!(store.memories(&lid)?.len() == 1);
        ensure!(session["state"]["attempts"].as_array().unwrap().len() == 1);
    }
    app.close().await;
    Ok(())
}
#[test]
fn omni_current_frame_is_attached_once_and_never_implicitly() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = Workstation::new(dir.path().into(), "fixture-token".into())?;
    let mut ordinary = json!({"messages":[{"role":"user","content":"hello"}]});
    assert!(attach_omni_frame(&app, &mut ordinary)?.is_none());
    assert!(ordinary.get("include_current_frame").is_none());
    let mut implicit =
        json!({"messages":[{"role":"user","content":"hello"}],"camera_session_id":"epoch"});
    assert!(attach_omni_frame(&app, &mut implicit).is_err());
    let mut frame = json!({"camera_session_id":"submit-epoch","frame_id":7,
        "frame_age_ms":0,"raw_media_saved":false,"tracks":[]});
    assert!(
        app.camera
            .inject_preview_fixture(frame.clone(), vec![0xff, 0xd8, 1, 0xff, 0xd9])
    );
    let mut request = json!({"messages":[{"role":"user","content":"看看这个"}],
        "include_current_frame":true,"camera_session_id":"submit-epoch","frame_id":7});
    let submitted = attach_omni_frame(&app, &mut request)?.unwrap();
    assert_eq!(submitted["frame_id"], 7);
    assert_eq!(submitted["raw_media_saved"], false);
    assert!(submitted.get("jpeg").is_none());
    let parts = request["messages"][0]["content"].as_array().unwrap();
    assert_eq!(parts.len(), 2);
    assert!(
        parts[1]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/jpeg;base64,")
    );
    for key in ["include_current_frame", "camera_session_id", "frame_id"] {
        assert!(request.get(key).is_none());
    }
    let mut second_image = request.clone();
    second_image["include_current_frame"] = json!(true);
    second_image["camera_session_id"] = json!("submit-epoch");
    second_image["frame_id"] = json!(7);
    assert!(attach_omni_frame(&app, &mut second_image).is_err());
    frame["frame_id"] = json!(8);
    assert!(
        app.camera
            .inject_preview_fixture(frame, vec![0xff, 0xd8, 2, 0xff, 0xd9])
    );
    let mut stale = json!({"messages":[{"role":"user","content":"看看这个"}],
        "include_current_frame":true,"camera_session_id":"submit-epoch","frame_id":7});
    assert!(attach_omni_frame(&app, &mut stale).is_err());
    app.camera.close();
    Ok(())
}

#[tokio::test]
async fn parent_digest_is_minimal_verbatim_and_profile_scoped() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = Workstation::new(dir.path().into(), "fixture-token".into())?;
    let (sid, other_sid) = {
        let stores = app.stores.lock().unwrap();
        let store = &stores["real"];
        let learner = store.create_learner("小林", "zh", "guided")?;
        let lid = s(&learner, "learner_id").to_owned();
        let session = store.create_session(&lid)?;
        let sid = s(&session, "session_id").to_owned();
        let other = store.create_learner("另一个孩子", "zh", "guided")?;
        let other_sid = s(
            &store.create_session(s(&other, "learner_id"))?,
            "session_id",
        )
        .to_owned();
        store.add_turn(
            &sid,
            "request",
            0,
            "user",
            "我想搭一座桥。",
            "received",
            &[],
        )?;
        store.add_turn(
            &sid,
            "request",
            0,
            "assistant",
            "先观察哪里需要支撑。",
            "shown",
            &[],
        )?;
        store.add_turn(
            &other_sid,
            "request",
            0,
            "user",
            "这是另一个孩子的原话。",
            "received",
            &[],
        )?;
        for (memory_id, kind, scope, content) in [
            (
                "preference-1",
                "help_preference",
                "cross_session_explicit",
                "以后先给一个生活例子",
            ),
            (
                "technical-1",
                "reported_progress",
                "current_session",
                "模拟小车的内部技术报告",
            ),
        ] {
            store.db.execute(
                "INSERT INTO memories(memory_id,learner_id,activity_scope,kind,content,source_event_ids,source_type,scope,created_at,updated_at,status,supersedes,epoch) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
                rusqlite::params![memory_id,lid,"modular_rover",kind,content,"[]","learner_statement",scope,"now","now","active","[]",0],
            )?;
        }
        let mut state = session["state"].clone();
        state["goal"] = json!("让模拟小车在墙前停下并亮绿灯");
        store.checkpoint(&sid, &state)?;
        (sid, other_sid)
    };
    *app.current.lock().unwrap() = Some(("real".into(), sid.clone()));
    let digest = dispatch(app.clone(), &Method::GET, "/api/parent/digest", &json!({})).await?;
    assert_eq!(
        digest
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>(),
        [
            "activity_finished",
            "activity_title",
            "child_name",
            "companion_preferences",
            "has_records",
            "memory_count",
            "recent_child_words",
            "schema_version"
        ]
        .into_iter()
        .collect()
    );
    assert_eq!(digest["child_name"], "小林");
    assert_eq!(digest["activity_title"], "陪伴时光");
    assert!(!digest.to_string().contains("模拟小车"));
    assert!(!digest.to_string().contains("内部技术报告"));
    assert_eq!(digest["recent_child_words"], json!(["我想搭一座桥。"]));
    assert_eq!(
        digest["companion_preferences"],
        json!(["以后先给一个生活例子"])
    );
    assert_eq!(digest["memory_count"], 2);
    assert_eq!(digest["activity_finished"], false);
    assert_eq!(digest["has_records"], true);
    assert!(!digest.to_string().contains("另一个孩子"));
    assert!(!digest.to_string().contains("先观察哪里"));
    let state = app.state()?;
    assert_eq!(state["parent_digest"], digest);
    *app.current.lock().unwrap() = Some(("real".into(), other_sid));
    let other = dispatch(app.clone(), &Method::GET, "/api/parent/digest", &json!({})).await?;
    assert_eq!(
        other["recent_child_words"],
        json!(["这是另一个孩子的原话。"])
    );
    assert!(!other.to_string().contains("我想搭一座桥"));
    app.close().await;
    Ok(())
}

#[test]
fn origin_is_exact() {
    let mut h = HeaderMap::new();
    h.insert("host", "127.0.0.1:8765".parse().unwrap());
    assert!(same_origin(&h));
    h.insert("origin", "https://evil.example".parse().unwrap());
    assert!(!same_origin(&h));
}
#[test]
fn cookie_constant_match() {
    let mut h = HeaderMap::new();
    h.insert("cookie", "x=1; ai_tutor_local=abc".parse().unwrap());
    assert!(authenticated(&h, "abc"));
    assert!(!authenticated(&h, "abd"));
}
#[test]
fn command_fields_forbidden() {
    assert!(allowed_keys(&json!({"text":"hi","shell":"oops"}), &["text"]).is_err());
}
#[tokio::test]
async fn stop_invalidates_enable_already_waiting_for_camera_lock() {
    use tower::ServiceExt;
    let dir = tempfile::tempdir().unwrap();
    let app = Workstation::new(dir.path().into(), "fixture-token".into()).unwrap();
    let held = app.camera_control.lock().await;
    let request = Request::builder().method("POST").uri("/api/ptz/enable")
        .header("host", "127.0.0.1:8765")
        .header("cookie", "ai_tutor_local=fixture-token")
        .header("content-type", "application/json")
        .body(Body::from(json!({"mode":"external_yolo","camera_session_id":"fixture-epoch","track_key":"fixture-track","target_generation":0}).to_string())).unwrap();
    let future = router(app.clone()).oneshot(request);
    tokio::pin!(future);
    assert!(futures_util::poll!(future.as_mut()).is_pending());
    app.ptz.stop();
    drop(held);
    let response = future.await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&body).contains("启用请求已经过期"));
    app.close().await;
}
#[tokio::test]
async fn shutdown_invalidates_motion_before_waiting_for_teaching_lock() {
    let dir = tempfile::tempdir().unwrap();
    let app = Workstation::new(dir.path().into(), "fixture-token".into()).unwrap();
    let held = app.control.lock().await;
    let before = app.ptz.intent_generation();
    let capture_before = app.audio.status()["recording_generation"].as_u64().unwrap();
    let speech_before = app.audio.speech_epoch();
    let future = app.close();
    tokio::pin!(future);
    assert!(futures_util::poll!(future.as_mut()).is_pending());
    assert!(app.shutting_down.load(Ordering::SeqCst));
    assert!(app.ptz.intent_generation() > before);
    // No capture is started by this fixture. The generation is invalidated
    // synchronously even while shutdown cannot obtain the teaching lock.
    assert!(app.audio.status()["recording_generation"].as_u64().unwrap() > capture_before);
    assert!(app.audio.speech_epoch() > speech_before);
    assert_eq!(app.audio.status()["recording"], false);
    drop(held);
    future.await;
    assert!(app.ptz.enable_external().await.is_err());
}
