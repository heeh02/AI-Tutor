# Pro B · fixed-candidate acceptance and remaining integration

Date: 2026-11-30 (Asia/Singapore).

## Result

The local suite passed at the exact clean, published candidate
`f45ded68fa923788cb21eb7f43c587c0dc26e15b`, descended from the required base
`300de384424175f809d2a4b5b2679971e5176342` on `work/b-renderer-execution`.
The runner checked both HEAD and tracked-worktree cleanliness before execution.
Subsequent evidence/documentation commits do not change the tested production
sources, test sources or fixtures.

| Executed check | Result |
|---|---|
| Exact plan/capability validation | 8 passed |
| Fixed-step controller and joint arbitration | 19 passed |
| Measured-pose custody and startup guard | 13 passed |
| Actual Three.js scene-node component suite | 69 passed |
| Asynchronous coordinator and receipt delivery | 31 passed |
| C1 v1 transport regression | 19 passed |
| C1 v2 transport and exact pose proof | 29 passed |
| Node total | **188 passed, 0 failed, 0 skipped** |
| Full native `tutor-ui` suite | **198 passed, 0 failed, 0 ignored** |
| `wasm32-unknown-unknown` check | PASS, exit 0 |
| Both browser scripts' JavaScript syntax | PASS, exit 0 |
| Home and static-assets handoff patches | `git apply --check` passed; not applied to other owners' files |

The runner exited **0** for `--suite local` and reported
`release_acceptance: INCOMPLETE`. Its browser row is honestly
`NOT_RUN / NOT_SELECTED`: the missing Chromium environment had already been
diagnosed and was not retried. The acceptance inventory separately carries all
20 browser cases as `NOT_RUN / ENV_REQUIRED`.

Raw evidence is in `B_ACCEPTANCE_EVIDENCE/report.json` and its twelve per-case
logs. `B_ACCEPTANCE_MATRIX.json` contains 36 acceptance rows: 11 passed local
groups, 20 unrun browser scenarios, four unrun integration dependencies and one
unrun Windows/provider batch. It includes candidate SHA, exact commands, inputs,
expected results, owners, nine runtime asset SHA-256 hashes and rerun guidance.
The previous complete checkpoint `1f3f9e30b0efd2ab12da992367c34854972c23a2`
(127 Node, 197 Yew, 17 browser scenarios) and its original evidence remain in
Git history, including evidence commit
`b9d455767846f42d3c56f21adf069ab74c40bd62`.

## What the verification establishes

Tests use the production JS modules, actual Three.js scene nodes, actual
controller-generated receipts and the Rust/Yew bridge. A service responses,
clocks and the WebGL render sink are controlled test inputs. Seven component
closed loops exercise all five named actions and both arms through the actual
robot, C1 adapter and asynchronous bridge. These are not real HTTP, model, GPU,
browser visual or device results.

The checks cover the first 1,200-ms wave, explicit upper-body capabilities,
sparse 120-degree/second joint trajectories, dynamic start reachability,
frame-zero ownership, real render-end timing, and bounded recovery. The new
startup path reserves the actual root and arm without animating, preserves one
sample and deadline across retries, and reports started only after a successful
positive draw within the original 250-ms budget. Released/unsealed/expired
requests retain tombstones. Ordinary local synthetic fixtures do not become
wire authorizations.

The final regressions also verify cancellation before registration completes,
synchronous cancellation inside reservation, mount retirement through another
request, confirmation taking too long, and rejected first-frame reports. A
foreign or altered pose proof cannot acknowledge a receipt. Rejections remain
unconfirmed; they do not manufacture completion. A late response cannot stop a
newer binding.

The real room scene initially exposed a root-height defect: visual boot/scale
compensation made the movement root's y coordinate -0.0176. It now belongs to a
model child group. The actual C1 movement root is at ground-space y=0, and the
test confirms the same world-space boot sole at y=0.055. No fabricated y value
was introduced in the adapter.

## Reproduce the completed local suite

Use a clean checkout of the fixed source candidate, not a later documentation
HEAD with the earlier SHA passed as an argument:

```bash
git worktree add --detach ../ai-tutor-b-acceptance f45ded68fa923788cb21eb7f43c587c0dc26e15b
cd ../ai-tutor-b-acceptance
B_RENDERER_CARGO_TARGET=/tmp/rbm-prob-ui node frontend/tests/companion-renderer.acceptance.mjs \
  --candidate f45ded68fa923788cb21eb7f43c587c0dc26e15b --suite local
```

