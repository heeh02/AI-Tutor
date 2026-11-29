//! Workstation handler tests for the named-action and single-arm contract extension.
use super::*;
use crate::companion::MotionExecutionKernel;

const V1: &str = "companion_motion_c1_v1";
const V2: &str = "companion_motion_c1_v2";
const ACTIONS: [&str; 5] = ["rest", "wave", "nod", "listen", "think"];

struct Host {
    app: Arc<Workstation>,
    runtime: Mutex<MotionExecutionKernel>,
}

impl Host {
    fn new(app: Arc<Workstation>) -> Self {
        Self {
            app,
            runtime: Mutex::default(),
        }
    }

    async fn mount(
        &self,
        version: &str,
        id: &str,
        rig: Value,
        previous: Option<&Value>,
    ) -> Result<Value> {
        let identity = self.app.companion_motion_identity()?.as_value();
        let mut registration = json!({"contract_version":version, "expected_identity":identity,
            "renderer_instance_id":id, "rig":rig});
        if let Some(previous) = previous {
            registration["replaces_renderer"] = previous["renderer"].clone();
        }
        let result = self
            .app
            .register_companion_renderer(&self.runtime, &registration)
            .await?;
        assert_eq!(result["contract_version"], version);
        assert_eq!(result["renderer"]["renderer_instance_id"], id);
        Ok(
            json!({"contract_version":version,"expected_identity":identity,"renderer":result["renderer"]}),
        )
    }

    async fn claim(&self, page: &Value, id: &str) -> Result<Value> {
        self.app
            .claim_companion_motion(&self.runtime, &message(page, json!({"request_id":id})))
            .await
    }

    async fn report(
        &self,
        page: &Value,
        grant: &Value,
        seq: u64,
        status: &str,
        reason: Option<&str>,
    ) -> Result<Value> {
        let mut body = message(
            page,
            json!({"execution_id":grant["execution_id"],"receipt_seq":seq,"status":status}),
        );
        if let Some(reason) = reason {
            body["reason"] = json!(reason);
        }
        self.app
            .receipt_companion_motion(&self.runtime, &body)
            .await
    }

    async fn observe(&self, page: &Value, seq: u64, joints: Option<Value>) -> Result<Value> {
        self.app
            .observe_companion_renderer(&self.runtime, &sample(page, seq, joints))
            .await
    }

