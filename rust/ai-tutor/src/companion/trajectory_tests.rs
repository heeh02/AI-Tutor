use super::*;
use crate::companion::motion::MAX_TARGETS;
use serde_json::json;

fn rig(sides: &[&str]) -> ExecutionRig {
    ExecutionRig::from_wire(
        "companion_motion_c1_v2",
        &json!({"rig_id":"xiaoyu_lite","rig_version":"upper_limb_v1","named_actions":[],
                "keyframes":{"kind":"single_arm_v1","sides":sides}}),
    )
    .unwrap()
}

struct Fixture {
    identity: CompanionIdentity,
    renderer: RendererBinding,
    rig: ExecutionRig,
    now: Instant,
}

impl Fixture {
    fn new(sides: &[&str]) -> Self {
        let identity = CompanionIdentity::from_wire(&json!({
            "namespace":"simulator","learner_id":"l","learner_epoch":3,"session_id":"s","generation":4
        })).unwrap();
        let rig = rig(sides);
        let renderer = RendererBinding {
            renderer_instance_id: "mount-a".into(),
            execution_epoch: 9,
            rig_version: rig.rig_version().into(),
        };
        Self {
            identity,
            renderer,
            rig,
            now: Instant::now(),
        }
    }

    fn snapshot(&self, wire: &Value, sequence: u64, received: Instant) -> StartPoseSnapshot {
        StartPoseSnapshot::new(
            &self.identity,
            &self.renderer,
            sequence,
            ReportedJointPose::from_wire(wire).unwrap(),
            received,
        )
        .unwrap()
    }

    fn claim(
        &self,
        plan: &Value,
        epoch: u64,
        sample: &StartPoseSnapshot,
        now: Instant,
    ) -> Result<PoseBinding> {
        validate_arm_start(
            plan,
            &self.identity,
            &self.renderer,
            &self.rig,
            epoch,
            sample,
            now,
        )
    }
}

fn pose(side: &str, epoch: u64) -> Value {
    json!({"ownership_epoch":epoch,"joints":{
        (format!("shoulder_{side}")):{"owner":"motion","axes":{"lift":20,"swing":-10,"twist":5}},
        (format!("elbow_{side}")):{"owner":"motion","axes":{"bend":35}},
        (format!("wrist_{side}")):{"owner":"motion","axes":{"pitch":4,"yaw":-2}}
    }})
}

fn frame(at: u32, joint: &str, axis: &str, angle: f64) -> Value {
    json!({"at_ms":at,"joints":{(joint):{(axis):angle}}})
}

fn plan(frames: Vec<Value>) -> Value {
    json!({"protocol_version":1,"plan_id":"arm","duration_ms":1200,
        "action":null,"root_motion":{"kind":"stay"},"keyframes":frames})
}

#[test]
fn left_and_right_sparse_plans_bind_only_targeted_axes() {
    let f = Fixture::new(&["left", "right"]);
    for (side, expected) in [("left", ArmSide::Left), ("right", ArmSide::Right)] {
        let wrist = format!("wrist_{side}");
        let elbow = format!("elbow_{side}");
        let shoulder = format!("shoulder_{side}");
        let p = plan(vec![
            frame(100, &shoulder, "lift", 28.0),
            frame(400, &wrist, "pitch", -18.0),
            frame(750, &elbow, "bend", 65.0),
            frame(1100, &shoulder, "lift", 40.0),
        ]);
        let sample = f.snapshot(&pose(side, 7), 12, f.now);
        assert_eq!(
            validate_arm_plan(&p, f.rig.allowed_sides()).unwrap(),
            expected
        );
        let ticket = f
            .claim(&p, 7, &sample, f.now + Duration::from_millis(80))
            .unwrap();
        assert_eq!(ticket.side, expected);
        assert_eq!(ticket.first_frame_ms, 100);
        assert_eq!(ticket.observation_seq, 12);
        assert_eq!(ticket.ownership_epoch, 7);
        assert_eq!(ticket.sample_age_ms, 80);
        assert_eq!(ticket.source, "browser_renderer_report");
        assert_eq!(
            ticket.required_joints,
            vec![elbow.clone(), shoulder.clone(), wrist.clone()]
        );
        assert_eq!(
            serde_json::to_value(&ticket.start_angles).unwrap(),
            json!({
                (elbow):{"bend":35.0},(shoulder):{"lift":20.0},(wrist):{"pitch":4.0}
            })
        );
    }
}

