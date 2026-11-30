//! Read-only projection of existing SceneRuntime responses and their observations.
use crate::scene_workflow::{counter, id, TaskRef};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Queued,
    Running,
    Completed,
    Blocked,
    Cancelled,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneEvidence {
    pub outcome: Outcome,
    pub reason: Option<String>,
    pub steps: usize,
    pub replans: u64,
    pub observation_revision: Option<u64>,
    pub arrived: bool,
    pub facing: bool,
    pub waved: bool,
    pub remaining_lease_ms: u64,
}

/// Admission for the next action. A running step is still owned by B and a read of it
/// must never set the element's stop attribute. A confirmed uncertain terminal holds the
/// original lease. An unreachable original owner gets one bounded guard per task.
#[derive(Default)]
pub struct SceneHold {
    until: f64,
    guarded: bool,
    confirmed: bool,
}

impl SceneHold {
    pub fn observe(&mut self, outcome: Outcome, remaining: u64, now: f64) {
        self.guarded = !matches!(outcome, Outcome::Running | Outcome::Queued);
        let until = if outcome == Outcome::Unknown && remaining > 0 {
            now + remaining as f64 + 2.0
        } else {
            0.0
        };
        self.until = if self.confirmed {
            self.until.min(until)
        } else {
            until
        };
        self.confirmed = outcome == Outcome::Unknown && remaining > 0;
    }

    pub fn unavailable(&mut self, now: f64) {
        if !self.guarded {
            self.until = self.until.max(now + 5002.0);
            self.guarded = true;
        }
    }

    pub fn waiting(&self, now: f64) -> bool {
        now < self.until
    }
}

fn observation(fact: &Value) -> Option<(u64, u64, u64)> {
    Some((
        counter(&fact["observation_seq"]).filter(|v| *v > 0)?,
        counter(&fact["tick"])?,
        counter(&fact["layout_revision"]).filter(|v| *v > 0)?,
    ))
}

