//! Exercise the local scene adapter and the real C1 admission/receipt state machine together.
//! The injected clock and explicit renderer observations make lease boundaries deterministic.
use super::*;
use crate::companion::execution_capabilities::{
    MOTION_CONTRACT_V2, MOTION_CONTRACT_VERSION, WAVE_DURATION_MS,
};
use crate::companion::motion::LITE_RIG_VERSION;
use std::time::Duration;

const WORLD: &str = "verified-scene-test-world";
const VECTORS: &str = include_str!("../../../../docs/workstreams/A_SIM_FIXTURES/s1_scenes_v1.json");

struct Fixture {
    runtime: SceneRuntime,
    c1: MotionExecutionKernel,
    request: SceneTaskIntent,
    scene: SceneSnapshot,
    start: Instant,
    c1_seq: u64,
}

impl Fixture {
    fn new(contract: &str, scene_name: &str) -> Self {
        Self::setup(contract, scene_name, None)
    }
    fn setup(contract: &str, scene_name: &str, journal: Option<&std::path::Path>) -> Self {
        let suite: Value = serde_json::from_str(VECTORS).unwrap();
        let mut input = suite["task"].clone();
        let identity = CompanionIdentity::from_wire(&input["expected_identity"]).unwrap();
        let rig = if contract == MOTION_CONTRACT_VERSION {
            json!({"rig_id":"xiaoyu_lite","rig_version":"wave_stay_v1","named_actions":["wave"]})
        } else {
            json!({"rig_id":"xiaoyu_lite","rig_version":"upper_limb_v1","named_actions":["wave"],
                "keyframes":{"kind":"single_arm_v1","sides":["left"]}})
        };
        let mut c1 = MotionExecutionKernel::default();
        let start = Instant::now();
        let registration = c1
            .register(
                &identity,
                &json!({"contract_version":contract,"expected_identity":identity.as_value(),
            "renderer_instance_id":"runtime-test","rig":rig}),
                start,
            )
            .unwrap();
        input["renderer"] = registration["renderer"].clone();
        let request = SceneTaskIntent::from_wire(&input).unwrap();
        let scene = SceneSnapshot::from_wire(&suite["scenes"][scene_name]).unwrap();
        let mut runtime = SceneRuntime::default();
        if let Some(path) = journal {
            runtime.tasks.attach_recovery(path, start).unwrap();
        }
        runtime.bind(&request.owner, None, &mut c1, start).unwrap();
        runtime
            .observe(&request.owner, scene.clone(), &mut c1, start)
            .unwrap();
        runtime
            .create(&request.owner, &request, &mut c1, start)
            .unwrap();
        Self {
            runtime,
            c1,
            request,
            scene,
            start,
            c1_seq: 0,
        }
    }

    fn at(&self, ms: u64) -> Instant {
        self.start + Duration::from_millis(ms)
    }
    fn envelope(&self, fields: Value) -> Value {
        let o = &self.request.owner;
        let mut data = json!({"expected_identity":o.identity.as_value(),"renderer":o.renderer,
            "contract_version":ExecutionRig::contract_for_rig_version(&o.renderer.rig_version)});
        data.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        data
    }
    fn scene_claim(&mut self, ms: u64) -> Result<Value> {
        let at = self.at(ms);
        self.runtime.claim(
            &self.request.owner,
            &self.request.task_id,
            &mut self.c1,
            WORLD,
            LITE_RIG_VERSION,
            at,
        )
    }
    fn scene_status(&mut self, ms: u64) -> Value {
        let at = self.at(ms);
        self.runtime
            .status(&self.request.owner, &self.request.task_id, &mut self.c1, at)
            .unwrap()
    }
    fn scene_observe(&mut self, ms: u64) {
        let at = self.at(ms);
        self.scene.observation_seq += 1;
        self.runtime
            .observe(&self.request.owner, self.scene.clone(), &mut self.c1, at)
            .unwrap();
    }
    fn observe_c1(&mut self, offset_x: f64, offset_yaw: f64, ms: u64) {
        let at = self.at(ms);
        self.c1_seq += 1;
        let pose = self.scene.robot;
        let data = self.envelope(
            json!({"observation_seq":self.c1_seq,"position":[pose.x+offset_x,0,pose.z],
            "yaw_deg":pose.yaw_rad.to_degrees()+offset_yaw}),
        );
        self.c1
            .observe(&self.request.owner.identity, &data, at)
            .unwrap();
    }
    fn c1_admission(&mut self, id: &str, ms: u64) -> Result<()> {
        let at = self.at(ms);
        let o = &self.request.owner;
        self.runtime.check_c1_admission(
            &o.identity,
            &o.activity_id,
            &o.renderer,
            id,
            &mut self.c1,
            at,
        )
    }
    fn claim_c1(&mut self, id: &str, ms: u64) -> Result<Value> {
        self.c1_admission(id, ms)?;
        let data = self.envelope(json!({"request_id":id}));
        self.c1.claim(
            &self.request.owner.identity,
            &data,
            WORLD,
            LITE_RIG_VERSION,
            self.at(ms),
        )
    }
    fn c1_status(&self, id: &str, ms: u64) -> Value {
        self.c1
            .status(
                &self.request.owner.identity,
                &self.envelope(json!({"request_id":id})),
                self.at(ms),
            )
            .unwrap()
    }
    fn receipt(&mut self, grant: &Value, seq: u64, status: &str, ms: u64) -> Result<Value> {
        let mut fields =
            json!({"execution_id":grant["execution_id"],"receipt_seq":seq,"status":status});
        if status == "interrupted" {
            fields["reason"] = json!("explicit_cancel");
        }
        let data = self.envelope(fields);
        self.c1
            .receipt(&self.request.owner.identity, &data, self.at(ms))
    }
    fn finish(&mut self, id: &str, ms: u64) -> Result<Value> {
        let at = self.at(ms);
        self.runtime.finish(
            &self.request.owner,
            &self.request.task_id,
            id,
            &mut self.c1,
            at,
        )
    }
    fn stop(&mut self, ms: u64) -> Value {
        let at = self.at(ms);
        self.runtime
            .cancel(&self.request.owner, &self.request.task_id, &mut self.c1, at)
            .unwrap()
    }
    fn canonical_wave_candidate(&mut self, id: &str, ms: u64) {
        let at = self.at(ms);
        let o = &self.request.owner;
        self.c1
            .reserve_plan(&o.identity, &o.renderer, id, at)
            .unwrap();
        self.c1.store_candidate(&o.identity,&o.renderer,id,
            json!({"protocol_version":1,"plan_id":id,"duration_ms":WAVE_DURATION_MS,"action":"wave",
                "root_motion":{"kind":"stay"},"keyframes":[]}),WORLD,LITE_RIG_VERSION,at).unwrap();
    }
}

