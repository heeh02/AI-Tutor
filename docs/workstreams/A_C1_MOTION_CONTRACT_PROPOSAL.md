# A · C1 motion contract proposal v1

Date: 2026-11-30 (Asia/Singapore). Producer: Pro A. Consumers: B renderer, D page lifecycle; PM owns HTTP integration and shared fixtures.

Base: `300de384424175f809d2a4b5b2679971e5176342`.

**Proposal status:** implements the business semantics of task-pack `09_CONTRACTS_AND_OWNERSHIP.md` (PM decision v0.1). There was no published C1 wire-contract commit or `integration/companion-next` branch at discovery. This document and the adjacent JSON are A-owned proposals, not a claim of PM approval. B must validate the rig declaration and lifecycle behavior; PM publishes the shared fixture and frozen commit before production integration. No shared contract file is overwritten by this branch.

## Compatibility and delivery boundary

The existing plan request remains valid and returns `execution.status=planned_only`. It never creates an executable candidate. The new planning form adds all three fields `contract_version`, `expected_identity`, and `renderer`, and requires an explicit stable `request_id`. Partial or explicit-null envelopes are rejected. A new request reaching an unwired legacy planning handler fails with `motion_execution_runtime_required`; it does not silently gain permission or discard identity checks.

The proposal is additive. Existing plan/provider/fallback fields and the planning constraint version `lite_motion_v1` remain separate from the actual renderer rig. A1 preserves the existing model router's single registration, bounded wait, cancellation, and explicit fallback permission. The handler releases both control and execution locks during model waits.

Production integration needs one `Mutex<MotionExecutionKernel>` per Workstation. There is no global map keyed by process, address, learner, or renderer. Named handler methods accept that runtime explicitly so actual Workstation/Store tests run before PM adds its field and routes. A-owned modules never modify the education Store.

## Common identity and renderer envelope

`contract_version` is the exact string `companion_motion_c1_v1`. `expected_identity` has exactly `namespace`, `learner_id`, `learner_epoch`, `session_id`, and `generation`; it is captured by the caller before sending, then checked against current server identity before model admission and every execution operation. Namespace is `real` or `simulator`; integer counters are nonnegative JavaScript-safe integers. Renderer and sequence identifiers are bounded. Unknown fields are rejected.

Registration declares a unique `renderer_instance_id` and the actual implementation:

```json
{
  "contract_version": "companion_motion_c1_v1",
  "expected_identity": {"namespace":"simulator","learner_id":"learner-a","learner_epoch":0,"session_id":"session-a","generation":0},
  "renderer_instance_id": "mount-a",
  "rig": {"rig_id":"xiaoyu_lite","rig_version":"wave_stay_v1","named_actions":["wave"]}
}
```

Core issues the `renderer` binding `{renderer_instance_id, execution_epoch, rig_version}`. The execution epoch is server-issued. Same-current-registration retry is idempotent; a retired mount ID cannot displace the current mount. A replacement mount invalidates pending candidates and prior authorizations. The declaration is an allowlisted browser capability claim, not independent proof that browser joints moved.

**Registration amendment:** a different mount ID replacing an existing mount under the same identity must include `replaces_renderer`, equal to Core's current full renderer binding. Core compares it before making any change. First registration and a new current identity need no predecessor. A successful same-current-ID retry remains idempotent even when it resends the original predecessor. This prevents a previously unseen old page's delayed first registration from replacing an already registered newer page. B/D read the current binding from the world projection when recovering a lost registration response, and perform a fresh comparison before replacing it. Every host-invalidated registration requires a fresh ID, even when the DOM is retained.

All subsequent messages carry the contract, full expected identity, and that renderer binding. Claim takes only the saved `request_id`; it never accepts a caller-supplied plan. Only a server-validated `wave`, exactly 1,200 ms, root `stay` without a target, and empty keyframes is eligible. Other plans remain available through the legacy planning path, without execution authority.

## Proposed handlers and routes for PM

Names below are proposed routes to freeze together; the implementation exposes named handlers without editing PM-owned `server.rs`.

| Proposed route | Handler | Additional request fields |
|---|---|---|
| POST `/api/companion/renderer/register` | `register_companion_renderer` | Registration form above |
| POST `/api/companion/motion/plan` | `plan_companion_motion_with_execution` | Existing planning fields + common envelope |
| POST `/api/companion/motion/claim` | `claim_companion_motion` | `request_id` |
| POST `/api/companion/renderer/observe` | `observe_companion_renderer` | `observation_seq`, `position`, `yaw_deg` |
| POST `/api/companion/motion/receipt` | `receipt_companion_motion` | `execution_id`, `receipt_seq`, `status`, conditional `reason` |
| POST `/api/companion/motion/execution/cancel` | `cancel_companion_execution` | `request_id`, `reason` |
| POST `/api/companion/motion/execution/status` | `companion_execution_status` | `request_id` |

The existing planning cancellation route remains compatible. PM must also connect a lifecycle invalidation hook at session/profile transitions, new input, shutdown, and other host cancellation sources. B/D stop local motion immediately on browser lifecycle events and submit interruption/cancellation when possible. The server cannot infer a physical or local stop from an HTTP abort.

