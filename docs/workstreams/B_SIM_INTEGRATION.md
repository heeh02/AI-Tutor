# Pro B scene implementation and integration handoff

This work follows PM extension `12cbdb3fb5e0c69e8c7c98a89fc31d5d7cffe5c7`,
merged with B's original renderer work. PR: https://github.com/heeh02/AI-Tutor/pull/6.
The local interface and examples were published first in `d092f4d`.

The frozen production source is `b63c3fd9919c26e5dd77887dc6ca30ba098ea23f`.
See [the delivery record](B_V12_DELIVERY.md) for current candidate identities,
301 passing Node tests, exact browser failures, Windows fixture scope and
cross-team dependencies. [Browser evidence](B_SIM_BROWSER.md) separates the
32-file B product from the 36-file asset-registration trial and scripted scene
authority from real C1 Core verification.

## Implemented boundary

The production source contains an explicit scene host, one immutable semantic
world, finite route planning and a single-step controller. A real robot element
owns the room, ground and registered teaching props in the same Three.js Scene,
camera, renderer and depth buffer. `CompanionRoomGeometry` never allocates its
own canvas or simulation clock. The existing `ai-tutor-room` remains compatible
for ordinary product mounting and now avoids redundant cold/resize draws.

In the explicit shared scene, registered props replace the original decorative
floor toys. Those old toys had no accepted collision state and could intrude on
the measured footprint. Background architecture remains visual scenery outside
the validated central navigation area. This is an opt-in virtual scene, not an
unannounced change to the currently mounted Home/Voice product.

The host measures actual transformed low mesh geometry, adds a stated 0.01
margin, and requires collision props at most 0.5 scene units tall. The neutral
footprint radius is approximately 1.01356932934. Whole-body collision has a
different measured radius; it is not substituted by the lower envelope. Feet
remain neutral during root translation and turning. This is planar kinematics,
without a physical gait, contact dynamics, calibrated metres or grip physics.

The existing private renderer owner slot is reused. A C1 owner and scene root
owner cannot coexist. Scene teardown and cancelled grants release only their
own handle. The world separately admits one advancing backend, so a second
kinematic/physics adapter cannot advance concurrently. A renderer root is read
back after every change; invalid, late, blocked or unconfirmed effects cannot
become accepted completion.

Completion passes three separate checks: local geometry reaches its predicate;
the same actual root/owner is submitted and the exact WebGL fence completes;
the authority confirms the original task/step/execution tuple. Pending callbacks
cannot relabel a discarded fence or a different root as the old rendered frame.
The host retains local outcome separately when an acknowledgement is unknown.

## Explicit mounting example for D

First retire the previous page motion coordinator and remove the standalone
`ai-tutor-room` from this host. Keep one mounted real `ai-tutor-robot` inside the
room-sized scene container. The normal product does not do this automatically.
The initial pose is scene setup before any execution registration; it must fit
both root bounds and the measured footprint on the actual rug.

```js
import { CompanionSceneHost } from './companion-scene-host.js';

const scene = new CompanionSceneHost({
  element: robot,
  runtimeId: 'scene-runtime-from-current-mount',
  initialPose: { x: -1.18, z: 1, yaw: 0 },
  entities: [{ id: 'red-block', kind: 'target', label: '红色积木',
    x: 1.20, z: 1.16, halfX: 0.08, halfZ: 0.08, height: 0.4,
    collidable: true, interactions: ['approach_entity', 'face_entity'] }],
  authority: spatialAuthorityAdapter,
  onState: state => renderSceneState(state),
});
```

`spatialAuthorityAdapter` must implement the exact local grant/result port in
`B_SIM_LOCAL_CONTRACT.md`, backed by the future PM-frozen Core contract. There is
no built-in successful authorizer. Missing authority rejects movement. The
browser fixture's scripted authority is a test replacement, never production
permission or evidence that Core accepts navigation.

Read `scene.snapshot().world` for the accepted entity revisions. Build a new
goal per authorized short step using the full five-field C1 identity, separate
activity scope, current generation, step ID, dependencies and local deadline.
The controller executes approach or face, with bounded speed, time, iterations
and route expansion. External edits invalidate only relevant dependencies.
Replanning requires a new step authorization. An unknown result is read back
using `scene.query(taskId, stepId)`, without replaying the same action.

Use `scene.stop()` synchronously when a new input or explicit stop is accepted;
use `scene.pause(reason)` for lifecycle suspension and `scene.dispose()` for
unmount. Element visibility, privacy, character and WebGL lifecycle barriers
also retire the scoped root owner. The existing D PTT handoff remains necessary
at the accepted recording intent, before asynchronous recording HTTP.

After a completed approach/face and current geometry checks,
`scene.gestureHandoff()` returns a read-only fact with `execution_permission:false`.
Only then bind a fresh existing C1 bridge and request its normal wave. The local
scene controller does not create a C1 walk plan, extend the 250 ms pose window,
simulate a gesture acknowledgement, or schedule an entire teaching activity.

## F asset handoff

`B_SIM_F_ASSETS.patch` adds exactly these four files to the existing renderer
inventory, without changing dependencies, lock files or vendor pins:

* `companion-scene-world.js`: collision, entities and bounded planning.
* `companion-scene-controller.js`: one authorized spatial step.
* `companion-scene-host.js`: actual scene/root/owner/presentation integration.
* `companion-scene-pointing.js`: read-only actual geometry effect queries.

The new host imports the world, controller, pointing module, existing room
geometry and pinned Three.js. Other new imports reuse already listed motion
validation utilities. F can apply the patch and run its existing asset contract
and production UI build. This changes the expected UI inventory from 32 to 36
files. The B branch does not edit F's actual inventory. An isolated validation
trial applied this exact patch in commit
`064b1ee11d9447dbdd0a209e8874a5a1d854754f`, whose parent is the frozen B source.
Both 32- and 36-file production builds succeeded and their 32 common files have
identical bytes. The trial's source bundle, manifest and outcomes are preserved
separately in [the candidate record](B_SIM_PARENT_EVIDENCE/candidate-builds.json).

## Remaining specific dependencies

| Item | Owner | Exact remaining work |
|---|---|---|
| Public spatial permission/result contract | A + PM | Freeze negotiated spatial capability, scene dependency and task/step/result DTOs, cancellation and unknown recovery; keep old stay contracts valid. |
| Current activity and model decisions | A + C | Task budgets and step ordering; resolve entity references from accepted activity; supply current generation and capability. |
| Normal product mounting and user controls | D | Replace the two-layer scene only under explicit capability; mount this host, stop on accepted input/recording, and render confirmed/unknown states. |
| Installed assets | F | Apply the four-entry patch, build and hash a new candidate, link it to the central acceptance run. |
| Pointing/contact/attachment execution | A + B + PM | Read-only geometry queries exist; a permitted arm target, validated IK, actual presentation and attachment semantics still need a distinct contract. |
| Physics experiment | PM + B + F | Choose a concrete lesson and its independent physical reference before adding a pinned Rapier or external MuJoCo adapter. |

No task success is a child turn, displayed explanation, audio playback, answer or
learning outcome. `kinematic_simulation.implemented` stays false in this branch.
Hardware GPU, native desktop visibility and Windows product evidence retain their
own environment requirements; software WebGL reports never inherit those labels.
