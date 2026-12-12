//! Application-owned model residency, independent of HTTP waiter lifetimes.
//!
//! This admits this application's GPU models, not arbitrary processes on the
//! physical device. CPU-only Whisper/BGE retain their separate bounded owners.
use super::GpuResourceMode;
use anyhow::{Result, anyhow, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};
use tokio::{sync::watch, time::Instant};

const MAX_QUEUED: usize = 8;
const MAX_DOMAINS: usize = 64;
const MAX_EVENTS: usize = 32;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ModelRole {
    Omni,
    QwenTts,
    CosyTts,
    FinalAsr,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ResourcePhase {
    Reserved,
    Loading,
    Warming,
    Resident,
    Stopping,
    CleanupUnknown,
}

struct Entry {
    id: u64,
    role: ModelRole,
    mode: GpuResourceMode,
    phase: ResourcePhase,
    since: Instant,
}

struct State {
    started: Instant,
    next: u64,
    queue: VecDeque<Entry>,
    active: BTreeMap<u64, Entry>,
    events: VecDeque<Value>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            next: 0,
            queue: VecDeque::new(),
            active: BTreeMap::new(),
            events: VecDeque::new(),
        }
    }
}

struct Domain {
    state: Mutex<State>,
    changed: watch::Sender<u64>,
}

impl Domain {
    fn new() -> Self {
        Self {
            state: Mutex::new(State::default()),
            changed: watch::channel(0).0,
        }
    }

    fn notify(&self) {
        self.changed
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }
}

type Registry = Mutex<HashMap<PathBuf, Arc<Domain>>>;
static REGISTRY: OnceLock<Registry> = OnceLock::new();

fn domain(root: &Path) -> Result<Arc<Domain>> {
    let key = root
        .canonicalize()
        .map_err(|_| anyhow!("model_resource_root_invalid"))?;
    let mut registry = REGISTRY.get_or_init(Registry::default).lock().unwrap();
    // A retry in the same project keeps its bounded history and monotone IDs.
    if let Some(domain) = registry.get(&key) {
        return Ok(domain.clone());
    }
    registry.retain(|_, domain| {
        let state = domain.state.lock().unwrap();
        Arc::strong_count(domain) > 1 || !state.active.is_empty() || !state.queue.is_empty()
    });
    ensure!(registry.len() < MAX_DOMAINS, "model_resource_domains_full");
    let domain = Arc::new(Domain::new());
    registry.insert(key, domain.clone());
    Ok(domain)
}

fn event(state: &mut State, id: u64, role: ModelRole, phase: &str) {
    if state.events.len() == MAX_EVENTS {
        state.events.pop_front();
    }
    state
        .events
        .push_back(json!({"lease_id":id,"role":role,"event":phase,
        "elapsed_ms":state.started.elapsed().as_millis()}));
}

fn compatible(a: &Entry, b: &Entry) -> bool {
    a.phase != ResourcePhase::CleanupUnknown
        && a.mode == GpuResourceMode::QwenPair12gbV1
        && b.mode == GpuResourceMode::QwenPair12gbV1
        && matches!(
            (a.role, b.role),
            (ModelRole::QwenTts, ModelRole::FinalAsr) | (ModelRole::FinalAsr, ModelRole::QwenTts)
        )
}

/// Removing a queued future never touches an active owner's permit.
struct Waiting {
    domain: Arc<Domain>,
    id: u64,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let mut state = self.domain.state.lock().unwrap();
        if let Some(position) = state.queue.iter().position(|entry| entry.id == self.id) {
            let entry = state.queue.remove(position).unwrap();
            event(&mut state, entry.id, entry.role, "queue_retired");
            drop(state);
            self.domain.notify();
        }
    }
}

/// The process owner holds this through warm idle residency and shutdown.
/// A dropped unresolved owner is quarantined, never reported as released.
pub(crate) struct ModelLease {
    domain: Arc<Domain>,
    id: u64,
    finished: bool,
}

impl ModelLease {
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    pub(crate) fn phase(&mut self, phase: ResourcePhase) {
        let mut state = self.domain.state.lock().unwrap();
        if let Some(entry) = state.active.get_mut(&self.id) {
            // Stale progress cannot restore ready after stopping/unknown.
            if phase > entry.phase && phase < ResourcePhase::CleanupUnknown {
                entry.phase = phase;
                let role = entry.role;
                let name = match phase {
                    ResourcePhase::Reserved => "reserved",
                    ResourcePhase::Loading => "loading",
                    ResourcePhase::Warming => "warming",
                    ResourcePhase::Resident => "resident",
                    ResourcePhase::Stopping => "stopping",
                    ResourcePhase::CleanupUnknown => "cleanup_unknown",
                };
                event(&mut state, self.id, role, name);
            }
        }
    }

