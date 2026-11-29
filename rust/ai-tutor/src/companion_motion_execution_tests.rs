//! Synthetic renderer messages exercise the Workstation handlers and the real SQLite stores.
use super::*;
use crate::companion::{MotionExecutionKernel, world_snapshot_with_execution};

const VERSION: &str = "companion_motion_c1_v1";
const WAIT: Duration = Duration::from_secs(3);

fn registration(identity: &Value, instance: &str) -> Value {
    json!({
        "contract_version": VERSION, "expected_identity": identity, "renderer_instance_id": instance,
        "rig": {"rig_id": "xiaoyu_lite", "rig_version": "wave_stay_v1", "named_actions": ["wave"]}
    })
}

async fn mount(
    app: &Workstation,
    kernel: &Mutex<MotionExecutionKernel>,
    identity: &Value,
    instance: &str,
) -> Result<Value> {
    let mut request = registration(identity, instance);
    let current_world = world(app, kernel)?;
    let previous = &current_world["virtual"]["renderer_binding"];
    if current_world["identity"] == *identity && previous.is_object() {
        request["replaces_renderer"] = previous.clone();
    }
    let registered = app.register_companion_renderer(kernel, &request).await?;
    assert_eq!(registered["contract_version"], VERSION);
    assert_eq!(registered["rig"], request["rig"]);
    let renderer = &registered["renderer"];
    assert_eq!(renderer["renderer_instance_id"], instance);
    assert_eq!(renderer["rig_version"], "wave_stay_v1");
    assert!(renderer["execution_epoch"].as_u64().is_some_and(|v| v > 0));
    Ok(json!({"contract_version": VERSION, "expected_identity": identity, "renderer": renderer}))
}

fn message(envelope: &Value, fields: Value) -> Value {
    let mut body = envelope.clone();
    body.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    body
}

fn plan_request(envelope: &Value, id: &str) -> Value {
    message(
        envelope,
        json!({
            "learner_id": envelope["expected_identity"]["learner_id"], "request_id": id,
            "instruction": "请原地挥手", "allow_remote_fallback": false
        }),
    )
}

fn wave(id: &str) -> Value {
    json!({"protocol_version": 1, "plan_id": id, "duration_ms": 1200, "action": "wave",
        "root_motion": {"kind": "stay"}, "keyframes": []})
}

fn observation(envelope: &Value, seq: u64, x: f64, yaw: f64) -> Value {
    message(
        envelope,
        json!({"observation_seq": seq, "position": [x, 0.0, 0.5], "yaw_deg": yaw}),
    )
}

fn receipt(envelope: &Value, execution_id: &Value, seq: u64, status: &str) -> Value {
    message(
        envelope,
        json!({"execution_id": execution_id, "receipt_seq": seq, "status": status}),
    )
}

fn world(app: &Workstation, kernel: &Mutex<MotionExecutionKernel>) -> Result<Value> {
    Ok(world_snapshot_with_execution(
        &app.companion_motion_identity()?,
        &app.camera.status(),
        &mut kernel.lock().unwrap(),
        Instant::now(),
    ))
}

fn learning_counts(app: &Workstation) -> Result<HashMap<String, (i64, i64)>> {
    app.stores
        .lock()
        .unwrap()
        .iter()
        .map(|(namespace, store)| {
            let counts = store.db.query_row(
                "SELECT (SELECT COUNT(*) FROM events), (SELECT COUNT(*) FROM memories)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            Ok((namespace.clone(), counts))
        })
        .collect()
}

#[track_caller]
fn assert_rejection(result: Result<Value>, expected: &str) {
    assert_eq!(
        result.expect_err("request was accepted").to_string(),
        expected
    );
}

// Hold the actual provider response until the interleaved Workstation operation completes.
// Poll the planner during that operation so cancellation can release its provider registration.
macro_rules! scripted_plan {
    ($requests:ident, $operation:expr, $model_reply:expr $(, $during_wait:expr)? $(,)?) => {{
        let mut operation = std::pin::pin!($operation);
        tokio::time::timeout(WAIT, async {
            let call = tokio::select! {
                call = $requests.recv() => call.expect("scripted provider is open"),
                result = &mut operation => panic!("plan finished before model call: {result:?}"),
            };
            assert_eq!(call.provider, "qwen_omni");
            let finish = async {
                tokio::select! {
                    result = &mut operation => result,
                    extra = $requests.recv() => panic!("unexpected additional provider: {}", extra.unwrap().provider),
                }
            };
            let (result, ()) = tokio::join!(finish, async {
                $(($during_wait).await;)?
                let _ = call.response.send($model_reply);
            });
            result
        }).await.expect("timed out waiting for the scripted plan or interleaved operation")
    }};
}

macro_rules! rejected_before_model {
    ($requests:ident, $operation:expr) => {{
        let result = tokio::time::timeout(WAIT, async {
            tokio::select! {
                result = $operation => result,
                call = $requests.recv() => panic!("unexpected provider call: {}", call.unwrap().provider),
            }
        }).await.expect("admission did not return");
        assert!(matches!($requests.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Empty)));
        result.expect_err("expected admission to reject").to_string()
    }};
}