#[test]
fn first_targets_use_actual_angles_and_each_axis_own_time() {
    let f = Fixture::new(&["left"]);
    let sample = f.snapshot(&pose("left", 3), 4, f.now);
    let mut p = plan(vec![
        frame(100, "shoulder_left", "lift", 32.0),
        frame(300, "shoulder_left", "swing", 26.0),
        frame(600, "elbow_left", "bend", 107.0),
    ]);
    f.claim(&p, 3, &sample, f.now).unwrap();
    // An axis first appearing at 300ms has 300ms from its own captured starting angle.
    for (index, joint, axis, excess) in [
        (0, "shoulder_left", "lift", 32.001),
        (1, "shoulder_left", "swing", 26.001),
        (2, "elbow_left", "bend", 107.001),
    ] {
        let mut bad = p.clone();
        bad["keyframes"][index]["joints"][joint][axis] = json!(excess);
        assert_eq!(
            f.claim(&bad, 3, &sample, f.now).unwrap_err().to_string(),
            "motion_start_pose_speed"
        );
    }
    p["keyframes"][0]["joints"]["shoulder_left"]["lift"] = json!(10.0);
    let mut changed = pose("left", 3);
    changed["joints"]["shoulder_left"]["axes"]["lift"] = json!(60.0);
    let actual = f.snapshot(&changed, 5, f.now);
    assert_eq!(
        f.claim(&p, 3, &actual, f.now).unwrap_err().to_string(),
        "motion_start_pose_speed"
    );
}

#[test]
fn zero_time_target_must_equal_observed_angle() {
    let f = Fixture::new(&["right"]);
    let sample = f.snapshot(&pose("right", 1), 1, f.now);
    let p = plan(vec![frame(0, "wrist_right", "yaw", -2.0)]);
    assert_eq!(f.claim(&p, 1, &sample, f.now).unwrap().first_frame_ms, 0);
    for target in [-2.00001, 0.0] {
        let p = plan(vec![frame(0, "wrist_right", "yaw", target)]);
        assert_eq!(
            f.claim(&p, 1, &sample, f.now).unwrap_err().to_string(),
            "motion_start_pose_speed"
        );
    }
}

#[test]
fn subsequent_sparse_targets_reuse_static_per_axis_speed_limit() {
    let f = Fixture::new(&["left"]);
    let mut wire = pose("left", 13);
    wire["joints"]["shoulder_left"]["axes"]["swing"] = json!(-60.0);
    let sample = f.snapshot(&wire, 9, f.now);
    let mut p = plan(vec![
        frame(0, "shoulder_left", "swing", -60.0),
        frame(450, "wrist_left", "pitch", 4.0),
        frame(1000, "shoulder_left", "swing", 60.0),
    ]);
    f.claim(&p, 13, &sample, f.now).unwrap();
    p["keyframes"][2]["at_ms"] = json!(999);
    assert_eq!(
        validate_arm_plan(&p, f.rig.allowed_sides())
            .unwrap_err()
            .to_string(),
        "motion_joint_speed"
    );
    assert_eq!(
        f.claim(&p, 13, &sample, f.now).unwrap_err().to_string(),
        "motion_joint_speed"
    );
}

