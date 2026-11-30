use super::*;
use serde_json::json;

fn upper() -> ExecutionRig {
    ExecutionRig::from_wire(
        "companion_motion_c1_v2",
        &json!({
            "rig_id":"xiaoyu_lite","rig_version":"upper_limb_v1","named_actions":["nod"],
            "keyframes":{"kind":"single_arm_v1","sides":["left"]}
        }),
    )
    .unwrap()
}

fn candidate(frames: Value) -> Value {
    json!({"protocol_version":1,"plan_id":"compiled","duration_ms":1200,"action":null,
        "keyframes":frames,"root_motion":{"kind":"stay"}})
}

#[test]
fn detailed_static_rejections_survive_the_stable_public_envelope() {
    let rig = upper();
    let good = candidate(json!([
        {"at_ms":0,"joints":{"elbow_left":{"bend":2.0053522829578814}}},
        {"at_ms":100,"joints":{"elbow_left":{"bend":14.0}}}
    ]));
    assert_eq!(
        rig.compile_candidate(&good).unwrap().intent(),
        MotionIntent::SingleArm(ArmSide::Left)
    );
    for (pointer, bad, code, frame, joint, axis) in [
        (
            "/duration_ms",
            json!(10001),
            "motion_duration",
            None,
            None,
            None,
        ),
        (
            "/keyframes/1/at_ms",
            json!(0),
            "motion_keyframe_time",
            Some(1),
            None,
            None,
        ),
        (
            "/keyframes/1/joints/elbow_left/bend",
            json!(126.0),
            "motion_joint_limit",
            Some(1),
            Some("elbow_left"),
            Some("bend"),
        ),
        (
            "/keyframes/1/joints/elbow_left/bend",
            json!(15.0),
            "motion_joint_speed",
            Some(1),
            Some("elbow_left"),
            Some("bend"),
        ),
        (
            "/keyframes/1/joints",
            json!({"elbow_right":{"bend":5.0}}),
            "motion_arm_mixed_sides",
            Some(1),
            Some("elbow_right"),
            None,
        ),
        (
            "/keyframes/1/joints/elbow_left",
            json!({"yaw":0}),
            "motion_joint_whitelist",
            Some(1),
            Some("elbow_left"),
            Some("yaw"),
        ),
        (
            "/root_motion",
            json!({"kind":"walk_to","target":[0,0]}),
            "motion_spatial_capability",
            None,
            None,
            None,
        ),
    ] {
        let mut plan = good.clone();
        *plan.pointer_mut(pointer).unwrap() = bad;
        let error = rig.validates_candidate(&plan).unwrap_err();
        assert_eq!(error.to_string(), "motion_candidate_unsupported");
        let detail = error.downcast_ref::<MotionRejection>().unwrap();
        assert_eq!(
            (detail.code, detail.frame_index, detail.joint, detail.axis),
            (code, frame, joint, axis)
        );
    }
    let mut malformed = good;
    malformed["keyframes"][0]["joints"] =
        json!({"arbitrary user-supplied key": {"other free text":1}});
    let detail = serde_json::to_value(rig.compile_candidate(&malformed).unwrap_err()).unwrap();
    assert_eq!(detail, json!({"code":"motion_arm_joint","frame_index":0}));
}

#[test]
fn declared_named_clips_and_owned_numeric_trajectories_have_distinct_compiled_intents() {
    let rig = upper();
    let mut plan = candidate(json!([]));
    plan["action"] = json!("nod");
    assert_eq!(
        rig.compile_candidate(&plan).unwrap().intent(),
        MotionIntent::Named("nod")
    );
    plan["action"] = json!("wave");
    assert_eq!(
        rig.compile_candidate(&plan).unwrap_err().code,
        "motion_named_action_unsupported"
    );
    let right = candidate(json!([{"at_ms":100,"joints":{"elbow_right":{"bend":2}}}]));
    assert_eq!(
        rig.compile_candidate(&right).unwrap_err().code,
        "motion_arm_side_unsupported"
    );
}