#[tokio::test]
async fn wave_claim_retries_and_terminal_replays_keep_one_execution_and_no_learning_writes()
-> Result<()> {
    let (_dir, mut app, lid, sid) = fixture()?;
    let mut requests = transport!(app);
    let kernel = Mutex::new(MotionExecutionKernel::default());
    let identity = app.companion_motion_identity()?.as_value();
    let before = learning_counts(&app)?;
    let envelope = mount(&app, &kernel, &identity, "mount-a").await?;
    app.observe_companion_renderer(&kernel, &observation(&envelope, 1, 0.0, 0.0))
        .await?;
    let id = "wave-one";
    let body = plan_request(&envelope, id);
    assert_eq!(body["learner_id"], lid);
    assert_eq!(body["expected_identity"]["session_id"], sid);
    let candidate = scripted_plan!(
        requests,
        app.plan_companion_motion_with_execution(&kernel, &body),
        Ok(wave(id).to_string()),
        async {
            let retry = app
                .register_companion_renderer(&kernel, &registration(&identity, "mount-a"))
                .await
                .expect("retry current registration");
            assert_eq!(retry["replay"], true);
            assert_eq!(retry["renderer"], envelope["renderer"]);
            app.observe_companion_renderer(&kernel, &observation(&envelope, 2, 0.25, 15.0))
                .await
                .expect("roaming sample accepted while planning");
        }
    )?;
    assert_eq!(candidate["execution"]["status"], "candidate_ready");
    assert_eq!(candidate["execution"]["executed"], false);
    let claim = message(&envelope, json!({"request_id": id}));
    let mut forged = claim.clone();
    forged["plan"] = wave(id);
    assert_rejection(
        app.claim_companion_motion(&kernel, &forged).await,
        "motion_execution_fields",
    );
    let grant = app.claim_companion_motion(&kernel, &claim).await?;
    assert_eq!(grant["identity"], identity);
    assert_eq!(grant["renderer"], envelope["renderer"]);
    assert_eq!(grant["request_id"], id);
    assert_eq!(grant["status"], "authorized");
    assert_eq!(grant["replay"], false);
    assert!(
        grant["lease_remaining_ms"]
            .as_u64()
            .is_some_and(|ms| ms > 0)
    );
    assert_eq!(grant["plan"], candidate["plan"]);
    assert_eq!(grant["plan"]["duration_ms"], 1200);
    assert_eq!(grant["plan"]["action"], "wave");
    assert_eq!(grant["plan"]["root_motion"]["kind"], "stay");
    assert_eq!(grant["plan"]["keyframes"], json!([]));
    let execution_id = &grant["execution_id"];
    assert!(execution_id.as_str().is_some_and(|v| !v.is_empty()));
    let retry = app.claim_companion_motion(&kernel, &claim).await?;
    assert_eq!(retry["execution_id"], *execution_id);
    assert_eq!(retry["replay"], true);
    let started = receipt(&envelope, execution_id, 1, "started");
    let completed = receipt(&envelope, execution_id, 2, "completed");
    assert_rejection(
        app.receipt_companion_motion(&kernel, &completed).await,
        "motion_completed_before_started",
    );
    assert_eq!(
        app.receipt_companion_motion(&kernel, &started).await?["status"],
        "started"
    );
    let mut conflict = receipt(&envelope, execution_id, 1, "interrupted");
    conflict["reason"] = json!("preempted");
    assert_rejection(
        app.receipt_companion_motion(&kernel, &conflict).await,
        "motion_receipt_conflict",
    );
    let terminal = app.receipt_companion_motion(&kernel, &completed).await?;
    assert_eq!(terminal["status"], "completed");
    assert_eq!(terminal["replay"], false);
    let replay = app.receipt_companion_motion(&kernel, &completed).await?;
    assert_eq!(replay["replay"], true);
    assert_eq!(replay["execution_id"], *execution_id);
    assert_eq!(replay["receipt_seq"], 2);
    assert_rejection(
        app.receipt_companion_motion(&kernel, &started).await,
        "motion_receipt_out_of_order",
    );
    let restarted = receipt(&envelope, execution_id, 3, "started");
    assert_rejection(
        app.receipt_companion_motion(&kernel, &restarted).await,
        "motion_execution_terminal",
    );
    assert_eq!(
        app.companion_execution_status(&kernel, &claim).await?["status"],
        "completed"
    );

    let current = world(&app, &kernel)?;
    let pose = &current["virtual"];
    assert_eq!(pose["position"], json!([0.25, 0.0, 0.5]));
    assert_eq!(pose["yaw_deg"], 15.0);
    assert_eq!(pose["renderer_binding"], envelope["renderer"]);
    assert_eq!(pose["observation"]["source"], "browser_renderer_report");
    assert_eq!(pose["observation"]["observation_seq"], 2);
    assert_eq!(pose["observation"]["renderer"], envelope["renderer"]);
    let action = &pose["active_plan"];
    assert_eq!(action["request_id"], id);
    assert_eq!(action["execution_id"], *execution_id);
    assert_eq!(action["renderer"], envelope["renderer"]);
    assert_eq!(action["action"], "wave");
    assert_eq!(action["status"], "completed");
    assert_eq!(action["receipt_seq"], 2);
    assert_eq!(action["source"], "browser_renderer_report");
    assert_eq!(current["execution"]["actuator_execution"], false);
    assert_eq!(learning_counts(&app)?, before);
    assert_eq!(
        rejected_before_model!(
            requests,
            app.plan_companion_motion_with_execution(&kernel, &body)
        ),
        "motion_request_id_used"
    );
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn same_learner_old_page_and_each_mismatched_identity_field_fail_before_model() -> Result<()>
{
    let (_dir, mut app, lid, old_sid) = fixture()?;
    let mut requests = transport!(app);
    let kernel = Mutex::new(MotionExecutionKernel::default());
    let old = app.companion_motion_identity()?.as_value();
    let next = dispatch(
        app.clone(),
        &Method::POST,
        "/api/sessions",
        &json!({"learner_id": lid, "resume": false}),
    )
    .await?;
    let now = app.companion_motion_identity()?.as_value();
    assert_eq!(now["learner_id"], old["learner_id"]);
    assert_eq!(next["session_id"], now["session_id"]);
    assert_ne!(now["session_id"], old_sid);
    let rejected_registration = app
        .register_companion_renderer(&kernel, &registration(&old, "late-page"))
        .await;
    assert_rejection(rejected_registration, "motion_identity_mismatch");
    let current = mount(&app, &kernel, &now, "current-page").await?;
    let body = plan_request(&current, "identity-test");
    for (field, wrong) in [
        ("session_id", old["session_id"].clone()),
        ("learner_id", json!("different-learner")),
        ("namespace", json!("real")),
        (
            "learner_epoch",
            json!(now["learner_epoch"].as_i64().unwrap() + 1),
        ),
        ("generation", json!(now["generation"].as_i64().unwrap() + 1)),
    ] {
        let mut stale = body.clone();
        stale["expected_identity"][field] = wrong;
        assert_eq!(
            rejected_before_model!(
                requests,
                app.plan_companion_motion_with_execution(&kernel, &stale)
            ),
            "motion_identity_mismatch",
            "{field}"
        );
    }
    let mut inconsistent = body.clone();
    inconsistent["learner_id"] = json!("different-learner");
    assert_eq!(
        rejected_before_model!(
            requests,
            app.plan_companion_motion_with_execution(&kernel, &inconsistent)
        ),
        "motion_identity_mismatch"
    );
    for key in [
        "contract_version",
        "request_id",
        "expected_identity",
        "renderer",
    ] {
        let mut partial = body.clone();
        partial.as_object_mut().unwrap().remove(key);
        rejected_before_model!(
            requests,
            app.plan_companion_motion_with_execution(&kernel, &partial)
        );
    }
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn late_model_result_stays_unclaimable_after_workstation_or_renderer_changes() -> Result<()> {
    for change in [
        "remount",
        "remount_before_fallback",
        "profile_switch",
        "new_input",
        "explicit_cancel",
        "hidden",
        "shutdown",
    ] {
        let (_dir, mut app, _lid, sid) = fixture()?;
        let mut requests = transport!(app);
        let kernel = Mutex::new(MotionExecutionKernel::default());
        let identity = app.companion_motion_identity()?.as_value();
        let initial = mount(&app, &kernel, &identity, "mount-a").await?;
        app.observe_companion_renderer(&kernel, &observation(&initial, 1, 0.0, 0.0))
            .await?;
        let id = "awaiting-model";
        let mut body = plan_request(&initial, id);
        body["allow_remote_fallback"] = json!(true);
        let claim = message(&initial, json!({"request_id": id}));
        let mut replacement = None;
        // Either local failure would normally trigger this request's permitted remote fallback.
        let response = match change {
            "remount_before_fallback" => Ok("{}".into()),
            "hidden" => Err(anyhow!("scripted local provider failure")),
            _ => Ok(wave(id).to_string()),
        };
        let result = scripted_plan!(
            requests,
            app.plan_companion_motion_with_execution(&kernel, &body),
            response,
            async {
                match change {
                    "remount" | "remount_before_fallback" => {
                        let new = mount(&app, &kernel, &identity, "mount-b").await.unwrap();
                        assert_ne!(
                            new["renderer"]["execution_epoch"],
                            initial["renderer"]["execution_epoch"]
                        );
                        replacement = Some(new);
                    }
                    "new_input" => {
                        // This real turn follows the local clarification branch and advances generation.
                        let turn = dispatch(
                            app.clone(),
                            &Method::POST,
                            &format!("/api/sessions/{sid}/turns"),
                            &json!({"text": "请忘记这个测试条目", "auto_speak": false,
                                "expected_generation": identity["generation"]}),
                        )
                        .await
                        .unwrap();
                        assert!(turn["local_action"].is_string());
                        assert_ne!(
                            app.companion_motion_identity().unwrap().as_value()["generation"],
                            identity["generation"]
                        );
                    }
                    "profile_switch" => {
                        let other = app.stores.lock().unwrap()["real"]
                            .create_learner("Synthetic second profile", "zh", "guided")
                            .unwrap();
                        let selected = dispatch(
                            app.clone(),
                            &Method::POST,
                            "/api/sessions",
                            &json!({"learner_id": other["learner_id"], "resume": false}),
                        )
                        .await
                        .unwrap();
                        assert_eq!(selected["learner_id"], other["learner_id"]);
                        let current = world(&app, &kernel).unwrap();
                        assert_eq!(current["identity"]["namespace"], "real");
                        assert!(current["virtual"]["renderer_binding"].is_null());
                        assert!(current["virtual"]["position"].is_null());
                    }
                    "explicit_cancel" | "hidden" => {
                        // Hiding the page retires even a distinct in-flight request on this mount.
                        let referenced = if change == "hidden" {
                            "another-wave"
                        } else {
                            id
                        };
                        let cancel = message(
                            &initial,
                            json!({"request_id": referenced, "reason": change}),
                        );
                        let retired = app
                            .cancel_companion_execution(&kernel, &cancel)
                            .await
                            .unwrap();
                        assert_eq!(retired["status"], "retired");
                        assert_eq!(retired["planning_cancelled"], true);
                        assert_eq!(retired["renderer_retired"], change == "hidden");
                    }
                    "shutdown" => app.begin_shutdown().await,
                    _ => unreachable!(),
                }
            }
        );
        assert!(result.is_err(), "{change} delivered a candidate");
        if matches!(change, "remount_before_fallback" | "hidden") {
            assert_rejection(result, "foreground_cancelled");
        }
        if change == "hidden" {
            let late_input = plan_request(&initial, "fresh-id-on-hidden-page");
            assert_eq!(
                rejected_before_model!(
                    requests,
                    app.plan_companion_motion_with_execution(&kernel, &late_input)
                ),
                "motion_renderer_mismatch"
            );
        }
        assert!(
            app.claim_companion_motion(&kernel, &claim).await.is_err(),
            "{change} authorized old request"
        );
        if let Some(new) = replacement {
            let reused = message(&new, json!({"request_id": id}));
            app.observe_companion_renderer(&kernel, &observation(&new, 1, 0.1, 8.0))
                .await?;
            assert!(app.claim_companion_motion(&kernel, &reused).await.is_err());
            assert!(world(&app, &kernel)?["virtual"]["active_plan"].is_null());
        }
        assert!(
            requests.try_recv().is_err(),
            "{change} started an additional provider call"
        );
        app.close().await;
    }
    Ok(())
}

#[tokio::test]
async fn revoked_grant_and_old_mount_receipts_cannot_complete_a_new_execution() -> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut requests = transport!(app);
    let kernel = Mutex::new(MotionExecutionKernel::default());
    let identity = app.companion_motion_identity()?.as_value();
    let first = mount(&app, &kernel, &identity, "mount-a").await?;
    let id = "before-revoke";
    let body = plan_request(&first, id);
    scripted_plan!(
        requests,
        app.plan_companion_motion_with_execution(&kernel, &body),
        Ok(wave(id).to_string())
    )?;
    app.observe_companion_renderer(&kernel, &observation(&first, 1, 0.0, 0.0))
        .await?;
    let claim = message(&first, json!({"request_id": id}));
    let grant = app.claim_companion_motion(&kernel, &claim).await?;
    let old_id = &grant["execution_id"];
    app.receipt_companion_motion(&kernel, &receipt(&first, old_id, 1, "started"))
        .await?;
    app.cancel_companion_execution(
        &kernel,
        &message(&claim, json!({"reason": "explicit_cancel"})),
    )
    .await?;
    let late = receipt(&first, old_id, 2, "completed");
    assert_rejection(
        app.receipt_companion_motion(&kernel, &late).await,
        "motion_execution_revoked",
    );
    let revoked = app.companion_execution_status(&kernel, &claim).await?;
    assert_eq!(revoked["status"], "revoked_unconfirmed");
    assert_eq!(revoked["reason"], "explicit_cancel");
    let mut stopped = receipt(&first, old_id, 2, "interrupted");
    stopped["reason"] = json!("explicit_cancel");
    assert_eq!(
        app.receipt_companion_motion(&kernel, &stopped).await?["status"],
        "interrupted"
    );

    let second = mount(&app, &kernel, &identity, "mount-b").await?;
    // Both deliveries refer to an unseen instance and neither observed the current mount.
    let mut delayed_registration = registration(&identity, "late-unseen-mount");
    assert_rejection(
        app.register_companion_renderer(&kernel, &delayed_registration)
            .await,
        "motion_renderer_replace_required",
    );
    delayed_registration["replaces_renderer"] = first["renderer"].clone();
    assert_rejection(
        app.register_companion_renderer(&kernel, &delayed_registration)
            .await,
        "motion_renderer_replace_mismatch",
    );
    assert_eq!(
        world(&app, &kernel)?["virtual"]["renderer_binding"],
        second["renderer"]
    );
    app.observe_companion_renderer(&kernel, &observation(&second, 1, 0.2, 20.0))
        .await?;
    let id = "after-remount";
    let body = plan_request(&second, id);
    scripted_plan!(
        requests,
        app.plan_companion_motion_with_execution(&kernel, &body),
        Ok(wave(id).to_string())
    )?;
    let claim = message(&second, json!({"request_id": id}));
    let next = app.claim_companion_motion(&kernel, &claim).await?;
    let new_id = &next["execution_id"];
    assert_ne!(new_id, old_id);
    app.receipt_companion_motion(&kernel, &receipt(&second, new_id, 1, "started"))
        .await?;
    assert_rejection(
        app.receipt_companion_motion(&kernel, &late).await,
        "motion_renderer_mismatch",
    );
    let misattributed = receipt(&second, old_id, 2, "completed");
    assert_rejection(
        app.receipt_companion_motion(&kernel, &misattributed).await,
        "motion_execution_unknown",
    );
    let state = world(&app, &kernel)?;
    assert_eq!(state["virtual"]["active_plan"]["execution_id"], *new_id);
    assert_eq!(state["virtual"]["active_plan"]["status"], "started");
    assert_eq!(
        state["virtual"]["active_plan"]["renderer"],
        second["renderer"]
    );
    let mut interrupted = receipt(&second, new_id, 2, "interrupted");
    interrupted["reason"] = json!("reduced_motion");
    assert_eq!(
        app.receipt_companion_motion(&kernel, &interrupted).await?["status"],
        "interrupted"
    );
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn claim_requires_a_fresh_observation_and_rechecks_camera_facts_after_planning() -> Result<()>
{
    let (_dir, mut app, _, _) = fixture()?;
    let mut requests = transport!(app);
    let kernel = Mutex::new(MotionExecutionKernel::default());
    let identity = app.companion_motion_identity()?.as_value();
    let page = mount(&app, &kernel, &identity, "mount-a").await?;
    let id = "camera-change-before-claim";
    let body = plan_request(&page, id);
    let candidate = scripted_plan!(
        requests,
        app.plan_companion_motion_with_execution(&kernel, &body),
        Ok(wave(id).to_string())
    )?;
    let claim = message(&page, json!({"request_id": id}));
    assert_rejection(
        app.claim_companion_motion(&kernel, &claim).await,
        "motion_observation_required",
    );
    app.observe_companion_renderer(&kernel, &observation(&page, 1, 0.2, 5.0))
        .await?;
    assert_eq!(
        world(&app, &kernel)?["world_revision"],
        candidate["world_revision"]
    );
    assert!(app.camera.inject_preview_fixture(
        json!({"camera_session_id": "synthetic-claim-camera", "frame_id": 1,
            "frame_age_ms": 0, "tracks": [], "association_ambiguous": false}),
        vec![]
    ));
    assert_ne!(
        world(&app, &kernel)?["world_revision"],
        candidate["world_revision"]
    );
    assert_rejection(
        app.claim_companion_motion(&kernel, &claim).await,
        "motion_result_stale_world",
    );
    let status = app.companion_execution_status(&kernel, &claim).await?;
    assert_eq!(status["status"], "retired");
    assert_eq!(status["reason"], "world_changed");
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn cancel_arriving_before_bound_plan_preserves_a_legacy_call_with_the_same_id() -> Result<()>
{
    let (_dir, mut app, lid, _) = fixture()?;
    let mut requests = transport!(app);
    let kernel = Mutex::new(MotionExecutionKernel::default());
    let identity = app.companion_motion_identity()?.as_value();
    let page = mount(&app, &kernel, &identity, "mount-a").await?;
    let id = "legacy-in-flight";
    let legacy = json!({"request_id": id, "learner_id": lid, "instruction": "挥手"});
    let cancel = message(
        &page,
        json!({"request_id": id, "reason": "explicit_cancel"}),
    );
    let planned = scripted_plan!(
        requests,
        app.plan_companion_motion(&legacy),
        Ok(wave(id).to_string()),
        async {
            let retired = app
                .cancel_companion_execution(&kernel, &cancel)
                .await
                .unwrap();
            assert_eq!(retired["status"], "retired");
            assert_eq!(retired["planning_cancelled"], false);
        }
    )?;
    assert_eq!(planned["execution"]["status"], "planned_only");
    let body = plan_request(&page, id);
    assert_eq!(
        rejected_before_model!(
            requests,
            app.plan_companion_motion_with_execution(&kernel, &body)
        ),
        "motion_request_id_used"
    );
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn dropping_a_pending_plan_retires_its_id_even_while_control_is_held() -> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut requests = transport!(app);
    let kernel = Mutex::new(MotionExecutionKernel::default());
    let owner = app.companion_motion_identity()?.as_value();
    let page = mount(&app, &kernel, &owner, "mount-a").await?;
    let id = "caller-disconnected";
    let body = plan_request(&page, id);
    let legacy =
        json!({"learner_id": owner["learner_id"], "request_id": id, "instruction": "挥手"});
    let mut plan = Box::pin(app.plan_companion_motion_with_execution(&kernel, &body));
    let call = tokio::time::timeout(WAIT, async {
        tokio::select! {
            result = &mut plan => panic!("plan finished before disconnection: {result:?}"),
            call = requests.recv() => call.expect("pending scripted call"),
        }
    })
    .await?;
    let prompt: Value = serde_json::from_str(&call.user)?;
    assert_eq!(prompt["identity"], owner);
    assert_eq!(
        prompt["context"]["world"]["virtual"]["renderer_binding"],
        page["renderer"]
    );
    assert_eq!(
        prompt["context"]["motion_execution_contract"],
        json!({
            "contract_version": VERSION, "action": "wave", "duration_ms": 1200,
            "root_motion": {"kind": "stay"}, "keyframes": []
        })
    );
    assert_eq!(
        rejected_before_model!(
            requests,
            app.plan_companion_motion_with_execution(&kernel, &body)
        ),
        "motion_request_in_flight"
    );
    assert_eq!(
        rejected_before_model!(
            requests,
            app.plan_companion_motion_with_execution(&kernel, &legacy)
        ),
        "motion_request_in_flight"
    );
    let control = app.control.lock().await;
    drop(plan);
    assert!(call.response.send(Ok(wave(id).to_string())).is_err());
    drop(control);
    let claim = message(&page, json!({"request_id": id}));
    let status = app.companion_execution_status(&kernel, &claim).await?;
    assert_eq!(status["status"], "retired");
    assert_eq!(status["reason"], "planning_failed");
    assert_rejection(
        app.claim_companion_motion(&kernel, &claim).await,
        "motion_candidate_retired",
    );
    assert_eq!(
        rejected_before_model!(
            requests,
            app.plan_companion_motion_with_execution(&kernel, &body)
        ),
        "motion_request_id_used"
    );
    let reused = scripted_plan!(
        requests,
        app.plan_companion_motion_with_execution(&kernel, &legacy),
        Ok(wave(id).to_string())
    )?;
    assert_eq!(reused["execution"]["status"], "planned_only");
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn invalid_rig_legacy_plan_and_unsupported_candidates_never_grant_execution() -> Result<()> {
    let (_dir, mut app, lid, _) = fixture()?;
    let mut requests = transport!(app);
    let kernel = Mutex::new(MotionExecutionKernel::default());
    let identity = app.companion_motion_identity()?.as_value();
    let mut page = mount(&app, &kernel, &identity, "mount-a").await?;
    for (field, value) in [
        ("rig_version", json!("lite_motion_v1")),
        ("named_actions", json!(["nod"])),
    ] {
        let mut other = registration(&identity, "unusable-rig");
        other["replaces_renderer"] = page["renderer"].clone();
        other["rig"][field] = value;
        assert_eq!(
            app.register_companion_renderer(&kernel, &other)
                .await
                .unwrap_err()
                .to_string(),
            "motion_renderer_rig",
            "{field}"
        );
    }
    let legacy = json!({"request_id": "legacy-wave", "learner_id": lid, "instruction": "挥手"});
    let planned = scripted_plan!(
        requests,
        dispatch(
            app.clone(),
            &Method::POST,
            "/api/companion/motion/plan",
            &legacy
        ),
        Ok(wave("legacy-wave").to_string()),
        async {
            // Replacing a renderer has no ownership of this concurrently running legacy plan.
            page = mount(&app, &kernel, &identity, "mount-b").await.unwrap();
        }
    )?;
    assert_eq!(planned["execution"]["status"], "planned_only");
    app.observe_companion_renderer(&kernel, &observation(&page, 1, 0.0, 0.0))
        .await?;
    let legacy_claim = message(&page, json!({"request_id": "legacy-wave"}));
    assert_rejection(
        app.claim_companion_motion(&kernel, &legacy_claim).await,
        "motion_candidate_unknown",
    );

    let mut nod = wave("unregistered-action");
    nod["action"] = json!("nod");
    let mut keyframes = wave("joint-trajectory");
    keyframes.as_object_mut().unwrap().remove("action");
    keyframes["keyframes"] = json!([{"at_ms": 300, "joints": {"elbow_right": {"bend": 10}}}]);
    let mut walking = wave("moving-root");
    walking["root_motion"] = json!({"kind": "walk_to", "target": [0.1, 0.4]});
    let mut duration = wave("short-wave");
    duration["duration_ms"] = json!(800);
    for (candidate, code) in [
        (nod, "motion_candidate_unsupported"),
        (keyframes, "motion_candidate_unsupported"),
        (walking, "motion_invalid_output"),
        (duration, "motion_candidate_unsupported"),
    ] {
        let id = candidate["plan_id"].as_str().unwrap();
        let body = plan_request(&page, id);
        let result = scripted_plan!(
            requests,
            app.plan_companion_motion_with_execution(&kernel, &body),
            Ok(candidate.to_string())
        );
        assert_eq!(result.unwrap_err().to_string(), code, "{id}");
        assert!(
            app.claim_companion_motion(&kernel, &message(&page, json!({"request_id": id})))
                .await
                .is_err(),
            "{id}"
        );
    }
    assert!(world(&app, &kernel)?["virtual"]["active_plan"].is_null());
    app.close().await;
    Ok(())
}