#[test]
fn identity_binding_ownership_and_core_clock_must_match() {
    let f = Fixture::new(&["left"]);
    let wire = pose("left", 8);
    let sample = f.snapshot(&wire, 47, f.now);
    let p = plan(vec![frame(100, "shoulder_left", "lift", 20.0)]);
    let limit = f.now + START_POSE_FRESHNESS;
    assert_eq!(f.claim(&p, 8, &sample, limit).unwrap().sample_age_ms, 250);
    assert_eq!(
        f.claim(&p, 8, &sample, limit + Duration::from_nanos(1))
            .unwrap_err()
            .to_string(),
        "motion_start_pose_stale"
    );
    let future = f.snapshot(&wire, 48, f.now + Duration::from_nanos(1));
    assert_eq!(
        f.claim(&p, 8, &future, f.now).unwrap_err().to_string(),
        "motion_start_pose_future"
    );
    assert_eq!(
        f.claim(&p, 9, &sample, f.now).unwrap_err().to_string(),
        "motion_start_pose_epoch"
    );
    assert_eq!(
        f.claim(&p, 7, &sample, f.now).unwrap_err().to_string(),
        "motion_start_pose_epoch"
    );

    for (field, changed) in [
        ("learner_epoch", json!(4)),
        ("generation", json!(5)),
        ("session_id", json!("other")),
    ] {
        let mut data = f.identity.as_value();
        data[field] = changed;
        let other = CompanionIdentity::from_wire(&data).unwrap();
        assert_eq!(
            validate_arm_start(&p, &other, &f.renderer, &f.rig, 8, &sample, f.now)
                .unwrap_err()
                .to_string(),
            "motion_start_pose_identity"
        );
    }
    for (mount, epoch, rig_version) in [
        ("other", 9, "upper_limb_v1"),
        ("mount-a", 10, "upper_limb_v1"),
        ("mount-a", 9, "named_actions_v1"),
    ] {
        let other = RendererBinding {
            renderer_instance_id: mount.into(),
            execution_epoch: epoch,
            rig_version: rig_version.into(),
        };
        assert_eq!(
            validate_arm_start(&p, &f.identity, &other, &f.rig, 8, &sample, f.now)
                .unwrap_err()
                .to_string(),
            "motion_start_pose_binding"
        );
    }
    let named = ExecutionRig::from_wire(
        "companion_motion_c1_v2",
        &json!({
            "rig_id":"xiaoyu_lite","rig_version":"named_actions_v1","named_actions":["nod"]
        }),
    )
    .unwrap();
    assert_eq!(
        validate_arm_start(&p, &f.identity, &f.renderer, &named, 8, &sample, f.now)
            .unwrap_err()
            .to_string(),
        "motion_start_pose_binding"
    );
    for seq in [0, MAX_SAFE_INTEGER + 1] {
        assert!(
            StartPoseSnapshot::new(&f.identity, &f.renderer, seq, sample.pose().clone(), f.now)
                .is_err()
        );
    }
}

#[test]
fn only_motion_owned_reported_axes_can_authorize_targets() {
    let f = Fixture::new(&["left"]);
    let p = plan(vec![frame(100, "wrist_left", "yaw", 0.0)]);
    for cause in ["speech", "attention", "idle", "user"] {
        let mut data = pose("left", 4);
        data["joints"]["wrist_left"]["owner"] = json!(cause);
        let sample = f.snapshot(&data, 1, f.now);
        assert_eq!(
            f.claim(&p, 4, &sample, f.now).unwrap_err().to_string(),
            "motion_start_pose_not_owned"
        );
    }
    let mut data = pose("left", 4);
    data["joints"]["shoulder_left"]["owner"] = json!("speech");
    f.claim(&p, 4, &f.snapshot(&data, 2, f.now), f.now).unwrap();
    data["joints"]["wrist_left"]["axes"]
        .as_object_mut()
        .unwrap()
        .remove("yaw");
    assert_eq!(
        f.claim(&p, 4, &f.snapshot(&data, 3, f.now), f.now)
            .unwrap_err()
            .to_string(),
        "motion_start_pose_missing_axis"
    );
    data["joints"].as_object_mut().unwrap().remove("wrist_left");
    assert_eq!(
        f.claim(&p, 4, &f.snapshot(&data, 4, f.now), f.now)
            .unwrap_err()
            .to_string(),
        "motion_start_pose_missing_joint"
    );
}

