# B C1 v2 start-pose adapter proposal

Latest reviewed A producer: `c1280654ff54930105dab51ba35b0c650a84c5ae`
(A source candidate `84c9fda406b7208a9508b681d28cd316fd022c7d`).
Status: B-local implementation proposal, **not a PM freeze**. This document is
committed before implementing the new producer mapping. Earlier B checkpoints,
their tests and the C1 v1 compatibility path are preserved.

## Version and capabilities

An explicitly configured `companion_motion_c1_v2` transport maps the real local
`xiaoyu_upper_body_v2` profile to A's `upper_limb_v1` with all five named actions
and both `single_arm_v1` sides. C1 v1 still maps only the default wave profile.
Envelope and receipt fields on B's `b_renderer_v1` port remain unchanged. Extended
named durations may be 100–10,000 ms, with actual entry/exit reachability enforced
by the rig; the default wave profile retains its 1,200 ms lower bound. V2 leases
are at most plan duration plus 2,000 ms and never renewed by retry.

## Versioned local reservation port

Before observing a keyframe starting pose, the transport uses a separate
`b_pose_guard_v1` local port on the actual robot. It reserves the current root and
the targeted arm through the same arbiter; it does not animate or emit a started
receipt. Device readback and unrelated expression pivots remain independent.

```json
{
  "guard_version": "b_pose_guard_v1",
  "binding": {
    "identity": {"namespace":"simulator","learner_id":"synthetic","learner_epoch":1,"session_id":"synthetic-session","generation":1},
    "renderer_instance_id":"local-mount", "execution_epoch":2,
    "rig_version":"xiaoyu_upper_body_v2"
  },
  "request_id":"arm-example",
  "plan":{"protocol_version":1,"plan_id":"arm-example","duration_ms":800,"action":null,"root_motion":{"kind":"stay"},"keyframes":[{"at_ms":100,"joints":{"shoulder_left":{"lift":10}}}]}
}
```

`reserveMotionPose(request)` returns `{ok:true,reservation}` or a rejection.
The immutable reservation has `guard_version`, `binding`, `request_id`,
`reservation_id`, `captured_at_ms`, `expires_at_ms` (at most capture+250), and
`joint_pose:{ownership_epoch,joints}`. Each reported shoulder/elbow/wrist belongs
to the reserved side, has `owner:"motion"`, and reports its actual semantic axes.
The ownership epoch is positive and increases between reservations/takeovers.
An identical retry retains its original reservation and deadline, never refreshes
either. Busy/unavailable/expired/invalid pose requests fail closed.

After a server claim, `confirmMotionPose({guard_version,binding,request_id,
reservation_id,execution_id,start_deadline_ms,pose_binding})` checks the exact A
pose binding against the reserved table and plan. A's binding includes source,
side, observation sequence, ownership epoch, sample age, required joints, first
frame time, starting angles and remaining start window. The transport verifies
its server envelope and observation sequence before this local call. The local
deadline is the minimum of capture+250, claim-send+remaining-window, and every
previous observed deadline. No clock synchronization is assumed.

`releaseMotionPose({guard_version,binding,request_id,reservation_id,reason})`
releases only that reservation. Its request tombstone remains until binding
retirement, so an old unsealed, released or expired grant cannot later use the
ordinary local execution path. Plain synthetic local fixtures without a C1 pose
reservation retain their existing behavior; they are not wire authorizations.

## Frame zero and lifecycle

`executeMotion` for a guarded request must match the sealed execution ID and plan,
current binding/ownership and actual starting angles. It transfers the reservation
into the actual controller execution atomically, releasing only its own provisional
claim. The first successfully rendered positive-progress frame must finish inside
the guarded start window. A late first frame is interrupted, never reported started
or completed. A successful start closes the short startup guard while the original
motion lease remains in force. A timer, cancellation, profile/identity change,
voice, hidden/offscreen, context loss or remount releases pending ownership locally.

New captures always read the latest actually presented joints. The full target
axis set, angle bounds, first and later sparse speeds, and ongoing visible-node
checks remain in the existing validator/rig. A server rejection of a real started
receipt due to stale pose/ownership is unconfirmed and promptly stops that still
owned local execution. No fake terminal acknowledgement is generated.

## Ownership and acceptance

B1 owns the new pure pose-guard module/test and the shared plan validator.
B2 owns robot/rig integration and component tests. B3 owns Yew compatibility and
dedicated v2 transport tests/fixtures. Parent owns C1 transport, async coordinator,
docs, packaging patch, integration, Git and the next fixed-candidate run.

Required negative cases: wrong side/owner/epoch/sequence/starting angle; stale or
extended window; pending reservation expiry; cancellation and remount before claim;
late first render; old reserved request delivered without its seal; concurrent
claim/replay; server rejecting started. Positive named and both single-arm cases
must go through the same bridge and actual receipt path. Formal production
activation still requires PM's frozen contract and D/F integration.
