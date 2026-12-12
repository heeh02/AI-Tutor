//! Proposed S1 Core contracts, compiled local skills and an independent kinematic reference.
//! Renderer observations in these tests are explicit inputs; no visual frame is inferred.
use super::execution::{MOTION_CONTRACT_V2, MotionExecutionKernel};
use super::motion::LITE_RIG_VERSION;
use super::scene_contract::{SceneGoal, SceneOwner, SceneSnapshot, SceneTaskIntent};
use super::scene_skill::{
    compile_next_skill, scene_effects, semantic_dependencies, validate_observed_motion,
};
use super::scene_task::SceneTaskKernel;
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const INPUT: &str = include_str!("../../../../docs/workstreams/A_SIM_FIXTURES/s1_scenes_v1.json");

fn fixture() -> Value {
    let suite: Value = serde_json::from_str(INPUT).expect("shared scene fixture");
    assert_eq!(suite["fixture_version"], "pro_a_scene_s1_vectors_v1");
    suite
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("missing {key}: {value}"))
}

fn snapshot(suite: &Value, key: &str) -> Result<SceneSnapshot> {
    SceneSnapshot::from_wire(&suite["scenes"][key])
}

fn command_route(suite: &Value, case: &Value) -> Result<Value> {
    let goal = SceneGoal::from_wire(&suite["task"]["goal"])?;
    let mut room = snapshot(suite, text(case, "scene"))?;
    let mut commands = Vec::new();
    for _ in 0..suite["lifecycle"]["max_advance"].as_u64().unwrap() {
        let candidate = match compile_next_skill(&room, &goal) {
            Ok(Some(candidate)) => candidate,
            Ok(None) => return Err(anyhow!("expected a wave goal, got no next step: {case}")),
            Err(error) => {
                assert_eq!(case["error"], error.to_string(), "{case}");
                assert!(commands.is_empty(), "rejected scene issued motion");
                return Ok(json!({"id":case["id"],"commands":[],"error":error.to_string()}));
            }
        };
        let command = serde_json::to_value(&candidate)?;
        let kind = text(&command, "kind");
        if commands.is_empty() {
            assert_eq!(kind, case["next"], "{case}");
        }
        commands.push(command.clone());
        if kind == "wave" {
            let effects = scene_effects(&room, &goal)?;
            ensure!(
                effects.arrived && effects.facing,
                "wave before geometric postconditions"
            );
            return Ok(json!({"id":case["id"],"commands":commands,"error":null}));
        }
        let mut observed = room.as_value();
        observed["observation_seq"] = json!(room.observation_seq + 1);
        observed["tick"] = json!(room.tick + 1);
        match kind {
            "approach_entity" => {
                observed["robot"]["x"] = command["to"]["x"].clone();
                observed["robot"]["z"] = command["to"]["z"].clone();
            }
            "face_entity" => observed["robot"]["yaw_rad"] = command["to_yaw_rad"].clone(),
            _ => return Err(anyhow!("unexpected compiled command: {command}")),
        }
        let next = SceneSnapshot::from_wire(&observed)?;
        let elapsed = Duration::from_millis(candidate.duration_ms());
        validate_observed_motion(&candidate, &room, &next, elapsed)?;
        room = next;
    }
    Err(anyhow!(
        "compiler did not reach a decision in its bounded fixture: {case}"
    ))
}

#[test]
fn s1_shared_semantic_geometry_effects_and_dependencies() -> Result<()> {
    let suite = fixture();
    let goal = SceneGoal::from_wire(&suite["task"]["goal"])?;
    let cases = suite["geometry_cases"].as_array().unwrap();
    assert_eq!(cases.len(), 7);
    for case in cases {
        let room = snapshot(&suite, text(case, "scene"))?;
        if case["error"].is_null() {
            let effects = scene_effects(&room, &goal)?;
            assert_eq!(case["arrived"], effects.arrived, "{case}");
            assert_eq!(case["facing"], effects.facing, "{case}");
        }
        command_route(&suite, case)?;
    }
    let transitions = suite["dependency_cases"].as_array().unwrap();
    assert_eq!(transitions.len(), 7);
    for case in transitions {
        let before = snapshot(&suite, text(case, "from"))?;
        let after = snapshot(&suite, text(case, "to"))?;
        let previous = semantic_dependencies(&before, &goal)?;
        let current = semantic_dependencies(&after, &goal)?;
        assert_eq!(case["dependency_changed"], previous != current, "{case}");
    }

    let mut spatial_only = goal.clone();
    spatial_only.wave = false;
    assert!(compile_next_skill(&snapshot(&suite, "facing")?, &spatial_only)?.is_none());
    Ok(())
}

