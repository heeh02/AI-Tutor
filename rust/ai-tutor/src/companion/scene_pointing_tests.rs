use super::*;
use crate::companion::{CompanionIdentity, RendererBinding, motion::LITE_RIG_VERSION};

struct Fixture {
    c1: MotionExecutionKernel,
    owner: SceneOwner,
    scene: SceneSnapshot,
    now: Instant,
    execution_id: String,
}

fn sample(owner: &SceneOwner, seq: u64, angle: f64) -> Value {
    json!({"contract_version":MOTION_CONTRACT_V2,"expected_identity":owner.identity.as_value(),"renderer":owner.renderer,
        "observation_seq":seq,"position":[0.0,0.0,0.5],"yaw_deg":0.0,
        "joint_pose":{"ownership_epoch":1,"joints":{"elbow_left":{"owner":"motion","axes":{"bend":angle}}}}})
}

impl Fixture {
    fn new(goal: f64) -> Result<Self> {
        let now = Instant::now();
        let mut c1 = MotionExecutionKernel::default();
        let identity = CompanionIdentity::from_wire(
            &json!({"namespace":"simulator","learner_id":"l1","learner_epoch":1,
            "session_id":"s1","generation":2}),
        )?;
        let reg = c1.register(&identity, &json!({"contract_version":MOTION_CONTRACT_V2,
            "expected_identity":identity.as_value(),"renderer_instance_id":"tab-1","rig":{"rig_id":"xiaoyu_lite",
            "rig_version":"upper_limb_v1","named_actions":[],"keyframes":{"kind":"single_arm_v1","sides":["left"]}}}), now)?;
        let renderer = RendererBinding::from_wire(&reg["renderer"])?;
        let owner = SceneOwner::from_wire(&json!({"protocol_version":"companion_scene_task_v1",
            "expected_identity":identity.as_value(),"renderer":renderer,"scope":{"activity_id":"activity"},
            "backend":{"kind":"kinematic_v1","instance_id":"world-1"}}))?;
        let scene = SceneSnapshot::from_wire(
            &json!({"schema_version":"companion_scene_snapshot_room_v1",
            "scene_instance_id":"world-1","observation_seq":1,"tick":0,"layout_revision":1,
            "robot":{"x":0.0,"z":0.5,"yaw_rad":0.0,"radius":0.12},
            "entities":[{"entity_id":"block","kind":"target","revision":1,"x":0.8,"z":0.5,"half_x":0.06,"half_z":0.08}]}),
        )?;
        c1.reserve_plan(&identity, &renderer, "point-step", now)?;
        let plan = json!({"protocol_version":1,"plan_id":"point-step","duration_ms":200,"root_motion":{"kind":"stay"},
            "action":null,"keyframes":[{"at_ms":200,"joints":{"elbow_left":{"bend":goal}}}]});
        c1.store_candidate(
            &identity,
            &renderer,
            "point-step",
            plan,
            "world-rev",
            LITE_RIG_VERSION,
            now,
        )?;
        c1.observe(&identity, &sample(&owner, 1, 0.0), now)?;
        let grant = c1.claim(
            &identity,
            &json!({"contract_version":MOTION_CONTRACT_V2,"expected_identity":identity.as_value(),
            "renderer":renderer,"request_id":"point-step"}),
            "world-rev",
            LITE_RIG_VERSION,
            now,
        )?;
        let execution_id = grant["execution_id"].as_str().unwrap().to_owned();
        Ok(Self {
            owner,
            c1,
            scene,
            now,
            execution_id,
        })
    }

