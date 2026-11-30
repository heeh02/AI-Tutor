# Xiao Yu joint sampling, presentation and resource lifetime

Base `011ae88cba0b880bcb41c6d48bdb3986037d6953`, work branch `work/v1.2-b-renderer-product`, PR base `integration/companion-next`. This work changes existing renderer modules. The production asset graph and C1 HTTP DTOs are unchanged. The default local profile is `xiaoyu_wave_v1`. The separate `xiaoyu_upper_body_v2` path still requires explicit selection.

## Parent-local coordinates

The room scene has a ground-space root followed by a presentation model scaled by 1.32. The standalone scene attaches the body directly to the root. Both scenes attach shoulder to body, elbow to shoulder, wrist to elbow. Each joint is an actual Three.js Object3D with intrinsic XYZ Euler rotation in its parent's coordinate space. The wire value is `sign * rotation[component] / (Math.PI / 180)`, with either zero encoded as positive zero. Position uses scene units. The sampler verifies the original Object3D references, visible path, Euler order, automatic local/world matrices, finite transforms and positive scales.

| Wire joint | Axis | Euler component | Left sign | Right sign |
| --- | --- | --- | --- | --- |
| shoulder | lift | z | −1 | +1 |
| shoulder | swing | x | +1 | +1 |
| shoulder | twist | y | −1 | +1 |
| elbow | bend | x | −1 | −1 |
| wrist | pitch | x | +1 | +1 |
| wrist | yaw | z | −1 | +1 |

Two preallocated samples per arm bracket a successful scene draw. A reservation compares the live graph with the last stable draw, acquires the root and one arm through the arbiter, and then reads and verifies those values again. Subsequent checks include position, orientation and scale of every ancestor and pivot, including the elbow and wrist components outside the wire schema. The renderer freezes the body parent while that arm is held. A camera readback can still move the hardware yaw/pitch pivots. An external change to an owned channel or its reference frame invalidates the relevant execution. The pose guard keeps the original 250 ms capture window, exact proof equality and per-request tombstones.

`getMotionRigCoordinates('left'|'right')` returns the literal parent chain, local transforms and mapped joint angles from the last stable draw if they still match the live graph. Reading it never reserves a pose or authorizes motion. `frontend/tests/fixtures/b-v12-rig-coordinates.json` contains four captured samples from the production procedural model, with a Node draw sink. The room samples use the first scene draw. The standalone samples use 15 scheduled frames at 100 ms. Every wire angle has its big-endian IEEE 754 binary64 hex value under `degree_bits`; the rest elbow is 2.0053522829578814°. The Node fixture regression reconstructs those graphs and compares each bit pattern after JSON roundtrip. A's Rust regression can use `f64::to_bits()` and `u64::from_str_radix(expected, 16)`.

## Animation custody

The controller owns the root and the parts declared for its plan. Wave uses the right arm, nod the expression pivot, listen the right arm and expression, think the left arm and expression, rest both arms and expression. Keyframes own one arm and hold the start value of its omitted axes. The face, mouth, eyes, hardware yaw/pitch and free arm retain their existing behavior. Voice preemption stops managed motion before applying speech gestures. On cancellation the rig restores its last confirmed draw. The next owner captures that pose and post-motion recovery limits each axis to the same 120°/s used during execution.

Named actions and sparse tracks sample the existing 120 Hz absolute timeline. The rig bounds changes by wall time since the previous draw returned, verifies each final local angle, and separately records whether each channel requiring motion was observed to move. First keyframes at time zero compare in canonical semantic degrees. The mathematical and presented endpoint must both be reachable at the advertised speed.

## Renderer readiness

`renderer-readiness` carries `{state, reason}`. `getRendererDiagnostics()` returns those fields and bounded metrics. `dataset.motionReadiness` mirrors the state. The existing scene `ready` event and `dataset.renderState` describe the availability of the canvas. `getMotionBinding()` exposes the descriptor only while the visible renderer can execute.

| Condition | State / handling |
| --- | --- |
| Constructing the scene | `loading` |
| Intersection pending, GPU fence pending, or cadence still being observed | `warming` |
| A WebGL2 fence for the visible scene signalled and successful draws remained within 250 ms for at least 1200 ms and six draws | `ready` when the rig and all lifecycle gates allow execution |
| Warming cannot meet these conditions for 10 s | `unavailable / slow_renderer`. Future eligible draws can establish a fresh stable window |
| A gap exceeds 250 ms during execution | Interrupt and retire. A new stable window, binding and user intent are required |
| Hidden document, offscreen element, zero layout area, context loss or unmount | Retire once, release pose custody and stop scheduled drawing. Native restore performs a fresh warm-up |
| Reduced motion or a sustained stop/privacy/profile barrier | Retire and stop the animation loop. The current static scene can redraw for changed data |
| Speaking/listening/thinking or offline greeting | Retire conflicting managed motion. The relevant independent presentation can continue |
| WebGL creation or render failure | `unavailable / renderer_error` and localized canvas fallback |

The warm-up polls at most one GPU sync handle per element without blocking. Frame diagnostics use a 120-entry ring. `first_draw_ms` and `first_ready_ms` are relative to the most recent mount's monotonic clock. `frame_count`, `last_gap_ms`, `max_gap_ms`, `stable_draws`, `stable_ms` and `frame_gaps_ms` refer to actual scene draws. `resources` counts component-owned listeners, observers, timers, pending RAF and GPU fences, plus the renderer's geometry, texture, program and last draw-call counts. Detached elements remain inspectable and report released resources. The alternate whale fallback, GLB and textures load only when that character is selected.

## Reproduction

Run from the repository root with Node 24.

```sh
node --test --test-reporter=tap frontend/tests/robot-companion.test.mjs frontend/tests/companion-motion-controller.test.mjs frontend/tests/companion-pose-guard.test.mjs
```

These tests use real Three.js scene objects and a renderer sink with a controlled clock and GPU-fence statuses. The production browser runner and authenticated HTTP evidence belong to B3. SwiftShader measurements, native desktop background behavior, hardware GPU and Windows results are reported separately in the browser handoff.
