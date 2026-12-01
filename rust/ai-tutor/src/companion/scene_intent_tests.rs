use super::*;
use crate::companion::scene_skill::{SceneSkillKind, compile_next_skill};
use serde_json::json;

fn wire() -> Value {
    json!({
        "protocol_version":"companion_scene_task_v1",
        "expected_identity":{"namespace":"simulator","learner_id":"learner-1","learner_epoch":1,
            "session_id":"session-1","generation":3},
        "scope":{"activity_id":"activity-1"},
        "renderer":{"renderer_instance_id":"tab-1","execution_epoch":1,"rig_version":"upper_limb_v1"},
        "backend":{"kind":"kinematic_v1","instance_id":"world-1"},
        "activity_intent":{
            "schema_version":"companion_activity_scene_intent_v1",
            "opportunity_id":"teaching-request-1",
            "source":{"client_submission_id":"input-1","original_generation":2},
            "expected_target":{"entity_id":"red-block","revision":1},
            "proposal":{"schema_version":"companion_scene_proposal_v1","skill":"approach_face_wave",
                "target":{"entity_id":"red-block"},"budget":{"max_steps":16,"max_replans":2,"timeout_ms":20000}}
        }
    })
}

fn room() -> SceneSnapshot {
    SceneSnapshot::from_wire(&json!({
        "schema_version":"companion_scene_snapshot_room_v1","scene_instance_id":"world-1",
        "layout_revision":1,"observation_seq":1,"tick":0,
        "robot":{"x":-0.7,"z":0.5,"yaw_rad":0.0,"radius":0.12},
        "entities":[{"entity_id":"red-block","kind":"target","revision":1,
            "x":0.80,"z":0.5,"half_x":0.06,"half_z":0.08}]
    }))
    .unwrap()
}

#[test]
fn one_read_only_choice_resolves_to_the_existing_scene_compiler() -> Result<()> {
    for (skill, wave) in [("approach_face_wave", true), ("approach_face", false)] {
        for target in [
            json!({"entity_id":"red-block"}),
            json!({"only_target":true}),
        ] {
            let mut data = wire();
            let source = &mut data["activity_intent"]["proposal"];
            source["skill"] = json!(skill);
            source["target"] = target;
            let proposal = SceneProposal::from_wire(source)?;
            assert_eq!(serde_json::to_value(proposal)?, *source);
            assert!(SceneTaskIntent::from_wire(&data).is_err());
            let accepted = ActivitySceneCreate::from_wire(&data)?;
            let scene = room();
            let intent = accepted.resolve(&scene)?;
            assert_eq!(intent.owner, accepted.owner);
            assert_eq!(intent.task_id, accepted.task_id());
            assert_eq!(intent.goal.wave, wave);
            assert_eq!(intent.goal.max_distance, scene.robot.radius + 0.12);
            assert_eq!(intent.goal.yaw_tolerance_rad, 0.08);
            let first = compile_next_skill(&scene, &intent.goal)?.unwrap();
            assert_eq!(first.kind(), SceneSkillKind::ApproachEntity);
            assert_eq!(first.target_binding(), ("red-block", 1));
        }
    }
    Ok(())
}