    fn education_counts(&self) -> Result<(i64, i64)> {
        Ok(self.app.stores.lock().unwrap()["simulator"].db.query_row(
            "SELECT (SELECT COUNT(*) FROM events), (SELECT COUNT(*) FROM memories)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }
}

fn message(page: &Value, fields: Value) -> Value {
    let mut body = page.clone();
    body.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    body
}

fn rig(version: &str, actions: &[&str]) -> Value {
    json!({"rig_id":"xiaoyu_lite","rig_version":version,"named_actions":actions})
}

fn named(id: &str, action: &str, duration: u64) -> Value {
    json!({"protocol_version":1,"plan_id":id,"action":action,"duration_ms":duration,
        "root_motion":{"kind":"stay"},"keyframes":[]})
}

fn sample(page: &Value, seq: u64, joints: Option<Value>) -> Value {
    let mut body = message(
        page,
        json!({"observation_seq":seq,"position":[0,0,0.5],"yaw_deg":0}),
    );
    if let Some(joints) = joints {
        body["joint_pose"] = joints;
    }
    body
}

fn joint_pose(epoch: u64, shoulder: f64) -> Value {
    json!({"ownership_epoch":epoch,"joints":{
        "shoulder_left":{"owner":"motion","axes":{"lift":shoulder,"swing":0.0,"twist":0.0}},
        "elbow_left":{"owner":"motion","axes":{"bend":0.0}},
        "wrist_left":{"owner":"motion","axes":{"pitch":0.0,"yaw":0.0}}
    }})
}

fn sparse_arm(id: &str) -> Value {
    json!({"protocol_version":1,"plan_id":id,"duration_ms":800,"root_motion":{"kind":"stay"},
        "keyframes":[{"at_ms":100,"joints":{"shoulder_left":{"lift":10}}},
        {"at_ms":200,"joints":{"elbow_left":{"bend":12},"wrist_left":{"pitch":8}}},
        {"at_ms":400,"joints":{"shoulder_left":{"lift":20}}}]})
}

#[track_caller]
fn rejected(result: Result<Value>, code: &str) {
    assert_eq!(result.expect_err("unexpectedly accepted").to_string(), code);
}

// Exercise the production router; only its configured model transport is scripted.
macro_rules! plan {
    ($host:ident, $requests:ident, $page:expr, $candidate:expr) => {{
        let candidate = $candidate;
        let page = $page;
        let body = message(page, json!({"learner_id":page["expected_identity"]["learner_id"],
            "request_id":candidate["plan_id"],"instruction":"执行测试动作","allow_remote_fallback":false}));
        let mut operation = std::pin::pin!($host.app.plan_companion_motion_with_execution(&$host.runtime, &body));
        tokio::time::timeout(Duration::from_secs(3), async {
            let call = tokio::select! {
                call = $requests.recv() => call.expect("scripted motion provider"),
                result = &mut operation => panic!("plan rejected before provider: {result:?}"),
            };
            assert_eq!(call.provider, "qwen_omni");
            let prompt: Value = serde_json::from_str(&call.user).unwrap();
            assert_eq!(prompt["identity"], page["expected_identity"]);
            assert_eq!(prompt["context"]["world"]["virtual"]["renderer_binding"], page["renderer"]);
            call.response.send(Ok(candidate.to_string())).unwrap();
            operation.await
        }).await.expect("scripted planning did not finish")
    }};
}

#[tokio::test]
async fn v2_named_actions_each_run_once_with_their_own_grant_and_leave_store_counts_unchanged()
-> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let host = Host::new(app);
    let before = host.education_counts()?;
    let page = host
        .mount(V2, "all-named", rig("named_actions_v1", &ACTIONS), None)
        .await?;
    let mut executions = std::collections::HashSet::new();
    for (index, (action, duration)) in ACTIONS
        .iter()
        .zip([100_u64, 1200, 850, 10_000, 1800])
        .enumerate()
    {
        let id = format!("named-{action}");
        let candidate = plan!(host, calls, &page, named(&id, action, duration))?;
        assert_eq!(candidate["execution"]["status"], "candidate_ready");
        host.observe(&page, index as u64 + 1, None).await?;
        let grant = host.claim(&page, &id).await?;
        assert_eq!(grant["contract_version"], V2);
        assert_eq!(grant["identity"], page["expected_identity"]);
        assert_eq!(grant["renderer"], page["renderer"]);
        assert_eq!(grant["plan"], candidate["plan"]);
        assert_eq!(grant["plan"]["action"], *action);
        assert_eq!(grant["plan"]["duration_ms"], duration);
        assert_eq!(grant["lease_remaining_ms"], duration + 2000);
        assert!(executions.insert(grant["execution_id"].as_str().unwrap().to_owned()));
        let retry = host.claim(&page, &id).await?;
        assert_eq!(retry["execution_id"], grant["execution_id"]);
        assert_eq!(retry["replay"], true);
        assert_eq!(
            host.report(&page, &grant, 1, "started", None).await?["status"],
            "started"
        );
        let end = host.report(&page, &grant, 2, "completed", None).await?;
        assert_eq!(end["action"], *action);
        assert_eq!(end["status"], "completed");
        let replay = host.report(&page, &grant, 2, "completed", None).await?;
        assert_eq!(replay["replay"], true);
        assert_eq!(replay["receipt_seq"], 2);
    }
    assert_eq!(host.education_counts()?, before);
    host.app.close().await;
    Ok(())
}

#[tokio::test]
async fn v2_named_capabilities_require_a_new_mount_and_old_epochs_cannot_claim() -> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let host = Host::new(app);
    let first = host
        .mount(V2, "nod-only", rig("named_actions_v1", &["nod"]), None)
        .await?;
    rejected(
        plan!(host, calls, &first, named("undeclared", "think", 800)),
        "motion_candidate_unsupported",
    );
    plan!(host, calls, &first, named("before-remount", "nod", 800))?;
    rejected(
        host.mount(V2, "nod-only", rig("named_actions_v1", &["think"]), None)
            .await,
        "motion_renderer_rig",
    );
    let next = host
        .mount(
            V2,
            "think-only",
            rig("named_actions_v1", &["think"]),
            Some(&first),
        )
        .await?;
    assert_ne!(
        first["renderer"]["execution_epoch"],
        next["renderer"]["execution_epoch"]
    );
    rejected(
        host.claim(&first, "before-remount").await,
        "motion_renderer_mismatch",
    );
    rejected(
        host.claim(&next, "before-remount").await,
        "motion_candidate_unknown",
    );
    plan!(host, calls, &next, named("after-remount", "think", 800))?;
    let legacy = host
        .mount(V1, "v1-page", rig("wave_stay_v1", &["wave"]), Some(&next))
        .await?;
    rejected(
        plan!(host, calls, &legacy, named("v1-cannot-nod", "nod", 1200)),
        "motion_candidate_unsupported",
    );
    host.app.close().await;
    Ok(())
}

#[tokio::test]
async fn v2_arm_claim_checks_fresh_owned_angles_and_reacquires_after_preemption() -> Result<()> {
    let (_dir, mut app, _, _) = fixture()?;
    let mut calls = transport!(app);
    let host = Host::new(app);
    let mut arm_rig = rig("upper_limb_v1", &[]);
    arm_rig["keyframes"] = json!({"kind":"single_arm_v1","sides":["left"]});
    let page = host.mount(V2, "left-arm", arm_rig, None).await?;
    let before = host.education_counts()?;
    let id = "first-arm";
    plan!(host, calls, &page, sparse_arm(id))?;
    // Set the real kernel's acceptance clock for this sample. The HTTP-shaped claim uses now.
    host.runtime.lock().unwrap().observe(
        &host.app.companion_motion_identity()?,
        &sample(&page, 1, Some(joint_pose(1, 0.0))),
        Instant::now() - Duration::from_secs(1),
    )?;
    rejected(host.claim(&page, id).await, "motion_start_pose_stale");
    let mut missing = joint_pose(2, 0.0);
    missing["joints"]
        .as_object_mut()
        .unwrap()
        .remove("wrist_left");
    host.observe(&page, 2, Some(missing)).await?;
    rejected(
        host.claim(&page, id).await,
        "motion_start_pose_missing_joint",
    );
    host.observe(&page, 3, Some(joint_pose(3, 80.0))).await?;
    rejected(host.claim(&page, id).await, "motion_start_pose_speed");
    host.observe(&page, 4, Some(joint_pose(3, 0.0))).await?;
    let grant = host.claim(&page, id).await?;
    let proof = &grant["pose_binding"];
    assert_eq!(proof["source"], "browser_renderer_report");
    assert_eq!(proof["side"], "left");
    assert_eq!(proof["ownership_epoch"], 3);
    assert_eq!(proof["observation_seq"], 4);
    assert_eq!(proof["first_frame_ms"], 100);
    assert_eq!(proof["start_angles"]["shoulder_left"]["lift"], 0.0);
    host.report(&page, &grant, 1, "started", None).await?;
    let mut competing = joint_pose(3, 5.0);
    competing["joints"]["wrist_left"]["owner"] = json!("speech");
    rejected(
        host.observe(&page, 5, Some(competing.clone())).await,
        "motion_joint_pose_owner_epoch",
    );
    competing["ownership_epoch"] = json!(4);
    host.observe(&page, 5, Some(competing.clone())).await?;
    rejected(
        host.report(&page, &grant, 2, "completed", None).await,
        "motion_execution_revoked",
    );
    let cancel = message(&page, json!({"request_id":id,"reason":"preempted"}));
    assert_eq!(
        host.app
            .cancel_companion_execution(&host.runtime, &cancel)
            .await?["status"],
        "revoked_unconfirmed"
    );
    host.report(&page, &grant, 2, "interrupted", Some("preempted"))
        .await?;

    let resumed = "after-preemption";
    plan!(host, calls, &page, sparse_arm(resumed))?;
    rejected(
        host.claim(&page, resumed).await,
        "motion_start_pose_preempted",
    );
    host.observe(&page, 6, Some(competing)).await?;
    rejected(
        host.claim(&page, resumed).await,
        "motion_start_pose_not_owned",
    );
    host.observe(&page, 7, Some(joint_pose(5, 5.0))).await?;
    let next = host.claim(&page, resumed).await?;
    assert_ne!(grant["execution_id"], next["execution_id"]);
    assert_eq!(next["pose_binding"]["observation_seq"], 7);
    assert_eq!(
        next["pose_binding"]["start_angles"]["shoulder_left"]["lift"],
        5.0
    );
    host.report(&page, &next, 1, "started", None).await?;
    let end = host.report(&page, &next, 2, "completed", None).await?;
    assert_eq!(end["status"], "completed");
    assert_eq!(host.education_counts()?, before);
    host.app.close().await;
    Ok(())
}

struct ClockedKernel {
    kernel: MotionExecutionKernel,
    owner: CompanionIdentity,
}

impl ClockedKernel {
    fn new() -> Result<Self> {
        let owner =
            CompanionIdentity::from_wire(&json!({"namespace":"simulator","learner_id":"l",
            "learner_epoch":0,"session_id":"s","generation":0}))?;
        Ok(Self {
            kernel: MotionExecutionKernel::default(),
            owner,
        })
    }

