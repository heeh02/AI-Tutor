//! Synthetic requests built by the production context builder and persisted by the production Store.
use ai_tutor::{
    context::build_context,
    store::{Store, s},
};
use anyhow::Result;
use serde_json::{Value, json};

struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    lid: String,
    sid: String,
    other_sid: String,
    x: String,
    a: String,
    c: String,
}

fn source(store: &Store, lid: &str, sid: &str, words: &str) -> Result<String> {
    Ok(s(
        &store.record_education_event(
            lid,
            sid,
            "simulated",
            "learner_statement",
            &json!({"text":words}),
        )?,
        "event_id",
    )
    .into())
}

fn remember(store: &Store, lid: &str, id: &str, words: &str) -> Result<String> {
    Ok(store
        .add_memory(
            lid,
            &json!({"kind":"reported_progress","scope":"current_activity","content":words,
        "source_event_ids":[id]}),
            store.learner(lid)?["epoch"].as_i64().unwrap(),
        )?
        .unwrap())
}

impl Fixture {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("requests.db"), "simulator")?;
        let lid = s(
            &store.create_learner("Synthetic", "zh", "guided")?,
            "learner_id",
        )
        .to_owned();
        let archived = s(
            &store.create_session_with_kind(&lid, "story")?,
            "session_id",
        )
        .to_owned();
        let z = source(&store, &lid, &archived, "asteroid separate-source")?;
        let c = remember(&store, &lid, &z, "asteroid independent-summary")?;
        let sid = s(
            &store.create_session_with_kind(&lid, "story")?,
            "session_id",
        )
        .to_owned();
        let x = source(&store, &lid, &sid, "lighthouse private-source")?;
        let a = remember(&store, &lid, &x, "lighthouse private-summary")?;
        let other_lid = s(
            &store.create_learner("Other synthetic", "zh", "guided")?,
            "learner_id",
        )
        .to_owned();
        let other_sid = s(
            &store.create_session_with_kind(&other_lid, "story")?,
            "session_id",
        )
        .to_owned();
        let independent = source(
            &store,
            &other_lid,
            &other_sid,
            "asteroid independent profile",
        )?;
        remember(
            &store,
            &other_lid,
            &independent,
            "asteroid other profile memory",
        )?;
        Ok(Self {
            dir,
            store,
            lid,
            sid,
            other_sid,
            x,
            a,
            c,
        })
    }
    fn request(&self, sid: &str, rid: &str, words: &str) -> Result<(Value, String, String)> {
        let generation = self.store.bump(sid, "generating")?;
        let session = self.store.session(sid)?;
        let lid = s(&session, "learner_id");
        let eid = source(&self.store, lid, sid, words)?;
        let tid = self.store.add_turn(
            sid,
            rid,
            generation,
            "user",
            words,
            "shown",
            std::slice::from_ref(&eid),
        )?;
        let context = build_context(
            &self.store,
            &self.store.session(sid)?,
            &self.store.learner(lid)?,
            words,
            &eid,
            &json!({}),
        )?;
        self.store.start_run(rid, lid, sid, 0)?;
        Ok((
            json!({"request_id":rid,"learner_id":lid,"session_id":sid,"generation":generation,"context":context}),
            eid,
            tid,
        ))
    }
    fn commit(&self, preview: &Value) -> Result<Value> {
        self.store.commit_selective_forget(
            &self.lid,
            s(preview, "mode"),
            s(preview, "target_id"),
            preview["learner_epoch"].as_i64().unwrap(),
            s(preview, "preview_digest"),
        )
    }
    fn count_receipts(&self) -> Result<i64> {
        Ok(self
            .store
            .db
            .query_row("SELECT count(*) FROM tutor_request_contexts", [], |r| {
                r.get(0)
            })?)
    }
}

