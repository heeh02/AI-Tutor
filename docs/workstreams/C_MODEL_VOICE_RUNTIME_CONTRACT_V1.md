# C model and voice runtime: compatibility proposal v1

Workstream: Pro C. Code baseline: `300de384424175f809d2a4b5b2679971e5176342`.
Business semantics: task-pack `09_CONTRACTS_AND_OWNERSHIP.md`, PM decision v0.1, C4.

This is the C producer proposal with concrete examples, submitted before the
implementation. It is not a PM-frozen cross-workstream contract. The baseline
request/response contracts remain the compatibility authority. PM must publish
the shared fixture/contract SHA before A/D/F depend on the new evidence fields.
No shared route, UI, dependency, Store, or shared fixture file is owned here.

## 1. Capability evidence

Keep catalog `protocol_version: 1`, model IDs, tasks, and the existing
`adapter_registered`, `weights_installed`, `selected`, `ready`, and
`readiness_basis` fields and types. Correct their evidence: metadata alone does
not install weights; a file alone does not show a loaded inference runtime.
Add `evidence.version: 1` to each model, with separate asset, runtime, and
inference facts. Existing readers can ignore this optional object.

Example: a selected Omni model has all pinned assets at their expected sizes,
but its service has not completed loading and warmup:

```json
{
  "id": "qwen_omni",
  "adapter_registered": true,
  "weights_installed": true,
  "selected": true,
  "ready": false,
  "evidence": {
    "version": 1,
    "assets": {
      "state": "present",
      "basis": "pinned_file_sizes",
      "missing_files": [],
      "size_mismatch_files": []
    },
    "runtime": "not_ready",
    "inference": "not_observed"
  }
}
```

Negative cases: no model directory is `missing`; metadata without weights is
`metadata_only`; missing shards or wrong sizes are incomplete asset evidence.
Names in diagnostic lists are fixed relative asset names, never private paths.
`weights_installed: true` means the reported lightweight asset checks passed,
not that cryptographic verification or inference occurred. Polls only read
bounded metadata and stat the defined files. Full hashes remain a load-time or
explicit verification operation.

DeepSeek local credential preflight is represented separately from remote
success; it cannot set inference evidence to successful. SAPI readiness comes
from its real owner initialization. The implementation and tests must also
distinguish the selected Qwen TTS engine from other managed speech engines.

Producers: C capability catalog. Consumers: A planning capability, D status
display, F diagnostics. **WAIT_DEP PM** for shared fixture freeze; D/F can use
existing fields until that freeze.

## 2. Omni sidecar work ownership

The existing chat and speech endpoints share a service-owned inference lane.
Only the synchronous engine callable's actual exit releases it. The HTTP
request task is a waiter, not the owner of that running callable.

| Situation | Engine admission and result |
|---|---|
| Queued request cancelled, disconnected, or expired | No engine entry |
| Running request cancelled, disconnected, or expired | Caller stops waiting; late result discarded; lane held until engine exit |
| Engine returns or raises | Record actual exit; release lane; eligible next request can enter |
| Shutdown | Reject queued/new work, invalidate active result, finish or observe owned work; never stop unrelated processes |

This implementation does not claim cooperative GPU interruption. A cancelled
waiter, HTTP abort, or timeout is not an engine-stop receipt.

Keep successful JSON and WAV bodies compatible. On the already authenticated
`GET /v1/models`, add an optional `x_ai_tutor.runtime` snapshot:

```json
{
  "schema_version": 1,
  "instance_id": "00000000000040008000000000000001",
  "queued": 0,
  "active": null,
  "events": [
    {"seq": 7, "elapsed_ms": 100, "work_id": 3, "operation": "chat", "event": "caller_cancelled", "reason": "disconnect", "phase": "running"},
    {"seq": 8, "elapsed_ms": 150, "work_id": 3, "operation": "chat", "event": "engine_exited", "reason": "returned"},
    {"seq": 9, "elapsed_ms": 151, "work_id": 4, "operation": "speech", "event": "admitted"}
  ]
}
```

The event buffer is bounded. Work IDs and sequence numbers are scoped to
`instance_id`; they are not learner, activity, or action execution identities.
Only fixed reason codes and counters are retained, with no prompt, model
output, credential, or raw media. A running cancelled work remains `active`
until actual engine exit. Unauthenticated health remains compatible and does
not expose the detailed work log.

An optional private header `X-AI-Tutor-Timeout-Ms` carries the caller's remaining
relative inference budget. A missing header retains a bounded default. Invalid
budgets are rejected; zero/exhausted budgets cannot admit work. The Rust client
keeps `infer(payload)` and adds:

```rust
pub(crate) async fn infer_with_timeout(
    &self,
    payload: serde_json::Value,
    remaining: std::time::Duration,
) -> anyhow::Result<serde_json::Value>;
```

Motion routing supplies the remaining part of its original registration-based
90-second deadline. Waiting, local inference, optional fallback, and final
delivery still share that original deadline. Cancelling the HTTP future does
not authorize a second simultaneous local generation.

Fixed error categories are `deadline_exceeded` (504),
`client_disconnected` (499, usually no deliverable connection), and
`service_stopping` (503). Existing request normalization and authorization
remain in force. No external action/cancellation route is added.

## 3. Verification and ownership

C1 owns capability implementation and asset-negative fixtures. C2 owns
`omni.rs` and sidecar lifecycle/engine tests. C parent owns provider/routing
integration and this proposal. C3 owns separate `scripts/validation/c_*`
product-entry probes and their `test_c_*` report tests.

Required offline evidence: bounded fake engine across chat and speech with
maximum engine concurrency one; queued cancellation without entry; running
cancellation without early lane release; disconnect/deadline/error recovery;
shutdown and stale-result rejection. Rust route/API tests continue to exercise
the real modules with synthetic providers, including explicit DeepSeek primary
selection even when fallback permission is false.

**WAIT_ENV:** real model validity, actual GPU stop/exit and memory recovery,
Windows DPAPI remote fallback, ASR transcript quality, PCM playback, and human
listening each need separate execution evidence. Probe reports must separate
those from protocol tests and retain each run as a distinct single sample.
