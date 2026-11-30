# Explicit learner answers · E proposal v1

This proposal extends the Store activity model from base `300de384424175f809d2a4b5b2679971e5176342`. PM and D own the HTTP contract and visible UI. The field examples below describe the Rust Store entry points.

## Recording a question and answer

`Store::record_learning_question(&QuestionIntent)` registers an operator-authored or operator-confirmed question as a versioned `teacher_setting` source. In the simulator the source grade is `simulated`. The response carries `event_id`, `event_version` and exact question text. Recording a question says nothing about its delivery. Each explicit question creation produces a new question.

```json
{
  "identity": {
    "namespace": "real", "learner_id": "learner_demo", "learner_epoch": 0,
    "session_id": "session_demo", "activity_id": "activity_demo", "generation": 4
  },
  "text": "1/2 + 1/3 等于多少？"
}
```

`Store::record_learner_answer(&AnswerIntent)` checks the namespace, learner, epoch, session, instance and generation in a single transaction. Identity must match the latest active session for that learner. PM also checks the Workstation's globally selected identity while holding the control lock. The first answer is an explicit action in response to the named question. An ordinary tutor submission keeps its existing `learner_statement` classification.

```json
{
  "identity": {
    "namespace": "real", "learner_id": "learner_demo", "learner_epoch": 0,
    "session_id": "session_demo", "activity_id": "activity_demo", "generation": 4
  },
  "request_id": "answer-demo-1",
  "question": {"event_id": "question_demo", "event_version": 1},
  "text": "2/5",
  "input": {"kind": "typed"},
  "revision": {"kind": "initial"},
  "hint": null
}
```

The transaction writes one `learner_answer` event, its exact citing user turn, and a binding to the question/version and activity. It returns the same source-backed record exposed by `learner_answer_evidence`. A duplicate server request ID is rejected. When confirmation delivery is uncertain, the caller checks the known question history before making another submission. There is no general tutor replay contract.

```json
{
  "identity": {
    "namespace": "real", "learner_id": "learner_demo", "learner_epoch": 0,
    "session_id": "session_demo", "activity_id": "activity_demo", "generation": 5
  },
  "request_id": "answer-demo-2",
  "question": {"event_id": "question_demo", "event_version": 1},
  "text": "5/6",
  "input": {"kind": "typed"},
  "revision": {
    "kind": "knowledge_revision",
    "previous": {"event_id": "answer_demo_1", "event_version": 1}
  },
  "hint": {"turn_id": "assistant_demo", "generation": 4, "sequence": null}
}
```

A later submission links to the latest answer for that same question and its exact source version. Initial and revised answers remain in order. `input: {"kind":"asr_confirmed","transcript":"原始转写"}` stores the accepted answer text and original transcript separately. A later `revision.kind="transcript_correction"` links to the immediately preceding ASR-derived answer. It carries no new hint or knowledge assessment. Manual recording-ticket and explicit send confirmation belong to the existing D/PM input boundary.

## Delivery and interpretation

| Evidence supplied | Recorded result |
|---|---|
| Initial 2/5 with no bound receipt | Exact original answer, support `unknown`, assessment `ungraded` |
| Whole hint with a real `shown` transition followed by a 5/6 revision | Exact hint text and turn/generation, prior answer ID/version and 5/6 verbatim, support `hinted` |
| Streamed hint with `sequence: 1` | Only the named, acknowledged segment is quoted |
| ASR wording correction | The prior submission and corrected transcription are linked separately from a knowledge revision |

The explicit answer action identifies which delivered text to bind as the hint. `hinted` records that this text had a display receipt before this answer. Use or comprehension of the hint and mathematical correctness remain unassessed. The receipt must cite this question or the preceding answer, belong to the same learner and instance, and have the supplied generation. A revision requires a display after the previous answer turn. For example, a hint may have been generated before 2/5 and displayed afterwards. The Store records the latest answer ID for the cited question at actual acknowledgement to distinguish these orders. Whole-turn evidence uses a recorded text-display transition. Audio status alone provides no such transition. Segmented replies must identify an acknowledged sequence. Receipts begin with this migration and explicit question workflow.

