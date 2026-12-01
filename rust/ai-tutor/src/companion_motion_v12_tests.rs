//! Shared production-parser vectors and authenticated loopback fault scenarios.
//! The HTTP peers inject renderer messages; only the model transport is scripted.
use super::*;
use crate::companion::{ReportedJointPose, StartPoseSnapshot, validate_arm_start};

const GOLDEN: &str = include_str!("../../../docs/workstreams/A_V12_FIXTURES/c1_v12_golden.json");
const COOKIE: &str = "ai_tutor_local=synthetic-motion-token";
const REGISTER: &str = "companion/renderer/register";
const OBSERVE: &str = "companion/renderer/observe";
const PLAN: &str = "companion/motion/plan";
const CLAIM: &str = "companion/motion/claim";
const RECEIPT: &str = "companion/motion/receipt";
const CANCEL: &str = "companion/motion/execution/cancel";
const STATUS: &str = "companion/motion/execution/status";
const WORLD: &str = "companion/world";
const SEQUENCE_PLAN: &str = "companion/motion/sequence/plan";
const SEQUENCE_CLAIM: &str = "companion/motion/sequence/claim";
const SEQUENCE_STATUS: &str = "companion/motion/sequence/status";
const SEQUENCE_CANCEL: &str = "companion/motion/sequence/cancel";

fn golden() -> Value {
    let suite: Value = serde_json::from_str(GOLDEN).expect("golden suite JSON");
    assert_eq!(suite["fixture_version"], "pro_a_c1_v12_golden_v1");
    suite
}

fn rows<'a>(suite: &'a Value, key: &str) -> &'a Vec<Value> {
    let cases = suite[key].as_array().expect("fixture case list");
    assert!(!cases.is_empty(), "empty fixture group {key}");
    cases
}

fn with_fields(base: &Value, extra: Value) -> Value {
    let mut result = base.clone();
    result
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    result
}

fn from_vector(base: &Value, case: &Value) -> Value {
    let mut value = base.clone();
    if let Some(path) = case["path"].as_str() {
        *value.pointer_mut(path).expect("existing fixture pointer") = case["value"].clone();
    }
    value
}

#[test]
fn v12_shared_f64_identity_candidate_pose_and_clock_vectors() -> Result<()> {
    let f = golden();
    for case in rows(&f, "identity_cases") {
        let value = with_fields(&f["identity"], case["set"].clone());
        assert_eq!(
            CompanionIdentity::from_wire(&value).is_ok(),
            case["accept"],
            "{case}"
        );
    }
    for case in rows(&f, "numbers") {
        let input: f64 = serde_json::from_str(s(case, "json"))?;
        assert_eq!(format!("{:016x}", input.to_bits()), case["bits"], "{case}");
        let rust_echo: f64 = serde_json::from_slice(&serde_json::to_vec(&input)?)?;
        assert_eq!(rust_echo.to_bits(), input.to_bits(), "{case}");
        let sent_by_js: f64 = serde_json::from_str(s(case, "browser_json"))?;
        assert_eq!(
            format!("{:016x}", sent_by_js.to_bits()),
            case["wire_bits"],
            "{case}"
        );
    }
    let v2 = &f["profiles"]["v2"];
    let v2_rig = ExecutionRig::from_wire(s(v2, "contract"), &v2["rig"])?;
    for case in rows(&f, "nonfinite_cases") {
        assert!(
            serde_json::from_str::<Value>(s(case, "token")).is_err(),
            "{case}"
        );
        let mut transmitted = f["arm_plan"].clone();
        transmitted["keyframes"][0]["joints"]["elbow_left"]["bend"] =
            serde_json::from_str(s(case, "browser_json"))?;
        assert!(v2_rig.validates_candidate(&transmitted).is_err(), "{case}");
    }
    for case in rows(&f, "plan_cases") {
        let profile = &f["profiles"][s(case, "profile")];
        let rig = ExecutionRig::from_wire(s(profile, "contract"), &profile["rig"])?;
        let plan = from_vector(&f[s(case, "base")], case);
        assert_eq!(
            rig.validates_candidate(&plan).is_ok(),
            case["accept"],
            "{case}"
        );
    }

    let owner = CompanionIdentity::from_wire(&f["identity"])?;
    let profile = &f["profiles"]["v2"];
    let mut kernel = MotionExecutionKernel::default();
    let registration = kernel.register(
        &owner,
        &registration(&f["identity"], profile, "gold-wire", None),
        Instant::now(),
    )?;
    let page = envelope(&f["identity"], profile, &registration);
    for case in rows(&f, "binding_cases") {
        let mut body = observe(&page, 1, None);
        body["expected_identity"] = with_fields(&f["identity"], case["identity_set"].clone());
        body["renderer"] = with_fields(&page["renderer"], case["renderer_set"].clone());
        let epoch = page["renderer"]["execution_epoch"].as_i64().unwrap()
            + case["epoch_delta"].as_i64().unwrap();
        body["renderer"]["execution_epoch"] = json!(epoch);
        assert_eq!(
            kernel.observe(&owner, &body, Instant::now()).is_ok(),
            case["accept"],
            "{case}"
        );
    }
    let rig = ExecutionRig::from_wire(s(profile, "contract"), &profile["rig"])?;
    let binding = RendererBinding::from_wire(&json!({
        "renderer_instance_id":"gold-wire","execution_epoch":9,"rig_version":"upper_limb_v1"
    }))?;
    let received = Instant::now() + Duration::from_millis(1000);
    let validate = |pose: &Value, at: Instant| -> Result<crate::companion::PoseBinding> {
        let sample = StartPoseSnapshot::new(
            &owner,
            &binding,
            1,
            ReportedJointPose::from_wire(pose)?,
            received,
        )?;
        validate_arm_start(&f["arm_plan"], &owner, &binding, &rig, 11, &sample, at)
    };
    for case in rows(&f, "pose_cases") {
        let pose = from_vector(&f["measured_pose"], case);
        let checked = validate(&pose, received);
        assert_eq!(checked.is_ok(), case["accept"], "{case}");
        if let Ok(proof) = checked {
            let expected = pose["joints"]["elbow_left"]["axes"]["bend"]
                .as_f64()
                .unwrap();
            assert_eq!(
                proof.start_angles["elbow_left"]["bend"].to_bits(),
                expected.to_bits(),
                "{case}"
            );
        }
    }
    for case in rows(&f, "age_cases") {
        let age = case["age_ms"].as_i64().unwrap();
        let delta = Duration::from_millis(age.unsigned_abs());
        let now = if age < 0 {
            received - delta
        } else {
            received + delta
        };
        assert_eq!(
            validate(&f["measured_pose"], now).is_ok(),
            case["accept"],
            "{case}"
        );
    }
    // At frame zero only the identical start angle is reachable. Generate adjacent
    // binary64 inputs; the production validator alone decides each verdict.
    let case = &f["ulp_neighborhood"];
    let original = f["measured_pose"]["joints"]["elbow_left"]["axes"]["bend"]
        .as_f64()
        .unwrap()
        .to_bits();
    let mut state = case["seed"].as_u64().unwrap() as u32;
    let radius = case["radius_ulp"].as_i64().unwrap();
    let mut accepted = 0u64;
    for trial in 0..case["trials"].as_u64().unwrap() {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        let offset = i64::from(state) % (2 * radius + 1) - radius;
        let mut pose = f["measured_pose"].clone();
        pose["joints"]["elbow_left"]["axes"]["bend"] =
            json!(f64::from_bits(original.checked_add_signed(offset).unwrap()));
        let snapshot = StartPoseSnapshot::new(
            &owner,
            &binding,
            1,
            ReportedJointPose::from_wire(&pose)?,
            received,
        )?;
        let result = validate_arm_start(
            &case["plan"],
            &owner,
            &binding,
            &rig,
            11,
            &snapshot,
            received,
        );
        assert_eq!(
            result.is_ok(),
            offset == 0,
            "seeded trial {trial}, ULP offset {offset}"
        );
        accepted += u64::from(result.is_ok());
    }
    assert_eq!(u64::from(state), case["final_state"].as_u64().unwrap());
    assert_eq!(accepted, case["expected_accepts"].as_u64().unwrap());
    Ok(())
}

