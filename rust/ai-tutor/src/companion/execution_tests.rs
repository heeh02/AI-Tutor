use super::*;
use crate::companion::{CompanionContextSnapshot, world_snapshot_with_execution};

struct Fixture {
    kernel: MotionExecutionKernel,
    owner: CompanionIdentity,
    renderer: RendererBinding,
    start: Instant,
}

fn registration(identity: &CompanionIdentity, name: &str) -> Value {
    json!({
        "contract_version":MOTION_CONTRACT_VERSION,"expected_identity":identity.as_value(),
        "renderer_instance_id":name,
        "rig":{"rig_id":"xiaoyu_lite","rig_version":"wave_stay_v1","named_actions":["wave"]}
    })
}

fn wave(id: &str) -> Value {
    json!({"protocol_version":1,"plan_id":id,"action":"wave","duration_ms":1200,
        "root_motion":{"kind":"stay","target":null},"keyframes":[]})
}

impl Fixture {
    fn new() -> Self {
        let owner = CompanionIdentity::from_wire(&json!({
            "namespace":"simulator","learner_id":"learner","learner_epoch":0,
            "session_id":"session","generation":2
        }))
        .unwrap();
        let start = Instant::now();
        let mut kernel = MotionExecutionKernel::default();
        let reg = kernel
            .register(&owner, &registration(&owner, "current"), start)
            .unwrap();
        let renderer = RendererBinding::from_wire(&reg["renderer"]).unwrap();
        Self {
            kernel,
            owner,
            renderer,
            start,
        }
    }

    fn at(&self, ms: u64) -> Instant {
        self.start + Duration::from_millis(ms)
    }

    fn message(&self, body: Value) -> Value {
        let mut envelope = json!({
            "contract_version":MOTION_CONTRACT_VERSION,"expected_identity":self.owner.as_value(),
            "renderer":self.renderer
        });
        envelope
            .as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        envelope
    }

    fn request(&self, id: &str) -> Value {
        self.message(json!({"request_id":id}))
    }

    fn ready(&mut self, id: &str, at: u64) {
        let now = self.at(at);
        self.kernel
            .reserve_plan(&self.owner, &self.renderer, id, now)
            .unwrap();
        self.kernel
            .store_candidate(
                &self.owner,
                &self.renderer,
                id,
                wave(id),
                "world-a",
                LITE_RIG_VERSION,
                now,
            )
            .unwrap();
    }

    fn observation(&self, seq: u64) -> Value {
        self.message(json!({"observation_seq":seq,"position":[0.15, 0.0, 0.5],"yaw_deg":30}))
    }

    fn observe(&mut self, seq: u64, ms: u64) -> Result<Value> {
        self.kernel
            .observe(&self.owner, &self.observation(seq), self.at(ms))
    }

    fn claim(&mut self, id: &str, ms: u64) -> Result<Value> {
        self.kernel.claim(
            &self.owner,
            &self.request(id),
            "world-a",
            LITE_RIG_VERSION,
            self.at(ms),
        )
    }

    fn status(&mut self, id: &str, ms: u64) -> Value {
        self.kernel
            .status(&self.owner, &self.request(id), self.at(ms))
            .unwrap()
    }

    fn report(
        &mut self,
        execution: &Value,
        seq: u64,
        status: &str,
        reason: Option<&str>,
        ms: u64,
    ) -> Result<Value> {
        let mut message =
            self.message(json!({"execution_id":execution,"receipt_seq":seq,"status":status}));
        if let Some(reason) = reason {
            message["reason"] = json!(reason);
        }
        self.kernel.receipt(&self.owner, &message, self.at(ms))
    }

    fn cancel(&mut self, id: &str, ms: u64) -> Value {
        let mut message = self.request(id);
        message["reason"] = json!("preempted");
        self.kernel
            .cancel(&self.owner, &message, self.at(ms))
            .unwrap()
    }

    fn world(&mut self, ms: u64) -> Value {
        let now = self.at(ms);
        world_snapshot_with_execution(&self.owner, &json!({}), &mut self.kernel, now)
    }
}

#[test]
fn sample_order_duplicate_delivery_and_freshness_use_core_receipt_time() {
    let mut f = Fixture::new();
    f.ready("r", 0);
    assert_eq!(
        f.claim("r", 0).unwrap_err().to_string(),
        "motion_observation_required"
    );
    let observation = f.observe(4, 10).unwrap();
    assert_eq!(
        observation["observation"]["source"],
        "browser_renderer_report"
    );
    assert_eq!(observation["observation"]["fresh"], true);
    assert_eq!(
        f.observe(3, 11).unwrap_err().to_string(),
        "motion_observation_out_of_order"
    );
    let mut conflict = f.observation(4);
    conflict["yaw_deg"] = json!(-30);
    assert_eq!(
        f.kernel
            .observe(&f.owner, &conflict, f.at(12))
            .unwrap_err()
            .to_string(),
        "motion_observation_conflict"
    );
    let duplicate = f.observe(4, 2011).unwrap();
    assert_eq!(duplicate["replay"], true);
    assert_eq!(duplicate["observation"]["fresh"], false);
    assert_eq!(duplicate["observation"]["age_ms"], 2001);
    assert_eq!(
        f.claim("r", 2011).unwrap_err().to_string(),
        "motion_observation_required"
    );
    f.observe(6, 2012).unwrap();
    assert_eq!(f.claim("r", 4012).unwrap()["status"], "authorized");
}

