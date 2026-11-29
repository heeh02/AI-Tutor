//! In-process permission for one immutable teaching request and generation.
use anyhow::{Result, anyhow, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::sync::watch;

const MAX_SNAPSHOT_BYTES: usize = 128 * 1024;

#[derive(Clone, Copy, Default)]
struct Fence {
    fallback_claimed: bool,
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

struct Binding {
    snapshot_id: String,
    generation: u64,
    allow_remote_fallback: bool,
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
        Ok(Self(Arc::new(Binding {
            snapshot_id: snapshot_id(request, generation)?,
            generation,
            allow_remote_fallback,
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
        self.0.allow_remote_fallback
            && self.0.fence.send_if_modified(|fence| {
                if fence.fallback_claimed || fence.revoked || fence.delivery_observed() {
                    return false;
                }
                fence.fallback_claimed = true;
                true
            })
    }

    pub(super) fn fallback_current(&self) -> bool {
        !self.0.fence.borrow().fallback_invalid()
    }

    pub(super) async fn wait_for_fallback_invalidation(&self) {
        let mut receiver = self.0.fence.subscribe();
        let _ = receiver.wait_for(|state| state.fallback_invalid()).await;
    }

    /// Transfer through a reserved bounded permit and record the first handoff
    /// under the same fence lock. A failed final deadline/closure check transfers nothing.
    pub(super) fn hand_off(&self, fallback: bool, publish: impl FnOnce() -> bool) -> bool {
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
