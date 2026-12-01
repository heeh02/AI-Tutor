use super::*;
use crate::companion::motion_compiler::MotionRejection;

const ELBOW: f64 = 2.0053522829578814;
const WORLD: &str = "world-test";

fn golden() -> Value {
    serde_json::from_str(include_str!(
        "../../../../docs/workstreams/A_V12_FIXTURES/sequence_proposal_v1.json"
    ))
    .unwrap()
}

fn case_nodes(fixture: &Value, case: &Value) -> Vec<Value> {
    // Fixture keys select fully authored test plans. The production compiler takes each whole object.
    case["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| fixture["nodes"][name.as_str().unwrap()].clone())
        .collect()
}

fn named(name: &str, ms: u32) -> Value {
    json!({"protocol_version":1,"plan_id":"temporary-model-call","duration_ms":ms,
        "root_motion":{"kind":"stay"},"action":name,"keyframes":[]})
}

fn arm(degrees: f64) -> Value {
    json!({"protocol_version":1,"plan_id":"another-model-call","duration_ms":500,
        "root_motion":{"kind":"stay"},"action":null,
        "keyframes":[{"at_ms":0,"joints":{"elbow_left":{"bend":degrees}}}]})
}

struct Fixture {
    kernel: MotionExecutionKernel,
    identity: CompanionIdentity,
    renderer: RendererBinding,
    rig: ExecutionRig,
    origin: Instant,
}

impl Fixture {
    fn new() -> Self {
        let identity = CompanionIdentity::from_wire(&json!({
            "namespace":"simulator","learner_id":"learner","learner_epoch":1,
            "session_id":"session","generation":2
        }))
        .unwrap();
        let declaration = json!({"rig_id":"xiaoyu_lite","rig_version":"upper_limb_v1",
            "named_actions":["nod","wave"],"keyframes":{"kind":"single_arm_v1","sides":["left"]}});
        let origin = Instant::now();
        let mut kernel = MotionExecutionKernel::default();
        let registration=kernel.register(&identity,&json!({"contract_version":MOTION_CONTRACT_V2,
            "expected_identity":identity.as_value(),"renderer_instance_id":"page","rig":declaration}),origin).unwrap();
        let renderer = RendererBinding::from_wire(&registration["renderer"]).unwrap();
        let rig = ExecutionRig::from_wire(MOTION_CONTRACT_V2, &declaration).unwrap();
        Self {
            kernel,
            identity,
            renderer,
            rig,
            origin,
        }
    }

    fn at(&self, ms: u64) -> Instant {
        self.origin + Duration::from_millis(ms)
    }

    fn compile(&mut self, plans: Vec<Value>, ms: u64) -> Result<MotionSequence> {
        let now = self.at(ms);
        MotionSequence::compile(
            "group",
            plans,
            &self.identity,
            &self.renderer,
            &self.rig,
            WORLD,
            &mut self.kernel,
            now,
        )
    }

    fn msg(&self, fields: Value) -> Value {
        let mut value = json!({"contract_version":MOTION_CONTRACT_V2,"expected_identity":self.identity.as_value(),"renderer":self.renderer});
        value
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        value
    }

    fn observe(&mut self, seq: u64, degrees: Option<f64>, ms: u64) -> Result<Value> {
        let mut fields = json!({"observation_seq":seq,"position":[0,0,0],"yaw_deg":0});
        if let Some(value) = degrees {
            fields["joint_pose"] = json!({"ownership_epoch":1,"joints":{"elbow_left":{"owner":"motion","axes":{"bend":value}}}});
        }
        let data = self.msg(fields);
        self.kernel.observe(&self.identity, &data, self.at(ms))
    }

    fn claim(&mut self, seq: &mut MotionSequence, index: usize, ms: u64) -> Result<Value> {
        let now = self.at(ms);
        seq.claim(
            &mut self.kernel,
            &self.identity,
            &self.renderer,
            index,
            WORLD,
            LITE_RIG_VERSION,
            now,
        )
    }

    fn status(&mut self, seq: &mut MotionSequence, ms: u64) -> Result<Value> {
        let now = self.at(ms);
        seq.status(&mut self.kernel, &self.identity, &self.renderer, now)
    }

    fn cancel(&mut self, seq: &mut MotionSequence, ms: u64) -> Result<Value> {
        let now = self.at(ms);
        seq.cancel(
            &mut self.kernel,
            &self.identity,
            &self.renderer,
            "explicit_cancel",
            now,
        )
    }

    fn receipt(&mut self, grant: &Value, event: &str, number: u64, ms: u64) -> Result<Value> {
        let mut fields = json!({"receipt_seq":number,"execution_id":grant["segment"]["execution_id"],"status":event});
        if event == "interrupted" {
            fields["reason"] = json!("explicit_cancel");
        }
        let data = self.msg(fields);
        self.kernel.receipt(&self.identity, &data, self.at(ms))
    }

    fn first_complete(&mut self, sequence: &mut MotionSequence) -> Result<Value> {
        self.observe(1, None, 10)?;
        let grant = self.claim(sequence, 0, 10)?;
        self.receipt(&grant, "started", 1, 11)?;
        self.receipt(&grant, "completed", 2, 130)?;
        Ok(grant)
    }
}

#[test]
fn all_segments_and_the_actual_registration_are_checked_before_any_child_exists() -> Result<()> {
    let mut f = Fixture::new();
    for p in [vec![], vec![named("nod", 100)], vec![named("wave", 100); 5]] {
        assert_eq!(
            f.compile(p, 0).unwrap_err().to_string(),
            "motion_sequence_node_count"
        );
    }
    let data = golden();
    assert_eq!(data["contract"], MOTION_SEQUENCE_VERSION);
    for case in data["cases"].as_array().unwrap() {
        let plans = case_nodes(&data, case);
        let accepted: Vec<_> = plans
            .iter()
            .map(|p| f.rig.compile_candidate(p).is_ok())
            .collect();
        assert_eq!(json!(accepted), case["node_accept"], "{}", case["id"]);
        let result = f.compile(plans, 0);
        assert_eq!(
            result.is_ok(),
            case["compile"].as_bool().unwrap(),
            "{}",
            case["id"]
        );
        if let Err(error) = result {
            assert_eq!(error.to_string(), case["error"].as_str().unwrap());
            if let Some(cause) = case.get("cause") {
                let detail = error.downcast_ref::<MotionRejection>().unwrap();
                assert_eq!(detail.code, cause.as_str().unwrap());
                assert_eq!(json!(detail.segment_index), case["segment_index"]);
            }
        }
        assert!(f.kernel.world_projection(&f.identity, f.origin)["active_plan"].is_null());
    }
    f.compile(vec![named("wave", 3_000); 4], 0)?;
    for (plan, cause) in [
        (json!("wave"), "motion_candidate_schema"),
        (named("rest", 120), "motion_named_action_unsupported"),
    ] {
        let err = f.compile(vec![named("nod", 120), plan], 0).unwrap_err();
        assert_eq!(err.to_string(), "motion_sequence_segment_invalid");
        let detail = err.downcast_ref::<MotionRejection>().unwrap();
        assert_eq!((detail.segment_index, detail.code), (Some(1), cause));
        let view = f.kernel.world_projection(&f.identity, f.origin);
        assert!(view["active_plan"].is_null());
    }
    let other = ExecutionRig::from_wire(
        MOTION_CONTRACT_V2,
        &json!({"rig_id":"xiaoyu_lite","rig_version":"upper_limb_v1",
        "named_actions":["wave","rest"],"keyframes":{"kind":"single_arm_v1","sides":["right"]}}),
    )?;
    assert_eq!(
        MotionSequence::compile(
            "g",
            vec![named("rest", 200); 2],
            &f.identity,
            &f.renderer,
            &other,
            WORLD,
            &mut f.kernel,
            f.origin
        )
        .unwrap_err()
        .to_string(),
        "motion_sequence_rig_mismatch"
    );
    Ok(())
}

#[test]
fn named_then_measured_arm_needs_a_new_sample_after_the_accepted_receipt() -> Result<()> {
    let mut f = Fixture::new();
    f.observe(1, None, 0)?;
    let mut seq = f.compile(vec![named("nod", 120), arm(ELBOW)], 5)?;
    let preview = f.status(&mut seq, 5)?;
    assert_eq!(preview["next_segment_index"], 0);
    assert!(
        preview["next_plan"]["plan_id"]
            .as_str()
            .unwrap()
            .starts_with("seq-")
    );
    assert!(preview["active_execution_id"].is_null());
    assert_eq!(
        f.claim(&mut seq, 0, 6).unwrap_err().to_string(),
        "motion_sequence_observation_required"
    );
    f.observe(2, None, 10)?;
    let first = f.claim(&mut seq, 0, 11)?;
    assert_eq!(first["completed_prefix"], 0);
    assert_eq!(
        f.claim(&mut seq, 1, 12).unwrap_err().to_string(),
        "motion_sequence_segment_order"
    );
    let duplicate = f.claim(&mut seq, 0, 12)?;
    assert_eq!(duplicate["segment"]["replay"], true);
    assert_eq!(
        duplicate["segment"]["execution_id"],
        first["segment"]["execution_id"]
    );
    assert!(f.receipt(&first, "completed", 1, 13).is_err());
    f.receipt(&first, "started", 1, 14)?;
    f.observe(3, Some(ELBOW), 110)?;
    f.receipt(&first, "completed", 2, 150)?;
    let after = f.status(&mut seq, 151)?;
    assert_eq!(
        (after["status"].as_str(), after["completed_prefix"].as_u64()),
        (Some("awaiting_observation"), Some(1))
    );
    assert_eq!(
        after["completed_segments"][0]["execution_id"],
        first["segment"]["execution_id"]
    );
    let outside = f.msg(json!({"request_id":after["next_plan"]["plan_id"]}));
    assert_eq!(
        f.kernel
            .claim(&f.identity, &outside, WORLD, LITE_RIG_VERSION, f.at(152))
            .unwrap_err()
            .to_string(),
        "motion_candidate_unknown"
    );
    assert_eq!(
        f.claim(&mut seq, 1, 153).unwrap_err().to_string(),
        "motion_sequence_observation_required"
    );
    f.observe(4, Some(ELBOW), 154)?;
    f.receipt(&first, "completed", 2, 155)?;
    let second = f.claim(&mut seq, 1, 156)?;
    let proof = &second["segment"]["pose_binding"];
    assert_eq!(proof["observation_seq"], 4);
    assert_eq!(
        proof["start_angles"]["elbow_left"]["bend"]
            .as_f64()
            .unwrap()
            .to_bits(),
        ELBOW.to_bits()
    );
    assert_ne!(
        second["segment"]["execution_id"],
        first["segment"]["execution_id"]
    );
    f.receipt(&second, "started", 1, 157)?;
    f.receipt(&second, "completed", 2, 657)?;
    for ms in [658, 659] {
        let end = f.status(&mut seq, ms)?;
        assert_eq!(end["status"], "completed");
        assert_eq!(end["completed_prefix"], 2);
        assert_eq!(end["completed_segments"].as_array().unwrap().len(), 2);
        assert!(end["next_plan"].is_null());
    }
    Ok(())
}

#[test]
fn cancellation_preserves_only_the_confirmed_prefix_and_never_resumes() -> Result<()> {
    let mut f = Fixture::new();
    let fixture = golden();
    let expected = &fixture["interruption"];
    let case = fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == expected["example"])
        .unwrap();
    let mut seq = f.compile(case_nodes(&fixture, case), 0)?;
    f.first_complete(&mut seq)?;
    let check = |actual: &Value, phase: &str| {
        assert_eq!(actual["status"], expected[phase]["status"]);
        assert_eq!(
            actual["completed_prefix"],
            expected[phase]["completed_prefix"]
        );
    };
    // The sample is already present when the first receipt is reconciled.
    f.observe(2, Some(ELBOW), 131)?;
    check(&f.status(&mut seq, 131)?, "after_first_completion");
    let second = f.claim(&mut seq, 1, 132)?;
    f.receipt(&second, "started", 1, 133)?;
    let cancelled = f.cancel(&mut seq, 140)?;
    check(&cancelled, "cancel_after_second_start");
    assert!(!seq.can_archive(f.at(141)));
    let lease_end = 132 + second["segment"]["lease_remaining_ms"].as_u64().unwrap();
    assert!(seq.can_archive(f.at(lease_end)));
    assert_eq!(f.cancel(&mut seq, 141)?["status"], "revoked_unconfirmed");
    assert!(f.receipt(&second, "completed", 2, 142).is_err());
    f.receipt(&second, "interrupted", 2, 143)?;
    let terminal = f.status(&mut seq, 144)?;
    check(&terminal, "after_second_interrupted");
    assert!(seq.can_archive(f.at(144)));
    assert!(terminal["next_plan"].is_null());
    assert_eq!(
        f.claim(&mut seq, 1, 145).unwrap_err().to_string(),
        expected["retry_second"].as_str().unwrap()
    );

    let mut other = Fixture::new();
    let mut seq = other.compile(vec![named("nod", 120), arm(ELBOW)], 0)?;
    other.first_complete(&mut seq)?;
    assert_eq!(other.cancel(&mut seq, 150)?["status"], "cancelled");
    other.observe(2, Some(ELBOW), 151)?;
    assert_eq!(other.status(&mut seq, 152)?["completed_prefix"], 1);
    assert!(other.claim(&mut seq, 1, 152).is_err());
    Ok(())
}

