//! Authenticated HTTP against one Workstation and its real SQLite store, Scene and C1
//! kernels. The renderer is a controlled peer. Synthetic clock tests live in v12_tests.
use super::*;
use std::sync::atomic::AtomicUsize;

const RECOVER: &str = "companion/scene/recover";
const FAULT_HEADER: &str = "x-a13-test-delivery";

#[derive(Default)]
struct FaultLink {
    before: AtomicUsize,
    after: AtomicUsize,
    held: Notify,
    release: Notify,
}

impl FaultLink {
    fn on(self: &Arc<Self>, routes: Router) -> Router {
        routes.layer(middleware::from_fn_with_state(self.clone(), Self::forward))
    }

    async fn forward(
        State(link): State<Arc<Self>>,
        request: axum::extract::Request,
        next: middleware::Next,
    ) -> Response {
        let mode = request.headers().get(FAULT_HEADER).cloned();
        let mode = mode.as_ref().and_then(|v| v.to_str().ok());
        if mode == Some("before") {
            link.before.fetch_add(1, Ordering::SeqCst);
            return Self::broken_response();
        }
        let response = next.run(request).await;
        if response.status() == StatusCode::OK {
            match mode {
                Some("after") => {
                    link.after.fetch_add(1, Ordering::SeqCst);
                    return Self::broken_response();
                }
                Some("hold") => {
                    link.held.notify_one();
                    link.release.notified().await;
                }
                _ => {}
            }
        }
        response
    }

    // Break the actual HTTP transfer. reqwest can see an incomplete message in send or body.
    fn broken_response() -> Response {
        let interrupted = futures_util::stream::once(async {
            Err::<Bytes, _>(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "fixture lost response",
            ))
        });
        Response::new(Body::from_stream(interrupted))
    }

    async fn lose(&self, tab: &Tab, path: &str, body: &Value, mode: &str) -> Result<()> {
        let counter = match mode {
            "before" => &self.before,
            "after" => &self.after,
            _ => bail!("unknown fault mode"),
        };
        let prior = counter.load(Ordering::SeqCst);
        let reply = tab
            .client
            .post(format!("{}/{path}", tab.base))
            .header("cookie", COOKIE)
            .header(FAULT_HEADER, mode)
            .json(body)
            .send()
            .await;
        match reply {
            Ok(response) => {
                ensure!(
                    response.status() == StatusCode::OK,
                    "handler rejected fault fixture {path}"
                );
                ensure!(
                    response.bytes().await.is_err(),
                    "reply was readable for {path}"
                );
            }
            Err(error) => ensure!(!error.is_timeout(), "fault injection timed out for {path}"),
        }
        assert_eq!(counter.load(Ordering::SeqCst), prior + 1, "{mode} {path}");
        Ok(())
    }
}

fn scene(name: &str) -> Result<Value> {
    let f: Value = serde_json::from_str(SCENE_FIXTURE)?;
    f["scenes"]
        .get(name)
        .cloned()
        .ok_or_else(|| anyhow!("fixture scene missing"))
}

