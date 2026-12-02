//! Workstation integration with synthetic learners and a scripted model transport.
//! These tests never invoke a model or open a device.
use super::*;

fn fixture() -> Result<(tempfile::TempDir, Arc<Workstation>, String, String)> {
    let dir = tempfile::tempdir()?;
    let app = Workstation::new(dir.path().into(), "synthetic-motion-token".into())?;
    let (lid, sid) = {
        let stores = app.stores.lock().unwrap();
        let learner = stores["simulator"].create_learner("Synthetic motion", "zh", "guided")?;
        let lid = s(&learner, "learner_id").to_owned();
        let session = stores["simulator"].create_session(&lid)?;
        (lid, s(&session, "session_id").to_owned())
    };
    *app.current.lock().unwrap() = Some(("simulator".into(), sid.clone()));
    Ok((dir, app, lid, sid))
}

macro_rules! transport {
    ($app:expr) => {
        Arc::get_mut(&mut Arc::get_mut(&mut $app).unwrap().provider)
            .unwrap()
            .scripted_motion_for_test()
    };
}

fn valid(id: &str) -> String {
    json!({"protocol_version":1,"plan_id":id,"duration_ms":800,
        "action":"wave","root_motion":{"kind":"stay"},"keyframes":[]})
    .to_string()
}

#[test]
fn motion_api_requires_typed_bounded_requests_and_explicit_remote_permission() -> Result<()> {
    let body = json!({"learner_id":"synthetic","instruction":" wave "});
    let parsed = PlanRequest::parse(&body)?;
    assert!(!parsed.allow_remote_fallback);
    assert_eq!(parsed.instruction, "wave");
    assert!(parsed.request_id.starts_with("motion"));
    for (key, value) in [
        ("allow_remote_fallback", json!("true")),
        ("allow_remote_fallback", json!(1)),
        ("allow_remote_fallback", Value::Null),
        ("request_id", json!("")),
        ("request_id", json!(12)),
        ("request_id", json!("x".repeat(97))),
        ("request_id", json!("bad/id")),
        ("instruction", json!(" \n\t ")),
        ("instruction", json!("字".repeat(301))),
        ("learner_id", json!("")),
        ("device", json!("ptz")),
    ] {
        let mut invalid = body.clone();
        invalid[key] = value;
        assert!(PlanRequest::parse(&invalid).is_err(), "accepted {key}");
    }
    assert!(PlanRequest::parse(&json!([])).is_err());
    Ok(())
}

