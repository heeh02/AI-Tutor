use ai_tutor::store::{
    AnswerIdentity, AnswerInput, AnswerIntent, AnswerRevision, AnswerSourceRef, HintReceiptRef,
    QuestionDetailV2, QuestionHistoryV2, QuestionIntent, QuestionLifecycleV2, QuestionOperationV2,
    Store, s,
};
use anyhow::Result;
use serde_json::{Value, json};

struct Lesson {
    dir: tempfile::TempDir,
    store: Store,
    id: AnswerIdentity,
}
impl Lesson {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("questions.db"), "simulator")?;
        let learner = store.create_learner("Synthetic", "zh", "guided")?;
        let session = store.create_session_with_kind(s(&learner, "learner_id"), "curiosity")?;
        let id = AnswerIdentity {
            namespace: "simulator".into(),
            learner_id: s(&learner, "learner_id").into(),
            session_id: s(&session, "session_id").into(),
            activity_id: s(&session, "activity_id").into(),
            learner_epoch: 0,
            generation: 0,
        };
        Ok(Self { dir, store, id })
    }
    fn operate(&self, operation: QuestionOperationV2) -> Result<Value> {
        self.store.apply_question_lifecycle(&QuestionLifecycleV2 {
            schema_version: 2,
            identity: self.id.clone(),
            operation,
        })
    }
    fn detail(&self, question: &AnswerSourceRef) -> Result<Value> {
        self.store.learning_question_detail(&QuestionDetailV2 {
            schema_version: 2,
            identity: self.id.clone(),
            question: question.clone(),
        })
    }
    fn answer(
        &self,
        question: &AnswerSourceRef,
        rid: &str,
        text: &str,
        revision: AnswerRevision,
        hint: Option<HintReceiptRef>,
    ) -> Result<Value> {
        self.store.record_learner_answer(&AnswerIntent {
            identity: self.id.clone(),
            request_id: rid.into(),
            text: text.into(),
            question: question.clone(),
            input: AnswerInput::Typed {},
            revision,
            hint,
        })
    }
}
fn reference(row: &Value) -> AnswerSourceRef {
    AnswerSourceRef {
        event_id: s(row, "event_id").into(),
        event_version: row["event_version"].as_i64().unwrap(),
    }
}

