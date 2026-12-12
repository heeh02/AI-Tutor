//! Bounded observations of a single managed interpreter and its HTTP calls.
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Instant,
};

pub(super) const VERSION: &str = "omni_owner_lifecycle_v1";
const MAX_EVENTS: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum OmniTeachingPhase {
    #[default]
    NotDispatched,
    DeliveryUnknown,
    NotAccepted,
    ResponseComplete,
}

impl OmniTeachingPhase {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::NotDispatched => "not_dispatched",
            Self::DeliveryUnknown => "dispatched_delivery_unknown",
            Self::NotAccepted => "not_accepted",
            Self::ResponseComplete => "response_complete",
        }
    }
}

#[derive(Default)]
struct TransportState {
    phase: OmniTeachingPhase,
    instance_id: Option<String>,
    response_status: Option<u16>,
}

struct Attempt {
    call_id: String,
    state: Mutex<TransportState>,
}

/// A caller may retain this after dropping its HTTP future. No state here
/// grants permission, releases an engine lane, or establishes presentation.
#[derive(Clone)]
pub(crate) struct OmniTeachingObservation(Arc<Attempt>);

impl OmniTeachingObservation {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Attempt {
            call_id: uuid::Uuid::new_v4().simple().to_string(),
            state: Mutex::default(),
        }))
    }

    pub(crate) fn call_id(&self) -> &str {
        &self.0.call_id
    }

    pub(crate) fn phase(&self) -> OmniTeachingPhase {
        self.0.state.lock().unwrap().phase
    }

    pub(crate) fn response_status(&self) -> Option<u16> {
        self.0.state.lock().unwrap().response_status
    }

    pub(crate) fn evidence(&self) -> Value {
        let state = self.0.state.lock().unwrap();
        json!({"phase":state.phase.as_str(), "call_id":self.call_id(),
            "instance_id":state.instance_id, "response_status":state.response_status})
    }

    #[cfg(test)]
    pub(crate) fn set_phase_for_test(&self, phase: OmniTeachingPhase) {
        self.0.state.lock().unwrap().phase = phase;
    }
}

pub(super) struct TransportCall<'a> {
    lifecycle: &'a OwnerLifecycle,
    observation: &'a OmniTeachingObservation,
}

impl<'a> TransportCall<'a> {
    pub fn dispatch(
        lifecycle: &'a OwnerLifecycle,
        instance: &str,
        observation: &'a OmniTeachingObservation,
    ) -> anyhow::Result<Self> {
        let mut state = observation.0.state.lock().unwrap();
        anyhow::ensure!(
            state.phase == OmniTeachingPhase::NotDispatched,
            "omni_attempt_reused"
        );
        state.phase = OmniTeachingPhase::DeliveryUnknown;
        state.instance_id = Some(instance.to_owned());
        lifecycle.transport(observation.call_id(), "dispatched_delivery_unknown", None);
        Ok(Self {
            lifecycle,
            observation,
        })
    }

    pub fn headers(&self, status: u16) {
        self.observation.0.state.lock().unwrap().response_status = Some(status);
        self.lifecycle.transport(
            self.observation.call_id(),
            "response_headers_received",
            Some(status),
        );
    }

    pub fn finish(&self, phase: OmniTeachingPhase) {
        self.observation.0.state.lock().unwrap().phase = phase;
        self.lifecycle
            .transport(self.observation.call_id(), phase.as_str(), None);
    }
}

impl Drop for TransportCall<'_> {
    fn drop(&mut self) {
        if self.observation.phase() == OmniTeachingPhase::DeliveryUnknown {
            self.lifecycle
                .transport(self.observation.call_id(), "waiter_ended_unknown", None);
        }
    }
}

struct OwnerState {
    lease_id: Option<u64>,
    lease: &'static str,
    milestones: BTreeMap<&'static str, u64>,
    observation: &'static str,
    transport: VecDeque<Value>,
    work: VecDeque<Value>,
}

pub(super) struct OwnerLifecycle {
    started: Instant,
    state: Mutex<OwnerState>,
}