struct Core {
    origin: String,
    server: JoinHandle<std::io::Result<()>>,
}

impl Core {
    async fn serve(app: Arc<Workstation>) -> Result<Self> {
        Self::serve_routes(router(app)).await
    }

    async fn serve_routes(routes: Router) -> Result<Self> {
        let socket = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let origin = format!("http://{}", socket.local_addr()?);
        let server = tokio::spawn(async move { axum::serve(socket, routes).await });
        Ok(Self { origin, server })
    }

    fn tab(&self) -> Result<Tab> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .pool_max_idle_per_host(0)
            .timeout(Duration::from_secs(8))
            .build()?;
        Ok(Tab {
            client,
            origin: self.origin.clone(),
        })
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.server.abort();
    }
}

// PM owns the production router. This test-only router mounts the proposed handlers with
// the real loopback/auth middleware; existing C1 endpoints still use the production router.
#[derive(Clone)]
struct ProposedSequenceRoutes {
    app: Arc<Workstation>,
    registry: Arc<Mutex<MotionSequenceRegistry>>,
    plan_entered: Arc<Notify>,
}

impl ProposedSequenceRoutes {
    async fn serve(app: Arc<Workstation>) -> Result<(Core, Arc<Notify>)> {
        let plan_entered = Arc::new(Notify::new());
        let state = Self {
            app: app.clone(),
            registry: Arc::default(),
            plan_entered: plan_entered.clone(),
        };
        let routes = Router::new()
            .route(
                "/api/companion/motion/sequence/{operation}",
                axum::routing::post(Self::sequence),
            )
            .route(
                "/api/companion/motion/receipt",
                axum::routing::post(Self::receipt),
            )
            .layer(DefaultBodyLimit::max(24000))
            .layer(middleware::from_fn_with_state(app.clone(), protect))
            .with_state(state)
            .fallback_service(router(app));
        Ok((Core::serve_routes(routes).await?, plan_entered))
    }

    async fn sequence(
        State(state): State<Self>,
        Path(operation): Path<String>,
        axum::Json(data): axum::Json<Value>,
    ) -> Response {
        let app = &state.app;
        let kernel = &app.motion_execution;
        let registry = &state.registry;
        let result = match operation.as_str() {
            "plan" => {
                state.plan_entered.notify_one();
                app.plan_companion_sequence(kernel, registry, &data).await
            }
            "claim" => app.claim_companion_sequence(kernel, registry, &data).await,
            "status" => app.status_companion_sequence(kernel, registry, &data).await,
            "cancel" => app.cancel_companion_sequence(kernel, registry, &data).await,
            _ => return StatusCode::NOT_FOUND.into_response(),
        };
        result.map(success).unwrap_or_else(api_error)
    }

    async fn receipt(State(state): State<Self>, axum::Json(data): axum::Json<Value>) -> Response {
        state
            .app
            .receipt_companion_motion_with_sequences(
                &state.app.motion_execution,
                &state.registry,
                &data,
            )
            .await
            .map(success)
            .unwrap_or_else(api_error)
    }
}

struct Tab {
    client: reqwest::Client,
    origin: String,
}

impl Tab {
    async fn raw(&self, path: &str, body: &Value) -> Result<reqwest::Response> {
        Ok(self
            .client
            .post(format!("{}/api/{path}", self.origin))
            .header("cookie", COOKIE)
            .json(body)
            .send()
            .await?)
    }

    async fn result(&self, path: &str, body: &Value) -> Result<(StatusCode, Value)> {
        let reply = self.raw(path, body).await?;
        Ok((reply.status(), reply.json().await?))
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        let (status, value) = self.result(path, body).await?;
        ensure!(status == StatusCode::OK, "{path}: HTTP {status}: {value}");
        Ok(value)
    }

    async fn reject(&self, path: &str, body: &Value, reason: &str) -> Result<()> {
        let (status, value) = self.result(path, body).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {value}");
        assert_eq!(value["detail"], reason, "{path}: {value}");
        Ok(())
    }

    async fn get(&self, path: &str) -> Result<Value> {
        let reply = self
            .client
            .get(format!("{}/api/{path}", self.origin))
            .header("cookie", COOKIE)
            .send()
            .await?
            .error_for_status()?;
        Ok(reply.json().await?)
    }

    async fn mount(
        &self,
        identity: &Value,
        profile: &Value,
        name: &str,
        replaces: Option<&Value>,
    ) -> Result<Value> {
        let data = registration(identity, profile, name, replaces);
        let result = self.post(REGISTER, &data).await?;
        assert_eq!(result["identity"], *identity);
        assert_eq!(result["rig"], profile["rig"]);
        assert_eq!(
            result["renderer"]["rig_version"],
            profile["rig"]["rig_version"]
        );
        Ok(envelope(identity, profile, &result))
    }
}

