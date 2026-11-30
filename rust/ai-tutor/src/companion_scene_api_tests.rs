//! Real authenticated loopback HTTP, isolated SQLite learning state and the production
//! scene/C1 gateways. Synthetic peers submit explicit renderer observations and receipts.
use super::*;
use crate::companion::SceneRuntime;

const SCENE_FIXTURE: &str =
    include_str!("../../../docs/workstreams/A_SIM_FIXTURES/s1_scenes_v1.json");
const COOKIE: &str = "ai_tutor_local=synthetic-motion-token";
const BIND: &str = "companion/scene/bind";
const SCENE_OBSERVE: &str = "companion/scene/observe";
const CREATE: &str = "companion/scene/create";
const SCENE_CLAIM: &str = "companion/scene/claim";
const SCENE_CANCEL: &str = "companion/scene/cancel";
const FINISH: &str = "companion/scene/finish";
const SCENE_STATUS: &str = "companion/scene/status";
const WORLD: &str = "companion/world";
const REGISTER: &str = "companion/renderer/register";
const OBSERVE: &str = "companion/renderer/observe";
const CLAIM: &str = "companion/motion/claim";
const C1_CANCEL: &str = "companion/motion/execution/cancel";
const RECEIPT: &str = "companion/motion/receipt";
const STATUS: &str = "companion/motion/execution/status";

#[derive(Clone)]
struct ProposedSceneRoutes {
    app: Arc<Workstation>,
    scenes: Arc<Mutex<SceneRuntime>>,
    claim_entered: Arc<Notify>,
}

impl ProposedSceneRoutes {
    fn mount(app: Arc<Workstation>, claim_entered: Arc<Notify>) -> Router {
        let state = Self {
            app: app.clone(),
            scenes: Arc::default(),
            claim_entered,
        };
        Router::new()
            .route(
                "/api/companion/scene/{operation}",
                axum::routing::post(Self::scene),
            )
            .route(
                "/api/companion/motion/claim",
                axum::routing::post(Self::claim),
            )
            .route(
                "/api/companion/motion/execution/cancel",
                axum::routing::post(Self::cancel_c1),
            )
            .route(
                "/api/companion/renderer/observe",
                axum::routing::post(Self::observe),
            )
            .layer(DefaultBodyLimit::max(24000))
            .layer(middleware::from_fn_with_state(app.clone(), protect))
            .with_state(state)
            .fallback_service(router(app))
    }

    async fn scene(
        State(state): State<Self>,
        Path(operation): Path<String>,
        axum::Json(data): axum::Json<Value>,
    ) -> Response {
        if operation == "claim" {
            state.claim_entered.notify_one();
        }
        state
            .app
            .dispatch_companion_scene(
                &state.app.motion_execution,
                &state.scenes,
                &operation,
                &data,
            )
            .await
            .map(success)
            .unwrap_or_else(api_error)
    }

    async fn claim(State(state): State<Self>, axum::Json(data): axum::Json<Value>) -> Response {
        state
            .app
            .claim_companion_motion_with_scene(&state.app.motion_execution, &state.scenes, &data)
            .await
            .map(success)
            .unwrap_or_else(api_error)
    }

    async fn observe(State(state): State<Self>, axum::Json(data): axum::Json<Value>) -> Response {
        state
            .app
            .observe_companion_renderer_with_scene(
                &state.app.motion_execution,
                &state.scenes,
                &data,
            )
            .await
            .map(success)
            .unwrap_or_else(api_error)
    }

    async fn cancel_c1(State(state): State<Self>, axum::Json(data): axum::Json<Value>) -> Response {
        state
            .app
            .cancel_companion_execution_with_scene(
                &state.app.motion_execution,
                &state.scenes,
                &data,
            )
            .await
            .map(success)
            .unwrap_or_else(api_error)
    }
}

struct Loopback {
    tab: Tab,
    server: JoinHandle<std::io::Result<()>>,
}

#[derive(Clone)]
struct Tab {
    base: String,
    client: reqwest::Client,
}

