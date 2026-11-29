# Pro B · implementation checkpoints and integration handoff

Date: 2026-11-30 (Asia/Singapore). Branch: `work/b-renderer-execution`.
Base: `300de384424175f809d2a4b5b2679971e5176342`.

The currently implementable Pro B v1.1 queue is **READY_INTERFACE**: wave, the other four named actions, finite single-arm keyframes, the local JS/Yew bridges, the proposal-compatible C1 adapter, browser scenarios and a concentrated acceptance runner are implemented. Product wiring and environment verification remain separately identified below. No PM-frozen C1 or integrated product/browser result is claimed.

## Pull request target

The final branch lookup still returned no `integration/companion-next`. The PR
creation attempt was rejected by automatic approval review because the required
base does not exist and the task packet directs a compare handoff in that case.
No PR was created and no alternate base was substituted. Review the pushed
branch at https://github.com/heeh02/AI-Tutor/compare/300de384424175f809d2a4b5b2679971e5176342...work/b-renderer-execution.
PM creates the designated integration branch and freezes the contract; the
prepared `B_PR_BODY.md` is ready for that target.

## Continuous-delivery code checkpoints

| Remote commit | Deliverable |
|---|---|
| `7abed9a864c0667b96c1c1b181b3ce7be4d7fbd6` | Local interface and C1 compatibility proposal, before implementation |
| `bc343748de86e41becfa47016722aed14bd2ac80` | Authorized wave, local lifecycle, receipts, JS/Yew bridges and initial tests |
| `21f88fcda91ee227dd94ffbe8ab9d9a114ce3315` | Explicit upper-body v2 proposal and positive examples, before extension |
| `7a3d45d7f1dded2f2811fbcddc3a0dae9f2dc213` | Named actions, single-arm keyframes, actual presentation timing, rig visibility and rollback |
| `76c5bb14f9ad4ab84de40f73c3928c82fa6ab892` | C1 adapter, captured action, cancellation/ownership/recovery and response-loss handling |
| `1f3f9e30b0efd2ab12da992367c34854972c23a2` | First complete local candidate, 17 browser scenarios and concentrated acceptance runner |
| `93ea029867d0ab56923151021564c20fccaf2658` | C1 v2 measured-pose proposal and compatibility example, before implementation |
| `251576976029d360be399376bb5a3fe48db7b1f7` | Explicit C1 v2 adapter, measured-pose state machine, cancellation barriers, exact pose ACKs and Yew duration compatibility |
| `f45ded68fa923788cb21eb7f43c587c0dc26e15b` | Actual pose reservation/first-draw integration, ground-space root correction, 69 component tests and 20 browser scenarios; fully tested fixed candidate |

See `B_UPPER_BODY_INTERFACE.md` for exact axes and `B_C1_ADAPTER.md` for the implemented producer mapping and its enablement boundary. `B_ACCEPTANCE_MATRIX.json` is the case inventory; the runner emits actual per-candidate results. Normal `git push` lacked credentials in this workspace, so these commits were published through the authorized GitHub Git-data connector. Every uploaded tree was checked against the corresponding local committed tree before advancing the work branch.

## Checkpoint 1: implemented behavior

