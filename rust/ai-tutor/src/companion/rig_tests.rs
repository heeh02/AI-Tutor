use super::*;

fn named_rig(version: &str, actions: &[&str]) -> Value {
    json!({"rig_id":"xiaoyu_lite","rig_version":version,"named_actions":actions})
}

fn upper_rig(actions: &[&str], sides: &[&str]) -> Value {
    let mut rig = named_rig("upper_limb_v1", actions);
    rig["keyframes"] = json!({"kind":"single_arm_v1","sides":sides});
    rig
}

fn named_plan(action: &str, duration_ms: u32) -> Value {
    json!({"protocol_version":1,"plan_id":"synth-plan","duration_ms":duration_ms,
        "action":action,"root_motion":{"kind":"stay"},"keyframes":[]})
}

fn keyframe_plan(joint: &str, axis: &str) -> Value {
    let mut plan = named_plan("wave", 900);
    plan["action"] = Value::Null;
    plan["keyframes"] = json!([{"at_ms":500,"joints":{joint:{axis:12}}}]);
    plan
}

#[test]
fn wave_v1_requires_its_original_table_and_exact_duration() -> Result<()> {
    let declaration = named_rig("wave_stay_v1", &["wave"]);
    let rig = ExecutionRig::from_wire(MOTION_CONTRACT_VERSION, &declaration)?;
    assert_eq!(rig.as_value(), declaration);
    assert_eq!(rig.rig_version(), "wave_stay_v1");
    assert_eq!(rig.named_actions(), ["wave"]);
    assert!(rig.allowed_sides().is_empty());
    let mut wave = named_plan("wave", 1200);
    rig.validates_candidate(&wave)?;
    wave["root_motion"]["target"] = Value::Null;
    rig.validates_candidate(&wave)?;
    for plan in [
        named_plan("wave", 1199),
        named_plan("wave", 1201),
        named_plan("nod", 1200),
        keyframe_plan("wrist_left", "yaw"),
    ] {
        assert_eq!(
            rig.validates_candidate(&plan).unwrap_err().to_string(),
            "motion_candidate_unsupported"
        );
    }
    for (contract, declaration) in [
        (MOTION_CONTRACT_VERSION, named_rig("wave_stay_v1", &[])),
        (
            MOTION_CONTRACT_VERSION,
            named_rig("wave_stay_v1", &["wave", "nod"]),
        ),
        (MOTION_CONTRACT_V2, declaration),
        (
            MOTION_CONTRACT_VERSION,
            named_rig("named_actions_v1", &["wave"]),
        ),
        (MOTION_CONTRACT_VERSION, upper_rig(&["wave"], &["left"])),
    ] {
        assert!(ExecutionRig::from_wire(contract, &declaration).is_err());
    }
    Ok(())
}

#[test]
fn each_named_action_requires_a_declared_capability() -> Result<()> {
    let all = ExecutionRig::from_wire(
        MOTION_CONTRACT_V2,
        &named_rig(
            "named_actions_v1",
            &["think", "listen", "wave", "rest", "nod"],
        ),
    )?;
    assert_eq!(
        all.named_actions(),
        ["rest", "wave", "nod", "listen", "think"]
    );
    assert!(!all.supports_keyframes());
    for name in ["rest", "wave", "nod", "listen", "think"] {
        let only =
            ExecutionRig::from_wire(MOTION_CONTRACT_V2, &named_rig("named_actions_v1", &[name]))?;
        for duration_ms in [100, 625, 10_000] {
            all.validates_candidate(&named_plan(name, duration_ms))?;
            only.validates_candidate(&named_plan(name, duration_ms))?;
        }
        for other in all.named_actions() {
            if *other != name {
                assert!(only.validates_candidate(&named_plan(other, 800)).is_err());
            }
        }
    }
    let canonical = named_rig("named_actions_v1", all.named_actions());
    assert_eq!(all.as_value(), canonical);
    assert_eq!(
        ExecutionRig::from_wire(MOTION_CONTRACT_V2, &canonical)?,
        all
    );
    assert_eq!(
        ExecutionRig::contract_for_rig_version("named_actions_v1"),
        Some(MOTION_CONTRACT_V2)
    );
    assert_eq!(
        ExecutionRig::contract_for_rig_version("lite_motion_v1"),
        None
    );
    Ok(())
}

