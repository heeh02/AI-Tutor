# Pro D: activity, confirmation and display interface proposal

Date: 2026-11-30. Baseline: `300de384424175f809d2a4b5b2679971e5176342`.

This file is D's proposal and integration handoff, not a PM freeze. The task-pack
ownership decision is v0.1. No new shared wire contract has been published on the
remote at development start; `integration/companion-next` is also absent. D uses
the baseline HTTP contracts until E and PM publish an agreed contract commit.

## Scope and ownership

D owns the Yew activity, manual recording and display paths. The parent owns
`app.rs`, `view.rs`, `main.rs`, `api.rs`, `model.rs`, `parent_center.rs` and the
confirmation styles. D also owns `scripts/workstreams/d-product-delivery-browser.mjs`
(the synthetic browser fixture; it is not a shared release/build script). The three delegated areas are:

| Area | Exclusive files |
| --- | --- |
| Activity selection | `rust/tutor-ui/src/{home,companion_activity}.rs`, `frontend/activity-gallery.css` |
| Manual confirmation | `rust/tutor-ui/src/{recording_draft,recording_review}.rs` |
| Display opportunity | `rust/tutor-ui/src/{tutor_stream,tutor_stream_state,tutor_display}.rs`; the new `tutor_display.rs` also supplies the shared display gate used by `tutor_stream.rs` |

Store, context and activity semantics belong to E; HTTP routes and shared
fixtures belong to PM. This branch does not edit those files. Cargo manifests,
lockfiles and release asset/build scripts belong to F. The motion component and
bridge belong to B.

## C2 compatibility review: use E's proposal after the PM freeze

D reviewed E's `docs/workstreams/e_c2_activity_contract_v1.md` at
`41f455fd884dc86cc85b340d51aac641bf9da8dc`. D accepts E's proposed start
transaction and replay boundaries. This supersedes D's initial `/api/sessions`
extension sketch in commit `a89853cfcf99dc9ed448f59cb3d8d4ae1644804d`.
E's proposal is **not yet a PM-frozen production interface**.

`activity_id` remains a unique instance. E's proposed selectable kinds are
`conversation`, `story`, `curiosity`, `play`, `feelings`, `modular_rover`;
unknown historical kinds remain `unknown`. D's four existing cards use the
corresponding stable story/curiosity/play/feelings IDs. Neither side infers
identity from a translated title, application guidance or a child's words.

Proposed request from E (all fields required, unknown fields rejected):

```http
POST /api/activities/start
```

```json
{
  "namespace": "simulator",
  "learner_id": "synthetic-child",
  "learner_epoch": 0,
  "expected_current_session_id": "session-before-selection",
  "expected_generation": 4,
  "client_submission_id": "start-story-synthetic-1",
  "activity_kind": "story"
}
```

Proposed successful response:

```json
{
  "namespace": "simulator",
  "learner_id": "synthetic-child",
  "learner_epoch": 0,
  "session_id": "session-story-1",
  "activity_id": "activity-story-1",
  "activity_kind": "story",
  "client_submission_id": "start-story-synthetic-1",
  "replayed": false,
  "session": {"session_id":"session-story-1","activity_kind":"story"}
}
```

E's retained start receipt permits an exact retry of the same intent while its
result remains current. D must retain that intent on an unknown start result;
it must not manufacture a new nonce or silently reselect an old result. This
start-transaction replay is separate from teaching submissions, for which an
unknown response still requires checking and must not cause automatic resend.

A second independent story receives a different session/activity ID and no
implicit continuation permission. The existing explicit continuation transaction
remains responsible for continuation authority. E derives activity guidance from
the kind in application context, separately from child-authored input.

After synthetic transcription and explicit confirmation, the baseline teaching
submission shape remains:

```http
POST /api/sessions/session-story-1/turns
```

```json
{
  "text": "让小鲸鱼去找月亮",
  "auto_speak": false,
  "client_submission_id": "speech-synthetic-1",
  "expected_generation": 0
}
```

The activity template is never inserted into `text`. Neither selecting nor
previewing a card submits a teaching turn. New HTTP fields for typed versus
confirmed-ASR provenance require a separate PM/D/E freeze; E's Store primitive
alone does not make the existing turn route accept them.

Negative and legacy cases for the eventual PM-owned fixture:

| Input | Required outcome |
| --- | --- |
| Example above with `expected_current_session_id: "retired-session"` after a switch | Reject before cancellation, model calls or writes |
| Different namespace, learner or epoch | Reject; do not transplant sources or drafts |
| `activity_kind: "互动故事"`, `"unknown"`, empty or a full prompt | Reject without inference |
| Same start nonce with a changed kind/identity | Conflict; no second activity |
| Exact retry after the result has been replaced, finished or deleted | Reject; never revive it |
| Legacy `POST /api/sessions` with `{ "learner_id": "synthetic-child", "resume": true }` | Existing resume behavior; retain authoritative stored kind if present |
| Historical activity without authoritative kind | Readable as unknown; original instance IDs and source versions preserved |
| New story without explicit continuation | No recall authority for the preceding story solely because kinds match |

The baseline session route strictly accepts only `learner_id` and `resume`, and
turn submission rejects unknown fields. This branch therefore sends no new C2
fields. The card's stable kind is local UI intent; the backend continues using
its existing current activity. The UI does not claim it has created a typed
story instance. The full HTTP → Store → context story flow is
`WAIT_DEP (E, PM freeze/routes; then D enables the frozen start adapter)`.

PM should freeze E's request/response, strict errors, version discovery and
recording provenance together. D's start integration then replaces only the
local `Msg::ChooseActivity` branch, preserving both draft slots through the
validated transition and confirming the response's full source identity.

## C3: existing wire, stricter evidence on the client

Whole reply (baseline contract, unchanged):

```http
POST /api/sessions/session-story-1/delivery
```

```json
{"turn_id":"turn-story-1","status":"shown"}
```

The local opportunity binds the exact session, generation, turn and rendered
body, plus the component's lifetime. It requires a foreground document, an
expanded/rendered body, viewport intersection and a paint opportunity. It is
rechecked immediately before HTTP submission. Hidden captions, offscreen bodies
and unmounted previous voice replies do not create receipts. The backend still
validates the session and turn generation using its existing route.

Streamed replies keep their existing protocol:

```http
POST /api/sessions/session-story-1/streams/request-story-1/display
```

```json
{"generation":1,"sequence":0}
```

Whole and stream modes never acknowledge the same turn. A `shown` receipt means
text had a display opportunity. It does not certify reading, listening,
understanding or learning. Speech start/end remain the audio runtime's facts.

The baseline playback endpoint only accepts text already shown (or a completed
prior speech attempt). D therefore keeps auto-read downstream of an actual
display receipt. Hidden-caption audio-only delivery requires an E/C/PM contract
change; D must not manufacture `shown` to bypass that restriction.

## Other dependency boundaries

- Motion UI: `WAIT_DEP (A, B, PM)` until the execution contract, registered
  renderer bridge and frozen fixture commit exist. Existing local greetings
  retain their meaning. Do not expose a fake execution button or merely increase
  the generic HTTP timeout to claim 90-second planning/cancellation support.
- Omni browser audio resources/CSP: separate slice, with C cancellation and PM's
  narrow media-source policy. No CSP broadening in this branch.
- Forget-summary/source-revocation UI: next slice after E's versioned preview
  and transaction contract; the current DELETE behavior remains untouched.

The final validation and environment handoff is in
`docs/workstreams/d_product_delivery_handoff.md` when the implementation is ready.