impl SceneEvidence {
    /// The caller identifies the source as B's accepted HTTP response or an explicit HTTP
    /// read of the original task. DOM text, snapshots and the model do not enter this path.
    pub fn parse(view: &Value, reader: &TaskRef) -> Option<Self> {
        let identity = &reader.owner["expected_identity"];
        let activity = reader.owner["scope"]["activity_id"].as_str()?;
        if TaskRef::from_view(view, identity, activity)? != *reader {
            return None;
        }
        let mut outcome = match view["status"].as_str()? {
            "queued" => Outcome::Queued,
            "awaiting_result" => Outcome::Running,
            "completed" => Outcome::Completed,
            "blocked" => Outcome::Blocked,
            "cancelled" => Outcome::Cancelled,
            "unknown" => Outcome::Unknown,
            _ => return None,
        };
        // A cancelled tombstone can exist before create. It attests to no demonstration.
        let goal = &view["goal"];
        if !(goal.is_null() && outcome == Outcome::Cancelled)
            && (id(&goal["target_entity_id"]).is_none() || !goal["wave"].is_boolean())
        {
            return None;
        }
        let prefix = view["completed_prefix"]
            .as_array()
            .filter(|p| p.len() <= 64)?;
        let replans = counter(&view["replans"]).filter(|n| *n <= 4)?;
        let issued = counter(&view["steps_issued"]).filter(|n| *n <= 64)?;
        if issued < prefix.len() as u64 {
            return None;
        }
        let mut steps = HashSet::new();
        let mut last_observation = None;
        let mut waved = false;
        for fact in prefix {
            let sample = observation(fact)?;
            if !steps.insert(id(&fact["step_id"])?)
                || last_observation.is_some_and(|(seq, tick, layout)| {
                    sample.0 < seq || sample.1 < tick || sample.2 < layout
                })
            {
                return None;
            }
            last_observation = Some(sample);
            match (fact["kind"].as_str()?, fact["source"].as_str()?) {
                ("approach_entity" | "face_entity", "accepted_scene_observation") if !waved => {}
                ("wave", "c1_renderer_completed")
                    if !waved
                        && id(&fact["c1_execution_id"]).is_some()
                        && counter(&fact["c1_receipt_seq"]).is_some_and(|seq| seq > 0) =>
                {
                    waved = true;
                }
                _ => return None,
            }
        }
        let effects = &view["verified_effects"];
        let (revision, arrived, facing) = if effects.is_null() {
            (None, false, false)
        } else {
            let sample = observation(effects)?;
            if effects["source"] != "accepted_scene_observation"
                || last_observation.is_some_and(|(seq, tick, layout)| {
                    sample.0 < seq || sample.1 < tick || sample.2 < layout
                })
            {
                return None;
            }
            (
                Some(sample.2),
                effects["arrived"].as_bool()?,
                effects["facing"].as_bool()?,
            )
        };
        if (waved && goal["wave"] != true)
            || (outcome == Outcome::Completed && (!arrived || !facing || goal["wave"] != waved))
        {
            return None;
        }
        let uncertainty = view.get("unconfirmed_step")?;
        let remaining_lease_ms = if !uncertainty.is_null() {
            if !matches!(outcome, Outcome::Unknown | Outcome::Cancelled)
                || uncertainty["status"] != "unknown"
                || id(&uncertainty["step_id"]).is_none()
                || !matches!(
                    uncertainty["kind"].as_str(),
                    Some("wave" | "approach_entity" | "face_entity")
                )
            {
                return None;
            }
            outcome = Outcome::Unknown;
            counter(&uncertainty["lease_remaining_ms"]).filter(|lease| *lease <= 5000)?
        } else if outcome == Outcome::Running {
            if id(&view["step"]["step_id"]).is_none() {
                return None;
            }
            counter(&view["step"]["lease_remaining_ms"]).filter(|lease| *lease <= 5000)?
        } else {
            0
        };
        Some(Self {
            outcome,
            reason: view["reason"].as_str().map(str::to_owned),
            steps: prefix.len(),
            replans,
            observation_revision: revision,
            arrived,
            facing,
            waved,
            remaining_lease_ms,
        })
    }