For `hidden`, `unmounted`, `reduced_motion`, `context_lost`, and `character_changed`, the execution-cancel handler retires the **whole mount** and all its pending requests, returning `renderer_retired=true`. The bridge also cancels only that mount's still-pending provider registrations, preventing a local failure from starting a remote fallback after retirement. If no action has been requested, B may supply a fresh valid `request_id` to deliver the lifecycle event. `explicit_cancel`, `preempted`, `start_pose_unreachable`, and `lease_expired` remain request-scoped. If B can deliver an `interrupted` report, it must do so before whole-mount retirement; old-binding packets arriving later are rejected. A repeated lifecycle packet can report a retired binding error; it cannot revive the mount. On resume B registers a fresh ID with the current predecessor binding. No cancellation response proves local execution or an engine has physically stopped.

## State, idempotence, and deadlines

Planning reserves the request ID before starting the model. Candidate content is stored server-side after identity, renderer, world, rig, and timeout checks. Request IDs are retained as bounded tombstones; exhausted capacity fails closed rather than evicting an ID and allowing re-execution. The limits are 256 request IDs per registered mount and 1,024 registration IDs per Workstation kernel. A renderer remount receives a distinct execution epoch, seeded randomly for each Workstation and increased monotonically within JavaScript-safe range. Old binding requests remain invalid after the old request table is released. No data is persisted as educational memory.

Claim checks the current identity, mount, actual rig, planning facts, candidate deadline, and a fresh root observation. Claim returns one execution ID and the saved plan. A retry returns the same execution ID and remaining lease; it never renews the deadline. B must deduplicate by execution ID. A successful server claim means **authorized**, not renderer-started or completed. If the preceding mount had an unconfirmed live grant, a remount cannot claim another wave until that grant's original lease expires. Planning can proceed during this bounded wait.

Receipts report `started`, `completed`, or `interrupted`. Completion requires accepted start. Sequence numbers are positive JavaScript-safe integers. An exact duplicate of the accepted receipt is idempotent; conflicting duplicate or lower sequence is rejected. Terminal states cannot return to started/running. Revocation and expiry reject a late completion. A missing final receipt is `expired_unconfirmed`; server revocation is `revoked_unconfirmed`, not proof of stop. A renderer's accepted completion is explicitly a browser report.

| Time bound | Proposed value | Meaning |
|---|---|---|
| Planning budget | Existing 90,000 ms | Includes queue, provider attempts, and final control wait |
| Candidate claim window | 10,000 ms after ready | Candidate cannot be newly claimed later |
| Execution lease | 5,000 ms from claim | Never renewed by retry, observation, or status polling |
| Observation freshness | 2,000 ms from Core receipt | Last accepted browser report, not sensor time |
| Named action duration | 1,200 ms | Includes B's bounded entry/exit; reject if impossible |

Fixed interruption/cancel reasons: `explicit_cancel`, `preempted`, `hidden`, `unmounted`, `reduced_motion`, `context_lost`, `character_changed`, `start_pose_unreachable`, `lease_expired`. No prompt or model text enters reason codes.

Only still-pending C1 reservations can cancel a model slot. An unknown, ready, or terminal request ID never cancels a legacy planning call that happens to reuse that ID. Production routing must use `plan_companion_motion_with_execution` for both request formats so its pending-ID check also covers the provider/kernel retirement window. Legacy ID reuse remains available when no bound planning reservation is pending.

## World projection and observation

Observation is low-frequency or event-driven, with its own ordered `observation_seq`. Root `position=[x,y,z]` requires finite coordinates: x in [-1.25,1.25], y=0, z in [-0.25,1.5]; yaw is [-180,180] degrees. Receipt and observation sequences are independent. Observation does not create a completion receipt or replace the canonical action lifecycle.

The world exposes the last accepted browser pose, source, Core receipt age/freshness, and action state associated with the same mount and identity. One preceding mount's action report is retained for the same identity so a remount does not silently erase an unconfirmed outcome. Renderer binding/rig are planning premises. Continuous position/yaw, observation age/sequence, and current/previous action progression are excluded from `world_revision`; updating them cannot starve an in-flight plan. Claim still checks fresh pose and the currently supported wave contract. Server-side camera planning premises keep their existing checks.

## Required examples and next owners

`A_C1_MOTION_EXAMPLES.json` supplies request examples and six lifecycle scenarios: success, preemption, duplicate delivery, old mount, late receipt, and lost receipt. It also supplies forbidden claim-plan, moving-root, keyframe, and unknown-action cases. Tests exercise the implementation rather than treating this document as the implementation.

PM: review/publish frozen C1 commit and apply the exact field/routes/lifecycle patch. B: confirm rig version, execution-ID deduplication, pose limits, actual-start checks, 12 Hz/60 Hz behavior, and browser receipt delivery. D: capture full identity and mount when the user acts; coordinate the existing 20-second UI timeout with the 90-second planning budget, and explicitly cancel on timeout. F: integrate assets and Windows evidence. The A handoff records concrete tests and `WAIT_DEP`/`WAIT_ENV` rather than claiming the whole browser path is verified.
