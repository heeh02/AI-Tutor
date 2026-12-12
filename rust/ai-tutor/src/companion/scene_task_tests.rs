use super::*;

fn intent(id: &str, wave: bool) -> SceneTaskIntent {
    SceneTaskIntent::from_wire(&json!({"protocol_version":"companion_scene_task_v1",
        "expected_identity":{"namespace":"simulator","learner_id":"learner","learner_epoch":2,"session_id":"session","generation":3},
        "renderer":{"renderer_instance_id":"render","execution_epoch":1,"rig_version":"upper_limb_v1"},
        "backend":{"kind":"kinematic_v1","instance_id":"room"},"scope":{"activity_id":"lesson"},
        "task_id":id,"goal":{"target_entity_id":"red","max_distance":0.25,"yaw_tolerance_rad":0.08,"wave":wave}})).unwrap()
}

fn room() -> SceneSnapshot {
    SceneSnapshot::from_wire(&json!({"schema_version":"companion_scene_snapshot_v1","scene_instance_id":"room",
        "layout_revision":1,"observation_seq":1,"tick":0,"robot":{"x":0.0,"z":0.0,"yaw_rad":0.0,"radius":0.08},
        "entities":[{"entity_id":"red","kind":"target","x":0.85,"z":0.0,"half_x":0.05,"half_z":0.05,"revision":1}]})).unwrap()
}

fn at(now: Instant, ms: u64) -> Instant {
    now + Duration::from_millis(ms)
}
fn task_id(view: &Value) -> &str {
    view["step"]["step_id"].as_str().unwrap()
}
fn lease(view: &Value) -> u64 {
    view["step"]["lease_remaining_ms"].as_u64().unwrap()
}

fn ready(goal: &SceneTaskIntent, snapshot: &SceneSnapshot, now: Instant) -> SceneTaskKernel {
    let mut k = SceneTaskKernel::default();
    k.bind(&goal.owner, None, now).unwrap();
    k.observe(&goal.owner, snapshot.clone(), now).unwrap();
    k.create(&goal.owner, goal, now).unwrap();
    k
}

#[test]
fn teaching_in_the_same_room_needs_an_observation_from_the_new_owner() {
    let previous = intent("first", false).owner;
    let mut current = previous.clone();
    current.renderer.execution_epoch += 1;
    let mut kernel = SceneTaskKernel::default();
    let start = Instant::now();
    let mut sample = room();
    kernel.bind(&previous, None, start).unwrap();
    kernel.observe(&previous, sample.clone(), start).unwrap();
    kernel.bind(&current, Some(&previous), start).unwrap();
    assert!(kernel.owner_observed_snapshot(&current).is_none());
    sample.observation_seq += 1;
    kernel.observe(&current, sample, at(start, 1)).unwrap();
    assert!(kernel.owner_observed_snapshot(&current).is_some());
}

#[test]
fn stop_before_create_is_idempotent_and_bounded_without_reopening_older_ids() {
    let req = intent("first", false);
    let o = &req.owner;
    let start = Instant::now();
    let mut k = SceneTaskKernel::default();
    k.bind(o, None, start).unwrap();
    assert_eq!(k.cancel(o, "first", start).unwrap()["status"], "cancelled");
    let replay = k.create(o, &req, at(start, 1)).unwrap();
    assert_eq!(replay["steps_issued"], 0);
    assert_eq!(replay["status"], "cancelled");
    assert!(k.claim(o, "first", at(start, 1)).is_err());
    let mut live = intent("queued", false);
    k.create(o, &live, at(start, 1)).unwrap();
    live.goal.wave = true;
    assert_eq!(
        k.create(o, &live, at(start, 1)).unwrap_err().to_string(),
        "scene_task_conflict"
    );
    for i in 2..MAX_SCENE_TASKS {
        k.cancel(o, &format!("stop-{i}"), at(start, 1)).unwrap();
    }
    assert_eq!(
        k.cancel(o, "beyond-capacity", at(start, 1))
            .unwrap_err()
            .to_string(),
        "scene_task_history_limit"
    );
    assert_eq!(
        k.create(o, &req, at(start, 2)).unwrap()["status"],
        "cancelled"
    );
    assert_eq!(
        k.status(
            o,
            "queued",
            start + SCENE_TASK_LIFETIME + Duration::from_millis(1)
        )
        .unwrap()["reason"],
        "scene_task_deadline"
    );
}

