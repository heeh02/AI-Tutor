// Called from both the Workstation libtest and the isolated real companion module harness.
use crate::companion::{
    CompanionIdentity, ExecutionRig, RendererBinding, ReportedJointPose, StartPoseSnapshot,
    validate_arm_start,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub fn check() -> Result<()> {
    use crate::companion::{SceneSnapshot, SceneTaskIntent, SceneTaskKernel};

    let cases: Value = serde_json::from_str(include_str!("../../../../tests/fixtures/motion/clock_cases.json"))?;
    let f: Value = serde_json::from_str(include_str!("../../../../tests/fixtures/motion/c1_v12_golden.json"))?;
    let owner = CompanionIdentity::from_wire(&f["identity"])?;
    let profile = &f["profiles"]["v2"];
    let rig = ExecutionRig::from_wire(profile["contract"].as_str().unwrap(), &profile["rig"])?;
    let binding = RendererBinding::from_wire(&json!({
        "renderer_instance_id":"clock-peer","execution_epoch":1,"rig_version":"upper_limb_v1"
    }))?;
    let original = Instant::now() + Duration::from_secs(1);
    let pose = StartPoseSnapshot::new(
        &owner,
        &binding,
        1,
        ReportedJointPose::from_wire(&f["measured_pose"])?,
        original,
    )?;
    let offset = |start: Instant, ns: i64| {
        let difference = Duration::from_nanos(ns.unsigned_abs());
        if ns < 0 {
            start - difference
        } else {
            start + difference
        }
    };
    assert_eq!(cases["version"], "pro_a13_clock_cases_v1");
    assert_eq!(cases["pose"].as_array().unwrap().len(), 5);
    for case in cases["pose"].as_array().unwrap() {
        let age = case["age_ns"].as_i64().unwrap();
        let at = offset(original, age);
        // A platform that rounds our stimulus to zero has not exercised a 1 ns case.
        assert_eq!(
            at.max(original).duration_since(at.min(original)).as_nanos(),
            u128::from(age.unsigned_abs()),
            "unrepresentable clock fixture {}",
            case["id"]
        );
        let result = validate_arm_start(&f["arm_plan"], &owner, &binding, &rig, 11, &pose, at);
        match case["error"].as_str() {
            Some(code) => assert_eq!(result.unwrap_err().to_string(), code, "{}", case["id"]),
            None => assert_eq!(result?.sample_age_ms, age as u64 / 1_000_000),
        }
    }
    let scenes: Value = serde_json::from_str(include_str!("../../../../tests/fixtures/scene/s1_scenes_v1.json"))?;
    let task = SceneTaskIntent::from_wire(&scenes["task"])?;
    assert_eq!(cases["scene_step"].as_array().unwrap().len(), 3);
    for case in cases["scene_step"].as_array().unwrap() {
        let mut kernel = SceneTaskKernel::default();
        kernel.bind(&task.owner, None, original)?;
        kernel.create(&task.owner, &task, original)?;
        kernel.observe(
            &task.owner,
            SceneSnapshot::from_wire(&scenes["scenes"]["clear"])?,
            original,
        )?;
        let granted = kernel.claim(&task.owner, &task.task_id, original)?;
        let lease = granted["step"]["lease_remaining_ms"].as_u64().unwrap();
        let expires = original + Duration::from_millis(lease);
        let at = offset(expires, case["from_deadline_ns"].as_i64().unwrap());
        let status = kernel.status(&task.owner, &task.task_id, at)?;
        assert_eq!(status["status"], case["status"], "{}", case["id"]);
        assert_eq!(status["steps_issued"], 1);
        assert_eq!(status["completed_prefix"], json!([]));
        if status["status"] == "unknown" {
            assert_eq!(status["reason"], "scene_step_lease_expired");
            assert_eq!(
                status["unconfirmed_step"]["step_id"],
                granted["step"]["step_id"]
            );
        } else {
            // Truncation of the public remaining_ms does not change the absolute deadline.
            assert_eq!(status["step"]["lease_remaining_ms"], 0);
            assert_eq!(status["step"]["step_id"], granted["step"]["step_id"]);
        }
    }
    Ok(())
}