fn registration(identity: &Value, profile: &Value, id: &str, replaces: Option<&Value>) -> Value {
    let mut data = json!({"contract_version":profile["contract"],"expected_identity":identity,
        "renderer_instance_id":id,"rig":profile["rig"]});
    if let Some(previous) = replaces {
        data["replaces_renderer"] = previous["renderer"].clone();
    }
    data
}

fn envelope(identity: &Value, profile: &Value, reply: &Value) -> Value {
    json!({"contract_version":profile["contract"],"expected_identity":identity,"renderer":reply["renderer"]})
}

fn observe(page: &Value, seq: u64, pose: Option<&Value>) -> Value {
    let mut body = with_fields(
        page,
        json!({"observation_seq":seq,"position":[0,0,0.5],"yaw_deg":0}),
    );
    if let Some(pose) = pose {
        body["joint_pose"] = pose.clone();
    }
    body
}

fn assert_pose_bits(actual: &Value, expected: &Value) -> Result<()> {
    // Typed decoding checks the schema, owners, ownership epoch and exact joint/axis sets.
    assert_eq!(
        ReportedJointPose::from_wire(actual)?,
        ReportedJointPose::from_wire(expected)?
    );
    for (joint, sample) in expected["joints"].as_object().unwrap() {
        for (axis, angle) in sample["axes"].as_object().unwrap() {
            let actual_angle = actual["joints"][joint]["axes"][axis].as_f64().unwrap();
            assert_eq!(
                actual_angle.to_bits(),
                angle.as_f64().unwrap().to_bits(),
                "{joint}.{axis}"
            );
        }
    }
    Ok(())
}

fn claim(page: &Value, id: &str) -> Value {
    with_fields(page, json!({"request_id":id}))
}

fn receipt(page: &Value, grant: &Value, seq: u64, status: &str) -> Value {
    with_fields(
        page,
        json!({"execution_id":grant["execution_id"],"receipt_seq":seq,"status":status}),
    )
}

fn plan_request(page: &Value, id: &str, fallback: bool) -> Value {
    with_fields(
        page,
        json!({"request_id":id,"learner_id":page["expected_identity"]["learner_id"],
        "instruction":id,"allow_remote_fallback":fallback}),
    )
}

fn renamed(plan: &Value, id: &str) -> Value {
    with_fields(plan, json!({"plan_id":id}))
}

// The real provider/route decides admission, serialization and delivery. Waiting on
// the oneshot makes the local-model boundary an explicit interleaving point.
macro_rules! ready {
    ($tab:expr, $calls:ident, $page:expr, $candidate:expr) => {{
        let candidate: Value = $candidate;
        let id = s(&candidate, "plan_id");
        let body = plan_request($page, id, false);
        let mut planning = std::pin::pin!($tab.post(PLAN, &body));
        tokio::time::timeout(Duration::from_secs(8), async {
            let call = tokio::select! {
                call = $calls.recv() => call.ok_or_else(|| anyhow!("scripted model closed"))?,
                reply = &mut planning => bail!("plan ended before model: {reply:?}"),
            };
            let prompt: Value = serde_json::from_str(&call.user)?;
            ensure!(call.provider == "qwen_omni" && prompt["request_id"] == id);
            call.response
                .send(Ok(candidate.to_string()))
                .map_err(|_| anyhow!("model reply dropped"))?;
            let reply = planning.await?;
            ensure!(reply["execution"]["status"] == "candidate_ready", "{reply}");
            Ok::<_, anyhow::Error>(())
        })
        .await??
    }};
}

