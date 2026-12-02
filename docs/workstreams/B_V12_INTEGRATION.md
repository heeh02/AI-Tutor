# Pro B v1.2 integration handoff

Base: `011ae88cba0b880bcb41c6d48bdb3986037d6953`.
Branch: `work/v1.2-b-renderer-product`.
PR: https://github.com/heeh02/AI-Tutor/pull/6 into `integration/companion-next`.

The initial interface commit is `732d61dcf8be4d713164663f0c6d1da18875effd`.
The first implementation checkpoint is `3321f9e4c70d06fc08134d30f5b075461e4badfc`.
Implementation and targeted acceptance continue after that checkpoint; it is
not a final release acceptance label.

## D / PM: consume the existing product path

The current Home and Voice pages continue forwarding the same three props:
`motion_identity`, `motion_command`, and `on_motion_event`. B's Rust bridge now
acquires the same private element capability as the optional JS bridge.
Re-rendering does not reacquire it. All mutations carry that token, and teardown
releases only that owner. No App/View or common HTTP client was changed by B.

The default wire protocol is still the PM-frozen C1 v1, gated by the exact
document revision in `02_FROZEN_CONTRACTS.md`. `MotionSession::state()` is a
read-only `b_product_motion_state_v1` projection. An example after a claim,
before a confirmed first frame, is:

```json
{
  "version":"b_product_motion_state_v1",
  "contract_version":"companion_motion_c1_v1",
  "phase":"claimed", "detail":"authorized", "outcome":null,
  "can_start":false, "registered":true,
  "binding":{
    "identity":{"namespace":"real","learner_id":"learner-1","learner_epoch":1,
      "session_id":"session-1","generation":1},
    "renderer_instance_id":"renderer-example","execution_epoch":1,
    "rig_version":"xiaoyu_wave_v1"
  },
  "request_id":"request-example", "pending_receipts":0
}
```

Element state reports actual rendered progress. Product state additionally
waits for an exact Core acknowledgement. Neither a status read, elapsed timer,
successful cancel HTTP response, nor an historical `started` proves completion.
The original local receipt remains available even when its upload is unknown.
The final `outcome` can only confirm that same request and execution, and cannot
overwrite a later intent.

`B_V12_D_STATE.patch` is a minimal optional patch for D's motion-control DOM. It
exposes confirmed phase/outcome/registration without copying identities or
tokens, and leaves existing visible copy and click handlers intact. B ran
`git apply --check`; the patch is not applied to D-owned `view.rs` here. The
local element's readiness status is already wired in B-owned Rust component
code and uses `role="status"` / `aria-live="polite"` with Chinese/English text.

For a page explicitly selecting the JS coordinator, use the concrete factory
example in `B_V12_BRIDGE.md`. First release the current coordinator, select the
supported local profile, then acquire a fresh descriptor. A second coordinator
cannot bypass the first one with the same identity. Do not pass activity_id
into the strict five-field C1 identity.

**WAIT_DEP B-06-v2 (A + PM freeze; D product selection):** no new v2 product
capability advertisement is frozen on this baseline. The adapter and real
upper-body rig are implemented; the browser HTTP runner exercises v2 explicitly.
An ordinary page must not activate v2 by probing failed HTTP requests. A must
supply the version/rig/actions/axis constraints and document revision; PM must
freeze it, and D must select the single coordinator under that advertisement.
The v1 advertisement adapter rejects a guessed v2 advertisement.

## A: exact actual-coordinate fixtures

`frontend/tests/fixtures/b-v12-rig-coordinates.json` contains the actual
procedural Three.js graph, local parent transforms, axis mapping and binary64
degree values. There are four room/standalone, left/right samples and 24 axes.
Node tests construct the production model with a controlled draw sink. The
source description explicitly distinguishes this from a GPU observation.