Requests with a stale epoch/generation, another owner or instance, a missing/revised source, a pre-answer or unacknowledged revision hint, a guessed hint without a citation, or the wrong source version fail before an answer is committed. The request types reject unknown fields and unrecognized variants. An invalid example is a revision of the first sample that supplies `"hint":{"turn_id":"assistant_demo","generation":4,"sequence":2}` while only sequence 1 has been shown.

## Review, recall and parent reads

Use `Store::learner_answer_history(learner_id, session_id, &question_ref)` for a parent-compatible chronological projection of the latest 32 attempts. `has_older` identifies longer histories and `unavailable_attempts` counts attempts within that window whose dependencies no longer validate. Use `learner_answer_evidence(learner_id, session_id, event_id)` for a single record. The projection exposes question and answer sources/versions, input origin, revision relationship and verified hint text. It omits raw ASR. The current parent-digest v1 wire schema remains separately owned and the visible question-history route requires PM/D integration.

For a current structured answer, `build_context` keeps the accepted words in `user_input`. Its internal `learning_answer` projection marks verified evidence with `status="verified"`, references those words through `answer_content_reference`, and includes the question, prior answer, actual displayed hint, verified support and `assessment="ungraded"`. The reply may cite the verified question and previous submission even after both have left recent history. Their versioned entries in `context.evidence` reference the corresponding verbatim text. The Store reads those sources and the relationship in the same transaction. When a source, version, prior submission or display receipt becomes unavailable, it retains the accepted words and supplies `status="unavailable"` with the event ID and ungraded assessment. If the graph with its citation entries exceeds the model context budget, it supplies `status="omitted_budget"`. Raw source projections exclude derived support. These fields describe teaching context inside the application.

`Store::learner_answer_candidate(learner_id, session_id, event_id)` supplies a canonical `concept_evidence` candidate with source IDs/versions, verbatim answer quote, support and neutral importance defaults. Reviewers can promote it through the existing candidate pipeline. For example a 5/6 revision records the 2/5 previous text, 5/6 accepted text and verified hint-display condition. It carries no claim that either answer is correct. If a full canonical fact exceeds the memory-size budget, full original records remain available in history.

For structured sources, free-text candidates such as “最初独立答对了 5/6” stay ineligible even if all quoted words, source IDs, versions and support metadata are otherwise valid. The teacher's question alone cannot establish any learner response, preference or progress. Canonical candidates cite the learner's actual answer, which has a separately verified question link. Candidate staging, promotion and the foreground memory writer share the provenance check. Existing unstructured historical sources keep their previous policy. No migration reclassifies ordinary chat or manufactures older answer/hint relationships.

The tutor can cite an explicit question or answer in a reply. If a model candidate cites either to update a session goal, stage, reported result, pending step or temporary help preference, `tutor::apply_reply` counts the candidate as rejected. The existing checkpoint and the verified answer history retain their respective facts.

Answer-backed memory reads and embedding admission revalidate the question, previous answer versions, citing user turns and exact delivered hint. Withdrawing a dependency makes linked derivatives ineligible while unselected raw answer statements remain available. Side tables keep IDs, versions, order and a digest of the bound hint. Source text stays in the existing events and turns. Full erasure removes the answer and receipt sidecars for deleted sources.

`Store::correct_memory` rejects free-form edits to a summary backed by a structured answer, including summaries with a registered transitive dependency on that evidence. The original submitted events and learner epoch survive a rejected edit. Record a changed answer with an explicit `knowledge_revision` or `transcript_correction` to preserve what the learner submitted and when.

## PM and D handoff

PM can parse these strict request types in authenticated actions, recheck the current Workstation identity and call the Store primitives. D needs an explicit question/answer affordance, the selected question source/version, the accepted input origin, the prior answer identity for revisions and real visible receipt identifiers. A shared JSON/endpoint freeze, UI/browser delivery, real speech recognition and provider inference are separate integration tests.
