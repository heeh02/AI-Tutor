//! Explicit answers and correction histories with real SQLite, Store and teaching context.
use ai_tutor::{
    context::build_context,
    store::{
        AnswerIdentity, AnswerInput, AnswerIntent, AnswerRevision, AnswerSourceRef,
        ConfirmedInputSource, HintReceiptRef, MemoryJobLimits, QuestionIntent, Store, s,
    },
};
use anyhow::Result;
use serde_json::{Value, json};

fn reference(row: &Value) -> AnswerSourceRef {
    AnswerSourceRef {
        event_id: s(row, "event_id").into(),
        event_version: row["event_version"].as_i64().unwrap(),
    }
}

struct Lesson {
    _dir: tempfile::TempDir,
    store: Store,
    id: AnswerIdentity,
    question: AnswerSourceRef,
}
impl Lesson {
    fn new(namespace: &str) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("answers.db"), namespace)?;
        let learner = store.create_learner("合成学习档案", "zh", "guided")?;
        let session = store.create_session_with_kind(s(&learner, "learner_id"), "curiosity")?;
        let id = AnswerIdentity {
            namespace: namespace.into(),
            learner_id: s(&learner, "learner_id").into(),
            session_id: s(&session, "session_id").into(),
            activity_id: s(&session, "activity_id").into(),
            learner_epoch: 0,
            generation: 0,
        };
        let question = store.record_learning_question(&QuestionIntent {
            identity: id.clone(),
            text: "1/2 + 1/3 等于多少？".into(),
        })?;
        Ok(Self {
            _dir: dir,
            store,
            id,
            question: reference(&question),
        })
    }
    fn intent(&self, request: &str, words: &str) -> AnswerIntent {
        AnswerIntent {
            identity: self.id.clone(),
            request_id: request.into(),
            question: self.question.clone(),
            text: words.into(),
            input: AnswerInput::Typed {},
            revision: AnswerRevision::Initial {},
            hint: None,
        }
    }
    fn hint(&self, words: &str, cites: &[String]) -> Result<HintReceiptRef> {
        let tid = self.store.add_turn(
            &self.id.session_id,
            "math-hint",
            self.id.generation,
            "assistant",
            words,
            "generated",
            cites,
        )?;
        Ok(HintReceiptRef {
            turn_id: tid,
            generation: self.id.generation,
            sequence: None,
        })
    }
}

