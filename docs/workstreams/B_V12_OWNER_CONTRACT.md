# Pro B v1.2: one local execution owner

Base: `011ae88cba0b880bcb41c6d48bdb3986037d6953`. Branch:
`work/v1.2-b-renderer-product`; PR target: `integration/companion-next`.

This is B's local element interface, `b_motion_owner_v1`. It does not change
the PM-frozen C1 HTTP body, identity, route, lease, or pose rules. Production
continues to use `companion_motion_c1_v1`, `b_renderer_v1`, and the contract
document blob `1bc9998b301e8b92f8dd75f3c5e967f8395df936`.
That blob is a document revision, not a code commit. The existing explicit
v2 adapter remains available; enabling v2 in ordinary product pages requires
A's capability advertisement and D/PM integration.

## Exact port and compatibility

The element owns a single private capability. Coordinators cache its opaque
token; the token and caller's owner ID never appear in public state or events.
Acquisition binds the actual element atomically. A matching learner or binding
alone does not authorize a second coordinator.

```js
const binding = {
  identity: {namespace: 'real', learner_id: 'learner-1', learner_epoch: 1,
    session_id: 'session-1', generation: 1},
  renderer_instance_id: 'renderer-example', execution_epoch: 1,
  rig_version: 'xiaoyu_wave_v1',
};
const acquired = robot.acquireMotionOwner({
  owner_version: 'b_motion_owner_v1', owner_id: 'page-coordinator-example',
  contract_version: 'companion_motion_c1_v1', rig_version: 'xiaoyu_wave_v1', binding,
});
// {ok:true, status:'bound', token:<opaque string>}
robot.ownsMotionOwner(acquired.token); // boolean; no mutation
robot.updateMotionOwner(acquired.token, {phase: 'planning', request_id: 'request-example'});
robot.executeMotion(grant, acquired.token); // existing strict grant, unchanged
robot.releaseMotionOwner(acquired.token, 'unmounted'); // boolean
```

`acquireMotionOwner` only acquires a free, unbound, executable element. It
rejects a second acquisition, including the same caller ID; a caller with a
live token uses that token rather than reacquiring it. Failure has the existing
shape `{ok:false,status:'rejected',reason:<code>}`. Acquisition must recheck
ownership after synchronous event callbacks before reporting success.

The following existing methods accept the token as their final argument:

| Method | Arguments |
| --- | --- |
| `bindMotion` | `(binding, token)` |
| `executeMotion` | `(grant, token)` |
| `cancelMotion`, `invalidateMotion` | `(reason, token)` |
| `setMotionProfile` | `(profile, token)` |
| `reserveMotionPose`, `confirmMotionPose`, `releaseMotionPose` | `(existingInput, token)` |

When no managed owner exists, the existing no-token port remains compatible
with standalone legacy callers. An existing legacy binding prevents owner
acquisition. When a managed owner exists, every no-token mutation is rejected.
A stale nonempty token is always rejected, including after release. Read-only
binding, capabilities, pose snapshots, and diagnostics remain readable.

`releaseMotionOwner(token, reason)` stops and invalidates only that token's
execution, emits actual interruption receipts, retires the binding epoch, then
releases the slot. Duplicate or stale release returns false. Event reentry
cannot let the old release or a late Promise mutate the next owner. Lifecycle
retirement may revoke a capability independently of its coordinator; recovery
requires a fresh valid binding and capability, never an old grant.

## State consumed by Rust, JS, and D

`getMotionOwnerState()` returns null before ownership or the same public value
delivered as `motion-owner-state` event detail:

```json
{
  "owner_version": "b_motion_owner_v1",
  "contract_version": "companion_motion_c1_v1",
  "rig_version": "xiaoyu_wave_v1",
  "binding": {
    "identity": {"namespace":"real","learner_id":"learner-1","learner_epoch":1,
      "session_id":"session-1","generation":1},
    "renderer_instance_id":"renderer-example","execution_epoch":1,
    "rig_version":"xiaoyu_wave_v1"
  },
  "phase":"planning", "request_id":"request-example", "execution_id":null,
  "outcome":null, "reason":null
}
```

Phases are `registering`, `ready`, `planning`, `claimed`, `executing`,
`terminal`, and `retired`. `claimed` does not prove a rendered frame.
`executing` requires the actual first positive-progress rendered receipt.
Terminal local rendering and confirmed Core receipts remain distinct facts;
the local terminal initially has `outcome:"unknown"`. Only the captured
request/execution's exact Core acknowledgement or verified readback confirms
`completed` or `interrupted`. Timeouts and lost responses retain an unknown
outcome. `retired` retains the
old binding for correlation, without permission to run it again. State events
do not replace or fabricate `motion-receipt` events.

