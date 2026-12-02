//! A task can issue one bounded local skill at a time. The host supplies the independently
//! authenticated current owner on every operation; values received from clients are never
//! evidence that a renderer or an activity is current.
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::execution::MotionExecutionKernel;
use super::rig::ExecutionRig;
use super::scene_contract::{SceneGoal, SceneOwner, SceneSnapshot, SceneTaskIntent, scene_id};
use super::scene_intent::{ActivitySceneCreate, SceneIntentBudget};
use super::scene_recovery::{SceneRecovery, activity_id, manual_digest};
use super::scene_skill::{
    SceneSkill, SceneSkillKind, compile_next_skill, scene_effects, semantic_dependencies,
    step_effect, validate_observed_motion, validate_scene_step, validate_stopping_motion,
};
use super::trajectory::observed_age;

pub const SCENE_TASK_LIFETIME: Duration = Duration::from_secs(60);
pub const SCENE_OBSERVATION_FRESHNESS: Duration = Duration::from_secs(2);
pub const MAX_SCENE_STEP_LEASE: Duration = Duration::from_secs(5);
pub const SCENE_STEP_MARGIN: Duration = Duration::from_secs(2);
pub const MAX_SCENE_STEPS: usize = 64;
pub const MAX_SCENE_REPLANS: usize = 4;
pub const MAX_SCENE_TASKS: usize = 64;
pub(super) const MAX_OWNER_TRANSITIONS: usize = 128;
const MAX_OBSERVED_ENTITY_IDS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneResource {
    Root,
    Arm,
    Gaze,
    Speech,
}

fn resources(kind: SceneSkillKind) -> &'static [SceneResource] {
    use SceneResource::*;
    match kind {
        SceneSkillKind::ApproachEntity => &[Root],
        SceneSkillKind::FaceEntity => &[Root, Gaze],
        SceneSkillKind::Wave => &[Arm],
    }
}

fn kind_name(kind: SceneSkillKind) -> &'static str {
    match kind {
        SceneSkillKind::ApproachEntity => "approach_entity",
        SceneSkillKind::FaceEntity => "face_entity",
        SceneSkillKind::Wave => "wave",
    }
}

/// S1 registers no simultaneous resource combinations. This rule applies even to distinct
/// resources; a future pair needs an explicit backend capability and an independently checked
/// host owner before it can be added to this table.
pub fn scene_resources_compatible(left: &[SceneResource], right: &[SceneResource]) -> bool {
    let negotiated: &[(&[SceneResource], &[SceneResource])] = &[];
    !left.is_empty()
        && !right.is_empty()
        && !left.iter().any(|r| right.contains(r))
        && negotiated
            .iter()
            .any(|(a, b)| (*a == left && *b == right) || (*a == right && *b == left))
}

#[derive(Debug)]
struct Step {
    id: String,
    skill: SceneSkill,
    seq: u64,
    tick: u64,
    layout: u64,
    issued: Instant,
    expires: Instant,
    c1_prepared: bool,
}

impl Step {
    fn view(&self, now: Instant) -> Value {
        let kind = self.skill.kind();
        let mut out = json!({"step_id":self.id,"kind":kind_name(kind),"skill":self.skill,
            "resources":resources(kind),"observation_seq":self.seq,"tick":self.tick,
            "layout_revision":self.layout,"dependency_digest":self.skill.dependency_digest(),
            "lease_remaining_ms":self.expires.saturating_duration_since(now).as_millis() as u64});
        if kind == SceneSkillKind::Wave {
            out["c1_request_id"] = json!(self.id);
            out["c1_prepared"] = json!(self.c1_prepared);
        }
        out
    }
}