    fn step(&self) -> PointingStepContext<'_> {
        PointingStepContext {
            owner: &self.owner,
            task_id: "activity-task",
            step_id: "point-step",
            target_entity_id: "block",
            side: ArmSide::Left,
            frame_floor: 8,
            issued: self.now,
            expires: self.now + Duration::from_secs(2),
        }
    }

    fn window(&self) -> Result<PointingEvidenceWindow> {
        PointingEvidenceWindow::capture(
            SCENE_POINTING_EVIDENCE_VERSION,
            self.step(),
            &self.scene,
            &self.c1,
            self.now,
        )
    }

    fn finish(&mut self, angle: f64) -> Result<()> {
        for (seq, status, ms) in [(1, "started", 1), (2, "completed", 201)] {
            let body = json!({"contract_version":MOTION_CONTRACT_V2,"expected_identity":self.owner.identity.as_value(),
                "renderer":self.owner.renderer,"execution_id":self.execution_id,"status":status,"receipt_seq":seq});
            self.c1.receipt(
                &self.owner.identity,
                &body,
                self.now + Duration::from_millis(ms),
            )?;
        }
        self.now += Duration::from_millis(202);
        self.c1.observe(
            &self.owner.identity,
            &sample(&self.owner, 2, angle),
            self.now,
        )?;
        self.scene.observation_seq += 1;
        Ok(())
    }

    // B's IK, ray query, and GPU callback are fixtures in these Core tests.
    fn observations(&self) -> (Value, Value) {
        let ray = json!({"version":"b_scene_point_readback_v1","source":"three_scene_geometry","status":"ray_target",
            "target_id":"block","target_revision":1,"ray":{"origin":{"x":0.34,"y":0.2,"z":0.5},
            "direction":{"x":1,"y":0,"z":0},"range":8},"hit":{"point":{"x":0.74,"y":0.2,"z":0.5},"distance":0.4},
            "finger_ndc":{"x":0.02,"y":0.1,"z":0.3},"target_ndc":{"x":0.5,"y":0.2,"z":0.2}});
        let geometry = json!({"schema_version":SCENE_POINTING_EVIDENCE_VERSION,"task_id":"activity-task","step_id":"point-step",
            "scene_instance_id":"world-1","renderer":self.owner.renderer,"scene_observation_seq":2,"frame_seq":12,
            "joint_observation_seq":2,"execution_id":self.execution_id,"pose_status":"aim_pose_reached","readback":ray});
        let presentation = json!({"schema_version":SCENE_POINTING_EVIDENCE_VERSION,"source":"webgl_gpu_completed",
            "task_id":"activity-task","step_id":"point-step","execution_id":self.execution_id,"renderer":self.owner.renderer,
            "scene_instance_id":"world-1","target_entity_id":"block","target_revision":1,"layout_revision":1,
            "scene_observation_seq":2,"joint_observation_seq":2,"tick":0,"first_frame_seq":9,"frame_seq":12,
            "frames_presented":4,"max_gap_ms":75.0,"target_drawn":true,"fingertip_drawn":true});
        (geometry, presentation)
    }

    fn verify(
        &self,
        window: &PointingEvidenceWindow,
        geometry: &Value,
    ) -> Result<PointingEvidenceMatch> {
        window.verify(
            PointingReadback {
                owner: &self.owner,
                scene: &self.scene,
                scene_received: self.now,
                geometry,
            },
            &self.c1,
            self.now,
        )
    }
}

#[test]
fn active_point_pairs_a_real_c1_grant_and_receipts_with_independent_renderer_references()
-> Result<()> {
    let mut f = Fixture::new(10.0)?;
    let mut window = f.window()?;
    // Even a convincing geometry/presentation pair cannot complete a C1 action.
    let (geometry, gpu) = f.observations();
    let mut future_scene = f.scene.clone();
    future_scene.observation_seq += 1;
    assert_eq!(
        window
            .verify(
                PointingReadback {
                    owner: &f.owner,
                    scene: &future_scene,
                    scene_received: f.now,
                    geometry: &geometry,
                },
                &f.c1,
                f.now
            )
            .unwrap_err()
            .to_string(),
        "scene_point_receipt"
    );
    f.finish(10.0)?;
    assert_eq!(
        f.verify(&window, &geometry).unwrap_err().to_string(),
        "scene_point_frame_required"
    );
    window.record_presentation(&f.owner, &gpu, f.now)?;
    let fact = serde_json::to_value(f.verify(&window, &geometry)?)?;
    assert_eq!(fact["target_entity_id"], "block");
    assert_eq!(fact["target_revision"], 1);
    assert_eq!(fact["c1_receipt_seq"], 2);
    assert_eq!(fact["joint_observation_seq"], 2);
    assert_eq!(fact["gpu_frame_seq"], 12);
    assert_eq!(fact["c1_execution_id"], f.execution_id);
    assert!(fact.get("learner_answer").is_none());
    Ok(())
}