impl Loopback {
    async fn serve(routes: Router) -> Result<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let base = format!("http://{}/api", listener.local_addr()?);
        let client = reqwest::Client::builder()
            .no_proxy()
            .pool_max_idle_per_host(0)
            .timeout(Duration::from_secs(8))
            .build()?;
        let server = tokio::spawn(async move { axum::serve(listener, routes).await });
        Ok(Self {
            tab: Tab { base, client },
            server,
        })
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        self.server.abort()
    }
}

impl Tab {
    async fn get(&self, path: &str) -> Result<Value> {
        let reply = self
            .client
            .get(format!("{}/{path}", self.base))
            .header("cookie", COOKIE)
            .send()
            .await?
            .error_for_status()?;
        Ok(reply.json().await?)
    }

    async fn result(&self, path: &str, data: &Value) -> Result<(StatusCode, Value)> {
        let reply = self
            .client
            .post(format!("{}/{path}", self.base))
            .header("cookie", COOKIE)
            .json(data)
            .send()
            .await?;
        Ok((reply.status(), reply.json().await?))
    }

    async fn post(&self, path: &str, data: &Value) -> Result<Value> {
        let (status, value) = self.result(path, data).await?;
        ensure!(status == StatusCode::OK, "{path}: HTTP {status}: {value}");
        Ok(value)
    }

    async fn reject(&self, path: &str, data: &Value, detail: &str) -> Result<()> {
        let (status, value) = self.result(path, data).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {value}");
        assert_eq!(value["detail"], detail, "{path}: {value}");
        Ok(())
    }
}

fn fields(base: &Value, extra: Value) -> Value {
    let mut copy = base.clone();
    copy.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    copy
}

struct ScenePage {
    owner: Value,
    c1: Value,
    goal: Value,
    snapshot: Value,
}

impl ScenePage {
    async fn register(
        tab: &Tab,
        activity: &Value,
        name: &str,
        replaces: Option<&Value>,
    ) -> Result<Self> {
        let fixture: Value = serde_json::from_str(SCENE_FIXTURE)?;
        let identity = tab.get(WORLD).await?["identity"].clone();
        let contract = "companion_motion_c1_v2";
        let mut registration = json!({
            "contract_version":contract, "expected_identity":identity,
            "renderer_instance_id":name,
            "rig":{"rig_id":"xiaoyu_lite","rig_version":"upper_limb_v1","named_actions":["wave"],
            "keyframes":{"kind":"single_arm_v1","sides":["left"]}}
        });
        if let Some(previous) = replaces {
            registration["replaces_renderer"] = previous.clone();
        }
        let registered = tab.post(REGISTER, &registration).await?;
        assert_eq!(registered["identity"], identity);
        assert_eq!(registered["renderer"]["renderer_instance_id"], name);
        let task = &fixture["task"];
        let owner = json!({"protocol_version":task["protocol_version"], "expected_identity":identity,
            "renderer":registered["renderer"],"scope":{"activity_id":activity},"backend":task["backend"]});
        let c1 = json!({"contract_version":contract,"expected_identity":identity,"renderer":registered["renderer"]});
        Ok(Self {
            owner,
            c1,
            goal: task["goal"].clone(),
            snapshot: fixture["scenes"]["facing"].clone(),
        })
    }

    fn key(&self, id: &str) -> Value {
        fields(&self.owner, json!({"task_id":id}))
    }

    fn c1_stop(&self, id: &str, reason: &str) -> Value {
        fields(&self.c1, json!({"request_id":id,"reason":reason}))
    }

    async fn create(&self, tab: &Tab, id: &str) -> Result<Value> {
        tab.post(CREATE, &fields(&self.key(id), json!({"goal":self.goal})))
            .await
    }

    async fn observe_scene(&self, tab: &Tab, sequence: u64) -> Result<()> {
        let snapshot = fields(&self.snapshot, json!({"observation_seq":sequence}));
        tab.post(
            SCENE_OBSERVE,
            &fields(&self.owner, json!({"snapshot":snapshot})),
        )
        .await?;
        Ok(())
    }

