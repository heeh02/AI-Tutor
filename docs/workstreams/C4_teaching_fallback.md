# C4 teaching fallback implementation

C provides an opt-in Rust API for the local Omni teaching route. The teaching owner can authorize one DeepSeek fallback for one immutable request and generation. Existing callers of `generate_segments` and `generate` retain their startup-selected provider. The shared HTTP adapter is pending the PM contract freeze. The producer proposal defines the API and consumer signatures. [C teaching route proposal v1](C_TEACHING_ROUTE_CONTRACT_V1.md)

## Routing and handoff

| Condition | Action |
|---|---|
| Request data differs from the policy binding, or the request and owner generations differ | Return a fixed error before registration or background preemption. |
| Omni succeeds and the strict complete-reply validator accepts its output | Forward typed segments and return the validated local reply. |
| Omni is unavailable, fails its call, or produces invalid output before any handoff | Check the trusted permission, active generation's cancellation signal, delivery fences and remaining budget. An eligible call claims one DeepSeek attempt across all policy clones. |
| Local preparation fails, the sidecar reports deadline expiry or HTTP 499, or the Omni owner signals stop | End the call. Owner stop and caller disconnection remain separate runtime causes. |
| A segment has reached the bounded upstream channel, or the owner has observed shown or audio started | Close automatic provider switching for this policy. An invalid final record can still leave an already-transferred valid prefix. |
| Cancellation, consumer closure or timeout while a provider is pending | Drop the pending Rust operation and discard untransferred output. The owner retains its ledger for any earlier prefix. |
| An admitted fallback is awaiting its first segment when an earlier shown/audio receipt arrives | Drop its pending result. A receipt for a segment already handed off by this fallback permits the same stream to continue. |
| Permission is revoked during the fallback | Wake the waiting route and reject further handoffs. Previously dispatched input or transferred output may already have reached its destination. |
| DeepSeek is selected as primary | Use its configured thinking arm once. Its direct selection has independent authority from the fallback permission. |

One registration and one foreground semaphore permit cover the authorized route. The 90-second deadline starts at registration, includes queue and output backpressure, and passes its remaining duration to the Omni sidecar. DeepSeek fallback uses the non-thinking arm. The bounded relay reserves capacity on the existing upstream channel before it closes the handoff fence and transfers a typed segment. This records an upstream enqueue. The consumer owns visible-text and audio-start receipts.

The domain-separated SHA-256 binding covers the complete serialized request, including private request fields and the positive matching generation. Serialization is capped at 128 KiB. The local complete-object format and the DeepSeek metadata stream use the same request data, pinned system text, teaching policy and source schema. Each format keeps its existing output instructions and validator.

## Inspecting a route

The existing `KimiProvider::status()["metrics"]["last_foreground_segments"]` supplies the most recent foreground diagnostics. The following projection shows a synthetic successful fallback. Its digest uses request ID `teach-demo`, learner `synthetic`, generation 7 and `context.evidence = []`.

```json
{
  "selected_provider": "qwen_omni",
  "route_target": "deepseek_flash",
  "provider": "deepseek_flash",
  "fallback_from": "qwen_omni",
  "fallback_reason": "teaching_invalid_output",
  "context_snapshot_id": "4b7744b2012014cdf5349eae6b255056f637e21bb2b974f5655c4c8c365cb25f",
  "segments_enqueued": 1
}
```

`route_target` identifies the last candidate considered, including a locally unavailable candidate. `provider` first becomes observable after an upstream handoff or a successful final validation. It can remain null on a call that produced no deliverable. `fallback_from` and `fallback_reason` record admission to fallback. The fixed reasons are `teaching_candidate_unavailable`, `teaching_provider_failed` and `teaching_invalid_output`. `candidate_evidence` projects only the last candidate's numeric HTTP status and Boolean send/stream observations when its transport supplies them.

## Consumer wiring

PM freezes the trusted source of fallback permission and identity-checked delivery receipts. E creates the policy before the foreground teaching call, retains a clone and passes it to `generate_segments_with_route_policy`. It forwards a validated D shown receipt to `mark_shown()` and an actual, identity-checked audio start to `mark_audio_started()`. E calls `revoke_remote_fallback()` on consent withdrawal and the existing provider cancellation API on profile changes or generation retirement. Consumer-side generation filtering and the delivery ledger still apply to segments previously handed off. This producer performs no Store writes. [Minimum integration diff](C_TEACHING_ROUTE_CONTRACT_V1.md#minimal-consumer-change-and-owners)

## Reproducing software evidence

From the Rust workspace run the new test module with its full qualification.

```sh
cargo test --locked -p ai-tutor --lib teaching_routing::tests
```

The suite uses temporary copies of the repository prompt/schema, scripted provider dispatch, the real foreground gate, the real complete-reply/metadata validators, bounded caller channels and Tokio's controlled clock. It includes an actual absent local runtime, an invalid final after a valid prefix, cancellation with further segments under backpressure, both DeepSeek primary arms, late receipts/revocation, a changed request before preemption, and a 70-second queue followed by 15 seconds of local wait and an expiring remote attempt.

C owns the implementation in `teaching_route_policy.rs`, `teaching_routing.rs`, `foreground_provider.rs`, and the entry-point wiring in `kimi.rs` and `kimi_acp_stream.rs`. The dedicated regression suite is `teaching_routing_tests.rs`. Real Windows DPAPI/DeepSeek and installed Omni inference are **WAIT_ENV**. End-to-end PM/E/D permission and delivery wiring is **WAIT_DEP**.