#[test]
fn deadlines_are_absolute_including_unconfirmed_and_duplicate_receipts() {
    let mut f = Fixture::new();
    f.ready("r", 0);
    f.observe(1, 100).unwrap();
    let grant = f.claim("r", 100).unwrap();
    let exec = &grant["execution_id"];
    assert_eq!(grant["lease_remaining_ms"], 5000);
    let retry = f.claim("r", 2600).unwrap();
    assert_eq!(retry["execution_id"], *exec);
    assert_eq!(retry["lease_remaining_ms"], 2500);
    assert_eq!(retry["replay"], true);
    assert_eq!(
        f.report(exec, 1, "completed", None, 2650)
            .unwrap_err()
            .to_string(),
        "motion_completed_before_started"
    );
    f.report(exec, 3, "started", None, 2700).unwrap();
    assert_eq!(
        f.report(exec, 2, "interrupted", Some("hidden"), 2701)
            .unwrap_err()
            .to_string(),
        "motion_receipt_out_of_order"
    );
    assert_eq!(
        f.report(exec, 3, "completed", None, 2702)
            .unwrap_err()
            .to_string(),
        "motion_receipt_conflict"
    );
    f.observe(2, 5000).unwrap();
    assert_eq!(f.status("r", 5099)["lease_remaining_ms"], 1);
    let expired = f.status("r", 5100);
    assert_eq!(expired["status"], "expired_unconfirmed");
    assert_eq!(expired["last_receipt"]["status"], "started");
    assert_eq!(
        f.report(exec, 4, "completed", None, 5101)
            .unwrap_err()
            .to_string(),
        "motion_execution_expired"
    );
    let replay = f.report(exec, 3, "started", None, 5102).unwrap();
    assert_eq!(replay["replay"], true);
    assert_eq!(replay["status"], "expired_unconfirmed");
    assert_eq!(replay["last_receipt"]["age_ms"], 2402);
    assert_eq!(replay["last_receipt"]["fresh"], false);
    assert_eq!(
        f.claim("r", 5103).unwrap_err().to_string(),
        "motion_execution_expired"
    );
}

#[test]
fn pending_ready_and_cancel_tombstones_do_not_admit_a_late_model_or_another_grant() {
    let mut f = Fixture::new();
    f.kernel
        .reserve_plan(&f.owner, &f.renderer, "pending", f.start)
        .unwrap();
    assert!(f.kernel.is_plan_pending(&f.owner, "pending", f.start));
    assert_eq!(
        f.kernel.pending_plans(),
        vec![(f.owner.clone(), "pending".to_string())]
    );
    let late = f.at(90_000);
    assert!(
        f.kernel
            .store_candidate(
                &f.owner,
                &f.renderer,
                "pending",
                wave("pending"),
                "world-a",
                LITE_RIG_VERSION,
                late
            )
            .is_err()
    );
    assert_eq!(f.status("pending", 90_000)["reason"], "planning_expired");
    assert!(!f.kernel.is_plan_pending(&f.owner, "pending", late));
    assert!(f.kernel.pending_plans().is_empty());
    f.ready("ready", 90_000);
    f.observe(1, 100_000).unwrap();
    assert_eq!(
        f.claim("ready", 100_000).unwrap_err().to_string(),
        "motion_candidate_expired"
    );
    assert_eq!(f.status("ready", 100_000)["status"], "retired");
    let cancelled = f.cancel("overtook-plan", 100_001);
    assert_eq!(cancelled["planning_cancel_required"], false);
    let now = f.at(100_002);
    assert_eq!(
        f.kernel
            .reserve_plan(&f.owner, &f.renderer, "overtook-plan", now)
            .unwrap_err()
            .to_string(),
        "motion_request_id_used"
    );
    f.kernel
        .reserve_plan(&f.owner, &f.renderer, "in-model", now)
        .unwrap();
    assert_eq!(
        f.cancel("in-model", 100_003)["planning_cancel_required"],
        true
    );
    assert_eq!(
        f.cancel("in-model", 100_004)["planning_cancel_required"],
        false
    );
    let late = f.at(100_005);
    assert!(
        f.kernel
            .store_candidate(
                &f.owner,
                &f.renderer,
                "in-model",
                wave("in-model"),
                "world-a",
                LITE_RIG_VERSION,
                late
            )
            .is_err()
    );
    f.kernel
        .retire_plan(&f.owner, &f.renderer, "in-model", "planning_failed", late);
    assert_eq!(f.status("in-model", 100_005)["reason"], "preempted");
}

#[test]
fn revoked_wave_needs_an_interruption_or_original_deadline_before_another_grant() {
    let mut f = Fixture::new();
    f.ready("wave-1", 0);
    f.ready("wave-2", 0);
    f.observe(1, 0).unwrap();
    let grant = f.claim("wave-1", 0).unwrap();
    assert_eq!(
        f.claim("wave-2", 1).unwrap_err().to_string(),
        "motion_execution_busy"
    );
    let revoked = f.cancel("wave-1", 2);
    assert_eq!(revoked["status"], "revoked_unconfirmed");
    assert_eq!(revoked["source"], "server_revocation");
    assert_eq!(revoked["renderer_retired"], false);
    assert_eq!(revoked["planning_cancel_required"], false);
    assert!(revoked["last_receipt"].is_null());
    assert_eq!(
        f.report(&grant["execution_id"], 1, "completed", None, 4)
            .unwrap_err()
            .to_string(),
        "motion_execution_revoked"
    );
    assert_eq!(
        f.claim("wave-2", 5).unwrap_err().to_string(),
        "motion_execution_busy"
    );
    f.report(
        &grant["execution_id"],
        2,
        "interrupted",
        Some("preempted"),
        6,
    )
    .unwrap();
    let second = f.claim("wave-2", 7).unwrap();
    assert_ne!(grant["execution_id"], second["execution_id"]);
    f.report(&second["execution_id"], 2, "started", None, 8)
        .unwrap();
    f.report(&second["execution_id"], 5, "completed", None, 1008)
        .unwrap();
    let terminal = f
        .report(&second["execution_id"], 5, "completed", None, 8000)
        .unwrap();
    assert_eq!(terminal["replay"], true);
    assert_eq!(terminal["source"], "browser_renderer_report");
    assert_eq!(
        f.report(&second["execution_id"], 6, "started", None, 8001)
            .unwrap_err()
            .to_string(),
        "motion_execution_terminal"
    );
    assert!(
        f.report(
            &grant["execution_id"],
            2,
            "interrupted",
            Some("hidden"),
            8002
        )
        .is_err()
    );
    assert_eq!(
        f.world(8002)["virtual"]["active_plan"]["request_id"],
        "wave-2"
    );
}