fn step_id(view: &Value) -> &str {
    view["step"]["step_id"].as_str().unwrap()
}
fn code<T: std::fmt::Debug>(result: Result<T>, expected: &str) {
    assert_eq!(result.unwrap_err().to_string(), expected);
}

#[test]
fn v1_and_v2_scene_waves_share_one_local_c1_candidate_and_verified_completion() {
    for contract in [MOTION_CONTRACT_VERSION, MOTION_CONTRACT_V2] {
        let mut f = Fixture::new(contract, "facing");
        let scene = f.scene_claim(0).unwrap();
        let id = step_id(&scene);
        assert_eq!(scene["step"]["c1_prepared"], true);
        assert_eq!(scene["step"]["c1_plan"]["action"], "wave");
        assert_eq!(scene["step"]["c1_plan"]["duration_ms"], WAVE_DURATION_MS);
        assert_eq!(scene["step"]["c1_plan"]["root_motion"]["kind"], "stay");
        assert_eq!(scene["step"]["c1_plan"]["plan_id"], id);
        assert_eq!(scene["goal"], json!(f.request.goal));
        let duplicate = f.scene_claim(1).unwrap();
        assert_eq!(step_id(&duplicate), id);
        assert_eq!(duplicate["step"]["c1_plan"], scene["step"]["c1_plan"]);
        f.observe_c1(0.0, 0.0, 2);
        let grant = f.claim_c1(id, 3).unwrap();
        assert_eq!(grant["action"], "wave");
        assert_eq!(grant["contract_version"], contract);
        assert_eq!(
            f.claim_c1(id, 4).unwrap()["execution_id"],
            grant["execution_id"]
        );
        f.receipt(&grant, 1, "started", 5).unwrap();
        f.receipt(&grant, 2, "completed", 1205).unwrap();
        code(f.finish(id, 1206), "scene_step_effect_pending");
        f.scene_observe(1207);
        let completed = f.finish(id, 1208).unwrap();
        assert_eq!(completed["status"], "completed");
        let proof = &completed["completed_prefix"][0];
        assert_eq!(proof["step_id"], id);
        assert_eq!(proof["source"], "c1_renderer_completed");
        assert_eq!(proof["c1_execution_id"], grant["execution_id"]);
        assert_eq!(proof["c1_receipt_seq"], 2);
        assert_eq!(
            completed["completed_prefix"],
            f.finish(id, 1209).unwrap()["completed_prefix"]
        );
    }
}

#[test]
fn delayed_c1_start_is_limited_by_the_original_scene_lease_and_status_revokes_it() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "facing");
    let scene = f.scene_claim(0).unwrap();
    let id = step_id(&scene);
    assert_eq!(scene["step"]["lease_remaining_ms"], 3200);
    f.scene_observe(2000);
    f.observe_c1(0.0, 0.0, 2000);
    let grant = f.claim_c1(id, 2000).unwrap();
    f.receipt(&grant, 1, "started", 2001).unwrap();
    assert_eq!(grant["lease_remaining_ms"], 1200);
    assert_eq!(f.c1_status(id, 3199)["status"], "started");
    assert_eq!(f.c1_status(id, 3200)["status"], "revoked_unconfirmed");
    let expired = f.scene_status(3201);
    assert_eq!(expired["status"], "unknown");
    assert_eq!(expired["unconfirmed_step"]["step_id"], id);
    assert_eq!(f.c1_status(id, 3201)["status"], "revoked_unconfirmed");
    code(
        f.receipt(&grant, 2, "completed", 3202),
        "motion_execution_revoked",
    );
    assert!(f.finish(id, 3203).is_err());
    assert_eq!(f.scene_status(3204)["completed_prefix"], json!([]));

    let mut late = Fixture::new(MOTION_CONTRACT_V2, "facing");
    let candidate = late.scene_claim(0).unwrap();
    let id = step_id(&candidate);
    late.scene_observe(2001);
    late.observe_c1(0.0, 0.0, 2001);
    code(late.c1_admission(id, 2001), "scene_resources_busy");
    assert_eq!(late.c1_status(id, 2001)["status"], "candidate_ready");
}

#[test]
fn initial_c1_capacity_failure_is_known_but_a_prepared_wave_retry_cannot_reopen_its_slot() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "facing");
    let o = &f.request.owner;
    let mut full = false;
    for i in 0..1024 {
        let id = format!("held-{i}");
        match f.c1.reserve_plan(&o.identity, &o.renderer, &id, f.start) {
            Ok(()) => {}
            Err(e) => {
                assert_eq!(e.to_string(), "motion_request_capacity");
                full = true;
                break;
            }
        }
    }
    assert!(full);
    code(f.scene_claim(0), "motion_request_capacity");
    let failed = f.scene_status(0);
    assert_eq!(failed["status"], "blocked");
    assert_eq!(failed["reason"], "scene_wave_prepare_failed");
    assert!(failed["unconfirmed_step"].is_null());
    assert!(failed["step"].is_null());
    f.c1_admission("ordinary", 0).unwrap();

    let mut sent = Fixture::new(MOTION_CONTRACT_V2, "facing");
    let first = sent.scene_claim(0).unwrap();
    let id = step_id(&first);
    let request = sent.envelope(json!({"request_id":id,"reason":"explicit_cancel"}));
    sent.c1
        .cancel(&sent.request.owner.identity, &request, sent.at(1))
        .unwrap();
    assert!(
        sent.scene_claim(2).is_err(),
        "a retired C1 candidate was restored"
    );
    let retained = sent.scene_status(3);
    assert_eq!(retained["status"], "awaiting_result");
    assert_eq!(retained["step"]["step_id"], id);
    assert_eq!(retained["step"]["c1_prepared"], true);
    code(sent.c1_admission("ordinary", 3), "scene_resources_busy");
}

