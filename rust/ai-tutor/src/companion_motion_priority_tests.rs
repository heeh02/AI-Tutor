//! The Workstation, C1 handlers and learner store are real. Only the native
//! recording owner and model transport are replaced with deterministic channels.
use super::*;
use crate::{audio::recording_test::TestRecordingOwner, companion::MOTION_SEQUENCE_VERSION};
use std::{
    future::{Future, poll_fn},
    task::Poll,
};

async fn drive_audio<F: Future>(owner: &mut TestRecordingOwner, future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    tokio::time::timeout(
        Duration::from_secs(3),
        poll_fn(|cx| {
            if let Poll::Ready(result) = future.as_mut().poll(cx) {
                return Poll::Ready(result);
            }
            owner.pump();
            cx.waker().wake_by_ref();
            Poll::Pending
        }),
    )
    .await
    .expect("synthetic audio owner responds to capture and shutdown")
}

fn with_fields(envelope: &Value, fields: Value) -> Value {
    let mut result = envelope.clone();
    result
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    result
}

fn recording_blocks(result: Result<Value>) {
    assert_eq!(
        result
            .expect_err("recording must own the foreground")
            .to_string(),
        "motion_recording_active"
    );
}

#[tokio::test]
async fn v12_bound_motion_yields_to_recording_and_a_fresh_intent_can_run_after_discard()
-> Result<()> {
    let (dir, mut app, lid, sid) = fixture()?;
    app.audio.close().await;
    let (audio, mut owner) = AudioService::recording_test_channel(dir.path().into());
    Arc::get_mut(&mut app).unwrap().audio = Arc::new(audio);
    let mut calls = transport!(app);

    let before = app.companion_motion_identity()?.as_value();
    let start = json!({"session_id":sid,"expected_generation":before["generation"]});
    let capture = drive_audio(&mut owner, app.start_bound_recording(&start)).await?;
    assert_eq!(owner.starts, 1);
    assert_eq!(app.audio.status()["recording"], true);
    let ticket = json!({"session_id":sid,"session_generation":capture["session_generation"],
        "language":capture["language"],"recording_generation":capture["recording_generation"]});

    // Registration is fresh and matches the bumped recording generation, so an
    // old-identity rejection could not accidentally make these assertions pass.
    let identity = app.companion_motion_identity()?.as_value();
    assert_ne!(before["generation"], identity["generation"]);
    assert_eq!(identity["generation"], ticket["session_generation"]);
    let mounted=app.register_companion_renderer(&app.motion_execution,&json!({
        "contract_version":MOTION_CONTRACT_V2,"expected_identity":identity,
        "renderer_instance_id":"capture-priority-renderer",
        "rig":{"rig_id":"xiaoyu_lite","rig_version":"named_actions_v1","named_actions":["nod","wave"]}
    })).await?;
    let page = json!({"contract_version":MOTION_CONTRACT_V2,"expected_identity":identity,"renderer":mounted["renderer"]});
    let observation = with_fields(
        &page,
        json!({"observation_seq":1,"position":[0,0,0.5],"yaw_deg":0}),
    );
    let observed = app
        .observe_companion_renderer(&app.motion_execution, &observation)
        .await?;
    assert_eq!(observed["observation"]["observation_seq"], 1);
    let stop = with_fields(
        &page,
        json!({"request_id":"stop-while-recording","reason":"explicit_cancel"}),
    );
    assert_eq!(
        app.cancel_companion_execution(&app.motion_execution, &stop)
            .await?["status"],
        "retired"
    );
    let read = with_fields(&page, json!({"request_id":"stop-while-recording"}));
    assert_eq!(
        app.companion_execution_status(&app.motion_execution, &read)
            .await?["reason"],
        "explicit_cancel"
    );

    let plan = with_fields(
        &page,
        json!({"request_id":"blocked-while-recording","learner_id":lid,
        "instruction":"挥手","selection":{"schema_version":"motion_intent_v1","intent":{"named":"wave"}}}),
    );
    let claim = with_fields(&page, json!({"request_id":"blocked-while-recording"}));
    let group = with_fields(
        &page,
        json!({"sequence_version":MOTION_SEQUENCE_VERSION,"sequence_id":"recording-group"}),
    );
    let group_plan = with_fields(
        &group,
        json!({"nodes":[
            {"instruction":"点头","intent":{"named":"nod"}},
            {"instruction":"挥手","intent":{"named":"wave"}}
        ]}),
    );
    let group_claim = with_fields(&group, json!({"segment_index":0}));
    let groups = Mutex::new(MotionSequenceRegistry::default());
    tokio::time::timeout(Duration::from_secs(3),async {
        tokio::select! {
            () = async {
                recording_blocks(app.plan_companion_motion_with_execution(&app.motion_execution,&plan).await);
                recording_blocks(app.claim_companion_motion(&app.motion_execution,&claim).await);
                recording_blocks(app.plan_companion_sequence(&app.motion_execution,&groups,&group_plan).await);
                recording_blocks(app.claim_companion_sequence(&app.motion_execution,&groups,&group_claim).await);
            } => {},
            _ = calls.recv() => panic!("blocked bound intent reached the model transport"),
        }
    }).await?;
    assert!(calls.try_recv().is_err());
    assert!(
        app.motion_execution
            .lock()
            .unwrap()
            .pending_plans()
            .is_empty()
    );

    // Existing unbound planning cannot acquire a renderer lease even when its
    // model is allowed to answer while a recording is active.
    let legacy = json!({"request_id":"planning-only-during-recording","learner_id":lid,"instruction":"挥手"});
    let (legacy, ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(
            app.plan_companion_motion_with_execution(&app.motion_execution, &legacy),
            async {
                let call = calls.recv().await.expect("legacy planning call");
                call.response
                    .send(Ok(valid("planning-only-during-recording")))
                    .unwrap();
            }
        )
    })
    .await?;
    let legacy = legacy?;
    assert_eq!(legacy["execution"]["status"], "planned_only");
    assert_eq!(legacy["execution"]["executed"], false);
    assert_eq!(app.audio.status()["recording"], true);

    drive_audio(&mut owner, app.discard_bound_recording(&ticket)).await?;
    owner.pump();
    assert_eq!(owner.discards, 1);
    assert_eq!(app.audio.status()["recording"], false);
    assert_eq!(app.companion_motion_identity()?.as_value(), identity);
    let mut fresh = plan;
    fresh["request_id"] = json!("fresh-after-capture");
    let (ready, ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(
            app.plan_companion_motion_with_execution(&app.motion_execution, &fresh),
            async {
                let call = calls.recv().await.expect("fresh motion model call");
                call.response
                    .send(Ok(valid("fresh-after-capture")))
                    .unwrap();
            }
        )
    })
    .await?;
    assert_eq!(ready?["execution"]["status"], "candidate_ready");
    let observation = with_fields(&observation, json!({"observation_seq":2}));
    app.observe_companion_renderer(&app.motion_execution, &observation)
        .await?;
    let grant = app
        .claim_companion_motion(
            &app.motion_execution,
            &with_fields(&page, json!({"request_id":"fresh-after-capture"})),
        )
        .await?;
    assert_eq!(grant["status"], "authorized");
    assert_eq!(grant["renderer"], mounted["renderer"]);
    for (seq, status) in [(1, "started"), (2, "completed")] {
        let receipt = with_fields(
            &page,
            json!({"execution_id":grant["execution_id"],"receipt_seq":seq,"status":status}),
        );
        assert_eq!(
            app.receipt_companion_motion(&app.motion_execution, &receipt)
                .await?["status"],
            status
        );
    }
    assert!(calls.try_recv().is_err());
    drive_audio(&mut owner, app.close()).await;
    Ok(())
}