#[test]
fn strict_wire_schema_and_pose_bounds_leave_the_last_sample_intact() {
    let mut f = Fixture::new();
    let baseline = f.observe(1, 0).unwrap();
    for (field, value) in [
        ("observation_seq", json!(0)),
        ("observation_seq", json!(JS_SAFE_MAX + 1)),
        ("observation_seq", json!("2")),
        ("observation_seq", json!(2.0)),
        ("position", json!([1.26, 0, 1])),
        ("position", json!([0, 0.01, 1])),
        ("position", json!([0, 0, -0.26])),
        ("position", json!([0, 0, 1, 2])),
        ("yaw_deg", json!(180.01)),
        ("yaw_deg", json!("0")),
        ("contract_version", json!("other")),
        ("unknown", Value::Null),
    ] {
        let mut body = f.observation(2);
        body[field] = value;
        assert!(
            f.kernel.observe(&f.owner, &body, f.at(1)).is_err(),
            "{field}"
        );
    }
    for (field, value) in [
        ("execution_epoch", json!(0)),
        ("rig_version", json!(LITE_RIG_VERSION)),
        ("extra", json!(true)),
    ] {
        let mut body = f.observation(2);
        body["renderer"][field] = value;
        assert!(
            f.kernel.observe(&f.owner, &body, f.at(2)).is_err(),
            "{field}"
        );
    }
    assert_eq!(
        f.world(3)["virtual"]["position"],
        baseline["observation"]["position"]
    );
    assert_eq!(f.world(3)["virtual"]["observation"]["observation_seq"], 1);
    f.ready("wave", 4);
    let grant = f.claim("wave", 4).unwrap();
    for body in [
        json!({"execution_id":grant["execution_id"],"status":"started","receipt_seq":1,"reason":null}),
        json!({"execution_id":grant["execution_id"],"status":"interrupted","receipt_seq":1,"reason":"private text"}),
        json!({"execution_id":grant["execution_id"],"status":"started","receipt_seq":JS_SAFE_MAX+1}),
        json!({"execution_id":grant["execution_id"],"status":"running","receipt_seq":1}),
    ] {
        assert!(
            f.kernel
                .receipt(&f.owner, &f.message(body), f.at(5))
                .is_err()
        );
    }
    assert_eq!(f.status("wave", 6)["status"], "authorized");
}

#[test]
fn bound_model_projection_preserves_planning_facts_and_excludes_only_renderer_samples() {
    let mut f = Fixture::new();
    let first = f.world(0);
    f.ready("wave", 0);
    f.observe(1, 0).unwrap();
    let grant = f.claim("wave", 0).unwrap();
    f.report(&grant["execution_id"], 1, "started", None, 100)
        .unwrap();
    let reported = f.world(100);
    assert_eq!(first["world_revision"], reported["world_revision"]);
    assert!(first["virtual"]["position"].is_null());
    assert_eq!(reported["virtual"]["yaw_deg"], 30.0);
    assert_eq!(
        reported["virtual"]["active_plan"]["renderer"],
        json!(f.renderer)
    );
    let ctx = |world: Value| {
        CompanionContextSnapshot::new(&f.owner, "motion_plan", json!({"world":world}))
    };
    let model_snapshot = ctx(first).unwrap();
    let after = ctx(reported.clone()).unwrap();
    assert!(model_snapshot.matches(&after));
    assert!(after.value()["world"]["virtual"]["observation"].is_null());
    for (pointer, change) in [
        (
            "/virtual/renderer_binding/execution_epoch",
            json!(f.renderer.execution_epoch + 1),
        ),
        ("/virtual/rig/rig_version", json!(LITE_RIG_VERSION)),
        ("/virtual/mount_state", json!("retired")),
        ("/virtual/authority", json!("unknown")),
        ("/perception/capture_running", json!(true)),
    ] {
        let mut forged = reported.clone();
        *forged.pointer_mut(pointer).unwrap() = change;
        assert!(ctx(forged).is_err(), "{pointer}");
    }
    let mut changed = reported.clone();
    changed["virtual"]["new_planning_fact"] = json!(true);
    assert!(ctx(changed).is_err());
}

#[test]
fn capacity_exhaustion_fails_closed_preserving_old_ids_and_current_mount() {
    let mut f = Fixture::new();
    for i in 0..MAX_REQUESTS_PER_MOUNT {
        let id = format!("p-{i}");
        f.kernel
            .reserve_plan(&f.owner, &f.renderer, &id, f.start)
            .unwrap();
        f.kernel
            .retire_plan(&f.owner, &f.renderer, &id, "planning_failed", f.start);
    }
    assert_eq!(
        f.kernel
            .reserve_plan(&f.owner, &f.renderer, "p-0", f.start)
            .unwrap_err()
            .to_string(),
        "motion_request_id_used"
    );
    assert_eq!(
        f.kernel
            .reserve_plan(&f.owner, &f.renderer, "overflow", f.start)
            .unwrap_err()
            .to_string(),
        "motion_request_capacity"
    );
    let mut hidden = f.request("unseen-at-capacity");
    hidden["reason"] = json!("hidden");
    let retired = f.kernel.cancel(&f.owner, &hidden, f.start).unwrap();
    assert_eq!(retired["renderer_retired"], true);
    assert_eq!(retired["reason"], "hidden");
    for i in 1..MAX_MOUNTS {
        let name = format!("m-{i}");
        let mut register = registration(&f.owner, &name);
        register["replaces_renderer"] = json!(f.renderer);
        let reg = f.kernel.register(&f.owner, &register, f.start).unwrap();
        f.renderer = RendererBinding::from_wire(&reg["renderer"]).unwrap();
    }
    assert_eq!(
        f.kernel
            .register(&f.owner, &registration(&f.owner, "current"), f.start)
            .unwrap_err()
            .to_string(),
        "motion_renderer_retired"
    );
    assert_eq!(
        f.kernel
            .register(&f.owner, &registration(&f.owner, "overflow"), f.start)
            .unwrap_err()
            .to_string(),
        "motion_mount_capacity"
    );
    let current = f
        .kernel
        .register(
            &f.owner,
            &registration(&f.owner, &f.renderer.renderer_instance_id),
            f.start,
        )
        .unwrap();
    assert_eq!(current["replay"], true);
    assert_eq!(current["renderer"], json!(f.renderer));
}

