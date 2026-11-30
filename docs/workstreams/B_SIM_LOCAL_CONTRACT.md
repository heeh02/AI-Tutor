# B scene integration: local contract and compatibility proposal

Status: local implementation contract `b_scene_world_local_v1` /
`b_scene_step_local_v1`, **not a PM-frozen public Core wire contract**.
Based on PM simulation extension `12cbdb3fb5e0c69e8c7c98a89fc31d5d7cffe5c7`.
The initial concrete examples are committed before implementation.

## Ownership and compatibility

| File range | Sole writer in this work batch |
|---|---|
| `companion-scene-world.js`, its Node tests | B1: world, entities, collision and bounded route planning |
| `companion-scene-controller.js`, its Node tests | B2: one authorized step, cancellation and actual root verification |
| `robot-companion.js`, `home-environment.js`, `companion-scene-host.js`, interface and handoff documents | Parent B: shared Three.js scene, actual geometry, ownership, integration |
| Scene browser fixture/runner and browser evidence | B3: actual WebGL, lifecycle and resource verification |
| Core task/lease protocol | A; public protocol freeze and global routing: PM |
| Product App/Home mounting and controls, `home.css` | D |
| New asset entries, builds, dependency/lock files | F |

The new PM extension transfers `home-environment.js` to B. The earlier B room
redraw patch can therefore be implemented by B in this batch. It does not transfer
`home.css` or Rust product App/View ownership.

Existing `companion_motion_c1_v1`, `b_renderer_v1`, both existing rig profiles,
`root_motion.kind=stay`, exact binary64 pose checking, and 250 ms pose / motion
presentation limits remain unchanged. `expected_identity` retains precisely
namespace, learner_id, learner_epoch, session_id, generation. Activity scope is
separate. Existing v1/v2 callers never acquire spatial movement by using this
module. `kinematic_simulation.implemented` remains false until A/PM/D/F complete
the public protocol, product wiring and candidate acceptance.

## Coordinate and collision meaning

Scene units are the existing model units, **not calibrated physical metres**.
Y is up; the model faces +Z at yaw 0; yaw toward a point is
`atan2(target.x - root.x, target.z - root.z)` in radians. Root Y is exactly zero;
the visual model's sole-height offset remains below the root.

Root bounds stay x `[-1.25, 1.25]`, z `[-0.25, 1.5]`. The existing visual rug is
4.9 by 3.2, centered at (0, 0.85), so its separately named support rectangle is
x `[-2.45, 2.45]`, z `[-0.75, 2.45]`. Root bounds restrict the origin; the measured
footprint must fit the support rectangle. Do not erode the root bounds as though
they were the carpet boundary. These are virtual planar navigation constraints,
not a claim about dynamic stability or physical traction.

The world requires an explicit positive footprint radius with its source.
The scene host measures actual transformed mesh vertices. A height-limited
envelope must carry `maxObstacleHeight`; a taller collision object is rejected.
An unrestricted envelope covers the full model. This conservative circular
projection can reject a narrow continuous passage; a grid failure is not a
mathematical proof that no continuous path exists.

`maxDistance` / `max_distance` means the permitted gap between the footprint's
outer edge and the target rectangle, not distance from the robot centre. Example:
a measured radius 0.9 and a gap 0.12 allow centre-to-surface distance at most
1.02, while collision still requires positive clearance. The example radius is
illustrative and must not replace measurement.

## World interface

`new CompanionSceneWorld({runtimeId, robot:{x,z,yaw}, footprint:{radius,source,
maxObstacleHeight?}, entities, walkableBounds?})` owns one accepted planar state.
Entity input: `{id,kind,x,z,halfX,halfZ,height,label?,collidable,interactions:[]}`;
kind is target, obstacle, decoration or zone. Stable IDs and per-entity revisions
are preserved. Bounds and sizes must be finite and valid; edits that overlap the
current footprint fail without partially changing state.

`snapshot()` returns an immutable value/copy with version, runtime_id,
source=`kinematic`, units=`scene_unit`, layout_revision, collision_revision,
observation_seq, tick, root bounds, walkable_bounds, entities and actual accepted
robot `{x,y:0,z,yaw,radius}`. This is simulation state, not child input or learning
evidence.

* `acquireAdvancer({backend:'kinematic',instanceId})` returns one opaque token or
  null; a second backend cannot advance concurrently. `releaseAdvancer(token)`
  cannot release a successor's token.
* `advanceRobot(token,{x,z,yaw},{dependencies})` performs token, dependency,
  boundary and full swept-path collision checks before publishing a change.
  Status is advanced, unchanged, blocked, stale_advancer or a dependency error.
* `moveEntity(id,{x,z})`, `removeEntity(id)`, `upsertEntity(entity)` are explicit
  scene edits. Successful edits advance layout/entity revision. Only changed
  collision geometry advances collision_revision. Self-motion only advances
  tick / observation_seq; unrelated decoration cannot invalidate a route.