    fn register(
        &mut self,
        id: &str,
        rig: Value,
        previous: Option<&Value>,
        now: Instant,
    ) -> Result<Value> {
        let mut body = json!({"contract_version":V2,"expected_identity":self.owner.as_value(),
            "renderer_instance_id":id,"rig":rig});
        if let Some(old) = previous {
            body["replaces_renderer"] = old["renderer"].clone();
        }
        let result = self.kernel.register(&self.owner, &body, now)?;
        Ok(
            json!({"contract_version":V2,"expected_identity":self.owner.as_value(),"renderer":result["renderer"]}),
        )
    }

    fn ready(&mut self, page: &Value, plan: Value, now: Instant) -> Result<Value> {
        use crate::companion::{MotionCapability, MotionPlan, RendererBinding};
        let binding = RendererBinding::from_wire(&page["renderer"])?;
        let id = plan["plan_id"].as_str().unwrap().to_owned();
        let canonical = serde_json::from_value::<MotionPlan>(plan)?
            .validate(MotionCapability::Keyframes)?
            .into_value()?;
        self.kernel.reserve_plan(&self.owner, &binding, &id, now)?;
        self.kernel.store_candidate(
            &self.owner,
            &binding,
            &id,
            canonical,
            "clock-world",
            "lite_motion_v1",
            now,
        )?;
        Ok(message(page, json!({"request_id":id})))
    }