#[tokio::test]
async fn v12_http_cross_version_cas_and_late_old_tab_cancel() -> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let core = Core::serve(app.clone()).await?;
    let left = core.tab()?;
    let right = core.tab()?;
    let identity = left.get(WORLD).await?["identity"].clone();
    let f = golden();
    let (v1, v2) = (&f["profiles"]["v1"], &f["profiles"]["v2"]);
    let old = left.mount(&identity, v1, "old-wave-tab", None).await?;
    ready!(left, calls, &old, f["named_plan"].clone());
    left.post(OBSERVE, &observe(&old, 1, None)).await?;
    let original = left.post(CLAIM, &claim(&old, "gold-wave")).await?;
    left.post(RECEIPT, &receipt(&old, &original, 1, "started"))
        .await?;
    left.post(RECEIPT, &receipt(&old, &original, 2, "completed"))
        .await?;

    let b = registration(&identity, v2, "upper-b", Some(&old));
    let c = registration(&identity, v2, "upper-c", Some(&old));
    let (b, c) = tokio::try_join!(left.result(REGISTER, &b), right.result(REGISTER, &c))?;
    let (winner, loser) = if b.0.is_success() { (b, c) } else { (c, b) };
    assert_eq!(winner.0, StatusCode::OK, "{winner:?}");
    assert_eq!(
        loser,
        (
            StatusCode::BAD_REQUEST,
            json!({"detail":"motion_renderer_replace_mismatch"})
        )
    );
    let active = envelope(&identity, v2, &winner.1);
    let nod = with_fields(
        &f["named_plan"],
        json!({"plan_id":"new-owner","action":"nod"}),
    );
    ready!(right, calls, &active, nod);
    right.post(OBSERVE, &observe(&active, 1, None)).await?;
    let newer = claim(&active, "new-owner");
    let grant = right.post(CLAIM, &newer).await?;
    assert_eq!(grant["renderer"], active["renderer"]);

    let late_cancel = with_fields(&old, json!({"request_id":"new-owner","reason":"unmounted"}));
    left.reject(CANCEL, &late_cancel, "motion_renderer_mismatch")
        .await?;
    let mut wrong_identity = with_fields(
        &active,
        json!({"request_id":"new-owner","reason":"unmounted"}),
    );
    wrong_identity["expected_identity"]["generation"] =
        json!(identity["generation"].as_u64().unwrap() + 1);
    left.reject(CANCEL, &wrong_identity, "motion_identity_mismatch")
        .await?;
    let mut c2_identity = wrong_identity;
    c2_identity["expected_identity"] = with_fields(&identity, json!({"activity_id":"other"}));
    left.reject(CANCEL, &c2_identity, "companion_identity_fields")
        .await?;
    let stale_replace = registration(&identity, v1, "return-wave", Some(&old));
    left.reject(REGISTER, &stale_replace, "motion_renderer_replace_mismatch")
        .await?;
    let state = right.post(STATUS, &newer).await?;
    assert_eq!(state["status"], "authorized");
    assert_eq!(state["execution_id"], grant["execution_id"]);
    right
        .post(RECEIPT, &receipt(&active, &grant, 1, "started"))
        .await?;
    right
        .post(RECEIPT, &receipt(&active, &grant, 2, "completed"))
        .await?;

    let current = left
        .mount(&identity, v1, "return-wave", Some(&active))
        .await?;
    ready!(
        left,
        calls,
        &current,
        renamed(&f["named_plan"], "another-wave")
    );
    left.post(OBSERVE, &observe(&current, 1, None)).await?;
    let final_grant = left.post(CLAIM, &claim(&current, "another-wave")).await?;
    assert_eq!(final_grant["contract_version"], v1["contract"]);
    assert_eq!(final_grant["duration_ms"], 1200);
    assert_eq!(final_grant["status"], "authorized");
    assert!(calls.try_recv().is_err());
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn v12_http_one_owner_after_simultaneous_claims_and_lost_receipts() -> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let core = Core::serve(app.clone()).await?;
    let a = core.tab()?;
    let b = core.tab()?;
    let f = golden();
    let identity = a.get(WORLD).await?["identity"].clone();
    let page = a
        .mount(&identity, &f["profiles"]["v1"], "claim-race", None)
        .await?;
    for id in ["intent-a", "intent-b"] {
        ready!(a, calls, &page, renamed(&f["named_plan"], id));
    }
    a.post(OBSERVE, &observe(&page, 1, None)).await?;
    let left = claim(&page, "intent-a");
    let right = claim(&page, "intent-b");
    let (first, second) = tokio::try_join!(a.raw(CLAIM, &left), b.raw(CLAIM, &right))?;
    let (lost_grant, denied, winner) = if first.status().is_success() {
        (first, second, left)
    } else {
        (second, first, right)
    };
    assert_eq!(lost_grant.status(), StatusCode::OK);
    drop(lost_grant); // Nobody reads the authorization body; recover only from Core.
    assert_eq!(
        denied.json::<Value>().await?["detail"],
        "motion_execution_busy"
    );
    let first_read = a.post(STATUS, &winner).await?;
    assert_eq!(first_read["status"], "authorized");
    let grant = b.post(CLAIM, &winner).await?;
    assert_eq!(grant["replay"], true);
    assert_eq!(grant["execution_id"], first_read["execution_id"]);
    assert!(grant["lease_remaining_ms"].as_u64() <= first_read["lease_remaining_ms"].as_u64());

    for row in rows(&f, "receipt_order") {
        let body = receipt(
            &page,
            &grant,
            row["seq"].as_u64().unwrap(),
            s(row, "status"),
        );
        match s(row, "expect") {
            "accepted" => {
                let lost = a.raw(RECEIPT, &body).await?;
                assert_eq!(lost.status(), StatusCode::OK);
                drop(lost); // Deliberate loss after commit, before the client interprets the receipt.
            }
            "replay" => {
                let reply = b.post(RECEIPT, &body).await?;
                assert_eq!(reply["replay"], true);
                assert_eq!(reply["last_receipt"]["receipt_seq"], row["seq"]);
                assert_eq!(reply["status"], row["status"]);
                assert_eq!(reply["execution_id"], grant["execution_id"]);
            }
            code => a.reject(RECEIPT, &body, code).await?,
        }
    }
    let final_state = a.post(STATUS, &winner).await?;
    assert_eq!(final_state["status"], "completed");
    assert_eq!(final_state["source"], "browser_renderer_report");
    assert_eq!(final_state["actuator_execution"], false);
    a.reject(CLAIM, &winner, "motion_execution_terminal")
        .await?;
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn v12_http_restarted_workstation_refuses_old_binding_and_resumes_only_new_intent()
-> Result<()> {
    // The CI summary records the panic location. Attribute each HTTP refusal to
    // its own stage, including when the status is correct but the wire code differs.
    #[track_caller]
    fn rejected(stage: &str, (status, value): (StatusCode, Value), expected: &str) {
        assert_eq!(status, StatusCode::BAD_REQUEST, "{stage}");
        assert_eq!(value["detail"].as_str(), Some(expected), "{stage}");
    }

    let (dir, mut first, lid, sid) = fixture()?;
    let mut first_calls = transport!(first);
    let f = golden();
    let profile = &f["profiles"]["v1"];
    let core = Core::serve(first.clone()).await?;
    let old_tab = core.tab()?;
    let owner = old_tab.get(WORLD).await?["identity"].clone();
    let old = old_tab.mount(&owner, profile, "prior-boot", None).await?;
    ready!(
        old_tab,
        first_calls,
        &old,
        renamed(&f["named_plan"], "old-intent")
    );
    old_tab.post(OBSERVE, &observe(&old, 1, None)).await?;
    let prior_request = claim(&old, "old-intent");
    let prior = old_tab.post(CLAIM, &prior_request).await?;
    let old_end = receipt(&old, &prior, 2, "completed");
    old_tab
        .post(RECEIPT, &receipt(&old, &prior, 1, "started"))
        .await?;

    // Simulate abrupt loss of this Core, including the only execution kernel.
    // The database and learner survive. A graceful close would change generation.
    let previous = Arc::downgrade(&first);
    drop(old_tab);
    drop(core);
    drop(first);
    tokio::time::timeout(Duration::from_secs(5), async {
        while previous.upgrade().is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    let mut restarted =
        Workstation::new(dir.path().to_path_buf(), "synthetic-motion-token".into())?;
    let mut calls = transport!(restarted);
    let next_core = Core::serve(restarted.clone()).await?;
    let client = next_core.tab()?;
    let selected = client
        .post("sessions", &json!({"learner_id":lid,"resume":true}))
        .await?;
    assert_eq!(selected["session_id"], sid);
    let empty = client.get(WORLD).await?;
    assert_eq!(empty["identity"], owner); // Old requests are refused even under the exact same learning identity.
    assert!(empty["virtual"]["renderer_binding"].is_null());
    assert!(empty["virtual"]["active_plan"].is_null());
    let recovery = &empty["execution_runtime"]["recovery"];
    assert_eq!(recovery["last_outcome"], "unknown");
    assert_eq!(recovery["next_action"], "register_fresh");
    assert_eq!(recovery["automatic_replay"], false);
    rejected(
        "old claim before fresh registration",
        client.result(CLAIM, &prior_request).await?,
        "motion_renderer_unregistered",
    );
    rejected(
        "old receipt before fresh registration",
        client.result(RECEIPT, &old_end).await?,
        "motion_renderer_unregistered",
    );
    let archived = client.post(STATUS, &prior_request).await?;
    assert_eq!(archived["read_only"], true);
    assert_eq!(archived["can_execute"], false);
    assert_eq!(archived["automatic_replay"], false);
    assert_eq!(archived["lease_remaining_ms"], 0);
    assert_eq!(archived["status"], "unknown");
    assert_eq!(archived["reason"], "motion_core_restarted");
    assert_eq!(archived["last_receipt"]["receipt_seq"], 1);
    assert_eq!(archived["last_receipt"]["status"], "started");
    assert_eq!(
        archived["last_receipt"]["source"],
        "browser_renderer_report"
    );
    use sha2::{Digest, Sha256};
    assert_eq!(
        archived["execution_digest"],
        format!("{:x}", Sha256::digest(s(&prior, "execution_id").as_bytes()))
    );
    assert!(archived.get("execution_id").is_none() && archived.get("plan").is_none());
    let stale_predecessor = registration(&owner, profile, "after-boot", Some(&old));
    rejected(
        "register using the previous Core's predecessor",
        client.result(REGISTER, &stale_predecessor).await?,
        "motion_renderer_replace_mismatch",
    );

    let active = client.mount(&owner, profile, "after-boot", None).await?;
    // The restarted Core has only the previous execution fact and a conservative
    // resource wait. A fresh mount has no authority over the old credential.
    let prior_id_on_new_renderer = claim(&active, "old-intent");
    rejected(
        "fresh renderer cannot read previous renderer's execution",
        client.result(STATUS, &prior_id_on_new_renderer).await?,
        "motion_candidate_unknown",
    );
    rejected(
        "old receipt after fresh registration",
        client.result(RECEIPT, &old_end).await?,
        "motion_renderer_mismatch",
    );
    ready!(
        client,
        calls,
        &active,
        renamed(&f["named_plan"], "new-intent")
    );
    client.post(OBSERVE, &observe(&active, 1, None)).await?;
    let new_claim = claim(&active, "new-intent");
    rejected(
        "new intent while prior execution may still hold the resource",
        client.result(CLAIM, &new_claim).await?,
        "scene_resources_busy",
    );
    tokio::time::sleep(Duration::from_secs(5)).await;
    rejected(
        "new intent with only the observation taken before release",
        client.result(CLAIM, &new_claim).await?,
        "scene_observation_after_release_required",
    );
    client.post(OBSERVE, &observe(&active, 2, None)).await?;
    // Status looks up the exact original renderer. Admission also checks whether
    // this learning identity already used the request ID in an earlier Core.
    rejected(
        "fresh renderer cannot claim the previous Core's request ID",
        client.result(CLAIM, &prior_id_on_new_renderer).await?,
        "motion_request_id_used",
    );
    let grant = client.post(CLAIM, &new_claim).await?;
    assert_ne!(grant["execution_id"], prior["execution_id"]);
    client
        .post(RECEIPT, &receipt(&active, &grant, 1, "started"))
        .await?;
    let end = client
        .post(RECEIPT, &receipt(&active, &grant, 2, "completed"))
        .await?;
    assert_eq!(end["status"], "completed");
    assert_eq!(end["request_id"], "new-intent");
    assert!(calls.try_recv().is_err());
    restarted.close().await;
    Ok(())
}

#[tokio::test]
async fn v12_http_invalid_observe_does_not_consume_sequence_and_failed_claim_preserves_pose()
-> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let core = Core::serve(app.clone()).await?;
    let reader = core.tab()?;
    let renderer = core.tab()?;
    let f = golden();
    let identity = reader.get(WORLD).await?["identity"].clone();
    let page = renderer
        .mount(&identity, &f["profiles"]["v2"], "pose-tab", None)
        .await?;
    let measured = &f["measured_pose"];
    renderer
        .post(OBSERVE, &observe(&page, 1, Some(measured)))
        .await?;
    ready!(renderer, calls, &page, f["arm_plan"].clone());
    let request = claim(&page, "gold-arm");
    let (status, rejection) = renderer.result(CLAIM, &request).await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        matches!(
            s(&rejection, "detail"),
            "motion_start_pose_preempted" | "motion_start_pose_stale"
        ),
        "{rejection}"
    );

    let mut malformed = measured.clone();
    malformed["joints"]["elbow_left"]["axes"]["bend"] = json!(-1);
    renderer
        .reject(
            OBSERVE,
            &observe(&page, 2, Some(&malformed)),
            "motion_joint_pose_angle",
        )
        .await?;
    let before = reader.get(WORLD).await?;
    assert_eq!(before["virtual"]["observation"]["observation_seq"], 1);
    assert_pose_bits(&before["virtual"]["observation"]["joint_pose"], measured)?;

    // This is a legal measured joint value, beyond the first target's speed budget.
    let mut unreachable = measured.clone();
    unreachable["joints"]["elbow_left"]["axes"]["bend"] = json!(110.0);
    unreachable["joints"]["shoulder_left"]["axes"]["swing"] = json!(-0.0);
    let corrected = observe(&page, 2, Some(&unreachable));
    let accepted = renderer.post(OBSERVE, &corrected).await?;
    assert_pose_bits(&accepted["observation"]["joint_pose"], &unreachable)?;
    assert_eq!(accepted["replay"], false);
    renderer
        .reject(CLAIM, &request, "motion_start_pose_speed")
        .await?;
    let after = reader.get(WORLD).await?;
    assert_eq!(after["virtual"]["observation"]["observation_seq"], 2);
    assert_pose_bits(&after["virtual"]["observation"]["joint_pose"], &unreachable)?;
    assert!(after["virtual"]["active_plan"].is_null());
    let replay = renderer.post(OBSERVE, &corrected).await?;
    assert_eq!(replay["replay"], true);
    assert_pose_bits(&replay["observation"]["joint_pose"], &unreachable)?;
    assert_eq!(
        reader.post(STATUS, &request).await?["status"],
        "candidate_ready"
    );
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn v12_http_scoped_cancel_while_control_queued_prohibits_provider_fallback() -> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let core = Core::serve(app.clone()).await?;
    let planner = core.tab()?;
    let other = core.tab()?;
    let f = golden();
    let owner = planner.get(WORLD).await?["identity"].clone();
    let page = planner
        .mount(&owner, &f["profiles"]["v1"], "queued-stop", None)
        .await?;
    let request = plan_request(&page, "queue-race", true);
    let pending = tokio::spawn(async move { planner.result(PLAN, &request).await });
    let call = tokio::time::timeout(Duration::from_secs(5), calls.recv())
        .await?
        .ok_or_else(|| anyhow!("scripted provider closed before planning"))?;
    assert_eq!(call.provider, "qwen_omni");
    let control = app.control.lock().await;
    let stop = with_fields(
        &page,
        json!({"request_id":"queue-race","reason":"explicit_cancel"}),
    );
    let ack = tokio::time::timeout(Duration::from_secs(3), other.post(CANCEL, &stop)).await??;
    assert_eq!(ack["planning_cancelled"], true);
    assert_eq!(ack["status"], "retired");
    let _ = call
        .response
        .send(Err(anyhow!("synthetic local model failure")));
    let result = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::select! {
            response = pending => response?,
            fallback = calls.recv() => bail!("unexpected provider after cancellation: {:?}", fallback.map(|call| call.provider)),
        }
    }).await??;
    assert_eq!(
        result,
        (
            StatusCode::BAD_REQUEST,
            json!({"detail":"foreground_cancelled"})
        )
    );
    assert!(calls.try_recv().is_err());
    drop(control);
    let state = other.post(STATUS, &claim(&page, "queue-race")).await?;
    assert_eq!(state["status"], "retired");
    assert_eq!(state["executed"], false);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn v12_http_opt_in_selection_refuses_unsupported_work_before_model_or_reservation()
-> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let core = Core::serve(app.clone()).await?;
    let tab = core.tab()?;
    let f = golden();
    let bootstrap = tab.get(WORLD).await?;
    let advertised = &bootstrap["execution_runtime"]["capabilities"];
    assert_eq!(
        advertised["schema_version"],
        "motion_execution_capabilities_v1"
    );
    assert_eq!(
        advertised["default_contract"],
        f["profiles"]["v1"]["contract"]
    );
    let v1 = tab.get("state").await?["capabilities"]["companion_motion"].clone();
    assert_eq!(
        v1["contract_revision"],
        "1bc9998b301e8b92f8dd75f3c5e967f8395df936"
    );
    assert_eq!(v1["contract_version"], f["profiles"]["v1"]["contract"]);
    let owner = &bootstrap["identity"];
    let old = tab
        .mount(owner, &f["profiles"]["v1"], "frozen-v1", None)
        .await?;
    let selection = |value: Value| json!({"schema_version":"motion_intent_v1","intent":value});
    let select = |page: &Value, value: Value| {
        with_fields(
            &plan_request(page, "same-slot", false),
            json!({"selection":value}),
        )
    };
    tab.reject(
        PLAN,
        &select(&old, selection(json!({"named":"wave"}))),
        "motion_selection_requires_v2",
    )
    .await?;
    tab.reject(
        STATUS,
        &claim(&old, "same-slot"),
        "motion_candidate_unknown",
    )
    .await?;

    let mut profile = f["profiles"]["v2"].clone();
    profile["rig"]["named_actions"] = json!(["nod"]);
    profile["rig"]["keyframes"]["sides"] = json!(["left"]);
    let page = tab
        .mount(owner, &profile, "upper-subset", Some(&old))
        .await?;
    for (intent, code) in [
        (json!({"named":"think"}), "motion_intent_unsupported"),
        (json!({"single_arm":"right"}), "motion_intent_unsupported"),
        (
            json!({"single_arm":"left","named":"nod"}),
            "motion_intent_schema",
        ),
    ] {
        tab.reject(PLAN, &select(&page, selection(intent)), code)
            .await?;
    }
    let mut mismatch = plan_request(&page, "same-slot", false);
    mismatch["contract_version"] = f["profiles"]["v1"]["contract"].clone();
    tab.reject(PLAN, &mismatch, "motion_contract_version")
        .await?;
    tab.reject(
        STATUS,
        &claim(&page, "same-slot"),
        "motion_candidate_unknown",
    )
    .await?;
    assert!(calls.try_recv().is_err());
    let intended = select(&page, selection(json!({"named":"nod"})));
    let mut accepted = std::pin::pin!(tab.post(PLAN, &intended));
    let call = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::select! {
            call = calls.recv() => Ok(call.expect("model call")),
            reply = &mut accepted => bail!("selected plan ended before model: {reply:?}"),
        }
    })
    .await??;
    let prompt: Value = serde_json::from_str(&call.user)?;
    assert_eq!(
        prompt["context"]["motion_execution_contract"]["selected_intent"],
        json!({"named":"nod"})
    );
    let nod = with_fields(
        &f["named_plan"],
        json!({"plan_id":"same-slot","action":"nod"}),
    );
    call.response.send(Ok(nod.to_string())).unwrap();
    assert_eq!(accepted.await?["execution"]["status"], "candidate_ready");
    assert!(calls.try_recv().is_err());
    app.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires Node for the production B transport; use the exact acceptance case"]