    /// `true` must come from the held process owner's cleanup receipt, or proof
    /// that launch was never attempted. A timeout is not that proof.
    pub(crate) fn finish(mut self, cleanup_confirmed: bool) {
        if cleanup_confirmed {
            let mut state = self.domain.state.lock().unwrap();
            if let Some(entry) = state.active.remove(&self.id) {
                event(&mut state, self.id, entry.role, "released");
            }
            self.finished = true;
            drop(state);
            self.domain.notify();
        }
    }
}

impl Drop for ModelLease {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let mut state = self.domain.state.lock().unwrap();
        if let Some(entry) = state.active.get_mut(&self.id) {
            entry.phase = ResourcePhase::CleanupUnknown;
            let role = entry.role;
            event(&mut state, self.id, role, "cleanup_unknown");
        }
        drop(state);
        self.domain.notify();
    }
}

/// A finite FIFO: at most eight waiters and at most the explicitly allowed pair
/// resident. Cancellation is polled before admission; a dropped future removes
/// only its own queue entry. The deadline covers queue waiting too.
pub(crate) async fn acquire(
    root: &Path,
    role: ModelRole,
    deadline: Instant,
    cancelled: impl Future<Output = ()>,
) -> Result<ModelLease> {
    let mode = super::load(root)?;
    let domain = domain(root)?;
    let mut changed = domain.changed.subscribe();
    tokio::pin!(cancelled);
    tokio::select! { biased;
        _ = &mut cancelled => bail!("model_resource_cancelled"),
        _ = std::future::ready(()) => {},
    }
    ensure!(Instant::now() < deadline, "model_resource_deadline");
    let waiting = {
        let mut state = domain.state.lock().unwrap();
        ensure!(state.queue.len() < MAX_QUEUED, "model_resource_queue_full");
        state.next = state
            .next
            .checked_add(1)
            .ok_or_else(|| anyhow!("model_resource_id_exhausted"))?;
        let id = state.next;
        state.queue.push_back(Entry {
            id,
            role,
            mode,
            phase: ResourcePhase::Reserved,
            since: Instant::now(),
        });
        event(&mut state, id, role, "queued");
        Waiting {
            domain: domain.clone(),
            id,
        }
    };
    loop {
        tokio::select! { biased;
            _ = &mut cancelled => bail!("model_resource_cancelled"),
            _ = std::future::ready(()) => {},
        }
        ensure!(Instant::now() < deadline, "model_resource_deadline");
        {
            let mut state = domain.state.lock().unwrap();
            if state.queue.front().is_some_and(|entry| {
                entry.id == waiting.id
                    && state
                        .active
                        .values()
                        .all(|active| compatible(active, entry))
            }) {
                let entry = state.queue.pop_front().unwrap();
                state.active.insert(entry.id, entry);
                event(&mut state, waiting.id, role, "reserved");
                drop(state);
                domain.notify();
                return Ok(ModelLease {
                    domain: domain.clone(),
                    id: waiting.id,
                    finished: false,
                });
            }
        }
        tokio::select! { biased;
            _ = &mut cancelled => bail!("model_resource_cancelled"),
            _ = tokio::time::sleep_until(deadline) => bail!("model_resource_deadline"),
            result = changed.changed() => { result.map_err(|_| anyhow!("model_resource_owner_closed"))?; },
        }
    }
}