#[test]
fn fraction_revision_keeps_the_original_and_only_persists_verifiable_answer_facts() -> Result<()> {
    let f = Lesson::new("real")?;
    let (store, lid, sid) = (&f.store, f.id.learner_id.as_str(), f.id.session_id.as_str());
    let initial = store.record_learner_answer(&f.intent("first", "2/5"))?;
    assert_eq!(initial["support_level"], "unknown");
    assert_eq!(initial["assessment"], "ungraded");
    let hint = f.hint("先把两个分数通分。", &[s(&initial, "event_id").into()])?;
    let mut next = f.intent("second", "5/6");
    next.revision = AnswerRevision::KnowledgeRevision {
        previous: reference(&initial),
    };
    next.hint = Some(hint.clone());
    assert!(store.record_learner_answer(&next).is_err());
    assert_eq!(
        store.learner_answer_history(lid, sid, &f.question)?["attempts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    store.acknowledge(sid, &hint.turn_id, "shown")?;
    for index in 0..14 {
        store.record_confirmed_learner_input(
            lid,
            sid,
            f.id.generation,
            &format!("thinking-{index}"),
            &format!("我还在考虑第{index}项。"),
            ConfirmedInputSource::Typed,
        )?;
    }
    next.identity.generation = store.bump(sid, "generating")?;
    let revised = store.record_learner_answer(&next)?;
    assert!(store.record_learner_answer(&next).is_err());
    assert_eq!(revised["previous_answer"]["event_id"], initial["event_id"]);
    assert_eq!(revised["previous_answer"]["text"], "2/5");
    assert_eq!(revised["answer_text"], "5/6");
    assert_eq!(revised["support_level"], "hinted");
    assert_eq!(revised["hint"]["turn_id"], hint.turn_id);
    assert_eq!(revised["hint"]["text"], "先把两个分数通分。");
    assert_eq!(revised["assessment"], "ungraded");
    let ids = vec![
        s(&initial, "event_id").to_owned(),
        s(&revised, "event_id").to_owned(),
    ];
    let canonical = ids
        .iter()
        .map(|id| store.learner_answer_candidate(lid, sid, id))
        .collect::<Result<Vec<_>>>()?;
    let now = 1_793_798_340_000;
    let limits = MemoryJobLimits::default();
    let job = store.enqueue_memory_job(lid, sid, &ids, "explicit-answer-v1", &limits, now)?;
    let claim = store
        .claim_memory_job("answer-review", &limits, now)?
        .unwrap();
    let lease = &claim["receipt"];
    store.mark_memory_job_started(lease, now + 1)?;
    let mut false_claim = canonical[1].clone();
    // Keep every valid ID, quote, version and support label; the prose alone is false.
    false_claim["content"] = json!("孩子独立答对了 5/6，最初也是 5/6。");
    assert!(!s(&false_claim, "content").is_empty());
    assert!(
        store
            .stage_memory_candidates(lease, &[canonical[0].clone(), false_claim.clone()], now + 2)
            .is_err()
    );
    assert_eq!(
        store.memory_job_status(lid, s(&job, "job_id"))?["candidates"],
        json!([])
    );
    false_claim["kind"] = json!("reported_progress");
    assert!(!matches!(
        store.add_memory(lid, &false_claim, 0),
        Ok(Some(_))
    ));
    let staged = store.stage_memory_candidates(lease, &canonical, now + 3)?;
    assert_eq!(staged.len(), 2);
    let mut accepted = Vec::new();
    for item in staged {
        let evidence = store.apply_memory_candidate(
            lid,
            s(&item, "candidate_id"),
            &["concept_evidence"],
            now + 4,
        )?;
        accepted.push(s(&evidence["memory"], "memory_id").to_owned());
    }
    let original_sources = store.source_events(lid, &ids)?;
    assert!(
        store
            .correct_memory(lid, &accepted[1], "孩子独立答对了 5/6。")
            .is_err()
    );
    assert_eq!(store.source_events(lid, &ids)?, original_sources);
    assert_eq!(store.learner(lid)?["epoch"], next.identity.learner_epoch);
    let recalled = store.recall_for_session(sid, "等于多少", 5)?;
    assert_eq!(recalled.len(), 2);
    assert!(
        accepted
            .iter()
            .all(|id| recalled.iter().any(|m| m["memory_id"] == *id))
    );
    assert!(
        recalled
            .iter()
            .all(|m| !s(m, "content").contains("独立答对"))
    );
    let context = build_context(
        store,
        &store.session(sid)?,
        &store.learner(lid)?,
        "5/6",
        &ids[1],
        &json!({}),
    )?;
    assert_eq!(context["user_input"], "5/6");
    assert_eq!(context["current_user_event_id"], ids[1]);
    let recent = store.recent_evidence(sid)?;
    assert!(
        recent
            .iter()
            .all(|row| row["event_id"] != f.question.event_id && row["event_id"] != ids[0])
    );
    let fact = &context["learning_answer"];
    assert_eq!(fact["status"], "verified");
    assert_eq!(fact["question"]["text"], "1/2 + 1/3 等于多少？");
    assert_eq!(fact["question"]["event_id"], f.question.event_id);
    assert_eq!(fact["question"]["event_version"], f.question.event_version);
    assert_eq!(fact["previous_answer"]["event_id"], ids[0]);
    assert_eq!(fact["previous_answer"]["text"], "2/5");
    assert_eq!(fact["hint"]["turn_id"], hint.turn_id);
    assert_eq!(fact["hint"]["text"], "先把两个分数通分。");
    assert_eq!(fact["hint"]["delivery"], "shown");
    assert_eq!(fact["support_level"], "hinted");
    assert_eq!(fact["assessment"], "ungraded");
    assert_eq!(
        fact["answer_content_reference"],
        json!({"path":"user_input","verbatim":true})
    );
    assert!(fact.get("answer_text").is_none());
    for (id, path) in [
        (
            f.question.event_id.as_str(),
            "learning_answer.question.text",
        ),
        (ids[0].as_str(), "learning_answer.previous_answer.text"),
    ] {
        let source = context["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["event_id"] == id)
            .unwrap();
        assert_eq!(source["event_version"], 1);
        assert_eq!(source["content_reference"]["path"], path);
        assert_eq!(source["content_reference"]["verbatim"], true);
    }
    let request = json!({"request_id":"fraction-citation", "context":context});
    let reply = json!({"schema_version":"1.0", "request_id":"fraction-citation",
        "reply_text":"对于这道题，你先提交了 2/5，后来改答 5/6。", "teaching_move":"reflect",
        "used_evidence_ids":[f.question.event_id, ids[0], ids[1]],
        "task_update_candidates":[
            {"field":"reported_result","value":"孩子独立答对了 5/6。","source_event_ids":[ids[1]]},
            {"field":"stage","value":"completed","source_event_ids":[f.question.event_id]}],
        "memory_candidates":[{"kind":"help_preference","scope":"current_session",
            "content":"孩子以后都不要提示。","source_event_ids":[ids[0]]}],
        "needs_clarification":false});
    ai_tutor::tutor::validate_reply(&reply, &request)?;
    let applied = ai_tutor::tutor::apply_reply(store, sid, &reply, next.identity.learner_epoch)?;
    assert_eq!(
        applied,
        json!({"task_updates":0,"applied_memory_ids":[],"rejected_candidates":3})
    );
    let state = &store.session(sid)?["state"];
    assert_eq!(state["reported_result"], "");
    assert_eq!(state["attempts"], json!([]));
    assert_eq!(state["stage"], "goal_setting");
    assert_eq!(state["session_preferences"], json!({}));
    assert_eq!(store.source_events(lid, &ids)?, original_sources);
    assert_eq!(
        store.memory_evidence(lid, &accepted[1])?["memory"]["kind"],
        "concept_evidence"
    );
    let history = store.learner_answer_history(lid, sid, &f.question)?;
    assert_eq!(history["question"]["text"], "1/2 + 1/3 等于多少？");
    assert_eq!(history["attempts"].as_array().unwrap().len(), 2);
    assert_eq!(history["attempts"][0]["answer_text"], "2/5");
    assert_eq!(history["attempts"][1]["answer_text"], "5/6");
    assert_eq!(history["unavailable_attempts"], 0);
    assert!(!history.to_string().contains("独立答对"));
    assert_eq!(store.source_events(lid, &ids)?.len(), 2);
    let reopened = Store::open(f._dir.path().join("answers.db"), "real")?;
    assert_eq!(
        reopened.learner_answer_history(lid, sid, &f.question)?,
        history
    );
    assert_eq!(reopened.recall_for_session(sid, "等于多少", 5)?.len(), 2);
    drop(reopened);

    // An underlying receipt can be withdrawn independently of the learner's submitted words.
    store
        .db
        .execute("DELETE FROM turns WHERE turn_id=?", [&hint.turn_id])?;
    assert!(store.learner_answer_evidence(lid, sid, &ids[1]).is_err());
    assert!(store.memory_evidence(lid, &accepted[1]).is_err());
    assert_eq!(store.recall_for_session(sid, "等于多少", 5)?.len(), 1);
    let listed = store.memories(lid)?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["memory_id"], accepted[0]);
    // The newest raw row is now ineligible. A page of size one must still reach the first answer.
    let (page, next) = store.memory_page(lid, None, 1)?;
    assert_eq!(page, listed);
    assert!(next.is_none());
    assert_eq!(store.source_events(lid, &ids)?.len(), 2);
    let after = build_context(
        store,
        &store.session(sid)?,
        &store.learner(lid)?,
        "5/6",
        &ids[1],
        &json!({}),
    )?;
    assert_eq!(after["user_input"], "5/6");
    assert_eq!(
        after["learning_answer"],
        json!({"status":"unavailable","event_id":ids[1],"assessment":"ungraded"})
    );
    assert!(!after.to_string().contains("先把两个分数通分。"));
    assert!(!after.to_string().contains("\"hinted\""));
    assert!(
        after["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .all(|source| source.get("support_level").is_none()
                && source["content"].get("support_level").is_none())
    );
    Ok(())
}

#[test]
fn transcript_correction_is_distinct_and_chat_is_never_an_answer() -> Result<()> {
    let f = Lesson::new("simulator")?;
    let (store, lid, sid) = (&f.store, f.id.learner_id.as_str(), f.id.session_id.as_str());
    let chat = store.record_confirmed_learner_input(
        lid,
        sid,
        0,
        "chat",
        "我在想 2/5",
        ConfirmedInputSource::Typed,
    )?;
    let chat_source = store
        .source_events(lid, &[s(&chat, "event_id").into()])?
        .remove(0);
    assert_eq!(chat_source["event_kind"], "learner_statement");
    assert_eq!(
        store.learner_answer_history(lid, sid, &f.question)?["attempts"],
        json!([])
    );
    let mut spoken = f.intent("heard", "二十五");
    spoken.input = AnswerInput::AsrConfirmed {
        transcript: "二十五".into(),
    };
    let first = store.record_learner_answer(&spoken)?;
    let mut edit = f.intent("wording", "二分之五");
    edit.revision = AnswerRevision::TranscriptCorrection {
        previous: reference(&first),
    };
    let edited = store.record_learner_answer(&edit)?;
    assert_eq!(edited["revision_kind"], "transcript_correction");
    assert_eq!(edited["support_level"], "unknown");
    let wording = store.learner_answer_candidate(lid, sid, s(&edited, "event_id"))?;
    assert!(s(&wording, "content").contains("转写记录"));
    assert!(!s(&wording, "content").contains("改答"));
    let source = store
        .source_events(lid, &[s(&first, "event_id").into()])?
        .remove(0);
    assert_eq!(source["source_type"], "simulated");
    assert_eq!(source["content"]["asr_transcript"], "二十五");
    assert_eq!(
        store.learner_answer_evidence(lid, sid, s(&first, "event_id"))?["answer_text"],
        "二十五"
    );

    let revised = store.revise_education_event(
        lid,
        sid,
        &f.question.event_id,
        "operator_confirmed",
        &json!({"correction":"更正这道题的分数"}),
    )?;
    assert_eq!(revised["event_version"], 2);
    assert!(
        store
            .learner_answer_candidate(lid, sid, s(&edited, "event_id"))
            .is_err()
    );
    assert!(store.learner_answer_history(lid, sid, &f.question).is_err());
    assert_eq!(
        store
            .source_events(lid, &[s(&first, "event_id").into()])?
            .len(),
        1
    );
    Ok(())
}

#[test]
fn wrong_owner_question_generation_and_failed_write_create_no_answer() -> Result<()> {
    let f = Lesson::new("real")?;
    let (store, lid, sid) = (&f.store, f.id.learner_id.as_str(), f.id.session_id.as_str());
    let other = store.create_learner("另一合成档案", "en", "guided")?;
    let other_session = store.create_session_with_kind(s(&other, "learner_id"), "curiosity")?;
    let mut foreign = f.intent("invalid", "5/6");
    foreign.identity.learner_id = s(&other, "learner_id").into();
    foreign.identity.session_id = s(&other_session, "session_id").into();
    foreign.identity.activity_id = s(&other_session, "activity_id").into();
    assert!(store.record_learner_answer(&foreign).is_err());
    for key in ["namespace", "generation", "activity_id", "version", "epoch"] {
        let mut bad = f.intent("invalid", "5/6");
        match key {
            "namespace" => bad.identity.namespace = "simulator".into(),
            "generation" => bad.identity.generation += 1,
            "activity_id" => bad.identity.activity_id = "wrong-instance".into(),
            "version" => bad.question.event_version += 1,
            _ => bad.identity.learner_epoch += 1,
        }
        assert!(store.record_learner_answer(&bad).is_err(), "{key}");
    }
    let unrelated = f.hint("这是另一道题的内容。", &[])?;
    store.acknowledge(sid, &unrelated.turn_id, "shown")?;
    let mut bad = f.intent("invalid", "5/6");
    bad.hint = Some(unrelated);
    assert!(store.record_learner_answer(&bad).is_err());
    let speech_only = f.hint("试试通分。", std::slice::from_ref(&f.question.event_id))?;
    store.acknowledge(sid, &speech_only.turn_id, "speech_started")?;
    bad.hint = Some(speech_only);
    assert!(store.record_learner_answer(&bad).is_err());
    let good = f.intent("good", "2/5");
    store.db.execute_batch(
        "CREATE TEMP TRIGGER answer_failure BEFORE INSERT ON learner_answer_records
        BEGIN SELECT RAISE(ABORT,'synthetic answer receipt failure'); END;",
    )?;
    assert!(store.record_learner_answer(&good).is_err());
    assert_eq!(store.recent_evidence(sid)?.len(), 1);
    assert!(
        store
            .rows(
                "SELECT turn_id FROM turns WHERE session_id=? AND role='user'",
                [sid]
            )?
            .is_empty()
    );
    store.db.execute_batch("DROP TRIGGER answer_failure")?;
    let accepted = store.record_learner_answer(&good)?;
    assert_eq!(accepted["answer_text"], "2/5");
    store.forget(lid, None)?;
    for table in [
        "learner_answer_records",
        "learner_answer_questions",
        "learner_answer_shown_turns",
    ] {
        assert!(
            store
                .rows(&format!("SELECT * FROM {table}"), [])?
                .is_empty(),
            "{table}"
        );
    }
    Ok(())
}

#[test]
fn a_registered_question_alone_cannot_prove_a_learner_answer() -> Result<()> {
    let lesson = Lesson::new("real")?;
    let store = &lesson.store;
    let learner = lesson.id.learner_id.as_str();
    let session = lesson.id.session_id.as_str();
    let question = lesson.question.event_id.as_str();
    let mut candidate = json!({
        "kind": "reported_progress", "scope": "current_activity", "content": "孩子独立答对了 5/6。",
        "source_event_ids": [question], "source_event_versions": {(question): 1}
    });
    assert!(store.add_memory(learner, &candidate, 0)?.is_none());

    let now = 1_793_798_340_000;
    let limits = MemoryJobLimits::default();
    let job = store.enqueue_memory_job(
        learner,
        session,
        std::slice::from_ref(&lesson.question.event_id),
        "explicit-question-v1",
        &limits,
        now,
    )?;
    let receipt = store
        .claim_memory_job("question-review", &limits, now)?
        .unwrap()["receipt"]
        .clone();
    store.mark_memory_job_started(&receipt, now + 1)?;
    candidate["kind"] = json!("concept_evidence");
    candidate["claim_type"] = json!("task_specific_response");
    candidate["support_level"] = json!("unknown");
    candidate["source_quotes"] = json!([{"event_id":question, "quote":"1/2 + 1/3 等于多少？"}]);
    candidate["importance"] =
        json!({"goal_relevance":0,"continuity":0,"novel_change":0,"explicit_request":0});
    assert!(
        store
            .stage_memory_candidates(&receipt, &[candidate], now + 2)
            .is_err()
    );
    assert_eq!(
        store.memory_job_status(learner, s(&job, "job_id"))?["candidates"],
        json!([])
    );
    assert_eq!(
        store.learner_answer_history(learner, session, &lesson.question)?["attempts"],
        json!([])
    );
    Ok(())
}

#[test]
fn large_answer_graph_is_omitted_as_a_whole_and_current_input_remains_verbatim() -> Result<()> {
    let lesson = Lesson::new("simulator")?;
    let store = &lesson.store;
    let learner = lesson.id.learner_id.as_str();
    let session = lesson.id.session_id.as_str();
    // Each input fits the individual Store limit. Together their UTF-16 transport size exceeds the context limit.
    let question_text = format!("请描述这组图案{}？", "🌙".repeat(3800));
    let original_words = format!("最初的图案是{}", "🐋".repeat(3800));
    let revised_words = format!("现在的图案是{}", "🐳".repeat(3800));
    let question = store.record_learning_question(&QuestionIntent {
        identity: lesson.id.clone(),
        text: question_text.clone(),
    })?;
    let mut original = lesson.intent("large-first", &original_words);
    original.question = reference(&question);
    let first = store.record_learner_answer(&original)?;
    let cue = lesson.hint("先说说图案的区别。", &[s(&first, "event_id").to_owned()])?;
    store.acknowledge(session, &cue.turn_id, "shown")?;
    let mut revision = lesson.intent("large-revision", &revised_words);
    revision.question = reference(&question);
    revision.revision = AnswerRevision::KnowledgeRevision {
        previous: reference(&first),
    };
    revision.hint = Some(cue);
    let evidence = store.record_learner_answer(&revision)?;
    assert_eq!(evidence["question"]["text"], question_text);
    assert_eq!(evidence["previous_answer"]["text"], original_words);
    assert_eq!(evidence["support_level"], "hinted");

    let answer_id = s(&evidence, "event_id");
    let context = build_context(
        store,
        &store.session(session)?,
        &store.learner(learner)?,
        &revised_words,
        answer_id,
        &json!({}),
    )?;
    assert_eq!(context["user_input"], revised_words);
    assert_eq!(context["current_user_event_id"], answer_id);
    assert_eq!(
        context["learning_answer"],
        json!({"status":"omitted_budget", "event_id":answer_id, "assessment":"ungraded"})
    );
    Ok(())
}