#[tokio::test]
async fn planned_response_binds_live_identity_world_and_never_writes_learning_state() -> Result<()>
{
    let (_dir, mut app, lid, sid) = fixture()?;
    let mut requests = transport!(app);
    let before = app.stores.lock().unwrap()["simulator"].session(&sid)?;
    let body = json!({"request_id":"api-wave","learner_id":lid,"instruction":"挥手"});
    let (result, prompt) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(
            dispatch(
                app.clone(),
                &Method::POST,
                "/api/companion/motion/plan",
                &body
            ),
            async {
                let call = requests.recv().await.expect("scripted model call");
                assert_eq!(call.provider, "qwen_omni");
                let prompt: Value = serde_json::from_str(&call.user).unwrap();
                call.response.send(Ok(valid("api-wave"))).unwrap();
                prompt
            }
        )
    })
    .await?;
    let response = result?;
    assert_eq!(response["identity"], prompt["identity"]);
    assert_eq!(
        response["context_snapshot_id"],
        prompt["context_snapshot_id"]
    );
    assert_eq!(
        response["world_revision"],
        prompt["context"]["world"]["world_revision"]
    );
    assert_eq!(
        response["rig_version"],
        prompt["context"]["world"]["rig_version"]
    );
    assert_eq!(response["identity"]["namespace"], "simulator");
    assert_eq!(response["execution"]["status"], "planned_only");
    assert_eq!(response["execution"]["executed"], false);
    assert_eq!(response["execution"]["requires_renderer_binding"], true);
    assert_eq!(response["execution"]["actuator_execution"], false);
    assert_eq!(
        app.stores.lock().unwrap()["simulator"].session(&sid)?,
        before
    );
    assert_eq!(app.camera.status()["state"], "closed");
    assert_eq!(app.audio.status()["recording"], false);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn api_fallback_is_opt_in_and_keeps_the_exact_projected_prompt() -> Result<()> {
    let (_dir, mut app, lid, _sid) = fixture()?;
    let mut requests = transport!(app);
    for allow in [false, true] {
        let body = json!({"request_id":"fallback","learner_id":lid,"instruction":"挥手",
            "allow_remote_fallback":allow});
        let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(
                dispatch(
                    app.clone(),
                    &Method::POST,
                    "/api/companion/motion/plan",
                    &body
                ),
                async {
                    let local = requests.recv().await.expect("local call");
                    let prompt = local.user;
                    local
                        .response
                        .send(Err(anyhow!("PRIVATE_TRANSPORT_DETAIL")))
                        .unwrap();
                    if allow {
                        let remote = requests.recv().await.expect("permitted fallback");
                        assert_eq!(remote.provider, "deepseek_flash");
                        assert_eq!(remote.user, prompt);
                        remote.response.send(Ok(valid("fallback"))).unwrap();
                    }
                }
            )
        })
        .await?;
        if allow {
            assert_eq!(result?["provider"], "deepseek_flash");
        } else {
            let error = result.unwrap_err().to_string();
            assert!(!error.contains("PRIVATE_TRANSPORT_DETAIL"));
        }
        assert!(requests.try_recv().is_err());
    }
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn generation_change_rejects_late_success_even_without_provider_cancellation() -> Result<()> {
    let (_dir, mut app, lid, sid) = fixture()?;
    let mut requests = transport!(app);
    let body = json!({"request_id":"late","learner_id":lid,"instruction":"挥手"});
    let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(
            dispatch(
                app.clone(),
                &Method::POST,
                "/api/companion/motion/plan",
                &body
            ),
            async {
                let call = requests.recv().await.expect("local call");
                {
                    let _guard = app.control.lock().await;
                    app.stores.lock().unwrap()["simulator"]
                        .bump(&sid, "idle")
                        .unwrap();
                }
                call.response.send(Ok(valid("late"))).unwrap();
            }
        )
    })
    .await?;
    assert_eq!(
        result.unwrap_err().to_string(),
        "motion_result_stale_identity"
    );
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn explicit_motion_cancel_rejects_late_result_without_remote_fallback() -> Result<()> {
    let (_dir, mut app, lid, _sid) = fixture()?;
    let mut requests = transport!(app);
    let body = json!({"request_id":"cancel","learner_id":lid,"instruction":"挥手",
        "allow_remote_fallback":true});
    let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(
            dispatch(
                app.clone(),
                &Method::POST,
                "/api/companion/motion/plan",
                &body
            ),
            async {
                let call = requests.recv().await.expect("local call");
                let unrelated = dispatch(
                    app.clone(),
                    &Method::POST,
                    "/api/omni/cancel",
                    &json!({"request_id":"cancel"}),
                )
                .await
                .unwrap();
                assert_eq!(unrelated["cancelled"], false);
                let cancelled = dispatch(
                    app.clone(),
                    &Method::POST,
                    "/api/companion/motion/cancel",
                    &json!({"request_id":"cancel"}),
                )
                .await
                .unwrap();
                assert_eq!(cancelled["cancelled"], true);
                // Either already dropped or delivered to a cancellation-marked request.
                let _ = call.response.send(Ok(valid("cancel")));
            }
        )
    })
    .await?;
    assert_eq!(result.unwrap_err().to_string(), "foreground_cancelled");
    assert!(requests.try_recv().is_err());
    let missing = dispatch(
        app.clone(),
        &Method::POST,
        "/api/companion/motion/cancel",
        &json!({"request_id":"missing"}),
    )
    .await?;
    assert_eq!(missing["cancelled"], false);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn profile_switch_cancels_registered_motion_without_waiting_for_the_model() -> Result<()> {
    let (_dir, mut app, lid, _sid) = fixture()?;
    let mut requests = transport!(app);
    let other = app.stores.lock().unwrap()["simulator"].create_learner(
        "Other synthetic learner",
        "en",
        "guided",
    )?;
    let other_id = s(&other, "learner_id");
    let body = json!({"request_id":"switch","learner_id":lid,"instruction":"挥手",
        "allow_remote_fallback":true});
    let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(
            dispatch(
                app.clone(),
                &Method::POST,
                "/api/companion/motion/plan",
                &body
            ),
            async {
                let call = requests.recv().await.expect("local call");
                dispatch(
                    app.clone(),
                    &Method::POST,
                    "/api/sessions",
                    &json!({"learner_id":other_id,"resume":false}),
                )
                .await
                .unwrap();
                let _ = call.response.send(Ok(valid("switch")));
            }
        )
    })
    .await?;
    assert_eq!(result.unwrap_err().to_string(), "foreground_cancelled");
    assert!(requests.try_recv().is_err());
    assert_eq!(app.companion_motion_identity()?.learner_id(), other_id);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn world_change_rejects_a_late_plan_without_opening_a_camera() -> Result<()> {
    let (_dir, mut app, lid, _sid) = fixture()?;
    let mut requests = transport!(app);
    let body = json!({"request_id":"world-change","learner_id":lid,"instruction":"挥手"});
    let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(app.plan_companion_motion(&body), async {
            let call = requests.recv().await.expect("local call");
            assert!(app.camera.inject_preview_fixture(
                json!({
                    "camera_session_id":"synthetic-capture", "frame_id":1,
                    "frame_age_ms":0, "tracks":[], "association_ambiguous":false
                }),
                vec![]
            ));
            call.response.send(Ok(valid("world-change"))).unwrap();
        })
    })
    .await?;
    assert_eq!(result.unwrap_err().to_string(), "motion_result_stale_world");
    assert!(requests.try_recv().is_err());
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn saved_preference_cancels_old_context_before_remote_fallback() -> Result<()> {
    let (_dir, mut app, lid, sid) = fixture()?;
    let mut requests = transport!(app);
    let body = json!({"request_id":"old-preference","learner_id":lid,"instruction":"挥手",
        "allow_remote_fallback":true});
    let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(app.plan_companion_motion(&body), async {
            let call = requests.recv().await.expect("local call");
            let saved = dispatch(
                app.clone(),
                &Method::POST,
                &format!("/api/learners/{lid}/sessions/{sid}/help-preference"),
                &json!({"content":"以后请先问一个问题","request_id":"new-preference",
                    "expected_epoch":0,"expected_generation":0}),
            )
            .await
            .unwrap();
            assert_eq!(saved["learner_epoch"], 1);
            let _ = call.response.send(Err(anyhow!("old local call failed")));
        })
    })
    .await?;
    assert_eq!(result.unwrap_err().to_string(), "foreground_cancelled");
    assert!(requests.try_recv().is_err());
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn shutdown_cancels_planning_before_http_drain_and_rejects_new_admission() -> Result<()> {
    use std::{
        future::{Future, poll_fn},
        task::Poll,
    };
    let (_dir, mut app, lid, _sid) = fixture()?;
    let mut requests = transport!(app);
    let body = json!({"request_id":"shutdown","learner_id":lid,"instruction":"挥手",
        "allow_remote_fallback":true});
    let mut operation = Box::pin(app.plan_companion_motion(&body));
    let call = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::select! {
            call = requests.recv() => call.expect("local call"),
            result = &mut operation => panic!("finished before response: {result:?}"),
        }
    })
    .await?;
    let control = app.control.lock().await;
    let mut shutdown = Box::pin(app.begin_shutdown());
    poll_fn(|cx| match shutdown.as_mut().poll(cx) {
        Poll::Pending => Poll::Ready(()),
        Poll::Ready(()) => panic!("shutdown should be waiting for control"),
    })
    .await;
    // An occupied control lock must not keep the model or fallback alive.
    let result = tokio::time::timeout(Duration::from_secs(2), operation).await?;
    assert_eq!(result.unwrap_err().to_string(), "foreground_cancelled");
    assert!(call.response.is_closed());
    drop(control);
    shutdown.await;
    assert!(app.plan_companion_motion(&body).await.is_err());
    assert!(requests.try_recv().is_err());
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn completed_receipt_does_not_block_owned_cleanup_while_control_is_held() -> Result<()> {
    use std::{
        future::{Future, poll_fn},
        task::Poll,
    };
    let (_dir, mut app, lid, _sid) = fixture()?;
    let mut requests = transport!(app);
    let body = json!({"request_id":"delivery-window","learner_id":lid,"instruction":"挥手"});
    let mut operation = Box::pin(app.plan_companion_motion(&body));
    let call = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::select! {
            call = requests.recv() => call.expect("local call"),
            result = &mut operation => panic!("finished before response: {result:?}"),
        }
    })
    .await?;
    let control = app.control.lock().await;
    call.response.send(Ok(valid("delivery-window"))).unwrap();
    // Poll exactly through the ready model response to the blocked final lock,
    // without sleeps or depending on scheduling of a second task.
    poll_fn(|cx| match operation.as_mut().poll(cx) {
        Poll::Pending => Poll::Ready(()),
        Poll::Ready(result) => panic!("delivery escaped control: {result:?}"),
    })
    .await;
    let (result, cleanup) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(operation, app.provider.cleanup_owned(&lid))
    })
    .await?;
    cleanup?;
    assert_eq!(result.unwrap_err().to_string(), "foreground_cancelled");
    assert!(
        !app.provider
            .active_foreground_for_diagnostic("delivery-window", &lid)
    );
    drop(control);
    app.close().await;
    Ok(())
}