#[test]
fn report_rejects_nonfinite_out_of_range_and_unknown_data() {
    for (pointer, value, code) in [
        ("/ownership_epoch", json!(0), "motion_joint_pose_epoch"),
        (
            "/ownership_epoch",
            json!(MAX_SAFE_INTEGER + 1),
            "motion_joint_pose_epoch",
        ),
        ("/ownership_epoch", json!(1.0), "motion_joint_pose_epoch"),
        ("/ownership_epoch", json!("5"), "motion_joint_pose_epoch"),
        (
            "/joints/wrist_left/owner",
            json!("unknown"),
            "motion_joint_pose_owner",
        ),
        (
            "/joints/wrist_left/owner",
            json!({"motion":null}),
            "motion_joint_pose_owner",
        ),
        (
            "/joints/wrist_left/axes/yaw",
            json!(35.001),
            "motion_joint_pose_angle",
        ),
        (
            "/joints/shoulder_left/axes/lift",
            json!(-20.01),
            "motion_joint_pose_angle",
        ),
        (
            "/joints/elbow_left/axes/bend",
            json!(125.01),
            "motion_joint_pose_angle",
        ),
        (
            "/joints/elbow_left/axes/bend",
            json!("NaN"),
            "motion_joint_pose_angle",
        ),
        (
            "/joints/wrist_left/axes",
            json!({"roll":0}),
            "motion_joint_pose_axis",
        ),
        (
            "/joints",
            json!({"neck":{"owner":"motion","axes":{"yaw":0}}}),
            "motion_joint_pose_joint",
        ),
        ("/joints", json!({}), "motion_joint_pose_schema"),
    ] {
        let mut wire = pose("left", 3);
        *wire.pointer_mut(pointer).unwrap() = value;
        assert_eq!(
            ReportedJointPose::from_wire(&wire).unwrap_err().to_string(),
            code,
            "{pointer}"
        );
    }
    for angle in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            observation_angle("wrist_left", "pitch", Some(angle))
                .unwrap_err()
                .to_string(),
            "motion_joint_pose_angle"
        );
        let mut wire = pose("left", 3);
        wire["joints"]["wrist_left"]["axes"]["pitch"] = json!(angle);
        assert!(ReportedJointPose::from_wire(&wire).is_err());
    }
    for extra in [
        "source",
        "received_at",
        "identity",
        "observation_seq",
        "renderer",
    ] {
        let mut wire = pose("left", 3);
        wire[extra] = json!("browser supplied");
        assert_eq!(
            ReportedJointPose::from_wire(&wire).unwrap_err().to_string(),
            "motion_joint_pose_schema"
        );
    }
    let mut nested = pose("right", MAX_SAFE_INTEGER);
    assert!(ReportedJointPose::from_wire(&nested).is_ok());
    nested["joints"]["wrist_right"]["extra"] = json!(false);
    assert!(ReportedJointPose::from_wire(&nested).is_err());
}