#[test]
fn renderer_lifecycle_cancel_retires_all_pending_work_and_rejects_delayed_messages() {
    for (reason, final_report) in [
        ("hidden", None),
        ("unmounted", None),
        ("reduced_motion", Some("completed")),
        ("context_lost", None),
        ("character_changed", Some("interrupted")),
    ] {
        let mut f = Fixture::new();
        f.ready("wave", 0);
        f.ready("second", 0);
        f.kernel
            .reserve_plan(&f.owner, &f.renderer, "in-model", f.start)
            .unwrap();
        f.observe(1, 0).unwrap();
        let grant = f.claim("wave", 0).unwrap();
        let exec = &grant["execution_id"];
        f.report(exec, 1, "started", None, 1).unwrap();
        if let Some(status) = final_report {
            let cause = (status == "interrupted").then_some("preempted");
            f.report(exec, 2, status, cause, 2).unwrap();
        }
        let mut body = f.request("in-model");
        body["reason"] = json!(reason);
        let mut wrong = body.clone();
        wrong["expected_identity"]["generation"] = json!(3);
        assert!(f.kernel.cancel(&f.owner, &wrong, f.at(3)).is_err());
        wrong = body.clone();
        wrong["renderer"]["rig_version"] = json!(LITE_RIG_VERSION);
        assert!(f.kernel.cancel(&f.owner, &wrong, f.at(3)).is_err());
        assert_eq!(f.world(3)["virtual"]["mount_state"], "active");
        assert_eq!(f.status("in-model", 3)["status"], "planning");

        let reply = f.kernel.cancel(&f.owner, &body, f.at(4)).unwrap();
        assert_eq!(reply["renderer_retired"], true);
        assert_eq!(reply["planning_cancel_required"], true);
        assert_eq!(reply["status"], "retired");
        assert_eq!(reply["reason"], reason);
        assert!(f.kernel.pending_plans().is_empty());
        assert_eq!(
            f.claim("second", 5).unwrap_err().to_string(),
            "motion_renderer_mismatch"
        );
        assert!(
            f.kernel
                .reserve_plan(&f.owner, &f.renderer, "arrived-late", f.at(5))
                .is_err()
        );
        assert!(
            f.kernel
                .store_candidate(
                    &f.owner,
                    &f.renderer,
                    "in-model",
                    wave("in-model"),
                    "world-a",
                    LITE_RIG_VERSION,
                    f.at(5)
                )
                .is_err()
        );
        assert!(f.report(exec, 3, "completed", None, 5).is_err());
        assert!(f.observe(2, 5).is_err());
        let world = f.world(6);
        assert_eq!(world["virtual"]["mount_state"], "retired");
        assert_eq!(world["virtual"]["observation"]["fresh"], false);
        let action = &world["virtual"]["active_plan"];
        assert_eq!(
            action["status"],
            final_report.unwrap_or("revoked_unconfirmed")
        );
        assert_eq!(
            action["last_receipt"]["status"],
            final_report.unwrap_or("started")
        );
    }
}

#[test]
fn remount_requires_current_predecessor_and_preserves_only_a_bounded_observation() {
    let mut f = Fixture::new();
    let first = f.renderer.clone();
    f.ready("old-wave", 0);
    f.observe(1, 0).unwrap();
    let old_execution = f.claim("old-wave", 0).unwrap();
    f.report(&old_execution["execution_id"], 1, "started", None, 100)
        .unwrap();
    let new = registration(&f.owner, "replacement");
    assert_eq!(
        f.kernel
            .register(&f.owner, &new, f.at(150))
            .unwrap_err()
            .to_string(),
        "motion_renderer_replace_required"
    );
    let mut stale = new.clone();
    stale["replaces_renderer"] = json!(first);
    stale["replaces_renderer"]["execution_epoch"] = json!(first.execution_epoch + 3);
    assert_eq!(
        f.kernel
            .register(&f.owner, &stale, f.at(150))
            .unwrap_err()
            .to_string(),
        "motion_renderer_replace_mismatch"
    );
    assert_eq!(f.status("old-wave", 150)["status"], "started");
    let mut replace = new;
    replace["replaces_renderer"] = json!(first);
    let accepted = f.kernel.register(&f.owner, &replace, f.at(200)).unwrap();
    f.renderer = RendererBinding::from_wire(&accepted["renderer"]).unwrap();
    assert_ne!(f.renderer.execution_epoch, first.execution_epoch);
    assert_eq!(
        f.kernel.register(&f.owner, &replace, f.at(201)).unwrap()["replay"],
        true
    );
    let world = f.world(200);
    let prior = &world["virtual"]["previous_mount_action"];
    assert_eq!(prior["renderer"], json!(first));
    assert_eq!(prior["execution_id"], old_execution["execution_id"]);
    assert_eq!(prior["status"], "revoked_unconfirmed");
    assert_eq!(prior["last_receipt"]["age_ms"], 100);
    assert_eq!(prior["last_receipt"]["fresh"], true);
    assert!(prior.get("plan").is_none());
    assert!(world["virtual"]["active_plan"].is_null());
    assert!(world["virtual"]["position"].is_null());
    f.ready("next", 202);
    f.observe(1, 202).unwrap();
    assert_eq!(
        f.claim("next", 202).unwrap_err().to_string(),
        "motion_execution_busy"
    );
    let mut old = f.request("old-wave");
    old["renderer"] = json!(first);
    assert!(f.kernel.status(&f.owner, &old, f.at(203)).is_err());
    let rejected = f.report(&old_execution["execution_id"], 2, "completed", None, 204);
    assert!(rejected.is_err());
    f.observe(2, 4999).unwrap();
    assert_eq!(
        f.claim("next", 4999).unwrap_err().to_string(),
        "motion_execution_busy"
    );
    assert_eq!(f.claim("next", 5000).unwrap()["status"], "authorized");
    let active = f.world(5000);
    assert_eq!(
        active["virtual"]["previous_mount_action"]["last_receipt"]["age_ms"],
        4900
    );
    assert_eq!(
        active["virtual"]["previous_mount_action"]["last_receipt"]["fresh"],
        false
    );
    assert_eq!(world["world_revision"], active["world_revision"]);
    let mut next_id = f.owner.as_value();
    next_id["generation"] = json!(3);
    let next = CompanionIdentity::from_wire(&next_id).unwrap();
    let invisible = f.kernel.world_projection(&next, f.at(5001));
    assert!(invisible.is_null());
    f.kernel
        .register(
            &next,
            &registration(&next, "different-generation"),
            f.at(5001),
        )
        .unwrap();
    let next_world = f.kernel.world_projection(&next, f.at(5001));
    assert!(next_world["previous_mount_action"].is_null());
    assert!(next_world["active_plan"].is_null());
}

