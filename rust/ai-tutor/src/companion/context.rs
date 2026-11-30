use anyhow::{Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{CompanionIdentity, motion::LITE_RIG_VERSION};

const MAX_CONTEXT_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub struct CompanionContextSnapshot {
    id: String,
    identity: CompanionIdentity,
    task: String,
    value: Value,
}

impl CompanionContextSnapshot {
    pub fn new(identity: &CompanionIdentity, task: &str, mut value: Value) -> Result<Self> {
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
        // Borrow the bounded payload instead of cloning the full context into a second Value.
        #[derive(serde::Serialize)]
        struct Envelope<'a> {
            context: &'a Value,
            identity: Value,
            task: &'a str,
        }
        // A fixed-capacity writer rejects oversized contexts before hashing or copying
        // their world projection; this is a model request path, not a frame loop.
        let mut bytes = vec![0; MAX_CONTEXT_BYTES];
        let mut encode = |value: &Value| -> Result<usize> {
            let mut remaining = bytes.as_mut_slice();
            let envelope = Envelope {
                context: value,
                identity: identity.as_value(),
                task,
            };
            serde_json::to_writer(&mut remaining, &envelope)
                .map_err(|_| anyhow::anyhow!("companion_context_too_large"))?;
            Ok(MAX_CONTEXT_BYTES - remaining.len())
        };
        let mut used = encode(&value)?;
        if task == "motion_plan" {
            let world = &value["world"];
            ensure!(
                world["identity"] == identity.as_value(),
                "companion_context_world_identity"
            );
            ensure!(
                world["protocol_version"] == 1
                    && world["renderer"] == "lite"
                    && world["world_revision_scope"] == "planning_projection"
                    && world["rig_version"] == LITE_RIG_VERSION
                    && super::world::planning_revision(world)
                        .is_some_and(|revision| world["world_revision"] == revision),
                "companion_context_world_contract"
            );
            // Keep the full input bound above. The fixed model snapshot contains
            // the rig and mount but no continuously changing browser reports.
            // Both attempts on a fallback therefore see exactly this same payload.
            if super::world::clear_renderer_samples(&mut value["world"]) {
                used = encode(&value)?;
            }
        }
        Ok(Self {
            id: format!("ctx_{:x}", Sha256::digest(&bytes[..used])),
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn identity() -> CompanionIdentity {
        CompanionIdentity::from_session(
            "real",
            &json!({"namespace":"real","session_id":"s","learner_id":"l","generation":2}),
            &json!({"namespace":"real","learner_id":"l","epoch":1}),
        )
        .unwrap()
    }

    #[test]
    fn fallback_can_verify_the_exact_same_snapshot() {
        let world = super::super::world_snapshot(Some(&identity()), &json!({}), "lite");
        let first = CompanionContextSnapshot::new(
            &identity(),
            "motion_plan",
            json!({"world":world,"companion_preferences":[]}),
        )
        .unwrap();
        let second = CompanionContextSnapshot::new(
            &identity(),
            "motion_plan",
            json!({"world":world,"companion_preferences":[]}),
        )
        .unwrap();
        assert!(first.matches(&second));
        assert_eq!(first.id(), second.id());
        assert!(first.id().starts_with("ctx_"));
        let changed = CompanionContextSnapshot::new(
            &identity(),
            "motion_plan",
            json!({"world":world,"companion_preferences":[{"content":"wave"}]}),
        )
        .unwrap();
        assert!(!first.matches(&changed));
    }

    #[test]
    fn context_is_bounded_and_task_scoped() {
        assert!(CompanionContextSnapshot::new(&identity(), "unknown", json!({})).is_err());
        assert!(CompanionContextSnapshot::new(&identity(), "motion_plan", json!([])).is_err());
        let world = super::super::world_snapshot(Some(&identity()), &json!({}), "lite");
        let oversized = json!({"world":world, "text":"x".repeat(MAX_CONTEXT_BYTES)});
        let error =
            CompanionContextSnapshot::new(&identity(), "motion_plan", oversized).unwrap_err();
        assert_eq!(error.to_string(), "companion_context_too_large");
    }

    #[test]
    fn motion_world_requires_the_same_owner_and_a_known_planning_contract() {
        let world = super::super::world_snapshot(Some(&identity()), &json!({}), "lite");
        for (pointer, invalid) in [
            ("/identity/namespace", json!("simulator")),
            ("/identity/session_id", json!("other")),
            ("/identity/learner_epoch", json!(2)),
            ("/identity/generation", json!(3)),
            ("/world_revision", json!("world_")),
            (
                "/world_revision",
                json!(format!("world_{}", "0".repeat(64))),
            ),
            ("/perception/capture_running", json!(true)),
            ("/virtual/position", json!([1, 0, 0])),
            ("/world_revision_scope", json!("browser")),
            ("/renderer", json!("unknown")),
            ("/rig_version", Value::Null),
        ] {
            let mut invalid_world = world.clone();
            *invalid_world.pointer_mut(pointer).unwrap() = invalid;
            assert!(
                CompanionContextSnapshot::new(
                    &identity(),
                    "motion_plan",
                    json!({"world":invalid_world})
                )
                .is_err(),
                "{pointer}"
            );
        }
    }

    #[test]
    fn execution_runtime_is_local_and_does_not_change_the_model_snapshot() {
        let mut world = super::super::world_snapshot(Some(&identity()), &json!({}), "lite");
        let revision = world["world_revision"].clone();
        let first =
            CompanionContextSnapshot::new(&identity(), "motion_plan", json!({"world":world}))
                .unwrap();
        world["execution_runtime"]["diagnostics"] =
            json!({"events":[{"code":"motion_start_pose_stale","request_tag":"opaque"}]});
        world["execution_runtime"]["recovery"] = json!({"next_action":"new_intent"});
        let second =
            CompanionContextSnapshot::new(&identity(), "motion_plan", json!({"world":world}))
                .unwrap();
        assert!(first.matches(&second));
        assert_eq!(world["world_revision"], revision);
        assert!(second.value()["world"].get("execution_runtime").is_none());
        // Excluding diagnostics must not exclude any ordinary planning fact.
        world["perception"]["capture_running"] = json!(true);
        assert!(
            CompanionContextSnapshot::new(&identity(), "motion_plan", json!({"world":world}))
                .is_err()
        );
    }
}