B's Rust test
`robot_companion::bridge::tests::actual_three_joint_degrees_survive_rust_json_with_identical_ieee754_bits`
reads the same file and checks both parsed and reserialized values against each
hex `degree_bits`. Each nonzero rest elbow remains `2.0053522829578814` degrees;
wire zero is canonical positive zero. The actual authenticated Core HTTP test
`measured_virtual_elbow_survives_authenticated_http_json_exactly` continues to
check the server boundary. No generic epsilon was added and the original
250 ms pose-capture window and request tombstones remain in force.

**WAIT_DEP B-02 shared Core fixture expansion (A):** A owns any additional Core
fixture consumption and the v1/v2/restart handshake. B supplies complete values,
bit patterns, positive examples and the existing 1-ULP negative browser case.
This does not block the implemented sampler or independent renderer tests.

## F: assets and acceptance entry points

At the original `7b0ab22` renderer checkpoint, all new production logic lives in already listed modules and the existing
WASM component. The release asset graph remains 32 files. No new production
import needs an asset-list patch. Keep the seven renderer modules already in
`frontend/release_assets.json`; the new browser fixtures/runners are test inputs,
not installed product assets.

The subsequent PM simulation extension adds four explicit opt-in modules. Their
minimal inventory patch is `B_SIM_F_ASSETS.patch`; the new scene handoff is
`B_SIM_INTEGRATION.md`. Those modules are not silently included in the earlier
32-file candidate or its acceptance results. The current normal product still
loads the existing asset graph while F reviews the new entries.

The first checkpoint was built in a separate clean detached worktree with the
production `frontend/build.py`, pinned wasm-bindgen 0.2.100 and the three
manifest-pinned companion assets. Its manifest SHA-256 is
`564bb4bb69af08a9bb9b02ba4f5a5e7ce73060bf2cb32cc02356f6807619e659`.
Later production candidates require their own build and manifest, not an
inherited acceptance label.

The checked-in commands and explicit scenario selection live in
`B_V12_BROWSER.md`. The central runner can reuse the existing named Rust tests:

```sh
cargo test --locked -p tutor-ui
node --test --test-reporter=tap frontend/tests/companion-*.test.mjs frontend/tests/robot-companion.test.mjs
cargo test --locked -p ai-tutor --lib measured_virtual_elbow_survives_authenticated_http_json_exactly
cargo test --locked -p ai-tutor --lib authenticated_http_c1_webgl_renderer -- --ignored --nocapture
cargo test --locked -p ai-tutor --lib product_voice_wave_reaches_the_core_and_the_visible_renderer -- --ignored --nocapture
```

For the browser tests supply an actual Chrome executable and Playwright module,
`AI_TUTOR_TEST_WEB_DIST`, the exact `B_RENDERER_CANDIDATE`, and
`B_RENDERER_UI_MANIFEST_SHA256`. HTTP fault cases use bounded
`B_C1_HTTP_CASES` batches because the Rust fixture has a 90-second child-process
deadline. Scripts record the actual browser backend, parent executable hash,
driver hashes, package identity, real network observations and bounded traces.

**WAIT_ENV concentrated acceptance (F):** native Windows product build/install,
hardware GPU/display quality and original desktop background scheduling require
those environments. Linux SwiftShader, fixed model candidate replies, software
draw sinks, and physical models/devices retain separate evidence labels.

## Ownership and publication

All three subagents actually run `gpt-6.2-astra` with `max` using the three
available child slots. The offered tool does not expose an `ultracode` effort.
The parent owns interfaces, Rust integration, review, tests, commits and PR.
Subagents continue queues after checkpoints under the file ranges recorded in
`B_V12_OWNER_CONTRACT.md`.

Git CLI has read access but no push credentials in this environment. Commits
are published through the connected GitHub Git-data API with an expected old
branch SHA and no forced update. Each resulting tree is compared byte-for-byte
through Git's tree identity to the local committed tree before advancing the
branch. Original local checkpoint refs are retained. No merge or main update is
performed by this PR.