#[test]
fn world_change_permanently_retires_a_candidate_and_revokes_an_outstanding_grant() {
    let mut f = Fixture::new();
    f.ready("candidate", 0);
    f.observe(1, 0).unwrap();
    let body = f.request("candidate");
    assert_eq!(
        f.kernel
            .claim(&f.owner, &body, "world-b", LITE_RIG_VERSION, f.start)
            .unwrap_err()
            .to_string(),
        "motion_result_stale_world"
    );
    assert_eq!(
        f.claim("candidate", 1).unwrap_err().to_string(),
        "motion_result_stale_world"
    );
    f.ready("authorized", 2);
    let grant = f.claim("authorized", 2).unwrap();
    let body = f.request("authorized");
    assert_eq!(
        f.kernel
            .claim(&f.owner, &body, "world-a", "other", f.at(3))
            .unwrap_err()
            .to_string(),
        "motion_result_stale_world"
    );
    assert_eq!(f.status("authorized", 3)["status"], "revoked_unconfirmed");
    assert!(
        f.report(&grant["execution_id"], 1, "completed", None, 4)
            .is_err()
    );
    f.report(
        &grant["execution_id"],
        1,
        "interrupted",
        Some("preempted"),
        5,
    )
    .unwrap();
}

#[test]
fn candidate_custody_rejects_every_plan_outside_the_single_wave_slice() {
    let mut f = Fixture::new();
    for (i, (field, value)) in [
        ("plan_id", json!("foreign")),
        ("protocol_version", json!(2)),
        ("duration_ms", json!(1199)),
        ("action", json!("nod")),
        ("root_motion", json!({"kind":"stay","target":[0,0]})),
        ("root_motion", json!({"kind":"walk_to","target":[0,0]})),
        ("root_motion", json!({"kind":"stay","extra":false})),
        (
            "keyframes",
            json!([{"at_ms":0,"joints":{"neck":{"yaw":2}}}]),
        ),
        ("extra", Value::Null),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("wave-{i}");
        f.kernel
            .reserve_plan(&f.owner, &f.renderer, &id, f.start)
            .unwrap();
        let mut plan = wave(&id);
        plan[field] = value;
        assert_eq!(
            f.kernel
                .store_candidate(
                    &f.owner,
                    &f.renderer,
                    &id,
                    plan,
                    "world-a",
                    LITE_RIG_VERSION,
                    f.start
                )
                .unwrap_err()
                .to_string(),
            "motion_candidate_unsupported"
        );
        assert_eq!(f.status(&id, 0)["reason"], "plan_rejected");
        assert!(
            f.kernel
                .reserve_plan(&f.owner, &f.renderer, &id, f.start)
                .is_err()
        );
    }
}

fn replace_with_arm(f: &mut Fixture) {
    let body = json!({"contract_version":MOTION_CONTRACT_V2,"expected_identity":f.owner.as_value(),
        "renderer_instance_id":"upper-body","replaces_renderer":f.renderer,"rig":{"rig_id":"xiaoyu_lite",
        "rig_version":"upper_limb_v1","named_actions":["nod"],"keyframes":{"kind":"single_arm_v1","sides":["left"]}}});
    let accepted = f.kernel.register(&f.owner, &body, f.start).unwrap();
    f.renderer = RendererBinding::from_wire(&accepted["renderer"]).unwrap();
}

fn arm_body(f: &Fixture, extra: Value) -> Value {
    let mut body = f.message(extra);
    body["contract_version"] = json!(MOTION_CONTRACT_V2);
    body
}

fn arm_plan(id: &str) -> Value {
    json!({"protocol_version":1,"plan_id":id,"action":null,"duration_ms":800,
        "root_motion":{"kind":"stay","target":null},"keyframes":[{"at_ms":100,"joints":{"elbow_left":{"bend":12}}}]})
}

fn arm_sample(f: &mut Fixture, sequence: u64, bend: f64, lift: f64, at: u64) -> Value {
    let body = arm_body(
        f,
        json!({"observation_seq":sequence,"position":[0,0,0],"yaw_deg":0,
        "joint_pose":{"ownership_epoch":1,"joints":{"elbow_left":{"owner":"motion","axes":{"bend":bend}},
            "shoulder_left":{"owner":"motion","axes":{"lift":lift}}}}}),
    );
    f.kernel.observe(&f.owner, &body, f.at(at)).unwrap()
}

fn store_arm(f: &mut Fixture, id: &str, at: u64) {
    f.kernel
        .store_candidate(
            &f.owner,
            &f.renderer,
            id,
            arm_plan(id),
            "world-a",
            LITE_RIG_VERSION,
            f.at(at),
        )
        .unwrap();
}

fn arm_claim(f: &mut Fixture, id: &str, now: Instant) -> Result<Value> {
    let request = arm_body(f, json!({"request_id":id}));
    f.kernel
        .claim(&f.owner, &request, "world-a", LITE_RIG_VERSION, now)
}

#[test]
fn replacing_across_both_versions_compares_the_actual_predecessor_and_rejects_the_old_tab() {
    let mut f = Fixture::new();
    let first = f.renderer.clone();
    let mut mismatched = registration(&f.owner, "with-wrong-rig");
    mismatched["replaces_renderer"] = json!(first);
    mismatched["rig"]["rig_version"] = json!("upper_limb_v1");
    assert!(f.kernel.register(&f.owner, &mismatched, f.start).is_err());
    replace_with_arm(&mut f);
    let second = f.renderer.clone();
    let mut last = registration(&f.owner, "returned-to-wave");
    last["replaces_renderer"] = json!(first);
    assert_eq!(
        f.kernel
            .register(&f.owner, &last, f.start)
            .unwrap_err()
            .to_string(),
        "motion_renderer_replace_mismatch"
    );
    last["replaces_renderer"] = json!(second);
    let registered = f.kernel.register(&f.owner, &last, f.start).unwrap();
    assert_eq!(registered["renderer"]["rig_version"], "wave_stay_v1");
    assert_eq!(
        f.kernel.register(&f.owner, &last, f.start).unwrap()["replay"],
        true
    );
    for (version, old) in [
        (MOTION_CONTRACT_VERSION, first),
        (MOTION_CONTRACT_V2, second),
    ] {
        let stale = json!({"contract_version":version,"expected_identity":f.owner.as_value(),
            "renderer":old,"request_id":"delayed","reason":"unmounted"});
        assert_eq!(
            f.kernel
                .cancel(&f.owner, &stale, f.start)
                .unwrap_err()
                .to_string(),
            "motion_renderer_mismatch"
        );
    }
    assert_eq!(
        f.kernel.recovery_projection(&f.owner, f.start)["renderer"],
        registered["renderer"]
    );
}

