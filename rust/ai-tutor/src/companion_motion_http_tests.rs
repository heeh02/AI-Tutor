//! Cross-language tests enter through the authenticated production router.
use super::*;

async fn post(app: &Arc<Workstation>, path: &str, data: Value) -> Result<Value> {
    use tower::ServiceExt;
    let request = Request::builder()
        .method(Method::POST)
        .uri(path)
        .header("host", "127.0.0.1:8000")
        .header("cookie", "ai_tutor_local=synthetic-motion-token")
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&data)?))?;
    let response = router(app.clone()).oneshot(request).await?;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024).await?;
    let reply: Value = serde_json::from_slice(&bytes)?;
    ensure!(status.is_success(), "{path} returned {status}: {reply}");
    Ok(reply)
}

#[tokio::test]
async fn measured_virtual_elbow_survives_authenticated_http_json_exactly() -> Result<()> {
    let (_dir, app, _, _) = fixture()?;
    let identity = app.companion_motion_identity()?.as_value();
    let version = "companion_motion_c1_v2";
    let registration = post(&app, "/api/companion/renderer/register", json!({
        "contract_version":version,"expected_identity":identity,"renderer_instance_id":"float-check",
        "rig":{"rig_id":"xiaoyu_lite","rig_version":"upper_limb_v1","named_actions":[],
               "keyframes":{"kind":"single_arm_v1","sides":["right"]}}
    })).await?;
    // JavaScript converts the resting elbow's actual 0.035 radians to degrees
    // and sends this shortest decimal string. The guard checks its exact echo.
    let bend = 2.0053522829578814_f64;
    let sample = post(&app, "/api/companion/renderer/observe", json!({
        "contract_version":version,"expected_identity":identity,"renderer":registration["renderer"],
        "observation_seq":1,"position":[0,0,0],"yaw_deg":0,
        "joint_pose":{"ownership_epoch":1,"joints":{"elbow_right":{"owner":"motion","axes":{"bend":bend}}}}
    })).await?;
    assert_eq!(
        sample["observation"]["joint_pose"]["joints"]["elbow_right"]["axes"]["bend"]
            .as_f64()
            .unwrap()
            .to_bits(),
        bend.to_bits()
    );
    app.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires Node, Playwright and a WebGL2-capable Chromium"]
async fn authenticated_http_c1_webgl_renderer() -> Result<()> {
    let (dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let model = tokio::spawn(async move {
        while let Some(call) = calls.recv().await {
            let prompt: Value = serde_json::from_str(&call.user).unwrap();
            let id = &prompt["request_id"];
            let mut candidate = json!({"protocol_version":1,"plan_id":id,"duration_ms":1200,
                "root_motion":{"kind":"stay"},"action":null,"keyframes":[]});
            match prompt["instruction"].as_str().unwrap() {
                action @ ("wave" | "nod") => candidate["action"] = json!(action),
                side @ ("left" | "right") => {
                    let shoulder = format!("shoulder_{side}");
                    let elbow = format!("elbow_{side}");
                    candidate["keyframes"] = json!([
                        {"at_ms":400,"joints":{(shoulder.as_str()):{"lift":26.0},(elbow.as_str()):{"bend":16.0}}},
                        {"at_ms":1100,"joints":{(shoulder):{"lift":10.0},(elbow):{"bend":5.0}}}
                    ]);
                }
                other => panic!("unexpected synthetic motion instruction {other}"),
            }
            assert_eq!(call.provider, "qwen_omni");
            call.response.send(Ok(candidate.to_string())).unwrap();
        }
    });
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let url = format!("http://{}", listener.local_addr()?);
    let routes = router(app.clone());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await });
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../frontend/tests/companion-c1-http.browser.mjs");
    let child = tokio::process::Command::new("node")
        .arg(script)
        .arg(url)
        .arg(dir.path().join("frontend/dist"))
        .kill_on_drop(true)
        .status();
    let status = tokio::time::timeout(Duration::from_secs(90), child).await?;
    server.abort();
    model.abort();
    app.close().await;
    ensure!(status?.success(), "C1 browser integration failed");
    Ok(())
}
