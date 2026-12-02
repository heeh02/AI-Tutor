# E selective forgetting v1

**READY_INTERFACE** for PM and D to review. The proposed request shapes below require PM freeze and UI integration. The current memory DELETE route and the previous source-closure behavior stay available under their existing contract during this transition.

## What the user confirms

| Operation | Selected item | Affected records | Records preserved |
| --- | --- | --- | --- |
| `forget_summary` | One stored summary | Selected summary, summaries that explicitly used it as input, their vector indexes, exposed applied-candidate payloads and finish-state references | Raw events, independent summaries that cited the same events, independently sourced dialogue |
| `withdraw_source` | One stored event in the selected learner and namespace | Selected event, direct summaries, explicit downstream summaries, directly evidenced turns, dependent state fields, jobs and indexes | Other raw sources of mixed summaries and summaries that depend only on those sources |

The following example uses A citing x, B citing x and y, C citing y, and D citing z with an explicitly recorded dependency on A.

| Selection | Source removed | Summary IDs disabled | Live afterward |
| --- | --- | --- | --- |
| Forget A | none | A, D | x, y, z, B, C |
| Withdraw x | x | A, B, D | y, z, C |

`memory_source_links` identifies source inputs and their versions. A trusted derivative producer records a genuine summary input with `register_memory_dependency(lid, derived_memory_id, input_memory_id)` in its write transaction. Both endpoints must be live evidence for the same learner. Duplicate registration is idempotent and cycles are rejected. Existing rows have no inferred summary edges. A `supersedes` list records replacement history. A correction with independent evidence can therefore survive erasure of the replaced summary.

Recalling or indexing a derivative rechecks every recorded input against current source versions, structured-answer receipts, comparison availability and activity authorization. An ordinary source correction can therefore make the derivative unavailable independently of selective erasure. An activity-scoped input requires the same activity or a live explicit ancestor. A cross-session derivative can use only eligible, persistent cross-session evidence. Generic correction cannot rewrite a structured answer through a dependent summary. A legacy hard delete preserves an input ID as long as a surviving summary cites it, so the missing evidence keeps that summary unavailable.

The preview also shows explicit structured-answer dependencies. Withdrawing a question, prior answer or referenced hint turn can invalidate a later answer's educational interpretation. Its primary spoken or written answer remains stored. Comparison backgrounds and continuation choices depend on the original live source IDs and versions. The preview identifies any affected comparison and direct continuation link. Ordinary ancestry and comparison projections are recomputed by their Store readers.

## Store and proposed route integration

```rust
store.preview_selective_forget(learner_id, mode, target_id)?;
store.commit_selective_forget(learner_id, mode, target_id, learner_epoch, preview_digest)?;
```

PM owns the authenticated HTTP route. Resolve the currently authorized namespace and learner under the workstation control lock, call Store preview and show the actual returned impact through D. After the user approves, repeat the identity check and call Store commit with that exact epoch and digest. Coordinate pending foreground model, audio and browser work through the existing cancellation path for the affected session before further delivery. The teaching runtime registers its final lexical or semantic payload before contacting the provider. The confirmed impact supplies identifiers for the existing runtime cancellation paths.

### Proposed preview input

```json
{"schema_version":1,"namespace":"simulator","learner_id":"sim_example","mode":"forget_summary","target_id":"memory_A"}
```

The preview returns `schema_version`, `namespace`, `learner_id`, `learner_epoch`, `mode`, `target_id`, `preview_digest` and `impact`. The SHA-256 digest covers the identities, claims, live source versions and affected dependency graph. Preview exposes IDs and reasons without source or summary text. Impact fields identify source IDs, summary IDs and reasons, summary edges, turns, changed session-state fields, vector model/index keys, candidate IDs, job IDs, provider request IDs, affected structured answers, cancelled session work, comparison IDs and continuation-session IDs. The `tutor_streams` and `tutor_segments` fields identify each affected request, segment sequence and reason. The digest binds delivery revisions and speech receipts. A stale provider run from a previous generation cannot cancel a newer independent request. D should render the categories present in the response.

### Proposed confirmation input

The client returns the digest from the displayed preview. The runtime can match the confirmed `affected_turns` entries to exact turn ID, request ID, session ID, generation, role and status.

