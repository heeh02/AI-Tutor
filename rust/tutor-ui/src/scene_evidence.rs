//! Read-only projection of existing SceneRuntime responses and their observations.
use crate::scene_workflow::{counter, id, ReadRequest, TaskRef};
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
    pub steps_issued: u64,
    pub replans: u64,
    pub observation_revision: Option<u64>,
    target: Option<(String, u64)>,
    pub arrived: bool,
    pub facing: bool,
    pub waved: bool,
    pub remaining_lease_ms: u64,
}

/// A renderer attempt exists before a create can leave. Keep its display boundary independent
/// of the Core ticket that the user can still choose to read.
#[derive(Default)]
pub struct SceneDisplay {
    room: Option<String>,
    attempt: Option<String>,
    prior_only: bool,
    original_target: bool,
    sequence: u64,
    pub check: Check,
    pub evidence: Option<SceneEvidence>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Check {
    #[default]
    Idle,
    Needed,
    Reading,
    Read,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceScope {
    Current,
    EarlierTask,
    OriginalTarget,
}

impl SceneDisplay {
    pub fn observe(&mut self, room: &str, attempt: Option<&str>, lost_live_evidence: bool) -> bool {
        let replaced = self.room.as_deref().is_some_and(|old| old != room);
        if self.room.as_deref() != Some(room) {
            self.room = Some(room.into());
            self.attempt = None;
        }
        let started = attempt.is_some() && self.attempt.as_deref() != attempt;
        if started {
            self.attempt = attempt.map(str::to_owned);
        }
        // A renderer can fail before a task exists and retire its active run between samples.
        if replaced || started || lost_live_evidence {
            self.prior_only = lost_live_evidence && attempt.is_none();
            // Changing the layout only replaces the viewer. The outstanding request still
            // names its exact original task and reader, even if this happens more than once.
            if replaced && attempt.is_none() && !lost_live_evidence && self.check != Check::Idle {
                self.original_target = false;
            } else {
                self.clear();
            }
            return true;
        }
        false
    }

    pub fn matches(&self, ticket: &TaskRef) -> bool {
        !self.prior_only
            && self
                .room
                .as_deref()
                .is_none_or(|room| ticket.owner["backend"]["instance_id"] == room)
            && self
                .attempt
                .as_deref()
                .is_none_or(|run| run == ticket.task_id)
    }

    pub fn clear(&mut self) {
        self.check = Check::Idle;
        self.original_target = false;
        self.evidence = None;
    }

    pub fn reset(&mut self) {
        self.clear();
        self.room = None;
        self.attempt = None;
        self.prior_only = false;
    }

    pub fn need_read(&mut self) {
        self.check = Check::Needed;
        self.drop_pending_evidence();
    }

    fn drop_pending_evidence(&mut self) {
        if self
            .evidence
            .as_ref()
            .is_some_and(|e| matches!(e.outcome, Outcome::Running | Outcome::Queued))
        {
            self.evidence = None;
        }
    }

    pub fn begin_read(&mut self) -> Option<u64> {
        if self.check == Check::Reading {
            return None;
        }
        self.check = Check::Reading;
        self.sequence = self.sequence.wrapping_add(1);
        Some(self.sequence)
    }

    pub fn accepts_read(&self, seq: u64) -> bool {
        self.check == Check::Reading && seq == self.sequence
    }

    pub fn finish_read(&mut self, evidence: Option<SceneEvidence>) {
        if let Some(e) = evidence {
            self.evidence = Some(e);
            self.check = Check::Read;
        } else {
            // A failed query cannot revoke observations the service already confirmed.
            self.drop_pending_evidence();
            self.check = Check::Unavailable;
        }
    }

    pub fn show_live(&mut self, evidence: SceneEvidence, uncertain_target: bool) {
        self.check = Check::Idle;
        self.original_target |= uncertain_target && evidence.outcome == Outcome::Completed;
        self.evidence = Some(evidence);
    }

    pub fn scope(&self, ticket: &TaskRef) -> EvidenceScope {
        if self.room.is_none() || !self.matches(ticket) {
            EvidenceScope::EarlierTask
        } else if self.original_target
            && self
                .evidence
                .as_ref()
                .is_some_and(|e| e.outcome == Outcome::Completed)
        {
            EvidenceScope::OriginalTarget
        } else {
            EvidenceScope::Current
        }
    }

    pub fn completed_target(&self, ticket: &TaskRef) -> Option<(&str, u64)> {
        let evidence = self.evidence.as_ref()?;
        if evidence.outcome != Outcome::Completed || self.scope(ticket) != EvidenceScope::Current {
            return None;
        }
        evidence
            .target
            .as_ref()
            .map(|(id, revision)| (id.as_str(), *revision))
    }

    /// Compare B's current selectable targets with A's original, verified observation.
    /// Older observations and bridges can omit these optional reports.
    pub fn observe_targets(&mut self, ticket: &TaskRef, targets: &Value) -> bool {
        let Some((original, revision)) = self.completed_target(ticket) else {
            return false;
        };
        let Some(targets) = targets.as_array() else {
            return false;
        };
        let mut current = None;
        for target in targets {
            let (Some(entity), Some(version)) = (
                id(&target["target_entity_id"]),
                counter(&target["target_revision"]).filter(|n| *n > 0),
            ) else {
                return false;
            };
            if entity == original && current.replace(version).is_some() {
                return false;
            }
        }
        self.original_target = current != Some(revision);
        self.original_target
    }
}

impl EvidenceScope {
    pub fn id(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::EarlierTask => "earlier-task",
            Self::OriginalTarget => "original-target",
        }
    }

    pub fn message(self, evidence: &SceneEvidence, english: bool) -> String {
        match (self, english) {
            (Self::OriginalTarget, true) => "The observation confirmed the original target. The result for the current target is unconfirmed.".into(),
            (Self::OriginalTarget, false) => "当时的观测已核实原目标的结果。当前目标的结果仍待核对。".into(),
            (Self::EarlierTask, true) => format!("This result belongs to the previously registered task. {}", evidence.message(true)),
            (Self::EarlierTask, false) => format!("以下结果属于上一次已登记的任务。{}", evidence.message(false)),
            (Self::Current, _) => evidence.message(english).into(),
        }
    }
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

fn target_matches(fact: &Value, target: Option<&str>) -> bool {
    match (fact.get("target_entity_id"), fact.get("target_revision")) {
        (None, None) => true, // The frozen task version also has observations without this pair.
        (Some(entity), Some(revision)) => {
            id(entity).is_some_and(|entity| target.is_none_or(|expected| expected == entity))
                && counter(revision).is_some_and(|revision| revision > 0)
        }
        _ => false,
    }
}

impl SceneEvidence {
    /// A live task response includes its goal. A cancelled tombstone explicitly sets it to null.
    pub fn parse(view: &Value, reader: &TaskRef) -> Option<Self> {
        if ["read_only", "can_execute", "automatic_replay"]
            .iter()
            .any(|&flag| view.get(flag).is_some())
        {
            return None;
        }
        Self::facts(view, reader, Some(view.get("goal")?))
    }

    /// A can return a minimal archive for the original status or a successor's recover.
    /// Derive the actual read from the saved original before trusting the reader's envelope.
    pub fn readback(view: &Value, original: &TaskRef, request: &ReadRequest) -> Option<Self> {
        if original.read(Some(&request.reader.owner)).as_ref() != Some(request) {
            return None;
        }
        if view.get("goal").is_some() {
            return Self::parse(view, &request.reader);
        }
        if !view.get("read_only")?.as_bool()?
            || view.get("can_execute")?.as_bool()?
            || view.get("automatic_replay")?.as_bool()?
            || !view.get("step")?.is_null()
            || counter(view.get("task_remaining_ms")?)? != 0
            || !matches!(
                view["status"].as_str(),
                Some("completed" | "blocked" | "cancelled" | "unknown")
            )
        {
            return None;
        }
        let reason = view.get("reason")?;
        if !reason.is_null() && (id(reason).is_none() || view["status"] == "completed") {
            return None;
        }
        Self::facts(view, &request.reader, None)
    }

    fn facts(view: &Value, reader: &TaskRef, goal: Option<&Value>) -> Option<Self> {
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
        let goal_wave = match goal {
            Some(g) if g.is_null() && outcome == Outcome::Cancelled => None,
            Some(g) => {
                id(&g["target_entity_id"])?;
                Some(g["wave"].as_bool()?)
            }
            None => None,
        };
        let prefix = view["completed_prefix"]
            .as_array()
            .filter(|p| p.len() <= 64)?;
        let replans = counter(&view["replans"]).filter(|n| *n <= 4)?;
        let issued = counter(&view["steps_issued"]).filter(|n| *n <= 64)?;
        if issued < prefix.len() as u64 {
            return None;
        }
        let effects = view.get("verified_effects")?;
        let target = goal
            .and_then(|g| g["target_entity_id"].as_str())
            .or_else(|| effects["target_entity_id"].as_str())
            .or_else(|| prefix.iter().find_map(|s| s["target_entity_id"].as_str()));
        let mut steps = HashSet::new();
        let mut last_observation = None;
        let mut waved = false;
        for fact in prefix {
            let sample = observation(fact)?;
            if !target_matches(fact, target)
                || !steps.insert(id(&fact["step_id"])?)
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
        let (revision, arrived, facing) = if effects.is_null() {
            (None, false, false)
        } else {
            let sample = observation(effects)?;
            if !target_matches(effects, target)
                || effects["source"] != "accepted_scene_observation"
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
        if (waved && goal_wave == Some(false))
            || (outcome == Outcome::Completed
                && (!arrived || !facing || goal_wave.is_some_and(|requested| requested != waved)))
        {
            return None;
        }
        let uncertainty = view.get("unconfirmed_step")?;
        if goal.is_some_and(Value::is_null)
            && (issued != 0 || !effects.is_null() || !uncertainty.is_null())
        {
            return None;
        }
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
            steps_issued: issued,
            replans,
            observation_revision: revision,
            target: effects["target_entity_id"]
                .as_str()
                .zip(counter(&effects["target_revision"]))
                .map(|(entity, revision)| (entity.to_owned(), revision)),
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
            (Outcome::Completed,_) if self.steps_issued == 0 => ("小宇的起始位置和朝向已经符合目标，无需执行动作。", "Xiao Yu’s starting position and orientation already met the goal. No movement was needed."),
            (Outcome::Completed,_) if self.steps == 0 => ("服务已核对小宇的最终位置和朝向符合目标。", "The service confirmed that Xiao Yu’s final position and orientation met the goal."),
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

    fn minimal_archive(live: &Value, reader: &TaskRef) -> Value {
        let mut view = live.clone();
        view.as_object_mut().unwrap().remove("goal");
        view["renderer"] = reader.owner["renderer"].clone();
        view["backend"] = reader.owner["backend"].clone();
        view["step"] = Value::Null;
        view["task_remaining_ms"] = json!(0);
        view["read_only"] = json!(true);
        view["can_execute"] = json!(false);
        view["automatic_replay"] = json!(false);
        view["verified_interruption"] = Value::Null;
        view["invalidated_steps"] = json!([]);
        view["last_c1_receipt"] = Value::Null;
        view["stage_counts"] =
            json!({"target_selections":1,"compile_calls":1,"step_grants":view["steps_issued"]});
        view
    }

    #[test]
    fn a_new_local_attempt_fences_the_old_result_before_core_has_a_new_task() {
        let (saved, raw) = sample();
        let evidence = SceneEvidence::parse(&raw, &saved).unwrap();
        let mut display = SceneDisplay::default();
        assert!(display.observe("scene-1", Some(&saved.task_id), false));
        display.show_live(evidence.clone(), false);
        assert_eq!(display.scope(&saved), EvidenceScope::Current);
        let pending_read = display.begin_read().unwrap();

        assert!(display.observe("scene-1", Some("second-attempt"), false));
        assert!(display.evidence.is_none() && !display.accepts_read(pending_read));
        assert!(!display.matches(&saved));
        // Failure before create can retire active immediately. Stop can instead retain lastStop.
        assert!(!display.observe("scene-1", None, false));
        assert!(!display.observe("scene-1", Some("second-attempt"), false));
        assert!(display.evidence.is_none());

        let explicit_read = display.begin_read().unwrap();
        let original_status = saved.read(None).unwrap();
        assert_eq!(original_status.body["task_id"], saved.task_id);
        assert!(display.accepts_read(explicit_read));
        display.finish_read(SceneEvidence::readback(&raw, &saved, &original_status));
        assert_eq!(display.scope(&saved), EvidenceScope::EarlierTask);
        assert!(display
            .scope(&saved)
            .message(&evidence, true)
            .contains("previously registered"));
        assert!(!display.accepts_read(pending_read));

        let mut new_task = saved.clone();
        new_task.task_id = "second-attempt".into();
        assert!(display.matches(&new_task));
        display.clear();
        display.show_live(evidence, false);
        assert_eq!(display.scope(&new_task), EvidenceScope::Current);
    }

    #[test]
    fn remount_without_a_new_attempt_labels_status_and_recover_as_the_previous_task() {
        let (original, live) = sample();
        let mut successor = original.owner.clone();
        successor["backend"]["instance_id"] = json!("new-room");
        successor["renderer"]["renderer_instance_id"] = json!("renderer-2");
        for bound in [None, Some(&successor)] {
            let mut display = SceneDisplay::default();
            display.need_read();
            let seq = display.begin_read().unwrap();
            let request = original.read(bound).unwrap();
            let archive = minimal_archive(&live, &request.reader);
            display.observe("new-room", None, false);
            assert!(display.accepts_read(seq));
            display.finish_read(SceneEvidence::readback(&archive, &original, &request));
            assert_eq!(display.check, Check::Read);
            let evidence = display.evidence.as_ref().unwrap();
            assert_eq!(evidence.outcome, Outcome::Completed);
            assert!(evidence.arrived && evidence.facing && evidence.waved);
            assert_eq!(display.scope(&original), EvidenceScope::EarlierTask);
            assert!(display
                .scope(&original)
                .message(evidence, false)
                .contains("上一次已登记的任务"));
        }
    }

    #[test]
    fn disconnect_fences_the_pending_read_and_preserves_confirmed_terminal_evidence() {
        let (original, live) = sample();
        let proof = SceneEvidence::parse(&live, &original).unwrap();
        let mut display = SceneDisplay::default();
        display.observe("scene-1", Some(&original.task_id), false);
        display.show_live(proof.clone(), false);
        let before_disconnect = display.begin_read().unwrap();
        assert!(display.begin_read().is_none());
        display.need_read();
        assert!(!display.accepts_read(before_disconnect));
        assert_eq!(display.evidence, Some(proof.clone()));

        let after_reconnect = display.begin_read().unwrap();
        assert!(display.accepts_read(after_reconnect));
        assert!(!display.accepts_read(before_disconnect));
        display.finish_read(None);
        assert_eq!(display.check, Check::Unavailable);
        assert_eq!(display.evidence, Some(proof));
        assert!(!display.accepts_read(after_reconnect));

        let mut running = live;
        running["status"] = json!("awaiting_result");
        running["step"] = json!({"step_id":"one","lease_remaining_ms":300});
        running["steps_issued"] = json!(1);
        running["completed_prefix"] = json!([]);
        running["verified_effects"] = Value::Null;
        display.show_live(SceneEvidence::parse(&running, &original).unwrap(), false);
        display.need_read();
        assert!(display.evidence.is_none());
        assert_eq!(display.check, Check::Needed);
    }

    #[test]
    fn changing_layout_preserves_the_original_recovery_read_without_starting_another() {
        let (original, live) = sample();
        let read = original.read(None).unwrap();
        let mut display = SceneDisplay::default();
        display.observe("first-remount", None, false);
        display.need_read();
        display.observe("layout-while-offline", None, false);
        assert_eq!(display.check, Check::Needed);

        let seq = display.begin_read().unwrap();
        for room in ["second-remount", "third-remount"] {
            assert!(display.observe(room, None, false));
            assert!(display.accepts_read(seq));
            assert_eq!(display.begin_read(), None);
        }
        display.finish_read(SceneEvidence::readback(&live, &original, &read));
        display.observe("after-read", None, false);
        assert_eq!(display.check, Check::Read);
        assert_eq!(display.scope(&original), EvidenceScope::EarlierTask);
        assert_eq!(
            display.evidence.as_ref().unwrap().outcome,
            Outcome::Completed
        );

        display.begin_read().unwrap();
        display.finish_read(None);
        display.observe("after-failed-check", None, false);
        assert_eq!(display.check, Check::Unavailable);
        let stale = display.begin_read().unwrap();
        display.observe("next-room", Some("another-attempt"), false);
        assert!(!display.accepts_read(stale));
    }

    #[test]
    fn a_later_target_revision_or_removal_preserves_the_completed_original_observation() {
        let (ticket, mut live) = sample();
        let legacy = SceneEvidence::parse(&live, &ticket).unwrap();
        live["verified_effects"]["target_entity_id"] = json!("red-block");
        live["verified_effects"]["target_revision"] = json!(2);
        let proof = SceneEvidence::parse(&live, &ticket).unwrap();
        let same = json!([{"target_entity_id":"red-block","target_revision":2}]);
        for changed in [
            json!([]),
            json!([{"target_entity_id":"red-block","target_revision":3}]),
        ] {
            let mut display = SceneDisplay::default();
            display.observe("scene-1", Some(&ticket.task_id), false);
            display.show_live(legacy.clone(), false);
            assert!(!display.observe_targets(&ticket, &changed));
            assert_eq!(display.scope(&ticket), EvidenceScope::Current);
            display.show_live(proof.clone(), false);
            for unsupported in [&same, &Value::Null, &json!([{"entity_id":"different"}])] {
                assert!(!display.observe_targets(&ticket, unsupported));
            }
            assert!(display.observe_targets(&ticket, &changed));
            assert_eq!(display.scope(&ticket), EvidenceScope::OriginalTarget);
            assert_eq!(display.evidence, Some(proof.clone()));
            display.begin_read().unwrap();
            display.finish_read(Some(proof.clone()));
            assert_eq!(display.scope(&ticket), EvidenceScope::OriginalTarget);
            display.show_live(proof.clone(), false);
            assert_eq!(display.scope(&ticket), EvidenceScope::OriginalTarget);
        }
    }

    #[test]
    fn completed_original_target_does_not_become_a_completion_for_the_changed_target() {
        let (original, raw) = sample();
        let proof = SceneEvidence::parse(&raw, &original).unwrap();
        let mut display = SceneDisplay::default();
        display.observe("scene-1", Some(&original.task_id), false);
        display.show_live(proof.clone(), true);
        assert_eq!(display.scope(&original), EvidenceScope::OriginalTarget);
        assert!(display
            .scope(&original)
            .message(&proof, true)
            .contains("current target is unconfirmed"));
        assert!(display
            .scope(&original)
            .message(&proof, false)
            .contains("当前目标的结果仍待核对"));
        assert_eq!(display.evidence, Some(proof.clone()));
        let pending = display.begin_read().unwrap();
        // A fast pre-create failure can leave only a changed phase and no active ID or evidence.
        assert!(display.observe("scene-1", None, true));
        assert!(!display.accepts_read(pending) && display.evidence.is_none());
        assert_eq!(display.scope(&original), EvidenceScope::EarlierTask);
        assert!(display.observe("new-layout", None, false));
        assert!(!display.matches(&original));
        display.reset();
        assert!(display.matches(&original));
    }

    #[test]
    fn archived_evidence_requires_the_readers_envelope_and_the_exact_original_request() {
        let (original, live) = sample();
        let mut next = original.owner.clone();
        next["renderer"]["renderer_instance_id"] = json!("renderer-2");
        next["backend"]["instance_id"] = json!("scene-2");
        let read = original.read(Some(&next)).unwrap();
        let archive = minimal_archive(&live, &read.reader);
        let proof = SceneEvidence::readback(&archive, &original, &read).unwrap();
        assert_eq!(proof.outcome, Outcome::Completed);
        assert!(proof.arrived && proof.facing && proof.waved && proof.steps == 2);

        let status = original.read(None).unwrap();
        let same_owner = minimal_archive(&live, &status.reader);
        assert_eq!(
            SceneEvidence::readback(&same_owner, &original, &status),
            Some(proof.clone())
        );
        assert!(SceneEvidence::readback(&archive, &original, &status).is_none());
        assert!(SceneEvidence::readback(&same_owner, &original, &read).is_none());
        assert!(SceneEvidence::parse(&archive, &read.reader).is_none());
        let mut legacy = live.clone();
        legacy["renderer"] = next["renderer"].clone();
        legacy["backend"] = next["backend"].clone();
        assert_eq!(
            SceneEvidence::readback(&legacy, &original, &read),
            Some(proof)
        );

        let mut unrelated = original.clone();
        unrelated.owner["renderer"]["renderer_instance_id"] = json!("someone-else");
        assert!(SceneEvidence::readback(&archive, &unrelated, &read).is_none());
        let mut bad_path = read.clone();
        bad_path.path = "/api/companion/scene/claim";
        assert!(SceneEvidence::readback(&archive, &original, &bad_path).is_none());
        let mut swapped = read.clone();
        swapped.body["previous_owner"] = next;
        assert!(SceneEvidence::readback(&archive, &original, &swapped).is_none());
        let mut extra = read.clone();
        extra.body["goal"] = live["goal"].clone();
        assert!(SceneEvidence::readback(&archive, &original, &extra).is_none());
    }

    #[test]
    fn goal_free_responses_with_execution_fields_or_incomplete_proof_are_rejected() {
        let (original, live) = sample();
        let read = original.read(None).unwrap();
        let archive = minimal_archive(&live, &read.reader);
        for (path, bad) in [
            ("/read_only", json!(false)),
            ("/can_execute", json!(true)),
            ("/automatic_replay", json!(true)),
            ("/read_only", json!("true")),
            ("/task_id", json!("task-18")),
            ("/identity/generation", json!(9)),
            ("/scope/activity_id", json!("another-activity")),
            ("/step", json!({"step_id":"new-grant"})),
            ("/task_remaining_ms", json!(1)),
            ("/status", json!("queued")),
            ("/status", json!("awaiting_result")),
            ("/completed_prefix/1/source", json!("model")),
            ("/verified_effects/source", json!("renderer_prediction")),
        ] {
            let mut wrong = archive.clone();
            *wrong.pointer_mut(path).unwrap() = bad;
            assert!(
                SceneEvidence::readback(&wrong, &original, &read).is_none(),
                "{path}"
            );
        }
        for missing in [
            "read_only",
            "can_execute",
            "automatic_replay",
            "task_remaining_ms",
            "step",
        ] {
            let mut wrong = archive.clone();
            wrong.as_object_mut().unwrap().remove(missing);
            assert!(
                SceneEvidence::readback(&wrong, &original, &read).is_none(),
                "{missing}"
            );
        }
        let mut mixed = archive.clone();
        mixed["goal"] = live["goal"].clone();
        assert!(SceneEvidence::readback(&mixed, &original, &read).is_none());
        let mut unmarked = live;
        unmarked.as_object_mut().unwrap().remove("goal");
        unmarked["status"] = json!("cancelled");
        assert!(SceneEvidence::parse(&unmarked, &original).is_none());
        assert!(SceneEvidence::readback(&unmarked, &original, &read).is_none());
    }

    #[test]
    fn a_satisfied_starting_pose_confirms_an_observation_without_an_executed_step() {
        let (original, mut live) = sample();
        let read = original.read(None).unwrap();
        live["completed_prefix"] = json!([]);
        live["steps_issued"] = json!(0);
        live["goal"]["wave"] = json!(false);
        for view in [live.clone(), minimal_archive(&live, &read.reader)] {
            let proof = SceneEvidence::readback(&view, &original, &read).unwrap();
            assert!(proof.arrived && proof.facing && !proof.waved);
            assert_eq!(proof.steps, 0);
            assert!(proof.message(true).contains("No movement was needed"));
            assert!(proof.message(false).contains("无需执行动作"));
        }
        live["verified_effects"] = Value::Null;
        assert!(
            SceneEvidence::readback(&minimal_archive(&live, &read.reader), &original, &read)
                .is_none()
        );
    }

    #[test]
    fn an_archived_unknown_preserves_only_the_original_prefix_and_remaining_hold() {
        let (original, live) = sample();
        let read = original.read(None).unwrap();
        let mut archive = minimal_archive(&live, &read.reader);
        archive["status"] = json!("unknown");
        archive["reason"] = json!("scene_dependencies_changed");
        archive["completed_prefix"].as_array_mut().unwrap().pop();
        archive["completed_prefix"][0]["target_entity_id"] = json!("red-block");
        archive["completed_prefix"][0]["target_revision"] = json!(1);
        archive["verified_effects"]["target_entity_id"] = json!("red-block");
        archive["verified_effects"]["target_revision"] = json!(1);
        archive["verified_effects"]["facing"] = json!(false);
        archive["unconfirmed_step"] =
            json!({"step_id":"two","kind":"wave","status":"unknown","lease_remaining_ms":313});
        let proof = SceneEvidence::readback(&archive, &original, &read).unwrap();
        assert_eq!(proof.outcome, Outcome::Unknown);
        assert_eq!(proof.steps, 1);
        assert_eq!(proof.remaining_lease_ms, 313);
        assert!(proof.arrived && !proof.facing && !proof.waved);
        archive["verified_effects"]["target_entity_id"] = json!("another-target");
        assert!(SceneEvidence::readback(&archive, &original, &read).is_none());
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