#[test]
fn a_new_root_step_waits_for_the_uncertain_c1_deadline_and_a_later_scene_observation() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "clear");
    f.canonical_wave_candidate("older-c1", 0);
    f.observe_c1(0.0, 0.0, 0);
    let old = f.claim_c1("older-c1", 0).unwrap();
    let expiry = old["lease_remaining_ms"].as_u64().unwrap();
    let stop = f.envelope(json!({"request_id":"older-c1","reason":"explicit_cancel"}));
    f.c1.cancel(&f.request.owner.identity, &stop, f.at(1))
        .unwrap();
    code(f.scene_claim(10), "scene_c1_resources_busy");
    f.scene_observe(expiry - 1);
    code(f.scene_claim(expiry), "scene_observation_after_c1_required");
    f.scene_observe(expiry + 1);
    let new = f.scene_claim(expiry + 1).unwrap();
    assert_eq!(new["step"]["kind"], "approach_entity");
    assert_ne!(step_id(&new), "older-c1");
    code(
        f.c1_admission("another-c1", expiry + 2),
        "scene_resources_busy",
    );
}

#[test]
fn wave_start_and_finish_compare_the_two_observed_roots() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "facing");
    let scene = f.scene_claim(0).unwrap();
    let id = step_id(&scene);
    f.observe_c1(0.0001, 0.0, 1);
    code(f.c1_admission(id, 1), "scene_c1_root_mismatch");
    f.observe_c1(0.0, 0.1, 2);
    code(f.c1_admission(id, 2), "scene_c1_root_mismatch");
    f.observe_c1(0.0, 0.0, 3);
    let grant = f.claim_c1(id, 3).unwrap();
    f.receipt(&grant, 1, "started", 4).unwrap();
    f.receipt(&grant, 2, "completed", 1204).unwrap();
    f.scene_observe(1205);
    f.observe_c1(0.001, 0.0, 1206);
    code(f.finish(id, 1206), "scene_c1_root_mismatch");
    assert_eq!(f.scene_status(1206)["completed_prefix"], json!([]));
}

#[test]
fn a_real_c1_interruption_settles_only_its_owned_step_and_releases_its_original_hold() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "facing");
    let scene = f.scene_claim(0).unwrap();
    let id = step_id(&scene);
    f.observe_c1(0.0, 0.0, 1);
    let grant = f.claim_c1(id, 1).unwrap();
    f.receipt(&grant, 1, "started", 2).unwrap();
    let stopped = f.stop(3);
    assert_eq!(stopped["unconfirmed_step"]["step_id"], id);
    code(f.c1_admission("fresh-c1", 4), "scene_resources_busy");
    f.receipt(&grant, 2, "interrupted", 5).unwrap();
    let known = f.scene_status(6);
    assert_eq!(known["status"], "cancelled");
    assert!(known["unconfirmed_step"].is_null());
    assert_eq!(known["verified_interruption"]["step_id"], id);
    assert_eq!(
        known["verified_interruption"]["c1_execution_id"],
        grant["execution_id"]
    );
    assert_eq!(known["verified_interruption"]["c1_receipt_seq"], 2);
    assert_eq!(
        known["verified_interruption"]["source"],
        "c1_renderer_interrupted"
    );
    assert_eq!(known["completed_prefix"], json!([]));
    f.c1_admission("fresh-c1", 6).unwrap();
    let mut fresh = f.request.clone();
    fresh.task_id = "fresh-scene-wave".into();
    let later = f.at(7);
    f.runtime
        .create(&fresh.owner, &fresh, &mut f.c1, later)
        .unwrap();
    f.scene_observe(7);
    let active = f
        .runtime
        .claim(
            &fresh.owner,
            &fresh.task_id,
            &mut f.c1,
            WORLD,
            LITE_RIG_VERSION,
            later,
        )
        .unwrap();
    f.stop(8);
    assert_ne!(step_id(&active), id);
    code(f.c1_admission("unrelated", 8), "scene_resources_busy");
}

#[test]
fn replaying_a_proved_face_while_its_wave_is_pending_only_reads_the_saved_prefix() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "near");
    let turn = f.scene_claim(0).unwrap();
    let id = step_id(&turn);
    assert_eq!(turn["step"]["kind"], "face_entity");
    let elapsed = turn["step"]["skill"]["duration_ms"].as_u64().unwrap();
    f.scene.robot.yaw_rad = turn["step"]["skill"]["to_yaw_rad"].as_f64().unwrap();
    f.scene.tick += 1;
    f.scene_observe(elapsed);
    let proof = f.finish(id, elapsed).unwrap();
    assert_eq!(proof["completed_prefix"][0]["kind"], "face_entity");
    let wave = f.scene_claim(elapsed + 1).unwrap();
    assert_eq!(wave["step"]["kind"], "wave");
    // There is no C1 root sample yet: retrying an old terminal step cannot acquire or validate
    // the new wave, and consequently needs none of its actuation preconditions.
    let replay = f.finish(id, elapsed + 2).unwrap();
    assert_eq!(replay["completed_prefix"], proof["completed_prefix"]);
    assert_eq!(step_id(&replay), step_id(&wave));
    assert_eq!(
        f.c1_status(step_id(&wave), elapsed + 2)["status"],
        "candidate_ready"
    );
}

