# Learning submissions, questions and recording provenance

E‑01 through E‑03 extend the integrated Store at `011ae88cba0b880bcb41c6d48bdb3986037d6953`. The public request examples and proposed HTTP actions are in [the shared recovery contract](e12_recovery_contract_v2.md). The Store API below is implemented on the E branch. The v1 request shape retains its duplicate-rejection behavior.

## Recover a lost response

D retains the exact original v2 DTO and its nonce while the result is unknown. The read-only status request carries the original six-field identity and `client_submission_id`. The workstation checks its currently selected learner, session, activity and epoch. The Store verifies the original generation against the recorded intent and allows the live generation to have advanced.

| Data | Meaning |
|---|---|
| `submission_id` | Server-assigned identity of this stored input |
| `client_submission_id` | Client nonce, unique within namespace and learner across activity instances, epochs and submission kinds |
| `kind`, `payload_digest` | `turn` or `answer`, with SHA-256 of the original strict DTO |
| `original_generation`, `generation` | Generation at submission and generation of its saved user turn |
| `request_id`, `event_id`, `event_version`, `turn_id` | Server-assigned request and immutable source references |
| `status`, `teaching.state`, `replayed` | Submission fact, current logical teaching state and whether this is a historical success |

A fresh response has `status: accepted` and `replayed: false`. An exact replay returns the same IDs and digest with `replayed: true`. For an answer, teaching state is `not_requested`. For an ordinary turn, the teaching state reflects the current outbox record. The metadata response contains no accepted words, prompt, original transcript or claim token.

The Store computes the digest on UTF-8 encoding of compact JSON with recursively sorted keys. It retains whitespace, Unicode and optional values in the strict DTO. V2 answers send `hint: null` or the complete object `{turn_id,generation,sequence}`. Whole-turn hints use `sequence: null`. For D implementations, the exact sample inputs in the shared contract have these digests.

| Input in shared contract | SHA-256 |
|---|---|
| `story_input_1` | `b8419c551332649cfd47fa5cbe9a38956d407f0fbdbc944712ae4263850c8042` |
| `answer_1` | `e1fe51f16a515c1b0ae093fd8c4178afdc6af05519cfa54f1de7e5a40fc84829` |

A nonce with a different text byte, source/ticket, question/version, revision, hint or speech option conflicts. A changed activity or epoch cannot obtain historical content. `lookup_submission` returns `None` for a missing receipt in the authorized scope. D compares the echoed kind and digest before clearing its draft. A raw withdrawal returns `status: revoked` and retires the affected teaching task. A forgotten summary that only informed the reply leaves the child's independently live submission accepted and retires its teaching task if the final bound context consumed that summary.

## Runtime handoff

1. While holding workstation control, call `replay_turn_submission` or `replay_answer_submission`. An existing success or revoked receipt ends the operation. A new turn first passes nonce, text, scope, current generation, source shape and durable recording-consumption checks.
2. Resolve `typed`, `reviewed_text` or `confirmed_transcript { receipt_id }` through the current workstation recording owner. It verifies the selected space, learner, epoch, session, language and capture generation. The internal `ConfirmedInputSource` supplied to Store has no client deserializer. Only its server-verified voice variant carries original ASR words.
3. Ordinary input calls `commit_turn_submission(&intent, after_cancel, source)`. With `None`, the generation must equal the original generation. With `Some(g)`, cancellation under control must have produced exactly original generation + 1, the same session and the idle state. The transaction rechecks replay and identity, advances to generating, and writes one event, one citing user turn, one receipt, the durable recording-consumption hash if applicable, and one pending outbox row. Explicit answers call `commit_answer_submission(&intent, source)` and write their original answer, user turn, revision facts and receipt at the original generation.
4. The coordinator can wrap new-turn preparation, the Store commit, fast-state checkpoint, provider-run registration and stream creation in the existing outer Store transaction. It propagates inner errors so the entire preparation rolls back. V2 lookup is side-effect free. All low-level write methods recheck conditions in `BEGIN IMMEDIATE`.
5. One worker can transition `pending` to `claimed` via `claim_teaching_task(request_id)`. It must pass the opaque token and its actual final whole/segmented request to `begin_teaching_send(&request, token)`. That transaction revalidates the live input and current generation, registers or verifies the final provider context, and marks the handoff `sending`. Where context preparation or binding fails, the worker can complete its unsent claim as `failed`.
6. `finish_teaching_task(request_id, token, outcome)` accepts `failed` or `cancelled` from an unsent claim. From `sending`, it also accepts `completed` or `unknown`. A completed run and its stored reply can establish completion after the session advances; a withdrawn task rejects the late transition. The runtime reports `unknown` when it cannot establish the outcome of an external send. Receipt replay creates no worker. A single logical task may use C's existing authorized fallback policy.