#[test]
fn empty_core_exposes_unknown_rejects_old_authority_and_accepts_a_fresh_intent() {
    let mut f = Fixture::new();
    f.ready("before", 0);
    f.observe(1, 0).unwrap();
    let grant = f.claim("before", 0).unwrap();
    f.report(&grant["execution_id"], 1, "started", None, 10)
        .unwrap();
    let old = f.renderer.clone();
    f.kernel = MotionExecutionKernel::default();
    let recovery = f.kernel.recovery_projection(&f.owner, f.at(10));
    assert_eq!(recovery["mount_state"], "unregistered");
    assert_eq!(recovery["next_action"], "register_fresh");
    assert_eq!(recovery["last_outcome"], "unknown");
    assert_eq!(recovery["automatic_replay"], false);
    assert!(f.kernel.world_projection(&f.owner, f.at(10)).is_null());
    assert_eq!(
        f.claim("before", 11).unwrap_err().to_string(),
        "motion_renderer_unregistered"
    );
    assert!(
        f.report(&grant["execution_id"], 2, "completed", None, 12)
            .is_err()
    );
    let mut reg = registration(&f.owner, "fresh-page");
    reg["replaces_renderer"] = json!(old);
    assert!(f.kernel.register(&f.owner, &reg, f.at(13)).is_err());
    reg.as_object_mut().unwrap().remove("replaces_renderer");
    f.renderer = RendererBinding::from_wire(
        &f.kernel.register(&f.owner, &reg, f.at(14)).unwrap()["renderer"],
    )
    .unwrap();
    let mut stale = f.request("before");
    stale["renderer"] = json!(old);
    assert!(
        f.kernel
            .claim(&f.owner, &stale, "world-a", LITE_RIG_VERSION, f.at(15))
            .is_err()
    );
    assert!(
        f.kernel
            .status(&f.owner, &f.request("before"), f.at(15))
            .is_err()
    );
    assert!(
        f.report(&grant["execution_id"], 2, "completed", None, 15)
            .is_err()
    );
    f.ready("fresh-user-intent", 16);
    f.observe(1, 17).unwrap();
    let new = f.claim("fresh-user-intent", 18).unwrap();
    assert_ne!(new["execution_id"], grant["execution_id"]);
    f.report(&new["execution_id"], 1, "started", None, 19)
        .unwrap();
    assert_eq!(
        f.report(&new["execution_id"], 2, "completed", None, 1219)
            .unwrap()["status"],
        "completed"
    );
}

#[test]
fn preplan_hint_is_advisory_and_corrected_samples_cannot_extend_the_original_request_clock() {
    let mut f = Fixture::new();
    replace_with_arm(&mut f);
    arm_sample(&mut f, 1, 2.0053522829578814, 1.0, 0);
    f.kernel
        .reserve_plan(&f.owner, &f.renderer, "slow", f.start)
        .unwrap();
    store_arm(&mut f, "slow", 4_000);
    let now = f.at(4_000);
    assert_eq!(
        arm_claim(&mut f, "slow", now).unwrap_err().to_string(),
        "motion_start_pose_stale"
    );
    // A post-plan sample with an unreachable first target is still an accepted world fact.
    arm_sample(&mut f, 2, 120.0, 1.0, 4_001);
    let now = f.at(4_001);
    assert_eq!(
        arm_claim(&mut f, "slow", now).unwrap_err().to_string(),
        "motion_start_pose_speed"
    );
    let world = f.kernel.world_projection(&f.owner, now);
    assert_eq!(world["observation"]["observation_seq"], 2);
    arm_sample(&mut f, 3, 2.0053522829578814, 1.0, 4_200);
    let now = f.at(4_200);
    let grant = arm_claim(&mut f, "slow", now).unwrap();
    assert_eq!(grant["pose_binding"]["observation_seq"], 3);
    assert_eq!(grant["pose_binding"]["start_window_remaining_ms"], 51);
    assert_eq!(
        grant["pose_binding"]["start_angles"]["elbow_left"]["bend"]
            .as_f64()
            .unwrap()
            .to_bits(),
        2.0053522829578814_f64.to_bits()
    );
    arm_sample(&mut f, 4, 2.0053522829578814, 2.0, 4_250);
    let after = f.at(4_251) + Duration::from_nanos(1);
    let report = arm_body(
        &f,
        json!({"execution_id":grant["execution_id"],"receipt_seq":1,"status":"started"}),
    );
    assert_eq!(
        f.kernel
            .receipt(&f.owner, &report, after)
            .unwrap_err()
            .to_string(),
        "motion_start_pose_stale"
    );
    assert_eq!(
        arm_claim(&mut f, "slow", after).unwrap_err().to_string(),
        "motion_start_pose_stale"
    );
    assert_eq!(
        f.kernel.recovery_projection(&f.owner, after)["last_reason"],
        "start_pose_expired"
    );
}

#[test]
fn an_expired_unclaimed_capture_has_a_tombstone_but_a_new_request_can_capture_again() {
    let mut f = Fixture::new();
    replace_with_arm(&mut f);
    f.kernel
        .reserve_plan(&f.owner, &f.renderer, "expired", f.start)
        .unwrap();
    store_arm(&mut f, "expired", 0);
    arm_sample(&mut f, 1, 120.0, 0.0, 10);
    let start = f.at(10);
    assert_eq!(
        arm_claim(&mut f, "expired", start).unwrap_err().to_string(),
        "motion_start_pose_speed"
    );
    let too_late = f.at(260) + Duration::from_nanos(1);
    let request = arm_body(&f, json!({"request_id":"expired"}));
    let status = f.kernel.status(&f.owner, &request, too_late).unwrap();
    assert_eq!(status["reason"], "start_pose_expired");
    arm_sample(&mut f, 2, 2.0, 0.0, 261);
    let now = f.at(261);
    assert_eq!(
        arm_claim(&mut f, "expired", now).unwrap_err().to_string(),
        "motion_start_pose_stale"
    );
    assert!(
        f.kernel
            .reserve_plan(&f.owner, &f.renderer, "expired", now)
            .is_err()
    );
    f.kernel
        .reserve_plan(&f.owner, &f.renderer, "new", now)
        .unwrap();
    store_arm(&mut f, "new", 261);
    arm_sample(&mut f, 3, 2.0, 0.0, 262);
    let now = f.at(262);
    assert_eq!(
        arm_claim(&mut f, "new", now).unwrap()["status"],
        "authorized"
    );
}

