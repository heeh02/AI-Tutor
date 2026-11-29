# Pro D: activity, confirmation and display interface proposal

Date: 2026-11-30. Baseline: `300de384424175f809d2a4b5b2679971e5176342`.

This file is D's proposal and integration handoff, not a PM freeze. The task-pack
ownership decision is v0.1. No new shared wire contract has been published on the
remote at development start; `integration/companion-next` is also absent. D uses
the baseline HTTP contracts until E and PM publish an agreed contract commit.

## Scope and ownership

D owns the Yew activity, manual recording and display paths. The parent owns
`app.rs`, `view.rs`, `main.rs`, `api.rs`, `model.rs`, `parent_center.rs` and the
confirmation styles. The three delegated areas are:

| Area | Exclusive files |
| --- | --- |
| Activity selection | `rust/tutor-ui/src/{home,companion_activity}.rs`, `frontend/activity-gallery.css` |
| Manual confirmation | `rust/tutor-ui/src/{recording_draft,recording_review}.rs` |
| Display opportunity | `rust/tutor-ui/src/{tutor_stream,tutor_stream_state,tutor_display}.rs`; any new shared display helper is registered here |

Store, context and activity semantics belong to E; HTTP routes and shared
fixtures belong to PM. This branch does not edit those files. Cargo manifests,
lockfiles and release asset/build scripts belong to F. The motion component and
bridge belong to B.

## C2 proposal for E/PM: a separate activity selection transaction

`activity_id` remains a unique activity instance. `activity_kind` is a stable
domain, initially `story`, `curiosity`, `play`, `feelings`, and the existing
`modular_rover` domain if E confirms it. Unknown historical kinds stay unknown;
neither the UI nor the migration infers them from titles or children's words.

Proposed new selection request, for PM/E review:

```http
POST /api/sessions
```

```json
{
  "learner_id": "synthetic-child",
  "resume": false,
  "activity_kind": "story",
  "expected_identity": {
    "namespace": "simulator",
    "learner_id": "synthetic-child",
    "learner_epoch": 0,
    "session_id": "session-before-selection",
    "generation": 4
  }
}
```

Proposed success projection:

```json
{
  "session_id": "session-story-1",
  "learner_id": "synthetic-child",
  "activity_id": "activity-story-1",
  "activity_kind": "story",
  "generation": 0
}
```

A second independent story receives a different session/activity ID and no
implicit continuation permission. The existing explicit continuation transaction
remains responsible for continuation authority. E derives activity guidance from
the kind in application context, separately from child-authored input.

After synthetic transcription and explicit confirmation, use the existing turn
submission shape (the exact nonce is generated once for this attempt):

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
previewing a card submits a teaching turn. Lost submission responses are held for
review; D does not automatically replay a possibly successful submission.

Negative and legacy cases for the eventual PM-owned fixture:

| Input | Required outcome |
| --- | --- |
| Same learner, old expected session/generation after an activity switch | Reject before replacing the session or calling the model |
| Different namespace or learner epoch | Reject; no source or draft crosses profiles |
| Unknown `activity_kind`, translated title, or a complete prompt in that field | Reject without text-based inference |
| `{ "learner_id": "synthetic-child", "resume": true }` from a legacy client | Preserve the existing resume behavior; retain any explicit stored kind |
| Legacy activity with no kind | Readable as unknown; preserve original activity ID and source versions |
| New story without explicit continuation | No recall permission for the preceding story solely because both kinds match |

Compatibility: the baseline session route strictly accepts only `learner_id`
and `resume`; turn submission also rejects unknown fields. D must not send the
proposed fields to that route. Until E/PM freeze and implement the transaction,
the card's stable kind is local UI intent, and the backend continues using its
existing current activity. The UI does not claim it has created a typed story
instance. The full HTTP → Store → context story flow is `WAIT_DEP (E, PM)`.

PM should publish the concrete schema, errors, capability/version discovery,
transaction behavior and fixture commit before D enables this request. E's
chosen schema takes precedence over this draft.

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
