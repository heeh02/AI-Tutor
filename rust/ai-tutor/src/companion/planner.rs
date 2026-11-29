use anyhow::{Result, ensure};

use super::{CompanionContextSnapshot, MotionCapability, MotionPlan, ValidatedMotionPlan};

const MAX_MOTION_RESPONSE_BYTES: usize = 64 * 1024;

pub fn motion_system_prompt() -> &'static str {
    "You plan a short movement for AI Tutor's virtual robot. You do not control a physical device, camera, file, process, or code execution. Return exactly one JSON object with no markdown. Required fields: protocol_version=1, plan_id equal to the request ID supplied by the host, duration_ms between 100 and 10000, root_motion, and either action or keyframes. Named actions are rest, wave, nod, listen, think. root_motion must be {\"kind\":\"stay\"}; navigation is not available in this task. A keyframe is {\"at_ms\":number,\"joints\":{joint:{axis:degrees}}}. Use at most 16 nonempty keyframes with strictly increasing times and 48 joint targets. Limit the speed between successive targets for each joint axis to 120 degrees per second. Whitelist: spine pitch/yaw/roll; neck pitch/yaw; shoulder_left/right lift/swing/twist; elbow_left/right bend; wrist_left/right pitch/yaw; hip_left/right pitch/roll; knee_left/right bend; ankle_left/right pitch; hand_left/right curl. Keep movements gentle, brief and suitable for a child companion. Unmentioned joints remain under the host controller. Never add fields or instructions."
}

pub fn motion_user_prompt(
    snapshot: &CompanionContextSnapshot,
    request_id: &str,
    instruction: &str,
) -> String {
    serde_json::to_string(&serde_json::json!({
        "task":"motion_plan",
        "request_id":request_id,
        "context_snapshot_id":snapshot.id(),
        "identity":snapshot.identity().as_value(),
        "context":snapshot.value(),
        "instruction":instruction,
    }))
    .expect("motion prompt values are serializable")
}

pub fn parse_motion_response(
    content: &str,
    request_id: &str,
    snapshot: &CompanionContextSnapshot,
) -> Result<ValidatedMotionPlan> {
    ensure!(snapshot.task() == "motion_plan", "motion_context_task");
    ensure!(
        content.len() <= MAX_MOTION_RESPONSE_BYTES,
        "motion_response_too_large"
    );
    let plan: MotionPlan = serde_json::from_str(content.trim())
        .map_err(|_| anyhow::anyhow!("motion_response_json"))?;
    ensure!(
        plan.belongs_to(request_id),
        "motion_response_request_mismatch"
    );
    plan.validate(MotionCapability::Keyframes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companion::CompanionIdentity;
    use serde_json::json;

    fn snapshot() -> CompanionContextSnapshot {
        let identity = CompanionIdentity::from_session(
            "real",
            &json!({"namespace":"real","session_id":"s","learner_id":"l","generation":1}),
            &json!({"namespace":"real","learner_id":"l","epoch":0}),
        )
        .unwrap();
        let world = crate::companion::world_snapshot(Some(&identity), &json!({}), "lite");
        CompanionContextSnapshot::new(
            &identity,
            "motion_plan",
            json!({"world":world,"companion_preferences":[]}),
        )
        .unwrap()
    }

    #[test]
    fn response_must_be_strict_json_bound_to_the_request_and_snapshot_task() {
        let valid = json!({"protocol_version":1,"plan_id":"request-a","duration_ms":1200,
            "action":"wave","root_motion":{"kind":"stay"},"keyframes":[]})
        .to_string();
        assert!(parse_motion_response(&valid, "request-a", &snapshot()).is_ok());
        assert!(parse_motion_response(&valid, "request-b", &snapshot()).is_err());
        assert!(
            parse_motion_response(&format!("```json\n{valid}\n```"), "request-a", &snapshot())
                .is_err()
        );
        let oversized = format!("{}{valid}", " ".repeat(MAX_MOTION_RESPONSE_BYTES));
        assert_eq!(
            parse_motion_response(&oversized, "request-a", &snapshot())
                .unwrap_err()
                .to_string(),
            "motion_response_too_large"
        );
        let prompt = motion_user_prompt(&snapshot(), "request-a", "向孩子挥手");
        assert!(prompt.contains("request-a"));
        assert!(prompt.contains(snapshot().id()));
        assert!(motion_system_prompt().contains("do not control a physical device"));
    }
}