/// A pure observation; it does not create an arbiter, queue, process or model.
pub(crate) fn snapshot(root: &Path) -> Value {
    let empty = || {
        json!({"contract_version":"model_residency_v1","scope":"application_project",
        "queued":0,"active":[],"events":[],"gpu_memory":"unobserved"})
    };
    let Some(registry) = REGISTRY.get() else {
        return empty();
    };
    let Ok(key) = root.canonicalize() else {
        return empty();
    };
    let registry = registry.lock().unwrap();
    let Some(domain) = registry.get(&key) else {
        return empty();
    };
    let state = domain.state.lock().unwrap();
    json!({"contract_version":"model_residency_v1","scope":"application_project",
        "queue_limit":MAX_QUEUED,"queued":state.queue.len(),
        "active":state.active.values().map(|entry| json!({"lease_id":entry.id,
            "role":entry.role,"phase":entry.phase,"age_ms":entry.since.elapsed().as_millis()})).collect::<Vec<_>>(),
        "events":state.events,"gpu_memory":"unobserved"})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{future::pending, time::Duration};

    async fn claim(root: &Path, role: ModelRole) -> Result<ModelLease> {
        acquire(
            root,
            role,
            Instant::now() + Duration::from_secs(2),
            pending(),
        )
        .await
    }
    fn pair(root: &Path) {
        std::fs::create_dir_all(root.join("runtime")).unwrap();
        std::fs::write(
            root.join("runtime/gpu-resource-policy.json"),
            r#"{"protocol_version":1,"mode":"qwen_pair_12gb_v1"}"#,
        )
        .unwrap();
    }

    #[tokio::test]
    async fn cancelled_waiter_never_releases_an_active_model() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut owner = claim(root.path(), ModelRole::Omni).await?;
        owner.phase(ResourcePhase::Resident);
        let (cancel, stopped) = tokio::sync::oneshot::channel::<()>();
        let request = acquire(
            root.path(),
            ModelRole::FinalAsr,
            Instant::now() + Duration::from_secs(1),
            async {
                let _ = stopped.await;
            },
        );
        tokio::pin!(request);
        tokio::select! { result = &mut request => panic!("unexpected: {:?}",result.err()), _ = tokio::task::yield_now() => {} }
        assert_eq!(snapshot(root.path())["queued"], 1);
        cancel.send(()).unwrap();
        assert_eq!(
            request.await.err().unwrap().to_string(),
            "model_resource_cancelled"
        );
        assert_eq!(snapshot(root.path())["active"][0]["phase"], "resident");
        assert_eq!(snapshot(root.path())["queued"], 0);
        owner.finish(true);
        claim(root.path(), ModelRole::FinalAsr).await?.finish(true);
        Ok(())
    }

    #[tokio::test]
    async fn unresolved_owner_remains_quarantined_after_waiter_abort() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut owner = claim(root.path(), ModelRole::Omni).await?;
        owner.phase(ResourcePhase::Loading);
        drop(owner);
        let result = acquire(
            root.path(),
            ModelRole::FinalAsr,
            Instant::now() + Duration::from_millis(20),
            pending(),
        )
        .await;
        assert_eq!(result.err().unwrap().to_string(), "model_resource_deadline");
        assert_eq!(
            snapshot(root.path())["active"][0]["phase"],
            "cleanup_unknown"
        );
        assert_eq!(snapshot(root.path())["queued"], 0);
        Ok(())
    }

    #[tokio::test]
    async fn only_captured_qwen_pair_may_coexist_and_policy_edits_do_not_retroactively_grant()
    -> Result<()> {
        let root = tempfile::tempdir()?;
        let exclusive = claim(root.path(), ModelRole::QwenTts).await?;
        pair(root.path());
        assert!(
            acquire(
                root.path(),
                ModelRole::FinalAsr,
                Instant::now() + Duration::from_millis(20),
                pending()
            )
            .await
            .is_err()
        );
        exclusive.finish(true);
        let tts = claim(root.path(), ModelRole::QwenTts).await?;
        let asr = claim(root.path(), ModelRole::FinalAsr).await?;
        assert_eq!(snapshot(root.path())["active"].as_array().unwrap().len(), 2);
        assert!(
            acquire(
                root.path(),
                ModelRole::Omni,
                Instant::now() + Duration::from_millis(20),
                pending()
            )
            .await
            .is_err()
        );
        tts.finish(true);
        asr.finish(true);
        Ok(())
    }

    #[tokio::test]
    async fn queue_is_bounded_and_dropped_waiters_remove_only_their_entries() -> Result<()> {
        let root = tempfile::tempdir()?;
        let owner = claim(root.path(), ModelRole::Omni).await?;
        let mut waiters = Vec::new();
        for _ in 0..MAX_QUEUED {
            let mut waiter = Box::pin(claim(root.path(), ModelRole::FinalAsr));
            tokio::select! { result = &mut waiter => panic!("unexpected: {:?}",result.err()), _ = tokio::task::yield_now() => {} }
            waiters.push(waiter);
        }
        assert_eq!(snapshot(root.path())["queued"], MAX_QUEUED);
        assert_eq!(
            claim(root.path(), ModelRole::CosyTts)
                .await
                .err()
                .unwrap()
                .to_string(),
            "model_resource_queue_full"
        );
        drop(waiters);
        assert_eq!(snapshot(root.path())["queued"], 0);
        assert_eq!(snapshot(root.path())["active"].as_array().unwrap().len(), 1);
        owner.finish(true);
        Ok(())
    }

    #[tokio::test]
    async fn stopping_progress_is_monotone_and_explicit_cleanup_releases() -> Result<()> {
        let root = tempfile::tempdir()?;
        assert_eq!(snapshot(root.path())["queued"], 0);
        let mut owner = claim(root.path(), ModelRole::Omni).await?;
        owner.phase(ResourcePhase::Stopping);
        owner.phase(ResourcePhase::Resident);
        assert_eq!(snapshot(root.path())["active"][0]["phase"], "stopping");
        owner.finish(true);
        assert!(
            snapshot(root.path())["active"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let next = claim(root.path(), ModelRole::Omni).await?;
        let status = snapshot(root.path());
        assert_eq!(status["active"][0]["lease_id"], 2);
        assert!(
            status["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|event| event["lease_id"] == 1 && event["event"] == "released")
        );
        next.finish(true);
        Ok(())
    }
}