#[derive(Debug)]
enum TaskState {
    Queued,
    Awaiting(Step),
    Completed,
    Blocked(&'static str),
    Cancelled(&'static str),
    Unknown(&'static str),
}

impl TaskState {
    fn active(&self) -> Option<&Step> {
        if let Self::Awaiting(step) = self {
            Some(step)
        } else {
            None
        }
    }

    fn is_terminal(&self) -> bool {
        !matches!(self, Self::Queued | Self::Awaiting(_))
    }

    fn label(&self) -> (&'static str, Option<&'static str>) {
        match self {
            Self::Queued => ("queued", None),
            Self::Awaiting(_) => ("awaiting_result", None),
            Self::Completed => ("completed", None),
            Self::Blocked(reason) => ("blocked", Some(reason)),
            Self::Cancelled(reason) => ("cancelled", Some(reason)),
            Self::Unknown(reason) => ("unknown", Some(reason)),
        }
    }
}

struct Task {
    goal: Option<SceneGoal>,
    activity: Option<ActivitySceneCreate>,
    content_digest: Option<String>,
    budget: SceneIntentBudget,
    compile_calls: usize,
    invalidated: Vec<InvalidatedStep>,
    stopping: Option<StoppingMotion>,
    last_c1_receipt: Option<Value>,
    dirty: bool,
    deadline: Instant,
    issued: usize,
    replans: usize,
    dependencies: Option<String>,
    prefix: Vec<StepFact>,
    effects: Option<Value>,
    state: TaskState,
    // Status and retries preserve the exact owning C1 ID after a wave is interrupted.
    interrupted_wave: Option<String>,
    unconfirmed_step: Option<UnconfirmedStep>,
    verified_interruption: Option<VerifiedInterruption>,
}

#[derive(Serialize)]
struct VerifiedInterruption {
    step_id: String,
    source: &'static str,
    reason: String,
    c1_execution_id: String,
    c1_receipt_seq: u64,
}

struct UnconfirmedStep {
    id: String,
    kind: SceneSkillKind,
    expires: Instant,
}

fn remaining_hold_ms(expires: Instant, now: Instant) -> u64 {
    expires
        .saturating_duration_since(now)
        .as_nanos()
        .div_ceil(1_000_000) as u64
}

impl UnconfirmedStep {
    fn view(&self, now: Instant) -> Value {
        json!({"step_id":self.id,"kind":kind_name(self.kind),"status":"unknown",
            "lease_remaining_ms":remaining_hold_ms(self.expires, now)})
    }
}

struct StoppingMotion {
    // Old collision geometry and authority, updated only with actually accepted
    // pose/tick/sequence. This cannot become a new step or a completion.
    previous: SceneSnapshot,
    skill: SceneSkill,
    target_removed: bool,
}

#[derive(Serialize)]
struct InvalidatedStep {
    step_id: String,
    kind: &'static str,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    stopped_observation_seq: Option<u64>,
}

#[derive(Serialize)]
struct StepFact {
    step_id: String,
    kind: &'static str,
    source: &'static str,
    target_entity_id: String,
    target_revision: u64,
    observation_seq: u64,
    tick: u64,
    layout_revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    c1_execution_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    c1_receipt_seq: Option<u64>,
}

impl Task {
    fn new(goal: Option<SceneGoal>, now: Instant) -> Self {
        Self {
            goal,
            activity: None,
            content_digest: None,
            budget: SceneIntentBudget {
                max_steps: MAX_SCENE_STEPS,
                max_replans: MAX_SCENE_REPLANS,
                timeout_ms: SCENE_TASK_LIFETIME.as_millis() as u64,
            },
            compile_calls: 0,
            invalidated: vec![],
            stopping: None,
            last_c1_receipt: None,
            dirty: true,
            deadline: now + SCENE_TASK_LIFETIME,
            issued: 0,
            replans: 0,
            dependencies: None,
            prefix: vec![],
            effects: None,
            state: TaskState::Queued,
            interrupted_wave: None,
            unconfirmed_step: None,
            verified_interruption: None,
        }
    }

    fn view(&self, id: &str, now: Instant) -> Value {
        let (status, reason) = self.state.label();
        let mut out = json!({"task_id":id,"goal":self.goal,"status":status,"reason":reason,"steps_issued":self.issued,
            "replans":self.replans,"completed_prefix":self.prefix,"verified_effects":self.effects,"verified_interruption":self.verified_interruption,"unconfirmed_step":self.unconfirmed_step.as_ref().map(|s|s.view(now)),
            "step":self.state.active().map(|s|s.view(now)),
            "task_remaining_ms":if self.state.is_terminal(){0}else{self.deadline.saturating_duration_since(now).as_millis() as u64}});
        out["invalidated_steps"] = json!(self.invalidated);
        out["awaiting_stopped_observation"] = json!(self.stopping.is_some());
        out["last_c1_receipt"] = json!(self.last_c1_receipt);
        out["stage_counts"] = json!({"target_selections":usize::from(self.goal.is_some()),
            "compile_calls":self.compile_calls,"step_grants":self.issued});
        if self.activity.is_some()
            && let Some(content) = &self.content_digest
        {
            out["intent_digest"] = json!(content);
            out["budget"] = json!(self.budget);
        }
        if let Some(id) = &self.interrupted_wave {
            out["c1_request_id"] = json!(id);
        }
        out
    }

    fn tracks_opportunity(&self, id: &str) -> bool {
        self.activity.is_some() || (self.goal.is_none() && activity_id(id))
    }

    fn may_hold(&self, now: Instant) -> bool {
        self.state.active().is_some_and(|s| now < s.expires)
            || self
                .unconfirmed_step
                .as_ref()
                .is_some_and(|s| now < s.expires)
    }

    // Only same-process reads can compare a real step deadline to the Core clock.
    // Durable facts carry the step reference with zero reusable duration.
    fn recovery_facts(&self, local_now: Option<Instant>) -> Value {
        let (state, reason) = self.state.label();
        let pending = self
            .state
            .active()
            .map(|step| (step.id.as_str(), step.skill.kind(), step.expires))
            .or_else(|| {
                self.unconfirmed_step
                    .as_ref()
                    .map(|step| (step.id.as_str(), step.kind, step.expires))
            });
        let (state, reason) = if local_now.is_some() || self.state.is_terminal() {
            (state, reason)
        } else if pending.is_some() {
            ("unknown", Some("scene_core_restarted"))
        } else {
            ("cancelled", Some("scene_core_restarted"))
        };
        json!({"status":state,"reason":reason,"steps_issued":self.issued,"replans":self.replans,
            "completed_prefix":self.prefix,"verified_effects":self.effects,
            "verified_interruption":self.verified_interruption,"invalidated_steps":self.invalidated,
            "last_c1_receipt":self.last_c1_receipt,
            "unconfirmed_step":pending.map(|(id,kind,expires)|json!({"step_id":id,"kind":kind_name(kind),
                "status":"unknown","lease_remaining_ms":local_now.map_or(0, |now| remaining_hold_ms(expires, now))})),
            "stage_counts":{"target_selections":usize::from(self.goal.is_some()),
                "compile_calls":self.compile_calls,"step_grants":self.issued}})
    }

    fn read_only_view(&self, id: &str, now: Instant) -> Value {
        SceneRecovery::read_only_view(self.recovery_facts(Some(now)), id)
    }

    fn replan(&mut self, digest: Option<String>) {
        self.dependencies = digest;
        if self.replans >= self.budget.max_replans {
            self.state = TaskState::Blocked("scene_replan_budget");
        } else {
            self.replans += 1;
            self.state = TaskState::Queued;
        }
    }

    fn remember_unconfirmed(&mut self) {
        if let Some(step) = self.state.active() {
            let kind = step.skill.kind();
            self.unconfirmed_step = Some(UnconfirmedStep {
                id: step.id.clone(),
                kind,
                expires: step.expires,
            });
            if kind == SceneSkillKind::Wave {
                self.interrupted_wave = Some(step.id.clone());
            }
        }
    }

    fn wave_to_reconcile(&self) -> Option<&str> {
        self.state
            .active()
            .filter(|step| step.skill.kind() == SceneSkillKind::Wave)
            .map(|step| step.id.as_str())
            .or(self.interrupted_wave.as_deref())
    }

    fn stop(&mut self) {
        self.stopping = None;
        if self.state.active().is_some() || self.unconfirmed_step.is_some() {
            self.remember_unconfirmed();
            self.state = TaskState::Cancelled("scene_stopped_without_receipt");
        } else {
            self.state = TaskState::Cancelled("scene_stopped");
        }
        self.dirty = true;
    }

    fn record_interruption(&mut self, proof: VerifiedInterruption) {
        let changed = matches!(self.state, TaskState::Unknown("scene_dependencies_changed"))
            && self.stopping.is_some();
        if changed {
            if let Some(step) = self.invalidated.last_mut() {
                step.status = "interrupted";
            }
            self.state = TaskState::Queued;
        } else {
            self.stopping = None;
            self.state = TaskState::Cancelled("scene_wave_interrupted");
        }
        self.interrupted_wave = None;
        self.unconfirmed_step = None;
        self.verified_interruption = Some(proof);
        self.dirty = true;
    }

    fn expire(&mut self, now: Instant) {
        if let Some(step) = self.state.active() {
            if now >= step.expires {
                self.remember_unconfirmed();
                self.state = TaskState::Unknown("scene_step_lease_expired");
                self.dirty = true;
            }
        } else if now >= self.deadline
            && (matches!(self.state, TaskState::Queued) || self.stopping.is_some())
        {
            if matches!(self.state, TaskState::Queued) {
                self.state = TaskState::Blocked("scene_task_deadline");
            }
            self.stopping = None;
            self.dirty = true;
        }
    }
}

struct Observation {
    snapshot: SceneSnapshot,
    received: Instant,
}

#[derive(Default)]
struct SceneHistory {
    new_owner_sample_required: bool,
    latest: Option<Observation>,
    versions: BTreeMap<String, u64>,
}

impl SceneHistory {
    /// A duplicate is a read of the original observation. Its arrival time cannot extend
    /// freshness. Removed entity IDs retain a revision floor for this backend instance.
    fn check(&self, next: &SceneSnapshot) -> Result<bool> {
        let new_ids = next
            .entities
            .iter()
            .filter(|e| !self.versions.contains_key(&e.entity_id))
            .count();
        ensure!(
            self.versions.len() + new_ids <= MAX_OBSERVED_ENTITY_IDS,
            "scene_entity_history_limit"
        );
        let Some(previous) = &self.latest else {
            return Ok(true);
        };
        let last = &previous.snapshot;
        ensure!(next.surface == last.surface, "scene_surface_changed");
        if next.observation_seq == last.observation_seq {
            ensure!(next == last, "scene_observation_conflict");
            return Ok(false);
        }
        ensure!(
            next.observation_seq > last.observation_seq && next.tick >= last.tick,
            "scene_observation_stale"
        );
        ensure!(
            next.robot.radius == last.robot.radius,
            "scene_footprint_changed"
        );
        ensure!(
            next.robot == last.robot || next.tick > last.tick,
            "scene_pose_tick"
        );
        ensure!(
            next.layout_revision >= last.layout_revision,
            "scene_layout_revision"
        );
        if next.entities != last.entities {
            ensure!(
                next.layout_revision > last.layout_revision,
                "scene_layout_revision"
            );
        }
        for entity in &next.entities {
            if let Some(previous) = last.entity(&entity.entity_id) {
                ensure!(
                    entity.revision >= previous.revision
                        && (entity.same_geometry(previous) || entity.revision > previous.revision),
                    "scene_entity_revision"
                );
            } else if let Some(previous) = self.versions.get(&entity.entity_id) {
                ensure!(entity.revision > *previous, "scene_entity_revision");
            }
        }
        Ok(true)
    }

    fn accept(&mut self, snapshot: SceneSnapshot, now: Instant) {
        self.new_owner_sample_required = false;
        for entity in &snapshot.entities {
            self.versions
                .insert(entity.entity_id.clone(), entity.revision);
        }
        self.latest = Some(Observation {
            snapshot,
            received: now,
        });
    }

    fn fresh(&self, now: Instant) -> Result<&Observation> {
        ensure!(
            !self.new_owner_sample_required,
            "scene_observation_required"
        );
        let observation = self
            .latest
            .as_ref()
            .ok_or_else(|| anyhow!("scene_observation_required"))?;
        ensure!(
            observed_age(now, observation.received)
                .is_some_and(|age| age <= SCENE_OBSERVATION_FRESHNESS),
            "scene_observation_stale"
        );
        Ok(observation)
    }
}

struct Run {
    owner: SceneOwner,
    history: SceneHistory,
    tasks: BTreeMap<String, Task>,
    pending_stops: BTreeSet<String>,
}

impl Run {
    fn task(&self, id: &str) -> Result<&Task> {
        self.tasks
            .get(id)
            .ok_or_else(|| anyhow!("scene_task_unknown"))
    }
    fn task_mut(&mut self, id: &str) -> Result<&mut Task> {
        let task = self
            .tasks
            .get_mut(id)
            .ok_or_else(|| anyhow!("scene_task_unknown"))?;
        task.dirty = true;
        Ok(task)
    }

    fn active(&self) -> Option<(&str, &Step)> {
        self.tasks
            .iter()
            .find_map(|(id, t)| t.state.active().map(|s| (id.as_str(), s)))
    }
}

struct ArchivedRun {
    owner: SceneOwner,
    tasks: BTreeMap<String, Task>,
}

struct ResourceHold {
    owner: SceneOwner,
    step_id: String,
    expires: Instant,
    resources: &'static [SceneResource],
}

pub struct SceneTaskKernel {
    run: Option<Run>,
    previous: Option<ArchivedRun>,
    recovery: SceneRecovery,
    restart_release: Option<Instant>,
    restart_holds_pending: bool,
    // Owner changes are uncommon. Fail closed at the bound instead of evicting a replay barrier.
    retired_owners: Vec<SceneOwner>,
    retired_backends: BTreeSet<String>,
    hold: Option<ResourceHold>,
    last_time: Option<Instant>,
    released_at: Option<Instant>,
    boot: String,
    serial: u64,
}

impl Default for SceneTaskKernel {
    fn default() -> Self {
        Self {
            run: None,
            previous: None,
            recovery: SceneRecovery::default(),
            restart_release: None,
            restart_holds_pending: false,
            retired_owners: vec![],
            retired_backends: BTreeSet::new(),
            hold: None,
            last_time: None,
            released_at: None,
            boot: format!("scn-{}-", Uuid::new_v4()),
            serial: 0,
        }
    }
}

impl SceneTaskKernel {
    pub(super) fn attach_recovery(&mut self, path: &std::path::Path, now: Instant) -> Result<()> {
        if let Some(wait_ms) = self.recovery.attach(path)?
            && wait_ms > 0
        {
            // Only the fact that a renderer could still be executing crosses a restart.
            // Start one new conservative wait; do not reconstruct an old Instant.
            self.restart_release = Some(now + Duration::from_millis(wait_ms));
            self.restart_holds_pending = true;
        }
        Ok(())
    }

    pub(super) fn recovery(&mut self) -> &mut SceneRecovery {
        &mut self.recovery
    }

    pub(super) fn c1_recovery(&self) -> &SceneRecovery {
        &self.recovery
    }

    pub(super) fn check_restart_c1(&self, c1: &MotionExecutionKernel, now: Instant) -> Result<()> {
        if let Some(release) = self.restart_release {
            ensure!(now >= release, "scene_resources_busy");
            ensure!(
                c1.observed_since(release, now),
                "scene_observation_after_release_required"
            );
        }
        Ok(())
    }

    fn checkpoint(&mut self) -> Result<()> {
        if let Some(run) = &mut self.run {
            while let Some(id) = run.pending_stops.first().cloned() {
                if self.recovery.previous(&run.owner, &id)?.is_none() {
                    let mut task = Task::new(None, self.last_time.expect("cancel has a clock"));
                    task.stop();
                    if let Err(error) = self.recovery.insert(
                        &run.owner,
                        &id,
                        None,
                        &task.recovery_facts(None),
                        task.tracks_opportunity(&id),
                    ) {
                        // A prior opportunity or a full journal already prevents
                        // this key being admitted. A transient write failure must
                        // retain the cancel-before-create fence for the next retry.
                        if matches!(
                            error.to_string().as_str(),
                            "scene_task_conflict" | "scene_recovery_history_limit"
                        ) {
                            run.pending_stops.remove(&id);
                        }
                        return Err(error);
                    }
                    task.dirty = false;
                    run.tasks.insert(id.clone(), task);
                }
                run.pending_stops.remove(&id);
            }
        }
        let runs = self
            .run
            .iter_mut()
            .map(|r| (&r.owner, &mut r.tasks))
            .chain(self.previous.iter_mut().map(|r| (&r.owner, &mut r.tasks)));
        for (owner, tasks) in runs {
            for (id, task) in tasks.iter_mut().filter(|(_, task)| task.dirty) {
                let now = self.last_time.expect("a modified task has a Core clock");
                self.recovery.update(
                    owner,
                    id,
                    task.content_digest.as_deref(),
                    &task.recovery_facts(None),
                    task.may_hold(now),
                    task.tracks_opportunity(id),
                )?;
                task.dirty = false;
            }
        }
        Ok(())
    }

    fn changed_view(&mut self, owner: &SceneOwner, id: &str, now: Instant) -> Result<Value> {
        self.checkpoint()?;
        self.read_task(owner, id, now)
    }

    fn read_task(&self, owner: &SceneOwner, id: &str, now: Instant) -> Result<Value> {
        if let Some(task) = self.current(owner)?.tasks.get(id) {
            return Ok(task.view(id, now));
        }
        self.recovery
            .previous(owner, id)?
            .ok_or_else(|| anyhow!("scene_task_unknown"))
    }

    pub(super) fn advance_clock(&mut self, now: Instant) -> Result<()> {
        ensure!(
            self.last_time.is_none_or(|last| now >= last),
            "scene_clock_regressed"
        );
        let last = self.last_time.replace(now);
        if self.hold.as_ref().is_some_and(|hold| now >= hold.expires) {
            self.released_at = self.hold.take().map(|hold| hold.expires);
        }
        if let Some(run) = &mut self.run {
            for task in run.tasks.values_mut() {
                if let Some(uncertain) = &task.unconfirmed_step
                    && last.is_some_and(|t| t < uncertain.expires)
                    && now >= uncertain.expires
                {
                    task.dirty = true;
                    if matches!(task.state, TaskState::Unknown("scene_dependencies_changed")) {
                        task.stopping = None;
                    }
                }
                if let Some(step) = task.state.active()
                    && now >= step.expires
                {
                    self.released_at = Some(step.expires);
                }
                task.expire(now);
            }
        }
        Ok(())
    }

    fn advance(&mut self, now: Instant) -> Result<()> {
        self.advance_clock(now)?;
        if self.restart_holds_pending
            && let Some(release) = self.restart_release
            && now >= release
        {
            self.recovery.release_previous_holds()?;
            self.restart_holds_pending = false;
            self.released_at = Some(release);
        }
        self.checkpoint()
    }

    pub(super) fn stop_wave_id(&self, owner: &SceneOwner, id: &str) -> Result<Option<&str>> {
        Ok(self
            .current(owner)?
            .tasks
            .get(id)
            .and_then(|t| t.wave_to_reconcile()))
    }

    pub(super) fn active_wave_id(&self, owner: &SceneOwner) -> Result<Option<&str>> {
        Ok(self
            .current(owner)?
            .active()
            .and_then(|(_, s)| (s.skill.kind() == SceneSkillKind::Wave).then_some(s.id.as_str())))
    }

    fn current(&self, owner: &SceneOwner) -> Result<&Run> {
        let run = self
            .run
            .as_ref()
            .ok_or_else(|| anyhow!("scene_backend_unregistered"))?;
        ensure!(&run.owner == owner, "scene_owner_mismatch");
        Ok(run)
    }

    fn current_mut(&mut self, owner: &SceneOwner) -> Result<&mut Run> {
        self.current(owner)?;
        Ok(self.run.as_mut().expect("verified current run"))
    }

    fn hold_step(&mut self, owner: &SceneOwner, id: &str) -> Result<()> {
        let task = self.current(owner)?.task(id)?;
        if let Some(step) = task.state.active() {
            self.hold = Some(ResourceHold {
                owner: owner.clone(),
                step_id: step.id.clone(),
                expires: step.expires,
                resources: resources(step.skill.kind()),
            });
        }
        Ok(())
    }

    pub fn bind(
        &mut self,
        owner: &SceneOwner,
        predecessor: Option<&SceneOwner>,
        now: Instant,
    ) -> Result<Value> {
        self.bind_retiring(owner, predecessor, now, |_, _| {})
    }

    pub(super) fn bind_retiring(
        &mut self,
        owner: &SceneOwner,
        predecessor: Option<&SceneOwner>,
        now: Instant,
        retire: impl FnOnce(&SceneOwner, Option<&str>),
    ) -> Result<Value> {
        owner.validate()?;
        self.advance(now)?;
        let mut history = SceneHistory::default();
        if let Some(current) = &self.run {
            if &current.owner == owner {
                ensure!(
                    predecessor.is_none()
                        || self
                            .previous
                            .as_ref()
                            .is_some_and(|a| Some(&a.owner) == predecessor),
                    "scene_predecessor_mismatch"
                );
                return Ok(json!({"owner":owner.as_value(),"replay":true}));
            }
            ensure!(
                predecessor == Some(&current.owner),
                "scene_predecessor_mismatch"
            );
            ensure!(
                self.retired_owners.len() < MAX_OWNER_TRANSITIONS,
                "scene_owner_history_limit"
            );
            ensure!(
                !self.retired_owners.contains(owner)
                    && !self.retired_backends.contains(&owner.backend.instance_id),
                "scene_owner_retired"
            );
            retire(&current.owner, self.active_wave_id(&current.owner)?);
            let old = self.run.take().expect("checked current run");
            if old.owner.backend == owner.backend {
                history = old.history;
                history.new_owner_sample_required = true;
            } else {
                self.retired_backends
                    .insert(old.owner.backend.instance_id.clone());
            }
            let mut archived = BTreeMap::new();
            for (id, mut task) in old.tasks {
                task.stopping = None;
                if !task.state.is_terminal() {
                    task.dirty = true;
                }
                if let Some(step) = task.state.active() {
                    self.hold = Some(ResourceHold {
                        owner: old.owner.clone(),
                        step_id: step.id.clone(),
                        expires: step.expires,
                        resources: resources(step.skill.kind()),
                    });
                    task.remember_unconfirmed();
                    task.state = TaskState::Unknown("scene_owner_replaced");
                } else if !task.state.is_terminal() {
                    task.state = TaskState::Cancelled("scene_owner_replaced");
                }
                archived.insert(id, task);
            }
            self.retired_owners.push(old.owner.clone());
            self.previous = Some(ArchivedRun {
                owner: old.owner,
                tasks: archived,
            });
        } else {
            ensure!(predecessor.is_none(), "scene_predecessor_mismatch");
        }
        self.run = Some(Run {
            owner: owner.clone(),
            history,
            tasks: BTreeMap::new(),
            pending_stops: BTreeSet::new(),
        });
        self.checkpoint()?;
        Ok(json!({"owner":owner.as_value(),"replay":false}))
    }

    /// Reconcile only an interruption that C1 actually accepted for this exact request.
    /// C1 completion still requires a later scene observation and explicit effect validation.
    pub fn reconcile_c1(
        &mut self,
        current: &SceneOwner,
        c1: &MotionExecutionKernel,
        now: Instant,
    ) -> Result<()> {
        self.current(current)?;
        self.advance(now)?;
        let mut released = false;
        let run = self.run.as_mut().expect("verified current run");
        for task in run.tasks.values_mut() {
            if let Some(id) = task.wave_to_reconcile()
                && let Some(proof) = verified_interruption(c1, current, id, now)
            {
                released |= task.state.active().is_some();
                if self
                    .hold
                    .as_ref()
                    .is_some_and(|hold| hold.owner == *current && hold.step_id == id)
                {
                    self.hold = None;
                    released = true;
                }
                task.record_interruption(proof);
            }
        }
        // When only the scene backend changed, the same C1 renderer can acknowledge the old
        // stop. Inspect its retained task by exact owner and request; never release a new hold.
        if let Some(archive) = &mut self.previous
            && archive.owner.identity == current.identity
            && archive.owner.renderer == current.renderer
        {
            for task in archive.tasks.values_mut() {
                if let Some(id) = task.wave_to_reconcile()
                    && let Some(proof) = verified_interruption(c1, &archive.owner, id, now)
                {
                    if self
                        .hold
                        .as_ref()
                        .is_some_and(|hold| hold.owner == archive.owner && hold.step_id == id)
                    {
                        self.hold = None;
                        released = true;
                    }
                    task.record_interruption(proof);
                }
            }
        }
        if released {
            self.released_at = Some(now);
        }
        self.checkpoint()
    }

    pub fn recover(
        &mut self,
        current: &SceneOwner,
        previous: &SceneOwner,
        task_id: &str,
        now: Instant,
    ) -> Result<Value> {
        self.current(current)?;
        self.advance(now)?;
        scene_id(task_id)?;
        ensure!(
            current.identity == previous.identity && current.activity_id == previous.activity_id,
            "scene_owner_mismatch"
        );
        if current == previous
            && let Some(task) = self.current(current)?.tasks.get(task_id)
        {
            return Ok(task.read_only_view(task_id, now));
        }
        if let Some(archive) = self.previous.as_ref().filter(|a| &a.owner == previous) {
            let task = archive
                .tasks
                .get(task_id)
                .ok_or_else(|| anyhow!("scene_task_unknown"))?;
            return Ok(task.read_only_view(task_id, now));
        }
        let mut view = self
            .recovery
            .previous(previous, task_id)?
            .ok_or_else(|| anyhow!("scene_archive_unknown"))?;
        // Even after a second owner change, an outstanding original hold can
        // still live in this process. A restarted kernel has no such deadline.
        if let Some(hold) = &self.hold
            && &hold.owner == previous
            && view["unconfirmed_step"]["step_id"].as_str() == Some(hold.step_id.as_str())
        {
            view["unconfirmed_step"]["lease_remaining_ms"] =
                json!(remaining_hold_ms(hold.expires, now));
        }
        Ok(view)
    }

    pub fn observe(
        &mut self,
        owner: &SceneOwner,
        mut snapshot: SceneSnapshot,
        now: Instant,
    ) -> Result<Value> {
        self.current(owner)?;
        ensure!(
            owner.backend.instance_id == snapshot.scene_instance_id,
            "scene_backend_mismatch"
        );
        snapshot.validate()?;
        snapshot
            .entities
            .sort_by(|a, b| a.entity_id.cmp(&b.entity_id));
        self.advance(now)?;
        let run = self.current(owner)?;
        let new = run.history.check(&snapshot)?;
        let mut view = json!({"scene_instance_id":snapshot.scene_instance_id,"observation_seq":snapshot.observation_seq,
            "layout_revision":snapshot.layout_revision,"tick":snapshot.tick,"replay":!new});
        if !new {
            return Ok(view);
        }
        if let Some((id, step)) = run.active() {
            let goal = run.task(id)?.goal.as_ref().expect("active task has a goal");
            let last = run
                .history
                .latest
                .as_ref()
                .expect("an issued step has an observation");
            let dependencies = semantic_dependencies(&snapshot, goal);
            let changed = dependencies.as_deref().ok() != Some(step.skill.dependency_digest());
            let elapsed = now.duration_since(last.received.max(step.issued));
            let valid = if changed {
                validate_stopping_motion(&step.skill, &last.snapshot, &snapshot, elapsed)
            } else {
                validate_observed_motion(&step.skill, &last.snapshot, &snapshot, elapsed)
            };
            if let Err(error) = valid {
                let id = id.to_owned();
                self.hold_step(owner, &id)?;
                let task = self.current_mut(owner)?.task_mut(&id)?;
                task.remember_unconfirmed();
                task.state = TaskState::Unknown("scene_observed_motion_invalid");
                self.checkpoint()?;
                return Err(error);
            }
            if changed {
                let id = id.to_owned();
                let kind = step.skill.kind();
                view["revoked_step_id"] = json!(step.id);
                view["stop_required"] = json!(true);
                let mut previous = last.snapshot.clone();
                previous.robot = snapshot.robot;
                previous.tick = snapshot.tick;
                previous.observation_seq = snapshot.observation_seq;
                let stopping = StoppingMotion {
                    previous,
                    skill: step.skill.clone(),
                    target_removed: dependencies.is_err(),
                };
                let invalidated = InvalidatedStep {
                    step_id: step.id.clone(),
                    kind: kind_name(kind),
                    status: "unknown",
                    stopped_observation_seq: None,
                };
                self.hold_step(owner, &id)?;
                let task = self.current_mut(owner)?.task_mut(&id)?;
                task.remember_unconfirmed();
                task.invalidated.push(invalidated);
                task.effects = None;
                task.replan(dependencies.ok());
                if matches!(task.state, TaskState::Queued) {
                    task.stopping = Some(stopping);
                    if kind == SceneSkillKind::Wave {
                        // A still-unknown wave must never be performed twice. Only
                        // its C1 interruption (or a never-granted candidate) can resume.
                        task.state = TaskState::Unknown("scene_dependencies_changed");
                    }
                }
            }
        } else if let Some((id, task)) = run.tasks.iter().find(|(_, t)| t.stopping.is_some()) {
            let stop = task.stopping.as_ref().expect("selected a stopping task");
            let last = run
                .history
                .latest
                .as_ref()
                .expect("a stop has a previous sample");
            let elapsed = now.duration_since(last.received);
            let progress =
                super::scene_skill::validate_previous_stop_layout(&last.snapshot, &snapshot)
                    .and_then(|_| {
                        validate_stopping_motion(&stop.skill, &stop.previous, &snapshot, elapsed)
                    });
            let stationary =
                last.snapshot.robot == snapshot.robot && last.snapshot.tick == snapshot.tick;
            let can_settle = stationary
                && !elapsed.is_zero()
                && self.hold.is_none()
                && self.released_at.is_some_and(|floor| now >= floor)
                && matches!(task.state, TaskState::Queued);
            let id = id.clone();
            let task = self.current_mut(owner)?.task_mut(&id)?;
            if let Err(error) = progress {
                task.stopping = None;
                task.state = TaskState::Unknown("scene_observed_motion_invalid");
                self.checkpoint()?;
                return Err(error);
            }
            let stop = task.stopping.as_mut().expect("selected a stopping task");
            stop.previous.robot = snapshot.robot;
            stop.previous.tick = snapshot.tick;
            stop.previous.observation_seq = snapshot.observation_seq;
            stop.target_removed |= snapshot
                .entity(
                    &task
                        .goal
                        .as_ref()
                        .expect("stopping task goal")
                        .target_entity_id,
                )
                .is_none_or(|e| e.kind != super::scene_contract::EntityKind::Target);
            if can_settle {
                if stop.target_removed {
                    task.state = TaskState::Blocked("scene_target_missing");
                }
                task.invalidated
                    .last_mut()
                    .expect("stop has an invalidated step")
                    .stopped_observation_seq = Some(snapshot.observation_seq);
                task.stopping = None;
                task.interrupted_wave = None;
                task.unconfirmed_step = None;
            }
        }
        let run = self.current_mut(owner)?;
        // A selected target that disappears between two confirmed steps cannot be
        // replaced by a later entity reusing the same ID. Legacy manual goals may
        // still wait for their first target before they have issued any step.
        for task in run.tasks.values_mut() {
            if (task.issued > 0 || task.activity.is_some())
                && task.stopping.is_none()
                && matches!(task.state, TaskState::Queued)
                && task.goal.as_ref().is_some_and(|goal| {
                    snapshot
                        .entity(&goal.target_entity_id)
                        .is_none_or(|e| e.kind != super::scene_contract::EntityKind::Target)
                })
            {
                task.state = TaskState::Blocked("scene_target_missing");
                task.effects = None;
                task.dirty = true;
            }
        }
        run.history.accept(snapshot, now);
        self.checkpoint()?;
        Ok(view)
    }

    fn insert_task(
        &mut self,
        owner: &SceneOwner,
        id: &str,
        mut task: Task,
        now: Instant,
    ) -> Result<Value> {
        ensure!(
            self.current(owner)?.tasks.len() < MAX_SCENE_TASKS,
            "scene_task_history_limit"
        );
        // Reserve and persist before publishing this logical key in memory. A
        // full journal or failed write cannot create an executable orphan.
        self.recovery.insert(
            owner,
            id,
            task.content_digest.as_deref(),
            &task.recovery_facts(None),
            task.tracks_opportunity(id),
        )?;
        task.dirty = false;
        let view = task.view(id, now);
        self.current_mut(owner)?.tasks.insert(id.to_owned(), task);
        Ok(view)
    }

    pub(super) fn activity_for_c1_step(
        &self,
        identity: &super::CompanionIdentity,
        renderer: &super::RendererBinding,
        id: &str,
    ) -> Option<(&str, &ActivitySceneCreate)> {
        let run = self
            .run
            .as_ref()
            .filter(|r| r.owner.identity.matches(identity) && &r.owner.renderer == renderer)?;
        let (task_id, step) = run.active()?;
        if step.id != id || !step.c1_prepared || step.skill.kind() != SceneSkillKind::Wave {
            return None;
        }
        Some((task_id, run.tasks.get(task_id)?.activity.as_ref()?))
    }

    pub(super) fn activity_request(
        &self,
        owner: &SceneOwner,
        id: &str,
    ) -> Result<Option<&ActivitySceneCreate>> {
        Ok(self
            .current(owner)?
            .tasks
            .get(id)
            .and_then(|t| t.activity.as_ref()))
    }

    pub(super) fn create_activity(
        &mut self,
        request: &ActivitySceneCreate,
        rig: &ExecutionRig,
        now: Instant,
    ) -> Result<Value> {
        let owner = &request.owner;
        self.current(owner)?;
        self.advance(now)?;
        let id = request.task_id();
        let content = request.content_digest();
        if let Some(task) = self.current(owner)?.tasks.get(&id) {
            if let Some(original) = &task.content_digest {
                ensure!(original == &content, "scene_task_conflict");
                return Ok(task.view(&id, now));
            }
            // An explicit stop can overtake the teaching create. Seal the first
            // late content onto its tombstone; it does not acquire any resource.
            ensure!(
                task.goal.is_none() && task.state.is_terminal(),
                "scene_task_conflict"
            );
            let task = self.current_mut(owner)?.task_mut(&id)?;
            task.content_digest = Some(content);
            task.activity = Some(request.clone());
            task.budget = request.budget();
            return self.changed_view(owner, &id, now);
        }
        if let Some(view) = self.recovery.opportunity(owner, &id, &content, true)? {
            return Ok(view);
        }
        if request.requires_wave() {
            super::MotionIntent::Named("wave").check_rig(rig)?;
        }
        let current = self.current(owner)?;
        ensure!(
            current.tasks.len() < MAX_SCENE_TASKS,
            "scene_task_history_limit"
        );
        let goal = request.resolve(&current.history.fresh(now)?.snapshot)?.goal;
        let mut task = Task::new(Some(goal), now);
        task.budget = request.budget();
        task.deadline = now + Duration::from_millis(task.budget.timeout_ms);
        task.activity = Some(request.clone());
        task.content_digest = Some(content);
        self.insert_task(owner, &id, task, now)
    }

    pub fn create(
        &mut self,
        current: &SceneOwner,
        intent: &SceneTaskIntent,
        now: Instant,
    ) -> Result<Value> {
        self.current(current)?;
        ensure!(current == &intent.owner, "scene_owner_mismatch");
        scene_id(&intent.task_id)?;
        intent.goal.validate()?;
        self.advance(now)?;
        let run = self.current_mut(current)?;
        if let Some(existing) = run.tasks.get_mut(&intent.task_id) {
            ensure!(existing.activity.is_none(), "scene_task_conflict");
            if let Some(goal) = &existing.goal {
                ensure!(goal == &intent.goal, "scene_task_conflict");
                return Ok(existing.view(&intent.task_id, now));
            }
            existing.goal = Some(intent.goal.clone());
            existing.content_digest = Some(manual_digest(&intent.goal));
            existing.dirty = true;
            return self.changed_view(current, &intent.task_id, now);
        }
        let content = manual_digest(&intent.goal);
        if let Some(view) = self
            .recovery
            .manual_replay(current, &intent.task_id, &content)?
        {
            return Ok(view);
        }
        let mut task = Task::new(Some(intent.goal.clone()), now);
        task.content_digest = Some(content);
        self.insert_task(current, &intent.task_id, task, now)
    }

    pub fn status(&mut self, current: &SceneOwner, id: &str, now: Instant) -> Result<Value> {
        self.current(current)?;
        scene_id(id)?;
        self.advance(now)?;
        self.read_task(current, id, now)
    }

    pub fn cancel(&mut self, current: &SceneOwner, id: &str, now: Instant) -> Result<Value> {
        self.current(current)?;
        scene_id(id)?;
        self.advance_clock(now)?;
        let run = self.current(current)?;
        if let Some(task) = run.tasks.get(id) {
            if task.state.is_terminal() && task.stopping.is_none() {
                return self.changed_view(current, id, now);
            }
            self.hold_step(current, id)?;
        } else {
            let run = self.current_mut(current)?;
            ensure!(
                run.pending_stops.contains(id)
                    || run.tasks.len() + run.pending_stops.len() < MAX_SCENE_TASKS,
                "scene_task_history_limit"
            );
            run.pending_stops.insert(id.to_owned());
            return self.changed_view(current, id, now);
        }
        self.current_mut(current)?.task_mut(id)?.stop();
        self.changed_view(current, id, now)
    }

    /// A C1 request-scoped stop may retire only its already prepared scene wave.
    pub(crate) fn cancel_c1_request(
        &mut self,
        current: &SceneOwner,
        request_id: &str,
        now: Instant,
    ) -> Result<()> {
        self.current(current)?;
        self.advance_clock(now)?;
        let task_id = self.current(current)?.active().and_then(|(id, step)| {
            (step.c1_prepared && step.skill.kind() == SceneSkillKind::Wave && step.id == request_id)
                .then(|| id.to_owned())
        });
        if let Some(id) = task_id {
            self.cancel(current, &id, now)?;
        }
        Ok(())
    }

    pub fn current_owner(&self) -> Option<&SceneOwner> {
        self.run.as_ref().map(|run| &run.owner)
    }

    pub(super) fn owner_observed_snapshot(&self, owner: &SceneOwner) -> Option<&SceneSnapshot> {
        let history = &self.current(owner).ok()?.history;
        if history.new_owner_sample_required { return None; }
        Some(&history.latest.as_ref()?.snapshot)
    }

    pub fn accepted_snapshot(&self, current: &SceneOwner) -> Result<Option<&SceneSnapshot>> {
        Ok(self
            .current(current)?
            .history
            .latest
            .as_ref()
            .map(|o| &o.snapshot))
    }

    pub fn accepted_observation_time(&self, current: &SceneOwner) -> Result<Option<Instant>> {
        Ok(self
            .current(current)?
            .history
            .latest
            .as_ref()
            .map(|o| o.received))
    }

    pub(super) fn unclaimed_wave_stopped(&mut self, owner: &SceneOwner, id: &str) -> Result<()> {
        if let Some(task) = self.current_mut(owner)?.tasks.values_mut().find(|t| {
            t.interrupted_wave.as_deref() == Some(id)
                && t.stopping.is_some()
                && matches!(t.state, TaskState::Unknown("scene_dependencies_changed"))
        }) {
            task.state = TaskState::Queued;
            task.interrupted_wave = None;
            task.unconfirmed_step = None;
            task.invalidated
                .last_mut()
                .expect("invalidated wave")
                .status = "not_executed";
            task.dirty = true;
        }
        self.checkpoint()
    }

    pub(super) fn remember_c1_receipt(&mut self, owner: &SceneOwner, view: &Value) -> Result<()> {
        let Some(request) = view["request_id"].as_str() else {
            return Ok(());
        };
        let receipt = &view["last_receipt"];
        if receipt["source"] != "browser_renderer_report" {
            return Ok(());
        }
        let facts = json!({"step_id":request,"execution_id":view["execution_id"],
            "receipt_seq":receipt["receipt_seq"],"status":receipt["status"],"source":"browser_renderer_report"});
        let run = self.current_mut(owner)?;
        if let Some(task) = run
            .tasks
            .values_mut()
            .find(|task| task.wave_to_reconcile() == Some(request))
        {
            if task.last_c1_receipt.as_ref() != Some(&facts) {
                task.last_c1_receipt = Some(facts);
                task.dirty = true;
            }
        }
        self.checkpoint()
    }

    pub(super) fn active_deadline(&self, owner: &SceneOwner, id: &str) -> Result<Instant> {
        self.current(owner)?
            .task(id)?
            .state
            .active()
            .map(|step| step.expires)
            .ok_or_else(|| anyhow!("scene_step_mismatch"))
    }

    pub fn active_step(&mut self, current: &SceneOwner, now: Instant) -> Result<Option<Value>> {
        self.current(current)?;
        self.advance(now)?;
        Ok(self
            .current(current)?
            .active()
            .map(|(_, step)| step.view(now)))
    }

    pub fn preempt(&mut self, current: &SceneOwner, now: Instant) -> Result<Vec<Value>> {
        self.current(current)?;
        self.advance_clock(now)?;
        let ids: Vec<_> = self
            .current(current)?
            .tasks
            .iter()
            .filter(|(_, t)| !t.state.is_terminal() || t.stopping.is_some())
            .map(|(id, _)| id.clone())
            .collect();
        let mut stopped = Vec::with_capacity(ids.len());
        for id in ids {
            self.hold_step(current, &id)?;
            let task = self.current_mut(current)?.task_mut(&id)?;
            task.stop();
            stopped.push(task.view(&id, now));
        }
        // Every in-memory authority is retired before the first fallible write.
        self.checkpoint()?;
        Ok(stopped)
    }

    /// The adapter records the C1 candidate creation under both locks, before exposing a
    /// wave grant. A retried preparation can no longer roll back a delivered candidate.
    pub(crate) fn mark_wave_prepared(
        &mut self,
        current: &SceneOwner,
        id: &str,
        step_id: &str,
        now: Instant,
    ) -> Result<Value> {
        self.current(current)?;
        self.advance(now)?;
        let task = self.current_mut(current)?.task_mut(id)?;
        let TaskState::Awaiting(step) = &mut task.state else {
            return Err(anyhow!("scene_step_mismatch"));
        };
        ensure!(
            step.id == step_id && step.skill.kind() == SceneSkillKind::Wave,
            "scene_step_mismatch"
        );
        step.c1_prepared = true;
        self.changed_view(current, id, now)
    }

    /// Runs only under the adapter's C1 + scene locks, before any response or C1 grant.
    pub(crate) fn reject_undelivered_step(
        &mut self,
        current: &SceneOwner,
        id: &str,
        step_id: &str,
        now: Instant,
    ) -> Result<Value> {
        self.current(current)?;
        self.advance(now)?;
        let run = self.current(current)?;
        let step = run
            .task(id)?
            .state
            .active()
            .ok_or_else(|| anyhow!("scene_step_mismatch"))?;
        ensure!(
            step.id == step_id
                && !step.c1_prepared
                && step.skill.kind() == SceneSkillKind::Wave
                && run
                    .history
                    .latest
                    .as_ref()
                    .is_some_and(|o| o.snapshot.observation_seq == step.seq),
            "scene_step_mismatch"
        );
        let task = self.current_mut(current)?.task_mut(id)?;
        task.state = TaskState::Blocked("scene_wave_prepare_failed");
        self.changed_view(current, id, now)
    }

    /// A fresh observation from the same C1 renderer contradicted the authorized root
    /// during this wave. Retain it even if a later observation returns to the start pose.
    pub(crate) fn reject_wave_root(
        &mut self,
        current: &SceneOwner,
        step_id: &str,
        now: Instant,
    ) -> Result<Value> {
        self.current(current)?;
        self.advance_clock(now)?;
        let (id, step) = self
            .current(current)?
            .active()
            .ok_or_else(|| anyhow!("scene_step_mismatch"))?;
        ensure!(
            step.id == step_id && step.c1_prepared && step.skill.kind() == SceneSkillKind::Wave,
            "scene_step_mismatch"
        );
        let id = id.to_owned();
        self.hold_step(current, &id)?;
        let task = self.current_mut(current)?.task_mut(&id)?;
        task.remember_unconfirmed();
        task.state = TaskState::Unknown("scene_c1_root_mismatch");
        self.changed_view(current, &id, now)
    }

    fn issued_by_this_kernel(&self, id: &str) -> bool {
        id.strip_prefix(&self.boot)
            .and_then(|s| s.parse::<u64>().ok())
            .is_some_and(|n| n > 0 && n <= self.serial)
    }

    /// Used before an ordinary motion when the host has no matching authenticated scene scope.
    /// An old locally issued ID can never become an ordinary C1 request.
    pub fn competing_motion_blocked(
        &mut self,
        requested_c1_id: &str,
        now: Instant,
    ) -> Result<bool> {
        self.advance(now)?;
        Ok(self.issued_by_this_kernel(requested_c1_id)
            || self.restart_holds_pending
            || self.hold.is_some()
            || self.run.as_ref().is_some_and(|run| {
                run.active().is_some()
                    || run
                        .tasks
                        .values()
                        .any(|t| t.stopping.is_some() && !t.state.is_terminal())
            }))
    }

    pub fn motion_admission_blocked(
        &mut self,
        current: &SceneOwner,
        requested_c1_id: &str,
        now: Instant,
    ) -> Result<bool> {
        self.current(current)?;
        self.advance(now)?;
        if let Some((_, step)) = self.current(current)?.active()
            && step.id == requested_c1_id
            && step.c1_prepared
            && step.expires.saturating_duration_since(now)
                >= Duration::from_millis(step.skill.duration_ms())
            && step.skill.kind() == SceneSkillKind::Wave
        {
            return Ok(false);
        }
        self.competing_motion_blocked(requested_c1_id, now)
    }

    pub fn resource_blocked(
        &mut self,
        current: &SceneOwner,
        requested: &[SceneResource],
        now: Instant,
    ) -> Result<bool> {
        self.current(current)?;
        self.advance(now)?;
        ensure!(
            !requested.is_empty()
                && requested.len() <= 4
                && requested
                    .iter()
                    .enumerate()
                    .all(|(i, r)| !requested[..i].contains(r)),
            "scene_resource_set"
        );
        let run = self.current(current)?;
        Ok(self.restart_holds_pending
            || self
                .hold
                .as_ref()
                .is_some_and(|h| !scene_resources_compatible(h.resources, requested))
            || run
                .tasks
                .values()
                .any(|t| t.stopping.is_some() && !t.state.is_terminal())
            || run.active().is_some_and(|(_, s)| {
                !scene_resources_compatible(resources(s.skill.kind()), requested)
            }))
    }

    pub fn claim(&mut self, current: &SceneOwner, id: &str, now: Instant) -> Result<Value> {
        self.current(current)?;
        scene_id(id)?;
        self.advance(now)?;
        let run = self.current(current)?;
        let task = run.task(id)?;
        match task.state {
            TaskState::Awaiting(_) | TaskState::Completed => return Ok(task.view(id, now)),
            TaskState::Queued => {}
            _ => return Err(anyhow!("scene_task_terminal")),
        }
        ensure!(
            run.active().is_none()
                && self.hold.is_none()
                && !self.restart_holds_pending
                && !run
                    .tasks
                    .values()
                    .any(|t| t.stopping.is_some() && !t.state.is_terminal()),
            "scene_resources_busy"
        );
        let observation = run.history.fresh(now)?;
        ensure!(
            self.released_at
                .is_none_or(|floor| observation.received >= floor),
            "scene_observation_after_release_required"
        );
        let goal = task.goal.as_ref().expect("queued task has goal");
        let snapshot = &observation.snapshot;
        let result = semantic_dependencies(snapshot, goal);
        let digest = match result {
            Ok(digest) => digest,
            Err(_) => return self.block(current, id, "scene_target_missing", now),
        };
        if task.issued >= task.budget.max_steps {
            return self.block(current, id, "scene_step_budget", now);
        }
        let changed = task.dependencies.as_ref().is_some_and(|old| old != &digest);
        if changed && task.replans >= task.budget.max_replans {
            return self.block(current, id, "scene_replan_budget", now);
        }
        let compiled = compile_next_skill(snapshot, goal);
        // Only an actual compiler invocation contributes to this count.
        self.current_mut(current)?.task_mut(id)?.compile_calls += 1;
        let run = self.current(current)?;
        let task = run.task(id)?;
        let snapshot = &run.history.fresh(now)?.snapshot;
        let goal = task.goal.as_ref().expect("queued task has goal");
        let skill = match compiled {
            Ok(result) => result,
            Err(error) => match error.to_string().as_str() {
                "scene_path_blocked" => return self.block(current, id, "scene_path_blocked", now),
                "scene_target_missing" => {
                    return self.block(current, id, "scene_target_missing", now);
                }
                _ => return Err(error),
            },
        };
        let seq = snapshot.observation_seq;
        let tick = snapshot.tick;
        let layout = snapshot.layout_revision;
        let effects = observed_effects(snapshot, goal)?;
        let Some(skill) = skill else {
            ensure!(
                !goal.wave && effects["arrived"] == true && effects["facing"] == true,
                "scene_step_effect_pending"
            );
            let task = self.current_mut(current)?.task_mut(id)?;
            task.effects = Some(effects);
            task.state = TaskState::Completed;
            return self.changed_view(current, id, now);
        };
        validate_scene_step(&skill, snapshot, goal)?;
        ensure!(
            skill.dependency_digest() == digest,
            "scene_step_dependencies"
        );
        let duration = Duration::from_millis(skill.duration_ms());
        if task.deadline.saturating_duration_since(now) <= duration {
            return self.block(current, id, "scene_task_deadline", now);
        }
        let lease = (duration + SCENE_STEP_MARGIN).min(MAX_SCENE_STEP_LEASE);
        let expires = (now + lease).min(task.deadline);
        self.serial = self
            .serial
            .checked_add(1)
            .ok_or_else(|| anyhow!("scene_step_id_exhausted"))?;
        let step_id = format!("{}{}", self.boot, self.serial);
        let task = self.current_mut(current)?.task_mut(id)?;
        if changed {
            task.replans += 1;
        }
        task.dependencies = Some(digest);
        task.issued += 1;
        task.effects = Some(effects);
        task.state = TaskState::Awaiting(Step {
            id: step_id,
            skill,
            seq,
            tick,
            layout,
            issued: now,
            expires,
            c1_prepared: false,
        });
        self.changed_view(current, id, now)
    }

    fn block(
        &mut self,
        current: &SceneOwner,
        id: &str,
        reason: &'static str,
        now: Instant,
    ) -> Result<Value> {
        let task = self.current_mut(current)?.task_mut(id)?;
        task.state = TaskState::Blocked(reason);
        self.changed_view(current, id, now)
    }

    pub fn finish_spatial(
        &mut self,
        current: &SceneOwner,
        id: &str,
        step_id: &str,
        now: Instant,
    ) -> Result<Value> {
        self.finish(current, id, step_id, None, now)
    }

    pub fn finish_wave(
        &mut self,
        current: &SceneOwner,
        id: &str,
        step_id: &str,
        c1: &MotionExecutionKernel,
        now: Instant,
    ) -> Result<Value> {
        self.finish(current, id, step_id, Some(c1), now)
    }

    fn finish(
        &mut self,
        current: &SceneOwner,
        id: &str,
        step_id: &str,
        c1: Option<&MotionExecutionKernel>,
        now: Instant,
    ) -> Result<Value> {
        self.current(current)?;
        scene_id(id)?;
        scene_id(step_id)?;
        self.advance(now)?;
        let run = self.current(current)?;
        let task = run.task(id)?;
        if task.prefix.iter().any(|proof| proof.step_id == step_id) {
            return Ok(task.view(id, now));
        }
        ensure!(!task.state.is_terminal(), "scene_task_terminal");
        let step = task
            .state
            .active()
            .filter(|step| step.id == step_id)
            .ok_or_else(|| anyhow!("scene_step_mismatch"))?;
        let observation = run.history.fresh(now)?;
        let snapshot = &observation.snapshot;
        let goal = task.goal.as_ref().expect("issued step has goal");
        let kind = step.skill.kind();
        let c1_fact = if kind == SceneSkillKind::Wave {
            let c1 = c1.ok_or_else(|| anyhow!("scene_wave_receipt_required"))?;
            let proof = confirmed_wave(c1, current, step, now)?;
            ensure!(
                snapshot.observation_seq > step.seq
                    && observation.received >= proof.completed
                    && snapshot.tick == step.tick,
                "scene_step_effect_pending"
            );
            Some(proof)
        } else {
            ensure!(c1.is_none(), "scene_step_kind");
            ensure!(
                snapshot.observation_seq > step.seq
                    && snapshot.tick > step.tick
                    && step_effect(&step.skill, snapshot, goal)?,
                "scene_step_effect_pending"
            );
            None
        };
        ensure!(
            semantic_dependencies(snapshot, goal)? == step.skill.dependency_digest(),
            "scene_step_dependencies"
        );
        let effects = observed_effects(snapshot, goal)?;
        let attained = effects["arrived"] == true && effects["facing"] == true;
        if kind == SceneSkillKind::Wave {
            ensure!(attained, "scene_step_effect_pending");
        }
        let finished = attained && (!goal.wave || kind == SceneSkillKind::Wave);
        let (target, revision) = step.skill.target_binding();
        let fact = StepFact {
            target_entity_id: target.to_owned(),
            target_revision: revision,
            step_id: step.id.clone(),
            kind: kind_name(kind),
            source: if kind == SceneSkillKind::Wave {
                "c1_renderer_completed"
            } else {
                "accepted_scene_observation"
            },
            observation_seq: snapshot.observation_seq,
            tick: snapshot.tick,
            layout_revision: snapshot.layout_revision,
            c1_receipt_seq: c1_fact.as_ref().map(|p| p.receipt_seq),
            c1_execution_id: c1_fact.map(|p| p.execution_id),
        };
        let task = self.current_mut(current)?.task_mut(id)?;
        task.prefix.push(fact);
        task.effects = Some(effects);
        task.state = if finished {
            TaskState::Completed
        } else {
            TaskState::Queued
        };
        self.changed_view(current, id, now)
    }
}

fn observed_effects(snapshot: &SceneSnapshot, goal: &SceneGoal) -> Result<Value> {
    let facts = scene_effects(snapshot, goal)?;
    let target = snapshot
        .entity(&goal.target_entity_id)
        .ok_or_else(|| anyhow!("scene_target_missing"))?;
    Ok(
        json!({"target_entity_id":target.entity_id,"target_revision":target.revision,"arrived":facts.arrived,"facing":facts.facing,"observation_seq":snapshot.observation_seq,
        "tick":snapshot.tick,"layout_revision":snapshot.layout_revision,"source":"accepted_scene_observation"}),
    )
}

fn c1_status(
    c1: &MotionExecutionKernel,
    owner: &SceneOwner,
    id: &str,
    now: Instant,
) -> Result<Value> {
    let contract = ExecutionRig::contract_for_rig_version(&owner.renderer.rig_version)
        .ok_or_else(|| anyhow!("scene_wave_receipt_required"))?;
    let data = json!({"contract_version":contract,"expected_identity":owner.identity.as_value(),"renderer":owner.renderer,"request_id":id});
    c1.status(&owner.identity, &data, now)
        .map_err(|_| anyhow!("scene_wave_receipt_required"))
}

fn verified_interruption(
    c1: &MotionExecutionKernel,
    owner: &SceneOwner,
    id: &str,
    now: Instant,
) -> Option<VerifiedInterruption> {
    let view = c1_status(c1, owner, id, now).ok()?;
    let receipt = &view["last_receipt"];
    if view["action"] != "wave"
        || view["status"] != "interrupted"
        || view["request_id"] != id
        || receipt["status"] != "interrupted"
        || receipt["source"] != "browser_renderer_report"
    {
        return None;
    }
    Some(VerifiedInterruption {
        step_id: id.to_owned(),
        source: "c1_renderer_interrupted",
        reason: receipt["reason"].as_str()?.to_owned(),
        c1_execution_id: view["execution_id"].as_str()?.to_owned(),
        c1_receipt_seq: receipt["receipt_seq"].as_u64().filter(|&seq| seq > 0)?,
    })
}

struct ConfirmedWave {
    completed: Instant,
    execution_id: String,
    receipt_seq: u64,
}

/// No public constructor or wire flag can mint a completion. The matching C1 kernel record
/// supplies both the action name and the original monotonic receipt time.
fn confirmed_wave(
    c1: &MotionExecutionKernel,
    owner: &SceneOwner,
    step: &Step,
    now: Instant,
) -> Result<ConfirmedWave> {
    let status = c1_status(c1, owner, &step.id, now)?;
    let completed = c1
        .sequence_completed_at(&owner.identity, &owner.renderer, &step.id)
        .ok_or_else(|| anyhow!("scene_wave_receipt_required"))?;
    ensure!(
        status["action"] == "wave"
            && status["request_id"] == step.id
            && status["status"] == "completed"
            && status["last_receipt"]["status"] == "completed"
            && status["last_receipt"]["source"] == "browser_renderer_report"
            && completed >= step.issued
            && completed < step.expires
            && completed <= now,
        "scene_wave_receipt_required"
    );
    let execution = status["execution_id"]
        .as_str()
        .ok_or_else(|| anyhow!("scene_wave_receipt_required"))?;
    let receipt_seq = status["last_receipt"]["receipt_seq"]
        .as_u64()
        .filter(|&n| n > 0)
        .ok_or_else(|| anyhow!("scene_wave_receipt_required"))?;
    Ok(ConfirmedWave {
        completed,
        execution_id: execution.to_owned(),
        receipt_seq,
    })
}

#[cfg(test)]
#[path = "scene_task_tests.rs"]
mod tests;