#[test]
fn source_counter_layout_and_deleted_entity_highwater_advance_atomically() {
    let req = intent("move", false);
    let o = &req.owner;
    let start = Instant::now();
    let mut scene = room();
    let mut k = ready(&req, &scene, start);
    let mut moved = scene.clone();
    moved.observation_seq += 1;
    moved.entities[0].x -= 0.05;
    assert!(k.observe(o, moved.clone(), at(start, 1)).is_err());
    moved.layout_revision += 1;
    assert_eq!(
        k.observe(o, moved.clone(), at(start, 2))
            .unwrap_err()
            .to_string(),
        "scene_entity_revision"
    );
    moved.entities[0].revision += 1;
    assert!(
        !k.observe(o, moved.clone(), at(start, 3)).unwrap()["replay"]
            .as_bool()
            .unwrap()
    );
    let mut conflicting = moved.clone();
    conflicting.tick += 1;
    assert!(k.observe(o, conflicting, at(start, 4)).is_err());
    let mut removed = moved.clone();
    removed.observation_seq += 1;
    removed.layout_revision += 1;
    removed.entities.clear();
    k.observe(o, removed.clone(), at(start, 5)).unwrap();
    scene.observation_seq = removed.observation_seq + 1;
    scene.layout_revision = removed.layout_revision + 1;
    scene.entities[0].revision = moved.entities[0].revision;
    assert!(k.observe(o, scene.clone(), at(start, 6)).is_err());
    scene.entities[0].revision += 1;
    k.observe(o, scene.clone(), at(start, 7)).unwrap();
    assert_eq!(
        k.observe(o, scene.clone(), at(start, 2006)).unwrap()["replay"],
        true
    );
    assert!(
        k.claim(o, "move", at(start, 2008)).is_err(),
        "duplicate refreshed original capture"
    );
    scene.observation_seq += 1;
    k.observe(o, scene, at(start, 2009)).unwrap();
    assert_eq!(
        k.claim(o, "move", at(start, 2010)).unwrap()["step"]["kind"],
        "approach_entity"
    );
}

#[test]
fn only_a_later_accepted_endpoint_completes_a_step_and_its_prefix_survives_capture_preemption() {
    let req = intent("move", true);
    let other = intent("later", false);
    let o = &req.owner;
    let start = Instant::now();
    let mut scene = room();
    let mut k = ready(&req, &scene, start);
    k.create(o, &other, start).unwrap();
    let step = k.claim(o, "move", start).unwrap();
    assert_eq!(step["step"]["resources"], json!(["root"]));
    let id = task_id(&step);
    assert!(k.finish_spatial(o, "move", id, start).is_err());
    assert_eq!(
        k.claim(o, "move", at(start, 1)).unwrap()["step"]["step_id"],
        id
    );
    assert_eq!(
        k.claim(o, "later", at(start, 2)).unwrap_err().to_string(),
        "scene_resources_busy"
    );
    for resource in [
        SceneResource::Root,
        SceneResource::Arm,
        SceneResource::Gaze,
        SceneResource::Speech,
    ] {
        assert!(k.resource_blocked(o, &[resource], at(start, 2)).unwrap());
    }
    assert!(
        k.motion_admission_blocked(o, "unrelated-c1", at(start, 2))
            .unwrap()
    );
    assert!(
        k.motion_admission_blocked(o, id, at(start, 2)).unwrap(),
        "spatial grant minted a C1 grant"
    );
    let dt = step["step"]["skill"]["duration_ms"].as_u64().unwrap();
    scene.robot.x = step["step"]["skill"]["to"]["x"].as_f64().unwrap();
    scene.robot.z = step["step"]["skill"]["to"]["z"].as_f64().unwrap();
    scene.observation_seq += 1;
    scene.tick += 1;
    k.observe(o, scene.clone(), at(start, dt)).unwrap();
    let verified = k.finish_spatial(o, "move", id, at(start, dt)).unwrap();
    assert_eq!(
        verified["completed_prefix"][0]["source"],
        "accepted_scene_observation"
    );
    assert_eq!(verified["completed_prefix"][0]["step_id"], id);
    let next = k.claim(o, "move", at(start, dt + 1)).unwrap();
    assert_ne!(next["step"]["step_id"], id);
    assert_eq!(
        k.finish_spatial(o, "move", id, at(start, dt + 2)).unwrap()["completed_prefix"],
        verified["completed_prefix"]
    );
    let stopped = k.preempt(o, at(start, dt + 3)).unwrap();
    assert_eq!(stopped.len(), 2);
    let saved = k.status(o, "move", at(start, dt + 3)).unwrap();
    assert_eq!(saved["status"], "cancelled");
    assert_eq!(
        saved["unconfirmed_step"]["step_id"],
        next["step"]["step_id"]
    );
    assert_eq!(saved["completed_prefix"], verified["completed_prefix"]);
    assert_eq!(
        k.status(o, "later", at(start, dt + 3)).unwrap()["steps_issued"],
        0
    );
}