#[test]
fn unknown_keys_types_skills_and_unbounded_budget_are_rejected_before_resolution() {
    for parent in [
        "",
        "/expected_identity",
        "/scope",
        "/backend",
        "/renderer",
        "/activity_intent",
        "/activity_intent/source",
        "/activity_intent/expected_target",
        "/activity_intent/proposal",
        "/activity_intent/proposal/target",
        "/activity_intent/proposal/budget",
    ] {
        let mut data = wire();
        data.pointer_mut(parent).unwrap()["permit"] = json!("third-party");
        assert!(ActivitySceneCreate::from_wire(&data).is_err(), "{parent}");
    }
    for (path, value, reason) in [
        ("/schema_version", json!("future"), "scene_intent_version"),
        ("/proposal/schema_version", json!(1), "scene_intent_version"),
        (
            "/proposal/target",
            json!({"only_target":false}),
            "scene_intent_target",
        ),
        (
            "/proposal/target",
            json!({"only_target":true,"entity_id":"red-block"}),
            "scene_fields",
        ),
        (
            "/proposal/target",
            json!({"entity_id":"script()"}),
            "scene_identifier",
        ),
        (
            "/proposal/skill",
            json!("point_entity"),
            "scene_intent_skill",
        ),
        ("/proposal/skill", json!("grasp"), "scene_intent_skill"),
        (
            "/proposal/budget/max_steps",
            json!(0),
            "scene_intent_budget",
        ),
        (
            "/proposal/budget/max_steps",
            json!(65),
            "scene_intent_budget",
        ),
        (
            "/proposal/budget/max_steps",
            json!(1.0),
            "scene_intent_budget",
        ),
        (
            "/proposal/budget/max_replans",
            json!(5),
            "scene_intent_budget",
        ),
        (
            "/proposal/budget/max_replans",
            json!(-1),
            "scene_intent_budget",
        ),
        (
            "/proposal/budget/timeout_ms",
            json!(60001),
            "scene_intent_budget",
        ),
        (
            "/proposal/budget/timeout_ms",
            json!("60000"),
            "scene_intent_budget",
        ),
        ("/expected_target/revision", json!(0), "scene_counter"),
        (
            "/expected_target/revision",
            json!(1u64 << 53),
            "scene_counter",
        ),
        ("/source/original_generation", json!(-1), "scene_counter"),
        (
            "/source/client_submission_id",
            json!(""),
            "scene_identifier",
        ),
        ("/opportunity_id", json!("x".repeat(97)), "scene_identifier"),
    ] {
        let mut data = wire();
        *data["activity_intent"].pointer_mut(path).unwrap() = value;
        assert_eq!(
            ActivitySceneCreate::from_wire(&data)
                .unwrap_err()
                .to_string(),
            reason,
            "{path}"
        );
    }
    for (steps, replans, ms) in [(1, 0, 1), (64, 4, 60000)] {
        let mut data = wire();
        data["activity_intent"]["proposal"]["budget"] =
            json!({"max_steps":steps,"max_replans":replans,"timeout_ms":ms});
        assert_eq!(
            ActivitySceneCreate::from_wire(&data).unwrap().budget(),
            SceneIntentBudget {
                max_steps: steps,
                max_replans: replans,
                timeout_ms: ms
            }
        );
    }
}

#[test]
fn resolution_requires_an_unambiguous_current_target_in_the_bound_room() -> Result<()> {
    let mut data = wire();
    data["activity_intent"]["proposal"]["target"] = json!({"only_target":true});
    let intent = ActivitySceneCreate::from_wire(&data)?;
    let original = room();
    let fail = |scene: &SceneSnapshot| intent.resolve(scene).unwrap_err().to_string();
    let mut scene = original.clone();
    scene.entities[0].revision += 1;
    assert_eq!(fail(&scene), "scene_target_revision");
    scene.entities[0].entity_id = "replacement".into();
    assert_eq!(fail(&scene), "scene_target_changed");
    scene.entities.push(original.entities[0].clone());
    assert_eq!(fail(&scene), "scene_target_ambiguous");
    scene.entities[0].kind = EntityKind::Decoration;
    assert!(intent.resolve(&scene).is_ok());
    scene.entities.pop();
    assert_eq!(fail(&scene), "scene_target_missing");
    scene.entities.clear();
    assert_eq!(fail(&scene), "scene_target_missing");
    let mut scene = original;
    scene.scene_instance_id = "different".into();
    assert_eq!(fail(&scene), "scene_backend_mismatch");
    scene.scene_instance_id = "world-1".into();
    scene.surface = SceneSurface::Legacy;
    assert_eq!(fail(&scene), "scene_intent_surface");
    Ok(())
}

#[test]
fn opportunity_key_is_independent_of_payload_while_content_covers_every_accepted_field()
-> Result<()> {
    let original = wire();
    let intent = ActivitySceneCreate::from_wire(&original)?;
    // A separate standard SHA-256 implementation produces the same browser recovery key.
    assert_eq!(
        intent.task_id(),
        "activity-785f6874416fa7c411dc97004370ecd959c6e78cabc4388b1f270785bb6565bc"
    );
    let digest = intent.content_digest();
    assert_eq!(digest.len(), 64);
    for (path, value) in [
        ("/source/client_submission_id", json!("input-2")),
        ("/source/original_generation", json!(1)),
        ("/expected_target/revision", json!(2)),
        ("/expected_target/entity_id", json!("green-block")),
        ("/proposal/skill", json!("approach_face")),
        ("/proposal/target", json!({"only_target":true})),
        ("/proposal/budget/max_steps", json!(5)),
        ("/proposal/budget/max_replans", json!(1)),
        ("/proposal/budget/timeout_ms", json!(9000)),
    ] {
        let mut data = original.clone();
        *data["activity_intent"].pointer_mut(path).unwrap() = value;
        let changed = ActivitySceneCreate::from_wire(&data)?;
        assert_eq!(changed.task_id(), intent.task_id(), "{path}");
        assert_ne!(changed.content_digest(), digest, "{path}");
    }
    let mut changed = original;
    changed["activity_intent"]["opportunity_id"] = json!("teaching-request-2");
    assert_ne!(
        ActivitySceneCreate::from_wire(&changed)?.task_id(),
        intent.task_id()
    );
    Ok(())
}
