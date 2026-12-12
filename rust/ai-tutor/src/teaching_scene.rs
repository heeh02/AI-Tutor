//! A local teaching reply may propose a virtual task for its own accepted input.
//! The renderer separately records the user's decision before submitting that task.
use super::*;
use crate::companion::{
    ACTIVITY_SCENE_INTENT_VERSION, ActivitySceneCreate, SCENE_PROPOSAL_VERSION, SCENE_TASK_VERSION,
};
use crate::store::AnswerIdentity;

const VALIDITY: Duration = Duration::from_secs(60);
const REBIND_WAIT: Duration = Duration::from_millis(2400);

#[derive(Clone)]
pub(super) struct Offer {
    request_id: String,
    binding: Value,
    issued_ms: i64,
    deadline: Instant,
    published: Option<(Value, ActivitySceneCreate)>,
    decision: Option<bool>,
}

impl Workstation {
    fn teaching_binding(&self, identity: &Value, activity: &str, fresh: bool) -> Option<Value> {
        let c1 = self.motion_execution.lock().unwrap();
        self.motion_scenes.lock().unwrap().teaching_red_block(
            identity,
            activity,
            &c1,
            fresh.then(Instant::now),
        )
    }

    /// The explicit UI action observes its old generation before submitting the
    /// ordinary turn. Only that action waits for a new generation to register.
    pub(super) fn prepared_teaching_scene(&self, id: &AnswerIdentity, text: &str) -> bool {
        if !matches!(
            text,
            "Please walk up to the red block, face it, and wave. Then ask me which object you faced."
                | "请小宇走到红积木前，面向它挥手，再让我说说它朝向哪件物体。"
        ) || !self.delivery_mode.segments()
            || !self.provider.supports_teaching_scene()
        {
            return false;
        }
        let identity = json!({"namespace":id.namespace,"learner_id":id.learner_id,"session_id":id.session_id,
            "learner_epoch":id.learner_epoch,"generation":id.generation});
        self.teaching_binding(&identity, &id.activity_id, true)
            .is_some()
    }

    pub(super) async fn bind_teaching_scene(
        &self,
        request: &mut Value,
        cancel: &mut watch::Receiver<bool>,
    ) {
        if request["_scene_submission"].is_null() || !self.provider.supports_teaching_scene() {
            return;
        }
        let ctx = &request["context"];
        let identity = json!({"namespace":ctx["namespace"],"learner_id":request["learner_id"],
            "session_id":request["session_id"],"learner_epoch":ctx["learner_epoch"],"generation":request["generation"]});
        let activity = s(ctx, "activity_id");
        let expires = tokio::time::Instant::now() + REBIND_WAIT;
        loop {
            if *cancel.borrow() || tokio::time::Instant::now() >= expires {
                return;
            }
            if let Ok(_control) = self.control.try_lock()
                && !*cancel.borrow()
                && let Some(binding) = self.teaching_binding(&identity, activity, true)
            {
                let now = Instant::now();
                let issued_ms = chrono::Utc::now().timestamp_millis();
                let offer = Offer {
                    request_id: s(request, "request_id").into(),
                    binding: binding.clone(),
                    issued_ms,
                    deadline: now + VALIDITY,
                    published: None,
                    decision: None,
                };
                *self.scene_teaching.lock().unwrap() = Some(offer);
                request["_scene_opportunity"] = json!({"binding":binding});
                return;
            }
            tokio::select! {
                _ = cancel.changed() => return,
                _ = tokio::time::sleep_until(expires.min(tokio::time::Instant::now() + Duration::from_millis(25))) => {}
            }
        }
    }