#[test]
fn an_impossible_motion_invalidates_the_original_grant_and_retains_the_stop_barrier() {
    let req = intent("unsafe", false);
    let o = &req.owner;
    let start = Instant::now();
    let mut scene = room();
    let mut k = ready(&req, &scene, start);
    let grant = k.claim(o, "unsafe", start).unwrap();
    let id = task_id(&grant);
    let mut jumped = scene.clone();
    jumped.observation_seq += 1;
    jumped.tick += 1;
    jumped.robot.x = grant["step"]["skill"]["to"]["x"].as_f64().unwrap();
    jumped.robot.z = grant["step"]["skill"]["to"]["z"].as_f64().unwrap();
    assert!(k.observe(o, jumped, at(start, 1)).is_err());
    let saved = k.status(o, "unsafe", at(start, 2)).unwrap();
    assert_eq!(saved["status"], "unknown");
    assert_eq!(saved["unconfirmed_step"]["step_id"], id);
    assert_eq!(k.accepted_observation_time(o).unwrap(), Some(start));
    let next = intent("fresh", false);
    k.create(o, &next, at(start, 2)).unwrap();
    assert!(k.claim(o, "fresh", at(start, 3)).is_err());
    let expires = lease(&grant);
    scene.observation_seq += 1;
    k.observe(o, scene.clone(), at(start, expires - 1)).unwrap();
    assert_eq!(
        k.claim(o, "fresh", at(start, expires))
            .unwrap_err()
            .to_string(),
        "scene_observation_after_release_required"
    );
    scene.observation_seq += 1;
    k.observe(o, scene, at(start, expires + 1)).unwrap();
    let active = k.claim(o, "fresh", at(start, expires + 1)).unwrap();
    assert_ne!(task_id(&active), id);
    k.cancel(o, "unsafe", at(start, expires + 2)).unwrap();
    assert_eq!(
        k.active_step(o, at(start, expires + 2)).unwrap().unwrap()["step_id"],
        task_id(&active)
    );
}