    async fn observe_c1(&self, tab: &Tab, sequence: u64, offset_x: f64) -> Result<Value> {
        let pose = &self.snapshot["robot"];
        let x = pose["x"].as_f64().unwrap() + offset_x;
        tab.post(
            OBSERVE,
            &fields(
                &self.c1,
                json!({"observation_seq":sequence,"position":[x,0,pose["z"]],
            "yaw_deg":pose["yaw_rad"].as_f64().unwrap().to_degrees()}),
            ),
        )
        .await
    }

    fn receipt(&self, execution: &Value, sequence: u64, status: &str) -> Value {
        fields(
            &self.c1,
            json!({"execution_id":execution["execution_id"],"receipt_seq":sequence,"status":status}),
        )
    }
}

// Run the very same requests through the A-owned test mount and, independently,
// the unmodified application's router after applying PM's two wiring patches.
async fn wave_and_stop_through_workstation(pm_router: bool) -> Result<()> {
    let (_dir, mut app, _, sid) = fixture()?;
    let mut calls = transport!(app);
    let before = app.stores.lock().unwrap()["simulator"].session(&sid)?;
    let routes = if pm_router {
        router(app.clone())
    } else {
        ProposedSceneRoutes::mount(app.clone(), Arc::default())
    };
    let server = Loopback::serve(routes).await?;
    let tab = &server.tab;
    let page = ScenePage::register(tab, &before["activity_id"], "scene-http-tab", None).await?;
    let unauthenticated = tab
        .client
        .post(format!("{}/{BIND}", tab.base))
        .json(&page.owner)
        .send()
        .await?;
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);
    let mut other_activity = page.owner.clone();
    other_activity["scope"]["activity_id"] = json!("different-activity");
    tab.reject(BIND, &other_activity, "scene_activity_mismatch")
        .await?;
    let mut old_identity = page.owner.clone();
    old_identity["expected_identity"]["generation"] = json!(
        page.owner["expected_identity"]["generation"]
            .as_u64()
            .unwrap()
            + 1
    );
    tab.reject(BIND, &old_identity, "motion_identity_mismatch")
        .await?;
    let binding = tab.post(BIND, &page.owner).await?;
    assert_eq!(binding["replay"], false);
    assert_eq!(binding["scope"], page.owner["scope"]);
    assert_eq!(binding["backend"], page.owner["backend"]);

    let task = page.key("verified-http-wave");
    assert_eq!(
        page.create(tab, "verified-http-wave").await?["status"],
        "queued"
    );
    tab.reject(
        SCENE_CANCEL,
        &fields(&other_activity, json!({"task_id":task["task_id"]})),
        "scene_activity_mismatch",
    )
    .await?;
    tab.reject(
        SCENE_CANCEL,
        &fields(&old_identity, json!({"task_id":task["task_id"]})),
        "motion_identity_mismatch",
    )
    .await?;
    let seq = page.snapshot["observation_seq"].as_u64().unwrap();
    page.observe_scene(tab, seq).await?;
    let planned = tab.post(SCENE_CLAIM, &task).await?;
    let step = &planned["step"];
    let step_id = step["step_id"].as_str().expect("scene-issued step");
    assert_eq!(step["kind"], "wave");
    assert_eq!(step["c1_request_id"], step_id);
    assert_eq!(step["requires_c1_claim"], true);
    assert_eq!(step["c1_plan"]["action"], "wave");
    assert_eq!(step["c1_plan"]["duration_ms"], 1200);
    assert_eq!(step["c1_plan"]["root_motion"]["kind"], "stay");
    assert_eq!(
        tab.post(SCENE_CLAIM, &task).await?["step"]["step_id"],
        step_id
    );
    let request = fields(&page.c1, json!({"request_id":step_id}));
    page.observe_c1(tab, 1, 0.0).await?;
    let grant = tab.post(CLAIM, &request).await?;
    assert_eq!(grant["request_id"], step_id);
    assert_eq!(grant["action"], "wave");
    assert_eq!(grant["actuator_execution"], false);
    assert_eq!(
        tab.post(RECEIPT, &page.receipt(&grant, 1, "started"))
            .await?["status"],
        "started"
    );
    let finish = fields(&task, json!({"step_id":step_id}));
    tab.reject(FINISH, &finish, "scene_wave_receipt_required")
        .await?;
    let completed_receipt = page.receipt(&grant, 2, "completed");
    assert_eq!(
        tab.post(RECEIPT, &completed_receipt).await?["status"],
        "completed"
    );
    assert_eq!(tab.post(RECEIPT, &completed_receipt).await?["replay"], true);
    tab.reject(FINISH, &finish, "scene_step_effect_pending")
        .await?;
    page.observe_scene(tab, seq + 1).await?;
    let result = tab.post(FINISH, &finish).await?;
    assert_eq!(result["status"], "completed");
    assert_eq!(result["actuator_execution"], false);
    assert_eq!(result["completed_prefix"].as_array().unwrap().len(), 1);
    let proof = &result["completed_prefix"][0];
    assert_eq!(proof["step_id"], step_id);
    assert_eq!(proof["source"], "c1_renderer_completed");
    assert_eq!(proof["c1_execution_id"], grant["execution_id"]);
    assert_eq!(proof["c1_receipt_seq"], 2);
    assert_eq!(proof["observation_seq"], seq + 1);
    assert_eq!(
        tab.post(FINISH, &finish).await?["completed_prefix"],
        result["completed_prefix"]
    );

    // Stopping an unissued second task must not disturb the already verified wave.
    let stopped_key = page.key("stopped-http-task");
    page.create(tab, "stopped-http-task").await?;
    let stopped = tab.post(SCENE_CANCEL, &stopped_key).await?;
    assert_eq!(stopped["status"], "cancelled");
    assert_eq!(stopped["steps_issued"], 0);
    assert!(stopped["step"].is_null());
    assert_eq!(tab.post(SCENE_CLAIM, &stopped_key).await?, stopped);
    assert_eq!(
        tab.post(SCENE_STATUS, &task).await?["completed_prefix"],
        result["completed_prefix"]
    );

    // Make an accepted C1 root depart and return within a second started wave.
    // The intermediate sample must remain decisive even though the last pose agrees.
    let moved_key = page.key("intermediate-root-departure");
    page.create(tab, "intermediate-root-departure").await?;
    page.observe_scene(tab, seq + 2).await?;
    let moving = tab.post(SCENE_CLAIM, &moved_key).await?;
    let moving_request = fields(&page.c1, json!({"request_id":moving["step"]["step_id"]}));
    page.observe_c1(tab, 2, 0.0).await?;
    let moving_grant = tab.post(CLAIM, &moving_request).await?;
    tab.post(RECEIPT, &page.receipt(&moving_grant, 1, "started"))
        .await?;
    let departure = page.observe_c1(tab, 3, 0.04).await?;
    assert_eq!(departure["scene_wave_revoked"], true);
    page.observe_c1(tab, 4, 0.0).await?;
    tab.reject(
        RECEIPT,
        &page.receipt(&moving_grant, 2, "completed"),
        "motion_execution_revoked",
    )
    .await?;
    assert_eq!(
        tab.post(STATUS, &moving_request).await?["status"],
        "revoked_unconfirmed"
    );
    let uncertain = tab.post(SCENE_STATUS, &moved_key).await?;
    assert_eq!(uncertain["status"], "unknown");
    assert_eq!(uncertain["reason"], "scene_c1_root_mismatch");
    assert_eq!(uncertain["completed_prefix"], json!([]));
    assert_eq!(
        tab.get(WORLD).await?["execution_runtime"]["diagnostics"]["outcomes"]["issued"],
        2
    );
    assert_eq!(
        app.stores.lock().unwrap()["simulator"].session(&sid)?,
        before
    );
    assert!(matches!(
        calls.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn s1_http_activity_scope_and_local_wave_require_current_observed_roots_and_c1_receipts()
-> Result<()> {
    wave_and_stop_through_workstation(false).await
}

#[tokio::test]
#[ignore = "apply sequence and scene PM wiring patches on isolated checkout"]
async fn s1_pm_patch_routes_scene_wave_and_stop_through_workstation() -> Result<()> {
    wave_and_stop_through_workstation(true).await?;
    c1_cancel_through_workstation(true).await
}

#[tokio::test]
async fn s1_http_cancel_preempts_queued_scene_claim_without_creating_a_c1_candidate() -> Result<()>
{
    let (_dir, mut app, _, sid) = fixture()?;
    let mut calls = transport!(app);
    let session = app.stores.lock().unwrap()["simulator"].session(&sid)?;
    let entered = Arc::new(Notify::new());
    let server = Loopback::serve(ProposedSceneRoutes::mount(app.clone(), entered.clone())).await?;
    let tab = &server.tab;
    let page = ScenePage::register(tab, &session["activity_id"], "scene-http-tab", None).await?;
    tab.post(BIND, &page.owner).await?;
    page.observe_scene(tab, page.snapshot["observation_seq"].as_u64().unwrap())
        .await?;
    let key = page.key("cancel-queued-claim");
    assert_eq!(
        page.create(tab, "cancel-queued-claim").await?["status"],
        "queued"
    );

    let control = app.control.lock().await;
    let other_tab = tab.clone();
    let other_key = key.clone();
    let pending = tokio::spawn(async move { other_tab.result(SCENE_CLAIM, &other_key).await });
    tokio::time::timeout(Duration::from_secs(3), entered.notified()).await?;
    let stopped =
        tokio::time::timeout(Duration::from_secs(3), tab.post(SCENE_CANCEL, &key)).await??;
    assert_eq!(stopped["status"], "cancelled");
    assert_eq!(stopped["completed_prefix"], json!([]));
    assert_eq!(stopped["steps_issued"], 0);
    assert!(!pending.is_finished());
    drop(control);
    let (code, readback) = tokio::time::timeout(Duration::from_secs(3), pending).await???;
    assert_eq!(code, StatusCode::OK, "{readback}");
    assert_eq!(readback, stopped);
    assert!(readback["step"].is_null());
    assert_eq!(tab.post(SCENE_CLAIM, &key).await?, stopped);
    assert_eq!(
        page.create(tab, "cancel-queued-claim").await?["status"],
        "cancelled"
    );
    let readback = tab.post(SCENE_STATUS, &key).await?;
    assert_eq!(readback, stopped);
    let diagnostics = &tab.get(WORLD).await?["execution_runtime"]["diagnostics"];
    assert_eq!(diagnostics["outcomes"]["issued"], 0);
    assert_eq!(diagnostics["capacity"]["request_ids"], 0);
    assert!(matches!(
        calls.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    app.close().await;
    Ok(())
}

async fn c1_cancel_through_workstation(pm_router: bool) -> Result<()> {
    let (_dir, mut app, _, sid) = fixture()?;
    let mut calls = transport!(app);
    let session = app.stores.lock().unwrap()["simulator"].session(&sid)?;
    let activity = &session["activity_id"];
    let routes = if pm_router {
        router(app.clone())
    } else {
        ProposedSceneRoutes::mount(app.clone(), Arc::default())
    };
    let server = Loopback::serve(routes).await?;
    let tab = &server.tab;

    let old = ScenePage::register(tab, activity, "first-page", None).await?;
    tab.post(BIND, &old.owner).await?;
    let reused_task = "same-task-on-both-pages";
    assert_eq!(old.create(tab, reused_task).await?["status"], "queued");
    let hidden = old.c1_stop("window-event", "hidden");
    let control = app.control.lock().await;
    let stopped_mount =
        tokio::time::timeout(Duration::from_secs(3), tab.post(C1_CANCEL, &hidden)).await??;
    drop(control);
    assert_eq!(stopped_mount["renderer_retired"], true);
    let old_task = tab.post(SCENE_STATUS, &old.key(reused_task)).await?;
    assert_eq!(old_task["status"], "cancelled");
    assert_eq!(old_task["steps_issued"], 0);
    assert!(old_task["unconfirmed_step"].is_null());

    let next = ScenePage::register(tab, activity, "second-page", Some(&old.c1["renderer"])).await?;
    assert!(
        next.c1["renderer"]["execution_epoch"].as_u64().unwrap()
            > old.c1["renderer"]["execution_epoch"].as_u64().unwrap()
    );
    tab.post(
        BIND,
        &fields(&next.owner, json!({"replaces_backend":old.owner})),
    )
    .await?;
    assert_eq!(next.create(tab, reused_task).await?["status"], "queued");
    let other_task = "still-queued";
    next.create(tab, other_task).await?;
    next.observe_scene(tab, next.snapshot["observation_seq"].as_u64().unwrap())
        .await?;
    let wave = tab.post(SCENE_CLAIM, &next.key(reused_task)).await?;
    let step = &wave["step"];
    let request_id = step["c1_request_id"].as_str().expect("prepared C1 wave ID");
    assert_eq!(step["step_id"], request_id);
    assert_eq!(step["c1_prepared"], true);
    let request = fields(&next.c1, json!({"request_id":request_id}));

    // The old tab knows the correct request ID and the learner has not changed.
    // Its stale mount cannot retire either the live scene or C1 candidate.
    tab.reject(
        C1_CANCEL,
        &old.c1_stop(request_id, "unmounted"),
        "motion_renderer_mismatch",
    )
    .await?;
    assert_eq!(
        tab.post(STATUS, &request).await?["status"],
        "candidate_ready"
    );
    let live = tab.post(SCENE_STATUS, &next.key(reused_task)).await?;
    assert_eq!(live["step"]["c1_request_id"], request_id);
    assert_eq!(live["status"], "awaiting_result");

    // A real scene task ID in the C1 request field is still a different owner.
    let unrelated = tab
        .post(C1_CANCEL, &next.c1_stop(other_task, "explicit_cancel"))
        .await?;
    assert_eq!(unrelated["renderer_retired"], false);
    assert_eq!(
        tab.post(SCENE_STATUS, &next.key(other_task)).await?["status"],
        "queued"
    );
    assert_eq!(
        tab.post(STATUS, &request).await?["status"],
        "candidate_ready"
    );
    let stop_wave = next.c1_stop(request_id, "explicit_cancel");
    let control = app.control.lock().await;
    let stopped =
        tokio::time::timeout(Duration::from_secs(3), tab.post(C1_CANCEL, &stop_wave)).await??;
    drop(control);
    assert_eq!(stopped["renderer_retired"], false);
    assert_eq!(stopped["status"], "retired");
    assert_eq!(stopped["request_id"], request_id);
    let cancelled = tab.post(SCENE_STATUS, &next.key(reused_task)).await?;
    assert_eq!(cancelled["status"], "cancelled");
    assert_eq!(cancelled["unconfirmed_step"]["step_id"], request_id);
    assert_eq!(cancelled["completed_prefix"], json!([]));
    assert!(cancelled["step"].is_null());
    assert_eq!(
        tab.post(SCENE_STATUS, &next.key(other_task)).await?["status"],
        "queued"
    );
    assert_eq!(
        tab.post(SCENE_CLAIM, &next.key(reused_task)).await?["steps_issued"],
        1
    );

    let retired = tab
        .post(C1_CANCEL, &next.c1_stop("window-event", "unmounted"))
        .await?;
    assert_eq!(retired["renderer_retired"], true);
    let final_queue = tab.post(SCENE_STATUS, &next.key(other_task)).await?;
    assert_eq!(final_queue["status"], "cancelled");
    assert_eq!(final_queue["steps_issued"], 0);
    assert!(final_queue["unconfirmed_step"].is_null());
    assert_eq!(
        tab.get(WORLD).await?["execution_runtime"]["diagnostics"]["outcomes"]["issued"],
        0
    );
    assert!(matches!(
        calls.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn s1_http_c1_cancel_scopes_prepared_waves_and_mount_retirement_to_the_exact_renderer()
-> Result<()> {
    c1_cancel_through_workstation(false).await
}