#[test]
fn unreachable_second_start_is_retired_without_consuming_its_actual_observation() -> Result<()> {
    let mut f = Fixture::new();
    let mut seq = f.compile(vec![named("nod", 120), arm(ELBOW)], 0)?;
    f.first_complete(&mut seq)?;
    let next = f.status(&mut seq, 130)?["next_plan"]["plan_id"].clone();
    let changed = f64::from_bits(ELBOW.to_bits() + 1);
    f.observe(2, Some(changed), 131)?;
    assert_eq!(
        f.claim(&mut seq, 1, 131).unwrap_err().to_string(),
        "motion_start_pose_speed"
    );
    let after = f.status(&mut seq, 132)?;
    assert_eq!(after["status"], "start_rejected");
    assert_eq!(after["completed_prefix"], 1);
    let fact = f.kernel.world_projection(&f.identity, f.at(132));
    assert_eq!(fact["observation"]["observation_seq"], 2);
    assert_eq!(
        fact["observation"]["joint_pose"]["joints"]["elbow_left"]["axes"]["bend"]
            .as_f64()
            .unwrap()
            .to_bits(),
        changed.to_bits()
    );
    let raw = f.msg(json!({"request_id":next}));
    assert_eq!(
        f.kernel.status(&f.identity, &raw, f.at(132))?["status"],
        "retired"
    );
    assert!(
        f.kernel
            .claim(&f.identity, &raw, WORLD, LITE_RIG_VERSION, f.at(132))
            .is_err()
    );
    f.observe(3, Some(ELBOW), 133)?;
    assert!(f.claim(&mut seq, 1, 133).is_err());
    Ok(())
}