* `planApproach(targetId,{maxDistance,maxNodes})` returns status, expanded_nodes,
  bounded waypoints and dependencies. Status is ready, blocked, target_missing
  or budget_exhausted. Every proposed edge is swept; no endpoint-only tunnelling.
* `validateDependencies(deps)` returns current, runtime_changed, target_missing,
  target_changed, collision_changed or invalid_dependencies.
* `canTravel(from,to)` and `nearAndFacing(targetId,{maxDistance,angleTolerance})`
  share the same accepted geometry as planning and execution.

Dependencies are `{runtime_id,target_id,target_revision,collision_revision}`.
They intentionally exclude self-motion tick and unrelated decoration changes.

## Authorized single-step controller

`new CompanionSceneController({world,rootPort,authority,clock,limits,onState})`
executes one already-authorized short skill. It does not duplicate A's multi-step
task scheduler. The public methods are start(goal), advance(nowMs), cancel(reason),
pause(reason), dispose(), snapshot(), query(taskId).

Goal example (numeric times use the injected local monotonic clock domain):

```json
{
  "task_id": "activity-demo-17",
  "step_id": "activity-demo-17.approach.1",
  "activity_scope": "activity-instance-4",
  "expected_identity": {
    "namespace": "simulator",
    "learner_id": "fixture-child",
    "learner_epoch": 1,
    "session_id": "fixture-session",
    "generation": 3
  },
  "generation": 3,
  "kind": "approach_entity",
  "target_id": "red-block",
  "max_distance": 0.12,
  "deadline_ms": 12000,
  "dependencies": {
    "runtime_id": "scene-instance-1",
    "target_id": "red-block",
    "target_revision": 1,
    "collision_revision": 1
  }
}
```

`rootPort` is bound to the actual rendered root and current renderer owner:
`read()` returns real x/y/z/yaw; `apply(pose)` mutates only that root; `isCurrent()`
checks owner/lifecycle; `release(reason)` releases only its own handle. The
controller checks the actual read-back after applying each fixed step. A port
which ignores writes, changes another root, or loses ownership cannot complete.

The authority port is injected by the future frozen Core adapter. Missing
authority is a rejection. It must supply:

1. `authorize(goal,{signal})` returning either a rejection or
   `{status:'granted',version:'b_scene_step_local_v1',goal:<exact original goal>,
   execution_id:<nonempty id>,deadline_ms:<no later than goal deadline>}`.
2. `isCurrent(goal,grant)` synchronously proving this exact step is still allowed.
3. `report({goal,execution_id,outcome,evidence},{signal})`. Completion ACK is
   `{status:'accepted',task_id,step_id,execution_id}` with the exact tuple. Missing,
   lost or mismatched ACK leaves unknown, retaining local effect separately.
4. Optional `cancel` targets only the original tuple. Local stopping is immediate
   and does not wait for transport; transport acknowledgement is a separate fact.

Duplicate same-step requests read the original result and cannot repeat motion.
Changed contents under the same step ID are rejected. A new step retires the old
one; late grants, reports and cancellations cannot resume or overwrite it. Steps
use fixed simulation increments with bounded catch-up. A long presentation gap,
hidden element, generation change, expired grant or target dependency change
stops the current step. A fresh route requires a fresh authorized step, not a
silent retry of unknown execution.

Positive example: the exact grant is accepted; movement stays collision-free;
the actual root equals each accepted state; the final geometric predicate holds;
the exact result ACK arrives. This proves one step, not learning or audio delivery.

Negative examples: missing grant; identity with an extra activity field; changed
target revision; a second world advancer; an expired or late grant; a root that
does not move; repeated step ID with a different target; a mismatched ACK. None
of these may produce an accepted completion or trigger a second movement.

## Shared renderer and downstream integration

The host attaches room geometry and semantic entity meshes to the robot's real
Three.js Scene, camera, renderer and depth buffer. It does not overlay another
canvas. The host reads one world for geometry and collisions, measures the actual
root, and obtains a scoped root port from the existing sole-owner mechanism.
Normal product pages remain compatible until D chooses the new host explicitly.

A successful approach and face step can be followed by the existing C1 wave
bridge with a fresh C1 grant and actual pose. The scene controller does not forge
a C1 navigation plan, extend a pose reservation or treat a scripted gesture as
Core evidence. Browser fixtures may inject a scripted authority to validate
renderer geometry and lifecycle; results must label this boundary.

WAIT_DEP A/PM: public spatial step/lease/result wire and task orchestration.
WAIT_DEP D: product scene mounting, supported operations and interruptions.
WAIT_DEP F: add new modules to the exact installed asset graph and fixed candidate.
S3 physics is conditional on a concrete teaching experiment and an approved engine
adapter; no Rapier/MuJoCo capability is inferred from this kinematic module.
