//! C2 v1 activity starts. A POST receipt identifies the intent. A current state
//! snapshot independently identifies the visible activity before drafts move.
use crate::api::request;
use crate::companion_activity::ActivityKind;
use crate::model::{local_activity_owner, session_learner};
use crate::recording_draft::{RecordingDraft, MAX_DRAFT_CHARS};
use crate::submission_recovery::{tab_get, tab_remove, tab_set, RecoveryError};
use serde_json::{json, Value};
use std::{cell::Cell, rc::Rc};

pub(crate) const CHECKPOINT_PREFIX: &str = "tutor.activity-start.tab.v1/";

/// A new browsing context may receive a copy of its opener's sessionStorage.
/// Keep the independent typed draft as a read-only backup, without its POST intent.
pub(crate) fn detached_checkpoint(raw: &str) -> Option<String> {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return Some(raw.to_owned());
    };
    if value["schema"] != 1 || value["mode"] != "pending" {
        return Some(raw.to_owned());
    }
    if value["typed"] == "" {
        return None;
    }
    Some(
        json!({"schema":1,"mode":"held","namespace":value["namespace"],
        "learner_id":value["learner_id"],"epoch":value["epoch"],"typed":value["typed"]})
        .to_string(),
    )
}
const START_PATH: &str = "/api/activities/start";
const CONTRACT: &str = "c2_activity_start_v1";