#[test]
fn named_captures_and_first_frames_use_the_original_250ms_window() -> Result<()> {
    for extra_ns in [0, 1] {
        let mut f = Fixture::new();
        let mut seq = f.compile(vec![named("wave", 1200), named("nod", 200)], 0)?;
        f.observe(1, None, 4)?;
        let grant = f.claim(&mut seq, 0, 100)?;
        f.observe(2, None, 230)?;
        let at = f.at(254) + Duration::from_nanos(extra_ns);
        let receipt=f.msg(json!({"execution_id":grant["segment"]["execution_id"],"receipt_seq":1,"status":"started"}));
        let result = f.kernel.receipt(&f.identity, &receipt, at);
        let status = seq.status(&mut f.kernel, &f.identity, &f.renderer, at)?;
        if extra_ns == 0 {
            result?;
            assert_eq!(status["status"], "started");
        } else {
            assert!(result.is_err());
            assert_eq!(status["status"], "revoked_unconfirmed");
            assert_eq!(status["completed_prefix"], 0);
            assert_eq!(
                f.claim(&mut seq, 0, 260).unwrap_err().to_string(),
                "motion_sequence_start_expired"
            );
        }
    }
    let mut f = Fixture::new();
    let mut seq = f.compile(vec![named("wave", 1200), named("nod", 200)], 0)?;
    f.observe(1, None, 1)?;
    assert_eq!(
        f.claim(&mut seq, 0, 252).unwrap_err().to_string(),
        "motion_sequence_start_expired"
    );
    f.observe(2, None, 253)?;
    assert_eq!(
        f.claim(&mut seq, 0, 253).unwrap_err().to_string(),
        "motion_sequence_start_expired"
    );
    Ok(())
}

