# E v1.2 recovery increment · proposal v2

Base: `011ae88cba0b880bcb41c6d48bdb3986037d6953`.
Owner: E. PM owns route integration and freezing; D owns client persistence and UI;
C owns the server recording ticket and actual provider lifecycle.

This proposal extends the frozen C2/C3 contracts in
`docs/coordination/v1.2/02_FROZEN_CONTRACTS.md`. Existing v1 inputs remain
identifiable and keep their existing semantics. In particular, rejection of a
duplicate v1 request is not advertised as successful response replay. The new
behavior is enabled only for strict `schema_version: 2` DTOs and a matching
capability advertisement. PM integrates version dispatch into the existing
turns, answers, questions and forget/commit routes.

## Submission identity and payload

`identity` has the existing six C3 fields. Its generation is the generation
before the logical submission. Exact successful replay checks the original
scope and payload before checking a consumed recording ticket or applying a new
generation requirement. The selected namespace, learner, epoch, session and
activity must still match. A historical success never authorizes another model
start, another answer or another audio owner.

Ordinary input, on `POST /api/sessions/{sid}/turns`:

```json
{
  "schema_version": 2,
  "identity": {
    "namespace": "simulator", "learner_id": "sim_child",
    "session_id": "session_story", "activity_id": "activity_story",
    "learner_epoch": 0, "generation": 7
  },
  "client_submission_id": "story_input_1",
  "text": " 让小鲸鱼去找月亮\n",
  "input_origin": {"kind": "typed"},
  "auto_speak": false
}
```

Explicit answer, on `POST /api/learning/answers`:

```json
{
  "schema_version": 2,
  "identity": {
    "namespace": "simulator", "learner_id": "sim_child",
    "session_id": "session_math", "activity_id": "activity_math",
    "learner_epoch": 0, "generation": 3
  },
  "client_submission_id": "answer_1",
  "question": {"event_id": "question_1", "event_version": 1},
  "text": " 2/5 ",
  "input_origin": {"kind": "confirmed_transcript", "receipt_id": "recording_server_1"},
  "revision": {"kind": "initial"},
  "hint": null
}
```

`input_origin` is strictly `typed`, `reviewed_text`, or
`confirmed_transcript` with a server-issued `receipt_id`. A public request has
no `transcript`, server `request_id`, claim token, or arbitrary source grade.
The workstation resolves the current completed recording under its control
lock. The Store records the verified raw transcript locally, accepted words
separately, and a unique recording-consumption binding. Mixed/transferred drafts
use `reviewed_text`. Explicit answers create no teaching task.

The receipt stores identifiers, versions and a SHA-256 of the complete strict
DTO serialized as canonical JSON: recursively sorted object keys, UTF-8,
no insignificant JSON whitespace, no normalization or trimming of string
values. It does not store another copy of the original words. A server
`submission_id` identifies the record; `client_submission_id` remains the
client nonce; `request_id` is server-assigned.

| Attempt | Result |
|---|---|
| Same nonce, original scope, identical complete payload | Return original accepted metadata, `replayed: true`; no extra event, turn or task |
| Same nonce, changed text, question, source ticket, speech option or scope | Structured conflict; no side effects |
| Success advanced generation, response lost | Original identity can read the success; it does not request another generation |
| Raw input later withdrawn | Return `status: revoked` metadata; no original body and no dispatch |
| Only a consumed summary/hint was removed | Preserve independently valid input receipt; invalidate its affected teaching task or interpretation |
| Another profile/epoch selected | Reject scope or epoch; disclose no old body |

Proposed read-only status action: `POST /api/learning/submissions/status`.
It accepts `SubmissionLookupV2={schema_version:2,identity,client_submission_id}`.
Return original IDs, kind, payload digest, original/result generations, current
receipt status and teaching state. No match is `status: not_found`, not a claim
that a different intent succeeded. D compares the receipt with its stored intent
before clearing its pending draft. D removes any revoked local body and does
not change the nonce to silently resubmit it.

