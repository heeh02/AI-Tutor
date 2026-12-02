use super::*;

fn owner_wire() -> Value {
    json!({"protocol_version":"companion_scene_task_v1","expected_identity":{"namespace":"simulator",
        "learner_id":"l1","learner_epoch":1,"session_id":"s1","generation":3},
        "renderer":{"renderer_instance_id":"tab-1","execution_epoch":17,"rig_version":"upper_limb_v1"},
        "scope":{"activity_id":"activity-1"},"backend":{"kind":"kinematic_v1","instance_id":"world-1"}})
}

fn snapshot_wire() -> Value {
    json!({"schema_version":"companion_scene_snapshot_v1","scene_instance_id":"world-1","layout_revision":1,
        "observation_seq":1,"tick":0,"robot":{"x":0.0,"z":0.0,"yaw_rad":0.0,"radius":0.08},
        "entities":[{"entity_id":"red","kind":"target","revision":1,"x":0.65,"z":0.85,"half_x":0.08,"half_z":0.08}]})
}

#[test]
fn strict_owner_goal_and_operation_shapes_preserve_the_c1_identity_boundary() {
    let wire = owner_wire();
    let owner = SceneOwner::from_wire(&wire).unwrap();
    assert_eq!(owner.as_value(), wire);
    let mut intent = wire.clone();
    intent["task_id"] = json!("task-1");
    assert!(SceneTaskKey::from_wire(&intent).is_ok());
    let goal =
        json!({"target_entity_id":"red","max_distance":0.28,"yaw_tolerance_rad":0.08,"wave":true});
    intent["goal"] = goal.clone();
    let parsed = SceneTaskIntent::from_wire(&intent).unwrap();
    assert_eq!(parsed.owner, owner);
    assert!(SceneTaskKey::from_wire(&intent).is_err());
    assert!(SceneOwner::from_wire(&intent).is_err());
    for (path, value) in [
        ("/expected_identity/generation", json!(1.0)),
        ("/scope/activity_id", json!("bad id")),
        ("/backend/kind", json!("mujoco")),
        ("/backend/kind", json!({"kinematic_v1":null})),
        ("/renderer/execution_epoch", json!(0)),
        ("/renderer/rig_version", json!("hardware")),
        ("/protocol_version", json!("companion_scene_task_v2")),
        ("/goal/wave", json!(1)),
        ("/goal/max_distance", json!(-0.1)),
        ("/goal/yaw_tolerance_rad", json!(4.0)),
        ("/task_id", json!("a".repeat(97))),
        ("/goal", json!(["red", 0.28, 0.08, true])),
    ] {
        let mut bad = intent.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(SceneTaskIntent::from_wire(&bad).is_err(), "{path}");
    }
    for parent in [
        "",
        "/goal",
        "/scope",
        "/backend",
        "/renderer",
        "/expected_identity",
    ] {
        let mut bad = intent.clone();
        bad.pointer_mut(parent).unwrap()["path"] = json!([[0.0, 0.0]]);
        assert!(SceneTaskIntent::from_wire(&bad).is_err(), "{parent}");
    }
}

#[test]
fn complete_snapshot_requires_bounded_shapes_counters_unique_entities_and_real_clearance() {
    let wire = snapshot_wire();
    assert_eq!(SceneSnapshot::from_wire(&wire).unwrap().as_value(), wire);
    for (path, value) in [
        ("/schema_version", json!("physical_world")),
        ("/observation_seq", json!(0)),
        ("/layout_revision", json!(9_007_199_254_740_992_u64)),
        ("/tick", json!(-1)),
        ("/robot", json!([0, 0, 0, 0.08])),
        ("/robot/radius", json!(0)),
        ("/robot/x", json!(-1.25)),
        ("/entities/0/half_x", json!(0)),
        ("/entities/0/x", json!(1.25)),
        ("/entities/0/revision", json!(0)),
        ("/entities/0/kind", json!({"target":null})),
    ] {
        let mut invalid = wire.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        assert!(SceneSnapshot::from_wire(&invalid).is_err(), "{path}");
    }
    let mut extra = wire.clone();
    extra["robot"]["receipt"] = json!("completed");
    assert!(SceneSnapshot::from_wire(&extra).is_err());
    let entity = wire["entities"][0].clone();
    let mut invalid = wire.clone();
    invalid["entities"] = json!([entity, entity]);
    assert!(SceneSnapshot::from_wire(&invalid).is_err());
    invalid["entities"] = Value::Array(vec![entity; MAX_SCENE_ENTITIES + 1]);
    assert_eq!(
        SceneSnapshot::from_wire(&invalid).unwrap_err().to_string(),
        "scene_entity_limit"
    );
    invalid = wire;
    invalid["robot"]["x"] = json!(0.65);
    invalid["robot"]["z"] = json!(0.85);
    assert!(SceneSnapshot::from_wire(&invalid).is_err());
    invalid["entities"][0]["kind"] = json!("decoration");
    assert!(SceneSnapshot::from_wire(&invalid).is_ok());
}

#[test]
fn typed_callers_get_the_same_validation_as_wire_callers() {
    let mut scene = SceneSnapshot::from_wire(&snapshot_wire()).unwrap();
    scene.robot.yaw_rad = f64::NAN;
    assert!(scene.validate().is_err());
    scene.robot.yaw_rad = 0.0;
    scene.entities[0].half_z = f64::INFINITY;
    assert!(scene.validate().is_err());
    let goal = SceneGoal {
        target_entity_id: "red".into(),
        max_distance: f64::NAN,
        yaw_tolerance_rad: 0.0,
        wave: false,
    };
    assert!(goal.validate().is_err());
}