#[test]
fn lease_loss_and_delayed_status_do_not_advance_the_prefix_or_extend_the_next_candidate()
-> Result<()> {
    let mut f = Fixture::new();
    let mut seq = f.compile(vec![named("nod", 120), arm(ELBOW)], 0)?;
    f.observe(1, None, 1)?;
    let grant = f.claim(&mut seq, 0, 2)?;
    f.receipt(&grant, "started", 1, 3)?;
    let after = f.status(&mut seq, 2122)?;
    assert_eq!(after["status"], "expired_unconfirmed");
    assert_eq!(after["completed_prefix"], 0);
    assert!(f.receipt(&grant, "completed", 2, 2123).is_err());

    let mut f = Fixture::new();
    let mut seq = f.compile(vec![named("nod", 120), arm(ELBOW)], 0)?;
    f.first_complete(&mut seq)?;
    let delayed = f.status(&mut seq, 10_130)?;
    assert_eq!(delayed["status"], "candidate_expired");
    assert_eq!(delayed["completed_prefix"], 1);
    Ok(())
}

#[test]
fn lifecycle_retirement_and_foreign_cancel_cannot_give_the_next_page_an_old_owner() -> Result<()> {
    let mut f = Fixture::new();
    let mut seq = f.compile(vec![named("nod", 120), arm(ELBOW)], 0)?;
    f.first_complete(&mut seq)?;
    f.observe(2, Some(ELBOW), 131)?;
    let grant = f.claim(&mut seq, 1, 132)?;
    f.receipt(&grant, "started", 1, 133)?;
    let archive = seq.archived_view();
    assert_eq!(archive["completed_prefix"], 1);
    assert_eq!(archive["completed_segments"][0]["segment_index"], 0);
    assert_eq!(archive["status"], "revoked_unconfirmed");
    assert_eq!(
        archive["last_execution_id"],
        grant["segment"]["execution_id"]
    );
    assert!(archive["active_execution_id"].is_null());
    assert!(archive["next_plan"].is_null());

    assert_eq!(
        MotionSequence::validate_cancel_reason("hidden")
            .unwrap_err()
            .to_string(),
        "motion_sequence_cancel_scope"
    );
    let foreign =
        CompanionIdentity::from_wire(&json!({"namespace":"simulator","learner_id":"other",
        "learner_epoch":1,"session_id":"session","generation":2}))?;
    let now = f.at(134);
    assert_eq!(
        seq.cancel(&mut f.kernel, &foreign, &f.renderer, "explicit_cancel", now)
            .unwrap_err()
            .to_string(),
        "motion_identity_mismatch"
    );
    assert_eq!(f.status(&mut seq, 134)?["status"], "started");
    let hidden = f.msg(json!({"request_id":grant["segment"]["request_id"],"reason":"hidden"}));
    f.kernel.cancel(&f.identity, &hidden, f.at(135))?;
    let last = f.status(&mut seq, 136)?;
    assert_eq!(last["status"], "revoked_unconfirmed");
    assert_eq!(last["completed_prefix"], 1);
    assert!(last["active_execution_id"].is_null());
    assert_eq!(last["last_execution_id"], grant["segment"]["execution_id"]);

    let replacement=f.kernel.register(&f.identity,&json!({"contract_version":MOTION_CONTRACT_V2,
        "expected_identity":f.identity.as_value(),"renderer_instance_id":"next-page","replaces_renderer":f.renderer,
        "rig":f.rig.as_value()}),f.at(137))?;
    let next = RendererBinding::from_wire(&replacement["renderer"])?;
    let now = f.at(138);
    assert_eq!(
        seq.cancel(&mut f.kernel, &f.identity, &next, "explicit_cancel", now)
            .unwrap_err()
            .to_string(),
        "motion_renderer_mismatch"
    );
    assert_eq!(
        seq.cancel(&mut f.kernel, &f.identity, &f.renderer, "hidden", now)
            .unwrap_err()
            .to_string(),
        "motion_sequence_cancel_scope"
    );
    assert_eq!(f.status(&mut seq, 138)?["completed_prefix"], 1);
    assert_eq!(
        f.kernel.world_projection(&f.identity, now)["mount_state"],
        "active"
    );
    // Restart loses execution custody. A new kernel cannot promote the unknown old segment.
    let mut reboot = MotionExecutionKernel::default();
    assert_eq!(
        seq.status(&mut reboot, &f.identity, &f.renderer, now)?["status"],
        "revoked_unconfirmed"
    );
    Ok(())
}