#[test]
fn keyframes_require_one_declared_arm_and_stationary_root() {
    let sides = [ArmSide::Left];
    let p = plan(vec![frame(300, "wrist_right", "pitch", 0.0)]);
    assert_eq!(
        validate_arm_plan(&p, &sides).unwrap_err().to_string(),
        "motion_arm_side_unsupported"
    );
    assert_eq!(
        validate_arm_plan(&p, &[]).unwrap_err().to_string(),
        "motion_arm_side_unsupported"
    );
    let p = plan(vec![
        frame(300, "wrist_left", "pitch", 0.0),
        frame(600, "elbow_right", "bend", 0.0),
    ]);
    assert_eq!(
        validate_arm_plan(&p, &[ArmSide::Left, ArmSide::Right])
            .unwrap_err()
            .to_string(),
        "motion_arm_mixed_sides"
    );
    for (joint, axis) in [
        ("hand_left", "curl"),
        ("neck", "yaw"),
        ("spine", "pitch"),
        ("hip_left", "roll"),
        ("ankle_right", "pitch"),
    ] {
        let p = plan(vec![frame(300, joint, axis, 0.0)]);
        assert_eq!(
            validate_arm_plan(&p, &sides).unwrap_err().to_string(),
            "motion_arm_joint"
        );
    }
    let p = plan(vec![frame(500, "wrist_left", "pitch", -20.0)]);
    for (key, value) in [
        ("action", json!("wave")),
        ("keyframes", json!([])),
        ("duration_ms", json!(10_001)),
        ("root_motion", json!({"kind":"walk_to","target":[0,0]})),
        ("root_motion", json!({"kind":"stay","target":[0,0]})),
    ] {
        let mut bad = p.clone();
        bad[key] = value;
        assert!(validate_arm_plan(&bad, &sides).is_err(), "{key}");
    }
    let mut duration = p;
    duration["duration_ms"] = json!(10_000);
    assert_eq!(validate_arm_plan(&duration, &sides).unwrap(), ArmSide::Left);

    let frames: Vec<_> = (0..16)
        .map(|i| {
            json!({"at_ms":i * 60,
                "joints":{"shoulder_left":{"lift":20,"swing":-10,"twist":5}}
            })
        })
        .collect();
    let at_limit = plan(frames);
    let f = Fixture::new(&["left"]);
    f.claim(&at_limit, 7, &f.snapshot(&pose("left", 7), 1, f.now), f.now)
        .unwrap();
    let mut extra_frame = at_limit.clone();
    extra_frame["keyframes"]
        .as_array_mut()
        .unwrap()
        .push(frame(1000, "wrist_left", "pitch", 4.0));
    assert_eq!(
        validate_arm_plan(&extra_frame, &sides)
            .unwrap_err()
            .to_string(),
        "motion_keyframe_count"
    );
    let mut extra_target = at_limit;
    extra_target["keyframes"][0]["joints"]["elbow_left"] = json!({"bend":35});
    assert_eq!(
        validate_arm_plan(&extra_target, &sides)
            .unwrap_err()
            .to_string(),
        "motion_joint_target_count"
    );
}

#[test]
fn oversized_and_unknown_target_maps_are_rejected_before_owned_decoding() {
    let sides = [ArmSide::Left];
    let mut program = plan(vec![frame(100, "wrist_left", "pitch", 0.0)]);
    let large = (0..MAX_TARGETS * 4)
        .map(|i| (format!("unregistered_axis_{i}"), json!({"invalid":[true]})))
        .collect();
    program["keyframes"][0]["joints"]["wrist_left"] = Value::Object(large);
    assert_eq!(
        validate_arm_plan(&program, &sides).unwrap_err().to_string(),
        "motion_joint_target_count"
    );
    program["keyframes"][0]["joints"] = json!({"unknown_joint":{"pitch":{"invalid":[true]}}});
    assert_eq!(
        validate_arm_plan(&program, &sides).unwrap_err().to_string(),
        "motion_arm_joint"
    );
    program["keyframes"][0]["joints"] = json!({"wrist_left":{"unknown_axis":{"invalid":[true]}}});
    assert_eq!(
        validate_arm_plan(&program, &sides).unwrap_err().to_string(),
        "motion_joint_whitelist"
    );
}

#[test]
fn preemption_requires_the_new_ownership_epoch_and_new_start_angles() {
    let f = Fixture::new(&["right"]);
    let p = plan(vec![frame(100, "elbow_right", "bend", 47.0)]);
    let old = f.snapshot(&pose("right", 20), 65, f.now);
    f.claim(&p, 20, &old, f.now).unwrap();
    // The renderer allowed another controller to change the elbow while it owned the arm.
    let mut changed = pose("right", 21);
    changed["joints"]["elbow_right"]["owner"] = json!("speech");
    changed["joints"]["elbow_right"]["axes"]["bend"] = json!(75.0);
    let held = f.snapshot(&changed, 66, f.now + Duration::from_millis(40));
    assert_eq!(
        f.claim(&p, 21, &old, f.now + Duration::from_millis(40))
            .unwrap_err()
            .to_string(),
        "motion_start_pose_epoch"
    );
    assert_eq!(
        f.claim(&p, 21, &held, f.now + Duration::from_millis(41))
            .unwrap_err()
            .to_string(),
        "motion_start_pose_not_owned"
    );
    changed["ownership_epoch"] = json!(22);
    changed["joints"]["elbow_right"]["owner"] = json!("motion");
    let resumed = f.snapshot(&changed, 67, f.now + Duration::from_millis(50));
    assert_eq!(
        f.claim(&p, 22, &resumed, f.now + Duration::from_millis(50))
            .unwrap_err()
            .to_string(),
        "motion_start_pose_speed"
    );
    let new_path = plan(vec![frame(100, "elbow_right", "bend", 63.0)]);
    let grant = f
        .claim(&new_path, 22, &resumed, f.now + Duration::from_millis(50))
        .unwrap();
    assert_eq!(grant.observation_seq, 67);
    assert_eq!(grant.ownership_epoch, 22);
    assert_eq!(grant.start_angles["elbow_right"]["bend"], 75.0);
}

