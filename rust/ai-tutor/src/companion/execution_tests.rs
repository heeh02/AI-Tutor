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