```json
{"schema_version":1,"namespace":"simulator","learner_id":"sim_example","mode":"forget_summary","target_id":"memory_A","learner_epoch":2,"preview_digest":"<exact 64-character SHA-256 from this preview>"}
```

| Input or intervening change | Store result |
| --- | --- |
| Unknown mode, foreign owner, absent source or erased summary | Reject |
| Changed source version, correction, changed affected edge, new affected record, or changed learner epoch | Reject the stale confirmation and require a fresh preview |
| Matching preview | Recompute the graph under SQLite `BEGIN IMMEDIATE`, apply it atomically, return the same impact plus `committed: true` |
| Retried confirmation after commit | The consumed target is no longer eligible. The Store applies no second change |
| Failed write | Roll back records, decisions, indexes and source invalidation together |

For a conflict, the route can call `Store::selective_forget_repreview(&error)` and return HTTP 409 with the contained JSON. A stale digest or epoch returns `{"code":"stale_preview","action":"preview","preview":{...}}` with the freshly computed impact and digest. The client displays that impact and obtains fresh confirmation. A removed or unavailable target returns `{"code":"target_unavailable","action":"refresh_targets","preview":null}`. Other failures use the route's ordinary error mapping.

## Retention and automatic work

Forgotten summaries retain identity and original source relationships for correction lineage. Store clears their stored claim, marks the row inactive, removes its vector and clears the payload of applied candidates linked to it. Withdrawing an event physically deletes the selected event row and leaves its version/status metadata available for invalidation checks. The learner-wide epoch stays stable, so unrelated jobs and vector caches can continue to serve the learner. A changed state revision or cancellation of in-flight work invalidates jobs bound to that exact session snapshot. If a job originally received both x and y, a previously applied candidate that cited only y keeps its review metadata when its independent summary and all of its cited evidence still pass validation. Pending candidates from that invalidated job lose their authorization to run.

The durable review decision stores a SHA-256 signature of the persisted claim text, its kind and scope, and its ordered unique source-ID set. Automatic writers reject the same persisted claim after reopening the database. A differently worded claim or different source set is a separate candidate. A genuine later correction has its own explicit evidence. These rules preserve independent summaries sharing source x and avoid promising semantic equivalence detection.

The additive migration creates `memory_summary_dependencies` and `selective_forget_decisions` without rewriting historical evidence. Full learner erasure clears those tables for that learner. The software regression uses the production Store, temporary SQLite, synthetic events and normalized test vectors. Run `cargo test --locked -p ai-tutor --test selective_forget` on a supported toolchain, or select `selective_forget` via the E Linux integration harness. The HTTP authorization/confirmation UI and actual browser cancellation require PM/D integration.


## Tutor requests that have read the evidence

The teaching path calls `Store::bind_tutor_context(&request)` on the final payload. The Store verifies the running request, actual input turn, namespace, learner epoch, session and generation. A stored receipt contains the digest of the payload plus the identities, versions and digests of the evidence sources, slow memories, displayed turns and verified answer interpretation actually present in that request. The two tables are `tutor_request_contexts` and `tutor_request_context_inputs`. Neither table contains original words. The same request ID may repeat an identical, current payload. A changed payload, stale version, wrong input turn or unauthorized activity fails before provider dispatch.

When a request triggered by the learner's y included summary A or source x, withdrawing x or forgetting A also covers the assistant output that consumed the selected evidence. The unselected input y remains in the learner's history. A running, registered request is included even before it has an assistant turn. An observed reminder from a removed reply can also invalidate a structured answer's interpretation, its summary and later requests that used them. The Store follows these recorded relationships until no more affected turns are found. For an older displayed hint lacking its turn ID, multiple independently displayed identical texts are alternative witnesses. Removal of the last surviving witness invalidates a request that read that scalar.

`provider_request_ids` identifies all affected provider records, including completed history. `affected_provider_requests` gives exact active request, session and generation bindings for runtime cancellation. A completed request can still have an affected assistant turn for display or playback cleanup. Older requests without a context receipt use their existing persisted citations and turn relationships. Full learner erasure also purges both request-context tables for that learner. The `request_context` regression exercises the final production context projection using temporary SQLite and synthetic inputs.