Renderer availability is independent of execution state. The renderer exposes
`getRendererDiagnostics()` and `renderer-readiness` events with
`loading/warming/ready/unavailable` state. `getMotionBinding()` returns null
until actual rendering is executable. Cold initialization, context loss,
offscreen/zero-area, and reduced motion must not manufacture readiness.
Production frame-gap and original measured-pose capture limits remain 250 ms.

The existing Rust `motion_identity`, `motion_command`, and `on_motion_event`
props remain the product path. Core registration ACK sends an additive
`{kind:"state",binding,state:{phase:"ready"}}` command. A confirmed terminal
sends the same command shape with `phase`, `request_id`, `execution_id`,
`outcome`, and `reason` in `state`. The Rust gate first requires its actual
terminal receipt; a later request clears that proof, so a stale state command
cannot replace the next execution. The component emits `renderer_state` and
`owner_state` through `on_motion_event`, alongside existing binding/receipt
events. Local readiness is visible through a bilingual live status message.

`MotionSession::state()` provides the read-only product projection
`b_product_motion_state_v1` with `phase`, `detail`, `outcome`, `can_start`,
`registered`, `binding`, `request_id`, and `pending_receipts`. Its confirmed
execution phase advances after the Core ACK; the element's own first-frame
state may arrive earlier. Calling this projection performs no HTTP operation
and grants no execution authority. D can display product state or expose it in
diagnostics without reading internal JS fields.

## Required positive and negative examples

- A v1 Rust owner and a v2 JS owner targeting the same element cannot both bind,
  even with the same five-field identity. Acquiring the occupied element fails.
- Same-page rerenders reuse the current token and do not plan or claim again.
- Changing protocol/profile retires the original owner before selecting and
  acquiring the next one; a late original response cannot execute or cancel.
- No-token legacy calls work only without a managed owner. A copied public
  state or owner ID cannot recover a private token.
- A lease accepted by Core with its HTTP response lost is not a new user
  intention. Readback/retries are bounded and never initiate a second action.
- Loss of visibility, unmount, voice preemption, or context loss stops locally
  first. Restoring the renderer does not replay a previous motion intention.
- Exact real joint values, including the nonzero resting elbow, still pass
  JSON roundtrip unchanged. Readiness does not extend an expired pose capture.

## Unique file owners for this implementation

| Owner | Exclusive files |
| --- | --- |
| B1 | JS execution bridge, C1 transport, their Node tests, `B_V12_BRIDGE.md` |
| B2 | Robot element, controller, rig, pose guard, their Node tests/rig fixtures, `B_V12_RIG.md` |
| B3 | Renderer/browser/product acceptance runners and fixtures, browser evidence, `B_V12_BROWSER.md` |
| Parent B | Rust motion adapter/session/robot bridges, this interface, integration and handoff, Git |

D retains App, views, and `api.rs`; F retains dependencies, locks, build and
asset lists; A retains Core; PM retains top-level routing and shared wire
freezes. Cross-owner changes are delivered as precise applicable patches.

## Optional graphics hint for D / PM

The robot publishes the local presentation hint `data-graphics-quality` with
one of `standard`, `low`, `economy`, or `minimal`. This is a read-only quality
projection of the measured renderer budget. It is separate from the frozen
C1 advertisement, identity, pose proof, and execution authority. Missing or
unrecognized values leave surrounding product styles unchanged.

The corresponding fields of `getRendererDiagnostics()` are additive to
`b_renderer_diagnostics_v1`. For example, an economy projection may contain:

```json
{
  "version": "b_renderer_diagnostics_v1",
  "state": "warming",
  "reason": "stabilizing",
  "graphics_quality": "economy",
  "motion_target_hz": 20,
  "shadow_map_size": 0,
  "buffer_width": 370,
  "buffer_height": 216
}
```

The buffer dimensions are actual observations and the cadence is a scheduling
target, not measured FPS. No consumer may infer `ready`, authorize a motion,
or synthesize a completion from the quality field. Changing the DOM attribute
externally changes no controller policy or capability.

`B_V12_D_COMPOSITOR.patch` proposes a D / PM-owned use: only an economy/minimal
element in the App removes costly decorative backdrop filters and replaces
moving blurred background orbs with a static gradient. `standard`, `low`, a
missing robot, and unknown future hints keep the existing styles. It adds no
module or network dependency. The patch is delivered separately from B's
production code; its trial results must not be counted as an unpatched
candidate passing the default product path.
