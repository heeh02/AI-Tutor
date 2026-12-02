//! In-process permission for one immutable teaching request and generation.
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::sync::watch;

const MAX_SNAPSHOT_BYTES: usize = 128 * 1024;

#[derive(Clone, Copy, Default)]
struct Fence {
    fallback_claimed: bool,
    dispatched: bool,
    response_received: bool,
    handed_off: bool,
    shown: bool,
    audio_started: bool,
    revoked: bool,
}

impl Fence {
    fn delivery_observed(self) -> bool {
        self.handed_off || self.shown || self.audio_started
    }

    fn fallback_invalid(self) -> bool {
        // A first receipt arriving before the fallback's first handoff can still
        // belong to the primary provider. Receipts for our own handed-off
        // segments allow the rest of that same stream to continue.
        self.revoked || (!self.handed_off && (self.shown || self.audio_started))
    }
}

/// Fixed product-facing terminal codes; arbitrary model/transport text never becomes a stream code.
pub(crate) fn delivery_failure_code(error: &anyhow::Error) -> Option<&'static str> {
    let message = error.to_string();
    [
        "teaching_candidate_unavailable",
        "teaching_provider_failed",
        "teaching_delivery_unknown",
        "teaching_invalid_output",
        "teaching_route_prepare",
        "foreground_cancelled",
        "teaching_deadline",
        "consumer_closed",
        "teaching_fallback_invalidated",
        "teaching_owner_failed",
    ]
    .into_iter()
    .find(|code| *code == message)
}

struct Binding {
    snapshot_id: String,
    request_id_sha256: Option<String>,
    generation: u64,
    allow_remote_fallback: bool,
    permission_revision: u64,
    verify: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    dispatch_lock: Option<Arc<dyn Fn() -> Result<std::fs::File> + Send + Sync>>,
    fence: watch::Sender<Fence>,
}

/// Obtain the permission from the teaching owner and keep a clone for delivery
/// receipts. Request text and extension fields cannot grant remote access.
#[derive(Clone)]
pub struct TeachingRoutePolicy(Arc<Binding>);

fn snapshot_id(request: &Value, generation: u64) -> Result<String> {
    ensure!(request.is_object(), "teaching_route_request_invalid");
    ensure!(
        generation > 0 && request["generation"].as_u64() == Some(generation),
        "teaching_route_generation_mismatch"
    );
    let mut buffer = vec![0; MAX_SNAPSHOT_BYTES];
    let mut remaining = buffer.as_mut_slice();
    serde_json::to_writer(&mut remaining, request)
        .map_err(|_| anyhow!("teaching_route_snapshot_too_large"))?;
    let used = MAX_SNAPSHOT_BYTES - remaining.len();
    let mut digest = Sha256::new();
    digest.update(b"ai-tutor/teaching-route/v1\0");
    digest.update(generation.to_be_bytes());
    digest.update(&buffer[..used]);
    Ok(format!("{:x}", digest.finalize()))
}

impl TeachingRoutePolicy {
    pub fn new(request: &Value, generation: u64, allow_remote_fallback: bool) -> Result<Self> {
        Self::with_authority(request, generation, allow_remote_fallback, 0, None, None)
    }