async fn v12_http_real_b_serializer_retries_dropped_acknowledgements() -> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let core = Core::serve(app.clone()).await?;
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/workstreams/A_v12_contract_check.mjs");
    let mut node = tokio::process::Command::new("node");
    node.arg(script)
        .arg("--core")
        .arg(&core.origin)
        .kill_on_drop(true);
    let process = async {
        let result = node.output().await?;
        ensure!(
            result.status.success(),
            "Node transport failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let report: Value = serde_json::from_slice(&result.stdout)?;
        ensure!(
            report["passed"].as_array().is_some_and(|cases| cases
                .iter()
                .any(|case| case == "core/transport-ambiguous-retries-and-receipt-order")),
            "Node did not execute the core scenario: {report}"
        );
        Ok::<_, anyhow::Error>(())
    };
    let model = async {
        let call = calls
            .recv()
            .await
            .ok_or_else(|| anyhow!("scripted model closed"))?;
        let prompt: Value = serde_json::from_str(&call.user)?;
        ensure!(call.provider == "qwen_omni" && prompt["request_id"] == "gold-arm");
        call.response
            .send(Ok(golden()["arm_plan"].to_string()))
            .map_err(|_| anyhow!("model response dropped"))?;
        Ok(())
    };
    tokio::time::timeout(Duration::from_secs(15), async {
        tokio::try_join!(process, model)
    })
    .await??;
    assert!(calls.try_recv().is_err());
    app.close().await;
    Ok(())
}

fn sequence_envelope(page: &Value, id: &str) -> Value {
    with_fields(
        page,
        json!({"sequence_version":"companion_motion_sequence_v1","sequence_id":id}),
    )
}

fn sequence_request(group: &Value) -> Value {
    with_fields(
        group,
        json!({"allow_remote_fallback":true,"nodes":[
            {"instruction":"点头","intent":{"named":"nod"}},
            {"instruction":"挥手","intent":{"named":"wave"}}
        ]}),
    )
}

fn group_claim(group: &Value, index: usize) -> Value {
    with_fields(group, json!({"segment_index":index}))
}