- A single per-joint arbiter admits only a bound, authorized virtual motion. It validates the five-part identity, local mount, local epoch, actual Xiao Yu rig, request/execution IDs, fixed monotonic lease and supported plan. `planned_only`, moving roots, keyframes and other actions cannot enter the wave-only profile.
- The 1,200 ms wave uses the actual procedural shoulder/elbow/wrist and a fixed root. It starts from the current drawn pose, checks reachability, bounds target and actual frame-to-frame angular speed at 120 degrees/second, and returns to its captured starting angles. Unreachable starting poses fail closed.
- `started` follows the first rendered motion progress; `completed` follows a successfully rendered final frame. A thrown/lost WebGL render restores the last presented pose and reports interruption. At strict 12 Hz, the first eligible final display frame is 1,250 ms, with `elapsed_ms=1200`; no completion is fabricated at a nondrawn instant.
- Stop/privacy/profile barriers, voice, hidden/offscreen/zero-area visibility, reduced motion, character switching, context loss, cancellation and remount retire old execution. Recovery uses latest device head feedback, and the cancelled wave never resumes. The existing local greeting remains a separate local interaction.
- Synthetic attention cues have explicit coordinate/source/transform domains, a maximum 400 ms lifetime and local mount/epoch binding. They own only the expression pivot. Hardware readback axes are untouched; no PTZ command or education Store write is introduced.
- The optional JS async coordinator has a 90-second planning budget, explicit remote-cancel callbacks, per-element exclusive ownership, bounded replay/outbox state, and ordered receipt upload. A 10-second receipt-attempt timeout permits explicit retry without accepting late ACKs or replaying animation. Missing terminal observations stay unconfirmed.
- Optional Yew props capture the user intent before async work, protect against old same-learner activities, and forward actual receipts through teardown to the click-time callback. Existing parent call sites compile without motion props.

## D: concrete Home/Voice wiring

Owned B props are `motion_identity: Option<Value>`, `motion_command: Option<Value>`, `motion_profile: Option<String>`, and `on_motion_event: Callback<Value>`; each has a default. D forwards them at `home.rs`'s `RobotCompanion` and `view.rs`'s Voice `RobotCompanion` call sites. D owns the explicit action button and the long-lived transport/receipt queue. The applyable `B_D_HOME_FORWARDING.patch` adds optional Home forwarding with source-compatible defaults; it was checked against this fixed-base checkout and is deliberately not applied to D's owned file. D still supplies the app state/Voice entry and actual frozen transport.

```rust
<RobotCompanion
    // existing ptz/camera/audio/ui_language/generating props
    motion_identity={current_companion_identity.clone()}
    motion_command={pending_renderer_command.clone()}
    motion_profile={selected_motion_profile.clone()}
    on_motion_event={ctx.link().callback(Msg::CompanionMotionEvent)}
/>
```

The identifiers in this integration snippet are D's application state, not newly existing app fields. On `{kind:"binding",binding}` retain the full current binding. At the actual click, increment a positive JS-safe `intent_id` and issue `{kind:"request",intent_id,binding,action}`. The binding echo is mandatory. Missing action defaults to wave; explicit null requests keyframes only on the v2 profile. The component generates a fresh request ID and emits `{kind:"request",intent_id,request_id,binding,action,captured_at_ms}`. D captures its instruction/fallback permission at that click, sends plan then claim against the same frozen C1 identity, and supplies `{kind:"authorize",grant}` only after separate server authorization. A differently authorized action is rejected rather than substituted.

`{kind:"cancel",request_id}` is request scoped. `{kind:"invalidate",reason:"stop"|"privacy"|"profile_changed"}` immediately retires the local binding. For a sustained privacy block remove `motion_identity` until the block ends; the renderer also exposes `setMotionBarrier(source, active)` for held local stop/privacy/profile gates. Prop commands left over at a new component mount are deliberately inert. Receive callbacks at an owner surviving route teardown so an actual terminal event is not discarded with the old page.

Use **one coordinator per mounted element**: the Yew command/callback path, or `CompanionExecutionBridge` with an injected transport. Do not stack `requestWave()` on a Yew request callback: the former owns its own request ID and direct renderer delivery. The JS coordinator accepts `{robot,transport:{plan,claim,cancel,receipt},contract:{version,commit_sha}}`; no configured adapter means no production request. A SHA in configuration is a pin, not proof of PM approval.

D must retain the 90,000 ms total budget from capture, including response delivery; do not route planning through the unchanged generic 20-second request helper. Cancel/timeout invalidates the local capture first, submits best-effort server cancellation, and drops late responses. HTTP cancellation alone is not a renderer terminal or model-engine stop.