    fn claim(&mut self, request: &Value, now: Instant) -> Result<Value> {
        self.kernel
            .claim(&self.owner, request, "clock-world", "lite_motion_v1", now)
    }
}

#[test]
fn v2_clock_replacement_claim_waits_for_the_original_long_lease() -> Result<()> {
    let mut f = ClockedKernel::new()?;
    let origin = Instant::now();
    let at = |ms| origin + Duration::from_millis(ms);
    let old = f.register("old", rig("named_actions_v1", &["listen"]), None, at(0))?;
    let first = f.ready(&old, named("long", "listen", 10_000), at(0))?;
    f.kernel.observe(&f.owner, &sample(&old, 1, None), at(0))?;
    assert_eq!(f.claim(&first, at(0))?["lease_remaining_ms"], 12_000);
    let new = f.register(
        "new",
        rig("named_actions_v1", &["rest"]),
        Some(&old),
        at(4_000),
    )?;
    let second = f.ready(&new, named("new-rest", "rest", 500), at(4_000))?;
    for (seq, ms) in [(1, 5_000), (2, 11_999)] {
        f.kernel
            .observe(&f.owner, &sample(&new, seq, None), at(ms))?;
        rejected(f.claim(&second, at(ms)), "motion_execution_busy");
    }
    assert_eq!(f.claim(&second, at(12_000))?["status"], "authorized");
    Ok(())
}

#[test]
fn v2_clock_first_started_deadline_uses_the_original_pose_instant_to_the_nanosecond() -> Result<()>
{
    for extra_ns in [0, 1] {
        let mut f = ClockedKernel::new()?;
        let start = Instant::now();
        let mut arm = rig("upper_limb_v1", &[]);
        arm["keyframes"] = json!({"kind":"single_arm_v1","sides":["left"]});
        let page = f.register("arm", arm, None, start)?;
        let request = f.ready(&page, sparse_arm("arm-start"), start)?;
        f.kernel
            .observe(&f.owner, &sample(&page, 1, Some(joint_pose(1, 0.0))), start)?;
        let grant = f.claim(&request, start + Duration::from_micros(125_500))?;
        let retry = f.claim(&request, start + Duration::from_micros(249_900))?;
        assert_eq!(retry["execution_id"], grant["execution_id"]);
        let started = message(
            &page,
            json!({"execution_id":grant["execution_id"],"receipt_seq":1,"status":"started"}),
        );
        let result = f.kernel.receipt(
            &f.owner,
            &started,
            start + Duration::from_millis(250) + Duration::from_nanos(extra_ns),
        );
        if extra_ns == 0 {
            assert_eq!(result?["status"], "started");
        } else {
            rejected(result, "motion_start_pose_stale");
        }
    }
    Ok(())
}

fn ready_arm_on_new_mount(now: Instant) -> Result<(ClockedKernel, Value, Value)> {
    let mut fixture = ClockedKernel::new()?;
    let mut arm = rig("upper_limb_v1", &[]);
    arm["keyframes"] = json!({"kind":"single_arm_v1","sides":["left"]});
    let page = fixture.register("arm", arm, None, now)?;
    let request = fixture.ready(&page, sparse_arm("independent-ready-arm"), now)?;
    Ok((fixture, page, request))
}

#[test]
fn v2_clock_replayed_cancel_preserves_a_newer_pose_for_an_unrelated_candidate() -> Result<()> {
    let now = Instant::now();
    let (mut f, page, request) = ready_arm_on_new_mount(now)?;
    let cancel = message(
        &page,
        json!({"request_id":"old-intent","reason":"explicit_cancel"}),
    );
    f.kernel
        .observe(&f.owner, &sample(&page, 1, Some(joint_pose(1, 0.0))), now)?;
    assert_eq!(
        f.kernel.cancel(&f.owner, &cancel, now)?["status"],
        "retired"
    );
    rejected(f.claim(&request, now), "motion_start_pose_preempted");

    let later = now + Duration::from_millis(15);
    f.kernel
        .observe(&f.owner, &sample(&page, 2, Some(joint_pose(1, 4.0))), later)?;
    assert_eq!(
        f.kernel.cancel(&f.owner, &cancel, later)?["status"],
        "retired"
    );
    let grant = f.claim(&request, later)?;
    assert_eq!(grant["pose_binding"]["observation_seq"], 2);
    assert_eq!(
        grant["pose_binding"]["start_angles"]["shoulder_left"]["lift"],
        4.0
    );
    Ok(())
}

#[test]
fn v2_clock_rejected_cancel_at_capacity_preserves_the_observed_arm_pose() -> Result<()> {
    let now = Instant::now();
    let (mut f, page, request) = ready_arm_on_new_mount(now)?;
    // The one ready candidate and these 255 tombstones fill the mount's request table.
    for number in 0..255 {
        let cancel = message(
            &page,
            json!({"request_id":format!("retired-{number}"),"reason":"explicit_cancel"}),
        );
        assert_eq!(
            f.kernel.cancel(&f.owner, &cancel, now)?["status"],
            "retired"
        );
    }
    let later = now + Duration::from_millis(10);
    f.kernel
        .observe(&f.owner, &sample(&page, 1, Some(joint_pose(1, 3.0))), later)?;
    let overflow = message(
        &page,
        json!({"request_id":"over-capacity","reason":"explicit_cancel"}),
    );
    rejected(
        f.kernel.cancel(&f.owner, &overflow, later),
        "motion_request_capacity",
    );
    let grant = f.claim(&request, later)?;
    assert_eq!(grant["pose_binding"]["observation_seq"], 1);
    assert_eq!(
        grant["pose_binding"]["start_angles"]["shoulder_left"]["lift"],
        3.0
    );
    Ok(())
}

#[test]
fn v2_clock_unconfirmed_lease_needs_an_arm_sample_at_or_after_its_deadline() -> Result<()> {
    for revoke_before_expiry in [false, true] {
        let mut f = ClockedKernel::new()?;
        let origin = Instant::now();
        let at = |ms| origin + Duration::from_millis(ms);
        let mut arm = rig("upper_limb_v1", &["listen"]);
        arm["keyframes"] = json!({"kind":"single_arm_v1","sides":["left"]});
        let page = f.register("same-mount", arm, None, at(0))?;
        let first = f.ready(&page, named("prior", "listen", 7_000), at(0))?;
        f.kernel
            .observe(&f.owner, &sample(&page, 1, Some(joint_pose(1, 0.0))), at(0))?;
        let prior = f.claim(&first, at(0))?;
        assert_eq!(prior["lease_remaining_ms"], 9_000);
        let started = message(
            &page,
            json!({"execution_id":prior["execution_id"],"receipt_seq":1,"status":"started"}),
        );
        f.kernel.receipt(&f.owner, &started, at(1))?;
        if revoke_before_expiry {
            let cancel = message(&first, json!({"reason":"preempted"}));
            assert_eq!(
                f.kernel.cancel(&f.owner, &cancel, at(3_000))?["status"],
                "revoked_unconfirmed"
            );
        }
        let next = f.ready(&page, sparse_arm("takeover"), at(4_000))?;
        // This fresh sample may still describe the moving arm during the unconfirmed lease.
        f.kernel.observe(
            &f.owner,
            &sample(&page, 2, Some(joint_pose(1, 3.0))),
            at(8_990),
        )?;
        rejected(f.claim(&next, at(9_000)), "motion_start_pose_preempted");
        f.kernel.observe(
            &f.owner,
            &sample(&page, 3, Some(joint_pose(1, 7.0))),
            at(9_000),
        )?;
        let grant = f.claim(&next, at(9_000))?;
        assert_eq!(grant["pose_binding"]["observation_seq"], 3);
        assert_eq!(
            grant["pose_binding"]["start_angles"]["shoulder_left"]["lift"],
            7.0
        );
    }
    Ok(())
}
