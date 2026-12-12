# A · C1 v2: declared actions and checked single-arm trajectories

Status: A-owned implementation proposal, pending B validation and PM freeze. This extends the C1 v1 checkpoint `b9c3797ebd446a1b3a92d910704a45462803fb93` on the same work branch. The original v1 registration still declares only `wave_stay_v1`, `wave`, 1,200 ms, `stay`, and no keyframes. No existing v1 client gains a new capability implicitly.

## Versioned rig declarations

Use `contract_version="companion_motion_c1_v2"` with the same identity, renderer binding, predecessor comparison, and routes. The allowed `rig_id` remains `xiaoyu_lite`. A named-action registration declares the exact nonempty subset it implements:

```json
{"rig_id":"xiaoyu_lite","rig_version":"named_actions_v1","named_actions":["rest","wave","nod","listen","think"]}
```

Each name must be registered before the corresponding model candidate can enter custody. Unknown names and duplicates fail; the implementation canonicalizes ordering. Capabilities cannot change under the same mount ID: register a new ID with the predecessor binding. A different character must retire the old mount; its renderer cannot inherit Xiaoyu's declaration.

A mount that actually implements bounded upper-limb trajectories declares:

```json
{"rig_id":"xiaoyu_lite","rig_version":"upper_limb_v1","named_actions":["rest","wave"],"keyframes":{"kind":"single_arm_v1","sides":["left","right"]}}
```

The side table is nonempty, unique, and may contain one side. An upper-limb mount may declare an empty named-action table. Each trajectory is restricted to one declared side's shoulder, elbow and wrist. Head, trunk, hands, legs, mixed sides, navigation and root targets remain inadmissible. These declarations are renderer-reported capabilities, not independent evidence of an installed/executing rig.

## Planning and lease

New planning uses the same fields and handler as v1. Its fixed model context advertises only the registered actions/sides and the 120 degrees/second cap; the validator also enforces the existing per-axis joint angle limits. A starting-pose hint can be supplied in that captured context; it is not the authorization sample. Core rechecks the current accepted sample at claim.

The router's plan format is unchanged: protocol version 1, bound plan ID, duration, action-or-keyframes, root motion. Named actions and finite trajectories must have duration 100–10,000 ms. V2 authorization lasts `duration_ms + 2,000 ms` (at most 12 seconds); v1 retains its 5-second lease. Retries, observations and status checks do not renew any deadline. A remount carries the prior grant's original remaining lease, including grants longer than five seconds.

## Joint observation and ownership

Only an upper-limb-capable v2 mount may add `joint_pose` to its normal root observation:

```json
{
  "ownership_epoch": 1,
  "joints": {
    "shoulder_left": {"owner":"motion","axes":{"lift":0,"swing":0,"twist":0}},
    "elbow_left": {"owner":"motion","axes":{"bend":0}},
    "wrist_left": {"owner":"motion","axes":{"pitch":0,"yaw":0}}
  }
}
```

The enclosing message still has the full identity, renderer and positive `observation_seq`, root `position` and `yaw_deg`. Core supplies receipt time and provenance. Browser timestamps cannot make a stale pose fresh. Each angle must be finite, use a recognized axis, and lie within the existing rig limits.

Owners are `motion`, `speech`, `idle`, `attention`, or `user`. Every targeted joint must currently belong to `motion`. An ownership epoch is a positive JavaScript-safe integer. It cannot decrease; changing the joint-to-owner table requires a higher epoch. Omitting a joint report does not erase the remembered ownership epoch/table. Angle updates within the same ownership table may retain the epoch.

An increased ownership epoch revokes any live grant that depended on a checked joint pose. A first successful cancellation, interruption or completion requires a strictly newer observation sequence before the next trajectory can claim the joints. Replayed cancellations and rejected operations do not consume a newer sample. When an earlier grant expires without a confirmed stop, takeover also requires a sample received at or after that grant's original deadline. A fresh sample after preemption is evaluated from its new angles, not the last plan's target or a neutral-pose assumption.

## Starting-pose validation

The accepted joint report must belong to the current identity, renderer, actual rig and ownership epoch, and be at most 250 ms old at claim. Core checks each first target against its actual observed angle:

`abs(first_target - observed_angle) <= 120 deg/s * first_target_time_s`.

At `at_ms=0`, the declared target must equal the observed angle. Subsequent sparse declarations of that same axis use the elapsed time since its previous declared target. Missing axes, stale/future samples, wrong ownership, mixed sides, invalid angles and unreachable first frames return stable error codes. A dynamic start failure leaves the candidate available for a corrected fresh observation within its original claim deadline; static unsupported candidates are retired.

Successful claim includes `pose_binding`: side, observation sequence, ownership epoch, source, required joints, first-frame time, targeted starting angles, sample age and remaining start window. The window is the original 250-ms freshness budget, never renewed by claim retry. Core refuses an initial `started` receipt after this window or an ownership change; it records an unconfirmed revocation. B must also recheck current angles and ownership on frame zero and limit every actual transition. Subtract elapsed request time conservatively when applying a server-reported remaining window; it does not synchronize browser and server clocks.

## Finite accepted example and failures

For an observed left shoulder lift of 0 degrees, the following first target is reachable (10 degrees in 100 ms):

```json
{
  "protocol_version":1,"plan_id":"arm-1","duration_ms":800,"action":null,
  "root_motion":{"kind":"stay"},
  "keyframes":[
    {"at_ms":100,"joints":{"shoulder_left":{"lift":10}}},
    {"at_ms":200,"joints":{"elbow_left":{"bend":12},"wrist_left":{"pitch":8}}},
    {"at_ms":400,"joints":{"shoulder_left":{"lift":20}}}
  ]
}
```

Changing the first lift to 13 degrees fails the 120 degrees/second bound. Moving that first 10-degree target to time zero fails. Reporting a shoulder owned by `speech` fails. Reusing a pre-cancellation observation fails. A new sample with current ownership and reachable current angles can succeed for a still-ready candidate while its original claim window remains open. A canceled request or previously granted execution cannot be reclaimed; it requires a new request ID and candidate.

## Integration and centralized acceptance

The production handlers and per-Workstation kernel are implemented in A-owned files. The existing PM wiring patch applies to both versions; route and lifecycle ownership remains PM's. B must adopt the same rig profiles, capability table, observation/ownership protocol, frame-zero check and deterministic executor before advertising those profiles. D captures the same complete identity/mount, uses the dedicated planning deadline and cancels timed-out requests explicitly. F runs `A_acceptance.py` and the companion case manifest on a fixed candidate plus artifact hashes. Real WebGL, 12 Hz/60 Hz trajectory behavior, Windows and real-model evidence remain separate acceptance rows.