For v2 trajectories, pass the actual element to the C1 adapter so its reservation
and confirmation calls use the real arbiter and rendered joints. The adapter's
local pending-start window is at most 250 ms; the earlier 90-second budget applies
to obtaining the model plan, not to holding an arm while awaiting a claim. D's
Yew-path receipt consumer must stop its still-owned local action when Core rejects
a started report as stale pose, changed epoch, revoked or expired execution, as
the JS coordinator already does. Keep the rejected report unconfirmed.

## A/PM: C1 proposal comparison

Read-only review of A's v1 producer at `b9c3797ebd446a1b3a92d910704a45462803fb93`
and v2 source at `84c9fda406b7208a9508b681d28cd316fd022c7d` (A handoff
`c1280654ff54930105dab51ba35b0c650a84c5ae`):

| A wire proposal | B local port | Required adapter behavior |
|---|---|---|
| `companion_motion_c1_v1` | `b_renderer_v1` | Keep wire version and local implementation version distinct; use PM's eventual frozen SHA. |
| `expected_identity` | `identity` | Copy all five fields without recapturing a new session. |
| Server-issued `renderer.execution_epoch` | Locally issued `execution_epoch` | Preserve both; map one registration result to the captured local tuple. Do not overwrite either epoch. |
| `rig_id=xiaoyu_lite`, `rig_version=wave_stay_v1` | `rig_version=xiaoyu_wave_v1` | Explicit allowlisted mapping for wave/stay/empty-keyframes only. |
| C1 v2 `upper_limb_v1`, five named actions, `single_arm_v1` left/right | Explicit `xiaoyu_upper_body_v2` | Register only the actual implemented capability; preserve v1 defaults. |
| Fresh wire renderer ID after each invalidation | DOM mount ID plus rotating local epoch | Allocate a fresh bounded wire registration ID for every captured local epoch, including retained DOM. |
| `replaces_renderer` | Captured predecessor mapping | Echo the actual latest server predecessor; never let a delayed page replace a newer registration. |
| Fresh root observation before claim | Actual rig snapshot | Submit event-driven observation with its own sequence; enforce y=0 and root bounds, normalize yaw to [-180,180]. No per-frame state polling. |
| 5,000 ms lease, never renewed | `deadline_ms` on performance clock | Charge full claim RTT, preserve earliest deadline on duplicate claim, require enough time for the whole motion. |
| V2 duration + 2,000 ms lease | Same local deadline port | No replay/observation may extend a previously observed cutoff. |
| V2 `joint_pose` / `pose_binding` / original 250-ms startup window | `b_pose_guard_v1` reservation and seal | Reserve actual root/arm, keep exact observation/owner/angles, recheck on admission and first successful positive draw; expired requests retain tombstones. |
| Fixed wire interruption reasons | More specific local reasons | Map voice to `preempted`, offscreen to `hidden`, renderer errors to `context_lost`, rig/reachability to `start_pose_unreachable`; keep the detailed local diagnostic outside wire reason. |
| Saved request ID claim | Separate plan and claim callbacks | Never resend a client-authored plan body to claim. |

A's v1 proposal limits executable wave to exactly 1,200 ms; B's local wave profile supports 1,200–10,000 ms and tests the shared 1,200 ms value. The C1 adapter keeps A's narrower v1 limit. V2 allows 100–10,000 ms with actual local reachability checks; it never widens a `wave_stay_v1` registration.

Both producer mappings are implemented against A's source and copied examples.
The room model now keeps its scaled mesh/boot display correction under a genuine
ground-space motion root. This preserves the displayed floor position while
allowing C1's strict `y=0` observation to read the actual root, without reporting
fabricated coordinates. The PM-frozen C1 commit and `integration/companion-next`
remain absent at handoff. Production activation and cross-group routing are
`WAIT_DEP` for PM/D/F; the extended adapter's software implementation is complete.
No A/PM-owned code or shared fixture was edited; B's fixtures state source SHAs
and proposal status.

## F: packaging and concentrated acceptance

