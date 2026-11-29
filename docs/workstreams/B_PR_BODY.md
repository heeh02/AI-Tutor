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
- C1 transport maps the actual A wave producer proposal at
  `b9c3797ebd446a1b3a92d910704a45462803fb93`, including separate server/browser epochs,
  fresh root observation, saved-candidate claims, conservative immutable leases,
  lossless long execution IDs, serialized recovery and exact receipt mapping.
- Seventeen real-browser scenarios, a fixed-candidate acceptance runner, shared
  B-local examples and a machine-readable acceptance inventory are provided.

## Validation

Fixed tested candidate: `1f3f9e30b0efd2ab12da992367c34854972c23a2`.

```bash
B_RENDERER_CARGO_TARGET=/tmp/rbm-prob-ui node frontend/tests/companion-renderer.acceptance.mjs \
  --candidate 1f3f9e30b0efd2ab12da992367c34854972c23a2 --suite local
```

Linux: 127 Node tests and 197 native Yew tests passed, with zero failed
or skipped/ignored tests; WASM compile and two browser script syntax checks passed.
Logs and exact commands: `docs/workstreams/B_ACCEPTANCE_EVIDENCE/`.

Real Chromium/WebGL scenarios are **NOT_RUN / ENV_REQUIRED**: the executable is
missing and its official download returned 403. Windows and real model/product
acceptance remain unrun. Synthetic HTTP/render sinks are not evidence of real
model output, browser rendering or hardware operation.

## Integration and ownership

Base anchor: `300de384424175f809d2a4b5b2679971e5176342`.
Source branch: `work/b-renderer-execution`.
Requested PR target: `integration/companion-next` (PM has not created it at handoff).

PM/A must freeze C1 and wire the host/router. C1 v1 remains wave-only; the fully
implemented local v2 profile requires an explicit A/PM authorization extension.
D owns Home/Voice controls, application identity and the long-lived HTTP queue.
F owns packaging and concentrated Windows/provider acceptance. Minimal applicable
Home-forwarding and static-asset patches are provided without editing those owned
files. Full details and case owners are in `B_HANDOFF.md`, `B_C1_ADAPTER.md` and
`B_ACCEPTANCE_MATRIX.json`.

No automatic production transport, model fallback, device actuation or Store
write is enabled by this change. This PR is ready for interface review and
controlled integration; it does not claim complete release acceptance.
