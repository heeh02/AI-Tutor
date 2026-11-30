use anyhow::{Result, ensure};
use serde_json::{Value, json};

use crate::store::s;

const JS_SAFE_MAX: i64 = (1_i64 << 53) - 1;

fn check_namespace(namespace: &str) -> Result<()> {
    ensure!(
        matches!(namespace, "real" | "simulator"),
        "companion_namespace"
    );
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompanionIdentity {
    namespace: String,
    learner_id: String,
    learner_epoch: i64,
    session_id: String,
    generation: i64,
}

impl CompanionIdentity {
    /// The browser must send every part of the identity it captured when the action began.
    pub fn from_wire(value: &Value) -> Result<Self> {
        const FIELDS: [&str; 5] = [
            "namespace",
            "learner_id",
            "learner_epoch",
            "session_id",
            "generation",
        ];
        ensure!(
            value.as_object().is_some_and(|object| {
                object.len() == FIELDS.len() && FIELDS.iter().all(|key| object.contains_key(*key))
            }),
            "companion_identity_fields"
        );
        let namespace = s(value, "namespace");
        check_namespace(namespace)?;
        Self::from_parts(
            namespace,
            s(value, "learner_id"),
            s(value, "session_id"),
            &value["learner_epoch"],
            &value["generation"],
            JS_SAFE_MAX,
        )
    }

    pub fn from_session(namespace: &str, session: &Value, learner: &Value) -> Result<Self> {
        check_namespace(namespace)?;
        ensure!(
            session["namespace"] == namespace && learner["namespace"] == namespace,
            "companion_identity_namespace"
        );
        let learner_id = s(learner, "learner_id");
        ensure!(
            s(session, "learner_id") == learner_id,
            "companion_identity_owner"
        );
        Self::from_parts(
            namespace,
            learner_id,
            s(session, "session_id"),
            &learner["epoch"],
            &session["generation"],
            i64::MAX,
        )
    }

    fn from_parts(
        namespace: &str,
        learner_id: &str,
        session_id: &str,
        epoch: &Value,
        generation: &Value,
        max_counter: i64,
    ) -> Result<Self> {
        for (name, value) in [("learner", learner_id), ("session", session_id)] {
            ensure!(
                !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control),
                "companion_identity_{name}"
            );
        }
        let learner_epoch = epoch
            .as_i64()
            .filter(|epoch| (0..=max_counter).contains(epoch))
            .ok_or_else(|| anyhow::anyhow!("companion_learner_epoch"))?;
        let generation = generation
            .as_i64()
            .filter(|generation| (0..=max_counter).contains(generation))
            .ok_or_else(|| anyhow::anyhow!("companion_generation"))?;
        Ok(Self {
            namespace: namespace.into(),
            learner_id: learner_id.into(),
            learner_epoch,
            session_id: session_id.into(),
            generation,
        })
    }

    pub(crate) fn learner_id(&self) -> &str {
        &self.learner_id
    }

    pub(crate) fn namespace(&self) -> &str {
        &self.namespace
    }

    pub(crate) fn session_id(&self) -> &str {
        &self.session_id
    }

    pub(crate) fn belongs_to_session(&self, namespace: &str, session_id: &str) -> bool {
        self.namespace == namespace && self.session_id == session_id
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
            json!({"namespace":"real","session_id":"session-a","learner_id":"learner-a","generation":3}),
            json!({"namespace":"real","learner_id":"learner-a","epoch":2}),
        )
    }

    #[test]
    fn identity_is_derived_from_one_live_owner() {
        let (session, learner) = fixture();
        let identity = CompanionIdentity::from_session("real", &session, &learner).unwrap();
        assert_eq!(identity.as_value()["generation"], 3);
        assert!(identity.matches(&identity));
        assert!(CompanionIdentity::from_session("other", &session, &learner).is_err());
        assert_eq!(identity.learner_id(), "learner-a");
        assert!(identity.belongs_to_session("real", "session-a"));
        assert!(!identity.belongs_to_session("simulator", "session-a"));
        assert!(!identity.belongs_to_session("real", "session-b"));
        assert!(CompanionIdentity::from_session("simulator", &session, &learner).is_err());
        let mut other = learner.clone();
        other["namespace"] = json!("simulator");
        assert!(CompanionIdentity::from_session("real", &session, &other).is_err());
        let mut wrong = session.clone();
        wrong.as_object_mut().unwrap().remove("namespace");
        assert!(CompanionIdentity::from_session("real", &wrong, &learner).is_err());
        wrong = session.clone();
        wrong["learner_id"] = json!("learner-b");
        assert!(CompanionIdentity::from_session("real", &wrong, &learner).is_err());
        wrong = session.clone();
        wrong["generation"] = json!(-1);
        assert!(CompanionIdentity::from_session("real", &wrong, &learner).is_err());
    }

    #[test]
    fn wire_identity_requires_exactly_the_full_browser_representable_owner() {
        let (session, learner) = fixture();
        let live = CompanionIdentity::from_session("real", &session, &learner).unwrap();
        let wire = live.as_value();
        assert_eq!(CompanionIdentity::from_wire(&wire).unwrap(), live);
        for key in wire.as_object().unwrap().keys() {
            let mut missing = wire.clone();
            missing.as_object_mut().unwrap().remove(key);
            assert!(CompanionIdentity::from_wire(&missing).is_err(), "{key}");
        }
        for (key, value) in [
            ("epoch", json!(2)),
            ("namespace", json!("other")),
            ("learner_id", Value::Null),
            ("learner_id", json!("")),
            ("session_id", json!("x".repeat(129))),
            ("session_id", json!("s\na")),
            ("learner_epoch", json!(-1)),
            ("learner_epoch", json!(1.0)),
            ("learner_epoch", json!(JS_SAFE_MAX + 1)),
            ("generation", json!("3")),
            ("generation", json!(JS_SAFE_MAX + 1)),
        ] {
            let mut invalid = wire.clone();
            invalid[key] = value;
            assert!(CompanionIdentity::from_wire(&invalid).is_err(), "{key}");
        }
        let mut boundary = wire;
        boundary["learner_epoch"] = json!(JS_SAFE_MAX);
        boundary["generation"] = json!(0);
        assert_eq!(
            CompanionIdentity::from_wire(&boundary).unwrap().as_value(),
            boundary
        );
        let mut db_session = session;
        db_session["generation"] = json!(i64::MAX);
        assert!(CompanionIdentity::from_session("real", &db_session, &learner).is_ok());
    }
}
