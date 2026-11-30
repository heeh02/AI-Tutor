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
use super::scene_skill::{
    SceneSkill, SceneSkillKind, compile_next_skill, scene_effects, semantic_dependencies,
    step_effect, validate_observed_motion, validate_scene_step,
};

pub const SCENE_TASK_LIFETIME: Duration = Duration::from_secs(60);
pub const SCENE_OBSERVATION_FRESHNESS: Duration = Duration::from_secs(2);
pub const MAX_SCENE_STEP_LEASE: Duration = Duration::from_secs(5);
pub const SCENE_STEP_MARGIN: Duration = Duration::from_secs(2);
pub const MAX_SCENE_STEPS: usize = 64;
pub const MAX_SCENE_REPLANS: usize = 4;
pub const MAX_SCENE_TASKS: usize = 64;
const MAX_OWNER_TRANSITIONS: usize = 128;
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

impl UnconfirmedStep {
    fn view(&self, now: Instant) -> Value {
        json!({"step_id":self.id,"kind":kind_name(self.kind),"status":"unknown",
            "lease_remaining_ms":self.expires.saturating_duration_since(now).as_millis() as u64})
    }
}

#[derive(Serialize)]
struct StepFact {
    step_id: String,
    kind: &'static str,
    source: &'static str,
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
        if let Some(id) = &self.interrupted_wave {
            out["c1_request_id"] = json!(id);
        }
        out
    }

    fn replan(&mut self, digest: Option<String>) {
        self.dependencies = digest;
        if self.replans >= MAX_SCENE_REPLANS {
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

    fn record_interruption(&mut self, proof: VerifiedInterruption) {
        self.state = TaskState::Cancelled("scene_wave_interrupted");
        self.interrupted_wave = None;
        self.unconfirmed_step = None;
        self.verified_interruption = Some(proof);
    }

    fn expire(&mut self, now: Instant) {
        if let Some(step) = self.state.active() {
            if now >= step.expires {
                self.remember_unconfirmed();
                self.state = TaskState::Unknown("scene_step_lease_expired");
            }
        } else if matches!(self.state, TaskState::Queued) && now >= self.deadline {
            self.state = TaskState::Blocked("scene_task_deadline");
        }
    }
}

struct Observation {
    snapshot: SceneSnapshot,
    received: Instant,
}

#[derive(Default)]
struct SceneHistory {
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
        let observation = self
            .latest
            .as_ref()
            .ok_or_else(|| anyhow!("scene_observation_required"))?;
        ensure!(
            now.checked_duration_since(observation.received)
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
}

impl Run {
    fn task(&self, id: &str) -> Result<&Task> {
        self.tasks
            .get(id)
            .ok_or_else(|| anyhow!("scene_task_unknown"))
    }
    fn task_mut(&mut self, id: &str) -> Result<&mut Task> {
        self.tasks
            .get_mut(id)
            .ok_or_else(|| anyhow!("scene_task_unknown"))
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
    fn advance(&mut self, now: Instant) -> Result<()> {
        ensure!(
            self.last_time.is_none_or(|last| now >= last),
            "scene_clock_regressed"
        );
        self.last_time = Some(now);
        if self.hold.as_ref().is_some_and(|hold| now >= hold.expires) {
            self.released_at = self.hold.take().map(|hold| hold.expires);
        }
        if let Some(run) = &mut self.run {
            for task in run.tasks.values_mut() {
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
            let old = self.run.take().expect("checked current run");
            if old.owner.backend == owner.backend {
                history = old.history;
            } else {
                self.retired_backends
                    .insert(old.owner.backend.instance_id.clone());
            }
            let mut archived = BTreeMap::new();
            for (id, mut task) in old.tasks {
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
        });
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
        Ok(())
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
        let archive = self
            .previous
            .as_ref()
            .filter(|a| &a.owner == previous)
            .ok_or_else(|| anyhow!("scene_archive_unknown"))?;
        archive
            .tasks
            .get(task_id)
            .map(|task| task.view(task_id, now))
            .ok_or_else(|| anyhow!("scene_task_unknown"))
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
        let view = json!({"scene_instance_id":snapshot.scene_instance_id,"observation_seq":snapshot.observation_seq,
            "layout_revision":snapshot.layout_revision,"tick":snapshot.tick,"replay":!new});
        if !new {
            return Ok(view);
        }
        if let Some((id, step)) = run.active() {
            let task = run.task(id)?;
            let goal = task.goal.as_ref().expect("active task has a goal");
            let last = run
                .history
                .latest
                .as_ref()
                .expect("step issued on an accepted observation");
            let dependencies = semantic_dependencies(&snapshot, goal);
            if dependencies.as_deref().ok() != Some(step.skill.dependency_digest()) {
                let id = id.to_owned();
                let uncertain = step.skill.kind() == SceneSkillKind::Wave
                    || snapshot.tick != last.snapshot.tick
                    || snapshot.robot != last.snapshot.robot;
                self.hold_step(owner, &id)?;
                let task = self.current_mut(owner)?.task_mut(&id)?;
                if uncertain {
                    task.remember_unconfirmed();
                    task.state = TaskState::Unknown("scene_dependencies_changed");
                } else if let Ok(digest) = dependencies {
                    task.replan(Some(digest));
                } else {
                    task.state = TaskState::Blocked("scene_target_missing");
                }
            } else {
                let elapsed = now.duration_since(last.received.max(step.issued));
                if let Err(error) =
                    validate_observed_motion(&step.skill, &last.snapshot, &snapshot, elapsed)
                {
                    let id = id.to_owned();
                    self.hold_step(owner, &id)?;
                    let task = self.current_mut(owner)?.task_mut(&id)?;
                    task.remember_unconfirmed();
                    task.state = TaskState::Unknown("scene_observed_motion_invalid");
                    return Err(error);
                }
            }
        }
        self.current_mut(owner)?.history.accept(snapshot, now);
        Ok(view)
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
            let goal = existing.goal.get_or_insert_with(|| intent.goal.clone());
            ensure!(goal == &intent.goal, "scene_task_conflict");
            return Ok(existing.view(&intent.task_id, now));
        }
        ensure!(
            run.tasks.len() < MAX_SCENE_TASKS,
            "scene_task_history_limit"
        );
        let task = Task::new(Some(intent.goal.clone()), now);
        let view = task.view(&intent.task_id, now);
        run.tasks.insert(intent.task_id.clone(), task);
        Ok(view)
    }

    pub fn status(&mut self, current: &SceneOwner, id: &str, now: Instant) -> Result<Value> {
        self.current(current)?;
        scene_id(id)?;
        self.advance(now)?;
        Ok(self.current(current)?.task(id)?.view(id, now))
    }

    pub fn cancel(&mut self, current: &SceneOwner, id: &str, now: Instant) -> Result<Value> {
        self.current(current)?;
        scene_id(id)?;
        self.advance(now)?;
        let run = self.current(current)?;
        if let Some(task) = run.tasks.get(id) {
            if task.state.is_terminal() {
                return Ok(task.view(id, now));
            }
            self.hold_step(current, id)?;
        } else {
            ensure!(
                run.tasks.len() < MAX_SCENE_TASKS,
                "scene_task_history_limit"
            );
        }
        let task = self
            .current_mut(current)?
            .tasks
            .entry(id.to_owned())
            .or_insert_with(|| Task::new(None, now));
        if task.state.active().is_some() {
            task.remember_unconfirmed();
            task.state = TaskState::Cancelled("scene_stopped_without_receipt");
        } else {
            task.state = TaskState::Cancelled("scene_stopped");
        }
        Ok(task.view(id, now))
    }

    /// A C1 request-scoped stop may retire only its already prepared scene wave.
    pub(crate) fn cancel_c1_request(
        &mut self,
        current: &SceneOwner,
        request_id: &str,
        now: Instant,
    ) -> Result<()> {
        self.current(current)?;
        self.advance(now)?;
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
        self.advance(now)?;
        let ids: Vec<_> = self
            .current(current)?
            .tasks
            .iter()
            .filter(|(_, t)| !t.state.is_terminal())
            .map(|(id, _)| id.clone())
            .collect();
        ids.iter().map(|id| self.cancel(current, id, now)).collect()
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
        Ok(task.view(id, now))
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
        Ok(task.view(id, now))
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
        self.advance(now)?;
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
        Ok(task.view(&id, now))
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
            || self.hold.is_some()
            || self.run.as_ref().is_some_and(|run| run.active().is_some()))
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
        Ok(self
            .hold
            .as_ref()
            .is_some_and(|h| !scene_resources_compatible(h.resources, requested))
            || self.current(current)?.active().is_some_and(|(_, s)| {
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
            run.active().is_none() && self.hold.is_none(),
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
        if task.issued >= MAX_SCENE_STEPS {
            return self.block(current, id, "scene_step_budget", now);
        }
        let changed = task.dependencies.as_ref().is_some_and(|old| old != &digest);
        if changed && task.replans >= MAX_SCENE_REPLANS {
            return self.block(current, id, "scene_replan_budget", now);
        }
        let skill = match compile_next_skill(snapshot, goal) {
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
            return Ok(task.view(id, now));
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
        Ok(task.view(id, now))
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
        Ok(task.view(id, now))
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
        let fact = StepFact {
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
        Ok(task.view(id, now))
    }
}

fn observed_effects(snapshot: &SceneSnapshot, goal: &SceneGoal) -> Result<Value> {
    let facts = scene_effects(snapshot, goal)?;
    Ok(
        json!({"arrived":facts.arrived,"facing":facts.facing,"observation_seq":snapshot.observation_seq,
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
