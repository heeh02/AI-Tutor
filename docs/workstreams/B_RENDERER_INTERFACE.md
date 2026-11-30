# Pro B renderer interface proposal

Base: `300de384424175f809d2a4b5b2679971e5176342`.

Status: **B-internal proposal; C1 wire contract is not frozen**. The remote repository at start only has `main` and `codex/companion-phase2-20261130`. No PM contract commit or integration branch was supplied. This document does not define HTTP endpoints or claim a server authorization is already available. A/PM must publish C1 and its commit before a production transport is connected.

## Compatibility and boundary

The existing `planned_only` API never starts an animation. Existing offline `greet()` and camera readback remain available without an execution binding. New execution methods require the five-part identity, the current renderer mount, execution epoch, the actual Xiao Yu rig and a separately authorized execution. Xiao Lan does not advertise this capability. No device API or educational Store write is added.

B exposes a normalized local port. A/D's C1 adapter must translate the PM-frozen wire schema into this port, preserving identity and authorization, and conservatively convert lease lifetime into the same local monotonic clock used by the renderer. It must charge the full request round trip, never refresh a deadline on replay, and capture the current binding before any asynchronous work. Production mapping remains WAIT_DEP (A/PM/D), not an invented endpoint.

## Normalized local example (not HTTP)

```json
{
  "bridge_version": "b_renderer_v1",
  "status": "authorized",
  "identity": {
    "namespace": "simulator",
    "learner_id": "synthetic-learner",
    "learner_epoch": 1,
    "session_id": "synthetic-session",
    "generation": 1
  },
  "renderer_instance_id": "synthetic-mount-1",
  "execution_epoch": 1,
  "rig_version": "xiaoyu_wave_v1",
  "request_id": "synthetic-wave-1",
  "execution_id": "synthetic-execution-1",
  "deadline_ms": 5000,
  "source": "explicit_user",
  "plan": {
    "protocol_version": 1,
    "plan_id": "synthetic-wave-1",
    "duration_ms": 1200,
    "action": "wave",
    "root_motion": {"kind": "stay"},
    "keyframes": []
  }
}
```

`deadline_ms` is an absolute local monotonic deadline, **not** wall-clock/server epoch milliseconds. The adapter must provide enough remaining lease for the full action. The example assumes local time zero. Negative examples: `status=planned_only`; any identity/mount/epoch/rig mismatch; an expired or too-short lease; nonempty keyframes; a root target or `walk_to`; unknown action; reused execution/request IDs. Repeating the identical execution is idempotent and never raises the arm twice.

## Local module ownership and API

| Owner | Files | API responsibility |
|---|---|---|
| B1 subagent | `frontend/companion-motion-controller.js`, `frontend/tests/companion-motion-controller.test.mjs` | Pure arbitration, binding, bounded replay protection, fixed-step progress, receipt state machine |
| B2 subagent | `frontend/robot-companion.js`, `frontend/companion-roaming.js`, `frontend/companion-wave-rig.js`, `frontend/tests/robot-companion.test.mjs` | Actual rig, root hold, smooth speed-bounded pose, render and lifecycle hooks |
| B3 subagent | `rust/tutor-ui/src/robot_companion.rs`, `rust/tutor-ui/src/robot_companion_bridge.rs` | Optional props, lifecycle, typed local bridge and native unit tests; no D-owned file edits |
| Parent B | `frontend/companion-execution-bridge.js`, its dedicated tests, `docs/workstreams/B_*`, B-scoped fixtures/browser harness | Async transport ports, cancellation/late results, integration, review and Git |

Controller API (B1 owns implementation): `new MotionExecutionController({clock,onReceipt})`; `bind(binding)`; `admit(grant, nowMs)`; `advance(nowMs)`; `presented(nowMs)`; `invalidate(reason)`; `cancel(reason)`; `setSource(source, active, joints)`; `owns(source,joint)`; `snapshot()`. Binding is the example's `identity`, `renderer_instance_id`, `execution_epoch`, `rig_version`. `advance` produces `{elapsed_ms,duration_ms,progress,execution_id,finishing}` or null; `presented` is called only after the relevant actual scene render, and emits started/completed then. Lifecycle interruption is immediate, and no resume replays a cancelled action. The source priority is stop/privacy/profile > voice > explicit_user > camera_attention > ai > roaming/idle. Camera attention uses only virtual expression axes, never the hardware readback pivots.

Robot API (B2 owns implementation): `getMotionBinding()` returns current mount/capability (identity may be unbound); `bindMotion(binding)` binds the current mount; `executeMotion(grant)` admits an authorized normalized grant; `cancelMotion(reason)` stops locally; `invalidateMotion(reason)` retires the binding; `getMotionSnapshot()` returns diagnostics; `motion-receipt` events carry JSON-safe receipt detail. Source events must use the same controller and affected joints. The renderer generates the mount ID, including on reconnect; consumers cannot overwrite it with a stale mount.

Yew/async bridge will use these methods, expose an optional integration API to D, and avoid adding an alternate planning button. New modules are an asset-list handoff to F; no manifest/build-script/lockfile edits are part of B.

## Initial acceptance

Same 1,200 ms wave at 12 Hz and 60 Hz, actual shoulder/wrist angle checks, unchanged root and device head, at most one started and one terminal receipt, replay/expired/stale rejection. Voice, hidden/offscreen, reduced motion, character switch, WebGL loss and remount interrupt locally. Async plan-only, timeout/cancel and late grant delivery must never start an old motion. Production-route browser verification remains dependent on the frozen C1 transport and D/PM/F wiring.
