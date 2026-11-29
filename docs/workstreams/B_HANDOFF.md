# Pro B · implementation checkpoints and integration handoff

Date: 2026-11-30 (Asia/Singapore). Branch: `work/b-renderer-execution`.
Base: `300de384424175f809d2a4b5b2679971e5176342`.

The initial wave slice is **READY_INTERFACE**. The v1.1 continuous-delivery queue proceeds in this branch after this checkpoint: the remaining named actions, finite single-arm keyframes, the C1 adapter and consolidated acceptance cases. This document separates implemented code from product wiring and environment verification.

## Checkpoint 1: implemented behavior

- A single per-joint arbiter admits only a bound, authorized virtual motion. It validates the five-part identity, local mount, local epoch, actual Xiao Yu rig, request/execution IDs, fixed monotonic lease and supported plan. `planned_only`, moving roots, keyframes and other actions cannot enter the wave-only profile.
- The 1,200 ms wave uses the actual procedural shoulder/elbow/wrist and a fixed root. It starts from the current drawn pose, checks reachability, bounds target and actual frame-to-frame angular speed at 120 degrees/second, and returns to its captured starting angles. Unreachable starting poses fail closed.
- `started` follows the first rendered motion progress; `completed` follows a successfully rendered final frame. A thrown/lost WebGL render restores the last presented pose and reports interruption. At strict 12 Hz, the first eligible final display frame is 1,250 ms, with `elapsed_ms=1200`; no completion is fabricated at a nondrawn instant.
- Stop/privacy/profile barriers, voice, hidden/offscreen/zero-area visibility, reduced motion, character switching, context loss, cancellation and remount retire old execution. Recovery uses latest device head feedback, and the cancelled wave never resumes. The existing local greeting remains a separate local interaction.
- Synthetic attention cues have explicit coordinate/source/transform domains, a maximum 400 ms lifetime and local mount/epoch binding. They own only the expression pivot. Hardware readback axes are untouched; no PTZ command or education Store write is introduced.
- The optional JS async coordinator has a 90-second planning budget, explicit remote-cancel callbacks, per-element exclusive ownership, bounded replay/outbox state, and ordered receipt upload. A 10-second receipt-attempt timeout permits explicit retry without accepting late ACKs or replaying animation. Missing terminal observations stay unconfirmed.
- Optional Yew props capture the user intent before async work, protect against old same-learner activities, and forward actual receipts through teardown to the click-time callback. Existing parent call sites compile without motion props.

## D: concrete Home/Voice wiring

Owned B props are `motion_identity: Option<Value>`, `motion_command: Option<Value>`, and `on_motion_event: Callback<Value>`; each has a default. D forwards them at `home.rs`'s `RobotCompanion` and `view.rs`'s Voice `RobotCompanion` call sites. D owns the explicit action button and the long-lived transport/receipt queue.

```rust
<RobotCompanion
    // existing ptz/camera/audio/ui_language/generating props
    motion_identity={current_companion_identity.clone()}
    motion_command={pending_renderer_command.clone()}
    on_motion_event={ctx.link().callback(Msg::CompanionMotionEvent)}
/>
```

The identifiers in this integration snippet are D's application state, not newly existing app fields. On `{kind:"binding",binding}` retain the full current binding. At the actual click, increment a positive JS-safe `intent_id` and issue `{kind:"request",intent_id,binding}`. The binding echo is mandatory. The component generates a fresh request ID and emits `{kind:"request",intent_id,request_id,binding,captured_at_ms}`. D captures its instruction/fallback permission at that click, sends plan then claim against the same frozen C1 identity, and supplies `{kind:"authorize",grant}` only after separate server authorization.

`{kind:"cancel",request_id}` is request scoped. `{kind:"invalidate",reason:"stop"|"privacy"|"profile_changed"}` immediately retires the local binding. For a sustained privacy block remove `motion_identity` until the block ends; the renderer also exposes `setMotionBarrier(source, active)` for held local stop/privacy/profile gates. Prop commands left over at a new component mount are deliberately inert. Receive callbacks at an owner surviving route teardown so an actual terminal event is not discarded with the old page.

Use **one coordinator per mounted element**: the Yew command/callback path, or `CompanionExecutionBridge` with an injected transport. Do not stack `requestWave()` on a Yew request callback: the former owns its own request ID and direct renderer delivery. The JS coordinator accepts `{robot,transport:{plan,claim,cancel,receipt},contract:{version,commit_sha}}`; no configured adapter means no production request. A SHA in configuration is a pin, not proof of PM approval.

D must retain the 90,000 ms total budget from capture, including response delivery; do not route planning through the unchanged generic 20-second request helper. Cancel/timeout invalidates the local capture first, submits best-effort server cancellation, and drops late responses. HTTP cancellation alone is not a renderer terminal or model-engine stop.

## A/PM: C1 proposal comparison

Read-only review of A proposal at `458de24ef80494b41717ad8c2271cdd25e3948c5`:

| A wire proposal | B local port | Required adapter behavior |
|---|---|---|
| `companion_motion_c1_v1` | `b_renderer_v1` | Keep wire version and local implementation version distinct; use PM's eventual frozen SHA. |
| `expected_identity` | `identity` | Copy all five fields without recapturing a new session. |
| Server-issued `renderer.execution_epoch` | Locally issued `execution_epoch` | Preserve both; map one registration result to the captured local tuple. Do not overwrite either epoch. |
| `rig_id=xiaoyu_lite`, `rig_version=wave_stay_v1` | `rig_version=xiaoyu_wave_v1` | Explicit allowlisted mapping for wave/stay/empty-keyframes only. |
| Fresh wire renderer ID after each invalidation | DOM mount ID plus rotating local epoch | Allocate a fresh bounded wire registration ID for every captured local epoch, including retained DOM. |
| `replaces_renderer` | Captured predecessor mapping | Echo the actual latest server predecessor; never let a delayed page replace a newer registration. |
| Fresh root observation before claim | Actual rig snapshot | Submit event-driven observation with its own sequence; enforce y=0 and root bounds, normalize yaw to [-180,180]. No per-frame state polling. |
| 5,000 ms lease, never renewed | `deadline_ms` on performance clock | Charge full claim RTT, preserve earliest deadline on duplicate claim, require enough time for the whole motion. |
| Fixed wire interruption reasons | More specific local reasons | Map voice to `preempted`, offscreen to `hidden`, renderer errors to `context_lost`, rig/reachability to `start_pose_unreachable`; keep the detailed local diagnostic outside wire reason. |
| Saved request ID claim | Separate plan and claim callbacks | Never resend a client-authored plan body to claim. |

A's current proposal limits executable wave to exactly 1,200 ms; B's local wave profile supports 1,200–10,000 ms and tests the shared 1,200 ms value. The C1 adapter must keep A's narrower limit. Subsequent named-action/keyframe capability work does not silently widen a `wave_stay_v1` registration.

At this checkpoint the PM-frozen C1 commit, response examples and `integration/companion-next` are absent. This is `WAIT_DEP` for the production adapter/HTTP integration, owned by A/PM; it does not block local controls or subsequent B implementation. No A/PM-owned code or shared fixture was edited.

## F: packaging and concentrated acceptance

F adds `companion-motion-controller.js`, `companion-wave-rig.js`, and `companion-execution-bridge.js` to the static asset copy lists in **both** `frontend/build.py` and `frontend/build.ps1`, with normal hash-manifest generation. The first two are required imports of `robot-companion.js`; do not publish its changed file without them. No dependency or lockfile change is needed. The browser test files under `frontend/tests/` are test-only and must not ship as a production bypass.

Checkpoint software evidence: Node 24.22.3; Rust 1.100.1; Linux x86_64. 12 controller tests, 36 actual Three.js-node component tests and 20 async-bridge tests. Full Yew: **193 passed, 0 failed, 0 ignored**. WASM check passes. Node tests use a renderer sink and synthetic transports, not real WebGL/model/HTTP evidence.

```bash
node --test frontend/tests/companion-motion-controller.test.mjs frontend/tests/robot-companion.test.mjs frontend/tests/companion-execution-bridge.test.mjs
CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0 cargo test --locked --offline -p tutor-ui --target-dir /tmp/rbm-prob-ui
CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo check --locked --offline -p tutor-ui --target wasm32-unknown-unknown --target-dir /tmp/rbm-prob-ui
node frontend/tests/companion-motion.browser.mjs
```

The `/tmp` target with debug data disabled was used after the original `target/ui` compilation hit a workspace quota; it changes no checked-in profile/configuration. The browser command is delivered and syntax checked, but **NOT_RUN / ENV_REQUIRED**: the local Chromium executable is missing; its official download returned HTTP 403. Connected browser and cloud browser cannot reach this workspace's loopback server, so no visual result is claimed. Do not keep retrying these unavailable environments.

Browser rerun prerequisites: Node, Playwright plus its matching Chromium, software/native WebGL and access to the local test server. `PLAYWRIGHT_MODULE_PATH` may identify an installed Playwright module without changing project dependencies. The command writes screenshots/JSON to `target/b-renderer-browser` on success. It verifies the actual production JS renderer with a **synthetic local adapter**; production-route browser verification additionally needs A/PM's test process and D/F's page/assets, followed by a Windows release + configured authorized Omni/DeepSeek run. No real model/device was invoked here.

## Actual delegation

Three child agents were invoked as `gpt-6.2-astra` / `max` with `fork_turns=none`. The available interface does not expose `ultracode`; four total slots include the parent. B1 owns pure controller/tests and performed a read-only async bridge review; B2 owns actual renderer/rig/component tests; B3 owns the Rust component/bridge. Parent owns transport coordination, browser fixtures, docs, integration review, verification and all Git operations. Files were not concurrently edited by multiple owners.
