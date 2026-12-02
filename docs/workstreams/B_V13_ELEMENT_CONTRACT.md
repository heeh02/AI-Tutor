# B v1.3 · element presentation evidence

Baseline: `c0080c3546347cd624f2402351d6fff5d70ee2f3`. This is an additive,
renderer-local interface. It does not extend the PM-frozen Scene or C1 HTTP DTOs,
grant motion permission, or assert that a learning activity succeeded.

## Actual articulation tied to a submitted frame

`ai-tutor-robot.getSceneArticulationState()` and the existing Scene attachment's
`readArticulation()` return `null` outside a current robot Scene attachment,
while rendering, after disposal, or for an unsupported/detached hierarchy.
Otherwise the result is a fresh plain object:

```json
{
  "version": "b_scene_articulation_v1",
  "mount_generation": 3,
  "binding": {
    "renderer_instance_id": "renderer-example",
    "execution_epoch": 4,
    "rig_version": "xiaoyu_upper_body_v2"
  },
  "stamp": "<exact JSON encoding of transforms and binding>",
  "transforms": {
    "camera": {"id": "camera-uuid", "parent": "scene-uuid", "world": ["16 finite numbers"], "projection": ["16 finite numbers"]},
    "nodes": [{"role": "root", "id": "root-uuid", "parent": "scene-uuid", "world": ["16 finite numbers"]}]
  }
}
```

The abbreviated arrays above describe structure, not a valid numeric fixture.
Nodes have stable ordered roles: root, the model scale node when present, upper body, left/right shoulder, elbow,
wrist, then each side's four finger groups and fingertip caps. Every world matrix
comes from the live Three objects; UUIDs and immediate parents distinguish a
replacement or reparenting from an identical-looking pose. Camera world and
projection matrices describe the same camera used by `renderer.render`.

The existing `onPresented` callback gains optional `articulation`. It is the
snapshot taken immediately before that draw, and is present only when the actual
matrices, hierarchy and binding still match immediately after it. The callback
still requires the exact submitted WebGL fence to complete; the existing root,
world-state, mount and owner checks remain in force. No extra timer, render loop,
or accumulating frame history is introduced.

For a finishing C1 frame, both existing `captureState` calls receive the same
actual active request ID; ordinary frames receive `null`. The receipt echoes
`terminal_request_id`. This lets the host compare its bounded pointing queries
before and after that actual draw, including temporary occluders or material
changes that a later fence callback alone cannot prove. It is local correlation,
not a new authority field. Existing no-argument capture callbacks remain valid.

Positive use: the host receives `source=webgl_gpu_completed`, checks original
owner, matching current articulation stamp, target ID/revision, the actual
fingertip first hit and camera visibility, and a completion age at most 250 ms.
It can then describe local rendered pointing evidence. A separately authorized
Core semantic step is still required to publish a successful Scene pointing fact.

Negative use: changed elbow, finger, camera, projection, hierarchy, mount or
target; a late fence; or absent articulation must not prove pointing. Existing
spatial move/face consumers may ignore this additive field and keep their
existing root/world validation. An old element without this method remains
usable for frozen spatial steps; articulation-dependent queries return an
explicit unconfirmed result rather than inventing evidence.

## Rig draw tickets

The element captures the current rig before rendering, calls
`const ticket = rig.beforePresentation()`, and after the same synchronous draw
calls `rig.rememberPresentation(ticket)` on that captured instance. A ticket is
single-use and cannot acknowledge a newer rig/sample after a reentrant callback.
The rig keeps compatibility for existing synchronous calls without an argument.

## Asset lifecycle

Whale GLB and texture work remains lazy and owned by one mount's AbortController.
Callbacks additionally compare the current controller, mount and installed model;
late decode completion disposes only its own objects. `characterready` keeps its
existing meaning (GLB installed, textures may still be loading). Asset response
bytes and material-map provenance are verified by the browser acceptance driver,
not inferred from the ready event or a URL alone.