#[test]
fn same_ownership_table_permits_new_angle_samples_and_requires_identical_owner_set() {
    let initial = ReportedJointPose::from_wire(&pose("left", 7)).unwrap();
    let mut updated = pose("left", 7);
    updated["joints"]["wrist_left"]["axes"] = json!({"pitch":50.0});
    let angled = ReportedJointPose::from_wire(&updated).unwrap();
    assert!(initial.same_owners(&angled));
    assert_ne!(initial, angled);
    updated["joints"]["wrist_left"]["owner"] = json!("user");
    let new_owner = ReportedJointPose::from_wire(&updated).unwrap();
    assert!(!initial.same_owners(&new_owner));
    updated["joints"]
        .as_object_mut()
        .unwrap()
        .remove("wrist_left");
    let fewer = ReportedJointPose::from_wire(&updated).unwrap();
    assert!(!initial.same_owners(&fewer));
    assert!(!fewer.same_owners(&initial));
}

#[test]
fn exact_rendered_elbow_and_targeted_owners_survive_json_and_detect_one_ulp_change() {
    let f = Fixture::new(&["left"]);
    let measured: f64 = 2.0053522829578814;
    let mut wire = pose("left", 7);
    wire["joints"]["elbow_left"]["axes"]["bend"] = json!(measured);
    let through_json: Value = serde_json::from_str(&wire.to_string()).unwrap();
    let actual = ReportedJointPose::from_wire_for_rig(&through_json, &f.rig).unwrap();
    let sample = f.snapshot(&through_json, 3, f.now);
    let plan = plan(vec![frame(0, "elbow_left", "bend", measured)]);
    let seal = f.claim(&plan, 7, &sample, f.now).unwrap();
    assert_eq!(
        seal.start_angles["elbow_left"]["bend"].to_bits(),
        measured.to_bits()
    );
    assert!(actual.matches_binding(&seal));
    let mut changed = through_json.clone();
    changed["joints"]["wrist_left"]["axes"]["pitch"] = json!(8);
    assert!(
        ReportedJointPose::from_wire_for_rig(&changed, &f.rig)
            .unwrap()
            .matches_binding(&seal)
    );
    changed["joints"]["elbow_left"]["axes"]["bend"] = json!(f64::from_bits(measured.to_bits() + 1));
    assert!(
        !ReportedJointPose::from_wire_for_rig(&changed, &f.rig)
            .unwrap()
            .matches_binding(&seal)
    );
    let failure = f
        .claim(&plan, 7, &f.snapshot(&changed, 4, f.now), f.now)
        .unwrap_err();
    let location = failure.downcast_ref::<MotionRejection>().unwrap();
    assert_eq!(
        (
            location.code,
            location.frame_index,
            location.joint,
            location.axis
        ),
        (
            "motion_start_pose_speed",
            Some(0),
            Some("elbow_left"),
            Some("bend")
        )
    );
    changed = through_json.clone();
    changed["joints"]["elbow_left"]["owner"] = json!("speech");
    assert!(
        !ReportedJointPose::from_wire_for_rig(&changed, &f.rig)
            .unwrap()
            .matches_binding(&seal)
    );
    assert_eq!(
        ReportedJointPose::from_wire_for_rig(&pose("right", 7), &f.rig)
            .unwrap_err()
            .to_string(),
        "motion_joint_pose_side_unsupported"
    );
}