#[tokio::test]
async fn a13_http_journal_failure_cannot_hide_a_wave_root_departure() -> Result<()> {
    let (dir, app, _, sid) = fixture()?;
    let activity = app.stores.lock().unwrap()["simulator"].session(&sid)?["activity_id"].clone();
    let server = Loopback::serve(router(app.clone())).await?;
    let tab = &server.tab;
    let page = ScenePage::register(tab, &activity, "journal-witness-page", None).await?;
    tab.post(BIND, &page.owner).await?;
    page.observe_scene(tab, 1).await?;
    let key = page.key("wave-under-journal-fault");
    page.create(tab, "wave-under-journal-fault").await?;
    let issued = tab.post(SCENE_CLAIM, &key).await?;
    assert_eq!(issued["step"]["kind"], "wave");
    let step = &issued["step"]["step_id"];
    let request = fields(&page.c1, json!({"request_id":step}));
    page.observe_c1(tab, 1, 0.0).await?;
    let grant = tab.post(CLAIM, &request).await?;
    assert_eq!(grant["status"], "authorized");
    tab.post(RECEIPT, &page.receipt(&grant, 1, "started"))
        .await?;

    let journal =
        rusqlite::Connection::open(dir.path().join("runtime/data/companion-scene.sqlite3"))?;
    journal.execute_batch(
        "CREATE TRIGGER block_tombstone BEFORE INSERT ON scene_recovery_v1
         BEGIN SELECT RAISE(ABORT, 'a13_scene_journal_insert_blocked'); END;",
    )?;
    let pending_stop = page.key("unrelated-cancel-before-create");
    tab.reject(
        SCENE_CANCEL,
        &pending_stop,
        "a13_scene_journal_insert_blocked",
    )
    .await?;
    let pose = &page.snapshot["robot"];
    let departure = fields(
        &page.c1,
        json!({
            "observation_seq":2, "position":[pose["x"].as_f64().unwrap() + 0.04, 0.0, pose["z"]],
            "yaw_deg":pose["yaw_rad"].as_f64().unwrap().to_degrees()
        }),
    );
    tab.reject(OBSERVE, &departure, "a13_scene_journal_insert_blocked")
        .await?;
    // The compound endpoint reports its journal failure. The independent world
    // view can already read the C1 observation and the revocation it witnessed.
    let world = tab.get(WORLD).await?;
    let observed = &world["virtual"]["observation"];
    assert_eq!(observed["observation_seq"], 2);
    assert_eq!(observed["position"], departure["position"]);
    let outcomes = &world["execution_runtime"]["diagnostics"]["outcomes"];
    assert_eq!(outcomes["issued"], 1);
    assert_eq!(outcomes["revoked_unconfirmed"], 1);
    assert_eq!(outcomes["completed"], 0);

    journal.execute_batch("DROP TRIGGER block_tombstone")?;
    page.observe_c1(tab, 3, 0.0).await?;
    tab.reject(
        RECEIPT,
        &page.receipt(&grant, 2, "completed"),
        "motion_execution_revoked",
    )
    .await?;
    tab.reject(
        FINISH,
        &fields(&key, json!({"step_id":step})),
        "scene_task_terminal",
    )
    .await?;
    let status = tab.post(SCENE_STATUS, &key).await?;
    assert_eq!(status["status"], "unknown");
    assert_eq!(status["reason"], "scene_c1_root_mismatch");
    assert_eq!(status["unconfirmed_step"]["step_id"], *step);
    assert_eq!(status["completed_prefix"], json!([]));
    assert_eq!(
        tab.post(STATUS, &request).await?["last_receipt"]["receipt_seq"],
        1
    );
    assert_eq!(
        tab.post(SCENE_STATUS, &pending_stop).await?["status"],
        "cancelled"
    );
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn a13_http_faults_recover_one_create_grant_receipt_and_finish() -> Result<()> {
    let (_dir, mut app, _, sid) = fixture()?;
    let mut models = transport!(app);
    let activity = app.stores.lock().unwrap()["simulator"].session(&sid)?["activity_id"].clone();
    let link = Arc::new(FaultLink::default());
    let server = Loopback::serve(link.on(router(app.clone()))).await?;
    let tab = &server.tab;
    let page = ScenePage::register(tab, &activity, "loss-scene-tab", None).await?;
    tab.post(BIND, &page.owner).await?;
    page.observe_scene(tab, 1).await?;
    let key = page.key("loss-wave");
    let create = fields(&key, json!({"goal":page.goal}));
    link.lose(tab, CREATE, &create, "before").await?;
    tab.reject(SCENE_STATUS, &key, "scene_task_unknown").await?;
    link.lose(tab, CREATE, &create, "after").await?;
    assert_eq!(tab.post(SCENE_STATUS, &key).await?["steps_issued"], 0);
    assert_eq!(tab.post(CREATE, &create).await?["status"], "queued");

    link.lose(tab, SCENE_CLAIM, &key, "before").await?;
    assert_eq!(tab.post(SCENE_STATUS, &key).await?["steps_issued"], 0);
    link.lose(tab, SCENE_CLAIM, &key, "after").await?;
    let inflight = tab.post(SCENE_STATUS, &key).await?;
    assert_eq!(inflight["status"], "awaiting_result");
    assert_eq!(inflight["steps_issued"], 1);
    let step = &inflight["step"]["step_id"];
    let retry = tab.post(SCENE_CLAIM, &key).await?;
    assert_eq!(retry["step"]["step_id"], *step);
    assert!(
        retry["step"]["lease_remaining_ms"].as_u64().unwrap()
            <= inflight["step"]["lease_remaining_ms"].as_u64().unwrap()
    );
    assert_eq!(retry["steps_issued"], 1);
    let request = fields(&page.c1, json!({"request_id":step}));
    let finish = fields(&key, json!({"step_id":step}));
    page.observe_c1(tab, 1, 0.0).await?;
    link.lose(tab, CLAIM, &request, "before").await?;
    assert_eq!(
        tab.post(STATUS, &request).await?["status"],
        "candidate_ready"
    );
    link.lose(tab, CLAIM, &request, "after").await?;
    let executed = tab.post(STATUS, &request).await?;
    assert_eq!(executed["status"], "authorized");
    let c1_retry = tab.post(CLAIM, &request).await?;
    assert_eq!(c1_retry["replay"], true);
    assert_eq!(c1_retry["execution_id"], executed["execution_id"]);

    let started = page.receipt(&executed, 1, "started");
    let completed = page.receipt(&executed, 2, "completed");
    tab.reject(RECEIPT, &completed, "motion_completed_before_started")
        .await?;
    for (payload, prior, accepted) in [
        (&started, "authorized", "started"),
        (&completed, "started", "completed"),
    ] {
        link.lose(tab, RECEIPT, payload, "before").await?;
        assert_eq!(tab.post(STATUS, &request).await?["status"], prior);
        link.lose(tab, RECEIPT, payload, "after").await?;
        let observed = tab.post(STATUS, &request).await?;
        assert_eq!(observed["status"], accepted);
        assert_eq!(
            observed["last_receipt"]["receipt_seq"],
            payload["receipt_seq"]
        );
        assert_eq!(tab.post(RECEIPT, payload).await?["replay"], true);
        assert_eq!(
            tab.post(SCENE_STATUS, &key).await?["completed_prefix"],
            json!([])
        );
    }
    tab.reject(RECEIPT, &started, "motion_receipt_out_of_order")
        .await?;
    tab.reject(FINISH, &finish, "scene_step_effect_pending")
        .await?;
    page.observe_scene(tab, 2).await?;
    link.lose(tab, FINISH, &finish, "before").await?;
    assert_eq!(
        tab.post(SCENE_STATUS, &key).await?["completed_prefix"],
        json!([])
    );
    link.lose(tab, FINISH, &finish, "after").await?;
    let terminal = tab.post(SCENE_STATUS, &key).await?;
    assert_eq!(terminal["status"], "completed");
    let prefix = terminal["completed_prefix"].as_array().unwrap();
    assert_eq!(prefix.len(), 1);
    assert_eq!(prefix[0]["step_id"], *step);
    assert_eq!(prefix[0]["source"], "c1_renderer_completed");
    assert_eq!(prefix[0]["c1_receipt_seq"], 2);
    assert_eq!(prefix[0]["c1_execution_id"], executed["execution_id"]);
    assert_eq!(
        tab.post(FINISH, &finish).await?["completed_prefix"],
        terminal["completed_prefix"]
    );
    assert_eq!(
        tab.get(WORLD).await?["execution_runtime"]["diagnostics"]["outcomes"]["issued"],
        1
    );
    assert!(matches!(
        models.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn a13_http_late_scene_reply_cancel_recovery_and_successor_owner() -> Result<()> {
    let (_dir, mut app, _, sid) = fixture()?;
    let mut calls = transport!(app);
    let activity = app.stores.lock().unwrap()["simulator"].session(&sid)?["activity_id"].clone();
    let link = Arc::new(FaultLink::default());
    let server = Loopback::serve(link.on(router(app.clone()))).await?;
    let tab = &server.tab;
    let mut old = ScenePage::register(tab, &activity, "old-claim-page", None).await?;
    tab.post(BIND, &old.owner).await?;
    old.snapshot = scene("clear")?;
    old.observe_scene(tab, 1).await?;
    let task = "late-spatial-grant";
    let key = old.key(task);
    old.create(tab, task).await?;

    let client = tab.clone();
    let outbound = key.clone();
    let pending = tokio::spawn(async move {
        let result = client
            .client
            .post(format!("{}/{SCENE_CLAIM}", client.base))
            .header("cookie", COOKIE)
            .header(FAULT_HEADER, "hold")
            .json(&outbound)
            .send()
            .await?
            .error_for_status()?;
        Ok::<Value, anyhow::Error>(result.json().await?)
    });
    tokio::time::timeout(Duration::from_secs(3), link.held.notified()).await?;
    link.lose(tab, SCENE_CANCEL, &key, "before").await?;
    let live = tab.post(SCENE_STATUS, &key).await?;
    assert_eq!(live["status"], "awaiting_result");
    assert_eq!(live["steps_issued"], 1);
    assert!(live["completed_prefix"].as_array().unwrap().is_empty());
    link.lose(tab, SCENE_CANCEL, &key, "after").await?;
    let stopped = tab.post(SCENE_STATUS, &key).await?;
    let step = &live["step"]["step_id"];
    assert_eq!(stopped["status"], "cancelled");
    assert_eq!(stopped["unconfirmed_step"]["status"], "unknown");
    assert_eq!(stopped["unconfirmed_step"]["step_id"], *step);
    assert!(stopped["step"].is_null());
    assert_eq!(
        tab.post(SCENE_CANCEL, &key).await?["unconfirmed_step"]["step_id"],
        *step
    );
    link.release.notify_one();
    let late = pending.await??;
    assert_eq!(late["step"]["step_id"], *step);
    assert_eq!(late["status"], "awaiting_result");
    let after_delivery = tab.post(SCENE_CLAIM, &key).await?;
    assert_eq!(after_delivery["status"], "cancelled");
    assert_eq!(after_delivery["completed_prefix"], json!([]));
    tab.reject(
        FINISH,
        &fields(&key, json!({"step_id":step})),
        "scene_task_terminal",
    )
    .await?;

    let mut next =
        ScenePage::register(tab, &activity, "new-claim-page", Some(&old.c1["renderer"])).await?;
    tab.post(
        BIND,
        &fields(&next.owner, json!({"replace_retired_renderer":true})),
    )
    .await?;
    let archive = fields(&next.key(task), json!({"previous_owner":old.owner}));
    link.lose(tab, RECOVER, &archive, "before").await?;
    link.lose(tab, RECOVER, &archive, "after").await?;
    for _ in 0..2 {
        let result = tab.post(RECOVER, &archive).await?;
        assert_eq!(result["status"], "cancelled");
        assert_eq!(result["unconfirmed_step"]["step_id"], *step);
        assert_eq!(result["completed_prefix"], json!([]));
    }
    let fresh_key = next.key("new-owner-task");
    next.create(tab, "new-owner-task").await?;
    // Same backend preserves the observation history when a renderer is replaced.
    next.snapshot = old.snapshot.clone();
    next.observe_scene(tab, 2).await?;
    tab.reject(SCENE_CLAIM, &fresh_key, "scene_resources_busy")
        .await?;
    let remaining = tab.post(RECOVER, &archive).await?["unconfirmed_step"]["lease_remaining_ms"]
        .as_u64()
        .expect("original spatial lease retained");
    assert!(remaining > 0 && remaining <= live["step"]["lease_remaining_ms"].as_u64().unwrap());
    tokio::time::sleep(Duration::from_millis(remaining + 1)).await;
    next.observe_scene(tab, 3).await?;
    let admitted = tab.post(SCENE_CLAIM, &fresh_key).await?;
    assert_eq!(admitted["status"], "awaiting_result");
    assert_ne!(admitted["step"]["step_id"], *step);
    let old_cancels_new = fields(&old.owner, json!({"task_id":"new-owner-task"}));
    tab.reject(SCENE_CANCEL, &old_cancels_new, "scene_owner_mismatch")
        .await?;
    tab.reject(
        C1_CANCEL,
        &old.c1_stop("new-owner-task", "unmounted"),
        "motion_renderer_mismatch",
    )
    .await?;
    let final_read = tab.post(SCENE_STATUS, &fresh_key).await?;
    assert_eq!(final_read["step"]["step_id"], admitted["step"]["step_id"]);
    assert_eq!(final_read["steps_issued"], 1);
    assert!(matches!(
        calls.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn a13_http_capacity_and_poll_races_preserve_tombstones_and_one_grant() -> Result<()> {
    let (_dir, app, _, sid) = fixture()?;
    let activity = app.stores.lock().unwrap()["simulator"].session(&sid)?["activity_id"].clone();
    let server = Loopback::serve(router(app.clone())).await?;
    let tab = &server.tab;
    let mut page = ScenePage::register(tab, &activity, "pressure-page", None).await?;
    tab.post(BIND, &page.owner).await?;
    page.snapshot = scene("clear")?;
    page.observe_scene(tab, 1).await?;
    let key = page.key("capacity-last");
    for i in 0..63 {
        let tombstone = page.key(&format!("tombstone-{i}"));
        let view = tab.post(SCENE_CANCEL, &tombstone).await?;
        assert_eq!(view["status"], "cancelled");
        assert_eq!(view["steps_issued"], 0);
    }
    let create = fields(&key, json!({"goal":page.goal}));
    let creates = futures_util::future::join_all((0..16).map(|_| tab.post(CREATE, &create))).await;
    for outcome in creates {
        let stored = outcome?;
        assert_eq!(stored["status"], "queued");
        assert_eq!(stored["task_id"], key["task_id"]);
    }
    tab.reject(
        CREATE,
        &fields(&page.key("over-limit"), json!({"goal":page.goal})),
        "scene_task_history_limit",
    )
    .await?;
    page.observe_scene(tab, 2).await?;
    let claims = futures_util::future::join_all((0..12).map(|_| tab.post(SCENE_CLAIM, &key))).await;
    let step = &tab.post(SCENE_STATUS, &key).await?["step"]["step_id"];
    assert!(step.is_string());
    for claim in claims {
        let claimed = claim?;
        assert_eq!(claimed["step"]["step_id"], *step);
        assert_eq!(claimed["steps_issued"], 1);
    }
    let polls = futures_util::future::join_all((0..64).map(|_| tab.post(SCENE_STATUS, &key))).await;
    for poll in polls {
        let read = poll?;
        assert_eq!(read["step"]["step_id"], *step);
        assert_eq!(read["steps_issued"], 1);
        assert_eq!(read["replans"], 0);
        assert_eq!(read["completed_prefix"], json!([]));
    }
    let stopped = tab.post(SCENE_CANCEL, &key).await?;
    assert_eq!(stopped["unconfirmed_step"]["step_id"], *step);
    let (read, replay) = tokio::try_join!(tab.post(SCENE_CLAIM, &key), tab.post(CREATE, &create))?;
    for response in [read, replay] {
        assert_eq!(response["status"], "cancelled");
        assert_eq!(response["steps_issued"], 1);
    }
    tab.reject(
        SCENE_CANCEL,
        &page.key("no-tombstone-slot"),
        "scene_task_history_limit",
    )
    .await?;
    assert_eq!(
        page.create(tab, "tombstone-0").await?["status"],
        "cancelled"
    );
    assert_eq!(
        tab.get(WORLD).await?["execution_runtime"]["diagnostics"]["outcomes"]["issued"],
        0
    );
    app.close().await;
    Ok(())
}

const ACTIVITY_FIXTURE: &str =
    include_str!("../../../docs/workstreams/A13_FIXTURES/activity_wire.json");

// Until PM freezes the extension, only the proposed create dispatch is mounted here.
// Every other endpoint, the auth middleware and all backing state are the application’s.
fn with_activity_adapter(app: Arc<Workstation>) -> Router {
    async fn create(
        State(app): State<Arc<Workstation>>,
        axum::Json(body): axum::Json<Value>,
    ) -> Response {
        let result = if body.get("activity_intent").is_some() {
            app.dispatch_companion_activity_scene_create(
                &app.motion_execution,
                &app.motion_scenes,
                &body,
                false, // The isolated adapter supplies an explicit fixture activity policy.
            )
            .await
        } else {
            app.dispatch_companion_scene(&app.motion_execution, &app.motion_scenes, "create", &body)
                .await
        };
        result.map(success).unwrap_or_else(api_error)
    }
    Router::new()
        .route("/api/companion/scene/create", axum::routing::post(create))
        .layer(DefaultBodyLimit::max(24000))
        .layer(middleware::from_fn_with_state(app.clone(), protect))
        .with_state(app.clone())
        .fallback_service(router(app))
}

struct TeachingFixture {
    _dir: tempfile::TempDir,
    app: Arc<Workstation>,
    server: Loopback,
    activity: Value,
    identity: Value,
    receipt: Value,
    calls: tokio::sync::mpsc::Receiver<crate::kimi::ScriptedSegmentRequest>,
    no_motion_calls: Box<dyn FnMut() -> bool + Send>,
}

impl TeachingFixture {
    async fn prepare() -> Result<Self> {
        let (dir, mut app, _, sid) = fixture()?;
        let host = Arc::get_mut(&mut app).unwrap();
        host.delivery_mode = DeliveryMode::Segments;
        let provider = Arc::get_mut(&mut host.provider).unwrap();
        let mut calls = provider.scripted_segments_for_test();
        provider.select_scripted_flash_for_test();
        let mut motion = provider.scripted_motion_for_test();
        let no_motion_calls = Box::new(move || {
            matches!(
                motion.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Empty)
            )
        });
        let activity =
            app.stores.lock().unwrap()["simulator"].session(&sid)?["activity_id"].clone();
        let server = Loopback::serve(with_activity_adapter(app.clone())).await?;
        let tab = &server.tab;
        let prior = tab.get(WORLD).await?["identity"].clone();
        let id = fields(&prior, json!({"activity_id":activity}));
        let nonce = "a13-synthetic-typed-turn";
        let turn = json!({"schema_version":2,"identity":id,"client_submission_id":nonce,
            "text":"请演示如何走近当前活动的红色积木。","input_origin":{"kind":"typed"},"auto_speak":false});
        let receipt = tab.post(&format!("sessions/{sid}/turns"), &turn).await?;
        assert_eq!(receipt["status"], "accepted");
        assert_eq!(receipt["kind"], "turn");
        let call = tokio::time::timeout(Duration::from_secs(8), calls.recv())
            .await?
            .ok_or_else(|| anyhow!("scripted teaching transport closed"))?;
        let rid = &receipt["request_id"];
        let eid = &receipt["event_id"];
        assert_eq!(call.request["request_id"], *rid);
        assert_eq!(call.request["context"]["current_user_event_id"], *eid);
        call.response.send(vec![
            json!({"schema_version":"1.0","type":"segment","request_id":rid,"sequence":0,
                "text":"请观察积木。","used_evidence_ids":[eid]}),
            json!({"schema_version":"1.0","type":"final_metadata","request_id":rid,"segment_count":1,
                "reply":{"schema_version":"1.0","request_id":rid,"teaching_move":"give_hint",
                    "task_update_candidates":[],"memory_candidates":[],"used_evidence_ids":[eid],"needs_clarification":false}}),
        ]).map_err(|_| anyhow!("teaching transport receiver closed"))?;
        let lookup = json!({"schema_version":2,"identity":id,"client_submission_id":nonce});
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let next = tab.post("learning/submissions/status", &lookup).await?;
                match next["teaching"]["state"].as_str() {
                    Some("completed") => return Ok::<_, anyhow::Error>(()),
                    Some("pending" | "claimed" | "sending") => {
                        tokio::time::sleep(Duration::from_millis(5)).await
                    }
                    _ => bail!("unexpected teaching terminal state"),
                }
            }
        })
        .await??;
        let identity = tab.get(WORLD).await?["identity"].clone();
        assert_eq!(identity["generation"], receipt["generation"]);
        Ok(Self {
            _dir: dir,
            app,
            server,
            activity,
            identity,
            receipt,
            calls,
            no_motion_calls,
        })
    }

    fn peer_context(&self) -> Value {
        json!({"base":self.server.tab.base,"activity_id":self.activity,"identity":self.identity,
            "opportunity_id":self.receipt["request_id"],
            "source":{"client_submission_id":self.receipt["client_submission_id"],"original_generation":self.receipt["original_generation"]},
            "source_event":{"request_id":self.receipt["request_id"],"event_id":self.receipt["event_id"],"event_version":self.receipt["event_version"]}})
    }

    fn assert_call_counts(&mut self) -> Result<()> {
        let stores = self.app.stores.lock().unwrap();
        assert_eq!(
            stores["simulator"]
                .one("SELECT count(*) AS n FROM submission_receipts_v2", [])?
                .unwrap()["n"],
            1
        );
        assert_eq!(
            stores["simulator"]
                .one("SELECT count(*) AS n FROM provider_runs", [])?
                .unwrap()["n"],
            1
        );
        assert_eq!(self.app.provider.status()["metrics"]["requests"], 1);
        assert!(matches!(
            self.calls.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
        assert!((self.no_motion_calls)());
        Ok(())
    }
}

#[tokio::test]
async fn a13_http_missing_target_and_untrusted_source_issue_zero_steps() -> Result<()> {
    use sha2::{Digest, Sha256};
    let mut f = TeachingFixture::prepare().await?;
    let tab = &f.server.tab;
    let mut page = ScenePage::register(tab, &f.activity, "bounded-target-page", None).await?;
    tab.post(BIND, &page.owner).await?;
    page.snapshot = scene("missing")?;
    page.snapshot["schema_version"] = json!("companion_scene_snapshot_room_v1");
    page.observe_scene(tab, 1).await?;
    let context = f.peer_context();
    let spec: Value = serde_json::from_str(ACTIVITY_FIXTURE)?;
    let body = fields(
        &page.owner,
        json!({"activity_intent":{
        "schema_version":spec["intent_version"],"opportunity_id":context["opportunity_id"],"source":context["source"],
        "expected_target":spec["expected_target"],"proposal":spec["proposal"]}}),
    );
    let key = page.key(&format!(
        "activity-{:x}",
        Sha256::digest(context["opportunity_id"].as_str().unwrap().as_bytes())
    ));
    let unauthenticated = tab
        .client
        .post(format!("{}/{CREATE}", tab.base))
        .json(&body)
        .send()
        .await?;
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);
    let mut wrong = body.clone();
    wrong["activity_intent"]["opportunity_id"] = json!("unrelated-opportunity");
    tab.reject(CREATE, &wrong, "scene_intent_source_unavailable")
        .await?;
    wrong = body.clone();
    wrong["expected_identity"]["generation"] = f.receipt["original_generation"].clone();
    tab.reject(CREATE, &wrong, "motion_identity_mismatch")
        .await?;
    wrong = body.clone();
    wrong["activity_intent"]["proposal"]["permit"] = json!("untrusted");
    tab.reject(CREATE, &wrong, "scene_fields").await?;
    tab.reject(CREATE, &body, "scene_target_missing").await?;
    tab.reject(SCENE_STATUS, &key, "scene_task_unknown").await?;
    tab.reject(SCENE_CLAIM, &key, "scene_task_unknown").await?;
    assert_eq!(
        tab.get(WORLD).await?["execution_runtime"]["diagnostics"]["outcomes"]["issued"],
        0
    );

    // The same proposal may be explicitly accepted once the actual target exists.
    page.snapshot = scene("clear")?;
    page.snapshot["schema_version"] = json!("companion_scene_snapshot_room_v1");
    page.snapshot["layout_revision"] = json!(3);
    page.observe_scene(tab, 2).await?;
    let created = tab.post(CREATE, &body).await?;
    assert_eq!(created["task_id"], key["task_id"]);
    assert_eq!(created["source_event"], context["source_event"]);
    assert_eq!(created["steps_issued"], 0);
    assert_eq!(created["completed_prefix"], json!([]));
    wrong = body.clone();
    wrong["activity_intent"]["proposal"]["skill"] = json!("approach_face");
    tab.reject(CREATE, &wrong, "scene_task_conflict").await?;
    let stopped = tab.post(SCENE_CANCEL, &key).await?;
    assert_eq!(stopped["status"], "cancelled");
    assert_eq!(tab.post(CREATE, &body).await?["status"], "cancelled");
    f.assert_call_counts()?;
    f.app.close().await;
    Ok(())
}

async fn renderer_peer(options: &Value) -> Result<Value> {
    let directory = tempfile::tempdir()?;
    let input = directory.path().join("input.json");
    let output = directory.path().join("verified.json");
    std::fs::write(&input, serde_json::to_vec(options)?)?;
    let driver = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/workstreams/A13_FIXTURES/scene_peer.test.mjs");
    let mut node = tokio::process::Command::new("node");
    node.args(["--test", "--test-reporter=tap"])
        .arg(driver)
        .env("A13_PEER_INPUT", input)
        .env("A13_PEER_REPORT", &output)
        .kill_on_drop(true);
    let result = tokio::time::timeout(Duration::from_secs(45), node.output()).await??;
    let tap = String::from_utf8_lossy(&result.stdout);
    ensure!(
        result.status.success(),
        "A13 peer exited {:?}: {tap}",
        result.status.code()
    );
    ensure!(
        tap.lines().any(|line| line == "# pass 1"),
        "renderer fixture did not execute"
    );
    let verified: Value = serde_json::from_slice(&std::fs::read(output)?)?;
    assert_eq!(verified["version"], "pro_a13_renderer_peer_v1");
    assert_eq!(verified["mode"], options["mode"]);
    assert_eq!(
        verified["renderer"],
        "three_cpu_objects_controlled_render_fence"
    );
    Ok(verified)
}

#[tokio::test]
async fn withdrawing_a_scene_input_stops_the_live_grant_before_another_poll() -> Result<()> {
    use crate::{
        companion::ActivitySceneCreate,
        store::{AnswerIdentity, ForgetConfirmationIntentV2},
    };
    let f = TeachingFixture::prepare().await?;
    let tab = &f.server.tab;
    let mut page = ScenePage::register(tab, &f.activity, "withdrawn-grant-page", None).await?;
    tab.post(BIND, &page.owner).await?;
    page.snapshot = scene("clear")?;
    page.snapshot["schema_version"] = json!("companion_scene_snapshot_room_v1");
    page.observe_scene(tab, 1).await?;
    let ctx = f.peer_context();
    let spec: Value = serde_json::from_str(ACTIVITY_FIXTURE)?;
    let request = ActivitySceneCreate::from_wire(&fields(
        &page.owner,
        json!({"activity_intent":{
        "schema_version":spec["intent_version"],"opportunity_id":ctx["opportunity_id"],"source":ctx["source"],
        "expected_target":spec["expected_target"],"proposal":spec["proposal"]}}),
    ))?;
    {
        let mut c1 = f.app.motion_execution.lock().unwrap();
        f.app
            .motion_scenes
            .lock()
            .unwrap()
            .create_activity(&request, &mut c1, Instant::now())?;
    }
    let tid = request.task_id();
    let grant = tab.post(SCENE_CLAIM, &page.key(&tid)).await?;
    assert_eq!(grant["status"], "awaiting_result");
    let identity: AnswerIdentity =
        serde_json::from_value(fields(&f.identity, json!({"activity_id":f.activity})))?;
    let target = s(&f.receipt, "event_id");
    let preview = f
        .app
        .preview_selective_forget(&identity, "withdraw_source", target)
        .await?;
    let confirmed = f
        .app
        .commit_forget_confirmation_v2(&ForgetConfirmationIntentV2 {
            schema_version: 2,
            identity,
            mode: "withdraw_source".into(),
            target_id: target.into(),
            confirmation_id: "withdraw-during-virtual-grant".into(),
            preview_digest: s(&preview, "preview_digest").into(),
        })
        .await?;
    assert_eq!(
        confirmed["runtime_cleanup"]["scene_tasks_cancelled"],
        json!([tid])
    );
    assert_eq!(
        confirmed["runtime_cleanup"]["scene_cancel_errors"],
        json!([])
    );
    {
        let mut c1 = f.app.motion_execution.lock().unwrap();
        let view = f.app.motion_scenes.lock().unwrap().status(
            &request.owner,
            &tid,
            &mut c1,
            Instant::now(),
        )?;
        assert_eq!(view["status"], "cancelled");
        assert_eq!(view["completed_prefix"], json!([]));
    }
    f.app.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires Node.js with the checked-in Three CPU renderer fixture"]
async fn a13_http_activity_turn_drives_three_roots_and_ordered_c1_receipts() -> Result<()> {
    let mut f = TeachingFixture::prepare().await?;
    let report = renderer_peer(&fields(&f.peer_context(), json!({"mode":"activity"}))).await?;
    let prefix = report["prefix"].as_array().unwrap();
    assert!(prefix.len() >= 3);
    assert_eq!(report["createCount"], 1);
    assert_eq!(report["claimCount"], prefix.len());
    assert!(report["frames"]["moved"].as_u64().unwrap() > 0);
    assert_eq!(
        report["receipts"],
        json!([{"sequence":1,"status":"started"},{"sequence":2,"status":"completed"}])
    );
    assert_eq!(
        f.server.tab.get(WORLD).await?["execution_runtime"]["diagnostics"]["outcomes"]["issued"],
        1
    );
    let rows = f.app.stores.lock().unwrap()["simulator"].rows(
        "SELECT e.event_id,o.source_event_id,o.request_id FROM scene_teaching_origins o
         JOIN events e ON e.event_id=o.demonstration_id",
        [],
    )?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["source_event_id"], f.receipt["event_id"]);
    assert_eq!(rows[0]["request_id"], f.receipt["request_id"]);
    f.assert_call_counts()?;
    f.app.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires Node.js with the checked-in Three CPU renderer fixture"]
async fn a13_http_product_stop_discards_an_already_issued_late_reply() -> Result<()> {
    let (_dir, app, _, sid) = fixture()?;
    let server = Loopback::serve(router(app.clone())).await?;
    let activity = app.stores.lock().unwrap()["simulator"].session(&sid)?["activity_id"].clone();
    let identity = server.tab.get(WORLD).await?["identity"].clone();
    let out = renderer_peer(
        &json!({"base":server.tab.base,"mode":"stop","activity_id":activity,"identity":identity}),
    )
    .await?;
    assert_eq!(out["frames"]["moved"], 0);
    assert!(out["frames"]["count"].as_u64().unwrap() > 0);
    assert_eq!(out["receipts"], json!([]));
    assert_eq!(out["prefix"], json!([]));
    assert_eq!(out["claimCount"], 1);
    assert_eq!(
        server.tab.get(WORLD).await?["execution_runtime"]["diagnostics"]["outcomes"]["issued"],
        0
    );
    app.close().await;
    Ok(())
}