fn run_reference(data: &Value) -> Result<std::process::Output> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/workstreams/A_sim_contract_check.mjs");
    let mut child = Command::new("node")
        .arg(script)
        .arg("--verify-rust-routes")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    {
        let mut input = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("reference lab stdin unavailable"))?;
        input.write_all(&serde_json::to_vec(data)?)?;
    }
    Ok(child.wait_with_output()?)
}

#[test]
#[ignore = "requires Node for independent PM kinematic verification of the actual compiled route"]
fn s1_rust_compiler_routes_execute_in_pm_kinematic_reference() -> Result<()> {
    let suite = fixture();
    let vectors = suite["geometry_cases"].as_array().unwrap();
    let cases = vectors
        .iter()
        .map(|case| command_route(&suite, case))
        .collect::<Result<Vec<_>>>()?;
    let data = json!({"schema_version":"pro_a_compiled_scene_routes_v1","fixture_sha256":format!("{:x}", Sha256::digest(INPUT.as_bytes())),"cases":cases});
    let output = run_reference(&data)?;
    ensure!(
        output.status.success(),
        "PM failed to execute the Rust route: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout)?;
    let expected: Vec<_> = vectors
        .iter()
        .map(|case| format!("rust-route-in-reference/{}", text(case, "id")))
        .collect();
    assert_eq!(report["verified"], json!(expected));
    assert_eq!(report["fixture_sha256"], data["fixture_sha256"]);
    assert_eq!(report["renderer_observed"], false);

    // Replay the genuine unobstructed commands after moving the gate into that path.
    // Inputs, owner and start pose still match; the independent swept geometry must refuse the edge.
    let mut stale = data;
    let records = stale["cases"].as_array_mut().unwrap();
    let clear = records.iter().find(|row| row["id"] == "direct").unwrap()["commands"].clone();
    let detour = records
        .iter_mut()
        .find(|row| row["id"] == "detour")
        .unwrap();
    detour["commands"] = clear;
    let rejected = run_reference(&stale)?;
    assert!(!rejected.status.success());
    let failure = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        failure.contains("PM scene refused compiled edge: blocked"),
        "{failure}"
    );
    Ok(())
}

fn fresh_task(
    suite: &Value,
    initial: &str,
    intent: &SceneTaskIntent,
    when: Instant,
) -> Result<SceneTaskKernel> {
    let mut kernel = SceneTaskKernel::default();
    kernel.bind(&intent.owner, None, when)?;
    kernel.observe(&intent.owner, snapshot(suite, initial)?, when)?;
    kernel.create(&intent.owner, intent, when)?;
    Ok(kernel)
}

fn rejected(result: Result<Value>, reason: &str) {
    assert_eq!(
        result.expect_err("operation must be refused").to_string(),
        reason
    );
}

fn ms(epoch: Instant, offset: u64) -> Instant {
    epoch + Duration::from_millis(offset)
}