#[test]
fn replacing_identical_prompts_then_closing_preserves_original_answers_and_blocks_stale_writes()
-> Result<()> {
    let f = Lesson::new()?;
    let words = "  ½ + ⅓ 等于什么？🧮\n";
    let first = f.operate(QuestionOperationV2::Publish { text: words.into() })?;
    let old = reference(&first["question"]);
    let original = f.answer(&old, "initial", " 2/5 ", AnswerRevision::Initial {}, None)?;
    assert_eq!(original["support_level"], "unknown");
    let hint_turn = f.store.add_turn(
        &f.id.session_id,
        "math-hint",
        0,
        "assistant",
        "观察两个分母",
        "generated",
        std::slice::from_ref(&old.event_id),
    )?;
    let hint = HintReceiptRef {
        turn_id: hint_turn.clone(),
        generation: 0,
        sequence: None,
    };
    let revision = AnswerRevision::KnowledgeRevision {
        previous: reference(&original),
    };
    assert!(
        f.answer(
            &old,
            "correct",
            "  5/6\n",
            revision.clone(),
            Some(hint.clone())
        )
        .is_err()
    );
    f.store.acknowledge(&f.id.session_id, &hint_turn, "shown")?;
    let corrected = f.answer(&old, "correct", "  5/6\n", revision, Some(hint))?;
    assert_eq!(corrected["support_level"], "hinted");
    assert_eq!(
        corrected["previous_answer"]["event_id"],
        original["event_id"]
    );
    let replaced = f.operate(QuestionOperationV2::Replace {
        question: old.clone(),
        text: words.into(),
    })?;
    let current = reference(&replaced["question"]);
    assert_ne!(old.event_id, current.event_id);
    assert_eq!(
        f.detail(&old)?["lifecycle"]["replaced_by"],
        current.event_id
    );
    assert_eq!(f.detail(&old)?["question"]["text"], words);
    assert_eq!(f.detail(&old)?["attempts"][0]["answer_text"], " 2/5 ");
    assert_eq!(f.detail(&old)?["attempts"][1]["answer_text"], "  5/6\n");
    assert_eq!(f.detail(&old)?["can_answer"], false);
    assert!(
        f.answer(
            &old,
            "stale",
            "x",
            AnswerRevision::KnowledgeRevision {
                previous: reference(&corrected)
            },
            None
        )
        .is_err()
    );
    assert!(
        f.answer(
            &current,
            "cross-question",
            "x",
            AnswerRevision::KnowledgeRevision {
                previous: reference(&corrected)
            },
            None
        )
        .is_err()
    );
    assert!(
        f.operate(QuestionOperationV2::Close {
            question: old.clone()
        })
        .is_err()
    );
    assert!(
        f.operate(QuestionOperationV2::Publish {
            text: "并发覆盖".into()
        })
        .is_err()
    );
    assert_eq!(f.detail(&current)?["attempts"], json!([]));
    let newest = f.answer(
        &current,
        "new-answer",
        "不同答案",
        AnswerRevision::Initial {},
        None,
    )?;
    assert_eq!(newest["question"]["event_id"], current.event_id);
    f.operate(QuestionOperationV2::Close {
        question: current.clone(),
    })?;
    assert!(f.store.current_learning_question(&f.id)?["question"].is_null());
    assert_eq!(f.detail(&current)?["lifecycle"]["status"], "closed");
    assert!(
        f.answer(
            &current,
            "closed-answer",
            "另答",
            AnswerRevision::KnowledgeRevision {
                previous: reference(&newest)
            },
            None
        )
        .is_err()
    );
    let count: i64 =
        f.store
            .db
            .query_row("SELECT count(*) FROM learner_answer_records", [], |r| {
                r.get(0)
            })?;
    assert_eq!(count, 3);
    Ok(())
}

#[test]
fn when_a_displayed_hint_is_lost_only_the_surviving_original_appears_as_uninterpreted() -> Result<()>
{
    let f = Lesson::new()?;
    let q = reference(
        &f.operate(QuestionOperationV2::Publish {
            text: "原题".into(),
        })?["question"],
    );
    let first = f.answer(&q, "first", "原答", AnswerRevision::Initial {}, None)?;
    let tid = f.store.add_turn(
        &f.id.session_id,
        "hint",
        0,
        "assistant",
        "随后被撤回的提示",
        "generated",
        std::slice::from_ref(&q.event_id),
    )?;
    f.store.acknowledge(&f.id.session_id, &tid, "shown")?;
    let next = f.answer(
        &q,
        "next",
        "修订的原话",
        AnswerRevision::KnowledgeRevision {
            previous: reference(&first),
        },
        Some(HintReceiptRef {
            turn_id: tid.clone(),
            generation: 0,
            sequence: None,
        }),
    )?;
    assert_eq!(next["support_level"], "hinted");
    f.store
        .db
        .execute("DELETE FROM turns WHERE turn_id=?", [tid])?;
    let detail = f.detail(&q)?;
    assert_eq!(detail["attempts"].as_array().unwrap().len(), 1);
    assert_eq!(detail["unavailable_attempts"], 1);
    assert_eq!(
        detail["originals_without_context"][0]["event_id"],
        next["event_id"]
    );
    assert_eq!(
        detail["originals_without_context"][0]["answer_text"],
        "修订的原话"
    );
    assert_eq!(
        detail["originals_without_context"][0]["support_level"],
        "unknown"
    );
    assert_eq!(detail["can_answer"], false);
    assert!(!detail.to_string().contains("随后被撤回的提示"));
    Ok(())
}