#[test]
fn registration_rejects_unknown_roles_versions_fields_and_duplicate_actions() {
    let named = named_rig("named_actions_v1", &["wave"]);
    let mut unknown_field = named.clone();
    unknown_field["body"] = json!("other_character");
    let mut missing = named.clone();
    missing.as_object_mut().unwrap().remove("named_actions");
    missing["unknown"] = json!(["wave"]);
    let mut wrong_role = named.clone();
    wrong_role["rig_id"] = json!("xiaolan_lite");
    let mut stray_keyframes = named.clone();
    stray_keyframes["keyframes"] = Value::Null;
    let mut wrong_type = named.clone();
    wrong_type["named_actions"] = json!(["wave", true]);
    for declaration in [
        Value::Null,
        unknown_field,
        missing,
        wrong_role,
        stray_keyframes,
        wrong_type,
        named_rig("named_actions_v2", &["wave"]),
        named_rig("lite_motion_v1", &["wave"]),
        named_rig("named_actions_v1", &["wave", "wave"]),
        named_rig("named_actions_v1", &["wave", "dance"]),
        named_rig("named_actions_v1", &[]),
    ] {
        assert_eq!(
            ExecutionRig::from_wire(MOTION_CONTRACT_V2, &declaration)
                .unwrap_err()
                .to_string(),
            "motion_renderer_rig",
            "{declaration}"
        );
    }
    assert_eq!(
        ExecutionRig::from_wire("companion_motion_c1_v3", &named)
            .unwrap_err()
            .to_string(),
        "motion_contract_version"
    );
}

#[test]
fn upper_limb_rig_requires_one_or_two_distinct_declared_sides() -> Result<()> {
    let both = ExecutionRig::from_wire(MOTION_CONTRACT_V2, &upper_rig(&[], &["right", "left"]))?;
    assert!(both.supports_keyframes());
    assert_eq!(both.allowed_sides(), [ArmSide::Left, ArmSide::Right]);
    assert_eq!(both.as_value(), upper_rig(&[], &["left", "right"]));
    both.validates_candidate(&keyframe_plan("shoulder_left", "lift"))?;
    both.validates_candidate(&keyframe_plan("elbow_right", "bend"))?;
    assert!(both.validates_candidate(&named_plan("wave", 800)).is_err());
    let right = ExecutionRig::from_wire(MOTION_CONTRACT_V2, &upper_rig(&["think"], &["right"]))?;
    right.validates_candidate(&keyframe_plan("wrist_right", "yaw"))?;
    right.validates_candidate(&named_plan("think", 700))?;
    assert!(
        right
            .validates_candidate(&keyframe_plan("wrist_left", "yaw"))
            .is_err()
    );
    assert!(right.validates_candidate(&named_plan("rest", 800)).is_err());
    let mut mixed = keyframe_plan("elbow_left", "bend");
    mixed["keyframes"][0]["joints"]["wrist_right"] = json!({"pitch":12});
    assert!(both.validates_candidate(&mixed).is_err());
    for (joint, axis) in [
        ("hand_left", "curl"),
        ("hip_right", "pitch"),
        ("neck", "yaw"),
    ] {
        assert!(
            both.validates_candidate(&keyframe_plan(joint, axis))
                .is_err()
        );
    }
    let mut other_kind = upper_rig(&["nod"], &["left"]);
    other_kind["keyframes"]["kind"] = json!("whole_body_v1");
    let mut extra = upper_rig(&[], &["right"]);
    extra["keyframes"]["device"] = json!("other");
    for declaration in [
        other_kind,
        extra,
        named_rig("upper_limb_v1", &["nod"]),
        upper_rig(&[], &[]),
        upper_rig(&[], &["left", "left"]),
        upper_rig(&[], &["left", "other"]),
        upper_rig(&["think", "think"], &["right"]),
    ] {
        assert!(ExecutionRig::from_wire(MOTION_CONTRACT_V2, &declaration).is_err());
    }
    Ok(())
}

#[test]
fn named_rig_rejects_malformed_candidates_keyframes_and_root_travel() -> Result<()> {
    let rig =
        ExecutionRig::from_wire(MOTION_CONTRACT_V2, &named_rig("named_actions_v1", &["nod"]))?;
    let valid = named_plan("nod", 600);
    let mut extra = valid.clone();
    extra["device"] = json!("camera");
    let mut missing = valid.clone();
    missing.as_object_mut().unwrap().remove("keyframes");
    let mut extra_frame = valid.clone();
    extra_frame["keyframes"] = keyframe_plan("elbow_left", "bend")["keyframes"].clone();
    for plan in [
        extra,
        missing,
        extra_frame,
        keyframe_plan("elbow_right", "bend"),
    ] {
        assert_eq!(
            rig.validates_candidate(&plan).unwrap_err().to_string(),
            "motion_candidate_unsupported"
        );
    }
    for (field, value) in [
        ("duration_ms", json!(99)),
        ("duration_ms", json!(10_001)),
        ("duration_ms", json!(1200.5)),
        ("duration_ms", Value::Null),
        ("action", json!("unknown")),
        ("protocol_version", json!(2)),
        ("plan_id", json!("bad/id")),
        ("keyframes", Value::Null),
        ("root_motion", json!({"kind":"walk_to","target":[0,0.5]})),
        ("root_motion", json!({"kind":"stay","target":[0,0]})),
        ("root_motion", json!({"kind":"stay","extra":true})),
    ] {
        let mut invalid = valid.clone();
        invalid[field] = value;
        assert!(rig.validates_candidate(&invalid).is_err(), "{invalid}");
    }
    Ok(())
}
