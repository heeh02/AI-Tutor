# B C1 adapter and production enablement

Reviewed producers: v1 checkpoint `b9c3797ebd446a1b3a92d910704a45462803fb93`;
v2 source `84c9fda406b7208a9508b681d28cd316fd022c7d`, A handoff
`c1280654ff54930105dab51ba35b0c650a84c5ae`.
Wire versions: `companion_motion_c1_v1` and explicit `companion_motion_c1_v2`.
Local grant/receipt port: `b_renderer_v1`; measured-pose port: `b_pose_guard_v1`.
**Proposal compatibility is implemented and tested. PM freeze and production
HTTP/UI enablement remain WAIT_DEP.** No production route or model is activated
by importing these modules.

## Concrete adapter

`CompanionC1Transport` in `frontend/companion-c1-transport.js` implements the
existing async coordinator's `plan`, `claim`, `receipt`, `cancel` ports. Its
constructor requires a renderer, an explicit `{version,commit_sha}` contract pin,
and `send(operation,body,{signal,timeout_ms,contract})`. `send` returns
`{status: HTTP_status_number, body: parsed_JSON}`. D retains the HTTP error status
and body so a definite stale rejection can be distinguished from an outage.

After PM freezes the contract, the JS coordinator path is wired as follows:

```js
import { CompanionC1Transport } from './companion-c1-transport.js';
import { CompanionExecutionBridge } from './companion-execution-bridge.js';

// Arguments are owned by D/PM and supplied from the agreed integration.
export function connectCompanion(robot, identity, frozenContract, send, getPredecessor) {
  const transport = new CompanionC1Transport({ robot, contract: frozenContract, send, getPredecessor });
  const bridge = new CompanionExecutionBridge({ robot, contract: frozenContract, transport });
  const result = bridge.bind(identity);
  if (!result.ok) { bridge.dispose(); throw new Error(result.reason); }
  return bridge;
}
```

The actual click captures `bridge.snapshot().binding` and calls
`bridge.requestWave({binding,instruction,allow_remote_fallback:false})`. Only an
explicitly authorized fallback may set that flag true. Cancellation/disposal is
local first; the return value from a network cancel is not a renderer receipt.
Use one owner per element. The optional Yew `motion_command`/`on_motion_event`
path already owns its renderer; do not attach this independent JS coordinator
to the same element. D can instead call the transport with the Yew-captured ID
and full tuple and send its normalized grant back in `kind:"authorize"`, retaining
the same cancellation and receipt queue policies in D's long-lived state.

The producer's proposed operation mapping is below. It is an integration review
map, not a default route table installed by this adapter:

| Operation | A proposed POST path | Ownership |
|---|---|---|
| register | `/api/companion/renderer/register` | A implementation, PM host/router |
| plan | `/api/companion/motion/plan` | A implementation, PM host/router |
| observe | `/api/companion/renderer/observe` | A implementation, PM host/router |
| claim | `/api/companion/motion/claim` | A implementation, PM host/router |
| receipt | `/api/companion/motion/receipt` | A implementation, PM host/router |
| cancel | `/api/companion/motion/execution/cancel` | A implementation, PM host/router |

## Mappings and failure semantics

- C1 v1 maps only `xiaoyu_wave_v1` to `xiaoyu_lite/wave_stay_v1`, accepting exactly
  a 1,200 ms wave, stay root and no keyframes. Explicit C1 v2 maps only
  `xiaoyu_upper_body_v2` to `xiaoyu_lite/upper_limb_v1`, declaring the implemented
  `rest,wave,nod,listen,think` table and `single_arm_v1` on left/right. Its named
  and keyframe plans allow 100–10,000 ms; real rig entry/exit reachability can
  still reject a short, physically unreachable local transition. Selecting a
  contract version never silently changes the renderer profile.
- The browser mount ID/epoch and server mount ID/epoch remain separate. Every
  local tuple receives a new random wire ID. Registration serializes, uses the
  exact known predecessor, and rechecks the local owner after each await.
  `getPredecessor()` may provide D's trusted current server binding on reconnect;
  it never guesses an epoch. A stale predecessor fails A's comparison.
- An ambiguous registration is recovered by replaying its identical body before
  registering another mount. `reconcileRegistration({contract,signal})` exposes
  that recovery. Concurrent recovery joins the same serialized history. An abort
  before any transport dispatch creates no phantom registration during cleanup.
- `plan` accepts only A's nested `execution.status=candidate_ready` with matching
  identity, mount, request, virtual-only flags, finite live candidate lifetime and
  the narrow plan. It normalizes to `planned_only`, never an authorization.
- Named claims capture the actual root, bounds-check x/y/z, normalize yaw, and
  send a new observation sequence. A planning-time or duplicate observation
  does not refresh the two-second freshness window. A keyframe request instead
  reserves and observes one actual root/arm pose as described below. Claim sends
  only the captured envelope and saved request ID, never a plan supplied by the
  caller at claim time.
- Only `authorized/server_authorization`, sequence zero, no prior receipt and
  an exact saved plan can produce a local grant. A `started` replay cannot replay
  a motion. The wire execution ID must equal A's exact epoch/request formula.
  A legal 96-character request may produce a longer wire execution ID; preserve
  it losslessly and use a stable bounded local alias. Receipts translate back to
  the original wire ID and acknowledgements back to the same local alias.