Prerequisites for the same local result are Node, cached locked Rust dependencies,
the native Rust toolchain and installed WASM target. This run used Node 24.22.3,
Rust/Cargo 1.100.1 and Linux x86_64. The runner discovers Cargo in PATH or the
normal user Cargo location, disables unnecessary debug/incremental artifacts,
and does not download dependencies or edit project configuration. The temporary
Cargo target avoids the earlier workspace artifact quota; `/tmp` is a Linux
example, not a required path for Windows.

## WAIT_ENV · concrete unrun tests

**Browser/WebGL — B/F.** A Chromium wrapper exists, but the native binary
`/usr/lib/chromium/chromium` and matching Playwright Chromium headless executable
were absent. The earlier official browser download returned HTTP 403. The
connected and cloud browsers could not reach this workspace's loopback server.
No further download or launch attempts were made for this final candidate.

On a machine with an installed matching Playwright/Chromium and WebGL2, run:

```bash
B_RENDERER_HEADFUL=1 node frontend/tests/companion-motion.browser.mjs
```

`PLAYWRIGHT_MODULE_PATH` and `B_RENDERER_CHROMIUM_EXECUTABLE` may point to existing
installed tools. The script serves `companion-motion-browser.html` locally and
records JSON, traces and screenshots under `target/b-renderer-browser`.
The 20 scenarios include the five actions, both ordinary and guarded arms,
automatic pending-pose expiry followed by a fresh request, voice, offscreen,
background tab, reduced motion, character/profile changes, remount, WebGL loss
and a late claim. Actual runtime/assertion failures are FAIL, not environment
skips. A desktop/headful run is required for reliable real tab hiding.

**Windows release and real provider — F, with C/D/B.** No Windows release
artifact or configured integrated product process was exercised here. An Omni
asset manifest being present is not evidence of a live model, GPU readiness,
browser integration or successful provider execution. F selects the fixed
integrated candidate, records binary/assets and provider versions, and runs:

```powershell
pwsh -NoProfile -File frontend/build.ps1 -OutputDirectory target/b-renderer-release
$env:B_RENDERER_HEADFUL = '1'
node frontend/tests/companion-renderer.acceptance.mjs --candidate INTEGRATED_CANDIDATE_SHA --suite all
```

The real Home/Voice/model scenario follows on the same artifacts with the
already configured and authorized Omni or DeepSeek provider. The browser fixture
is explicitly synthetic and cannot replace that test. Physical PTZ/device
commands are outside this B implementation; synthetic hardware readback checks
assert no added actuation requests.

## WAIT_DEP · owners and concrete deliverables

| Dependency | Owner | Ready B deliverable / remaining action |
|---|---|---|
| Frozen C1 version and host routes | PM/A | Reviewed A v2 source `84c9fda406b7208a9508b681d28cd316fd022c7d` and handoff `c1280654ff54930105dab51ba35b0c650a84c5ae`; both C1 versions implemented. PM publishes its frozen pin/shared fixtures and integrates A's Workstation routes. |
| Explicit Home/Voice entry and app-lifetime queue | D | Optional B props, `B_D_HOME_FORWARDING.patch`, `B_C1_ADAPTER.md`, captured click tuple/action and 90-second budget. D wires controls, actual transport and the definitive-start-rejection stop policy. |
| Static release assets | F | `B_F_STATIC_ASSETS.patch` adds seven ES modules to both packaging paths. Apply/adapt it, build and verify released imports and hash manifest. |
| PR destination | PM | `integration/companion-next` still absent on final lookup. Work branch is pushed and compare/PR description is ready. |

The A HTTP lifecycle precheck is available on A's workstream and, after
integration, can be invoked without a model call:

```bash
python docs/workstreams/A_acceptance.py --case A-HTTP-LIFECYCLE \
  --http http://127.0.0.1:PORT --expected-commit INTEGRATED_CANDIDATE_SHA \
  --output ../a-http-lifecycle.json
```

It requires the integrated A test process, `AI_TUTOR_TOKEN` and an independent
idle simulator with no active renderer. That A-owned script is not copied into
B's branch. Its real-model case additionally uses `--case A-HTTP-OMNI-PLAN` and
`--allow-model-call` under the selected provider's existing authorization.
Neither A command was run by B. Product browser execution must still follow the
real D entry and verify receipts, cancellation and no educational Store writes.

## PR status and handoff

No PR URL exists. Automatic approval review rejected the attempted PR creation
because the specified integration base does not exist and the task packet
requires a compare handoff in that case. The branch was not redirected to main
and no substitute integration branch was created. The allowed compare is:

https://github.com/heeh02/AI-Tutor/compare/300de384424175f809d2a4b5b2679971e5176342...work/b-renderer-execution

`B_PR_BODY.md` contains the concrete prepared description. PM can create the
designated base and review/integrate the pushed code. F can then consolidate all
groups' remaining acceptance at one fixed integrated candidate and return any
actual failures to their owners for targeted fixes.