    pub(crate) fn with_authority(
        request: &Value,
        generation: u64,
        allow_remote_fallback: bool,
        permission_revision: u64,
        verify: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
        dispatch_lock: Option<Arc<dyn Fn() -> Result<std::fs::File> + Send + Sync>>,
    ) -> Result<Self> {
        Ok(Self(Arc::new(Binding {
            snapshot_id: snapshot_id(request, generation)?,
            request_id_sha256: request["request_id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(|id| format!("{:x}", Sha256::digest(id.as_bytes()))),
            generation,
            allow_remote_fallback,
            permission_revision,
            verify,
            dispatch_lock,
            fence: watch::channel(Fence::default()).0,
        })))
    }

    /// Check before call registration so a mismatched policy cannot preempt work.
    pub fn validate(&self, request: &Value, generation: u64) -> Result<()> {
        ensure!(
            generation == self.0.generation,
            "teaching_route_generation_mismatch"
        );
        ensure!(
            snapshot_id(request, generation)? == self.0.snapshot_id,
            "teaching_route_snapshot_mismatch"
        );
        Ok(())
    }

    pub fn snapshot_id(&self) -> &str {
        &self.0.snapshot_id
    }

    pub fn mark_shown(&self) {
        self.0.fence.send_modify(|fence| fence.shown = true);
    }

    pub fn mark_audio_started(&self) {
        self.0.fence.send_modify(|fence| fence.audio_started = true);
    }

    /// Revocation also invalidates a pending fallback result after dispatch.
    pub fn revoke_remote_fallback(&self) {
        self.0.fence.send_modify(|fence| fence.revoked = true);
    }

    pub(super) fn try_begin_fallback(&self) -> bool {
        self.authority_current()
            && self.0.fence.send_if_modified(|fence| {
                if fence.fallback_claimed || fence.revoked || fence.delivery_observed() {
                    return false;
                }
                fence.fallback_claimed = true;
                true
            })
    }

    fn authority_current(&self) -> bool {
        if !self.0.allow_remote_fallback {
            return false;
        }
        if self.0.verify.as_ref().is_some_and(|verify| !verify()) {
            self.revoke_remote_fallback();
            return false;
        }
        true
    }

    pub(super) fn fallback_current(&self) -> bool {
        self.authority_current() && !self.0.fence.borrow().fallback_invalid()
    }

    /// Linearize the first transport poll (or a reserved scripted send) against
    /// revocation. Once admitted, delivery may be unknown even on transport error.
    pub(super) fn dispatch<T>(&self, send: impl FnOnce() -> T) -> Option<T> {
        // The operator CLI holds the exclusive side through its atomic replacement.
        // Keep the shared side over the final config read and the actual first transport poll.
        let _operator_lock = match &self.0.dispatch_lock {
            Some(lock) => match lock() {
                Ok(guard) => Some(guard),
                Err(_) => {
                    self.revoke_remote_fallback();
                    return None;
                }
            },
            None => None,
        };
        if !self.authority_current() {
            return None;
        }
        let mut result = None;
        self.0.fence.send_if_modified(|fence| {
            if !fence.fallback_claimed
                || fence.dispatched
                || fence.revoked
                || fence.delivery_observed()
            {
                return false;
            }
            fence.dispatched = true;
            result = Some(send());
            true
        });
        result
    }

    pub(super) fn response_received(&self) {
        self.0
            .fence
            .send_modify(|fence| fence.response_received = true);
    }

    pub(crate) fn evidence(&self) -> Value {
        self.describe(*self.0.fence.borrow())
    }

    pub(crate) fn current_evidence(&self) -> Value {
        let permission = self.authority_current();
        let fence = *self.0.fence.borrow();
        let mut evidence = self.describe(fence);
        evidence["can_still_dispatch"] =
            json!(permission && !fence.revoked && !fence.dispatched && !fence.delivery_observed());
        evidence
    }

    pub(crate) fn retire(&self) -> Value {
        // Snapshot and close admission in the same critical section. A dropped
        // Workstation waiter must never report "not_dispatched" then allow a send.
        let mut before = Fence::default();
        self.0.fence.send_modify(|fence| {
            before = *fence;
            fence.revoked = true;
        });
        self.describe(before)
    }

    fn describe(&self, fence: Fence) -> Value {
        json!({"snapshot_id":self.0.snapshot_id,"request_id_sha256":self.0.request_id_sha256,
            "generation":self.0.generation,"permission_revision":self.0.permission_revision,
            "allowed_at_capture":self.0.allow_remote_fallback,"fallback_claimed":fence.fallback_claimed,"revoked":fence.revoked,
            "fallback_transport":if fence.response_received {"response_headers_received"} else if fence.dispatched {"dispatched_delivery_unknown"} else {"not_dispatched"},
            "handed_off":fence.handed_off,"shown":fence.shown,"audio_started":fence.audio_started})
    }

    pub(super) async fn wait_for_fallback_invalidation(&self) {
        let mut receiver = self.0.fence.subscribe();
        loop {
            if !self.fallback_current() {
                return;
            }
            tokio::select! {
                result = receiver.wait_for(|state| state.fallback_invalid()) => { let _ = result; return; }
                _ = tokio::time::sleep(std::time::Duration::from_millis(100)), if self.0.verify.is_some() => {}
            }
        }
    }

    /// Transfer through a reserved bounded permit and record the first handoff
    /// under the same fence lock. A failed final deadline/closure check transfers nothing.
    pub(super) fn hand_off(&self, fallback: bool, publish: impl FnOnce() -> bool) -> bool {
        if fallback && !self.authority_current() {
            return false;
        }
        let mut published = false;
        self.0.fence.send_if_modified(|fence| {
            if (fallback && fence.fallback_invalid()) || !publish() {
                return false;
            }
            let first = !fence.handed_off;
            fence.handed_off = true;
            published = true;
            first
        });
        published
    }
}
