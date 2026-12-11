//! Run on a checkout with the supplied PM patch applied. This enters the ordinary
//! authenticated router, not the proposed-handler router used by the portable suite.
use super::*;

async fn post(app: &Arc<Workstation>, route: &str, body: &Value) -> Result<Value> {
    use tower::ServiceExt;
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/companion/{route}"))
        .header("host", "127.0.0.1:8000")
        .header("cookie", "ai_tutor_local=synthetic-motion-token")
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(body)?))?;
    let reply = router(app.clone()).oneshot(request).await?;
    let status = reply.status();
    let bytes = axum::body::to_bytes(reply.into_body(), 64 * 1024).await?;
    let result: Value = serde_json::from_slice(&bytes)?;
    ensure!(status.is_success(), "PM wiring {route}: {status} {result}");
    Ok(result)
}

#[tokio::test]
#[ignore = "apply tests/support/patches/A_V12_PM_SEQUENCE_WIRING.patch on an isolated checkout"]
async fn v12_pm_patch_routes_plan_claim_receipt_and_status_through_workstation() -> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let identity = app.companion_motion_identity()?.as_value();
    let registration = post(&app, "renderer/register", &json!({
        "contract_version":MOTION_CONTRACT_V2,"expected_identity":identity,"renderer_instance_id":"pm-sequence",
        "rig":{"rig_id":"xiaoyu_lite","rig_version":"named_actions_v1","named_actions":["nod","wave"]}
    })).await?;
    let envelope = json!({"sequence_version":"companion_motion_sequence_v1","contract_version":MOTION_CONTRACT_V2,
        "expected_identity":identity,"renderer":registration["renderer"],"sequence_id":"pm-two-segments"});
    let mut plan = envelope.clone();
    plan["nodes"] = json!([{"instruction":"nod","intent":{"named":"nod"}},{"instruction":"wave","intent":{"named":"wave"}}]);
    let planning = post(&app, "motion/sequence/plan", &plan);
    let model = async {
        for action in ["nod", "wave"] {
            let call = calls
                .recv()
                .await
                .ok_or_else(|| anyhow!("missing model call"))?;
            let prompt: Value = serde_json::from_str(&call.user)?;
            ensure!(call.provider == "qwen_omni" && prompt["instruction"] == action);
            call.response
                .send(Ok(
                    json!({"protocol_version":1,"plan_id":prompt["request_id"],
                "duration_ms":100,"action":action,"root_motion":{"kind":"stay"},"keyframes":[]})
                    .to_string(),
                ))
                .map_err(|_| anyhow!("lost synthetic model receiver"))?;
        }
        Ok::<_, anyhow::Error>(())
    };
    let (ready, scripted) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(planning, model)
    })
    .await?;
    scripted?;
    ensure!(ready?["status"] == "awaiting_observation");
    for index in 0..2 {
        post(&app, "renderer/observe", &json!({"contract_version":MOTION_CONTRACT_V2,"expected_identity":identity,
            "renderer":registration["renderer"],"observation_seq":index+1,"position":[0,0,0],"yaw_deg":0})).await?;
        let mut claim = envelope.clone();
        claim["segment_index"] = json!(index);
        let grant = post(&app, "motion/sequence/claim", &claim).await?;
        let retry = post(&app, "motion/sequence/claim", &claim).await?;
        assert_eq!(
            grant["segment"]["execution_id"],
            retry["segment"]["execution_id"]
        );
        for (seq, status) in [(1, "started"), (2, "completed")] {
            post(
                &app,
                "motion/receipt",
                &json!({"contract_version":MOTION_CONTRACT_V2,"expected_identity":identity,
                "renderer":registration["renderer"],"execution_id":grant["segment"]["execution_id"],
                "receipt_seq":seq,"status":status}),
            )
            .await?;
        }
        let current = post(&app, "motion/sequence/status", &envelope).await?;
        assert_eq!(current["completed_prefix"], index + 1);
        assert_eq!(
            current["status"],
            if index == 1 {
                "completed"
            } else {
                "awaiting_observation"
            }
        );
    }
    let mut stop = envelope.clone();
    stop["reason"] = json!("explicit_cancel");
    assert_eq!(
        post(&app, "motion/sequence/cancel", &stop).await?["status"],
        "completed"
    );
    assert!(calls.try_recv().is_err());
    app.close().await;
    Ok(())
}
