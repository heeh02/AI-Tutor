# E / C2 activity selection and learner input — proposal v1

Base: `300de384424175f809d2a4b5b2679971e5176342`.

Status: **PROPOSED / WAIT_DEP PM freeze and D compatibility review**. The task pack's
`09_CONTRACTS_AND_OWNERSHIP.md` fixes the business semantics at PM decision v0.1,
but does not freeze JSON fields or endpoints. This document is an E-owned proposal;
it does not register a new production route or claim a PM contract SHA.

## Behavior and ownership

`activity_id` remains a unique activity instance. `activity_kind` is one of
`conversation`, `story`, `curiosity`, `play`, `feelings`, `modular_rover` for new
explicit choices. Legacy sessions without an authoritative binding read as
`unknown`; `unknown` is not a selectable card. Titles, user text and the old fixed
memory scope do not establish a session's kind. Two story instances remain
isolated unless the existing explicit continuation chain authorizes recall.

E owns Store, additive SQLite metadata and source/recall semantics. D owns card
selection, draft/ASR confirmation and delivery UI. PM owns `server.rs` routing and
submit wiring. No manifests or dependencies change.

## Start activity: proposed `POST /api/activities/start`

Valid request (all fields required; reject unknown fields):

```json
{
  "namespace": "real",
  "learner_id": "learner_synthetic",
  "learner_epoch": 0,
  "expected_current_session_id": "session_previous",
  "expected_generation": 3,
  "client_submission_id": "start_story_001",
  "activity_kind": "story"
}
```

The caller captures all identity fields from the same current state. IDs are
bounded, generations/epochs are nonnegative, and the stable submission ID is
retained until the result is known. E's `ActivityStartIntent` is the exact typed
shape. `Store::activity_start_replay(&intent)` is read-only preflight. Only a
validated fresh intent permits the Workstation's existing cancellation. Then
`Store::start_activity(&intent, generation_after_cancel)` requires exactly one
generation increment and atomically finishes the old instance, creates/binds the
new one, and persists the receipt. A replay returns the same active instance
without cancelling again. It cannot revive a finished/deleted/abandoned instance
or cross a learner epoch, namespace or owner.

Response shape (session contains the usual Store projection):

```json
{
  "namespace": "real",
  "learner_id": "learner_synthetic",
  "learner_epoch": 0,
  "session_id": "session_new",
  "activity_id": "activity_new",
  "activity_kind": "story",
  "client_submission_id": "start_story_001",
  "replayed": false,
  "session": {"session_id": "session_new", "activity_kind": "story"}
}
```

Invalid examples and expected behavior:

| Mutation of the valid request | Result |
|---|---|
| `activity_kind: "互动故事"`, `"unknown"`, empty or unregistered kind | Reject before cancellation or writes |
| String/null generation, missing identity field, extra field | Strict parsing rejection |
| Old session/generation, other learner/namespace/epoch | Reject before cancellation or writes |
| Same submission ID with another kind or original identity | Conflict; no second instance |
| Exact retry while committed instance remains current | Same session/activity, `replayed: true`, no cancellation |
| Retry after another activity or profile became current | Reject; never reselect the old result |
| Transaction failure while creating metadata/receipt | Roll back new instance and finishing writes |

The existing `POST /api/sessions` is unchanged until PM integrates the proposal.
It can read/resume known or legacy sessions; its old requests do not infer a
kind. `Store::create_session(lid)` remains the untyped compatibility primitive.
`create_session_with_kind(lid, kind)` is an internal/bootstrap primitive, not an
alternative HTTP path that bypasses caller identity checks. Explicit continuation
inherits its selected source's trustworthy kind, including `unknown`.

## Learner input and application guidance

Activity guidance is server-owned context derived from the selected kind. It
does not become a child event or user turn. Example accepted words are exactly
`让小鲸鱼去找月亮`, whether the UI language is Chinese or English.

E provides the atomic Store primitive:

```rust
record_confirmed_learner_input(
    learner_id, session_id, generation, request_id, text,
    ConfirmedInputSource::AsrConfirmed { transcript: original_transcript },
)
```

`ConfirmedInputSource::Typed` is the other supported input source. The primitive
checks the current Store identity/generation, inserts one `learner_statement`
event and one user turn referencing it, and returns event/turn IDs. ASR original
transcript and accepted text are separate fields in the same source content;
accepted text is preserved verbatim. Ordinary input remains a statement and does
not establish an answer, mastery or independent success. The primitive rejects
duplicate server request IDs; it does not introduce cross-retry tutor replay.

D must retain an existing draft until the user chooses retain, replace or append.
Manual transcription is visible/editable before send. Unknown submission results
are retained for checking, without automatic resubmission. Continuous speech keeps
its existing explicitly enabled behavior. PM/D must freeze any new turn HTTP
fields and recording-ticket validation together; this proposal does not make the
old strict turn route accept new keys.

## Migration and compatibility

Add separate session-kind and start-receipt tables; preserve the sessions/events/
turns/memories layouts, IDs, source versions and continuation links. Do not backfill
legacy kinds from text or the historical fixed `modular_rover` scope. Typed memory
writes derive their domain from live source lineage; kind never grants recall.
Current instance, explicit selected ancestors and separately authorized persistent
preferences remain the only session recall routes. Namespace/owner checks remain.

New typed non-rover activities do not demand rover inventory. Existing legacy
unknown state remains readable. Parent-facing titles derive from trustworthy kind;
child words stay verbatim and generated/displayed replies never imply mastery.

## Validation and handoff

Tests cover actual Store/SQLite and `build_context`: story input, repeated starts,
stale identities, a second independent story, explicit continuation, cross-owner
and namespace rejection, legacy reopen twice, source versions, and rollback.
The Workstation method is tested directly with synthetic data; PM must add the
route arm and D must consume the frozen request before HTTP/browser acceptance.
No browser visibility, ASR quality, Windows or model inference is inferred from
these tests. Final commands, results, base/head and the minimal PM wiring patch
are recorded separately in E's handoff.
