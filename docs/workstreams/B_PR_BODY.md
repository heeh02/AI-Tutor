## Why

The baseline only plans companion actions and plays an unrelated four-second local
greeting. There is no current-mount authorization gate, execution acknowledgement
or coordinated interruption. This work gives Xiao Yu a bounded virtual execution
path while retaining the original local greeting and hardware pose readback.

## Changes

- One controller arbitrates root, both arms and expression head, checks the full
  identity/mount/epoch/profile/lease, samples fixed progress and emits receipts only
  from successfully rendered execution. Old grants never resume or replay.
- The default profile supports the 1,200 ms wave. Explicit upper-body v2 adds
  rest/nod/listen/think and sparse one-arm shoulder/elbow/wrist keyframes with real
  starting pose, angle bounds and 120°/s first/later/presented speed checks.
- Slow render completion, invisible joint branches and partial application errors
  have regression coverage. Failed frames restore the last successfully presented
  pose. A wholly unpresented short excursion cannot be reported completed.
- Optional Yew props and JS coordinator capture intent and actual binding, protect
  ownership during reentrant lifecycle callbacks, and retain bounded real receipts
  through cancellation, unmount, network loss and stale-ACK recovery.
- C1 v1 retains the exact 1,200-ms wave mapping. Explicit C1 v2 follows A source
  `84c9fda406b7208a9508b681d28cd316fd022c7d`, with five named actions, bounded
  single-arm trajectories, separate server/browser epochs and exact pose proofs.
  Actual root/arm reservations preserve one measured pose and an unrenewed 250-ms
  startup window through claim and the first successfully rendered progress.
- Registration-time cancellation, mount retirement, callback reentry, slow start
  confirmation and rejected started receipts cannot revive old execution. The room
  mesh scale correction is now below the actual y=0 motion root, preserving boot
  floor height while allowing strict root observation.
- Twenty real-browser scenarios, a fixed-candidate acceptance runner, shared
  B-local examples and a machine-readable acceptance inventory are provided.

## Validation

Fixed tested candidate: `f45ded68fa923788cb21eb7f43c587c0dc26e15b`.

```bash
B_RENDERER_CARGO_TARGET=/tmp/rbm-prob-ui node frontend/tests/companion-renderer.acceptance.mjs \
  --candidate f45ded68fa923788cb21eb7f43c587c0dc26e15b --suite local
```

Linux: 188 Node tests and 198 native Yew tests passed, with zero failed
or skipped/ignored tests; WASM compile and two browser script syntax checks passed.
Logs and exact commands: `docs/workstreams/B_ACCEPTANCE_EVIDENCE/`. Detailed
results, scope and rerun requirements: `docs/workstreams/B_ACCEPTANCE_RESULTS.md`.

Real Chromium/WebGL scenarios are **NOT_RUN / ENV_REQUIRED**: the executable is
missing and its official download returned 403. Windows and real model/product
acceptance remain unrun. Synthetic HTTP/render sinks are not evidence of real
model output, browser rendering or hardware operation.

## Integration and ownership

Base anchor: `300de384424175f809d2a4b5b2679971e5176342`.
Source branch: `work/b-renderer-execution`.
Requested PR target: `integration/companion-next` (PM has not created it at handoff).
Automatic approval review rejected creation against that absent base. No PR was
created; this is the prepared description for the pushed compare, not evidence
of a successful PR API call.

Compare: https://github.com/heeh02/AI-Tutor/compare/300de384424175f809d2a4b5b2679971e5176342...work/b-renderer-execution

PM/A must freeze the implemented C1 v1/v2 proposal and wire the host/router.
The local v2 rig and its actual producer adapter are implemented; production
activation requires the PM frozen pin and integrated routes.
D owns Home/Voice controls, application identity and the long-lived HTTP queue.
F owns packaging and concentrated Windows/provider acceptance. Minimal applicable
Home-forwarding and static-asset patches are provided without editing those owned
files. Full details and case owners are in `B_HANDOFF.md`, `B_C1_ADAPTER.md` and
`B_ACCEPTANCE_MATRIX.json`.

No automatic production transport, model fallback, device actuation or Store
write is enabled by this change. This PR is ready for interface review and
controlled integration; it does not claim complete release acceptance.