fn append(events: &mut VecDeque<Value>, value: Value) {
    if events.len() == MAX_EVENTS {
        events.pop_front();
    }
    events.push_back(value);
}

impl OwnerLifecycle {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            state: Mutex::new(OwnerState {
                lease_id: None,
                lease: "not_acquired",
                milestones: BTreeMap::from([("prepared", 0)]),
                observation: "not_negotiated",
                transport: VecDeque::new(),
                work: VecDeque::new(),
            }),
        }
    }

    fn elapsed_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    pub fn mark(&self, milestone: &'static str) {
        self.state
            .lock()
            .unwrap()
            .milestones
            .entry(milestone)
            .or_insert_with(|| self.elapsed_ms());
    }

    pub fn acquired(&self, id: u64) {
        let mut state = self.state.lock().unwrap();
        state.lease_id = Some(id);
        state.lease = "held";
        state
            .milestones
            .entry("lease_acquired")
            .or_insert_with(|| self.elapsed_ms());
    }

    pub fn finish_lease(&self, confirmed: bool) {
        let mut state = self.state.lock().unwrap();
        let (lease, event) = if confirmed {
            ("released", "lease_released")
        } else {
            ("cleanup_unknown", "lease_cleanup_unknown")
        };
        state.lease = lease;
        state.milestones.insert(event, self.elapsed_ms());
    }

    fn transport(&self, id: &str, event: &str, status: Option<u16>) {
        let mut state = self.state.lock().unwrap();
        let mut entry = json!({"call_id":id, "event":event, "elapsed_ms":self.elapsed_ms()});
        if let Some(status) = status {
            entry["http_status"] = json!(status);
        }
        append(&mut state.transport, entry);
    }

    pub fn observation(&self, value: &'static str) {
        self.state.lock().unwrap().observation = value;
    }

    pub fn worker(&self, work: &Value) -> Option<()> {
        let mut entry = match work["event"].as_str()? {
            event @ ("queued" | "engine_started") => {
                let mut entry = super::sampled_work(work)?;
                entry["event"] = json!(event);
                entry["seq"] = json!(work["seq"].as_u64()?);
                entry["elapsed_ms"] = json!(work["elapsed_ms"].as_u64()?);
                entry
            }
            _ => super::sampled_event(work)?,
        };
        if let Some(id) = work.get("call_id") {
            let id = id.as_str()?;
            let uuid = uuid::Uuid::parse_str(id).ok()?;
            if uuid.get_version_num() != 4
                || uuid.get_variant() != uuid::Variant::RFC4122
                || uuid.simple().to_string() != id
            {
                return None;
            }
            entry["call_id"] = json!(id);
        }
        let mut state = self.state.lock().unwrap();
        let previous = state.work.iter().rev().find(|old| old["work_id"] == entry["work_id"]);
        if let Some(old) = previous {
            if old["operation"] != entry["operation"] || old["call_id"] != entry["call_id"] {
                return None;
            }
        } else if let Some(id) = entry["call_id"].as_str() {
            // A correctly formatted id alone cannot join this worker to an HTTP
            // request. The Rust owner must have published that dispatch first.
            if !state.transport.iter().any(|row| row["call_id"] == id) {
                return None;
            }
        }
        let seq = entry["seq"].as_u64()?;
        if entry["work_id"].as_u64()? == 0
            || seq == 0
            || state
                .work
                .back()
                .is_some_and(|last| last["seq"].as_u64() >= Some(seq))
        {
            return None;
        }
        entry["observed_ms"] = json!(self.elapsed_ms());
        append(&mut state.work, entry);
        Some(())
    }

    pub fn snapshot(&self, instance: &str) -> Value {
        let state = self.state.lock().unwrap();
        json!({"contract_version":VERSION, "instance_id":instance, "lease_id":state.lease_id,
            "lease":state.lease, "milestones_ms":state.milestones, "work_observation":state.observation,
            "transport_events":state.transport, "work_events":state.work})
    }
}
