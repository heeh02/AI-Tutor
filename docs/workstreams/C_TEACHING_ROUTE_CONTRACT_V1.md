# C teaching route proposal v1

Baseline: `300de384424175f809d2a4b5b2679971e5176342`. Producer: C.
Consumers: E teaching delivery owner, D visible/audio delivery receipts, PM route
owner. This proposal implements the already agreed teaching fallback semantics
in task-pack PM decision v0.1, section C3. It does not freeze a new HTTP contract.
The existing request/reply schemas and delivery protocols remain authoritative.

## Version and compatibility

The new C API is additive and in process. Existing `generate_segments` and
`generate` callers keep their existing selection and no automatic teaching
fallback. No request extension, prompt text, credential presence, or motion
fallback flag grants teaching fallback permission. PM must freeze the shared
permission/receipt adapter before E/D/PM switch a product entry point.

```rust
pub struct TeachingRoutePolicy; // Clone; immutable binding and shared fences.
impl TeachingRoutePolicy {
    pub fn new(request: &serde_json::Value, generation: u64,
               allow_remote_fallback: bool) -> anyhow::Result<Self>;
    pub fn validate(&self, request: &serde_json::Value,
                    generation: u64) -> anyhow::Result<()>;
    pub fn snapshot_id(&self) -> &str;
    pub fn mark_shown(&self);
    pub fn mark_audio_started(&self);
    pub fn revoke_remote_fallback(&self);
}

impl KimiProvider {
    pub async fn generate_segments_with_route_policy(
        &self, request: &serde_json::Value, generation: u64,
        sender: tokio::sync::mpsc::Sender<TutorSegment>,
        policy: TeachingRoutePolicy,
    ) -> anyhow::Result<ValidatedTutorReply>;
}
```

The binding covers the entire serialized request (at most 128 KiB), a nonzero
generation matching `request.generation`, and a domain-separated SHA-256 digest.
Policy validation precedes registration/preemption. A clone shares the same
monotone fences and cannot grant a second fallback. A separate request or
generation requires a separate policy and permission decision.

## Concrete synthetic example

The following is the existing internal request shape used in C's protocol tests,
not a proposed new HTTP envelope:

```json
{
  "request_id": "synthetic-teaching-1",
  "learner_id": "synthetic",
  "generation": 1,
  "context": {"evidence": []}
}
```

The trusted owner constructs `TeachingRoutePolicy::new(&request, 1, true)` only
after a permission decision. With primary Omni, a local unavailable/error/invalid
reply before any segment handoff may attempt DeepSeek once. Both attempts use
the same captured prompt templates, request snapshot, call registration, gate
permit, and original 90-second budget. Omni's complete-JSON output and DeepSeek's
`metadata_v2` stream use their existing different wire formatting. Queue time is
part of that budget. A false permission
does not block a separately selected DeepSeek primary provider.

Negative examples:

| Input or event | Expected behavior |
|---|---|
| Request generation 2 with policy for generation 1 | Reject before preempting an existing call |
| Changed learner, context, request ID, or text after policy construction | Snapshot mismatch; no model call |
| Request text or unknown field says `allow_remote_fallback: true`, trusted policy false | No fallback |
| Same policy cloned and reused after fallback claim | No second fallback |
| Deadline/cancellation before remote dispatch | No remote attempt |
| Cancellation/revocation after remote dispatch | Late content discarded |
| Segment already handed to the bounded consumer, shown, or audio started | No provider switch/replay |
| Remote output invalid or transport fails | Return failure; no third attempt |

Handoff closes the switching fence conservatively. It is not a shown, playback,
heard, or learning receipt. `mark_shown` and `mark_audio_started` accept only the
consumer's existing identity-checked delivery facts. C does not write memory or
Store state, and incomplete replies still require the existing delivery ledger.
Revoking fallback permission prevents pending fallback output from being handed
off; it does not claim that a remote model or GPU physically stopped.

## Minimal consumer change and owners

E replaces only the generation call after PM freezes the permission source:

```diff
-provider.generate_segments(&request, generation, sender)
+provider.generate_segments_with_route_policy(
+    &request, generation, sender, route_policy.clone())
```

`route_policy` is constructed by the trusted teaching owner from its permission
decision before this call. The owner keeps a clone, revokes it when permission
is withdrawn, and still uses `cancel`/`cancel_owner` for ordinary cancellation.
D's current shown/audio receipts reach E through the existing PM-owned routes;
E validates their identity and invokes the matching fence method. E retains its
current memory/write-after-delivery decisions. No additional endpoint, JSON
field, Store migration, or browser behavior is implied by this diff.

**WAIT_DEP PM:** freeze permission provenance and receipt adapter with a contract
commit; **WAIT_DEP E:** adopt the new C call and bind validated delivery facts;
**WAIT_DEP D:** supply the already agreed accurate shown/audio facts through that
adapter. C's implementation remains independently testable and READY_INTERFACE.
These dependencies do not block other C runtime and acceptance work.

## Required validation

Run the C teaching route tests through the public new API with scripted model
transports: immutable snapshot, missing runtime, invalid complete local JSON,
no permission, first handoff, shown/audio fences, cancellation on both sides of
dispatch, revocation, one fallback limit, explicit DeepSeek primary, and the
queue/local/remote shared deadline. Real Windows DPAPI/DeepSeek, Omni output
quality, browser delivery and memory integration require separate evidence.