    pub fn message(&self, english: bool) -> &'static str {
        let (zh,en) = match (self.outcome, self.reason.as_deref()) {
            (Outcome::Queued,_) => ("服务已登记这次演示，正在等待下一步。", "The service has registered this demonstration. Its next step is pending."),
            (Outcome::Running,_) => ("服务已授权本步，仍在等动作结果。", "The service authorized this step and is waiting for its result."),
            (Outcome::Completed,_) => ("服务已确认小宇完成了这次演示。", "The service confirmed that Xiao Yu completed this demonstration."),
            (Outcome::Blocked,Some("scene_target_missing")) => ("布局中的目标已找不到。可以换一个布局或返回活动。", "The target is missing from this layout. Choose another layout or return to the activity."),
            (Outcome::Blocked,Some("scene_path_blocked")) => ("当前布局的路被挡住了。可以换一个布局或返回活动。", "The route is blocked. Choose another layout or return to the activity."),
            (Outcome::Blocked,_) => ("这次演示无法继续。可以调整布局或返回活动。", "This demonstration cannot continue. Choose another layout or return to the activity."),
            (Outcome::Unknown,Some("scene_dependencies_changed")) => ("布局或目标已变，原动作最后一步的结果待核对。", "The target or layout changed. The last step of the original action is unconfirmed."),
            (Outcome::Unknown,_) => ("最后一步的结果仍待核对。", "The result of the last step is still unconfirmed."),
            (Outcome::Cancelled,_) => ("服务已确认这次动作停止。", "The service confirmed that the action stopped."),
        };
        if english {
            en
        } else {
            zh
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn sample() -> (TaskRef, Value) {
        let owner = crate::scene_workflow::tests::owner();
        let ticket = TaskRef::from_parts(
            &owner,
            &json!("task-17"),
            &owner["expected_identity"],
            "act-1",
        )
        .unwrap();
        let view = json!({"identity":owner["expected_identity"],"scope":owner["scope"],"backend":owner["backend"],"renderer":owner["renderer"],
            "task_id":"task-17","protocol_version":owner["protocol_version"],"virtual_only":true,"actuator_execution":false,
            "status":"completed","reason":null,"goal":{"target_entity_id":"red-block","wave":true},"steps_issued":2,"replans":0,
            "completed_prefix":[{"step_id":"one","kind":"approach_entity","source":"accepted_scene_observation","observation_seq":4,"tick":7,"layout_revision":1},
                {"step_id":"two","kind":"wave","source":"c1_renderer_completed","observation_seq":6,"tick":7,"layout_revision":1,
                "c1_execution_id":"execution-2","c1_receipt_seq":2}],
            "verified_effects":{"source":"accepted_scene_observation","arrived":true,"facing":true,"observation_seq":6,"tick":7,"layout_revision":1},
            "unconfirmed_step":null});
        (ticket, view)
    }
    #[test]
    fn reading_a_running_step_never_stops_it_and_unknown_queries_do_not_renew_a_lease() {
        let mut hold = SceneHold::default();
        hold.observe(Outcome::Running, 4000, 50.0);
        assert!(!hold.waiting(60.0));
        hold.unavailable(100.0);
        hold.unavailable(2000.0);
        assert!(hold.waiting(5100.0));
        assert!(!hold.waiting(5103.0));
        hold.observe(Outcome::Unknown, 500, 6000.0);
        hold.unavailable(6200.0);
        hold.observe(Outcome::Unknown, 500, 6300.0);
        assert!(hold.waiting(6499.0));
        assert!(!hold.waiting(6503.0));
        hold.observe(Outcome::Cancelled, 0, 6200.0);
        assert!(!hold.waiting(6200.0));
    }

    #[test]
    fn completed_demonstration_requires_the_original_owner_and_accepted_observations() {
        let (ticket, view) = sample();
        let evidence = SceneEvidence::parse(&view, &ticket).unwrap();
        assert_eq!(evidence.outcome, Outcome::Completed);
        assert!(evidence.arrived && evidence.facing && evidence.waved);
        for (path, value) in [
            ("/scope/activity_id", json!("different")),
            ("/identity/generation", json!(5)),
            ("/task_id", json!("other")),
            ("/renderer/renderer_instance_id", json!("retired")),
            ("/backend/instance_id", json!("other-room")),
            ("/completed_prefix/1/source", json!("local_prediction")),
            ("/completed_prefix/1/c1_receipt_seq", json!(0)),
            ("/verified_effects/source", json!("model")),
            ("/verified_effects/facing", json!(false)),
        ] {
            let mut wrong = view.clone();
            *wrong.pointer_mut(path).unwrap() = value;
            assert!(SceneEvidence::parse(&wrong, &ticket).is_none(), "{path}");
        }
    }
    #[test]
    fn cancelled_with_an_unconfirmed_step_preserves_unknown_and_original_lease() {
        let (ticket, mut view) = sample();
        view["status"] = json!("cancelled");
        view["completed_prefix"] = json!([]);
        view["verified_effects"] = Value::Null;
        view["unconfirmed_step"] =
            json!({"step_id":"two","kind":"wave","status":"unknown","lease_remaining_ms":1200});
        let evidence = SceneEvidence::parse(&view, &ticket).unwrap();
        assert_eq!(evidence.outcome, Outcome::Unknown);
        assert_eq!(evidence.remaining_lease_ms, 1200);
        assert!(!evidence.arrived && !evidence.waved);
        view["unconfirmed_step"]["lease_remaining_ms"] = json!(5001);
        assert!(SceneEvidence::parse(&view, &ticket).is_none());
        view["unconfirmed_step"] = Value::Null;
        view["status"] = json!("blocked");
        view["reason"] = json!("scene_target_missing");
        assert!(SceneEvidence::parse(&view, &ticket)
            .unwrap()
            .message(true)
            .contains("target"));
    }
}
