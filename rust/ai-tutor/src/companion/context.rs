use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::CompanionIdentity;

const MAX_CONTEXT_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub struct CompanionContextSnapshot {
    id: String,
    identity: CompanionIdentity,
    task: String,
    value: Value,
}

impl CompanionContextSnapshot {
    pub fn new(identity: &CompanionIdentity, task: &str, value: Value) -> Result<Self> {
        ensure!(
            [
                "tutor_turn",
                "motion_plan",
                "memory_consolidation",
                "vision_description"
            ]
            .contains(&task),
            "companion_context_task"
        );
        ensure!(value.is_object(), "companion_context_object");
        let envelope = json!({"identity":identity.as_value(),"task":task,"context":value});
        let bytes = serde_json::to_vec(&envelope)?;
        ensure!(
            bytes.len() <= MAX_CONTEXT_BYTES,
            "companion_context_too_large"
        );
        Ok(Self {
            id: format!("ctx_{}", hex_digest(&bytes)),
            identity: identity.clone(),
            task: task.into(),
            value,
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn identity(&self) -> &CompanionIdentity {
        &self.identity
    }

    pub fn task(&self) -> &str {
        &self.task
    }

    pub fn value(&self) -> &Value {
        &self.value
    }

    pub fn matches(&self, other: &Self) -> bool {
        self.id == other.id && self.identity == other.identity && self.task == other.task
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> CompanionIdentity {
        CompanionIdentity::from_session(
            "real",
            &json!({"session_id":"s","learner_id":"l","generation":2}),
            &json!({"learner_id":"l","epoch":1}),
        )
        .unwrap()
    }

    #[test]
    fn fallback_can_verify_the_exact_same_snapshot() {
        let first = CompanionContextSnapshot::new(
            &identity(),
            "motion_plan",
            json!({"world":{"target":"left"},"preferences":[]}),
        )
        .unwrap();
        let second = CompanionContextSnapshot::new(
            &identity(),
            "motion_plan",
            json!({"world":{"target":"left"},"preferences":[]}),
        )
        .unwrap();
        assert!(first.matches(&second));
        assert_eq!(first.id(), second.id());
        assert!(first.id().starts_with("ctx_"));
        let changed = CompanionContextSnapshot::new(
            &identity(),
            "motion_plan",
            json!({"world":{"target":"right"},"preferences":[]}),
        )
        .unwrap();
        assert!(!first.matches(&changed));
    }

    #[test]
    fn context_is_bounded_and_task_scoped() {
        assert!(CompanionContextSnapshot::new(&identity(), "unknown", json!({})).is_err());
        assert!(CompanionContextSnapshot::new(&identity(), "motion_plan", json!([])).is_err());
        let oversized = json!({"text":"x".repeat(MAX_CONTEXT_BYTES)});
        assert!(CompanionContextSnapshot::new(&identity(), "motion_plan", oversized).is_err());
    }
}