#[test]
fn exact_owner_replacement_preserves_terminal_evidence_and_prevents_old_instance_recovery_writes() {
    let req = intent("same", false);
    let old = &req.owner;
    let start = Instant::now();
    let mut k = ready(&req, &room(), start);
    let granted = k.claim(old, "same", start).unwrap();
    let original = lease(&granted);
    assert!(original > 10);
    assert!(granted["step"]["skill"].is_object());
    let live_read = k.recover(old, old, "same", start).unwrap();
    assert_eq!(live_read["status"], "awaiting_result");
    assert_eq!(live_read["unconfirmed_step"]["step_id"], task_id(&granted));
    assert_eq!(
        live_read["unconfirmed_step"]["lease_remaining_ms"],
        original
    );
    assert_eq!(live_read["task_remaining_ms"], 0);
    assert_eq!(live_read["read_only"], true);
    assert_eq!(live_read["can_execute"], false);
    assert!(live_read["step"].is_null());
    assert_eq!(
        k.status(old, "same", start).unwrap()["step"],
        granted["step"]
    );
    let now = at(start, 2);
    let remaining_at_bind = original - 2;
    for _ in 0..2 {
        let view = k.recover(old, old, "same", now).unwrap();
        assert_eq!(
            view["unconfirmed_step"],
            json!({"step_id":task_id(&granted),
            "kind":granted["step"]["kind"],"status":"unknown","lease_remaining_ms":remaining_at_bind})
        );
        assert!(view["step"].is_null());
        assert_eq!(view["can_execute"], false);
    }
    let mut next = old.clone();
    next.backend.instance_id = "new-room".into();
    assert!(k.bind(&next, None, now).is_err());
    k.bind(&next, Some(old), now).unwrap();
    let archive = k.recover(&next, old, "same", now).unwrap();
    assert_eq!(archive["status"], "unknown");
    assert!(archive["step"].is_null());
    assert_eq!(
        archive["unconfirmed_step"]["lease_remaining_ms"],
        remaining_at_bind
    );
    assert_eq!(archive["unconfirmed_step"]["step_id"], task_id(&granted));
    assert!(k.bind(old, Some(&next), now).is_err());
    assert!(k.cancel(old, "same", at(now, 1)).is_err());
    assert!(
        k.finish_spatial(old, "same", task_id(&granted), now)
            .is_err()
    );
    let mut stray = next.clone();
    stray.activity_id = "other".into();
    assert!(k.recover(&stray, old, "same", now).is_err());
    let mut wrong_backend = room();
    assert!(k.observe(&next, wrong_backend.clone(), now).is_err());
    wrong_backend.scene_instance_id = "new-room".into();
    k.observe(&next, wrong_backend, now).unwrap();
    let mut fresh = req.clone();
    fresh.owner = next.clone();
    k.create(&next, &fresh, now).unwrap();
    assert!(k.claim(&next, "same", now).is_err());
    for _ in 0..2 {
        let view = k.recover(&next, old, "same", at(now, 7)).unwrap();
        assert_eq!(
            view["unconfirmed_step"]["lease_remaining_ms"],
            remaining_at_bind - 7
        );
        assert_eq!(view["task_remaining_ms"], 0);
        assert_eq!(view["can_execute"], false);
        assert!(view["step"].is_null());
    }

    // The full previous task moves out of memory at the second replacement.
    // The matching original resource hold still belongs to this process.
    let mut third = next.clone();
    third.backend.instance_id = "third-room".into();
    k.bind(&third, Some(&next), at(now, 7)).unwrap();
    let expiry = at(start, original);
    for (instant, expected) in [
        (at(now, 8), remaining_at_bind - 8),
        (expiry - Duration::from_nanos(1), 1),
        (expiry, 0),
    ] {
        let view = k.recover(&third, old, "same", instant).unwrap();
        assert_eq!(view["unconfirmed_step"]["step_id"], task_id(&granted));
        assert_eq!(view["unconfirmed_step"]["lease_remaining_ms"], expected);
        assert!(view["step"].is_null());
        assert_eq!(view["read_only"], true);
        assert_eq!(view["can_execute"], false);
        assert_eq!(view["task_remaining_ms"], 0);
    }
}

#[test]
fn wave_custody_admits_only_its_c1_id_and_compensation_cannot_clear_a_delivered_step() {
    let req = intent("wave", true);
    let o = &req.owner;
    let start = Instant::now();
    let mut scene = room();
    scene.robot.x = 0.61;
    scene.robot.yaw_rad = std::f64::consts::FRAC_PI_2;
    let mut k = ready(&req, &scene, start);
    let failed = k.claim(o, "wave", start).unwrap();
    let failed_id = task_id(&failed);
    assert_eq!(failed["step"]["kind"], "wave");
    assert!(k.motion_admission_blocked(o, failed_id, start).unwrap());
    assert!(k.competing_motion_blocked(failed_id, start).unwrap());
    assert!(
        k.reject_undelivered_step(o, "wave", "other", start)
            .is_err()
    );
    assert_eq!(
        k.reject_undelivered_step(o, "wave", failed_id, start)
            .unwrap()["reason"],
        "scene_wave_prepare_failed"
    );
    assert!(k.motion_admission_blocked(o, failed_id, start).unwrap());
    assert!(!k.motion_admission_blocked(o, "ordinary", start).unwrap());
    let fresh = intent("fresh", true);
    k.create(o, &fresh, start).unwrap();
    let grant = k.claim(o, "fresh", start).unwrap();
    let id = task_id(&grant);
    assert_ne!(failed_id, id);
    assert_eq!(
        k.mark_wave_prepared(o, "fresh", id, start).unwrap()["step"]["c1_prepared"],
        true
    );
    assert!(!k.motion_admission_blocked(o, id, start).unwrap());
    assert!(k.reject_undelivered_step(o, "fresh", id, start).is_err());
    assert_eq!(grant["step"]["c1_request_id"], id);
    scene.observation_seq += 1;
    k.observe(o, scene, at(start, 1)).unwrap();
    assert!(
        k.reject_undelivered_step(o, "fresh", id, at(start, 1))
            .is_err()
    );
    assert!(k.finish_spatial(o, "fresh", id, at(start, 1)).is_err());
    assert!(
        k.finish_wave(
            o,
            "fresh",
            id,
            &MotionExecutionKernel::default(),
            at(start, 1)
        )
        .is_err()
    );
    let saved = k.cancel(o, "fresh", at(start, 2)).unwrap();
    assert_eq!(saved["c1_request_id"], id);
    assert_eq!(saved["unconfirmed_step"]["kind"], "wave");
    assert!(k.motion_admission_blocked(o, id, at(start, 2)).unwrap());
}

