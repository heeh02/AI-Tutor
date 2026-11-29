use anyhow::{Result, ensure};
use serde_json::{Value, json};

use crate::store::s;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompanionIdentity {
    namespace: String,
    learner_id: String,
    learner_epoch: i64,
    session_id: String,
    generation: i64,
}

impl CompanionIdentity {
    pub fn from_session(namespace: &str, session: &Value, learner: &Value) -> Result<Self> {
        ensure!(
            ["real", "simulator"].contains(&namespace),
            "companion_namespace"
        );
        let learner_id = s(learner, "learner_id");
        let session_id = s(session, "session_id");
        ensure!(
            s(session, "learner_id") == learner_id,
            "companion_identity_owner"
        );
        for (name, value) in [("learner", learner_id), ("session", session_id)] {
            ensure!(
                !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control),
                "companion_identity_{name}"
            );
        }
        let learner_epoch = learner["epoch"]
            .as_i64()
            .filter(|epoch| *epoch >= 0)
            .ok_or_else(|| anyhow::anyhow!("companion_learner_epoch"))?;
        let generation = session["generation"]
            .as_i64()
            .filter(|generation| *generation >= 0)
            .ok_or_else(|| anyhow::anyhow!("companion_generation"))?;
        Ok(Self {
            namespace: namespace.into(),
            learner_id: learner_id.into(),
            learner_epoch,
            session_id: session_id.into(),
            generation,
        })
    }

    pub fn matches(&self, other: &Self) -> bool {
        self == other
    }

    pub fn as_value(&self) -> Value {
        json!({
            "namespace":self.namespace,
            "learner_id":self.learner_id,
            "learner_epoch":self.learner_epoch,
            "session_id":self.session_id,
            "generation":self.generation,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Value, Value) {
        (
            json!({"session_id":"session-a","learner_id":"learner-a","generation":3}),
            json!({"learner_id":"learner-a","epoch":2}),
        )
    }

    #[test]
    fn identity_is_derived_from_one_live_owner() {
        let (session, learner) = fixture();
        let identity = CompanionIdentity::from_session("real", &session, &learner).unwrap();
        assert_eq!(identity.as_value()["generation"], 3);
        assert!(identity.matches(&identity));
        assert!(CompanionIdentity::from_session("other", &session, &learner).is_err());
        let mut wrong = session.clone();
        wrong["learner_id"] = json!("learner-b");
        assert!(CompanionIdentity::from_session("real", &wrong, &learner).is_err());
        wrong = session.clone();
        wrong["generation"] = json!(-1);
        assert!(CompanionIdentity::from_session("real", &wrong, &learner).is_err());
    }
}