F applies `B_F_STATIC_ASSETS.patch`, adding `companion-motion-plan.js`, `companion-motion-controller.js`, `companion-pose-guard.js`, `companion-wave-rig.js`, `companion-upper-body-rig.js`, `companion-execution-bridge.js` and `companion-c1-transport.js` to **both** asset lists in `frontend/build.py` and `frontend/build.ps1`, with normal hash-manifest generation. These imports must accompany the changed renderer in a release. The patch was checked for applicability but deliberately not applied to F-owned scripts. No dependency or lockfile change is needed. Tests under `frontend/tests/` must not ship as a production authorization bypass.

Software evidence: Node 24.22.3; Rust 1.100.1; Linux x86_64. 8 plan-validator + 19 controller + 13 pose-guard + 69 actual Three.js-node component + 31 async-bridge + 19 C1 v1 + 29 C1 v2 adapter tests = **188 Node tests** in the fixed-candidate run at `f45ded68fa923788cb21eb7f43c587c0dc26e15b`. Full Yew: **198 passed, 0 failed, 0 ignored**. WASM check passes. Node tests use a renderer sink and synthetic transports, not real WebGL/model/HTTP evidence. The concentrated runner exited 0 for that exact clean source SHA. Its release acceptance remains INCOMPLETE; see `B_ACCEPTANCE_RESULTS.md` and the unmodified runner report/logs in `B_ACCEPTANCE_EVIDENCE/`.

```bash
node --test frontend/tests/companion-motion-plan.test.mjs frontend/tests/companion-motion-controller.test.mjs frontend/tests/companion-pose-guard.test.mjs frontend/tests/robot-companion.test.mjs frontend/tests/companion-execution-bridge.test.mjs frontend/tests/companion-c1-transport.test.mjs frontend/tests/companion-c1-v2-transport.test.mjs
CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0 cargo test --locked --offline -p tutor-ui --target-dir /tmp/rbm-prob-ui
CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo check --locked --offline -p tutor-ui --target wasm32-unknown-unknown --target-dir /tmp/rbm-prob-ui
node frontend/tests/companion-motion.browser.mjs
B_RENDERER_CARGO_TARGET=/tmp/rbm-prob-ui node frontend/tests/companion-renderer.acceptance.mjs --candidate "$(git rev-parse HEAD)" --suite local
```

The `/tmp` target with debug data disabled was used after the original `target/ui` compilation hit a workspace quota; it changes no checked-in profile/configuration. The browser command is delivered and syntax checked, but **NOT_RUN / ENV_REQUIRED**: the local Chromium executable is missing; its official download returned HTTP 403. Connected browser and cloud browser cannot reach this workspace's loopback server, so no visual result is claimed. Do not keep retrying these unavailable environments.

Browser rerun prerequisites: Node, Playwright plus its matching Chromium, software/native WebGL and access to the local test server. `PLAYWRIGHT_MODULE_PATH` and `B_RENDERER_CHROMIUM_EXECUTABLE` may identify installed tools without dependency changes. `B_RENDERER_HEADFUL=1` enables actual desktop tab-visibility testing. The script writes per-case screenshots/traces and JSON, including failures/environment gaps, under `target/b-renderer-browser`. Its **20 scenarios** use a synthetic local adapter and the actual renderer: default/extended wave, rest/nod/listen/think, both single arms, both guarded single-arm starts, pending-pose expiry followed by a fresh same-binding request, eight lifecycle interruptions and a late claim after profile retirement. Product-route verification additionally needs A/PM's test process and D/F's page/assets, followed by a fixed Windows release and configured authorized Omni/DeepSeek run. No real model/device was invoked here.

## Actual delegation

Three child agents were invoked as `gpt-6.2-astra` / `max` with `fork_turns=none`. The available interface does not expose `ultracode`; four total slots include the parent. B1 owned the pure controller/plan/pose-guard modules and tests, then took sole ownership of the browser-fixture extension after those files froze. B2 owned the actual renderer/rig/component tests. B3 owned the Rust component/bridge and dedicated C1 v2 transport tests/fixture. Parent owned transport coordination, docs, integration review, verification and all Git operations. Read-only cross-reviews found cancellation and proof-validation defects that the file owner fixed. Files were not concurrently edited by multiple owners.