#[test]
fn task_deadline_and_replan_budget_cannot_be_reset_by_new_targets_or_status_reads() {
    let req = intent("wander", false);
    let o = &req.owner;
    let start = Instant::now();
    let mut scene = room();
    let mut k = ready(&req, &scene, start);
    let mut ms = 0;
    for i in 0..=MAX_SCENE_REPLANS {
        let grant = k.claim(o, "wander", at(start, ms)).unwrap();
        let end = ms + lease(&grant);
        scene.observation_seq += 1;
        scene.layout_revision += 1;
        scene.entities[0].revision += 1;
        scene.entities[0].x = if i % 2 == 0 { 0.8 } else { 0.85 };
        k.observe(o, scene.clone(), at(start, ms + 1)).unwrap();
        let saved = k.status(o, "wander", at(start, ms + 1)).unwrap();
        if i == MAX_SCENE_REPLANS {
            assert_eq!(saved["status"], "blocked");
            assert_eq!(saved["reason"], "scene_replan_budget");
            assert_eq!(saved["steps_issued"], MAX_SCENE_REPLANS + 1);
            return;
        }
        assert_eq!(saved["replans"], i + 1);
        scene.observation_seq += 1;
        ms = end + 1;
        k.observe(o, scene.clone(), at(start, ms)).unwrap();
    }
    unreachable!();
}

#[test]
fn step_budget_counts_verified_substeps_even_when_the_backend_repositions_between_grants() {
    let req = intent("long", false);
    let o = &req.owner;
    let start = Instant::now();
    let base = room();
    let mut scene = base.clone();
    let mut k = ready(&req, &scene, start);
    let mut ms = 0;
    for _ in 0..MAX_SCENE_STEPS {
        let grant = k.claim(o, "long", at(start, ms)).unwrap();
        assert_eq!(grant["step"]["kind"], "approach_entity");
        let target = &grant["step"]["skill"]["to"];
        ms += grant["step"]["skill"]["duration_ms"].as_u64().unwrap();
        scene.robot.x = target["x"].as_f64().unwrap();
        scene.robot.z = target["z"].as_f64().unwrap();
        scene.observation_seq += 1;
        scene.tick += 1;
        k.observe(o, scene.clone(), at(start, ms)).unwrap();
        let done = k
            .finish_spatial(o, "long", task_id(&grant), at(start, ms))
            .unwrap();
        assert_eq!(done["status"], "queued");
        // A separately observed backend reset of position between skills preserves layout.
        // Each issued move still needs its own measured endpoint and consumes its own budget.
        ms += 1;
        scene.robot = base.robot;
        scene.observation_seq += 1;
        scene.tick += 1;
        k.observe(o, scene.clone(), at(start, ms)).unwrap();
    }
    let blocked = k.claim(o, "long", at(start, ms)).unwrap();
    assert_eq!(blocked["reason"], "scene_step_budget");
    assert_eq!(blocked["steps_issued"], MAX_SCENE_STEPS);
    assert_eq!(
        blocked["completed_prefix"].as_array().unwrap().len(),
        MAX_SCENE_STEPS
    );
}

#[test]
fn a_fresh_capture_near_the_task_deadline_cannot_authorize_an_unfinishable_step() {
    let req = intent("late", true);
    let o = &req.owner;
    let start = Instant::now();
    let initial = room();
    let required = compile_next_skill(&initial, &req.goal)
        .unwrap()
        .unwrap()
        .duration_ms();
    for remaining in [10, required] {
        let mut scene = initial.clone();
        let mut k = ready(&req, &scene, start);
        let almost = start + SCENE_TASK_LIFETIME - Duration::from_millis(remaining);
        scene.observation_seq += 1;
        k.observe(o, scene, almost).unwrap();
        let blocked = k.claim(o, "late", almost).unwrap();
        assert_eq!(blocked["reason"], "scene_task_deadline");
        assert_eq!(blocked["steps_issued"], 0);
    }
}