/// The frozen v1 advertisement permits the seven-field start and same-nonce replay.
pub fn available(data: &Value) -> bool {
    let cap = &data["capabilities"]["activity_start"];
    cap["available"].as_bool() == Some(true) && cap["contract_version"].as_str() == Some(CONTRACT)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartDrafts {
    pub typed: String,
    pub typed_reviewed: bool,
    pub transcript: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Profile {
    namespace: String,
    learner: String,
}

impl Profile {
    fn checkpoint_key(&self, epoch: i64) -> String {
        format!(
            "{CHECKPOINT_PREFIX}{}",
            json!([self.namespace, self.learner, epoch])
        )
    }

    fn read(data: &Value) -> Option<(Self, i64)> {
        let session = &data["session"];
        let learner = session_learner(data);
        let namespace = session["namespace"].as_str()?;
        if !matches!(namespace, "real" | "simulator") || learner["namespace"] != namespace {
            return None;
        }
        Some((
            Self {
                namespace: namespace.into(),
                learner: identifier(&learner["learner_id"])?,
            },
            nonnegative(&learner["epoch"])?,
        ))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Instance {
    session: String,
    activity: String,
}

impl Instance {
    fn read(value: &Value) -> Option<Self> {
        Some(Self {
            session: identifier(&value["session_id"])?,
            activity: identifier(&value["activity_id"])?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Current {
    profile: Profile,
    epoch: i64,
    instance: Instance,
    generation: i64,
    kind: Option<String>,
    status: String,
}

impl Current {
    fn read(data: &Value) -> Option<Self> {
        let (profile, epoch) = Profile::read(data)?;
        let session = &data["session"];
        Some(Self {
            profile,
            epoch,
            instance: Instance::read(session)?,
            generation: nonnegative(&session["generation"])?,
            kind: session["activity_kind"].as_str().map(str::to_owned),
            status: session["status"]
                .as_str()
                .filter(|status| !status.is_empty())?
                .to_owned(),
        })
    }

    fn remains_current(&self, now: &Self) -> bool {
        self.profile == now.profile
            && self.epoch == now.epoch
            && self.instance == now.instance
            && self.kind == now.kind
            && self.generation <= now.generation
            && now.status != "finished"
    }
}

fn identifier(value: &Value) -> Option<String> {
    let id = value.as_str()?;
    (!id.is_empty() && id.len() <= 80).then(|| id.to_owned())
}

fn nonnegative(value: &Value) -> Option<i64> {
    value.as_i64().filter(|n| *n >= 0)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Intent {
    origin: Current,
    kind: ActivityKind,
    nonce: String,
}

impl Intent {
    fn body(&self) -> Value {
        json!({
            "namespace": self.origin.profile.namespace,
            "learner_id": self.origin.profile.learner,
            "learner_epoch": self.origin.epoch,
            "expected_current_session_id": self.origin.instance.session,
            "expected_generation": self.origin.generation,
            "client_submission_id": self.nonce,
            "activity_kind": self.kind.id(),
        })
    }

    fn receipt(&self, value: &Value) -> Option<Instance> {
        let nested = &value["session"];
        let result = Instance::read(value)?;
        if value["namespace"] != self.origin.profile.namespace
            || value["learner_id"] != self.origin.profile.learner
            || value["learner_epoch"].as_i64() != Some(self.origin.epoch)
            || value["activity_kind"] != self.kind.id()
            || value["client_submission_id"] != self.nonce
            || !value["replayed"].is_boolean()
            || result.session == self.origin.instance.session
            || result.activity == self.origin.instance.activity
            || nested["session_id"] != result.session
            || nested["activity_kind"] != self.kind.id()
        {
            return None;
        }
        // The proposal abbreviates the nested session; the actual Store
        // includes these fields. If present, every copy must agree.
        for key in ["namespace", "learner_id", "activity_id"] {
            if nested.get(key).is_some_and(|field| field != &value[key]) {
                return None;
            }
        }
        Some(result)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartAttempt {
    intent: Intent,
    attempt: u64,
    dispatch: Rc<Cell<bool>>,
}

// The owner can retire a cloned, not-yet-polled Yew future. Replacing or
// dropping a pending intent revokes its queued transport as well as its reply.
struct DispatchPermit(Rc<Cell<bool>>);

impl DispatchPermit {
    fn new() -> Self {
        Self(Rc::new(Cell::new(true)))
    }
}

impl Drop for DispatchPermit {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

pub enum StartResponse {
    Received(Result<(u16, Value), String>),
    Skipped,
}

impl From<Result<(u16, Value), String>> for StartResponse {
    fn from(response: Result<(u16, Value), String>) -> Self {
        Self::Received(response)
    }
}

pub async fn post(attempt: &StartAttempt) -> StartResponse {
    post_with(attempt, |body| request(START_PATH, "POST", Some(body))).await
}

async fn post_with<F: std::future::Future<Output = Result<(u16, Value), String>>>(
    attempt: &StartAttempt,
    send: impl FnOnce(Value) -> F,
) -> StartResponse {
    if !attempt.dispatch.replace(false) {
        return StartResponse::Skipped;
    }
    send(attempt.intent.body()).await.into()
}

fn new_nonce() -> Option<String> {
    crate::submission_recovery::random_id("activity")
}

#[derive(Debug, PartialEq, Eq)]
enum Phase {
    Posting(u64),
    Unknown,
    AwaitingState(Instance),
}

struct Pending {
    intent: Intent,
    drafts: StartDrafts,
    dispatch: DispatchPermit,
    phase: Phase,
    candidate: Option<Instance>,
    last_generation: i64,
    retried: bool,
}

impl Pending {
    /// Workstation may publish its single cancellation bump on the old
    /// session before the transaction publishes the new one.
    fn track(&mut self, current: &Current) -> bool {
        let source = &self.intent.origin;
        if current.profile != source.profile || current.epoch != source.epoch {
            return false;
        }
        if !self.retried
            && self.dispatch.0.get()
            && (current.instance != source.instance || current.generation != source.generation)
        {
            // A fresh intention still in the local queue cannot have caused a
            // server-side generation bump or a newly visible session.
            return false;
        }
        if current.instance == source.instance {
            let cancellation = source.generation.checked_add(1) == Some(current.generation)
                && matches!(current.status.as_str(), "idle" | "finished");
            if self.candidate.is_some()
                || current.generation < self.last_generation
                || (current.generation != source.generation && !cancellation)
                || current.kind != source.kind
            {
                return false;
            }
        } else {
            if current.instance.session == source.instance.session
                || current.instance.activity == source.instance.activity
                || current.kind.as_deref() != Some(self.intent.kind.id())
                || current.status == "finished"
                || self.candidate.as_ref().is_some_and(|candidate| {
                    candidate != &current.instance || current.generation < self.last_generation
                })
                || matches!(&self.phase, Phase::AwaitingState(expected) if expected != &current.instance)
            {
                return false;
            }
            self.candidate = Some(current.instance.clone());
        }
        self.last_generation = current.generation;
        true
    }
}

#[derive(Debug)]
pub struct StartedActivity {
    pub kind: ActivityKind,
    pub drafts: StartDrafts,
    intent: Intent,
    instance: Instance,
}

struct Held {
    profile: Profile,
    epoch: i64,
    drafts: StartDrafts,
    // Only the handoff just proved by a receipt and a state may auto-restore.
    claim: Option<Claim>,
}

struct Claim {
    nonce: String,
    current: Current,
}

#[derive(Default)]
pub struct ActivityStart {
    sequence: u64,
    active: Option<Pending>,
    held: Vec<Held>,
    error: Option<String>,
    journal: bool,
    loaded_key: Option<String>,
    last_checkpoint: Option<(String, String)>,
}

impl ActivityStart {
    // A reviewed/mixed draft can refer to a source that is later withdrawn.
    // Only unsubmitted, independently typed words enter this tab checkpoint.
    fn safe_text(drafts: &StartDrafts) -> &str {
        if !drafts.typed_reviewed && drafts.typed.chars().count() <= MAX_DRAFT_CHARS {
            &drafts.typed
        } else {
            ""
        }
    }

    fn checkpoint(&self, profile: &Profile, epoch: i64) -> Option<Value> {
        if let Some(p) = self
            .active
            .as_ref()
            .filter(|p| &p.intent.origin.profile == profile && p.intent.origin.epoch == epoch)
        {
            let source = &p.intent.origin;
            let candidate = p
                .candidate
                .as_ref()
                .map(|i| json!({"session_id":i.session,"activity_id":i.activity}));
            return Some(
                json!({"schema":1,"mode":"pending","namespace":profile.namespace,"learner_id":profile.learner,"epoch":epoch,
                "intent":p.intent.body(),"origin_activity_id":source.instance.activity,"origin_kind":source.kind,"origin_status":source.status,
                "candidate":candidate,"last_generation":p.last_generation,"typed":Self::safe_text(&p.drafts)}),
            );
        }
        self.held.iter().find(|h| &h.profile==profile && h.epoch==epoch).map(|h| {
            json!({"schema":1,"mode":"held","namespace":profile.namespace,"learner_id":profile.learner,"epoch":epoch,"typed":Self::safe_text(&h.drafts)})
        })
    }

    fn persist(&mut self, profile: &Profile, epoch: i64) -> Result<(), RecoveryError> {
        let key = profile.checkpoint_key(epoch);
        match self.checkpoint(profile, epoch) {
            Some(value) => {
                let raw = value.to_string();
                if self
                    .last_checkpoint
                    .as_ref()
                    .is_some_and(|(k, v)| k == &key && v == &raw)
                {
                    return Ok(());
                }
                tab_set(&key, &raw)?;
                self.last_checkpoint = Some((key, raw));
            }
            None => {
                tab_remove(&key)?;
                self.last_checkpoint = None;
            }
        }
        Ok(())
    }

    fn sync(&mut self, profile: &Profile, epoch: i64) {
        if self.journal && self.persist(profile, epoch).is_err() {
            self.error = Some("本机恢复记录无法更新。请保留此页面并核对当前活动。".into());
        }
    }

    fn load_checkpoint(&mut self, data: &Value) -> bool {
        if !cfg!(target_arch = "wasm32") || !available(data) {
            return true;
        }
        let Some((profile, epoch)) = Profile::read(data) else {
            return true;
        };
        let key = profile.checkpoint_key(epoch);
        if self.loaded_key.as_ref() == Some(&key) || self.active.is_some() {
            return true;
        }
        self.loaded_key = Some(key.clone());
        self.journal = true;
        if self
            .held
            .iter()
            .any(|h| h.profile == profile && h.epoch == epoch)
        {
            return true;
        }
        match tab_get(&key) {
            Ok(Some(raw)) => {
                let valid = serde_json::from_str(&raw)
                    .ok()
                    .is_some_and(|v| self.reopen(&profile, epoch, &v));
                if valid {
                    self.last_checkpoint = Some((key, raw));
                } else {
                    self.held.push(Held {
                        profile: profile.clone(),
                        epoch,
                        drafts: StartDrafts::default(),
                        claim: None,
                    });
                    self.error = Some(
                        "原活动的本机记录无法核验。请核对当前活动，重新选择后才能开始。".into(),
                    );
                }
            }
            Ok(None) => {}
            Err(_) => {
                self.loaded_key = None;
                self.error =
                    Some("无法读取此标签页的活动恢复记录。请允许本机存储后再开始。".into());
                return false;
            }
        }
        true
    }

    fn reopen(&mut self, profile: &Profile, epoch: i64, value: &Value) -> bool {
        if self.active.is_some()
            || value["schema"] != 1
            || value["namespace"] != profile.namespace
            || value["learner_id"] != profile.learner
            || value["epoch"] != epoch
        {
            return false;
        }
        let Some(text) = value["typed"]
            .as_str()
            .filter(|s| s.chars().count() <= MAX_DRAFT_CHARS)
        else {
            return false;
        };
        let drafts = StartDrafts {
            typed: text.to_owned(),
            ..Default::default()
        };
        if value["mode"] == "held" {
            self.held.push(Held {
                profile: profile.clone(),
                epoch,
                drafts,
                claim: None,
            });
            return true;
        }
        if value["mode"] != "pending" {
            return false;
        }
        let parsed = (|| {
            let wire = &value["intent"];
            let nonce = wire["client_submission_id"].as_str().filter(|s| {
                !s.is_empty()
                    && s.len() <= 96
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
            })?;
            let source = Current {
                profile: profile.clone(),
                epoch,
                instance: Instance {
                    session: identifier(&wire["expected_current_session_id"])?,
                    activity: identifier(&value["origin_activity_id"])?,
                },
                generation: nonnegative(&wire["expected_generation"])?,
                kind: value["origin_kind"].as_str().map(str::to_owned),
                status: identifier(&value["origin_status"])?,
            };
            let intent = Intent {
                origin: source,
                nonce: nonce.into(),
                kind: ActivityKind::from_id(wire["activity_kind"].as_str()?)?,
            };
            if &intent.body() != wire {
                return None;
            }
            let candidate = if value["candidate"].is_null() {
                None
            } else {
                Some(Instance::read(&value["candidate"])?)
            };
            if candidate.as_ref().is_some_and(|i| {
                i.session == intent.origin.instance.session
                    || i.activity == intent.origin.instance.activity
            }) {
                return None;
            }
            let last_generation = nonnegative(&value["last_generation"])?;
            Some((intent, candidate, last_generation))
        })();
        let Some((intent, candidate, last_generation)) = parsed else {
            return false;
        };
        let dispatch = DispatchPermit::new();
        dispatch.0.set(false);
        // On reload every previously dispatched start is uncertain. Even a
        // cached target cannot move a draft without a fresh same-nonce receipt.
        self.active = Some(Pending {
            intent,
            drafts,
            dispatch,
            phase: Phase::Unknown,
            candidate,
            last_generation,
            retried: true,
        });
        true
    }

    pub fn pending(&self) -> bool {
        self.active.is_some()
    }

    pub fn uncertain(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|p| p.phase == Phase::Unknown)
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn pending_drafts(&self, data: &Value) -> Option<&StartDrafts> {
        let pending = self.active.as_ref()?;
        let (profile, epoch) = Profile::read(data)?;
        (pending.intent.origin.profile == profile && pending.intent.origin.epoch == epoch)
            .then_some(&pending.drafts)
    }

    pub fn held_drafts(&self, data: &Value) -> Option<&StartDrafts> {
        let (profile, epoch) = Profile::read(data)?;
        self.held
            .iter()
            .find(|entry| entry.profile == profile && entry.epoch == epoch)
            .map(|entry| &entry.drafts)
    }

    pub fn dismiss_held(&mut self, data: &Value) -> bool {
        let Some((profile, epoch)) = Profile::read(data) else {
            return false;
        };
        let Some(index) = self
            .held
            .iter()
            .position(|entry| entry.profile == profile && entry.epoch == epoch)
        else {
            return false;
        };
        self.held.remove(index);
        self.error = None;
        self.sync(&profile, epoch);
        true
    }

    pub fn begin(
        &mut self,
        data: &Value,
        kind: ActivityKind,
        drafts: StartDrafts,
    ) -> Option<StartAttempt> {
        if !self.load_checkpoint(data) {
            return None;
        }
        let attempt = self.begin_with(data, kind, drafts, new_nonce)?;
        self.journal = true;
        let origin = &attempt.intent.origin;
        if self.persist(&origin.profile, origin.epoch).is_err() {
            self.active = None;
            self.error =
                Some("浏览器未能保存活动恢复记录。请允许本机存储，原稿仍在输入框中。".into());
            return None;
        }
        Some(attempt)
    }

    fn begin_with(
        &mut self,
        data: &Value,
        kind: ActivityKind,
        drafts: StartDrafts,
        nonce: impl FnOnce() -> Option<String>,
    ) -> Option<StartAttempt> {
        if self.pending() || !available(data) {
            return None;
        }
        let Some(origin) = Current::read(data).filter(|origin| origin.generation < i64::MAX) else {
            self.error = Some("当前档案或活动身份不完整，请刷新。".into());
            return None;
        };
        if self
            .held
            .iter()
            .any(|entry| entry.profile == origin.profile && entry.epoch == origin.epoch)
        {
            self.error = Some("请先核对之前开始活动时保留的草稿。".into());
            return None;
        }
        let Some(nonce) = nonce() else {
            self.error = Some("无法生成活动开始编号，请检查浏览器连接。".into());
            return None;
        };
        let generation = origin.generation;
        let intent = Intent {
            origin,
            nonce,
            kind,
        };
        self.sequence = self.sequence.wrapping_add(1);
        let dispatch = DispatchPermit::new();
        let attempt = StartAttempt {
            intent: intent.clone(),
            attempt: self.sequence,
            dispatch: Rc::clone(&dispatch.0),
        };
        self.active = Some(Pending {
            intent,
            drafts,
            dispatch,
            phase: Phase::Posting(self.sequence),
            candidate: None,
            last_generation: generation,
            retried: false,
        });
        self.error = None;
        Some(attempt)
    }

    /// Called only on an explicit retry. Its local attempt changes while all
    /// seven wire fields, including the original generation and nonce, survive.
    pub fn retry(&mut self, data: &Value) -> Option<StartAttempt> {
        if !self.uncertain() || !available(data) {
            return None;
        }
        let _ = self.observe(data);
        let pending = self.active.as_mut()?;
        self.sequence = self.sequence.wrapping_add(1);
        pending.phase = Phase::Posting(self.sequence);
        pending.retried = true;
        pending.dispatch = DispatchPermit::new();
        self.error = None;
        Some(StartAttempt {
            intent: pending.intent.clone(),
            attempt: self.sequence,
            dispatch: Rc::clone(&pending.dispatch.0),
        })
    }

    /// The user ends local waiting while the server result remains unknown.
    /// Reviewing this backup is a separate explicit action, even for empty text.
    pub fn park_unknown(&mut self, data: &Value) -> bool {
        let Some(pending) = self.active.as_ref() else {
            return false;
        };
        if pending.phase != Phase::Unknown
            || !Profile::read(data).is_some_and(|(profile, epoch)| {
                profile == pending.intent.origin.profile && epoch == pending.intent.origin.epoch
            })
        {
            return false;
        }
        let Some(pending) = self.active.take() else {
            return false;
        };
        let profile = pending.intent.origin.profile;
        let epoch = pending.intent.origin.epoch;
        self.held.push(Held {
            profile: profile.clone(),
            epoch,
            drafts: pending.drafts,
            claim: None,
        });
        self.error = Some("已停止等待。活动开始结果仍待核对，原稿已保留。".into());
        self.sync(&profile, epoch);
        true
    }

    /// Only accepted whole-state polls enter here. No POST is issued by polling.
    pub fn observe(&mut self, data: &Value) -> Option<StartedActivity> {
        self.load_checkpoint(data);
        let owner = self
            .active
            .as_ref()
            .map(|p| (p.intent.origin.profile.clone(), p.intent.origin.epoch));
        let started = self.observe_current(data);
        if let Some((profile, epoch)) = owner {
            self.sync(&profile, epoch);
        }
        started
    }

    fn observe_current(&mut self, data: &Value) -> Option<StartedActivity> {
        let has_claim = self.held.iter().any(|held| held.claim.is_some());
        if self.active.is_none() && !has_claim {
            return None;
        }
        let current = Current::read(data);
        if has_claim {
            // A caller may defer the handoff until its own editor reset. Leaving
            // and returning to this instance must also revoke this last ticket.
            self.held.retain_mut(|held| {
                if let Some(claim) = &mut held.claim {
                    if let Some(now) = current
                        .as_ref()
                        .filter(|now| claim.current.remains_current(now))
                    {
                        claim.current.generation = now.generation;
                    } else {
                        held.claim = None;
                        return held.drafts != StartDrafts::default();
                    }
                }
                true
            });
        }
        let pending = self.active.as_mut()?;
        if !current.as_ref().is_some_and(|now| pending.track(now)) {
            self.retire(
                current.as_ref(),
                "档案或活动已变化，请核对当前活动和原草稿。".into(),
            );
            return None;
        }
        let Phase::AwaitingState(instance) = &pending.phase else {
            return None;
        };
        if pending.candidate.as_ref() != Some(instance) {
            return None;
        }
        let instance = instance.clone();
        let current = current?;
        let pending = self.active.take()?;
        self.held.push(Held {
            profile: pending.intent.origin.profile.clone(),
            epoch: pending.intent.origin.epoch,
            drafts: pending.drafts.clone(),
            claim: Some(Claim {
                nonce: pending.intent.nonce.clone(),
                current,
            }),
        });
        self.error = None;
        Some(StartedActivity {
            kind: pending.intent.kind,
            drafts: pending.drafts,
            intent: pending.intent,
            instance,
        })
    }

    pub fn complete(
        &mut self,
        attempt: &StartAttempt,
        response: impl Into<StartResponse>,
        data: &Value,
    ) -> Option<StartedActivity> {
        let outcome = self.apply_response(attempt, response.into(), data);
        self.sync(&attempt.intent.origin.profile, attempt.intent.origin.epoch);
        outcome
    }

    fn apply_response(
        &mut self,
        attempt: &StartAttempt,
        response: StartResponse,
        data: &Value,
    ) -> Option<StartedActivity> {
        let StartResponse::Received(response) = response else {
            return None;
        };
        let pending = self.active.as_ref()?;
        if pending.phase != Phase::Posting(attempt.attempt)
            || pending.intent != attempt.intent
            || !Rc::ptr_eq(&pending.dispatch.0, &attempt.dispatch)
        {
            return None;
        }
        pending.dispatch.0.set(false);
        let _ = self.observe(data);
        let pending = self.active.as_mut()?;
        match response {
            Ok((status, value)) if (200..300).contains(&status) => {
                if let Some(instance) = pending.intent.receipt(&value) {
                    pending.phase = Phase::AwaitingState(instance);
                    return self.observe(data);
                }
                self.error = Some("活动开始回执无法核对，请用同一编号核对结果。".into());
            }
            Ok((status, value)) => {
                let detail = value["detail"]
                    .as_str()
                    .or_else(|| value["error"].as_str())
                    .unwrap_or("活动开始结果待核对。")
                    .to_owned();
                // A failed retry cannot establish whether its earlier POST was
                // committed. Keep its nonce even if this retry gets a 4xx.
                if (400..500).contains(&status)
                    && !matches!(status, 408 | 425 | 429)
                    && !pending.retried
                {
                    self.retire(Current::read(data).as_ref(), detail);
                    return None;
                }
                self.error = Some(detail);
            }
            Err(error) => self.error = Some(error),
        }
        pending.phase = Phase::Unknown;
        None
    }

    fn retire(&mut self, current: Option<&Current>, detail: String) {
        let Some(pending) = self.active.take() else {
            return;
        };
        let origin = &pending.intent.origin;
        let drafts_still_on_source = pending.candidate.is_none()
            && current.is_some_and(|now| {
                now.profile == origin.profile && now.instance == origin.instance
            });
        if !drafts_still_on_source && pending.drafts != StartDrafts::default() {
            self.held.push(Held {
                profile: origin.profile.clone(),
                epoch: origin.epoch,
                drafts: pending.drafts,
                claim: None,
            });
        }
        self.error = Some(detail);
    }

    /// Called after the normal owner reset. A collision leaves both originals
    /// in the profile's read-only recovery area and preserves both newer slots.
    pub fn restore(
        &mut self,
        started: &StartedActivity,
        data: &Value,
        typed: &mut String,
        recording: &mut RecordingDraft,
    ) -> bool {
        // Once these words enter a sendable editor, an older durable backup
        // must not revive them after later submission and source withdrawal.
        if self.journal
            && self.held.iter().any(|h| {
                h.claim
                    .as_ref()
                    .is_some_and(|claim| claim.nonce == started.intent.nonce)
            })
        {
            let key = started
                .intent
                .origin
                .profile
                .checkpoint_key(started.intent.origin.epoch);
            if tab_remove(&key).is_err() {
                self.error = Some("无法关闭本机活动备份，请保留此页并检查浏览器存储。".into());
                return false;
            }
            self.last_checkpoint = None;
        }
        let restored = self.restore_drafts(started, data, typed, recording);
        self.sync(&started.intent.origin.profile, started.intent.origin.epoch);
        restored
    }

    fn restore_drafts(
        &mut self,
        started: &StartedActivity,
        data: &Value,
        typed: &mut String,
        recording: &mut RecordingDraft,
    ) -> bool {
        let Some(index) = self.held.iter().position(|entry| {
            entry.profile == started.intent.origin.profile
                && entry.epoch == started.intent.origin.epoch
                && entry
                    .claim
                    .as_ref()
                    .is_some_and(|claim| claim.nonce == started.intent.nonce)
        }) else {
            return false;
        };
        let held = &mut self.held[index];
        // Consume this authorization even if a newer edit or owner wins.
        let Some(claim) = held.claim.take() else {
            return false;
        };
        if !Current::read(data).is_some_and(|now| claim.current.remains_current(&now)) {
            self.error = Some("档案或活动已变化，请核对当前活动和原草稿。".into());
            if held.drafts == StartDrafts::default() {
                self.held.remove(index);
            }
            return false;
        }
        if held.drafts == StartDrafts::default() {
            self.held.remove(index);
            return true;
        }
        if !typed.is_empty()
            || !recording.restore_activity_transcript(
                &started.instance.session,
                &local_activity_owner(data),
                held.drafts.transcript.as_deref(),
            )
        {
            self.error = Some("活动草稿仍保留，请核对当前输入。".into());
            return false;
        }
        let drafts = self.held.remove(index).drafts;
        if drafts.typed_reviewed && !drafts.typed.is_empty() {
            recording.mark_reviewed_text();
        }
        *typed = drafts.typed;
        if !typed.is_empty() {
            recording.edited();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording_draft::ReviewKind;

    fn state(sid: &str, aid: &str, kind: &str, generation: i64) -> Value {
        json!({
            "capabilities": {"activity_start": {"available": true, "contract_version": CONTRACT}},
            "learners": [{"namespace":"simulator", "learner_id":"child", "epoch":3}],
            "session": {"namespace":"simulator", "learner_id":"child", "session_id":sid,
                "activity_id":aid, "activity_kind":kind, "generation":generation, "status":"idle"},
        })
    }

    fn origin() -> Value {
        state("before", "activity-before", "unknown", 7)
    }

    fn destination() -> Value {
        state("story-one", "activity-one", "story", 0)
    }

    fn drafts() -> StartDrafts {
        StartDrafts {
            typed_reviewed: false,
            typed: "  我自己写的\n下一行  ".into(),
            transcript: Some(" 让小鲸鱼去找月亮\n".into()),
        }
    }

    fn begin(
        flow: &mut ActivityStart,
        src: &Value,
        saved: StartDrafts,
        nonce: &str,
    ) -> StartAttempt {
        let attempt = flow
            .begin_with(src, ActivityKind::Story, saved, || Some(nonce.into()))
            .unwrap();
        // These return-order tests inject the response to a dispatched POST.
        assert!(attempt.dispatch.replace(false));
        attempt
    }

    fn receipt(attempt: &StartAttempt, dest: &Value, replayed: bool) -> Value {
        let session = &dest["session"];
        json!({
            "namespace":session["namespace"], "learner_id":session["learner_id"],
            "learner_epoch":3, "session_id":session["session_id"], "activity_id":session["activity_id"],
            "activity_kind":session["activity_kind"], "client_submission_id":attempt.intent.nonce,
            "replayed":replayed, "session":session,
        })
    }

    fn completed(flow: &mut ActivityStart, saved: StartDrafts) -> StartedActivity {
        let attempt = begin(flow, &origin(), saved, "id-one");
        let dest = destination();
        flow.complete(&attempt, Ok((200, receipt(&attempt, &dest, false))), &dest)
            .unwrap()
    }

    #[test]
    fn legacy_or_malformed_advertisement_and_ambiguous_or_missing_identity_create_no_attempt() {
        for cap in [
            Value::Null,
            json!(true),
            json!({"available":true}),
            json!({"available":true,"contract_version":"v2"}),
            json!({"available":"true","contract_version":CONTRACT}),
            json!({"available":false,"contract_version":CONTRACT}),
        ] {
            let mut state = origin();
            state["capabilities"]["activity_start"] = cap;
            assert!(!available(&state));
            assert!(ActivityStart::default()
                .begin_with(&state, ActivityKind::Story, drafts(), || panic!(
                    "unsupported UI must not request a nonce"
                ))
                .is_none());
        }
        for key in [
            "namespace",
            "session_id",
            "learner_id",
            "activity_id",
            "generation",
            "status",
        ] {
            let mut state = origin();
            state["session"].as_object_mut().unwrap().remove(key);
            assert!(ActivityStart::default()
                .begin_with(&state, ActivityKind::Story, drafts(), || panic!(
                    "missing origin must not request a nonce"
                ))
                .is_none());
        }
        for epoch in [Value::Null, json!(-1), json!("3")] {
            let mut state = origin();
            state["learners"][0]["epoch"] = epoch;
            assert!(Current::read(&state).is_none());
        }
        let mut state = origin();
        let duplicate = state["learners"][0].clone();
        state["learners"].as_array_mut().unwrap().push(duplicate);
        assert!(Current::read(&state).is_none());
    }

    #[test]
    fn body_has_exact_e_contract_fields_and_draft_text_never_enters_start() {
        let mut flow = ActivityStart::default();
        let request = begin(&mut flow, &origin(), drafts(), "unique-test-nonce");
        assert_eq!(START_PATH, "/api/activities/start");
        assert_eq!(
            request.intent.body(),
            json!({
                "namespace":"simulator", "learner_id":"child", "learner_epoch":3,
                "expected_current_session_id":"before", "expected_generation":7,
                "client_submission_id":"unique-test-nonce", "activity_kind":"story",
            })
        );
        assert_eq!(flow.pending_drafts(&origin()), Some(&drafts()));
        assert!(flow
            .begin_with(
                &origin(),
                ActivityKind::Curiosity,
                StartDrafts::default(),
                || panic!("double click cannot allocate another nonce")
            )
            .is_none());
        assert!(flow.retry(&origin()).is_none());
    }

    #[test]
    fn an_ack_first_waits_for_the_exact_new_instance_before_restoring_each_original_once() {
        let mut flow = ActivityStart::default();
        let req = begin(&mut flow, &origin(), drafts(), "one");
        let dest = destination();
        assert!(flow
            .complete(&req, Ok((200, receipt(&req, &dest, false))), &origin())
            .is_none());
        let mut cancel = origin();
        cancel["session"]["generation"] = json!(8);
        assert!(flow.observe(&cancel).is_none());
        assert!(flow.pending() && !flow.uncertain());
        let started = flow.observe(&dest).unwrap();
        assert_eq!(started.kind, ActivityKind::Story);
        assert_eq!(started.drafts, drafts());
        assert!(flow.observe(&dest).is_none());
        let mut recording = RecordingDraft::default();
        recording.observe("story-one", &local_activity_owner(&dest), 0, "zh");
        let mut typed = String::new();
        assert!(flow.restore(&started, &dest, &mut typed, &mut recording));
        assert_eq!(typed, drafts().typed);
        assert_eq!(
            recording.review(ReviewKind::Transcript),
            drafts().transcript.as_deref()
        );
        typed.clear();
        recording.dismiss(ReviewKind::Transcript);
        assert!(!flow.restore(&started, &dest, &mut typed, &mut recording));
        assert!(typed.is_empty() && recording.review(ReviewKind::Transcript).is_none());
    }

    #[test]
    fn poll_first_and_lost_response_require_explicit_same_nonce_replay_even_after_later_turns() {
        let mut flow = ActivityStart::default();
        let first = begin(&mut flow, &origin(), drafts(), "stable");
        let mut dest = destination();
        assert!(flow.observe(&dest).is_none());
        assert!(flow.pending() && !flow.uncertain());
        assert!(flow
            .complete(&first, Err("response lost".into()), &dest)
            .is_none());
        assert!(flow.uncertain());
        dest["session"]["generation"] = json!(2);
        assert!(flow.observe(&dest).is_none());
        assert!(flow.uncertain());
        let retry = flow.retry(&dest).unwrap();
        assert_eq!(retry.intent.body(), first.intent.body());
        assert_ne!(retry.attempt, first.attempt);
        assert!(flow.retry(&dest).is_none());
        assert!(flow
            .complete(&first, Ok((200, receipt(&first, &dest, false))), &dest)
            .is_none());
        assert!(flow.pending() && !flow.uncertain());
        let started = flow
            .complete(&retry, Ok((200, receipt(&retry, &dest, true))), &dest)
            .unwrap();
        assert_eq!(started.drafts, drafts());
        assert!(flow
            .complete(&retry, Ok((200, receipt(&retry, &dest, true))), &dest)
            .is_none());
    }

    #[test]
    fn invalid_receipts_never_bind_the_kind_or_enqueue_second_sessions() {
        for (path, bad) in [
            ("/namespace", json!("real")),
            ("/learner_id", json!("another")),
            ("/learner_epoch", json!(4)),
            ("/session_id", json!("before")),
            ("/activity_id", json!("activity-before")),
            ("/activity_kind", json!("故事")),
            ("/client_submission_id", json!("wrong")),
            ("/replayed", json!("false")),
            ("/session/session_id", json!("elsewhere")),
            ("/session/activity_kind", json!("play")),
            ("/session/namespace", json!("real")),
            ("/session/activity_id", json!("wrong-instance")),
        ] {
            let mut flow = ActivityStart::default();
            let request = begin(&mut flow, &origin(), drafts(), "stable");
            let dest = destination();
            let mut wire = receipt(&request, &dest, false);
            *wire.pointer_mut(path).unwrap() = bad;
            assert!(
                flow.complete(&request, Ok((200, wire)), &dest).is_none(),
                "{path}"
            );
            assert!(flow.uncertain(), "{path}");
            assert!(flow.observe(&dest).is_none());
            assert_eq!(
                flow.retry(&dest).unwrap().intent.body(),
                request.intent.body()
            );
        }
    }

    #[test]
    fn same_kind_competing_instance_and_session_aba_cannot_receive_old_words() {
        let dest = destination();
        let competitor = state("another", "another-activity", "story", 0);
        for reset in [origin(), competitor.clone()] {
            let mut flow = ActivityStart::default();
            let req = begin(&mut flow, &origin(), drafts(), "one");
            assert!(flow.observe(&dest).is_none());
            assert!(flow.observe(&reset).is_none());
            assert!(!flow.pending());
            assert!(flow
                .complete(&req, Ok((200, receipt(&req, &dest, false))), &dest)
                .is_none());
            assert_eq!(flow.held_drafts(&reset), Some(&drafts()));
            assert!(flow
                .begin_with(&reset, ActivityKind::Story, drafts(), || panic!())
                .is_none());
            assert!(flow.dismiss_held(&reset));
            let next = begin(&mut flow, &reset, drafts(), "two");
            assert_ne!(next.intent.nonce, req.intent.nonce);
            assert!(flow.complete(&req, Err("late".into()), &reset).is_none());
            assert!(!flow.uncertain());
        }
        let mut flow = ActivityStart::default();
        let req = begin(&mut flow, &origin(), drafts(), "one");
        assert!(flow.observe(&competitor).is_none());
        assert!(flow
            .complete(&req, Ok((200, receipt(&req, &dest, false))), &competitor)
            .is_none());
        assert!(!flow.pending());
        assert_eq!(flow.held_drafts(&competitor), Some(&drafts()));
    }

    #[test]
    fn profile_changes_hide_held_text_and_epoch_or_generation_changes_retire_the_old_attempt() {
        for path in ["/session/namespace", "/session/learner_id"] {
            let mut flow = ActivityStart::default();
            let req = begin(&mut flow, &origin(), drafts(), "one");
            let mut other = origin();
            let (learner_key, val) = if path.ends_with("namespace") {
                ("namespace", json!("real"))
            } else {
                ("learner_id", json!("sibling"))
            };
            *other.pointer_mut(path).unwrap() = val.clone();
            other["learners"][0][learner_key] = val;
            assert!(flow.observe(&other).is_none());
            assert!(!flow.pending());
            assert!(flow.held_drafts(&other).is_none());
            assert!(flow.pending_drafts(&other).is_none());
            assert!(!flow.dismiss_held(&other));
            assert!(flow
                .complete(
                    &req,
                    Ok((200, receipt(&req, &destination(), true))),
                    &origin()
                )
                .is_none());
            assert_eq!(flow.held_drafts(&origin()), Some(&drafts()));
        }
        for (path, bad) in [
            ("/learners/0/epoch", json!(4)),
            ("/session/generation", json!(9)),
            ("/session/generation", json!(5)),
            ("/session/activity_id", json!("rewritten")),
        ] {
            let mut flow = ActivityStart::default();
            let req = begin(&mut flow, &origin(), drafts(), "one");
            let mut changed = origin();
            *changed.pointer_mut(path).unwrap() = bad;
            assert!(flow.observe(&changed).is_none());
            assert!(!flow.pending(), "{path}");
            assert!(flow
                .complete(
                    &req,
                    Ok((200, receipt(&req, &destination(), true))),
                    &origin()
                )
                .is_none());
        }
    }

    #[test]
    fn a_fresh_rejection_releases_the_original_editor_but_a_failed_retry_keeps_the_nonce() {
        let mut flow = ActivityStart::default();
        let src = origin();
        let req = begin(&mut flow, &src, drafts(), "one");
        assert!(flow
            .complete(&req, Ok((409, json!({"detail":"rejected"}))), &src)
            .is_none());
        assert!(!flow.pending());
        assert_eq!(flow.error(), Some("rejected"));
        assert!(flow.held_drafts(&src).is_none());
        let next = begin(&mut flow, &src, drafts(), "two");
        assert!(flow.complete(&next, Ok((502, Value::Null)), &src).is_none());
        let mut unavailable = src.clone();
        unavailable["capabilities"] = Value::Null;
        assert!(flow.retry(&unavailable).is_none());
        assert!(flow.uncertain());
        let retry = flow.retry(&src).unwrap();
        assert!(flow
            .complete(&retry, Ok((401, Value::Null)), &src)
            .is_none());
        assert!(flow.uncertain());
        assert_eq!(flow.retry(&src).unwrap().intent.body(), next.intent.body());
    }

    #[test]
    fn a_newer_draft_or_changed_recorder_owner_keeps_both_originals_without_overwriting() {
        for (new_typed, new_review, owner) in [
            ("new typing", None, "story-one"),
            ("", Some("new review"), "story-one"),
            ("", Some(""), "story-one"),
            ("", None, "elsewhere"),
        ] {
            let mut flow = ActivityStart::default();
            let started = completed(&mut flow, drafts());
            let mut recording = RecordingDraft::default();
            let local_owner = local_activity_owner(&destination());
            recording.observe(owner, &local_owner, 0, "zh");
            assert!(recording.restore_activity_transcript(owner, &local_owner, new_review));
            let mut typed = new_typed.to_owned();
            assert!(!flow.restore(&started, &destination(), &mut typed, &mut recording));
            assert_eq!(typed, new_typed);
            assert_eq!(recording.review(ReviewKind::Transcript), new_review);
            assert_eq!(flow.held_drafts(&destination()), Some(&drafts()));
            typed.clear();
            recording.dismiss(ReviewKind::Transcript);
            assert!(!flow.restore(&started, &destination(), &mut typed, &mut recording));
        }
    }

    #[test]
    fn empty_edited_review_is_preserved_and_empty_start_never_clears_a_destination_draft() {
        let mut flow = ActivityStart::default();
        let dest = destination();
        let mut recording = RecordingDraft::default();
        recording.observe("story-one", &local_activity_owner(&dest), 0, "zh");
        let mut typed = String::new();
        let cleared = StartDrafts {
            typed_reviewed: false,
            typed: String::new(),
            transcript: Some(String::new()),
        };
        let started = completed(&mut flow, cleared);
        assert!(flow.restore(&started, &dest, &mut typed, &mut recording));
        assert_eq!(recording.review(ReviewKind::Transcript), Some(""));

        let empty = completed(&mut flow, StartDrafts::default());
        typed.push_str("new");
        assert!(flow.restore(&empty, &dest, &mut typed, &mut recording));
        assert_eq!(typed, "new");
        assert_eq!(recording.review(ReviewKind::Transcript), Some(""));
        assert!(flow.held_drafts(&dest).is_none());
    }

    #[test]
    fn deferred_handoff_cannot_cross_an_observed_aba_or_a_generation_rollback() {
        let dest = destination();
        for intervening in [origin(), state("story-one", "activity-one", "story", 4)] {
            let mut flow = ActivityStart::default();
            let started = completed(&mut flow, drafts());
            assert!(flow.observe(&intervening).is_none());
            assert!(flow.observe(&dest).is_none());
            let mut recording = RecordingDraft::default();
            recording.observe("story-one", &local_activity_owner(&dest), 0, "zh");
            let mut typed = String::new();
            assert!(!flow.restore(&started, &dest, &mut typed, &mut recording));
            assert!(typed.is_empty() && recording.review(ReviewKind::Transcript).is_none());
            assert_eq!(flow.held_drafts(&dest), Some(&drafts()));
        }
    }

    #[test]
    fn stopping_unknown_wait_holds_the_originals_until_review_and_retires_late_success() {
        for saved in [drafts(), StartDrafts::default()] {
            let src = origin();
            let dest = destination();
            let mut flow = ActivityStart::default();
            let first = begin(&mut flow, &src, saved.clone(), "first");
            assert!(!flow.park_unknown(&src));
            assert!(flow.complete(&first, Err("timeout".into()), &src).is_none());
            let mut sibling = src.clone();
            sibling["learners"][0]["namespace"] = json!("real");
            sibling["session"]["namespace"] = json!("real");
            assert!(!flow.park_unknown(&sibling));
            let replay = flow.retry(&src).unwrap();
            assert!(!flow.park_unknown(&src));
            assert!(flow
                .complete(&replay, Ok((400, json!({"detail":"unverified"}))), &dest)
                .is_none());
            assert!(flow.park_unknown(&dest));
            assert!(!flow.park_unknown(&dest) && !flow.pending() && !flow.uncertain());
            assert!(flow.retry(&dest).is_none());
            assert!(flow.observe(&dest).is_none());
            assert_eq!(flow.held_drafts(&dest), Some(&saved));
            assert!(flow.held_drafts(&sibling).is_none());
            assert!(flow
                .complete(&first, Ok((200, receipt(&first, &dest, false))), &dest)
                .is_none());
            assert!(flow
                .begin_with(&dest, ActivityKind::Story, drafts(), || panic!(
                    "held review owns start"
                ))
                .is_none());
            assert!(flow.dismiss_held(&dest));
            let next = begin(&mut flow, &dest, drafts(), "after-user-reviewed");
            assert!(flow
                .complete(&replay, Ok((200, receipt(&replay, &dest, true))), &dest)
                .is_none());
            assert_ne!(next.intent.nonce, first.intent.nonce);
            assert!(flow.pending() && !flow.uncertain());
        }
    }

    #[test]
    fn queued_transport_is_revocable_and_an_explicit_retry_gets_one_new_dispatch() {
        use std::{
            cell::RefCell,
            future::{ready, Future},
            task::{Context, Poll, Waker},
        };
        fn result(future: impl Future<Output = StartResponse>) -> StartResponse {
            let mut future = std::pin::pin!(future);
            let mut context = Context::from_waker(Waker::noop());
            match future.as_mut().poll(&mut context) {
                Poll::Ready(value) => value,
                Poll::Pending => panic!("fixture transport is synchronous"),
            }
        }
        let sent = RefCell::new(Vec::new());
        let send = |body| {
            sent.borrow_mut().push(body);
            ready(Err("lost".to_owned()))
        };
        let queued = |flow: &mut ActivityStart, nonce: &str| {
            flow.begin_with(
                &origin(),
                ActivityKind::Story,
                StartDrafts::default(),
                || Some(nonce.into()),
            )
            .unwrap()
        };
        let mut flow = ActivityStart::default();
        let retired = queued(&mut flow, "old");
        let delayed = post_with(&retired, &send);
        assert!(flow.observe(&destination()).is_none());
        assert!(!flow.pending());
        assert!(matches!(result(delayed), StartResponse::Skipped));
        let dropped = queued(&mut ActivityStart::default(), "closed");
        assert!(matches!(
            result(post_with(&dropped, &send)),
            StartResponse::Skipped
        ));
        assert!(sent.borrow().is_empty());

        let working = queued(&mut flow, "live");
        let first_response = result(post_with(&working, &send));
        let duplicate = result(post_with(&working.clone(), &send));
        assert!(flow.complete(&working, duplicate, &origin()).is_none());
        assert!(flow.pending() && !flow.uncertain());
        assert!(flow.complete(&working, first_response, &origin()).is_none());
        let retry = flow.retry(&origin()).unwrap();
        let second_response = result(post_with(&retry, &send));
        assert!(flow.complete(&retry, second_response, &origin()).is_none());
        assert_eq!(
            sent.borrow().as_slice(),
            &[working.intent.body(), working.intent.body()]
        );
        assert!(matches!(
            result(post_with(&retry, &send)),
            StartResponse::Skipped
        ));
    }
    #[test]
    fn refreshed_start_cannot_dispatch_or_move_drafts_without_a_fresh_receipt() {
        let source = origin();
        let dest = destination();
        let (profile, epoch) = Profile::read(&source).unwrap();
        let mut tab = ActivityStart::default();
        let request = begin(&mut tab, &source, drafts(), "same-start");
        assert!(tab.observe(&dest).is_none());
        let record = tab.checkpoint(&profile, epoch).unwrap();
        assert!(!record.to_string().contains("小鲸鱼"));
        drop(tab);
        let mut reload = ActivityStart::default();
        assert!(reload.reopen(&profile, epoch, &record));
        assert!(reload.uncertain());
        assert!(!reload.active.as_ref().unwrap().dispatch.0.get());
        assert!(reload.observe(&dest).is_none());
        assert_eq!(reload.pending_drafts(&dest).unwrap().typed, drafts().typed);
        assert!(reload.pending_drafts(&dest).unwrap().transcript.is_none());
        let retry = reload.retry(&dest).unwrap();
        assert_eq!(request.intent.body(), retry.intent.body());
        assert!(reload
            .complete(&request, Ok((200, receipt(&request, &dest, false))), &dest)
            .is_none());
        let started = reload
            .complete(&retry, Ok((200, receipt(&retry, &dest, true))), &dest)
            .unwrap();
        let mut recording = RecordingDraft::default();
        recording.observe("story-one", &local_activity_owner(&dest), 0, "zh");
        let mut typed = String::new();
        assert!(reload.restore(&started, &dest, &mut typed, &mut recording));
        assert_eq!(typed, drafts().typed);
    }

    #[test]
    fn a_copied_activity_checkpoint_keeps_independent_words_without_a_retry_permit() {
        let source = origin();
        let (profile, epoch) = Profile::read(&source).unwrap();
        let mut original = ActivityStart::default();
        let original_attempt = begin(&mut original, &source, drafts(), "start-in-original");
        let record = original.checkpoint(&profile, epoch).unwrap();
        let raw = detached_checkpoint(&record.to_string()).unwrap();
        let saved = serde_json::from_str(&raw).unwrap();
        assert!(!raw.contains(&original_attempt.intent.nonce));
        let mut copy = ActivityStart::default();
        assert!(copy.reopen(&profile, epoch, &saved));
        assert_eq!(copy.held_drafts(&source).unwrap().typed, drafts().typed);
        assert!(!copy.pending());
        assert!(copy.retry(&source).is_none());
        let mut empty = record;
        empty["typed"] = json!("");
        assert!(detached_checkpoint(&empty.to_string()).is_none());
    }

    #[test]
    fn refresh_after_a_competing_story_never_transfers_source_dependent_or_other_profile_words() {
        let source = origin();
        let dest = destination();
        let (profile, epoch) = Profile::read(&source).unwrap();
        let competitor = state("other-story", "another-activity", "story", 0);
        let mut tab = ActivityStart::default();
        let mut draft = drafts();
        draft.typed_reviewed = true;
        let first = begin(&mut tab, &source, draft.clone(), "same-start");
        tab.observe(&dest);
        let record = tab.checkpoint(&profile, epoch).unwrap();
        assert_eq!(record["typed"], "");
        assert!(!record
            .to_string()
            .contains(draft.transcript.as_deref().unwrap()));
        let mut other = ActivityStart::default();
        assert!(!other.reopen(
            &Profile {
                learner: "sibling".into(),
                ..profile.clone()
            },
            epoch,
            &record
        ));
        assert!(!other.reopen(&profile, epoch + 1, &record));
        assert!(other.reopen(&profile, epoch, &record));
        assert!(other.observe(&competitor).is_none());
        assert!(!other.pending() && other.held_drafts(&competitor).is_none());
        assert!(other
            .complete(
                &first,
                Ok((200, receipt(&first, &dest, false))),
                &competitor
            )
            .is_none());
    }
}