#[test]
fn bounded_history_pages_bind_exact_versions_and_do_not_shift_after_a_new_publication() -> Result<()>
{
    let f = Lesson::new()?;
    let mut ids = Vec::new();
    for i in 0..7 {
        let question = f.store.record_learning_question(&QuestionIntent {
            identity: f.id.clone(),
            text: format!(" 第{i}题\n"),
        })?;
        ids.push(s(&question, "event_id").to_owned());
    }
    let mut page = QuestionHistoryV2 {
        schema_version: 2,
        identity: f.id.clone(),
        limit: 3,
        before: None,
    };
    let first = f.store.list_question_history(&page)?;
    let mut captured: Vec<_> = first["questions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| s(row, "event_id").to_owned())
        .collect();
    assert_eq!(first["questions"][0]["status"], "open");
    page.before = first["next_before"].as_i64();
    f.store.record_learning_question(&QuestionIntent {
        identity: f.id.clone(),
        text: "分页期间的新题".into(),
    })?;
    for expected in [3, 1] {
        let next = f.store.list_question_history(&page)?;
        let rows = next["questions"].as_array().unwrap();
        assert_eq!(rows.len(), expected);
        captured.extend(rows.iter().map(|row| s(row, "event_id").to_owned()));
        page.before = next["next_before"].as_i64();
    }
    assert!(page.before.is_none());
    ids.reverse();
    assert_eq!(captured, ids);
    assert!(
        f.detail(&AnswerSourceRef {
            event_id: captured[4].clone(),
            event_version: 99
        })
        .is_err()
    );
    page.identity.learner_epoch = 1;
    assert!(f.store.list_question_history(&page).is_err());
    page.identity = f.id.clone();
    page.limit = 33;
    assert!(f.store.list_question_history(&page).is_err());
    Ok(())
}

#[test]
fn migrating_registered_v1_questions_backfills_once_and_never_reopens_a_closed_predecessor()
-> Result<()> {
    let f = Lesson::new()?;
    let old = reference(&f.store.record_learning_question(&QuestionIntent {
        identity: f.id.clone(),
        text: "旧原题".into(),
    })?);
    let latest = reference(&f.store.record_learning_question(&QuestionIntent {
        identity: f.id.clone(),
        text: "最终登记题".into(),
    })?);
    // Remove exactly the v2 projection to recreate a database with just its actual v1 question registrations.
    f.store.db.execute_batch("DROP TRIGGER question_lifecycle_binding_v2;
        DROP TRIGGER question_lifecycle_source_removed_v2; DROP TRIGGER question_lifecycle_source_changed_v2;
        DROP TABLE question_lifecycle_v2;")?;
    let Lesson { dir, store, id } = f;
    drop(store);
    let path = dir.path().join("questions.db");
    let store = Store::open(&path, "simulator")?;
    assert_eq!(
        store.current_learning_question(&id)?["question"]["event_id"],
        latest.event_id
    );
    let hist = store.list_question_history(&QuestionHistoryV2 {
        schema_version: 2,
        identity: id.clone(),
        before: None,
        limit: 10,
    })?;
    assert_eq!(hist["questions"][1]["event_id"], old.event_id);
    assert_eq!(hist["questions"][1]["status"], "replaced");
    store.apply_question_lifecycle(&QuestionLifecycleV2 {
        schema_version: 2,
        identity: id.clone(),
        operation: QuestionOperationV2::Close { question: latest },
    })?;
    drop(store);
    let store = Store::open(&path, "simulator")?;
    assert!(store.current_learning_question(&id)?["question"].is_null());
    let count: i64 = store
        .db
        .query_row("SELECT count(*) FROM question_lifecycle_v2", [], |r| {
            r.get(0)
        })?;
    assert_eq!(count, 2);
    Ok(())
}