    pub(super) fn remember_teaching_scene(&self, request: &Value, skill: &str) {
        let binding = &request["_scene_opportunity"]["binding"];
        let source = &request["_scene_submission"];
        let intent = json!({"schema_version":ACTIVITY_SCENE_INTENT_VERSION,"opportunity_id":request["request_id"],
            "source":source,"expected_target":binding["expected_target"],"proposal":{"schema_version":SCENE_PROPOSAL_VERSION,
                "skill":skill,"target":{"entity_id":"red-block"},"budget":{"max_steps":64,"max_replans":4,"timeout_ms":60000}}});
        let wire = json!({"protocol_version":SCENE_TASK_VERSION,"expected_identity":binding["identity"],
            "renderer":binding["renderer"],"backend":binding["backend"],"scope":{"activity_id":binding["activity_id"]},
            "activity_intent":intent});
        let Ok(typed) = ActivitySceneCreate::from_wire(&wire) else {
            return;
        };
        if self.verify_scene_activity_source(&typed).is_err()
            || self
                .teaching_binding(&binding["identity"], s(binding, "activity_id"), false)
                .as_ref()
                != Some(binding)
        {
            return;
        }
        let mut slot = self.scene_teaching.lock().unwrap();
        let Some(offer) = slot.as_mut() else {
            return;
        };
        if offer.request_id != s(request, "request_id")
            || offer.binding != *binding
            || offer.deadline <= Instant::now()
            || offer.published.is_some()
        {
            return;
        }
        let projection = json!({"schema_version":"companion_teaching_scene_projection_v1",
            "identity":binding["identity"],"activity_id":binding["activity_id"],"scene_instance_id":binding["scene_instance_id"],
            "layout_revision":binding["layout_revision"],"issued_at_ms":offer.issued_ms,
            "expires_at_ms":offer.issued_ms + VALIDITY.as_millis() as i64,"activity_intent":intent});
        offer.published = Some((projection, typed));
    }

    pub(super) fn current_teaching_scene_offer(&self, session: &Value) -> Value {
        let Some(offer) = self.scene_teaching.lock().unwrap().clone() else {
            return Value::Null;
        };
        let Some((projection, typed)) = offer.published else {
            return Value::Null;
        };
        let identity = &offer.binding["identity"];
        if offer.deadline <= Instant::now()
            || offer.decision == Some(false)
            || session["status"] == "finished"
            || session["generation"] != identity["generation"]
            || session["session_id"] != identity["session_id"]
            || session["namespace"] != identity["namespace"]
            || session["learner_id"] != identity["learner_id"]
            || session["activity_id"] != offer.binding["activity_id"]
            || self.audio.status()["recording"] == true
            || self
                .teaching_binding(identity, &typed.owner.activity_id, false)
                .as_ref()
                != Some(&offer.binding)
            || self.verify_scene_activity_source(&typed).is_err()
        {
            return Value::Null;
        }
        projection
    }

    pub(super) async fn decide_teaching_scene(&self, data: &Value) -> Result<Value> {
        ensure!(
            data.as_object()
                .is_some_and(|o| o.len() == 2 && o.contains_key("offer")),
            "scene_decision_fields"
        );
        let accepted = match data["decision"].as_str() {
            Some("accepted") => true,
            Some("rejected") => false,
            _ => bail!("scene_decision_invalid"),
        };
        let _control = self.control.lock().await;
        let (identity, activity) = self.companion_motion_scope()?;
        let binding = self.teaching_binding(&identity.as_value(), &activity, false);
        ensure!(
            self.audio.status()["recording"] != true,
            "motion_recording_active"
        );
        let mut slot = self.scene_teaching.lock().unwrap();
        let offer = slot
            .as_mut()
            .ok_or_else(|| anyhow!("scene_offer_unavailable"))?;
        let (projection, typed) = offer
            .published
            .as_ref()
            .ok_or_else(|| anyhow!("scene_offer_unavailable"))?;
        ensure!(
            offer.deadline > Instant::now()
                && binding.as_ref() == Some(&offer.binding)
                && *projection == data["offer"],
            "scene_offer_unavailable"
        );
        self.verify_scene_activity_source(typed)?;
        ensure!(
            offer.decision.is_none_or(|prior| prior == accepted),
            "scene_decision_conflict"
        );
        offer.decision = Some(accepted);
        Ok(json!({"decision":data["decision"],"opportunity_id":offer.request_id}))
    }