`recover_teaching_outbox()` runs only when the application has acquired exclusive runtime startup. It recovers completed teaching when both the exact persisted assistant reply and the completed provider run can be verified. For a segmented reply the stored stream must also carry a validated final. Remaining abandoned sends become unknown. It cancels stale unsent work and releases still-valid unsent claims into pending with a new token required. The existing Store startup recovery advances sessions left generating, so unsent work tied to such a stale generation is cancelled. No worker can claim a completed, failed, cancelled, revoked or unknown row. Runtime loss of a volatile recording before SQLite commits requires a new verified recording to make another ASR claim. A lost response after commit can always be checked under the original authorized scope without presenting that recording again.

## Questions and provenance

V2 publishes when no question is open. Replace and close require the exact open event ID and source version. The Store creates a fresh, immutable operator-confirmed question for a replacement and closes the predecessor to new answers in the same transaction. A v1 question registration still opens the new question and preserves the old one in history. Current answers in both versions verify the open question, scope, generation, predecessor and any precise shown hint in the writing transaction.

| Product action | Store operation | Result |
|---|---|---|
| Publish, replace or close | `apply_question_lifecycle(&QuestionLifecycleV2)` | Current source and lifecycle status |
| Browse prior questions | `list_question_history(&QuestionHistoryV2)` | Stable descending publication cursor, 1–32 questions per page and `next_before` |
| Open a historical question | `learning_question_detail(&QuestionDetailV2)` | Exact prompt, its latest 32 attempts, replacement/closure status and availability |
| Read an answer | `learner_answer_evidence(lid,sid,event_id)` | Verified answer, revision relation and exact whole/segment display evidence |

A missing or withdrawn hint leaves the help level unknown. The detail projection returns independently live answer originals under `originals_without_context` when their earlier interpretation cannot be reconstructed. The referenced source still controls the ability to review, quote or use each word. An unavailable prompt, hint or predecessor cannot authorize a new answer linked to some other question. `knowledge_revision` and `transcript_correction` remain separate. The accepted text of a correction becomes the current answer, while the original remains traceable as a prior attempt.

V2 public input rejects client transcripts, server request IDs, unknown origin grades and extra fields. Reviewed/mixed drafts have `input_source: reviewed_text`. Only an authenticated completed recording can yield `asr_confirmed`. Its raw transcript stays on the local source event. The normal context and background evidence projection use accepted words. Legacy answer event schema `answer_record_version: 1` and v1 learner-statement source tags remain readable independently of the new submission protocol version.

## Database and errors

`migrate_question_lifecycle` follows the v1 question/answer migration. It populates `question_lifecycle_v2` in original registration order. Only the last live v1 question for an activity can remain open. Reopening does not revive a closed question or rewrite old answer events. An orphan or cross-owner source can abort the migration transaction for diagnosis and repair.

`migrate_submission_receipts` creates `submission_receipts_v2` and `teaching_outbox_v2`. An old v1 request has no invented success or recording-consumption receipt. New receipt rows store the payload digest and live references. Constraints and scope checks guard learner/activity ownership, role, source type, event version, request ID, generation and exact source-to-turn evidence. Withdrawal invalidates related receipts and teaching claims in the graph transaction. Deleting an entire profile also removes the receipt rows, their hashes and teaching rows.

`Store::submission_conflict(&error)` gives a versioned machine-readable code. The route adapter can send HTTP 409 for the following conflicts.

| Code | Meaning |
|---|---|
| `submission_payload_conflict` | The nonce already belongs to a different full intent |
| `submission_scope_unavailable`, `submission_generation_changed` | The selected scope or required original/current generation does not match |
| `recording_receipt_used`, `input_origin_mismatch` | A distinct intent already consumed the ticket or its verified source differs |
| `submission_source_unavailable` | A supposedly live fact fails its source/turn proof |
| `teaching_claim_unavailable`, `teaching_transition_unavailable` | The worker lacks the live right to hand off or finish the task |
| `question_not_current`, `question_already_open`, `question_unavailable` | The requested question transition or historical source is unavailable |

## Reproduction

Run from the repository root with the locked Rust toolchain and native build dependencies.

```sh
cargo test --locked -p ai-tutor --test submission_receipts --test question_lifecycle --test answer_sources_v2
cargo test --locked -p ai-tutor --test learner_answer --test request_context --test e12_migration
cargo test --locked -p ai-tutor --lib published_utf8_dto_examples_match_the_independently_computed_sha256
```

The tests use temporary file-backed SQLite databases, two concurrent writers/claimers, real context construction and durable Store recovery. They exercise failed writes, nonce/digest conflicts, withdrawn inputs and consumed summaries, source isolation, immutable questions, pagination, mixed/reviewed text, raw transcript exclusion and two independent SHA-256 fixtures. The test ASR string is synthetic and supplied directly at the trusted Store boundary. Workstation ticket ownership, route dispatch, provider transport, UI recovery and actual microphone or model behavior require their respective integration evidence.