#[test]
fn post_receipt_sample_and_candidate_timeout_use_exact_core_instants() -> Result<()> {
    let mut f = Fixture::new();
    let mut seq = f.compile(vec![named("nod", 120), arm(ELBOW)], 0)?;
    f.observe(1, None, 1)?;
    let grant = f.claim(&mut seq, 0, 1)?;
    f.receipt(&grant, "started", 1, 2)?;
    let completed_at = f.at(121) + Duration::from_nanos(100);
    let end=f.msg(json!({"receipt_seq":2,"execution_id":grant["segment"]["execution_id"],"status":"completed"}));
    f.kernel.receipt(&f.identity, &end, completed_at)?;
    let capture=f.msg(json!({"observation_seq":2,"position":[0,0,0],"yaw_deg":0,
        "joint_pose":{"ownership_epoch":1,"joints":{"elbow_left":{"owner":"motion","axes":{"bend":ELBOW}}}}}));
    f.kernel.observe(
        &f.identity,
        &capture,
        completed_at + Duration::from_nanos(1),
    )?;
    // The public readback would round this elapsed time down to 0 ms.
    let observed = completed_at + Duration::from_micros(900);
    let next = seq.claim(
        &mut f.kernel,
        &f.identity,
        &f.renderer,
        1,
        WORLD,
        LITE_RIG_VERSION,
        observed,
    )?;
    assert_eq!(next["segment"]["pose_binding"]["observation_seq"], 2);
    let mut f = Fixture::new();
    let mut seq = f.compile(vec![named("nod", 120), arm(ELBOW)], 0)?;
    f.observe(1, None, 1)?;
    let grant = f.claim(&mut seq, 0, 1)?;
    f.receipt(&grant, "started", 1, 2)?;
    let completed_at = f.at(121) + Duration::from_nanos(100);
    let end=f.msg(json!({"receipt_seq":2,"execution_id":grant["segment"]["execution_id"],"status":"completed"}));
    f.kernel.receipt(&f.identity, &end, completed_at)?;
    let deadline = completed_at + CANDIDATE_WINDOW;
    let before = seq.status(
        &mut f.kernel,
        &f.identity,
        &f.renderer,
        deadline - Duration::from_nanos(1),
    )?;
    assert_eq!(before["status"], "awaiting_observation");
    let expired = seq.status(&mut f.kernel, &f.identity, &f.renderer, deadline)?;
    assert_eq!(expired["status"], "candidate_expired");
    Ok(())
}