#[test]
fn point_rejects_occlusion_unreachable_pose_misalignment_dropped_frames_and_bare_ray() -> Result<()>
{
    let mut f = Fixture::new(10.0)?;
    let mut window = f.window()?;
    f.finish(10.0)?;
    let (geometry, gpu) = f.observations();
    window.record_presentation(&f.owner, &gpu, f.now)?;
    for (path, value, code) in [
        (
            "/readback/status",
            json!("occluded"),
            "scene_point_visibility",
        ),
        ("/pose_status", json!("unreachable"), "scene_point_pose"),
        (
            "/readback/target_id",
            json!("blue-block"),
            "scene_point_target",
        ),
        ("/readback/target_revision", json!(2), "scene_point_target"),
        (
            "/readback/target_ndc/x",
            json!(1.01),
            "scene_point_visibility",
        ),
        ("/readback/hit/point/z", json!(0.2), "scene_point_ray"),
        ("/readback/ray/direction/x", json!(1.5), "scene_point_ray"),
        ("/frame_seq", json!(11), "scene_point_pose"),
        (
            "/renderer/renderer_instance_id",
            json!("another-tab"),
            "scene_point_pose",
        ),
    ] {
        let mut bad = geometry.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert_eq!(
            f.verify(&window, &bad).unwrap_err().to_string(),
            code,
            "{path}"
        );
    }
    for (key, value, code) in [
        ("target_drawn", json!(false), "scene_point_presentation"),
        (
            "source",
            json!("request_animation_frame"),
            "scene_point_presentation_binding",
        ),
        ("frames_presented", json!(3), "scene_point_presentation"),
        ("first_frame_seq", json!(8), "scene_point_presentation"),
        ("max_gap_ms", json!(250.01), "scene_point_presentation"),
        (
            "joint_observation_seq",
            json!(1),
            "scene_point_presentation_binding",
        ),
        (
            "step_id",
            json!("old-step"),
            "scene_point_presentation_binding",
        ),
    ] {
        let mut bad = gpu.clone();
        bad[key] = value;
        assert_eq!(
            window
                .record_presentation(&f.owner, &bad, f.now)
                .unwrap_err()
                .to_string(),
            code,
            "{key}"
        );
    }
    let mut skipped_prefix = gpu.clone();
    skipped_prefix["first_frame_seq"] = json!(10);
    skipped_prefix["frames_presented"] = json!(3);
    assert_eq!(
        window
            .record_presentation(&f.owner, &skipped_prefix, f.now)
            .unwrap_err()
            .to_string(),
        "scene_point_presentation"
    );
    assert!(f.verify(&window, &geometry["readback"]).is_err());
    f.scene.entities[0].revision += 1;
    assert_eq!(
        f.verify(&window, &geometry).unwrap_err().to_string(),
        "scene_point_dependencies"
    );
    Ok(())
}