fn lease(step_view: &Value) -> Result<u64> {
    step_view["step"]["lease_remaining_ms"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or_else(|| anyhow!("new step must have a positive lease: {step_view}"))
}

fn observe_wire(
    kernel: &mut SceneTaskKernel,
    owner: &SceneOwner,
    wire: &Value,
    instant: Instant,
) -> Result<Value> {
    kernel.observe(owner, SceneSnapshot::from_wire(wire)?, instant)
}

#[test]
fn s1_task_replans_for_moved_target_and_gate_without_reviving_the_old_step() -> Result<()> {
    let f = fixture();
    let intent = SceneTaskIntent::from_wire(&f["task"])?;
    let owner = &intent.owner;
    let task = intent.task_id.as_str();
    let start = Instant::now();
    let mut kernel = fresh_task(&f, "clear", &intent, start)?;
    let first = kernel.claim(owner, task, ms(start, 1))?;
    let old = text(&first["step"], "step_id");
    assert_eq!(first["step"]["kind"], "approach_entity");
    let first_barrier = 1 + lease(&first)?;

    // Small, measured progress along the authorized line and an independent decorative edit.
    let robot = f["scenes"]["self_tick"]["robot"].clone();
    observe_wire(
        &mut kernel,
        owner,
        &f["scenes"]["self_tick"],
        ms(start, 141),
    )?;
    let mut decor = f["scenes"]["decor"].clone();
    decor["robot"] = robot.clone();
    decor["observation_seq"] = json!(3);
    decor["tick"] = json!(1);
    observe_wire(&mut kernel, owner, &decor, ms(start, 160))?;
    let still_original = kernel.claim(owner, task, ms(start, 161))?;
    assert_eq!(still_original["step"]["step_id"], old);
    assert_eq!(
        still_original["step"]["dependency_digest"],
        first["step"]["dependency_digest"]
    );

    let mut moved = decor;
    moved["layout_revision"] = json!(3);
    moved["observation_seq"] = json!(4);
    moved["entities"][0] = f["scenes"]["moved_target"]["entities"][0].clone();
    observe_wire(&mut kernel, owner, &moved, ms(start, 200))?;
    rejected(
        kernel.finish_spatial(owner, task, old, ms(start, 201)),
        "scene_step_mismatch",
    );
    rejected(
        kernel.claim(owner, task, ms(start, 202)),
        "scene_resources_busy",
    );
    moved["observation_seq"] = json!(5);
    observe_wire(&mut kernel, owner, &moved, ms(start, first_barrier + 2))?;
    let revised = kernel.claim(owner, task, ms(start, first_barrier + 3))?;
    assert_ne!(revised["step"]["step_id"], old);
    assert_eq!(revised["step"]["kind"], "approach_entity");
    assert_ne!(
        revised["step"]["dependency_digest"],
        first["step"]["dependency_digest"]
    );
    assert_ne!(revised["step"]["skill"]["to"], first["step"]["skill"]["to"]);
    rejected(
        kernel.finish_spatial(owner, task, old, ms(start, first_barrier + 4)),
        "scene_step_mismatch",
    );

    let revised_id = text(&revised["step"], "step_id");
    let second_barrier = first_barrier + 3 + lease(&revised)?;
    moved["layout_revision"] = json!(4);
    moved["observation_seq"] = json!(6);
    moved["entities"][1] = f["scenes"]["sealed"]["entities"][1].clone();
    observe_wire(&mut kernel, owner, &moved, ms(start, first_barrier + 100))?;
    rejected(
        kernel.finish_spatial(owner, task, revised_id, ms(start, first_barrier + 101)),
        "scene_step_mismatch",
    );
    moved["observation_seq"] = json!(7);
    observe_wire(&mut kernel, owner, &moved, ms(start, second_barrier + 2))?;
    let blocked_on_claim = kernel.claim(owner, task, ms(start, second_barrier + 3))?;
    assert_eq!(blocked_on_claim["reason"], "scene_path_blocked");
    let blocked = kernel.status(owner, task, ms(start, second_barrier + 4))?;
    assert_eq!(blocked["status"], "blocked", "{blocked}");
    assert_eq!(blocked["completed_prefix"], json!([]));
    assert!(blocked["step"].is_null());
    Ok(())
}

#[test]
fn s1_task_cancel_owner_and_lease_expiry_reject_late_step_results() -> Result<()> {
    let f = fixture();
    let intent = SceneTaskIntent::from_wire(&f["task"])?;
    let owner = &intent.owner;
    let task = intent.task_id.as_str();
    let start = Instant::now();
    let mut kernel = fresh_task(&f, "clear", &intent, start)?;
    let mut stopped_early = intent.clone();
    stopped_early.task_id = "cancelled-before-create".into();
    let cancelled = kernel.cancel(owner, &stopped_early.task_id, start)?;
    assert_eq!(cancelled["status"], "cancelled");
    assert!(cancelled["goal"].is_null());
    let later_create = kernel.create(owner, &stopped_early, start)?;
    assert_eq!(later_create["goal"], f["task"]["goal"]);
    assert_eq!(later_create["status"], "cancelled");
    assert_eq!(later_create["reason"], cancelled["reason"]);
    assert_eq!(later_create["steps_issued"], 0);
    assert_eq!(later_create["completed_prefix"], json!([]));
    assert!(later_create["step"].is_null());
    rejected(
        kernel.claim(owner, &stopped_early.task_id, start),
        "scene_task_terminal",
    );
    assert_eq!(
        kernel.status(owner, &stopped_early.task_id, start)?,
        later_create
    );
    let grant = kernel.claim(owner, task, ms(start, 1))?;
    for case in f["lifecycle"]["owner_variants"].as_array().unwrap() {
        let mut wire = owner.as_value();
        *wire.pointer_mut(text(case, "path")).unwrap() = case["value"].clone();
        let wrong = SceneOwner::from_wire(&wire)?;
        rejected(
            kernel.cancel(&wrong, task, ms(start, 2)),
            "scene_owner_mismatch",
        );
        rejected(
            kernel.claim(&wrong, task, ms(start, 2)),
            "scene_owner_mismatch",
        );
    }
    let duplicate = kernel.claim(owner, task, ms(start, 3))?;
    assert_eq!(grant["step"]["step_id"], duplicate["step"]["step_id"]);
    assert!(lease(&duplicate)? <= lease(&grant)?);
    let stop = kernel.cancel(owner, task, ms(start, 4))?;
    assert_eq!(stop["status"], "cancelled");
    assert_eq!(stop["unconfirmed_step"]["status"], "unknown");
    assert_eq!(
        stop["unconfirmed_step"]["step_id"],
        grant["step"]["step_id"]
    );
    let original_id = text(&grant["step"], "step_id");
    rejected(
        kernel.finish_spatial(owner, task, original_id, ms(start, 5)),
        "scene_task_terminal",
    );
    rejected(
        kernel.claim(owner, task, ms(start, 6)),
        "scene_task_terminal",
    );
    assert_eq!(
        kernel.status(owner, task, ms(start, 7))?["completed_prefix"],
        json!([])
    );

    // The new backend owns a different task instance even when the UI reuses the same text ID.
    let mut replaced_wire = f["task"].clone();
    replaced_wire["backend"]["instance_id"] = json!("new-classroom-backend");
    let next = SceneTaskIntent::from_wire(&replaced_wire)?;
    kernel.bind(&next.owner, Some(owner), ms(start, 10))?;
    let mut fresh_room = f["scenes"]["clear"].clone();
    fresh_room["scene_instance_id"] = replaced_wire["backend"]["instance_id"].clone();
    let after_barrier = 20 + lease(&grant)?;
    observe_wire(
        &mut kernel,
        &next.owner,
        &fresh_room,
        ms(start, after_barrier),
    )?;
    kernel.create(&next.owner, &next, ms(start, after_barrier))?;
    let current = kernel.claim(&next.owner, task, ms(start, after_barrier + 1))?;
    assert_ne!(current["step"]["step_id"], original_id);
    rejected(
        kernel.cancel(owner, task, ms(start, after_barrier + 2)),
        "scene_owner_mismatch",
    );
    rejected(
        kernel.finish_spatial(owner, task, original_id, ms(start, after_barrier + 2)),
        "scene_owner_mismatch",
    );
    let unknown_at = after_barrier + 2 + lease(&current)?;
    let unknown = kernel.status(&next.owner, task, ms(start, unknown_at))?;
    assert_eq!(unknown["status"], "unknown", "{unknown}");
    let id = text(&current["step"], "step_id");
    rejected(
        kernel.finish_spatial(&next.owner, task, id, ms(start, unknown_at + 1)),
        "scene_task_terminal",
    );
    rejected(
        kernel.claim(&next.owner, task, ms(start, unknown_at + 2)),
        "scene_task_terminal",
    );
    assert_eq!(
        kernel.status(&next.owner, task, ms(start, unknown_at + 3))?["completed_prefix"],
        json!([])
    );
    Ok(())
}

fn c1_envelope(intent: &SceneTaskIntent, extra: Value) -> Value {
    let mut envelope = json!({"contract_version":MOTION_CONTRACT_V2,
        "expected_identity":intent.owner.identity.as_value(),"renderer":intent.owner.renderer});
    envelope
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    envelope
}

fn grant_c1_wave(
    kernel: &mut MotionExecutionKernel,
    intent: &SceneTaskIntent,
    request: &str,
    seq: u64,
    at: Instant,
) -> Result<Value> {
    let identity = &intent.owner.identity;
    let renderer = &intent.owner.renderer;
    kernel.reserve_plan(identity, renderer, request, at)?;
    kernel.store_candidate(
        identity,
        renderer,
        request,
        json!({"protocol_version":1,"plan_id":request,"duration_ms":1200,
        "action":"wave","root_motion":{"kind":"stay"},"keyframes":[]}),
        "scene-test-world",
        LITE_RIG_VERSION,
        at,
    )?;
    kernel.observe(
        identity,
        &c1_envelope(
            intent,
            json!({"observation_seq":seq,"position":[0.72,0,0.61],"yaw_deg":90}),
        ),
        at,
    )?;
    kernel.claim(
        identity,
        &c1_envelope(intent, json!({"request_id":request})),
        "scene-test-world",
        LITE_RIG_VERSION,
        at,
    )
}

fn report(
    kernel: &mut MotionExecutionKernel,
    intent: &SceneTaskIntent,
    grant: &Value,
    seq: u64,
    status: &str,
    at: Instant,
) -> Result<Value> {
    kernel.receipt(
        &intent.owner.identity,
        &c1_envelope(
            intent,
            json!({"execution_id":grant["execution_id"],"receipt_seq":seq,"status":status}),
        ),
        at,
    )
}

fn mount_wave(f: &Value, now: Instant) -> Result<(MotionExecutionKernel, Value)> {
    let mut c1 = MotionExecutionKernel::default();
    let mut input = f["task"].clone();
    let supplied = SceneTaskIntent::from_wire(&input)?;
    let real_registration = c1.register(&supplied.owner.identity, &json!({"contract_version":MOTION_CONTRACT_V2,
        "expected_identity":input["expected_identity"],"renderer_instance_id":"scene-tab","rig":{"rig_id":"xiaoyu_lite",
        "rig_version":"upper_limb_v1","named_actions":["wave"],"keyframes":{"kind":"single_arm_v1","sides":["left"]}}}), now)?;
    input["renderer"] = real_registration["renderer"].clone();
    Ok((c1, input))
}

#[test]
fn s1_wave_requires_the_matching_completed_c1_receipt_and_preserves_unknown() -> Result<()> {
    let f = fixture();
    let now = Instant::now();
    let (mut c1, mut input) = mount_wave(&f, now)?;
    let intent = SceneTaskIntent::from_wire(&input)?;
    let owner = &intent.owner;
    let task = intent.task_id.as_str();
    let mut kernel = fresh_task(&f, "facing", &intent, now)?;
    let ready = kernel.claim(owner, task, ms(now, 1))?;
    let id = text(&ready["step"], "step_id");
    assert_eq!(ready["step"]["kind"], "wave");
    assert_eq!(ready["step"]["c1_request_id"], id);

    // Another actual accepted C1 completion with the same owner and action cannot close this step.
    let other = grant_c1_wave(&mut c1, &intent, "wave-for-another-task", 1, ms(now, 2))?;
    report(&mut c1, &intent, &other, 1, "started", ms(now, 3))?;
    report(&mut c1, &intent, &other, 2, "completed", ms(now, 4))?;
    rejected(
        kernel.finish_wave(owner, task, id, &c1, ms(now, 5)),
        "scene_wave_receipt_required",
    );
    assert_eq!(
        kernel.status(owner, task, ms(now, 6))?["completed_prefix"],
        json!([])
    );

    let grant = grant_c1_wave(&mut c1, &intent, id, 2, ms(now, 7))?;
    report(&mut c1, &intent, &grant, 1, "started", ms(now, 8))?;
    rejected(
        kernel.finish_wave(owner, task, id, &c1, ms(now, 9)),
        "scene_wave_receipt_required",
    );
    let proof = report(&mut c1, &intent, &grant, 2, "completed", ms(now, 50))?;
    assert_eq!(proof["source"], "browser_renderer_report");
    assert_eq!(proof["execution_id"], grant["execution_id"]);
    rejected(
        kernel.finish_wave(owner, task, id, &c1, ms(now, 51)),
        "scene_step_effect_pending",
    );
    let mut verified = f["scenes"]["facing"].clone();
    verified["observation_seq"] = json!(4);
    observe_wire(&mut kernel, owner, &verified, ms(now, 52))?;
    let complete = kernel.finish_wave(owner, task, id, &c1, ms(now, 53))?;
    assert_eq!(complete["status"], "completed", "{complete}");
    assert_eq!(complete["completed_prefix"].as_array().unwrap().len(), 1);
    let completed_step = &complete["completed_prefix"][0];
    assert_eq!(completed_step["source"], "c1_renderer_completed");
    assert_eq!(completed_step["c1_execution_id"], grant["execution_id"]);
    assert_eq!(completed_step["observation_seq"], 4);
    assert_eq!(completed_step["step_id"], id);
    let replay = kernel.finish_wave(owner, task, id, &c1, ms(now, 54))?;
    assert_eq!(replay["completed_prefix"], complete["completed_prefix"]);

    // The C1 terminal exists, but its caller presents proof only after the scene step lease.
    // A lost scene acknowledgement never authorizes a second gesture or silently restores the task.
    input["task_id"] = json!("late-wave");
    let late = SceneTaskIntent::from_wire(&input)?;
    kernel.create(owner, &late, ms(now, 100))?;
    let next = kernel.claim(owner, &late.task_id, ms(now, 101))?;
    let late_id = text(&next["step"], "step_id");
    let c1_grant = grant_c1_wave(&mut c1, &late, late_id, 3, ms(now, 102))?;
    report(&mut c1, &late, &c1_grant, 1, "started", ms(now, 103))?;
    report(&mut c1, &late, &c1_grant, 2, "completed", ms(now, 110))?;
    verified["observation_seq"] = json!(5);
    observe_wire(&mut kernel, owner, &verified, ms(now, 111))?;
    let expires = 102 + lease(&next)?;
    let unknown = kernel.status(owner, &late.task_id, ms(now, expires))?;
    assert_eq!(unknown["status"], "unknown");
    rejected(
        kernel.finish_wave(owner, &late.task_id, late_id, &c1, ms(now, expires + 1)),
        "scene_task_terminal",
    );
    rejected(
        kernel.claim(owner, &late.task_id, ms(now, expires + 2)),
        "scene_task_terminal",
    );
    assert_eq!(
        kernel.status(owner, &late.task_id, ms(now, expires + 3))?["completed_prefix"],
        json!([])
    );
    Ok(())
}

#[test]
fn s1_moved_and_restored_target_rejects_a_late_matching_c1_wave_completion() -> Result<()> {
    let f = fixture();
    let now = Instant::now();
    let (mut c1, input) = mount_wave(&f, now)?;
    let intent = SceneTaskIntent::from_wire(&input)?;
    let owner = &intent.owner;
    let task = intent.task_id.as_str();
    let mut kernel = fresh_task(&f, "facing", &intent, now)?;
    let ready = kernel.claim(owner, task, ms(now, 1))?;
    let id = text(&ready["step"], "step_id");
    let grant = grant_c1_wave(&mut c1, &intent, id, 1, ms(now, 2))?;
    report(&mut c1, &intent, &grant, 1, "started", ms(now, 3))?;

    // No robot movement or identity change. Only the target moves, then returns to its old pose.
    let mut room = f["scenes"]["facing"].clone();
    for (index, scene) in ["moved_target", "target_returned"].into_iter().enumerate() {
        room["observation_seq"] = json!(4 + index);
        room["layout_revision"] = f["scenes"][scene]["layout_revision"].clone();
        room["entities"][0] = f["scenes"][scene]["entities"][0].clone();
        observe_wire(&mut kernel, owner, &room, ms(now, 4 + index as u64))?;
    }
    let effects = scene_effects(&SceneSnapshot::from_wire(&room)?, &intent.goal)?;
    assert!(effects.arrived && effects.facing);
    let accepted = report(&mut c1, &intent, &grant, 2, "completed", ms(now, 6))?;
    assert_eq!(accepted["execution_id"], grant["execution_id"]);
    assert_eq!(accepted["source"], "browser_renderer_report");
    room["observation_seq"] = json!(6);
    observe_wire(&mut kernel, owner, &room, ms(now, 7))?;
    rejected(
        kernel.finish_wave(owner, task, id, &c1, ms(now, 8)),
        "scene_task_terminal",
    );
    let retired = kernel.status(owner, task, ms(now, 9))?;
    assert_eq!(retired["status"], "unknown");
    assert_eq!(retired["reason"], "scene_dependencies_changed");
    assert_eq!(retired["unconfirmed_step"]["step_id"], id);
    assert_eq!(retired["completed_prefix"], json!([]));
    Ok(())
}