#[test]
fn an_edit_during_measured_motion_waits_for_a_stationary_sample_and_preserves_the_proved_prefix() {
    for remove_target in [false, true] {
        let request = intent("dynamic", false);
        let owner = &request.owner;
        let start = Instant::now();
        let mut snapshot = room();
        let mut kernel = ready(&request, &snapshot, start);
        let first = kernel.claim(owner, "dynamic", start).unwrap();
        let first_end = first["step"]["skill"]["duration_ms"].as_u64().unwrap();
        let to = &first["step"]["skill"]["to"];
        snapshot.robot.x = to["x"].as_f64().unwrap();
        snapshot.robot.z = to["z"].as_f64().unwrap();
        snapshot.tick += 1;
        snapshot.observation_seq += 1;
        kernel
            .observe(owner, snapshot.clone(), at(start, first_end))
            .unwrap();
        let prefix = kernel
            .finish_spatial(owner, "dynamic", task_id(&first), at(start, first_end))
            .unwrap()["completed_prefix"]
            .clone();
        let second = kernel
            .claim(owner, "dynamic", at(start, first_end))
            .unwrap();
        let issued = at(start, first_end);
        let target = &second["step"]["skill"]["to"];
        let dx = target["x"].as_f64().unwrap() - snapshot.robot.x;
        let dz = target["z"].as_f64().unwrap() - snapshot.robot.z;
        let elapsed = second["step"]["skill"]["duration_ms"].as_u64().unwrap();
        snapshot.robot.x += dx * 0.1;
        snapshot.robot.z += dz * 0.1;
        snapshot.tick += 1;
        snapshot.observation_seq += 1;
        snapshot.layout_revision += 1;
        if remove_target {
            snapshot.entities.clear();
        } else {
            snapshot.entities[0].z += 0.25;
            snapshot.entities[0].revision += 1;
        }
        let edit = kernel
            .observe(owner, snapshot.clone(), at(issued, elapsed / 4))
            .unwrap();
        assert_eq!(edit["revoked_step_id"], task_id(&second));
        let waiting = kernel
            .status(owner, "dynamic", at(issued, elapsed / 4))
            .unwrap();
        assert_eq!(waiting["awaiting_stopped_observation"], true);
        assert_eq!(waiting["completed_prefix"], prefix);
        assert!(
            kernel
                .finish_spatial(owner, "dynamic", task_id(&second), at(issued, elapsed / 4))
                .is_err()
        );
        let expiry = at(issued, lease(&second));
        assert!(kernel.claim(owner, "dynamic", expiry).is_err());
        // The first post-expiry measurement still reports travel. A duplicate of it does not prove a stop.
        snapshot.robot.x += dx * 0.1;
        snapshot.robot.z += dz * 0.1;
        snapshot.tick += 1;
        snapshot.observation_seq += 1;
        kernel.observe(owner, snapshot.clone(), expiry).unwrap();
        assert_eq!(
            kernel
                .observe(owner, snapshot.clone(), at(expiry, 1))
                .unwrap()["replay"],
            true
        );
        assert!(kernel.claim(owner, "dynamic", at(expiry, 1)).is_err());
        snapshot.observation_seq += 1;
        kernel
            .observe(owner, snapshot.clone(), at(expiry, 2))
            .unwrap();
        let outcome = kernel.status(owner, "dynamic", at(expiry, 2)).unwrap();
        assert_eq!(outcome["invalidated_steps"][0]["step_id"], task_id(&second));
        assert_eq!(
            outcome["invalidated_steps"][0]["stopped_observation_seq"],
            snapshot.observation_seq
        );
        assert_eq!(outcome["completed_prefix"], prefix);
        if remove_target {
            assert_eq!(outcome["reason"], "scene_target_missing");
        } else {
            let new = kernel.claim(owner, "dynamic", at(expiry, 2)).unwrap();
            assert_ne!(task_id(&new), task_id(&second));
            assert_eq!(new["step"]["skill"]["start"], json!(snapshot.robot));
            assert_eq!(new["replans"], 1);
        }
    }
}