#[path = "companion_motion_execution_tests.rs"]
mod execution_tests;

#[path = "companion_motion_extended_tests.rs"]
mod extended_tests;

#[path = "companion_motion_http_tests.rs"]
mod http_tests;

#[tokio::test]
#[ignore = "requires built tutor-ui, Node and a WebGL2-capable Chromium"]
async fn product_voice_wave_reaches_the_core_and_the_visible_renderer() -> Result<()> {
    let (dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dist = std::env::var_os("AI_TUTOR_TEST_WEB_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo.join("frontend/dist"));
    ensure!(
        dist.join("assets/tutor_ui_bg.wasm").is_file(),
        "built tutor-ui required"
    );
    let local = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let origin = format!("http://{}", local.local_addr()?);
    let routes = router(app.clone());
    let server = tokio::spawn(async move { axum::serve(local, routes).await });
    let mut cmd = tokio::process::Command::new("node");
    cmd.arg(repo.join("frontend/tests/companion-product-wave.browser.mjs"))
        .arg(origin)
        .arg(dist)
        .arg(dir.path().join("frontend/dist"))
        .kill_on_drop(true);
    let model = async {
        let call = calls
            .recv()
            .await
            .ok_or_else(|| anyhow!("missing model call"))?;
        let prompt: Value = serde_json::from_str(&call.user)?;
        ensure!(call.provider == "qwen_omni");
        ensure!(
            prompt["instruction"]
                == "Plan a virtual wave while staying in place for 1200 milliseconds."
        );
        let plan = json!({"protocol_version":1,"plan_id":prompt["request_id"],"duration_ms":1200,
            "action":"wave","root_motion":{"kind":"stay"},"keyframes":[]});
        call.response
            .send(Ok(plan.to_string()))
            .map_err(|_| anyhow!("model result dropped"))?;
        Ok::<_, anyhow::Error>(())
    };
    let browser = async {
        ensure!(cmd.status().await?.success(), "product wave browser failed");
        Ok(())
    };
    let result = tokio::time::timeout(Duration::from_secs(60), async {
        tokio::try_join!(model, browser)
    })
    .await;
    server.abort();
    app.close().await;
    result??;
    Ok(())
}
#[path = "companion_motion_v12_tests.rs"]
mod v12_tests;

#[path = "companion_motion_priority_tests.rs"]
mod priority_tests;

#[path = "companion_motion_pm_wiring_tests.rs"]
mod pm_wiring_tests;

#[path = "companion_scene_api_tests.rs"]
mod scene_api_tests;

#[tokio::test]
#[ignore = "requires a built product UI, Node and WebGL2 Chromium"]
async fn product_scene_activity_reaches_core_from_yew() -> Result<()> {
    let (dir, app, _, sid) = fixture()?;
    let before = app.stores.lock().unwrap()["simulator"].session(&sid)?;
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dist = std::env::var_os("AI_TUTOR_TEST_WEB_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo.join("frontend/dist"));
    ensure!(dist.join("assets/tutor_ui_bg.wasm").is_file(), "built product UI required");
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let routes = router(app.clone());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await });
    let mut cmd = tokio::process::Command::new("node");
    cmd.arg(repo.join("frontend/tests/companion-scene-product.browser.mjs"))
        .arg(origin).arg(dist).arg(dir.path().join("frontend/dist")).kill_on_drop(true);
    let result = tokio::time::timeout(Duration::from_secs(180), cmd.status()).await;
    server.abort();
    assert_eq!(app.stores.lock().unwrap()["simulator"].session(&sid)?, before);
    assert_eq!(app.camera.status()["state"], "closed");
    assert_eq!(app.audio.status()["recording"], false);
    app.close().await;
    ensure!(result??.success(), "product scene browser failed");
    Ok(())
}