#[test]
fn pending_registered_request_is_cancelled_without_erasing_its_independent_user_input() -> Result<()>
{
    for mode in ["forget_summary", "withdraw_source"] {
        let f = Fixture::new()?;
        let (request, y, user_turn) = f.request(&f.sid, "reads-x", "lighthouse")?;
        assert!(
            request["context"]["slow_memory"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["memory_id"] == f.a)
        );
        let (independent, _, _) = f.request(&f.other_sid, "reads-z", "asteroid")?;
        f.store.bind_tutor_context(&independent)?;
        let target = if mode == "forget_summary" { &f.a } else { &f.x };
        let first = f.store.preview_selective_forget(&f.lid, mode, target)?;
        assert_eq!(first["impact"]["provider_request_ids"], json!([]));
        f.store.bind_tutor_context(&request)?;
        f.store.bind_tutor_context(&request)?;
        assert_eq!(f.count_receipts()?, 2);
        let err = f.commit(&first).unwrap_err();
        let preview = &Store::selective_forget_repreview(&err).unwrap()["preview"];
        assert_eq!(
            preview["impact"]["affected_provider_requests"],
            json!([{"request_id":"reads-x","session_id":f.sid,"generation":request["generation"]}])
        );
        assert_eq!(
            preview["impact"]["sessions_cancelling_pending_work"],
            json!([f.sid])
        );
        assert_eq!(preview["impact"]["turn_ids"], json!([]));
        f.commit(preview)?;
        assert!(f.store.bind_tutor_context(&request).is_err());
        assert_eq!(
            f.store.session(&f.sid)?["generation"],
            request["generation"].as_i64().unwrap() + 1
        );
        assert_eq!(
            f.store.session(&f.other_sid)?["generation"],
            independent["generation"]
        );
        assert!(
            f.store
                .one("SELECT 1 FROM turns WHERE turn_id=?", [user_turn])?
                .is_some()
        );
        assert_eq!(f.store.source_events(&f.lid, &[y])?.len(), 1);
        assert_eq!(
            f.store
                .source_events(&f.lid, std::slice::from_ref(&f.x))?
                .len(),
            usize::from(mode == "forget_summary")
        );
        assert!(f.store.memory_evidence(&f.lid, &f.c).is_ok());
        assert_eq!(f.count_receipts()?, 1);
        assert_eq!(
            f.store
                .one(
                    "SELECT status FROM provider_runs WHERE request_id='reads-z'",
                    []
                )?
                .unwrap()["status"],
            "running"
        );
    }
    Ok(())
}

#[test]
fn receipt_verifies_actual_versions_scope_payload_and_input_turn_and_never_copies_words()
-> Result<()> {
    let mut f = Fixture::new()?;
    let (valid, _, _) = f.request(&f.sid, "bound", "lighthouse")?;
    let (separate, _, _) = f.request(&f.other_sid, "separate", "asteroid")?;
    for mutation in [
        "epoch",
        "namespace",
        "generation",
        "source_version",
        "memory_text",
        "outside",
        "current_input",
    ] {
        let mut changed = valid.clone();
        match mutation {
            "epoch" => changed["context"]["learner_epoch"] = json!(1),
            "namespace" => changed["context"]["namespace"] = json!("real"),
            "generation" => changed["generation"] = json!(12),
            "source_version" => changed["context"]["evidence"][0]["event_version"] = json!(7),
            "memory_text" => {
                changed["context"]["slow_memory"][0]["content"] = json!("different words")
            }
            "outside" => {
                changed["context"]["slow_memory"] = separate["context"]["slow_memory"].clone()
            }
            "current_input" => {
                changed["context"]["current_user_event_id"] = json!(f.x);
                changed["context"]["user_input"] = json!("lighthouse private-source");
            }
            _ => unreachable!(),
        }
        assert!(f.store.bind_tutor_context(&changed).is_err(), "{mutation}");
    }
    assert_eq!(f.count_receipts()?, 0);
    f.store.bind_tutor_context(&valid)?;
    let mut changed = valid.clone();
    changed["context"]["vision"]["frame_age_ms"] = json!(37);
    assert!(f.store.bind_tutor_context(&changed).is_err());
    let inputs = f.store.rows(
        "SELECT * FROM tutor_request_context_inputs WHERE request_id='bound'",
        [],
    )?;
    assert!(
        inputs
            .iter()
            .any(|i| i["input_kind"] == "memory" && i["input_id"] == f.a)
    );
    assert!(
        inputs
            .iter()
            .any(|i| i["input_kind"] == "event" && i["input_id"] == f.x && i["event_version"] == 1)
    );
    assert!(inputs.iter().all(|i| s(i, "input_digest").len() == 64));
    assert!(!json!(inputs).to_string().contains("lighthouse"));
    f.store.end_run("bound", "completed", 1)?;
    f.store = Store::open(f.dir.path().join("requests.db"), "simulator")?;
    assert_eq!(f.count_receipts()?, 1);
    assert!(f.store.bind_tutor_context(&valid).is_err());
    assert_eq!(
        f.store
            .preview_selective_forget(&f.lid, "forget_summary", &f.a)?["impact"]["provider_request_ids"],
        json!(["bound"])
    );
    f.store.forget(&f.lid, None)?;
    assert_eq!(f.count_receipts()?, 0);
    assert_eq!(
        f.store
            .one(
                "SELECT count(*) AS n FROM tutor_request_context_inputs WHERE learner_id=?",
                [&f.lid]
            )?
            .unwrap()["n"],
        0
    );
    Ok(())
}