#[test]
fn durable_recovery_keeps_confirmed_facts_and_never_reopens_the_previous_lease() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scene.sqlite3");
    let request = intent("original", false);
    let owner = &request.owner;
    let start = Instant::now();
    let mut snapshot = room();
    let (prefix, lost_step) = {
        let mut kernel = SceneTaskKernel::default();
        kernel.attach_recovery(&path, start).unwrap();
        kernel.bind(owner, None, start).unwrap();
        kernel.observe(owner, snapshot.clone(), start).unwrap();
        kernel.create(owner, &request, start).unwrap();
        let first = kernel.claim(owner, "original", start).unwrap();
        let at_end = at(
            start,
            first["step"]["skill"]["duration_ms"].as_u64().unwrap(),
        );
        let to = &first["step"]["skill"]["to"];
        snapshot.robot.x = to["x"].as_f64().unwrap();
        snapshot.robot.z = to["z"].as_f64().unwrap();
        snapshot.tick += 1;
        snapshot.observation_seq += 1;
        kernel.observe(owner, snapshot.clone(), at_end).unwrap();
        let observed = kernel
            .finish_spatial(owner, "original", task_id(&first), at_end)
            .unwrap();
        let second = kernel.claim(owner, "original", at_end).unwrap();
        (
            observed["completed_prefix"].clone(),
            task_id(&second).to_owned(),
        )
    };
    let mut kernel = SceneTaskKernel::default();
    let boot = at(start, 1000);
    kernel.attach_recovery(&path, boot).unwrap();
    let mut fresh = intent("new", false);
    fresh.owner.renderer.execution_epoch += 1;
    fresh.owner.backend.instance_id = "fresh-room".into();
    let next = &fresh.owner;
    kernel.bind(next, None, boot).unwrap();
    snapshot.scene_instance_id = next.backend.instance_id.clone();
    kernel.observe(next, snapshot.clone(), boot).unwrap();
    kernel.create(next, &fresh, boot).unwrap();
    let observer = rusqlite::Connection::open(&path).unwrap();
    let read_version = || {
        observer
            .query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    let before = read_version();
    for _ in 0..300 {
        let view = kernel.recover(next, owner, "original", boot).unwrap();
        assert_eq!(view["completed_prefix"], prefix);
        assert_eq!(view["status"], "unknown");
        assert_eq!(view["reason"], "scene_core_restarted");
        assert_eq!(view["unconfirmed_step"]["step_id"], lost_step);
        assert_eq!(view["unconfirmed_step"]["lease_remaining_ms"], 0);
        assert_eq!(view["automatic_replay"], false);
        assert!(view["step"].is_null());
        kernel.status(next, "new", boot).unwrap();
        kernel.attach_recovery(&path, at(boot, 4000)).unwrap();
    }
    assert_eq!(read_version(), before, "polls performed a durable write");
    assert!(kernel.claim(next, "new", at(boot, 4999)).is_err());
    snapshot.observation_seq += 1;
    kernel
        .observe(next, snapshot.clone(), at(boot, 4999))
        .unwrap();
    assert_eq!(
        kernel
            .claim(next, "new", at(boot, 5000))
            .unwrap_err()
            .to_string(),
        "scene_observation_after_release_required"
    );
    snapshot.observation_seq += 1;
    kernel.observe(next, snapshot, at(boot, 5001)).unwrap();
    let granted = kernel.claim(next, "new", at(boot, 5001)).unwrap();
    assert_ne!(task_id(&granted), lost_step);
    assert!(kernel.cancel(owner, "original", at(boot, 5002)).is_err());
}

#[test]
fn a_legacy_manual_identifier_that_looks_like_an_opportunity_remains_a_manual_task() {
    let id = format!("activity-{}", "f".repeat(64));
    let manual = intent(&id, false);
    let now = Instant::now();
    let mut kernel = ready(&manual, &room(), now);
    assert_eq!(
        kernel.create(&manual.owner, &manual, now).unwrap()["status"],
        "queued"
    );
    assert!(kernel.claim(&manual.owner, &id, now).unwrap()["step"].is_object());
}