#[test]
fn changed_controlled_axis_revokes_an_unstarted_grant_while_other_axes_can_move() {
    let mut f = Fixture::new();
    replace_with_arm(&mut f);
    f.kernel
        .reserve_plan(&f.owner, &f.renderer, "arm", f.start)
        .unwrap();
    store_arm(&mut f, "arm", 0);
    arm_sample(&mut f, 1, 2.0, 0.0, 1);
    let now = f.at(2);
    let grant = arm_claim(&mut f, "arm", now).unwrap();
    arm_sample(&mut f, 2, 2.0, 15.0, 3);
    let now = f.at(4);
    assert_eq!(
        arm_claim(&mut f, "arm", now).unwrap()["execution_id"],
        grant["execution_id"]
    );
    arm_sample(&mut f, 3, 2.0000000000000004, 15.0, 5);
    let now = f.at(6);
    let report = arm_body(
        &f,
        json!({"execution_id":grant["execution_id"],"receipt_seq":1,"status":"started"}),
    );
    assert_eq!(
        f.kernel
            .receipt(&f.owner, &report, now)
            .unwrap_err()
            .to_string(),
        "motion_start_pose_changed"
    );
    let state = f.kernel.recovery_projection(&f.owner, now);
    assert_eq!(state["last_outcome"], "revoked_unconfirmed");
    assert_eq!(state["last_reason"], "start_pose_changed");
    assert_eq!(state["next_action"], "wait_for_original_lease");
}

#[test]
fn explicit_selection_checks_the_declared_rig_before_reservation_and_the_model_result_afterward() {
    let mut f = Fixture::new();
    let nod = MotionIntent::Named("nod");
    assert_eq!(
        f.kernel
            .reserve_plan_with_intent(&f.owner, &f.renderer, "selected", Some(&nod), f.start)
            .unwrap_err()
            .to_string(),
        "motion_intent_version"
    );
    replace_with_arm(&mut f);
    assert_eq!(
        f.kernel
            .reserve_plan_with_intent(
                &f.owner,
                &f.renderer,
                "selected",
                Some(&MotionIntent::SingleArm(super::super::ArmSide::Right)),
                f.start
            )
            .unwrap_err()
            .to_string(),
        "motion_intent_unsupported"
    );
    assert!(f.kernel.pending_plans().is_empty());
    f.kernel
        .reserve_plan_with_intent(&f.owner, &f.renderer, "selected", Some(&nod), f.start)
        .unwrap();
    assert_eq!(
        f.kernel
            .store_candidate(
                &f.owner,
                &f.renderer,
                "selected",
                arm_plan("selected"),
                "world-a",
                LITE_RIG_VERSION,
                f.start
            )
            .unwrap_err()
            .to_string(),
        "motion_intent_mismatch"
    );
    assert!(
        f.kernel
            .reserve_plan(&f.owner, &f.renderer, "selected", f.start)
            .is_err()
    );
    f.kernel
        .reserve_plan_with_intent(
            &f.owner,
            &f.renderer,
            "owned",
            Some(&MotionIntent::SingleArm(super::super::ArmSide::Left)),
            f.start,
        )
        .unwrap();
    store_arm(&mut f, "owned", 0);
    assert_eq!(
        f.kernel
            .take_candidate_for_sequence(&f.owner, &f.renderer, "owned", f.start)
            .unwrap(),
        arm_plan("owned")
    );
    let now = f.start;
    assert!(arm_claim(&mut f, "owned", now).is_err());
    assert!(
        f.kernel
            .take_candidate_for_sequence(&f.owner, &f.renderer, "owned", now)
            .is_err()
    );
}

#[test]
fn bounded_cleanup_releases_payloads_keeps_replay_barriers_and_preserves_the_live_owner() {
    let mut f = Fixture::new();
    for i in 0..MAX_REQUESTS_PER_MOUNT {
        f.ready(&format!("private-request-{i}"), 0);
    }
    f.observe(1, 9_900).unwrap();
    let grant = f.claim("private-request-0", 9_900).unwrap();
    f.observe(2, 10_000).unwrap();
    let diag = f.kernel.diagnostics_for(&f.owner, f.at(10_001));
    assert_eq!(diag["capacity"]["request_ids"], MAX_REQUESTS_PER_MOUNT);
    assert_eq!(
        diag["capacity"]["replay_barriers"],
        MAX_REQUESTS_PER_MOUNT - 1
    );
    assert_eq!(diag["capacity"]["ready"], 0);
    assert_eq!(diag["capacity"]["planning"], 0);
    assert_eq!(diag["outcomes"]["issued"], 1);
    assert_eq!(diag["outcomes"]["authorized"], 1);
    assert_eq!(diag["events"].as_array().unwrap().len(), 64);
    assert!(!diag.to_string().contains("private-request"));
    assert!(!diag.to_string().contains("learner_id"));
    assert!(
        diag["events"][0]["request_tag"]
            .as_str()
            .is_some_and(|tag| tag.len() == 16)
    );
    for _ in 0..3 {
        f.kernel.world_projection(&f.owner, f.at(10_001));
        f.kernel.recovery_projection(&f.owner, f.at(10_001));
        f.status("private-request-0", 10_001);
        assert_eq!(f.kernel.diagnostics_for(&f.owner, f.at(10_001)), diag);
    }
    let duplicate = f.claim("private-request-0", 10_002).unwrap();
    assert_eq!(duplicate["execution_id"], grant["execution_id"]);
    assert!(
        f.kernel
            .reserve_plan(&f.owner, &f.renderer, "private-request-1", f.at(10_003))
            .is_err()
    );
    let mount = f.kernel.mount.as_ref().unwrap();
    assert!(matches!(
        &mount.requests["private-request-1"],
        Request::Retired("candidate_expired")
    ));
    assert!(
        matches!(&mount.requests["private-request-0"],Request::Claimed(exec) if exec.candidate.is_some())
    );
    f.report(&grant["execution_id"], 1, "started", None, 10_004)
        .unwrap();
    f.report(&grant["execution_id"], 2, "completed", None, 11_205)
        .unwrap();
    let mount = f.kernel.mount.as_ref().unwrap();
    assert!(
        matches!(&mount.requests["private-request-0"],Request::Claimed(exec) if exec.candidate.is_none())
    );
    assert_eq!(
        f.report(&grant["execution_id"], 2, "completed", None, 11_206)
            .unwrap()["replay"],
        true
    );
    let diag = f.kernel.diagnostics_for(&f.owner, f.at(11_206));
    assert_eq!(diag["outcomes"]["completed"], 1);
    assert_eq!(diag["outcomes"]["unconfirmed"], 0);
    let mut other = f.owner.as_value();
    other["generation"] = json!(3);
    assert!(
        f.kernel
            .diagnostics_for(&CompanionIdentity::from_wire(&other).unwrap(), f.at(11_207))
            .is_null()
    );
}