#[test]
fn point_rejects_unnegotiated_noop_wrong_arm_mismatched_joint_and_expired_observation() -> Result<()>
{
    let mut f = Fixture::new(10.0)?;
    assert!(PointingEvidenceWindow::capture("other", f.step(), &f.scene, &f.c1, f.now).is_err());
    let mut other = f.step();
    other.side = ArmSide::Right;
    assert!(
        PointingEvidenceWindow::capture(
            SCENE_POINTING_EVIDENCE_VERSION,
            other,
            &f.scene,
            &f.c1,
            f.now
        )
        .is_err()
    );
    assert!(Fixture::new(0.0)?.window().is_err());
    let mut window = f.window()?;
    f.finish(5.0)?;
    let (geometry, gpu) = f.observations();
    window.record_presentation(&f.owner, &gpu, f.now)?;
    assert_eq!(
        f.verify(&window, &geometry).unwrap_err().to_string(),
        "scene_point_joints"
    );
    f.now += START_POSE_FRESHNESS + Duration::from_nanos(1);
    assert_eq!(
        f.verify(&window, &geometry).unwrap_err().to_string(),
        "scene_point_observation"
    );
    f.now += Duration::from_secs(2);
    assert_eq!(
        f.verify(&window, &geometry).unwrap_err().to_string(),
        "scene_point_window"
    );
    Ok(())
}

#[test]
fn replayed_gpu_frame_keeps_its_original_clock_and_cannot_acquire_new_ownership() -> Result<()> {
    let mut f = Fixture::new(10.0)?;
    let mut window = f.window()?;
    let (geometry, gpu) = f.observations();
    // This GPU message preceded Core's terminal C1 receipt. An identical late replay
    // must retain the original receipt time and cannot turn it into a postcondition.
    window.record_presentation(&f.owner, &gpu, f.now)?;
    f.finish(10.0)?;
    window.record_presentation(&f.owner, &gpu, f.now)?;
    assert_eq!(
        f.verify(&window, &geometry).unwrap_err().to_string(),
        "scene_point_observation"
    );
    let mut conflicting = gpu.clone();
    conflicting["max_gap_ms"] = json!(5.0);
    assert_eq!(
        window
            .record_presentation(&f.owner, &conflicting, f.now)
            .unwrap_err()
            .to_string(),
        "scene_point_frame_conflict"
    );
    let mut foreign = f.owner.clone();
    foreign.backend.instance_id = "other".into();
    assert_eq!(
        window
            .record_presentation(&foreign, &gpu, f.now)
            .unwrap_err()
            .to_string(),
        "scene_point_owner"
    );
    let mut next = gpu;
    next["frame_seq"] = json!(13);
    next["frames_presented"] = json!(5);
    window.record_presentation(&f.owner, &next, f.now)?;
    let mut geometry = geometry;
    geometry["frame_seq"] = json!(13);
    assert!(f.verify(&window, &geometry).is_ok());
    Ok(())
}

#[test]
fn a_contradictory_or_missing_intermediate_c1_root_cannot_be_erased_by_returning_to_target()
-> Result<()> {
    for read_intermediate in [true, false] {
        let mut f = Fixture::new(10.0)?;
        let mut window = f.window()?;
        let mut stray = sample(&f.owner, 2, 0.0);
        stray["position"][0] = json!(0.12);
        f.c1.observe(&f.owner.identity, &stray, f.now)?;
        if read_intermediate {
            assert_eq!(
                window
                    .observe_c1_root(&f.c1, f.now)
                    .unwrap_err()
                    .to_string(),
                "scene_point_root"
            );
        }
        // The unrelated C1 root may return before the final arm readback.
        let owner = &f.owner;
        for (seq, status, ms) in [(1, "started", 1), (2, "completed", 201)] {
            f.c1.receipt(&owner.identity,&json!({"contract_version":MOTION_CONTRACT_V2,
                "expected_identity":owner.identity.as_value(),"renderer":owner.renderer,"execution_id":f.execution_id,
                "receipt_seq":seq,"status":status}), f.now+Duration::from_millis(ms))?;
        }
        f.now += Duration::from_millis(202);
        f.c1.observe(&owner.identity, &sample(owner, 3, 10.0), f.now)?;
        f.scene.observation_seq += 1;
        let (mut geometry, mut gpu) = f.observations();
        geometry["joint_observation_seq"] = json!(3);
        gpu["joint_observation_seq"] = json!(3);
        window.record_presentation(&f.owner, &gpu, f.now)?;
        assert_eq!(
            f.verify(&window, &geometry).unwrap_err().to_string(),
            "scene_point_root"
        );
    }
    Ok(())
}