fn group_stop(group: &Value) -> Value {
    with_fields(group, json!({"reason":"explicit_cancel"}))
}

// Each script reply uses the actual private ID issued by the provider route. Keeping the
// sender lets the other TCP peer inspect cancellation/replay while the model is in flight.
macro_rules! next_group_model {
    ($calls:ident, $expected:expr) => {{
        let call = tokio::time::timeout(Duration::from_secs(5), $calls.recv()).await?
            .ok_or_else(|| anyhow!("scripted model closed before sequence node"))?;
        let prompt: Value = serde_json::from_str(&call.user)?;
        assert_eq!(call.provider, "qwen_omni");
        assert_eq!(prompt["context"]["motion_execution_contract"]["selected_intent"], json!({"named":$expected}));
        (call.response, s(&prompt, "request_id").to_owned())
    }};
}

fn answer_named(
    response: tokio::sync::oneshot::Sender<Result<String>>,
    id: &str,
    action: &str,
) -> Result<()> {
    let plan = with_fields(
        &golden()["named_plan"],
        json!({"plan_id":id,"action":action}),
    );
    response
        .send(Ok(plan.to_string()))
        .map_err(|_| anyhow!("scripted model reply dropped"))
}

fn begin_group(core: &Core, request: &Value) -> Result<JoinHandle<Result<(StatusCode, Value)>>> {
    let transport = core.tab()?;
    let body = request.clone();
    Ok(tokio::spawn(async move {
        transport.result(SEQUENCE_PLAN, &body).await
    }))
}