#[test]
fn operational_unknown_counts_follow_confirmed_stops_replacement_and_read_only_expiry() {
    let mut f = Fixture::new();
    f.ready("one", 0);
    f.observe(1, 0).unwrap();
    let grant = f.claim("one", 0).unwrap();
    f.cancel("one", 1);
    let unknown = f.kernel.diagnostics_for(&f.owner, f.at(1));
    assert_eq!(unknown["outcomes"]["unconfirmed_reasons"]["preempted"], 1);
    f.report(
        &grant["execution_id"],
        1,
        "interrupted",
        Some("preempted"),
        2,
    )
    .unwrap();
    let confirmed = f.kernel.diagnostics_for(&f.owner, f.at(2));
    assert_eq!(confirmed["outcomes"]["interrupted"], 1);
    assert_eq!(confirmed["outcomes"]["unconfirmed_fraction"], 0.0);
    let mut replacement = registration(&f.owner, "replacement");
    replacement["replaces_renderer"] = json!(f.renderer);
    f.renderer = RendererBinding::from_wire(
        &f.kernel.register(&f.owner, &replacement, f.at(3)).unwrap()["renderer"],
    )
    .unwrap();
    f.ready("two", 4);
    f.observe(1, 4).unwrap();
    f.claim("two", 4).unwrap();
    let expired = f.kernel.diagnostics_projection(f.at(5_004));
    assert_eq!(expired["outcomes"]["issued"], 2);
    assert_eq!(expired["outcomes"]["unconfirmed_fraction"], 0.5);
    assert_eq!(
        expired["outcomes"]["unconfirmed_reasons"]["lease_expired"],
        1
    );
    assert_eq!(f.status("two", 5_004)["status"], "expired_unconfirmed");
    assert_eq!(f.kernel.diagnostics_projection(f.at(5_004)), expired);
}

#[test]
fn future_capture_does_not_consume_the_request_window_and_the_exact_boundary_is_inclusive() {
    for offset in [Duration::ZERO, Duration::from_nanos(1)] {
        let mut f = Fixture::new();
        replace_with_arm(&mut f);
        f.kernel
            .reserve_plan(&f.owner, &f.renderer, "edges", f.start)
            .unwrap();
        store_arm(&mut f, "edges", 0);
        arm_sample(&mut f, 1, 2.0053522829578814, 0.0, 1);
        let capture = f.at(1);
        let before = capture - Duration::from_nanos(1);
        assert_eq!(
            arm_claim(&mut f, "edges", before).unwrap_err().to_string(),
            "motion_start_pose_future"
        );
        assert_eq!(
            f.kernel.world_projection(&f.owner, before)["observation"]["fresh"],
            false
        );
        // The rejected sample must not seal its clock or retire the intent. The
        // first usable capture is observed later with the original exact elbow.
        arm_sample(&mut f, 2, 2.0053522829578814, 0.0, 3);
        let edge = f.at(3) + START_POSE_FRESHNESS + offset;
        if offset.is_zero() {
            let grant = arm_claim(&mut f, "edges", edge).unwrap();
            assert_eq!(grant["pose_binding"]["sample_age_ms"], 250);
            assert_eq!(grant["pose_binding"]["start_window_remaining_ms"], 0);
            assert_eq!(
                grant["pose_binding"]["start_angles"]["elbow_left"]["bend"]
                    .as_f64()
                    .unwrap()
                    .to_bits(),
                2.0053522829578814_f64.to_bits()
            );
        } else {
            assert_eq!(
                arm_claim(&mut f, "edges", edge).unwrap_err().to_string(),
                "motion_start_pose_stale"
            );
        }
    }
}

#[test]
fn a_terminal_receipt_cannot_predate_the_accepted_start_even_with_a_higher_sequence() {
    let mut f = Fixture::new();
    f.ready("clocked", 0);
    f.observe(1, 0).unwrap();
    let grant = f.claim("clocked", 1).unwrap();
    f.report(&grant["execution_id"], 1, "started", None, 2)
        .unwrap();
    let early = f.at(2) - Duration::from_nanos(1);
    let data = f.message(
        json!({"execution_id":grant["execution_id"],"receipt_seq":2,"status":"completed"}),
    );
    assert_eq!(
        f.kernel
            .receipt(&f.owner, &data, early)
            .unwrap_err()
            .to_string(),
        "motion_receipt_clock_regressed"
    );
    assert_eq!(f.status("clocked", 3)["last_receipt"]["receipt_seq"], 1);
    let final_at = f.at(4);
    f.kernel.receipt(&f.owner, &data, final_at).unwrap();
    assert_eq!(
        f.kernel.receipt(&f.owner, &data, final_at).unwrap()["replay"],
        true
    );
    assert_eq!(
        f.report(&grant["execution_id"], 1, "started", None, 5)
            .unwrap_err()
            .to_string(),
        "motion_receipt_out_of_order"
    );
    assert_eq!(f.status("clocked", 6)["status"], "completed");
}
