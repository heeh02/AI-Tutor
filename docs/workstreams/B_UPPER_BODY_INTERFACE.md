# B local upper-body port, revision 2

Status: **B-local proposal, not a PM-frozen C1 wire contract**. Base is
`300de384424175f809d2a4b5b2679971e5176342`; published wave checkpoint is
`bc343748de86e41becfa47016722aed14bd2ac80`. This proposal preceded the local
extension. Its C1 v2 mapping now follows A source
`84c9fda406b7208a9508b681d28cd316fd022c7d` and the separately committed
`B_C1_V2_POSE_GUARD.md`. C1 v1 remains wave-only; these extra abilities never
register under `wave_stay_v1` or silently widen that lease.

## Explicit capability profile

The default remains `xiaoyu_wave_v1`, accepting only a named wave, stay root and
empty keyframes. `robot.setMotionProfile('xiaoyu_upper_body_v2')` explicitly opts
into the new implemented Xiao Yu capability set. Changing a profile interrupts
the current execution and retires its local epoch before exposing a new binding.
The `b_renderer_v1` envelope and receipt fields are unchanged; its `rig_version`
must equal the current profile. Xiao Lan advertises neither profile.

`getMotionCapabilities()` reports the actual available profile, named actions and
joint-axis whitelist. It is descriptive; it never grants execution authority.
Yew exposes an optional `motion_profile` prop, defaulting to `xiaoyu_wave_v1`.
Existing call sites remain source compatible. Authorization and the same full
identity/mount/epoch checks are required for every extended action.

## Named plans

The plan shape remains exactly `protocol_version`, `plan_id`, `duration_ms`,
`action`, `root_motion`, `keyframes`. Revision 2 accepts `rest`, `wave`, `nod`,
`listen`, `think` with empty keyframes and a duration of 100–10,000 ms, aligned
with A's explicit v2 extension. The default wave profile remains 1,200–10,000 ms
locally and exactly 1,200 ms through C1 v1. Rig entry/exit speed checks can reject
an unreachable short named action; a valid duration is not a reachability promise. All plans
use `root_motion:{"kind":"stay"}` (an explicit null target is also accepted).
Root translation and yaw are held at the actual initial pose.

| Action | Owned parts in addition to root | Behavior |
|---|---|---|
| wave | right arm | Limited shoulder/elbow/wrist wave, then bounded release |
| rest | both arms, expression head | Move to neutral virtual pose within the requested time |
| nod | expression head | Bounded nod around the captured virtual expression pose |
| listen | right arm, expression head | Temporary listening pose, then return |
| think | left arm, expression head | Temporary thinking pose, then return |

The expression head is a child pivot separate from the hardware readback axes.
No action changes the `mood` attribute, recording state, teaching state or device
axes. Existing voice and privacy preemption still wins. Camera attention shares
only the expression pivot and therefore may coexist with wave or arm keyframes.

## Sparse single-arm keyframes

`action:null` and 1–16 keyframes request finite keyframe execution. Duration is
100–10,000 ms, times are integer, strictly increasing and inside the duration.
Each frame has exactly `at_ms` and nonempty `joints`; joint targets are nonempty
axis objects. At most 48 scalar targets are allowed. Exactly one side may occur
across the entire plan; both left and right are supported in separate plans.

| Joint | Axis and closed degree range | Procedural Xiao Yu mapping |
|---|---|---|
| shoulder_left/right | lift [-20,110] | side × shoulder.rotation.z |
| shoulder_left/right | swing [-60,60] | shoulder.rotation.x |
| shoulder_left/right | twist [-45,45] | side × shoulder.rotation.y |
| elbow_left/right | bend [0,125] | -elbow.rotation.x |
| wrist_left/right | pitch [-50,50] | wrist.rotation.x |
| wrist_left/right | yaw [-35,35] | side × wrist.rotation.z |

`side` is -1 for left and +1 for right. No neck, spine, hand, leg, root or hardware
joint is accepted as a keyframe target. The local mapping is a capability subset
of the baseline planner's `lite_motion_v1`; that host limit version is not a rig.

For each targeted axis, interpolate linearly from its actual live angle at time
zero through its own sparse targets; omitted axes hold their captured angles.
After the last target, hold until duration ends. A zero-time target must equal
the live angle; it may not snap the joint. Validate the first segment against the
live pose and every later pair of targets of that same axis, even across skipped
frames. The maximum is 120 degrees/second. Also bound between actually presented
frames. Interrupted poses are recaptured by the next execution, never taken from
an old plan. Releasing an owned part returns to ambient motion at a bounded speed.

## Local request compatibility and examples

The async bridge adds `requestMotion({action,instruction,binding,...})`;
`requestWave(...)` remains the compatible wave-only convenience call. The request
action is one of the named actions or null for keyframes; an authorization for a
different kind is rejected. Yew's existing request command gains the same optional
`action` field, defaulting to `wave`, and includes it in the request event for D.
Only the explicitly selected revision 2 profile accepts a non-wave request.

Positive normalized plans are in
`frontend/tests/fixtures/b-renderer-upper-body-v2.json`. They use synthetic IDs
and local time zero. These fixtures do not imply server authorization. Negative
cases include a keyframe under the default profile, mixed sides, zero-time jump,
unbound or unknown joints, out-of-range or non-finite targets, first-segment speed
excess, sparse later-segment speed excess, walk targets and retired profile leases.

## Ownership and integration

B1 owns the pure validator/controller and their dedicated tests. B2 owns the new
upper-body rig plus the existing robot/roaming component and node tests. B3 owns
the two Yew component/bridge files. Parent B owns the async coordinator, fixtures,
proposal/adapter and concentrated acceptance scripts/docs. Only parent B performs
Git mutations. A owns C1 production semantics; PM freezes and integrates that
contract. D owns actual Home/Voice entry points; F owns static packaging. The
proposal-compatible adapter is implemented without inventing or auto-enabling
production routes while PM's freeze and product wiring remain absent.