#[test]
fn a_completed_task_claim_remains_readable_while_an_unrelated_c1_grant_is_active() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "facing");
    let scene = f.scene_claim(0).unwrap();
    let id = step_id(&scene);
    f.observe_c1(0.0, 0.0, 1);
    let grant = f.claim_c1(id, 1).unwrap();
    f.receipt(&grant, 1, "started", 2).unwrap();
    f.receipt(&grant, 2, "completed", 1202).unwrap();
    f.scene_observe(1203);
    let completed = f.finish(id, 1203).unwrap();
    f.canonical_wave_candidate("ordinary-next", 1204);
    f.observe_c1(0.0, 0.0, 1204);
    let ordinary = f.claim_c1("ordinary-next", 1204).unwrap();
    assert_eq!(ordinary["status"], "authorized");
    let replay = f.scene_claim(1205).unwrap();
    assert_eq!(replay["status"], "completed");
    assert_eq!(replay["completed_prefix"], completed["completed_prefix"]);
    assert!(replay["step"].is_null());
    assert_eq!(f.c1_status("ordinary-next", 1205)["status"], "authorized");
}

#[test]
fn a_transient_c1_root_departure_is_retained_even_after_the_renderer_returns_to_start() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "facing");
    let scene = f.scene_claim(0).unwrap();
    let id = step_id(&scene);
    f.observe_c1(0.0, 0.0, 1);
    let grant = f.claim_c1(id, 1).unwrap();
    f.receipt(&grant, 1, "started", 2).unwrap();
    f.observe_c1(0.001, 0.0, 3);
    let when = f.at(3);
    assert!(
        f.runtime
            .observe_c1_witness(&f.request.owner.identity, &mut f.c1, when)
            .unwrap()
    );
    let saved = f.scene_status(3);
    assert_eq!(saved["status"], "unknown");
    assert_eq!(saved["reason"], "scene_c1_root_mismatch");
    assert_eq!(saved["unconfirmed_step"]["step_id"], id);
    f.observe_c1(0.0, 0.0, 4);
    let when = f.at(4);
    assert!(
        !f.runtime
            .observe_c1_witness(&f.request.owner.identity, &mut f.c1, when)
            .unwrap()
    );
    assert_eq!(f.c1_status(id, 4)["status"], "revoked_unconfirmed");
    assert!(f.receipt(&grant, 2, "completed", 5).is_err());
    f.scene_observe(6);
    assert!(f.finish(id, 7).is_err());
    assert_eq!(f.scene_status(8)["completed_prefix"], json!([]));
}

#[test]
fn an_interruption_rejected_by_c1_after_its_own_lease_cannot_settle_scene_uncertainty() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "facing");
    let view = f.scene_claim(0).unwrap();
    let id = step_id(&view);
    f.observe_c1(0.0, 0.0, 0);
    let grant = f.claim_c1(id, 0).unwrap();
    f.receipt(&grant, 1, "started", 1).unwrap();
    f.stop(2);
    let too_late = grant["lease_remaining_ms"].as_u64().unwrap() + 1;
    assert!(f.receipt(&grant, 2, "interrupted", too_late).is_err());
    let saved = f.scene_status(too_late);
    assert!(saved["verified_interruption"].is_null());
    assert_eq!(saved["unconfirmed_step"]["status"], "unknown");
    assert_eq!(saved["completed_prefix"], json!([]));
}

#[test]
fn both_scene_and_c1_observations_must_still_be_fresh_when_the_wave_is_verified() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "facing");
    let view = f.scene_claim(0).unwrap();
    let id = step_id(&view);
    f.observe_c1(0.0, 0.0, 1);
    let grant = f.claim_c1(id, 1).unwrap();
    f.receipt(&grant, 1, "started", 2).unwrap();
    f.receipt(&grant, 2, "completed", 2100).unwrap();
    code(f.finish(id, 2101), "scene_observation_stale");
    f.scene_observe(2102);
    code(f.finish(id, 2102), "scene_c1_observation_stale");
    assert_eq!(f.scene_status(2102)["completed_prefix"], json!([]));
    f.observe_c1(0.0, 0.0, 2103);
    let done = f.finish(id, 2104).unwrap();
    assert_eq!(done["status"], "completed");
    assert_eq!(done["completed_prefix"][0]["c1_receipt_seq"], 2);
}

#[test]
fn a_late_c1_receipt_cannot_start_or_finish_the_scene_wave_without_any_status_poll() {
    for started_in_time in [false, true] {
        let mut f = Fixture::new(MOTION_CONTRACT_V2, "facing");
        let view = f.scene_claim(0).unwrap();
        let id = step_id(&view);
        f.scene_observe(2000);
        f.observe_c1(0.0, 0.0, 2000);
        let grant = f.claim_c1(id, 2000).unwrap();
        if started_in_time {
            let data = f.envelope(
                json!({"execution_id":grant["execution_id"],"receipt_seq":1,"status":"started"}),
            );
            let now = f.at(2001);
            let o = &f.request.owner;
            f.runtime
                .accept_c1_receipt(&o.identity, &o.activity_id, &mut f.c1, &data, now)
                .unwrap();
        }
        let (seq, status) = if started_in_time {
            (2, "completed")
        } else {
            (1, "started")
        };
        let data = f.envelope(
            json!({"execution_id":grant["execution_id"],"receipt_seq":seq,"status":status}),
        );
        // The packet itself is the first event after the enclosing scene lease; C1 would
        // otherwise expose its independently issued authorization until t=5200.
        let now = f.at(3201);
        let o = &f.request.owner;
        code(
            f.runtime
                .accept_c1_receipt(&o.identity, &o.activity_id, &mut f.c1, &data, now),
            "motion_execution_revoked",
        );
        assert_eq!(f.c1_status(id, 3201)["status"], "revoked_unconfirmed");
        let unknown = f.scene_status(3201);
        assert_eq!(unknown["status"], "unknown");
        assert_eq!(unknown["completed_prefix"], json!([]));
    }
}