    /// Called under control, C1 and scene locks, immediately before a first create.
    pub(super) fn require_accepted_teaching_scene(
        &self,
        request: &ActivitySceneCreate,
        binding: Option<&Value>,
        now: Instant,
    ) -> Result<()> {
        let slot = self.scene_teaching.lock().unwrap();
        let offer = slot
            .as_ref()
            .ok_or_else(|| anyhow!("scene_offer_unavailable"))?;
        ensure!(
            offer.deadline > now
                && binding == Some(&offer.binding)
                && offer
                    .published
                    .as_ref()
                    .is_some_and(|(_, original)| original == request),
            "scene_offer_unavailable"
        );
        ensure!(offer.decision == Some(true), "scene_offer_not_accepted");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn teaching_scene_first_create_needs_the_exact_accepted_unexpired_offer() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let mut app = Workstation::new(directory.path().into(), "test".into())?;
        let station = Arc::get_mut(&mut app).unwrap();
        let provider = Arc::get_mut(&mut station.provider).unwrap();
        let _teacher = provider.scripted_omni_for_workstation(true);
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/teaching_scene_proposal_v1.json"
        ))?;
        let mut envelope = fixture["owner"].clone();
        envelope["activity_intent"] = json!({"schema_version":ACTIVITY_SCENE_INTENT_VERSION,"opportunity_id":"teach-1",
            "source":{"client_submission_id":"input-1","original_generation":2},
            "expected_target":{"entity_id":"red-block","revision":1},
            "proposal":{"schema_version":SCENE_PROPOSAL_VERSION,"skill":"approach_face","target":{"entity_id":"red-block"},
                "budget":{"max_steps":16,"max_replans":2,"timeout_ms":20000}}});
        let original = ActivitySceneCreate::from_wire(&envelope)?;
        let binding = json!({"scene_instance_id":"room-1","layout_revision":1});
        let before = Instant::now();
        let deadline = before + VALIDITY;
        let can_create = |wire: &Value, world: &Value, at| -> Result<()> {
            station.require_accepted_teaching_scene(
                &ActivitySceneCreate::from_wire(wire)?,
                Some(world),
                at,
            )
        };
        assert!(can_create(&envelope, &binding, before).is_err());
        *station.scene_teaching.lock().unwrap() = Some(Offer {
            request_id: "teach-1".into(),
            binding: binding.clone(),
            issued_ms: 0,
            deadline,
            published: Some((Value::Null, original)),
            decision: None,
        });
        assert_eq!(
            can_create(&envelope, &binding, before)
                .unwrap_err()
                .to_string(),
            "scene_offer_not_accepted"
        );
        station
            .scene_teaching
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .decision = Some(false);
        assert!(can_create(&envelope, &binding, before).is_err());
        station
            .scene_teaching
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .decision = Some(true);
        can_create(&envelope, &binding, before)?;
        assert!(can_create(&envelope, &binding, deadline).is_err());
        assert!(
            can_create(
                &envelope,
                &json!({"scene_instance_id":"room-2","layout_revision":1}),
                before
            )
            .is_err()
        );
        for (path, changed) in [
            (
                "/activity_intent/proposal/skill",
                json!("approach_face_wave"),
            ),
            (
                "/activity_intent/source/client_submission_id",
                json!("other-input"),
            ),
            ("/activity_intent/expected_target/revision", json!(2)),
            ("/activity_intent/proposal/budget/max_steps", json!(64)),
            ("/renderer/renderer_instance_id", json!("other-tab")),
        ] {
            let mut wrong = envelope.clone();
            *wrong.pointer_mut(path).unwrap() = changed;
            assert!(can_create(&wrong, &binding, before).is_err());
        }
        station.invalidate_companion_execution_with_scene(
            &station.motion_execution,
            &station.motion_scenes,
            "preempted",
        );
        assert!(can_create(&envelope, &binding, before).is_err());
        app.close().await;
        Ok(())
    }
}