#[test]
fn forgotten_summary_removes_its_reply_and_requests_that_actually_read_the_displayed_reply()
-> Result<()> {
    let f = Fixture::new()?;
    let (first, _, first_input) = f.request(&f.sid, "first", "lighthouse")?;
    f.store.bind_tutor_context(&first)?;
    let hint = f.store.add_turn(
        &f.sid,
        "first",
        first["generation"].as_i64().unwrap(),
        "assistant",
        "真实显示的合成提示",
        "shown",
        &[],
    )?;
    f.store.end_run("first", "completed", 5)?;
    let mut state = f.store.session(&f.sid)?["state"].clone();
    state["last_delivered_hint"] = json!("真实显示的合成提示");
    state["last_delivered_turn_id"] = json!(hint);
    f.store.checkpoint(&f.sid, &state)?;
    let (second, y, current_input) = f.request(&f.sid, "second", "QQQQ")?;
    assert!(
        second["context"]["slow_memory"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["memory_id"] != f.a)
    );
    f.store.bind_tutor_context(&second)?;
    let preview = f
        .store
        .preview_selective_forget(&f.lid, "forget_summary", &f.a)?;
    assert_eq!(
        preview["impact"]["provider_request_ids"],
        json!(["first", "second"])
    );
    assert_eq!(
        preview["impact"]["affected_provider_requests"],
        json!([{"request_id":"second","session_id":f.sid,"generation":second["generation"]}])
    );
    assert_eq!(preview["impact"]["turn_ids"], json!([hint]));
    f.commit(&preview)?;
    let session = f.store.session(&f.sid)?;
    assert_eq!(session["state"]["last_delivered_hint"], "");
    let turns = session["turns"].as_array().unwrap();
    assert!(
        turns.iter().any(|t| t["turn_id"] == first_input)
            && turns.iter().any(|t| t["turn_id"] == current_input)
    );
    assert_eq!(f.store.source_events(&f.lid, &[y, f.x.clone()])?.len(), 2);
    Ok(())
}