#[test]
fn scoped_c1_cancel_immediately_stops_only_its_prepared_scene_wave() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "facing");
    let owner = f.request.owner.clone();
    let mut queued = f.request.clone();
    queued.task_id = "next-wave".into();
    f.runtime
        .create(&owner, &queued, &mut f.c1, f.start)
        .unwrap();
    let scene = f.scene_claim(0).unwrap();
    let id = step_id(&scene);
    f.observe_c1(0.0, 0.0, 1);
    let c1_grant = f.claim_c1(id, 1).unwrap();
    f.receipt(&c1_grant, 1, "started", 2).unwrap();

    let when = f.at(3);
    let unrelated = f.envelope(json!({"request_id":"unrelated","reason":"explicit_cancel"}));
    let ack = f.c1.cancel(&owner.identity, &unrelated, when).unwrap();
    assert_eq!(ack["renderer_retired"], false);
    f.runtime
        .after_c1_cancel(
            &owner.identity,
            &owner.renderer,
            Some("unrelated"),
            false,
            &mut f.c1,
            when,
        )
        .unwrap();
    assert_eq!(
        f.runtime
            .tasks
            .status(&owner, &f.request.task_id, when)
            .unwrap()["step"]["step_id"],
        id
    );
    assert!(f.runtime.tasks.status(&owner, "unrelated", when).is_err());

    let when = f.at(4);
    let message = f.envelope(json!({"request_id":id,"reason":"explicit_cancel"}));
    let ack = f.c1.cancel(&owner.identity, &message, when).unwrap();
    assert_eq!(ack["status"], "revoked_unconfirmed");
    f.runtime
        .after_c1_cancel(
            &owner.identity,
            &owner.renderer,
            Some(id),
            false,
            &mut f.c1,
            when,
        )
        .unwrap();
    // Inspect the scene kernel before calling any additional public reconcile/status hook.
    let stopped = f
        .runtime
        .tasks
        .status(&owner, &f.request.task_id, when)
        .unwrap();
    assert_eq!(stopped["status"], "cancelled");
    assert_eq!(stopped["unconfirmed_step"]["step_id"], id);
    assert_eq!(stopped["unconfirmed_step"]["status"], "unknown");
    assert_eq!(stopped["completed_prefix"], json!([]));
    assert_eq!(
        f.runtime
            .tasks
            .status(&owner, &queued.task_id, when)
            .unwrap()["status"],
        "queued"
    );

    f.scene_observe(3300);
    let when = f.at(3300);
    let next = f
        .runtime
        .claim(
            &owner,
            &queued.task_id,
            &mut f.c1,
            WORLD,
            LITE_RIG_VERSION,
            when,
        )
        .unwrap();
    let next_id = step_id(&next);
    assert_ne!(next_id, id);
    f.runtime
        .after_c1_cancel(
            &owner.identity,
            &owner.renderer,
            Some(id),
            false,
            &mut f.c1,
            when,
        )
        .unwrap();
    assert_eq!(
        f.runtime
            .tasks
            .status(&owner, &queued.task_id, when)
            .unwrap()["step"]["step_id"],
        next_id
    );
    assert_eq!(f.c1_status(next_id, 3300)["status"], "candidate_ready");
}

#[test]
fn c1_renderer_retirement_immediately_preempts_an_active_spatial_step_and_queued_scene_tasks() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "clear");
    let owner = f.request.owner.clone();
    let mut queued = f.request.clone();
    queued.task_id = "waiting".into();
    f.runtime
        .create(&owner, &queued, &mut f.c1, f.start)
        .unwrap();
    let active = f.scene_claim(0).unwrap();
    assert_eq!(active["step"]["kind"], "approach_entity");
    let data = f.envelope(json!({"request_id":"window-lifecycle","reason":"hidden"}));
    let when = f.at(1);
    let ack = f.c1.cancel(&owner.identity, &data, when).unwrap();
    assert_eq!(ack["renderer_retired"], true);
    f.runtime
        .after_c1_cancel(
            &owner.identity,
            &owner.renderer,
            Some("window-lifecycle"),
            true,
            &mut f.c1,
            when,
        )
        .unwrap();
    let active_status = f
        .runtime
        .tasks
        .status(&owner, &f.request.task_id, when)
        .unwrap();
    assert_eq!(active_status["status"], "cancelled");
    assert_eq!(
        active_status["unconfirmed_step"]["step_id"],
        step_id(&active)
    );
    let waiting = f
        .runtime
        .tasks
        .status(&owner, &queued.task_id, when)
        .unwrap();
    assert_eq!(waiting["status"], "cancelled");
    assert_eq!(waiting["steps_issued"], 0);
    assert!(waiting["unconfirmed_step"].is_null());
}

#[test]
fn a_retirement_from_the_predecessor_renderer_cannot_cancel_the_replacement_scene_owner() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "facing");
    let old = f.request.owner.clone();
    let prior = f.scene_claim(0).unwrap();
    let message = f.envelope(json!({"request_id":step_id(&prior),"reason":"unmounted"}));
    let when = f.at(1);
    let old_ack = f.c1.cancel(&old.identity, &message, when).unwrap();
    assert_eq!(old_ack["renderer_retired"], true);
    let when = f.at(2);
    let registration=f.c1.register(&old.identity,&json!({"contract_version":MOTION_CONTRACT_V2,
        "expected_identity":old.identity.as_value(),"renderer_instance_id":"replacement-renderer",
        "replaces_renderer":old.renderer,"rig":{"rig_id":"xiaoyu_lite","rig_version":"upper_limb_v1",
        "named_actions":["wave"],"keyframes":{"kind":"single_arm_v1","sides":["left"]}}}),when).unwrap();
    let mut new = old.clone();
    new.renderer = RendererBinding::from_wire(&registration["renderer"]).unwrap();
    new.backend.instance_id = "replacement-room".into();
    f.runtime.bind(&new, Some(&old), &mut f.c1, when).unwrap();
    f.request.owner = new.clone();
    f.scene.scene_instance_id = new.backend.instance_id.clone();
    f.scene_observe(3300);
    let when = f.at(3300);
    f.runtime.create(&new, &f.request, &mut f.c1, when).unwrap();
    let next = f.scene_claim(3300).unwrap();
    let live = step_id(&next);
    let when = f.at(3301);
    f.runtime
        .after_c1_cancel(
            &old.identity,
            &old.renderer,
            Some(step_id(&prior)),
            true,
            &mut f.c1,
            when,
        )
        .unwrap();
    assert_eq!(
        f.runtime
            .tasks
            .status(&new, &f.request.task_id, when)
            .unwrap()["step"]["step_id"],
        live
    );
    assert_eq!(f.c1_status(live, 3301)["status"], "candidate_ready");
}