- The local monotonic deadline is at most claim-send-time plus the returned
  remaining lease. Thus full claim RTT is charged. Replays retain the earliest
  observed cutoff even when too short to execute. Same-request claims serialize;
  a late known rejection cannot undo a newer cutoff. A definite first rejection
  that created no authorization does not shorten a later genuinely new lease.
  V1's maximum lease is 5,000 ms; v2's is the saved duration plus 2,000 ms.
- Wire receipts omit local `elapsed_ms`, `request_id`, source and bridge fields.
  `reason` is omitted for started/completed, as A requires, and restricted to A's
  reason enum for interruption. Only an exact echoed `last_receipt` confirms a
  report. A replay of an accepted start after revocation/expiry confirms that
  start only; it does not confirm completion or local stop.
- Definite stale/retired/expired/conflicting receipt rejections are returned as
  `accepted:false,unconfirmable:true` on the captured tuple. The coordinator
  records them as unconfirmed and releases that queue entry without calling it
  delivered. This prevents an old mount from permanently blocking a new mount's
  facts. Transient failures remain retryable, and retry never replays rendering.
  A rejected started report with `motion_start_pose_epoch`,
  `motion_start_pose_stale`, `motion_execution_revoked` or
  `motion_execution_expired` also stops the still-owned live local action. A's
  ownership-observation path can revoke before receipt validation, so its actual
  `motion_execution_revoked` response is covered as well as the explicit pose
  errors. An old rejection never cancels a replacement binding.
- The bridge propagates lifecycle reasons even for idle registered mounts. It
  offers a matching already observed terminal at most 10 seconds to upload before
  server retirement. A pending plan's cancellation never waits for unrelated old
  receipts. Register/observe/claim/cancel attempts have a 10-second upper bound;
  the entire plan/register/claim flow retains the 90-second user-intent budget.
  Pose observation and claim are further capped by the reservation's 250-ms
  local startup deadline.
  Cancellation-ignoring promises and late ACKs cannot revive state.

Local reasons `voice/preempted_*` and timing gaps map to `preempted`; offscreen
maps to `hidden`; actual renderer failures map to `context_lost`; unreachable rig
poses map to `start_pose_unreachable`. Privacy/profile/owner loss maps to
`unmounted`, retiring the virtual server mount. Detailed local diagnostics stay
in local events; timing gaps are not falsely reported as physical WebGL loss.

## C1 v2 measured-pose custody

`B_C1_V2_POSE_GUARD.md` was committed and published before the new mapping.
The local port does not add fields to `b_renderer_v1` grants or receipts.

1. After a bounded single-arm candidate is received, the adapter calls
   `reserveMotionPose` on that exact robot binding. The same motion arbiter holds
   the current root and arm; there is no animation or started receipt. The
   immutable reservation reports all actual shoulder/elbow/wrist axes, motion
   ownership and a positive ownership epoch. Its local lifetime is at most
   250 ms. Unrelated expression and device-readback pivots are independent.
2. The adapter validates that report against the plan and full captured binding,
   then sends root plus `joint_pose`. The acknowledgement must echo the exact
   table and observation sequence. Repeated claims reuse this capture. An
   ambiguous observation retries the identical body/sequence; a successful
   observation is not replaced. This preserves A's first-claim pose and cannot
   renew its startup window.
3. The claim's exact nine-field `pose_binding` must match the original side,
   observation sequence, ownership epoch, targeted joints/axes, actual starting
   angles, first-frame time and age/window bounds. Local confirmation binds its
   execution ID and canonical plan. The deadline only decreases: minimum of
   capture expiry, claim-send plus remaining window, and every previously
   observed local deadline. Full network time is charged conservatively.
4. `executeMotion` checks the seal, current actual joints and ownership again,
   atomically transfers its hold to execution, and enforces the startup cutoff
   at the end of the first successful positive-progress render. A late draw
   produces an interruption, never a fabricated start/completion. Each reserved
   request retains a tombstone, so an expired/released/unsealed request cannot
   bypass the guard by later submitting an ordinary grant.
5. Cancellation, voice, visibility, profile/identity changes, context loss and
   unmount release local pending custody immediately. Remote cancellation is
   separately reported. Even if the server rejects a genuine start after its
   window, the coordinator stops its still-owned action and records the report
   as unconfirmed. Network ACKs never manufacture renderer facts.

Use the same C1 adapter with Yew-captured IDs if D chooses the Yew coordinator
path; it receives a reference to the actual custom element for the pose port.
Do not create a second coordinator on that element. D's receipt queue must apply
the same local stop policy for definitive rejected started reports.

## Verified scope and pending integration

`frontend/tests/fixtures/b-c1-proposal-wave-v1.json` and
`frontend/tests/fixtures/b-c1-proposal-upper-v2.json` copy the producer's actual
proposal examples, with their source SHAs. The dedicated tests exercise the real
adapter/coordinator/controller against synthetic HTTP-shaped results, including
recovery concurrency, stale and lying envelopes, elapsed leases, long IDs,
cancel ordering and receipt loss. They do not invoke a server, model or browser.

PM must pin/freeze the producer version and route its Workstation-owned kernel;
D must configure that pin/send function, maintain captured full identity and
user intent through Home/Voice, and keep receipt delivery alive through unmount;
F must apply the supplied static asset-list patch and test a fixed candidate.
The B-local v2 sample is not a substitute for PM's shared frozen fixture.