#[test]
fn one_nanosecond_future_observation_cannot_consume_a_sequence_segment() -> Result<()> {
    let mut f = Fixture::new();
    let mut seq = f.compile(vec![named("wave", 1200), named("nod", 200)], 0)?;
    let at = f.at(1);
    let future = at + Duration::from_nanos(1);
    let data = f.msg(json!({"observation_seq":1,"position":[0,0,0],"yaw_deg":0}));
    f.kernel.observe(&f.identity, &data, future)?;
    assert_eq!(
        seq.claim(
            &mut f.kernel,
            &f.identity,
            &f.renderer,
            0,
            WORLD,
            LITE_RIG_VERSION,
            at
        )
        .unwrap_err()
        .to_string(),
        "motion_start_pose_future"
    );
    let ready = seq.status(&mut f.kernel, &f.identity, &f.renderer, future)?;
    assert_eq!(ready["completed_prefix"], 0);
    assert_eq!(ready["status"], "awaiting_observation");
    let valid = seq.claim(
        &mut f.kernel,
        &f.identity,
        &f.renderer,
        0,
        WORLD,
        LITE_RIG_VERSION,
        future,
    )?;
    assert_eq!(valid["segment"]["status"], "authorized");
    Ok(())
}

#[test]
fn durable_gate_can_read_only_an_existing_compiled_child_before_grant() -> Result<()> {
    let mut f = Fixture::new();
    let mut sequence = f.compile(vec![named("nod", 200), named("wave", 1200)], 0)?;
    let first = sequence.segment_request_id(0)?.to_owned();
    assert_ne!(first, sequence.segment_request_id(1)?);
    assert_eq!(
        sequence.segment_request_id(2).unwrap_err().to_string(),
        "motion_sequence_segment_order"
    );
    assert!(sequence.segment_request_id(usize::MAX).is_err());
    assert_eq!(f.status(&mut sequence, 0)?["completed_prefix"], 0);
    f.observe(1, None, 1)?;
    assert_eq!(
        f.claim(&mut sequence, 0, 1)?["segment"]["request_id"],
        first
    );
    Ok(())
}