#[test]
fn a_transient_insert_failure_keeps_cancel_before_create_in_memory_until_it_is_durable() {
    let start = Instant::now();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scene.sqlite3");
    let request = intent("late-create", false);
    let owner = &request.owner;
    let mut kernel = SceneTaskKernel::default();
    kernel.attach_recovery(&path, start).unwrap();
    kernel.bind(owner, None, start).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER unavailable BEFORE INSERT ON scene_recovery_v1 BEGIN SELECT RAISE(ABORT,'test unavailable'); END;").unwrap();
    assert!(kernel.cancel(owner, &request.task_id, start).is_err());
    assert!(kernel.create(owner, &request, at(start, 1)).is_err());
    db.execute_batch("DROP TRIGGER unavailable").unwrap();
    let late = kernel.create(owner, &request, at(start, 2)).unwrap();
    assert_eq!(late["status"], "cancelled");
    assert_eq!(late["steps_issued"], 0);
    assert!(kernel.claim(owner, &request.task_id, at(start, 2)).is_err());
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM scene_recovery_v1", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn a_manual_replay_cannot_erase_an_opportunity_cancel_when_a_renderer_is_replaced() {
    let mut request = intent("manual", false);
    let owner = request.owner.clone();
    let mut wire = owner.as_value();
    wire["activity_intent"] = json!({"schema_version":"companion_activity_scene_intent_v1",
        "opportunity_id":"teaching-key","source":{"client_submission_id":"input-1","original_generation":2},
        "expected_target":{"entity_id":"red","revision":1},"proposal":{"schema_version":"companion_scene_proposal_v1",
        "skill":"approach_face","target":{"entity_id":"red"},"budget":{"max_steps":4,"max_replans":1,"timeout_ms":10000}}});
    let proposed = ActivitySceneCreate::from_wire(&wire).unwrap();
    request.task_id = proposed.task_id();
    let rig = ExecutionRig::from_wire("companion_motion_c1_v2",&json!({"rig_id":"xiaoyu_lite",
        "rig_version":"upper_limb_v1","named_actions":["wave"],"keyframes":{"kind":"single_arm_v1","sides":["left"]}})).unwrap();
    let now = Instant::now();
    let mut kernel = SceneTaskKernel::default();
    kernel.bind(&owner, None, now).unwrap();
    kernel.cancel(&owner, &request.task_id, now).unwrap();
    let manual = kernel.create(&owner, &request, now).unwrap();
    assert_eq!(manual["status"], "cancelled");
    let mut next = owner.clone();
    next.renderer.renderer_instance_id = "next-mount".into();
    next.renderer.execution_epoch += 1;
    kernel.bind(&next, Some(&owner), now).unwrap();
    let mut fresh_wire = next.as_value();
    fresh_wire["activity_intent"] = wire["activity_intent"].clone();
    let late = ActivitySceneCreate::from_wire(&fresh_wire).unwrap();
    assert_eq!(
        kernel
            .create_activity(&late, &rig, now)
            .unwrap_err()
            .to_string(),
        "scene_task_conflict"
    );
    assert!(kernel.claim(&next, &request.task_id, now).is_err());
    assert_eq!(
        kernel
            .recover(&next, &owner, &request.task_id, now)
            .unwrap()["steps_issued"],
        0
    );
}

#[test]
fn recovery_capacity_preserves_the_last_existing_request_and_rejects_an_additional_key() {
    let start = Instant::now();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scene.sqlite3");
    let first = intent("first", false);
    let owner = &first.owner;
    let mut kernel = SceneTaskKernel::default();
    kernel.attach_recovery(&path, start).unwrap();
    kernel.bind(owner, None, start).unwrap();
    kernel.create(owner, &first, start).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let limit = (MAX_OWNER_TRANSITIONS + 1) * MAX_SCENE_TASKS;
    // Fill only unrelated historical rows. The task under test went through the real create path.
    db.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i+1<?1)
         INSERT INTO scene_recovery_v1(owner_hash,task_hash,scope_hash,content_hash,facts,may_hold)
         SELECT 'historical',printf('%08d',i),'scope',NULL,'{}',0 FROM n",
        [limit],
    )
    .unwrap();
    let later = intent("over", false);
    assert_eq!(
        kernel.create(owner, &later, start).unwrap_err().to_string(),
        "scene_recovery_history_limit"
    );
    assert_eq!(
        kernel.cancel(owner, &first.task_id, start).unwrap()["status"],
        "cancelled"
    );
    assert_eq!(
        kernel.create(owner, &first, start).unwrap()["status"],
        "cancelled"
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM scene_recovery_v1", [], |r| r
            .get::<_, usize>(0))
            .unwrap(),
        limit
    );
}
