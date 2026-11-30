use super::*;

#[test]
fn frozen_v1_remains_selectable_and_v2_limits_describe_the_actual_registration_domain() {
    assert_eq!(
        legacy_motion_capability(),
        json!({"available":true,"contract_version":"companion_motion_c1_v1",
        "contract_revision":"1bc9998b301e8b92f8dd75f3c5e967f8395df936","renderer_version":"b_renderer_v1"})
    );
    let descriptor = motion_execution_capabilities();
    assert_eq!(
        descriptor["schema_version"],
        "motion_execution_capabilities_v1"
    );
    assert_eq!(descriptor["default_contract"], MOTION_CONTRACT_VERSION);
    let contracts = descriptor["contracts"].as_array().unwrap();
    assert_eq!(contracts.len(), 2);
    assert_eq!(
        contracts[0]["contract_revision"],
        legacy_motion_capability()["contract_revision"]
    );
    assert_eq!(
        contracts[0]["profiles"][0]["duration_ms_range"],
        json!([1200, 1200])
    );
    assert!(contracts[0]["profiles"][0]["keyframes"].is_null());
    assert_eq!(
        contracts[0]["profiles"][0]["local_renderer_profile"],
        "xiaoyu_wave_v1"
    );
    assert_eq!(contracts[1]["default"], false);
    assert!(contracts[1]["contract_revision"].is_null());
    let arm = &contracts[1]["profiles"][1];
    assert_eq!(arm["local_renderer_profile"], "xiaoyu_upper_body_v2");
    assert_eq!(arm["keyframes"]["max_frames"], 16);
    assert_eq!(arm["keyframes"]["max_axis_targets"], 48);
    assert_eq!(arm["keyframes"]["start_pose_window_ms"], 250);
    let axes = arm["keyframes"]["virtual_axis_ranges_deg"]
        .as_object()
        .unwrap();
    assert_eq!(axes.len(), 6);
    assert_eq!(axes["elbow_left"]["bend"], json!([0.0, 125.0]));
    assert!(!axes.contains_key("neck"));
    for contract in contracts {
        let version = contract["contract_version"].as_str().unwrap();
        for profile in contract["profiles"].as_array().unwrap() {
            let mut registration = json!({"rig_id":profile["rig_id"],"rig_version":profile["rig_version"],"named_actions":profile["named_actions"]});
            if let Some(keyframes) = profile["keyframes"].as_object() {
                registration["keyframes"] =
                    json!({"kind":keyframes["kind"],"sides":keyframes["sides"]});
            }
            let rig = ExecutionRig::from_wire(version, &registration).unwrap();
            assert_eq!(rig.as_value(), registration);
            assert_eq!(
                ExecutionRig::contract_for_rig_version(rig.rig_version()),
                Some(version)
            );
        }
    }
}

#[test]
fn typed_selections_accept_only_one_bounded_primitive_discriminant() {
    for intent in [
        MotionIntent::Named("nod"),
        MotionIntent::SingleArm(ArmSide::Left),
    ] {
        let wire = json!(intent);
        assert_eq!(MotionIntent::from_wire(&wire).unwrap(), intent);
        assert_eq!(
            serde_json::from_value::<MotionIntent>(wire).unwrap(),
            intent
        );
    }
    for value in [
        json!(null),
        json!("wave"),
        json!({"named":null}),
        json!({"single_arm":{"left":null}}),
        json!({"named":"wave","single_arm":"left"}),
        json!({"arbitrary":"wave"}),
    ] {
        assert_eq!(
            MotionIntent::from_wire(&value).unwrap_err().to_string(),
            "motion_intent_schema"
        );
    }
    for value in [json!({"named":"drive"}), json!({"single_arm":"both"})] {
        assert_eq!(
            MotionIntent::from_wire(&value).unwrap_err().to_string(),
            "motion_intent_unsupported"
        );
    }
}

#[test]
fn model_prompt_uses_only_the_registered_actions_and_shared_execution_limits() {
    let wave = ExecutionRig::from_wire(
        MOTION_CONTRACT_VERSION,
        &json!({"rig_id":"xiaoyu_lite",
        "rig_version":"wave_stay_v1","named_actions":["wave"]}),
    )
    .unwrap();
    assert_eq!(
        planning_contract_for_rig(&wave),
        json!({"contract_version":MOTION_CONTRACT_VERSION,
        "action":"wave","duration_ms":1200,"root_motion":{"kind":"stay"},"keyframes":[]})
    );
    let descriptor = motion_execution_capabilities();
    let upper_limits = &descriptor["contracts"][1]["profiles"][1];
    let selected = json!({"kind":"single_arm_v1","sides":["left"]});
    for (registration, keyframes) in [
        (
            json!({"rig_id":"xiaoyu_lite","rig_version":"named_actions_v1","named_actions":["nod"]}),
            Value::Null,
        ),
        (
            json!({"rig_id":"xiaoyu_lite","rig_version":"upper_limb_v1","named_actions":["nod"],"keyframes":selected}),
            selected,
        ),
    ] {
        let rig = ExecutionRig::from_wire(MOTION_CONTRACT_V2, &registration).unwrap();
        let prompt = planning_contract_for_rig(&rig);
        assert_eq!(prompt["named_actions"], json!(["nod"]));
        assert_eq!(prompt["keyframes"], keyframes);
        assert_eq!(
            prompt["duration_ms_range"],
            upper_limits["duration_ms_range"]
        );
        assert_eq!(
            prompt["max_axis_degrees_per_second"],
            upper_limits["keyframes"]["max_axis_degrees_per_second"]
        );
        assert_eq!(
            prompt["starting_pose_max_age_ms"],
            upper_limits["keyframes"]["start_pose_window_ms"]
        );
        assert_eq!(prompt["starting_pose_hint_advisory"], true);
        assert_eq!(prompt["revalidate_live_start_on_claim"], true);
        assert_eq!(prompt["starting_pose_source"], "browser_renderer_report");
        assert!(prompt.get("starting_pose_hint").is_none());
        assert!(prompt.get("starting_pose_hint_age_ms").is_none());
    }
}