#[test]
fn ordinary_long_v2_and_its_terminal_receipt_have_distinct_restart_barriers() {
    for completed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recovery.sqlite3");
        let mut f = Fixture::new(MOTION_CONTRACT_V2, "clear");
        let old = f.request.owner.clone();
        let mut runtime = SceneRuntime::default();
        runtime.tasks.attach_recovery(&path, f.start).unwrap();
        let id = "long-ordinary";
        f.c1.reserve_plan(&old.identity, &old.renderer, id, f.start)
            .unwrap();
        f.c1.store_candidate(
            &old.identity,
            &old.renderer,
            id,
            json!({"protocol_version":1,"plan_id":id,"duration_ms":10000,"action":"wave",
                "root_motion":{"kind":"stay"},"keyframes":[]}),
            WORLD,
            LITE_RIG_VERSION,
            f.start,
        )
        .unwrap();
        f.observe_c1(0.0, 0.0, 1);
        let moment = f.at(2);
        let mut grant = f.claim_c1(id, 2).unwrap();
        assert_eq!(grant["lease_remaining_ms"], 12000);
        runtime
            .record_c1_grant(&old.identity, &old.renderer, &mut grant, &mut f.c1, moment)
            .unwrap();
        let started = f.envelope(
            json!({"execution_id":grant["execution_id"],"receipt_seq":1,"status":"started"}),
        );
        let start_receipt = f.at(3);
        runtime
            .accept_c1_receipt(
                &old.identity,
                &old.activity_id,
                &mut f.c1,
                &started,
                start_receipt,
            )
            .unwrap();
        if completed {
            let done = f.envelope(
                json!({"execution_id":grant["execution_id"],"receipt_seq":2,"status":"completed"}),
            );
            let end_receipt = f.at(10003);
            runtime
                .accept_c1_receipt(
                    &old.identity,
                    &old.activity_id,
                    &mut f.c1,
                    &done,
                    end_receipt,
                )
                .unwrap();
        }
        drop(runtime);
        drop(f);
        let mut fresh = Fixture::new(MOTION_CONTRACT_V2, "clear");
        let owner = fresh.request.owner.clone();
        let mut runtime = SceneRuntime::default();
        runtime.tasks.attach_recovery(&path, fresh.start).unwrap();
        let saved = runtime
            .recover_c1(&old.identity, &old.renderer, id)
            .unwrap()
            .unwrap();
        assert_eq!(
            saved["last_receipt"]["receipt_seq"],
            if completed { 2 } else { 1 }
        );
        assert_eq!(
            saved["status"],
            if completed { "completed" } else { "unknown" }
        );
        assert_eq!(saved["can_execute"], false);
        assert_eq!(saved["lease_remaining_ms"], 0);
        assert!(saved.get("plan").is_none() && saved.get("execution_id").is_none());
        assert!(
            runtime
                .recover_c1(&old.identity, &owner.renderer, id)
                .unwrap()
                .is_none()
        );
        if !completed {
            let before = fresh.at(11999);
            fresh.observe_c1(0.0, 0.0, 11999);
            code(
                runtime.check_sequence_admission(&mut fresh.c1, before),
                "scene_resources_busy",
            );
            let edge = fresh.at(12000);
            code(
                runtime.check_c1_admission(
                    &owner.identity,
                    &owner.activity_id,
                    &owner.renderer,
                    "new",
                    &mut fresh.c1,
                    edge,
                ),
                "scene_observation_after_release_required",
            );
        }
        let allowed_ms = if completed { 1 } else { 12001 };
        fresh.observe_c1(0.0, 0.0, allowed_ms);
        let allowed = fresh.at(allowed_ms);
        runtime
            .check_c1_admission(
                &owner.identity,
                &owner.activity_id,
                &owner.renderer,
                "new",
                &mut fresh.c1,
                allowed,
            )
            .unwrap();
        code(
            runtime.check_c1_admission(
                &owner.identity,
                &owner.activity_id,
                &owner.renderer,
                id,
                &mut fresh.c1,
                allowed,
            ),
            "motion_request_id_used",
        );
    }
}

#[test]
fn a_failed_durable_claim_is_revoked_before_a_reply_can_escape() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "clear");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("recovery.sqlite3");
    let mut runtime = SceneRuntime::default();
    runtime.tasks.attach_recovery(&path, f.start).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER unavailable BEFORE INSERT ON motion_recovery_v1 BEGIN SELECT RAISE(ABORT,'test unavailable'); END;").unwrap();
    let id = "withheld";
    f.canonical_wave_candidate(id, 0);
    f.observe_c1(0.0, 0.0, 1);
    let mut grant = f.claim_c1(id, 2).unwrap();
    let at = f.at(2);
    let o = &f.request.owner;
    assert!(
        runtime
            .record_c1_grant(&o.identity, &o.renderer, &mut grant, &mut f.c1, at)
            .is_err()
    );
    assert_eq!(f.c1_status(id, 3)["status"], "revoked_unconfirmed");
    assert!(f.claim_c1(id, 3).is_err());
}

