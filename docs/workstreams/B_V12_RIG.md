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
| At least 1200 ms and six observed GPU-completed draws at the execution cadence, with neither a submission gap nor a GPU completion interval or wait over 250 ms | The element reports `ready` when the rig and lifecycle gates allow execution |
| Two measured draw gaps or completed GPU waits exceeded 250 ms during warming | Once per mount, lower pixel ratio to at most 0.8, directional shadow size from 1024 to 512 and motion target cadence from 60 to 24 Hz. Begin a new measured window with the same rig, camera and speed limit |
| Warming cannot meet these conditions for 10 s | `unavailable / slow_renderer`. Future eligible draws can establish a fresh stable window |
| A gap exceeds 250 ms during execution | Interrupt and retire. A new stable window, binding and user intent are required |
| Hidden document, offscreen element, zero layout area, CSS-hidden canvas or ancestor, context loss or unmount | Retire once, release pose custody and stop scheduled drawing. Native restore performs a fresh warm-up. CSS visibility/zero opacity report `element_hidden`, zero layout size reports `zero_area`. Both interrupt using the existing `offscreen` receipt reason |
| Reduced motion or a sustained stop/privacy/profile barrier | Retire and stop the animation loop. The current static scene can redraw for changed data |
| Speaking/listening/thinking or offline greeting | Retire conflicting managed motion. The relevant independent presentation can continue |
| WebGL creation or render failure | `unavailable / renderer_error` and localized canvas fallback |

The renderer puts a WebGL2 fence after each visible Xiao Yu submission, including the first scene, warm-up, idle and execution. While the previous fence is pending, RAF polls once with zero wait and submits no further work. Those polls cannot advance the pose, controller or receipts. The same GPU workload budget applies on both sides of readiness. Frame diagnostics use a 120-entry ring. `first_draw_ms` and `first_ready_ms` are relative to the most recent mount's monotonic clock. `frame_count`, `last_gap_ms`, `max_gap_ms` and `frame_gaps_ms` count scene submissions. `gpu_completed_draws`, `stable_draws`, `stable_ms` and `gpu_wait_ms` record observed GPU completions. Polling supplies an upper bound on GPU duration. `long_draw_gaps`, `slow_gpu_samples`, `graphics_quality`, `motion_target_hz`, `pixel_ratio` and `shadow_map_size` expose the measurements and quality setting.

`resources` counts component-owned listeners, observers, timers, pending RAF and GPU fences, plus the renderer's geometry, texture, program and last draw-call counts. Detached elements remain inspectable. `last_release` retains one scalar snapshot of the retired renderer's own geometry, texture and program counters and observed context loss after disposal. Missing instrumentation yields null. The alternate whale fallback, GLB and textures load only when that character is selected. Superseded RAF callbacks, observers, asset decodes and execution tokens cannot update the replacement scene.

The element checks the canvas's actual CSS visibility and ancestor opacity at admission and on presentation. A single mutation observer watches only class, style and hidden changes on the stage ancestry, including the host. A deeply nested embed uses one document-subtree observation in addition to the nearest 32 nodes. Visibility restoration, transitions and viewport changes can wake a paused renderer. A foreground element suspended solely by CSS also checks visibility once per second for a CSSOM or media-rule change that emits no DOM event. That timer performs no drawing and is released on backgrounding, restoration or unmount. Engines without native `checkVisibility` cache their computed-style ancestry check between these events.

## Reproduction

Run from the repository root with Node 24.

```sh
node --test --test-reporter=tap frontend/tests/robot-companion.test.mjs frontend/tests/companion-motion-controller.test.mjs frontend/tests/companion-pose-guard.test.mjs
```

The targeted command passed 117 tests on Node 24.22.3, including both sides' binary64 fixtures, all seven v2 trajectories on irregular 17–231 ms draw intervals, competing coordinators, stale acknowledgements, opacity/visibility suspension, late RAF and GPU fence teardown. These tests use real Three.js scene objects and a renderer sink with a controlled clock and GPU-fence statuses. The production browser runner and authenticated HTTP evidence belong to B3. SwiftShader measurements, native desktop background behavior, hardware GPU and Windows results are reported separately in the browser handoff.


## Actual shadow-program teardown

An isolated Chromium 158.0.8127.0 / ANGLE SwiftShader run mounted the production 700 × 400 Xiao Yu element at DPR 1, saved the eight WebGL program handles from the first draw and detached the element. The original r180 directional shadow depth material lives inside the renderer. Its program survived scene-material disposal and the renderer's public `dispose()`. Explicit context loss invalidated all native handles but left that depth entry in Three.js's cache. The fixed component tracks the actual depth material supplied to `onBeforeShadow`, calls its public `dispose()`, and unbinds the last current program using `renderer.resetState()`. All eight handles returned false from `gl.isProgram` and the program cache was empty **before** forcing context loss. The final geometry and texture counters were also zero.

The two raw before/after records under `B_V12_RIG_EVIDENCE/` contain the exact production renderer blobs and the observed shader types, live handles and context state at each edge. The repeatable browser resource scenarios exercise the same production disposal:

```sh
B_RENDERER_CASES=cold-disposal,resource-cycles CHROME_BIN=/path/to/chrome-headless-shell node frontend/tests/companion-motion.browser.mjs
```