#[tokio::test]
async fn v12_http_proposed_sequence_claim_replay_and_receipt_prefix_survive_replacement()
-> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let (core, _) = ProposedSequenceRoutes::serve(app.clone()).await?;
    let first = core.tab()?;
    let second = core.tab()?;
    let identity = first.get(WORLD).await?["identity"].clone();
    let profile = &golden()["profiles"]["v2"];
    let old = first
        .mount(&identity, profile, "old-sequence", None)
        .await?;
    let group = sequence_envelope(&old, "same-group-id");
    let request = sequence_request(&group);
    let unauthorized = first
        .client
        .post(format!("{}/api/{SEQUENCE_PLAN}", core.origin))
        .json(&request)
        .send()
        .await?;
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    let pending = begin_group(&core, &request)?;
    let (first_reply, first_model_id) = next_group_model!(calls, "nod");
    let readback = second.post(SEQUENCE_PLAN, &request).await?;
    assert_eq!(readback["status"], "planning");
    assert_eq!(readback["readback"], true);
    assert_eq!(readback["replay"], false);
    let mut conflict = request.clone();
    conflict["nodes"][1]["instruction"] = json!("另一条指令");
    second
        .reject(SEQUENCE_PLAN, &conflict, "motion_sequence_id_conflict")
        .await?;
    answer_named(first_reply, &first_model_id, "nod")?;
    let (second_reply, second_model_id) = next_group_model!(calls, "wave");
    assert_ne!(first_model_id, second_model_id);
    second
        .reject(
            CLAIM,
            &claim(&old, &first_model_id),
            "motion_candidate_retired",
        )
        .await?;
    answer_named(second_reply, &second_model_id, "wave")?;
    let (code, prepared) = pending.await??;
    assert_eq!(code, StatusCode::OK, "{prepared}");
    assert_eq!(prepared["status"], "awaiting_observation");
    assert_eq!(prepared["next_plan"]["action"], "nod");
    assert_eq!(prepared["replay"], false);
    let accepted_replay = second.post(SEQUENCE_PLAN, &request).await?;
    assert_eq!(accepted_replay["replay"], true);
    assert_eq!(accepted_replay["next_plan"], prepared["next_plan"]);
    second
        .reject(
            SEQUENCE_CLAIM,
            &group_claim(&group, 1),
            "motion_sequence_segment_order",
        )
        .await?;
    let external_child_id = s(&prepared["next_plan"], "plan_id");
    second
        .reject(
            CLAIM,
            &claim(&old, external_child_id),
            "motion_candidate_unknown",
        )
        .await?;

    first.post(OBSERVE, &observe(&old, 1, None)).await?;
    let active = first.post(SEQUENCE_CLAIM, &group_claim(&group, 0)).await?;
    let grant = &active["segment"];
    first
        .post(RECEIPT, &receipt(&old, grant, 1, "started"))
        .await?;
    let claimed_again = second.post(SEQUENCE_CLAIM, &group_claim(&group, 0)).await?;
    assert_eq!(
        claimed_again["segment"]["execution_id"],
        grant["execution_id"]
    );
    assert_eq!(claimed_again["segment"]["replay"], true);
    // Discard the accepted completion response. No group status/claim reconciles it before remount.
    let final_receipt = first
        .raw(RECEIPT, &receipt(&old, grant, 2, "completed"))
        .await?;
    assert_eq!(final_receipt.status(), StatusCode::OK);
    drop(final_receipt);

    // Replace the kernel's most recent action with another real C1 completion. The sequence
    // must have recorded its own prefix when it accepted the earlier receipt.
    ready!(
        first,
        calls,
        &old,
        renamed(&golden()["named_plan"], "unrelated-action")
    );
    first.post(OBSERVE, &observe(&old, 2, None)).await?;
    let unrelated = first.post(CLAIM, &claim(&old, "unrelated-action")).await?;
    assert_ne!(unrelated["execution_id"], grant["execution_id"]);
    first
        .post(RECEIPT, &receipt(&old, &unrelated, 1, "started"))
        .await?;
    first
        .post(RECEIPT, &receipt(&old, &unrelated, 2, "completed"))
        .await?;

    let new = second
        .mount(&identity, profile, "new-sequence", Some(&old))
        .await?;
    let new_group = sequence_envelope(&new, "same-group-id");
    let new_request = sequence_request(&new_group);
    let pending = begin_group(&core, &new_request)?;
    let (reply, id) = next_group_model!(calls, "nod");
    let archived = first.post(SEQUENCE_STATUS, &group).await?;
    assert_eq!(archived["archived"], true);
    assert_eq!(archived["status"], "retired");
    assert_eq!(archived["completed_prefix"], 1);
    assert_eq!(
        archived["completed_segments"][0]["execution_id"],
        grant["execution_id"]
    );
    assert_eq!(archived["completed_segments"][0]["receipt_seq"], 2);
    assert!(archived["next_plan"].is_null());
    first
        .reject(
            SEQUENCE_CANCEL,
            &group_stop(&group),
            "motion_renderer_mismatch",
        )
        .await?;
    assert_eq!(
        second.post(SEQUENCE_STATUS, &new_group).await?["status"],
        "planning"
    );
    answer_named(reply, &id, "nod")?;
    let (reply, id) = next_group_model!(calls, "wave");
    answer_named(reply, &id, "wave")?;
    let (code, new_ready) = pending.await??;
    assert_eq!(code, StatusCode::OK, "{new_ready}");
    assert_eq!(new_ready["completed_prefix"], 0);
    second.post(OBSERVE, &observe(&new, 1, None)).await?;
    let current = second
        .post(SEQUENCE_CLAIM, &group_claim(&new_group, 0))
        .await?;
    let current_grant = &current["segment"];
    assert_ne!(current_grant["execution_id"], grant["execution_id"]);
    second
        .post(RECEIPT, &receipt(&new, current_grant, 1, "started"))
        .await?;
    second
        .post(RECEIPT, &receipt(&new, current_grant, 2, "completed"))
        .await?;
    let next = second.post(SEQUENCE_STATUS, &new_group).await?;
    assert_eq!(next["completed_prefix"], 1);
    assert_eq!(next["next_plan"]["action"], "wave");
    second
        .reject(
            SEQUENCE_CLAIM,
            &group_claim(&new_group, 1),
            "motion_sequence_observation_required",
        )
        .await?;
    second.post(OBSERVE, &observe(&new, 2, None)).await?;
    let last = second
        .post(SEQUENCE_CLAIM, &group_claim(&new_group, 1))
        .await?;
    let last_grant = &last["segment"];
    second
        .post(RECEIPT, &receipt(&new, last_grant, 1, "started"))
        .await?;
    let cancelled = second
        .post(SEQUENCE_CANCEL, &group_stop(&new_group))
        .await?;
    assert_eq!(cancelled["status"], "revoked_unconfirmed");
    assert_eq!(cancelled["completed_prefix"], 1);
    let interrupted = with_fields(
        &receipt(&new, last_grant, 2, "interrupted"),
        json!({"reason":"explicit_cancel"}),
    );
    second.post(RECEIPT, &interrupted).await?;
    let final_view = second.post(SEQUENCE_PLAN, &new_request).await?;
    assert_eq!(final_view["replay"], true);
    assert_eq!(final_view["status"], "interrupted");
    assert_eq!(final_view["completed_segments"], next["completed_segments"]);
    assert!(final_view["next_plan"].is_null());
    assert!(calls.try_recv().is_err());
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn v12_http_proposed_sequence_cancel_preempts_queued_group_before_any_model() -> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let (core, entered) = ProposedSequenceRoutes::serve(app.clone()).await?;
    let tab = core.tab()?;
    let identity = tab.get(WORLD).await?["identity"].clone();
    let page = tab
        .mount(&identity, &golden()["profiles"]["v2"], "queued-group", None)
        .await?;
    let group = sequence_envelope(&page, "explicit-stop-first");
    let request = sequence_request(&group);
    let control = app.control.lock().await;
    let pending = begin_group(&core, &request)?;
    tokio::time::timeout(Duration::from_secs(3), entered.notified()).await?;
    let stopped = tokio::time::timeout(
        Duration::from_secs(3),
        tab.post(SEQUENCE_CANCEL, &group_stop(&group)),
    )
    .await??;
    assert_eq!(stopped["status"], "retired");
    assert_eq!(stopped["completed_prefix"], 0);
    assert_eq!(stopped["reason"], "explicit_cancel");
    assert!(!pending.is_finished());
    drop(control);
    let (code, failure) = tokio::select! {
        pending = pending => pending??,
        model = calls.recv() => bail!("cancelled group dispatched {:?}", model.map(|call| call.provider)),
    };
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(failure["detail"], "motion_sequence_retired");
    tab.reject(SEQUENCE_PLAN, &request, "motion_sequence_retired")
        .await?;
    assert_eq!(tab.post(SEQUENCE_STATUS, &group).await?, stopped);
    assert!(calls.try_recv().is_err());
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn v12_http_proposed_sequence_rejected_second_node_is_terminal_and_never_issues_a_child()
-> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let (core, _) = ProposedSequenceRoutes::serve(app.clone()).await?;
    let tab = core.tab()?;
    let identity = tab.get(WORLD).await?["identity"].clone();
    let page = tab
        .mount(&identity, &golden()["profiles"]["v2"], "bad-second", None)
        .await?;
    let group = sequence_envelope(&page, "bad-second-result");
    let request = sequence_request(&group);
    let mut client_plan = request.clone();
    client_plan["nodes"][0]["plan"] = golden()["named_plan"].clone();
    tab.reject(SEQUENCE_PLAN, &client_plan, "motion_sequence_node_schema")
        .await?;
    assert!(calls.try_recv().is_err());

    let pending = begin_group(&core, &request)?;
    let (reply, first_id) = next_group_model!(calls, "nod");
    answer_named(reply, &first_id, "nod")?;
    let (reply, second_id) = next_group_model!(calls, "wave");
    // Valid for this v2 rig, but inconsistent with the second node's selected intent.
    answer_named(reply, &second_id, "listen")?;
    let (code, failure) = pending.await??;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{failure}");
    assert_eq!(failure["detail"], "motion_intent_mismatch");
    tab.reject(SEQUENCE_PLAN, &request, "motion_sequence_retired")
        .await?;
    tab.reject(
        SEQUENCE_CLAIM,
        &group_claim(&group, 0),
        "motion_sequence_closed",
    )
    .await?;
    for private_request_id in [&first_id, &second_id] {
        tab.reject(
            CLAIM,
            &claim(&page, private_request_id),
            "motion_candidate_retired",
        )
        .await?;
    }
    let terminal = tab.post(SEQUENCE_STATUS, &group).await?;
    assert_eq!(terminal["status"], "retired");
    assert_eq!(terminal["reason"], "planning_failed");
    assert_eq!(terminal["completed_prefix"], 0);
    assert!(terminal["next_plan"].is_null());
    let world = tab.get(WORLD).await?;
    assert!(world["virtual"]["active_plan"].is_null());
    assert_eq!(
        world["execution_runtime"]["diagnostics"]["outcomes"]["issued"],
        0
    );
    assert!(calls.try_recv().is_err());
    app.close().await;
    Ok(())
}

#[path = "../../../docs/workstreams/A13_FIXTURES/kernel_clock.rs"]
mod a13_clock;

#[test]
fn a13_pose_and_scene_deadlines_use_independent_nanosecond_boundaries() -> Result<()> {
    a13_clock::check()
}