#[test]
fn journal_failure_during_stop_retires_the_waving_owner_and_all_preempted_tasks() {
    for explicit_stop in [false, true] {
        let mut f = Fixture::new(MOTION_CONTRACT_V2, "facing");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scene.sqlite3");
        let o = f.request.owner.clone();
        let mut runtime = SceneRuntime::default();
        runtime.tasks.attach_recovery(&path, f.start).unwrap();
        runtime.bind(&o, None, &mut f.c1, f.start).unwrap();
        runtime
            .observe(&o, f.scene.clone(), &mut f.c1, f.start)
            .unwrap();
        runtime.create(&o, &f.request, &mut f.c1, f.start).unwrap();
        let mut queued = f.request.clone();
        queued.task_id = "waiting-task".into();
        runtime.create(&o, &queued, &mut f.c1, f.start).unwrap();
        let scene = runtime
            .claim(
                &o,
                &f.request.task_id,
                &mut f.c1,
                WORLD,
                LITE_RIG_VERSION,
                f.start,
            )
            .unwrap();
        let id = step_id(&scene);
        f.observe_c1(0.0, 0.0, 1);
        let start = f.at(2);
        runtime
            .check_c1_admission(
                &o.identity,
                &o.activity_id,
                &o.renderer,
                id,
                &mut f.c1,
                start,
            )
            .unwrap();
        let data = f.envelope(json!({"request_id":id}));
        let grant =
            f.c1.claim(&o.identity, &data, WORLD, LITE_RIG_VERSION, start)
                .unwrap();
        assert_eq!(grant["status"], "authorized");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TRIGGER write_unavailable BEFORE UPDATE ON scene_recovery_v1
            BEGIN SELECT RAISE(ABORT,'test unavailable'); END;",
        )
        .unwrap();
        let stop_time = f.at(3);
        if explicit_stop {
            assert!(
                runtime
                    .cancel(&o, &f.request.task_id, &mut f.c1, stop_time)
                    .is_err()
            );
        } else {
            assert!(runtime.preempt(&mut f.c1, stop_time).is_err());
        }
        assert_eq!(f.c1_status(id, 3)["status"], "revoked_unconfirmed");
        assert!(f.receipt(&grant, 1, "started", 4).is_err());
        db.execute_batch("DROP TRIGGER write_unavailable").unwrap();
        let read = f.at(5);
        let stopped = runtime
            .status(&o, &f.request.task_id, &mut f.c1, read)
            .unwrap();
        assert_eq!(stopped["status"], "cancelled");
        assert_eq!(stopped["unconfirmed_step"]["step_id"], id);
        assert_eq!(stopped["completed_prefix"], json!([]));
        assert_eq!(
            runtime
                .status(&o, &queued.task_id, &mut f.c1, read)
                .unwrap()["status"],
            if explicit_stop { "queued" } else { "cancelled" }
        );
    }
}

#[test]
fn invalid_archived_scene_and_c1_payloads_fail_closed_and_later_valid_reads_still_work() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "clear");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scene.sqlite3");
    let owner = f.request.owner.clone();
    let mut runtime = SceneRuntime::default();
    runtime.tasks.attach_recovery(&path, f.start).unwrap();
    runtime.bind(&owner, None, &mut f.c1, f.start).unwrap();
    runtime
        .create(&owner, &f.request, &mut f.c1, f.start)
        .unwrap();
    f.canonical_wave_candidate("recorded", 0);
    f.observe_c1(0.0, 0.0, 1);
    let mut grant = f.claim_c1("recorded", 2).unwrap();
    let orig = f.at(2);
    runtime
        .record_c1_grant(
            &owner.identity,
            &owner.renderer,
            &mut grant,
            &mut f.c1,
            orig,
        )
        .unwrap();
    drop(runtime);
    let mut new = SceneRuntime::default();
    new.tasks.attach_recovery(&path, f.at(10)).unwrap();
    let mut current = owner.clone();
    current.backend.instance_id = "new-classroom".into();
    let boot = f.at(10);
    new.bind(&current, None, &mut f.c1, boot).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    for (table, is_c1) in [("motion_recovery_v1", true), ("scene_recovery_v1", false)] {
        let good: String = db
            .query_row(&format!("SELECT facts FROM {table}"), [], |r| r.get(0))
            .unwrap();
        let mut extra: Value = serde_json::from_str(&good).unwrap();
        extra["plan"] = json!({"unexpected":true});
        let mut nested: Value = serde_json::from_str(&good).unwrap();
        if is_c1 {
            nested["can_execute"] = json!(true);
        } else {
            nested["completed_prefix"] = json!([{"step_id":"invented","plan":"unexpected"}]);
        }
        let mut completed_without_proof: Value = serde_json::from_str(&good).unwrap();
        completed_without_proof["status"] = json!("completed");
        let update = format!("UPDATE {table} SET facts=?1");
        for damaged in [
            String::from("1"),
            String::from("[]"),
            extra.to_string(),
            nested.to_string(),
            completed_without_proof.to_string(),
        ] {
            db.execute(&update, [damaged]).unwrap();
            let read = if is_c1 {
                new.recover_c1(&owner.identity, &owner.renderer, "recorded")
                    .map(|r| r.unwrap())
            } else {
                new.recover(&current, &owner, &f.request.task_id, f.at(11))
            };
            code(read, "scene_recovery_record_invalid");
        }
        db.execute(&update, [good]).unwrap();
        let restored = if is_c1 {
            new.recover_c1(&owner.identity, &owner.renderer, "recorded")
                .unwrap()
                .unwrap()
        } else {
            new.recover(&current, &owner, &f.request.task_id, f.at(12))
                .unwrap()
        };
        assert_eq!(restored["read_only"], true);
        assert!(restored.get("plan").is_none());
    }
}