#[test]
fn registered_reply_hint_invalidates_its_answer_interpretation_without_removing_the_answer_or_question()
-> Result<()> {
    use ai_tutor::store::{
        AnswerIdentity, AnswerInput, AnswerIntent, AnswerRevision, AnswerSourceRef, HintReceiptRef,
        QuestionIntent,
    };
    let f = Fixture::new()?;
    let mut identity = AnswerIdentity {
        namespace: "simulator".into(),
        learner_id: f.lid.clone(),
        session_id: f.sid.clone(),
        activity_id: s(&f.store.session(&f.sid)?, "activity_id").into(),
        learner_epoch: 0,
        generation: 0,
    };
    let question = f.store.record_learning_question(&QuestionIntent {
        identity: identity.clone(),
        text: "一半加三分之一是多少？".into(),
    })?;
    let q = s(&question, "event_id");
    let (first, _, user) = f.request(&f.sid, "hint-request", "lighthouse")?;
    f.store.bind_tutor_context(&first)?;
    let generation = first["generation"].as_i64().unwrap();
    let hint = f.store.add_turn(
        &f.sid,
        "hint-request",
        generation,
        "assistant",
        "请通分。",
        "generated",
        &[q.to_owned()],
    )?;
    f.store.acknowledge(&f.sid, &hint, "shown")?;
    f.store.end_run("hint-request", "completed", 1)?;
    for n in 0..12 {
        let tid = f.store.add_turn(
            &f.sid,
            &format!("other-{n}"),
            generation,
            "assistant",
            &format!("另一条已显示提示{n}"),
            "generated",
            &[],
        )?;
        f.store.acknowledge(&f.sid, &tid, "shown")?;
    }
    identity.generation = f.store.bump(&f.sid, "generating")?;
    let answer = f.store.record_learner_answer(&AnswerIntent {
        identity: identity.clone(),
        request_id: "answer-request".into(),
        question: AnswerSourceRef {
            event_id: q.into(),
            event_version: 1,
        },
        text: "5/6".into(),
        input: AnswerInput::Typed {},
        revision: AnswerRevision::Initial {},
        hint: Some(HintReceiptRef {
            turn_id: hint.clone(),
            generation,
            sequence: None,
        }),
    })?;
    let aid = s(&answer, "event_id");
    let mut candidate = f.store.learner_answer_candidate(&f.lid, &f.sid, aid)?;
    candidate["kind"] = json!("reported_progress");
    let mid = f.store.add_memory(&f.lid, &candidate, 0)?.unwrap();
    let ctx = build_context(
        &f.store,
        &f.store.session(&f.sid)?,
        &f.store.learner(&f.lid)?,
        "5/6",
        aid,
        &json!({}),
    )?;
    assert_eq!(ctx["learning_answer"]["hint"]["turn_id"], hint);
    assert_ne!(ctx["task"]["last_delivered_turn_id"], hint);
    assert!(
        ctx["recent_delivered_dialogue"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["turn_id"] != hint)
    );
    let request = json!({"request_id":"answer-request","learner_id":f.lid,"session_id":f.sid,"generation":identity.generation,"context":ctx});
    f.store.start_run("answer-request", &f.lid, &f.sid, 0)?;
    f.store.bind_tutor_context(&request)?;
    assert!(f.store.one("SELECT 1 FROM tutor_request_context_inputs WHERE request_id='answer-request' AND input_kind='turn' AND input_id=?",[&hint])?.is_some());
    let preview = f
        .store
        .preview_selective_forget(&f.lid, "forget_summary", &f.a)?;
    assert!(
        preview["impact"]["memories"]
            .as_array()
            .unwrap()
            .contains(&json!({"id":mid,"reason":"answer_evidence_withdrawn"}))
    );
    assert_eq!(
        preview["impact"]["answer_event_ids_losing_context"],
        json!([aid])
    );
    assert_eq!(
        preview["impact"]["provider_request_ids"],
        json!(["answer-request", "hint-request"])
    );
    f.commit(&preview)?;
    assert!(f.store.memory_evidence(&f.lid, &mid).is_err());
    assert!(
        f.store
            .learner_answer_evidence(&f.lid, &f.sid, aid)
            .is_err()
    );
    assert_eq!(
        f.store
            .source_events(&f.lid, &[q.into(), aid.into(), f.x.clone()])?
            .len(),
        3
    );
    assert!(
        f.store
            .one("SELECT 1 FROM turns WHERE turn_id=?", [user])?
            .is_some()
    );
    assert!(f.store.memory_evidence(&f.lid, &f.c).is_ok());
    Ok(())
}

#[test]
fn an_ambiguous_legacy_hint_depends_on_losing_every_matching_displayed_turn() -> Result<()> {
    for independent_twin in [true, false] {
        let f = Fixture::new()?;
        let other = source(&f.store, &f.lid, &f.sid, "independent background")?;
        for (rid, source) in [
            ("one", &f.x),
            ("two", if independent_twin { &other } else { &f.x }),
        ] {
            f.store.add_turn(
                &f.sid,
                rid,
                0,
                "assistant",
                "旧提示",
                "shown",
                std::slice::from_ref(source),
            )?;
        }
        let mut state = f.store.session(&f.sid)?["state"].clone();
        state["last_delivered_hint"] = json!("旧提示");
        state
            .as_object_mut()
            .unwrap()
            .remove("last_delivered_turn_id");
        f.store.checkpoint(&f.sid, &state)?;
        for i in 0..15 {
            let raw = source(
                &f.store,
                &f.lid,
                &f.sid,
                &format!("later ordinary words {i}"),
            )?;
            f.store.add_turn(
                &f.sid,
                &format!("later-{i}"),
                0,
                "user",
                &format!("later ordinary words {i}"),
                "shown",
                &[raw],
            )?;
        }
        let (req, _, _) = f.request(&f.sid, "legacy", "QQQQ")?;
        assert!(
            req["context"]["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .all(|ev| ev["event_id"] != f.x)
        );
        f.store.bind_tutor_context(&req)?;
        let preview = f
            .store
            .preview_selective_forget(&f.lid, "withdraw_source", &f.x)?;
        assert_eq!(
            preview["impact"]["provider_request_ids"],
            if independent_twin {
                json!([])
            } else {
                json!(["legacy"])
            }
        );
        f.commit(&preview)?;
        let session = f.store.session(&f.sid)?;
        assert_eq!(
            session["state"]["last_delivered_hint"],
            if independent_twin { "旧提示" } else { "" }
        );
    }
    Ok(())
}