## Logical teaching task and provider uncertainty

An ordinary turn atomically creates its source, user turn, receipt and pending
teaching outbox entry. A unique claim token authorizes one worker. Immediately
before provider handoff, `begin_teaching_send(&request, token)` revalidates the
actual final context and transitions `claimed` to `sending` in one transaction.

The states are `pending`, `claimed`, `sending`, `completed`, `failed`,
`cancelled`, `unknown`, and `revoked`. Preparation failure before handoff can be
`failed`; a provider error that cannot establish whether a request ran is
`unknown`. Recovery of a potentially sent request does not automatically resend.
An exclusive startup recovery can release a still-valid unsent claim; invalid
unsent tasks are cancelled. It must not run merely because another SQLite
connection opens. A known successful reply is distinct from its later text or
audio delivery. Cancellation is distinct from actual engine termination.

One outbox entry means one logical teaching task. C's authorized fallback stays
within that task and its existing budget. This protocol does not assert that an
external provider performed inference exactly once.

## Question lifecycle

The same questions endpoint accepts `QuestionLifecycleV2`:
`{schema_version:2,identity,operation}`. Operations are
`{kind:publish,text}`, `{kind:replace,question:{event_id,event_version},text}`,
or `{kind:close,question:{event_id,event_version}}`.
Replacement preserves the old question and its answers; closing does not erase
history. A stale current question cannot be silently replaced or answered as
the new question. Detail binds an exact source and version. History is bounded
with a stable cursor and a limit from 1 to 32.

Proposed read actions `/api/learning/questions/history` and `/detail` accept
`QuestionHistoryV2={schema_version:2,identity,before,limit}` and
`QuestionDetailV2={schema_version:2,identity,question}` respectively. Missing
help evidence remains `unknown`; no independent success or mastery is inferred.

## Forget confirmation receipt

The existing `POST /api/learning/forget/commit` accepts a v2 variant:

```json
{
  "schema_version": 2,
  "confirmation_id": "forget_confirm_1",
  "identity": {
    "namespace": "simulator", "learner_id": "sim_child",
    "session_id": "session_story", "activity_id": "activity_story",
    "learner_epoch": 0, "generation": 9
  },
  "mode": "withdraw_source",
  "target_id": "event_input_1",
  "preview_digest": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
}
```

The digest above is only a shape example: a real commit must return the exact
digest obtained from preview. The new `confirmation_id` and full original
payload bind the success receipt in the same transaction as withdrawal. A
metadata-only result records `committed`, `generation_after`, `replayed` and the
actual impact IDs. It contains no withdrawn source/summary body.

Read-only `/api/learning/forget/status` accepts the same original DTO. Same
intent replay is `status: committed`; another tab's different confirmation ID
does not acquire that success. If there is no matching receipt, status is
`not_found`. A disappeared target alone is not proof of this intent's success.
An old replay does not perform runtime cancellation a second time.

New structured conflict codes include `confirmation_payload_mismatch`,
`confirmation_scope_changed`, `generation_changed`, and
`impact_limit_exceeded`. Existing `stale_preview` and `target_unavailable`
remain identifiable. A graph exceeding the explicit capacity is rejected, not
truncated and described as complete. Repreview always requires new review of
the changed scope.

## Ownership, compatibility and verification

E implements Store migrations, strict DTOs, Workstation helpers, model-facing
projection, directed invalidation and tests. PM owns production route/version
dispatch and capability advertisement; C owns recording/provider/media cleanup;
D owns pending client copies. The handoff supplies applicable patches and real
SQLite/workstation tests. Existing public v1 responses are retained.

Required regressions: two connections/one nonce, lost response and restart,
same nonce with changed content/ticket, old generation success lookup, two tabs
with distinct confirmation IDs, input accepted then withdrawn, no reply yet
but final context consumed a removed summary, late provider/index/job writes,
and independent original words surviving unrelated summary erasure. Real model,
browser and device evidence is reported separately.