#[test]
fn a_replayed_live_grant_survives_a_failed_journal_refresh() {
    let mut f = Fixture::new(MOTION_CONTRACT_V2, "clear");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scene.sqlite3");
    let mut runtime = SceneRuntime::default();
    runtime.tasks.attach_recovery(&path, f.start).unwrap();
    let owner = f.request.owner.clone();
    f.canonical_wave_candidate("active", 0);
    f.observe_c1(0.0, 0.0, 1);
    let mut grant = f.claim_c1("active", 2).unwrap();
    let original = f.at(2);
    runtime
        .record_c1_grant(
            &owner.identity,
            &owner.renderer,
            &mut grant,
            &mut f.c1,
            original,
        )
        .unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER unavailable BEFORE UPDATE ON motion_recovery_v1 BEGIN SELECT RAISE(ABORT,'test unavailable'); END;").unwrap();
    let started = f
        .envelope(json!({"execution_id":grant["execution_id"],"receipt_seq":1,"status":"started"}));
    let receipt_time = f.at(3);
    assert!(
        runtime
            .accept_c1_receipt(
                &owner.identity,
                &owner.activity_id,
                &mut f.c1,
                &started,
                receipt_time
            )
            .is_err()
    );
    let mut replay = f.claim_c1("active", 4).unwrap();
    assert_eq!(replay["replay"], true);
    let retry = f.at(4);
    assert!(
        runtime
            .record_c1_grant(
                &owner.identity,
                &owner.renderer,
                &mut replay,
                &mut f.c1,
                retry
            )
            .is_err()
    );
    assert_eq!(f.c1_status("active", 5)["status"], "started");
    db.execute_batch("DROP TRIGGER unavailable").unwrap();
    let received = f.at(6);
    assert_eq!(
        runtime
            .accept_c1_receipt(
                &owner.identity,
                &owner.activity_id,
                &mut f.c1,
                &started,
                received
            )
            .unwrap()["replay"],
        true
    );
}

#[test]
fn a_root_departure_retires_the_wave_before_its_own_or_an_unrelated_journal_write() {
    for pending_other_stop in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scene.sqlite3");
        let mut f = Fixture::setup(MOTION_CONTRACT_V2, "facing", Some(&path));
        let owner = f.request.owner.clone();
        let scene = f.scene_claim(0).unwrap();
        let id = step_id(&scene);
        f.observe_c1(0.0, 0.0, 1);
        let grant = f.claim_c1(id, 2).unwrap();
        f.receipt(&grant, 1, "started", 3).unwrap();
        let db = rusqlite::Connection::open(&path).unwrap();
        if pending_other_stop {
            db.execute_batch("CREATE TRIGGER unavailable BEFORE INSERT ON scene_recovery_v1 BEGIN SELECT RAISE(ABORT,'test unavailable'); END;").unwrap();
            let now = f.at(4);
            assert!(
                f.runtime
                    .cancel(&owner, "other-task", &mut f.c1, now)
                    .is_err()
            );
        } else {
            db.execute_batch("CREATE TRIGGER unavailable BEFORE UPDATE ON scene_recovery_v1 BEGIN SELECT RAISE(ABORT,'test unavailable'); END;").unwrap();
        }
        f.observe_c1(0.001, 0.0, 5);
        let when = f.at(5);
        assert!(
            f.runtime
                .observe_c1_witness(&owner.identity, &mut f.c1, when)
                .is_err()
        );
        assert_eq!(f.c1_status(id, 5)["status"], "revoked_unconfirmed");
        assert!(f.runtime.prepared_wave.is_none());
        db.execute_batch("DROP TRIGGER unavailable").unwrap();
        f.observe_c1(0.0, 0.0, 6);
        let when = f.at(6);
        assert!(
            !f.runtime
                .observe_c1_witness(&owner.identity, &mut f.c1, when)
                .unwrap()
        );
        let facts = f.scene_status(7);
        assert_eq!(facts["status"], "unknown");
        assert_eq!(facts["reason"], "scene_c1_root_mismatch");
        assert_eq!(facts["unconfirmed_step"]["step_id"], id);
        assert_eq!(facts["completed_prefix"], json!([]));
        assert!(f.receipt(&grant, 2, "completed", 1205).is_err());
    }
}

#[test]
fn an_accepted_backend_replacement_stops_its_wave_even_if_the_archive_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scene.sqlite3");
    let mut f = Fixture::setup(MOTION_CONTRACT_V2, "facing", Some(&path));
    let old = f.request.owner.clone();
    let scene = f.scene_claim(0).unwrap();
    let id = step_id(&scene);
    f.observe_c1(0.0, 0.0, 1);
    let grant = f.claim_c1(id, 2).unwrap();
    let mut next = old.clone();
    next.backend.instance_id = "new-verified-room".into();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER unavailable BEFORE UPDATE ON scene_recovery_v1 BEGIN SELECT RAISE(ABORT,'test unavailable'); END;").unwrap();
    let when = f.at(3);
    code(
        f.runtime.bind(&next, None, &mut f.c1, when),
        "scene_predecessor_mismatch",
    );
    assert_eq!(f.c1_status(id, 3)["status"], "authorized");
    assert!(f.runtime.bind(&next, Some(&old), &mut f.c1, when).is_err());
    assert_eq!(f.runtime.current_owner(), Some(&next));
    assert_eq!(f.c1_status(id, 3)["status"], "revoked_unconfirmed");
    assert!(f.runtime.prepared_wave.is_none());
    assert!(f.receipt(&grant, 1, "started", 4).is_err());
    db.execute_batch("DROP TRIGGER unavailable").unwrap();
    let when = f.at(5);
    assert_eq!(
        f.runtime.bind(&next, Some(&old), &mut f.c1, when).unwrap()["replay"],
        true
    );
    let archive = f
        .runtime
        .recover(&next, &old, &f.request.task_id, when)
        .unwrap();
    assert_eq!(archive["status"], "unknown");
    assert_eq!(archive["reason"], "scene_owner_replaced");
    assert_eq!(archive["unconfirmed_step"]["step_id"], id);
    assert_eq!(archive["completed_prefix"], json!([]));
}
