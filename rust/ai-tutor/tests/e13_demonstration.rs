//! Production Core/C1 custody and Store projection with a scripted kinematic renderer.
#[path = "support/e13_scene.rs"]
mod scene;
use ai_tutor::{
    companion::SceneTaskIntent,
    store::{Store, s},
};
use anyhow::{Context, Result};
use scene::Room;
use serde_json::json;

#[test]
fn only_the_observed_terminal_step_creates_one_event_across_store_connections() -> Result<()> {
    let mut room = Room::new("simulator", "clear", false)?;
    let second = Store::open(room.files.path().join("evidence.sqlite3"), "simulator")?;
    let original = room.learner_counts()?;
    assert_eq!(room.demo_count()?, 0);
    assert!(room.project()?.is_none());
    let first = room.claim()?;
    assert_eq!(first["step"]["kind"], "approach_entity");
    assert!(room.finish(s(&first["step"], "step_id")).is_err());
    assert!(room.project()?.is_none());
    let partial = room.execute_spatial(&first)?;
    assert_eq!(partial["status"], "queued");
    assert!(room.project()?.is_none());
    let done = room.complete_spatial_task()?;
    assert_eq!(
        done["verified_effects"]["source"],
        "accepted_scene_observation"
    );
    let event = room.project()?.context("accepted spatial demonstration")?;
    let other = second.project_scene_demonstration(
        &mut room.runtime,
        &mut room.c1,
        &room.request.owner,
        &room.request.task_id,
        room.at,
    )?;
    assert_eq!(Some(event.clone()), other);
    room.finish(s(&event, "terminal_step_id"))?;
    assert_eq!(room.project()?, Some(event.clone()));
    assert_eq!(room.demo_count()?, 1);
    assert_eq!(room.learner_counts()?, original);
    let parent = room.page()?;
    assert_eq!(parent["records"], json!([]));
    let record = &parent["demonstrations"]["records"][0];
    assert_eq!(record["event_id"], event["event_id"]);
    assert_eq!(record["evidence_kind"], "virtual_demonstration");
    assert_eq!(record["fact_subject"], "virtual_companion");
    assert_eq!(record["synthetic"], true);
    assert_eq!(
        record["assessment"],
        json!({"status":"ungraded","grading_source":null})
    );
    let fact = &record["demonstration"];
    assert_eq!(fact["identity"], json!(room.identity));
    assert_eq!(fact["target_entity_id"], "red-block");
    assert_eq!(fact["renderer"], json!(room.request.owner.renderer));
    assert_eq!(fact["backend"], json!(room.request.owner.backend));
    assert_eq!(fact["steps"], done["completed_prefix"]);
    assert!(
        fact["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["kind"] == "face_entity")
    );
    assert_eq!(
        fact["postconditions"]["observation_seq"],
        done["verified_effects"]["observation_seq"]
    );
    assert_eq!(fact["postconditions"]["wave"], "not_requested");
    assert_eq!(fact["termination"]["status"], "completed");
    assert!(fact["termination"]["core_reason"].is_null());
    assert!(fact["target_entity_revision"].is_null() && fact["snapshot_version"].is_null());
    assert!(fact.get("robot").is_none() && fact.get("entities").is_none());
    let source = second
        .source_events(&room.identity.learner_id, &[s(&event, "event_id").into()])?
        .remove(0);
    let compact = Store::demonstration_context_fact(&source).context("bounded model input")?;
    assert_eq!(compact["subject"], "virtual_companion");
    assert!(compact.get("steps").is_none() && compact.get("renderer").is_none());
    Ok(())
}

#[test]
fn model_text_renderer_completion_and_audio_start_never_mint_a_demonstration_or_an_answer()
-> Result<()> {
    let mut room = Room::new("simulator", "facing", true)?;
    let before = room.learner_counts()?;
    let fake = json!({"text":"I finished waving","status":"completed","animation_complete":true,"arrived":true});
    assert!(
        room.store
            .record_education_event(
                &room.identity.learner_id,
                &room.identity.session_id,
                "learner_report",
                "companion_demonstration",
                &fake
            )
            .is_err()
    );
    assert!(
        room.store
            .event(
                &room.identity.learner_id,
                &room.identity.session_id,
                "core_scene_execution",
                &fake
            )
            .is_err()
    );
    let turn = room.store.add_turn(
        &room.identity.session_id,
        "model-claim",
        0,
        "assistant",
        "I finished waving",
        "generated",
        &[],
    )?;
    room.store
        .acknowledge(&room.identity.session_id, &turn, "speech_started")?;
    assert!(room.project()?.is_none());
    let grant = room.claim()?;
    let step = s(&grant["step"], "step_id");
    assert_eq!(grant["step"]["kind"], "wave");
    assert!(room.finish(step).is_err());
    let execution = room.start_wave(&grant)?;
    let duration = grant["step"]["skill"]["duration_ms"]
        .as_u64()
        .context("wave duration")?;
    room.complete_c1(&execution, duration)?;
    assert!(
        room.finish(step).is_err(),
        "C1 completed without a newer scene witness"
    );
    assert!(room.project()?.is_none());
    assert_eq!(room.demo_count()?, 0);
    assert_eq!(room.learner_counts()?, before);
    room.observe_wave_end()?;
    let completed = room.finish(step)?;
    let event = room.project()?.context("scene verified C1 outcome")?;
    let record = &room.page()?["demonstrations"]["records"][0];
    assert_eq!(record["links"]["items"], json!([]));
    assert_eq!(
        record["demonstration"]["postconditions"]["wave"],
        "verified"
    );
    assert_eq!(
        record["demonstration"]["steps"][0]["c1_execution_id"],
        execution["execution_id"]
    );
    assert_eq!(record["demonstration"]["steps"][0]["c1_receipt_seq"], 2);
    assert_eq!(
        record["demonstration"]["steps"],
        completed["completed_prefix"]
    );
    assert_eq!(room.project()?, Some(event));
    assert_eq!(room.demo_count()?, 1);
    assert_eq!(room.learner_counts()?, before);
    Ok(())
}

#[test]
fn already_facing_no_action_and_the_wrong_entity_have_no_execution_evidence() -> Result<()> {
    let mut already = Room::new("simulator", "facing", false)?;
    let stationary = already.claim()?;
    assert_eq!(stationary["status"], "completed");
    assert_eq!(stationary["completed_prefix"], json!([]));
    assert!(already.project()?.is_none());
    let mut wrong = Room::new("simulator", "missing", false)?;
    let refused = wrong.claim()?;
    assert_eq!(refused["status"], "blocked");
    assert_eq!(refused["reason"], "scene_target_missing");
    assert!(wrong.project()?.is_none());
    assert_eq!(wrong.demo_count()?, 0);
    Ok(())
}

#[test]
fn late_retired_owner_and_the_same_task_name_in_a_replacement_room_cannot_borrow_completion()
-> Result<()> {
    let mut room = Room::new("real", "near", false)?;
    room.complete_spatial_task()?;
    let fact = room.project()?.context("real learner in virtual room")?;
    let record = &room.page()?["demonstrations"]["records"][0];
    assert_eq!(record["synthetic"], false);
    assert_eq!(record["source_type"], "core_scene_execution");
    assert_eq!(record["demonstration"]["identity"]["namespace"], "real");
    let old = room.request.owner.clone();
    let mut replacement = old.clone();
    replacement.backend.instance_id = "new-room-same-colours".into();
    room.runtime
        .bind(&replacement, Some(&old), &mut room.c1, room.at)?;
    // Recovery is historical inspection. Its envelope carries the CURRENT owner;
    // passing serialized historical views into the learning writer is impossible.
    let historical = room
        .runtime
        .recover(&replacement, &old, &room.request.task_id, room.at)?;
    assert_eq!(historical["status"], "completed");
    assert!(room.project().is_err(), "late arrival from previous owner");
    let new = SceneTaskIntent {
        owner: replacement.clone(),
        task_id: room.request.task_id.clone(),
        goal: room.request.goal.clone(),
    };
    room.runtime
        .create(&replacement, &new, &mut room.c1, room.at)?;
    assert!(
        room.store
            .project_scene_demonstration(
                &mut room.runtime,
                &mut room.c1,
                &replacement,
                &new.task_id,
                room.at
            )?
            .is_none()
    );
    assert_eq!(room.demo_count()?, 1);
    assert_eq!(
        room.page()?["demonstrations"]["records"][0]["event_id"],
        fact["event_id"]
    );
    Ok(())
}

#[test]
fn technical_source_cannot_support_model_claims_about_the_learners_attempt_or_mastery() -> Result<()>
{
    for namespace in ["real", "simulator"] {
        let mut room = Room::new(namespace, "near", false)?;
        room.complete_spatial_task()?;
        let demo = room.project()?.context("accepted task")?;
        let before = room.learner_counts()?;
        let candidate = json!({"kind":"reported_progress","scope":"current_activity","content":"孩子已经掌握该活动。","source_event_ids":[demo["event_id"]]});
        assert!(
            room.store
                .add_memory(&room.identity.learner_id, &candidate, 0)?
                .is_none()
        );
        let applied = ai_tutor::tutor::apply_reply(
            &room.store,
            &room.identity.session_id,
            &json!({
            "task_update_candidates":[{"field":"reported_result","value":"孩子独立成功。","source_event_ids":[demo["event_id"]]},
                {"field":"stage","value":"completed","source_event_ids":[demo["event_id"]]}],
            "memory_candidates":[candidate]}),
            0,
        )?;
        assert_eq!(applied["task_updates"], 0);
        assert_eq!(applied["rejected_candidates"], 3);
        let mut checkpoint = room.store.session(&room.identity.session_id)?["state"].clone();
        checkpoint["attempts"] =
            json!([{"report":"虚构的尝试","source_event_ids":[demo["event_id"]]}]);
        let revision = room.store.state_revision(&room.identity.session_id)?;
        assert!(
            room.store
                .checkpoint_if_current(
                    &room.identity.learner_id,
                    &room.identity.session_id,
                    0,
                    revision,
                    0,
                    &checkpoint
                )
                .is_err()
        );
        assert_eq!(
            room.store.state_revision(&room.identity.session_id)?,
            revision
        );
        assert!(
            room.store
                .enqueue_memory_job(
                    &room.identity.learner_id,
                    &room.identity.session_id,
                    &[s(&demo, "event_id").into()],
                    "e13-synthetic",
                    &Default::default(),
                    1000
                )
                .is_err()
        );
        assert_eq!(room.learner_counts()?, before);
    }
    Ok(())
}

#[test]
fn legacy_and_demonstration_records_keep_independent_keyset_cursors() -> Result<()> {
    use ai_tutor::store::LearningEvidenceQueryV2;
    let mut room = Room::new("simulator", "near", false)?;
    let starting_pose = room.snapshot.clone();
    let mut demos = Vec::new();
    let mut children = Vec::new();
    for n in 0..3 {
        if n > 0 {
            let old = room.request.owner.clone();
            room.request.owner.backend.instance_id = format!("another-fixture-room-{n}");
            room.request.task_id = format!("next-explicit-task-{n}");
            room.runtime
                .bind(&room.request.owner, Some(&old), &mut room.c1, room.at)?;
            room.snapshot = starting_pose.clone();
            room.snapshot.scene_instance_id = room.request.owner.backend.instance_id.clone();
            room.runtime.observe(
                &room.request.owner,
                room.snapshot.clone(),
                &mut room.c1,
                room.at,
            )?;
            room.runtime
                .create(&room.request.owner, &room.request, &mut room.c1, room.at)?;
        }
        let child = room.store.record_education_event(
            &room.identity.learner_id,
            &room.identity.session_id,
            "simulated",
            "learner_statement",
            &json!({"text":format!("independent child utterance {n}")}),
        )?;
        children.push(child["event_id"].clone());
        let old_page = room.page()?;
        room.complete_spatial_task()?;
        let demo = room.project()?.context("accepted task")?;
        demos.push(demo["event_id"].clone());
        let now = room.page()?;
        for field in [
            "records",
            "has_more",
            "next_before",
            "repeated_observation_groups",
        ] {
            assert_eq!(old_page[field], now[field]);
        }
    }
    let page = |before| {
        room.store.learning_evidence_page(&LearningEvidenceQueryV2 {
            schema_version: 2,
            identity: room.identity.clone(),
            before,
            limit: 2,
        })
    };
    let first = page(None)?;
    let extension = &first["demonstrations"];
    assert_eq!(extension["schema_version"], 1);
    assert_eq!(first["has_more"], true);
    assert_eq!(extension["has_more"], true);
    assert_ne!(extension["next_before"], first["next_before"]);
    assert_eq!(first["records"][0]["event_id"], children[2]);
    assert_eq!(first["records"][1]["event_id"], children[1]);
    assert_eq!(extension["records"][0]["event_id"], demos[2]);
    assert_eq!(extension["records"][1]["event_id"], demos[1]);
    let older_children = page(first["next_before"].as_i64())?;
    let older_demos = page(extension["next_before"].as_i64())?;
    assert_eq!(older_children["records"].as_array().unwrap().len(), 1);
    assert_eq!(older_children["records"][0]["event_id"], children[0]);
    assert_eq!(
        older_demos["demonstrations"]["records"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        older_demos["demonstrations"]["records"][0]["event_id"],
        demos[0]
    );
    assert!(older_children["next_before"].is_null());
    assert!(older_demos["demonstrations"]["next_before"].is_null());
    Ok(())
}
