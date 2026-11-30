//! Real temporary SQLite and synthetic evidence and vectors.
use ai_tutor::{
    memory_embedding::EmbeddingProfile,
    store::{MemoryJobLimits, Store, s},
};
use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::collections::BTreeSet;

struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    lid: String,
    sid: String,
    x: String,
    y: String,
    z: String,
    a: String,
    b: String,
    c: String,
    d: String,
}

fn remember(store: &Store, lid: &str, text: &str, ids: &[&str]) -> Result<Option<String>> {
    store.add_memory(
        lid,
        &json!({"kind":"reported_progress","scope":"current_activity",
        "content":text,"source_event_ids":ids}),
        store.learner(lid)?["epoch"].as_i64().unwrap(),
    )
}

impl Fixture {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("graph.db"), "simulator")?;
        let lid = s(
            &store.create_learner("Synthetic", "zh", "guided")?,
            "learner_id",
        )
        .to_owned();
        let sid = s(
            &store.create_session_with_kind(&lid, "story")?,
            "session_id",
        )
        .to_owned();
        let event = |text: &str| -> Result<String> {
            Ok(s(
                &store.record_education_event(
                    &lid,
                    &sid,
                    "simulated",
                    "learner_statement",
                    &json!({"text":text}),
                )?,
                "event_id",
            )
            .into())
        };
        let x = event("我写下了灯塔。")?;
        let y = event("我画了一条鲸鱼。")?;
        let z = event("我画了一艘船。")?;
        let a = remember(&store, &lid, "灯塔独立记录", &[&x])?.unwrap();
        let b = remember(&store, &lid, "灯塔和鲸鱼的记录", &[&x, &y])?.unwrap();
        let c = remember(&store, &lid, "鲸鱼独立记录", &[&y])?.unwrap();
        let d = remember(&store, &lid, "根据灯塔摘要整理的船只记录", &[&z])?.unwrap();
        store.register_memory_dependency(&lid, &d, &a)?;
        Ok(Self {
            dir,
            store,
            lid,
            sid,
            x,
            y,
            z,
            a,
            b,
            c,
            d,
        })
    }
    fn preview(&self, mode: &str, id: &str) -> Result<Value> {
        self.store.preview_selective_forget(&self.lid, mode, id)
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
    fn live(&self, id: &str) -> bool {
        self.store.memory_evidence(&self.lid, id).is_ok()
    }
    fn queue(&self, id: &str) -> Result<String> {
        let job = self.store.enqueue_memory_job(
            &self.lid,
            &self.sid,
            &[id.into()],
            ai_tutor::kimi::memory_contract::PROMPT_VERSION,
            &MemoryJobLimits::default(),
            1_000,
        )?;
        Ok(s(&job, "job_id").into())
    }
}

fn affected(preview: &Value) -> BTreeSet<String> {
    preview["impact"]["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| s(r, "id").into())
        .collect()
}

#[test]
fn forgetting_summary_follows_explicit_derivatives_and_preserves_shared_sources_and_indexes()
-> Result<()> {
    let mut f = Fixture::new()?;
    let extra = remember(&f.store, &f.lid, "根据船只整理的下一层摘要", &[&f.z])?.unwrap();
    f.store.register_memory_dependency(&f.lid, &extra, &f.d)?;
    assert!(
        f.store
            .register_memory_dependency(&f.lid, &f.a, &extra)
            .is_err()
    );
    let profile = EmbeddingProfile::E5NativeFp32;
    let key = profile.model_key();
    let mut vector = vec![0.0; profile.dimension()];
    vector[0] = 1.0;
    let snapshots = f.store.embedding_work(&f.lid, &key, 32)?;
    for snap in &snapshots {
        assert!(f.store.commit_memory_embedding(snap, &key, &vector)?);
    }
    let pending = f.queue(&f.x)?;
    let preview = f.preview("forget_summary", &f.a)?;
    assert_eq!(
        affected(&preview),
        BTreeSet::from([f.a.clone(), f.d.clone(), extra.clone()])
    );
    assert_eq!(preview["impact"]["source_event_ids"], json!([]));
    assert_eq!(
        preview["impact"]["embedding_indexes"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(preview["impact"]["job_ids"].as_array().unwrap().is_empty());
    assert!(!preview.to_string().contains("灯塔"));
    let result = f.commit(&preview)?;
    assert_eq!(result["impact"], preview["impact"]);
    let consumed = f.commit(&preview).unwrap_err();
    assert_eq!(
        Store::selective_forget_repreview(&consumed),
        Some(&json!({"code":"target_unavailable","action":"refresh_targets","preview":null}))
    );
    for mid in [&f.a, &f.d, &extra] {
        assert!(!f.live(mid));
    }
    for mid in [&f.b, &f.c] {
        assert!(f.live(mid));
    }
    assert_eq!(
        f.store
            .source_events(&f.lid, &[f.x.clone(), f.y.clone(), f.z.clone()])?
            .len(),
        3
    );
    assert_eq!(
        f.store.memory_job_status(&f.lid, &pending)?["status"],
        "pending"
    );
    let indexed: BTreeSet<_> = f
        .store
        .eligible_memory_embeddings(&f.lid, &key)?
        .into_iter()
        .map(|r| r.snapshot.memory_id)
        .collect();
    assert_eq!(indexed, BTreeSet::from([f.b.clone(), f.c.clone()]));
    let old = snapshots.iter().find(|snap| snap.memory_id == f.a).unwrap();
    assert!(!f.store.commit_memory_embedding(old, &key, &vector)?);
    f.store = Store::open(f.dir.path().join("graph.db"), "simulator")?;
    assert!(remember(&f.store, &f.lid, "灯塔独立记录", &[&f.x])?.is_none());
    assert_eq!(
        remember(&f.store, &f.lid, "灯塔和鲸鱼的记录", &[&f.y, &f.x])?,
        Some(f.b.clone())
    );
    assert!(remember(&f.store, &f.lid, "来自同一来源的独立摘要", &[&f.x])?.is_some());
    assert_eq!(
        f.store
            .one("SELECT content FROM memories WHERE memory_id=?", [&f.a])?
            .unwrap()["content"],
        ""
    );
    Ok(())
}

#[test]
fn withdrawing_one_source_preserves_other_source_summary_and_unaffected_jobs() -> Result<()> {
    let f = Fixture::new()?;
    let job_x = f.queue(&f.x)?;
    let job_y = f.queue(&f.y)?;
    let preview = f.preview("withdraw_source", &f.x)?;
    assert_eq!(preview["impact"]["source_event_ids"], json!([f.x]));
    assert_eq!(
        affected(&preview),
        BTreeSet::from([f.a.clone(), f.b.clone(), f.d.clone()])
    );
    assert_eq!(preview["impact"]["job_ids"], json!([job_x]));
    f.commit(&preview)?;
    assert!(
        f.store
            .source_events(&f.lid, std::slice::from_ref(&f.x))?
            .is_empty()
    );
    assert_eq!(
        f.store.source_events(&f.lid, std::slice::from_ref(&f.y))?[0]["event_version"],
        1
    );
    assert_eq!(
        f.store
            .source_events(&f.lid, std::slice::from_ref(&f.z))?
            .len(),
        1
    );
    assert!(f.live(&f.c));
    assert!(
        f.store
            .recall_for_session(&f.sid, "鲸鱼独立", 5)?
            .iter()
            .any(|m| m["memory_id"] == f.c)
    );
    for mid in [&f.a, &f.b, &f.d] {
        assert!(!f.live(mid));
    }
    assert_eq!(
        f.store.memory_job_status(&f.lid, &job_x)?["status"],
        "invalidated"
    );
    assert_eq!(
        f.store.memory_job_status(&f.lid, &job_y)?["status"],
        "pending"
    );
    assert!(remember(&f.store, &f.lid, "迟到的旧来源整理", &[&f.x])?.is_none());
    Ok(())
}

#[test]
fn stale_preview_other_owners_and_failed_confirmation_cannot_change_evidence() -> Result<()> {
    let f = Fixture::new()?;
    let other = s(
        &f.store.create_learner("Other synthetic", "zh", "guided")?,
        "learner_id",
    )
    .to_owned();
    let other_sid = s(&f.store.create_session(&other)?, "session_id").to_owned();
    let event = f.store.event(
        &other,
        &other_sid,
        "simulated",
        &json!({"text":"另一个档案"}),
    )?;
    let foreign = remember(&f.store, &other, "另一个档案", &[&event])?.unwrap();
    assert!(
        f.store
            .register_memory_dependency(&f.lid, &f.a, &foreign)
            .is_err()
    );
    assert!(
        f.store
            .preview_selective_forget(&other, "withdraw_source", &f.x)
            .is_err()
    );
    let first = f.preview("withdraw_source", &f.x)?;
    let extra = remember(&f.store, &f.lid, "再一个实际依赖", &[&f.z])?.unwrap();
    f.store.register_memory_dependency(&f.lid, &extra, &f.d)?;
    let stale = f.commit(&first).unwrap_err();
    let second = f.preview("withdraw_source", &f.x)?;
    let refresh = Store::selective_forget_repreview(&stale).unwrap();
    assert_eq!(
        refresh,
        &json!({"code":"stale_preview","action":"preview","preview":second})
    );
    assert!(!refresh.to_string().contains("灯塔"));
    assert!(affected(&second).contains(&extra));
    f.store.db.execute(
        "UPDATE education_event_meta SET version=version+1 WHERE event_id=?",
        [&f.y],
    )?;
    assert!(
        f.commit(&second).is_err(),
        "a mixed summary's source version changed"
    );
    let valid = f.preview("withdraw_source", &f.x)?;
    f.store.db.execute_batch("CREATE TEMP TRIGGER abort_withdrawal BEFORE DELETE ON events BEGIN SELECT RAISE(ABORT,'fixture'); END;")?;
    assert!(f.commit(&valid).is_err());
    assert!(f.live(&f.a) && f.live(&f.d) && f.live(&extra));
    assert_eq!(f.preview("withdraw_source", &f.x)?, valid);
    assert_eq!(
        f.store
            .one("SELECT COUNT(*) AS n FROM selective_forget_decisions", [])?
            .unwrap()["n"],
        0
    );
    f.store.db.execute_batch("DROP TRIGGER abort_withdrawal")?;
    f.commit(&valid)?;
    assert!(f.store.memory_evidence(&other, &foreign).is_ok());
    Ok(())
}

#[test]
fn turn_and_state_cleanup_uses_actual_citations_and_preserves_independent_current_words()
-> Result<()> {
    let f = Fixture::new()?;
    let first = f.store.add_turn(
        &f.sid,
        "one",
        0,
        "user",
        "我写下了灯塔。",
        "shown",
        std::slice::from_ref(&f.x),
    )?;
    let reply = f
        .store
        .add_turn(&f.sid, "one", 0, "assistant", "灯塔", "shown", &[])?;
    let second = f.store.add_turn(
        &f.sid,
        "two",
        0,
        "user",
        "我画了一条鲸鱼。",
        "shown",
        std::slice::from_ref(&f.y),
    )?;
    let mut state = f.store.session(&f.sid)?["state"].clone();
    state["latest_input"] = json!("我画了一条鲸鱼。");
    state["goal"] = json!("写下灯塔");
    state["field_evidence"]["goal"] = json!({"source_event_ids":[f.x]});
    state["reported_result"] = json!("画了鲸鱼");
    state["field_evidence"]["reported_result"] = json!({"source_event_ids":[f.y]});
    state["last_delivered_turn_id"] = json!(reply);
    state["last_delivered_hint"] = json!("灯塔");
    state["finish_memory_ids"] = json!([f.a, f.b, f.c]);
    f.store.checkpoint(&f.sid, &state)?;
    let preview = f.preview("withdraw_source", &f.x)?;
    let turns: BTreeSet<_> = serde_json::from_value(preview["impact"]["turn_ids"].clone())?;
    let bindings = preview["impact"]["affected_turns"].as_array().unwrap();
    assert!(bindings.contains(
        &json!({"turn_id":first,"request_id":"one","session_id":f.sid,
        "generation":0,"role":"user","status":"shown"})
    ));
    assert!(bindings.contains(
        &json!({"turn_id":reply,"request_id":"one","session_id":f.sid,
        "generation":0,"role":"assistant","status":"shown"})
    ));
    assert_eq!(turns, BTreeSet::from([first, reply]));
    f.commit(&preview)?;
    let session = f.store.session(&f.sid)?;
    let state = &session["state"];
    assert_eq!(state["goal"], "");
    assert_eq!(state["last_delivered_hint"], "");
    assert_eq!(state["latest_input"], "我画了一条鲸鱼。");
    assert_eq!(state["reported_result"], "画了鲸鱼");
    assert_eq!(state["finish_memory_ids"], json!([f.c]));
    assert_eq!(session["turns"][0]["turn_id"], second);
    Ok(())
}

#[test]
fn explicit_replacement_is_independent_unless_a_producer_recorded_a_dependency() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::open(dir.path().join("correction.db"), "real")?;
    let lid = s(&store.create_learner("A", "zh", "guided")?, "learner_id").to_owned();
    let sid = s(&store.create_session(&lid)?, "session_id").to_owned();
    let x = store.event(&lid, &sid, "learner_report", &json!({"text":"原来的名字"}))?;
    let a =
        remember(&store, &lid, "原来的名字", &[&x])?.ok_or_else(|| anyhow!("missing memory"))?;
    let old = store.preview_selective_forget(&lid, "forget_summary", &a)?;
    let edited = store.correct_memory(&lid, &a, "更正后的名字")?;
    assert!(
        store
            .commit_selective_forget(&lid, "forget_summary", &a, 0, s(&old, "preview_digest"))
            .is_err()
    );
    let now = store.preview_selective_forget(&lid, "forget_summary", &a)?;
    assert_eq!(affected(&now), BTreeSet::from([a.clone()]));
    store.commit_selective_forget(
        &lid,
        "forget_summary",
        &a,
        now["learner_epoch"].as_i64().unwrap(),
        s(&now, "preview_digest"),
    )?;
    assert_eq!(
        store.memory_evidence(&lid, &edited)?["memory"]["content"],
        "更正后的名字"
    );
    Ok(())
}

#[test]
fn an_applied_candidate_is_redacted_and_a_fresh_job_cannot_recreate_it() -> Result<()> {
    let f = Fixture::new()?;
    let source = f.store.record_education_event(
        &f.lid,
        &f.sid,
        "simulated",
        "learner_statement",
        &json!({"text":"我想写一首关于鲸鱼的诗。"}),
    )?;
    let id = s(&source, "event_id");
    let payload = json!({"kind":"learning_goal","claim_type":"stated_goal","content":"我想写一首关于鲸鱼的诗。",
        "scope":"current_activity","support_level":"unknown","source_event_ids":[id],
        "source_event_versions":{id:source["event_version"]},"source_quotes":[{"event_id":id,"quote":"我想写一首关于鲸鱼的诗。"}],
        "importance":{"goal_relevance":2,"continuity":1,"novel_change":0,"explicit_request":0}});
    let stage = || -> Result<(String, String)> {
        let job = f.queue(id)?;
        let receipt = f
            .store
            .claim_memory_job("synthetic", &MemoryJobLimits::default(), 1_001)?
            .unwrap()["receipt"]
            .clone();
        let staged =
            f.store
                .stage_memory_candidates(&receipt, std::slice::from_ref(&payload), 1_002)?;
        Ok((job, s(&staged[0], "candidate_id").to_owned()))
    };
    let (job, first) = stage()?;
    let applied = f
        .store
        .apply_memory_candidate(&f.lid, &first, &["learning_goal"], 1_003)?;
    let mid = s(&applied["memory"], "memory_id");
    let preview = f.preview("forget_summary", mid)?;
    assert_eq!(preview["impact"]["candidate_ids"], json!([first]));
    f.commit(&preview)?;
    assert!(f.store.memory_job_status(&f.lid, &job)?["candidates"][0]["payload"].is_null());
    assert_eq!(f.store.source_events(&f.lid, &[id.into()])?.len(), 1);
    f.store.bump(&f.sid, "idle")?;
    let (_, second) = stage()?;
    assert!(
        f.store
            .apply_memory_candidate(&f.lid, &second, &["learning_goal"], 1_004)
            .is_err()
    );
    assert!(
        f.store
            .memories(&f.lid)?
            .iter()
            .all(|m| m["kind"] != "learning_goal")
    );
    Ok(())
}

#[test]
fn question_withdrawal_invalidates_the_answer_summary_and_retains_the_raw_answer() -> Result<()> {
    use ai_tutor::store::{
        AnswerIdentity, AnswerInput, AnswerIntent, AnswerRevision, AnswerSourceRef, QuestionIntent,
    };
    let f = Fixture::new()?;
    let identity = AnswerIdentity {
        namespace: "simulator".into(),
        learner_id: f.lid.clone(),
        session_id: f.sid.clone(),
        activity_id: s(&f.store.session(&f.sid)?, "activity_id").into(),
        learner_epoch: 0,
        generation: 0,
    };
    let question = f.store.record_learning_question(&QuestionIntent {
        identity: identity.clone(),
        text: "1/2 + 1/3 等于多少？".into(),
    })?;
    let qid = s(&question, "event_id");
    let answer = f.store.record_learner_answer(&AnswerIntent {
        identity,
        request_id: "question-withdrawal".into(),
        question: AnswerSourceRef {
            event_id: qid.into(),
            event_version: question["event_version"].as_i64().unwrap(),
        },
        text: "2/5".into(),
        input: AnswerInput::Typed {},
        revision: AnswerRevision::Initial {},
        hint: None,
    })?;
    let aid = s(&answer, "event_id");
    let candidate = f.store.learner_answer_candidate(&f.lid, &f.sid, aid)?;
    f.queue(aid)?;
    let receipt = f
        .store
        .claim_memory_job("synthetic", &MemoryJobLimits::default(), 1_001)?
        .unwrap()["receipt"]
        .clone();
    let staged = f
        .store
        .stage_memory_candidates(&receipt, &[candidate], 1_002)?;
    let applied = f.store.apply_memory_candidate(
        &f.lid,
        s(&staged[0], "candidate_id"),
        &["concept_evidence"],
        1_003,
    )?;
    let mid = s(&applied["memory"], "memory_id");
    let derivative = remember(&f.store, &f.lid, "引用作答证据的派生摘要", &[&f.z])?.unwrap();
    f.store
        .register_memory_dependency(&f.lid, &derivative, mid)?;
    assert!(
        f.store
            .correct_memory(&f.lid, &derivative, "把错误答为已经掌握")
            .is_err()
    );
    let preview = f.preview("withdraw_source", qid)?;
    assert_eq!(
        preview["impact"]["answer_event_ids_losing_context"],
        json!([aid])
    );
    let records = preview["impact"]["memories"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    assert!(records.contains(&json!({"id":mid,"reason":"answer_evidence_withdrawn"})));
    assert!(records.contains(&json!({"id":derivative,"reason":"derived_from_summary"})));
    f.commit(&preview)?;
    assert!(
        f.store
            .learner_answer_evidence(&f.lid, &f.sid, aid)
            .is_err()
    );
    assert_eq!(
        f.store.source_events(&f.lid, &[aid.into()])?[0]["content"]["text"],
        "2/5"
    );
    assert!(
        f.store.session(&f.sid)?["turns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["content"] == "2/5")
    );
    assert!(!f.live(mid) && !f.live(&derivative) && f.live(&f.c));
    Ok(())
}

#[test]
fn legacy_hint_without_turn_id_clears_only_if_all_matching_deliveries_are_removed() -> Result<()> {
    for retain_twin in [false, true] {
        let f = Fixture::new()?;
        let hint = "请再看看。";
        f.store.add_turn(
            &f.sid,
            "old",
            0,
            "assistant",
            hint,
            "shown",
            std::slice::from_ref(&f.x),
        )?;
        if retain_twin {
            f.store.add_turn(
                &f.sid,
                "independent",
                0,
                "assistant",
                hint,
                "shown",
                std::slice::from_ref(&f.y),
            )?;
        }
        let mut state = f.store.session(&f.sid)?["state"].clone();
        state["last_delivered_hint"] = json!(hint);
        state
            .as_object_mut()
            .unwrap()
            .remove("last_delivered_turn_id");
        f.store.checkpoint(&f.sid, &state)?;
        f.commit(&f.preview("withdraw_source", &f.x)?)?;
        assert_eq!(
            f.store.session(&f.sid)?["state"]["last_delivered_hint"],
            if retain_twin { hint } else { "" }
        );
    }
    Ok(())
}

#[test]
fn withdrawing_a_mixed_job_keeps_the_review_metadata_of_its_independent_applied_candidate()
-> Result<()> {
    let f = Fixture::new()?;
    let inputs = [f.x.clone(), f.y.clone()];
    let job = f.store.enqueue_memory_job(
        &f.lid,
        &f.sid,
        &inputs,
        ai_tutor::kimi::memory_contract::PROMPT_VERSION,
        &MemoryJobLimits::default(),
        1_000,
    )?;
    let payload = |id: &str, quote: &str| {
        json!({
            "kind":"context_constraint","claim_type":"condition_limit","scope":"current_activity",
            "support_level":"unknown","content":quote,"source_event_ids":[id],
            "source_event_versions":{(id):1},"source_quotes":[{"event_id":id,"quote":quote}],
            "importance":{"goal_relevance":1,"continuity":0,"novel_change":0,"explicit_request":0}
        })
    };
    let receipt = f
        .store
        .claim_memory_job("synthetic", &MemoryJobLimits::default(), 1_001)?
        .unwrap()["receipt"]
        .clone();
    let candidates = f.store.stage_memory_candidates(
        &receipt,
        &[
            payload(&f.x, "我写下了灯塔。"),
            payload(&f.y, "我画了一条鲸鱼。"),
        ],
        1_002,
    )?;
    let removed = s(&candidates[0], "candidate_id");
    let retained = s(&candidates[1], "candidate_id");
    f.store
        .apply_memory_candidate(&f.lid, removed, &["context_constraint"], 1_003)?;
    let independent =
        f.store
            .apply_memory_candidate(&f.lid, retained, &["context_constraint"], 1_004)?;
    let mid = s(&independent["memory"], "memory_id");
    let preview = f.preview("withdraw_source", &f.x)?;
    assert_eq!(preview["impact"]["candidate_ids"], json!([removed]));
    f.commit(&preview)?;
    assert_eq!(
        f.store.memory_evidence(&f.lid, mid)?["education_metadata"],
        independent["education_metadata"]
    );
    let job = f.store.memory_job_status(&f.lid, s(&job, "job_id"))?;
    assert_eq!(job["status"], "invalidated");
    let rows = job["candidates"].as_array().unwrap();
    assert!(rows.iter().any(|row| row["candidate_id"] == retained
        && row["status"] == "applied"
        && row["payload"]["source_event_ids"] == json!([f.y])));
    assert!(
        rows.iter()
            .any(|row| row["candidate_id"] == removed && row["payload"].is_null())
    );
    assert!(f.live(&f.c));
    Ok(())
}

#[test]
fn stream_receipt_changes_stale_the_preview_and_an_open_speech_gate_cancels_current_work()
-> Result<()> {
    let f = Fixture::new()?;
    let turn = f.store.add_turn(
        &f.sid,
        "speech-x",
        0,
        "assistant",
        "合成的已显示提示。",
        "shown",
        &[],
    )?;
    f.store.db.execute(
        "INSERT INTO tutor_streams(request_id,turn_id,session_id,learner_id,generation,
        learner_epoch,phase,created_at,speech_gate,speech_gate_audio_epoch)
        VALUES('speech-x',?,?,?,0,0,'completed','fixture','open',1)",
        rusqlite::params![turn, f.sid, f.lid],
    )?;
    f.store.db.execute(
        "INSERT INTO tutor_segments(request_id,sequence,text,evidence,shown,speech_state)
        VALUES('speech-x',0,'合成的已显示提示。',?,1,'started')",
        [json!([f.x]).to_string()],
    )?;
    let first = f.preview("withdraw_source", &f.x)?;
    assert_eq!(
        first["impact"]["sessions_cancelling_pending_work"],
        json!([f.sid])
    );
    assert_eq!(
        first["impact"]["tutor_streams"],
        json!([{"request_id":"speech-x","turn_id":turn,"session_id":f.sid,"generation":0,"reason":"turn_erased"}])
    );
    assert_eq!(
        first["impact"]["tutor_segments"],
        json!([{"request_id":"speech-x","sequence":0,"reason":"turn_erased"}])
    );
    assert!(!first.to_string().contains("合成的已显示提示"));
    f.store.db.execute(
        "UPDATE tutor_segments SET speech_terminal_receipt=? WHERE request_id='speech-x'",
        [json!({"synthetic_receipt":1}).to_string()],
    )?;
    assert!(f.commit(&first).is_err());
    f.commit(&f.preview("withdraw_source", &f.x)?)?;
    assert_eq!(f.store.session(&f.sid)?["generation"], 1);
    assert!(
        f.store
            .one(
                "SELECT 1 FROM tutor_segments WHERE request_id='speech-x'",
                []
            )?
            .is_none()
    );

    // A stale provider completion in an older generation must not bump a
    // newer, independent request when the old source is withdrawn.
    let old = Fixture::new()?;
    old.store.add_turn(
        &old.sid,
        "old-input",
        0,
        "user",
        "旧来源",
        "shown",
        std::slice::from_ref(&old.x),
    )?;
    old.store.start_run("old-input", &old.lid, &old.sid, 0)?;
    old.store.bump(&old.sid, "generating")?;
    let current = old.store.add_turn(
        &old.sid,
        "current-input",
        1,
        "user",
        "当前来源",
        "shown",
        std::slice::from_ref(&old.y),
    )?;
    old.store
        .start_run("current-input", &old.lid, &old.sid, 0)?;
    let preview = old.preview("withdraw_source", &old.x)?;
    assert_eq!(
        preview["impact"]["sessions_cancelling_pending_work"],
        json!([])
    );
    old.commit(&preview)?;
    assert_eq!(old.store.session(&old.sid)?["generation"], 1);
    assert!(
        old.store
            .one("SELECT 1 FROM turns WHERE turn_id=?", [current])?
            .is_some()
    );
    assert_eq!(
        old.store
            .one(
                "SELECT status FROM provider_runs WHERE request_id='current-input'",
                []
            )?
            .unwrap()["status"],
        "running"
    );
    Ok(())
}

#[test]
fn reopening_before_the_additive_migration_preserves_sources_and_full_erasure_purges_orphan_edges()
-> Result<()> {
    let mut f = Fixture::new()?;
    let original = f.store.memory_evidence(&f.lid, &f.a)?;
    // Remove only this feature's additive schema to model an existing DB.
    f.store.db.execute_batch(
        "DROP TRIGGER selective_memory_deleted;
        DROP TRIGGER selective_learner_deleted; DROP TABLE selective_forget_decisions;
        DROP TABLE memory_summary_dependencies;",
    )?;
    f.store = Store::open(f.dir.path().join("graph.db"), "simulator")?;
    let reopened = f.store.memory_evidence(&f.lid, &f.a)?;
    assert_eq!(reopened["memory"], original["memory"]);
    assert_eq!(reopened["source_links"], original["source_links"]);
    let preview = f.preview("forget_summary", &f.a)?;
    assert_eq!(affected(&preview), BTreeSet::from([f.a.clone()]));
    f.commit(&preview)?;
    assert!(f.live(&f.b) && f.live(&f.c) && f.live(&f.d));

    let other = s(
        &f.store
            .create_learner("Another synthetic", "zh", "guided")?,
        "learner_id",
    )
    .to_owned();
    let sid = s(&f.store.create_session(&other)?, "session_id").to_owned();
    let eid = f.store.event(
        &other,
        &sid,
        "simulated",
        &json!({"text":"另一档案的原话。"}),
    )?;
    let input = remember(&f.store, &other, "另一原始摘要", &[&eid])?.unwrap();
    let derived = remember(&f.store, &other, "另一派生摘要", &[&eid])?.unwrap();
    let omitted = remember(&f.store, &other, "另一已遗忘摘要", &[&eid])?.unwrap();
    f.store
        .register_memory_dependency(&other, &derived, &input)?;
    let choice = f
        .store
        .preview_selective_forget(&other, "forget_summary", &omitted)?;
    f.store.commit_selective_forget(
        &other,
        "forget_summary",
        &omitted,
        choice["learner_epoch"].as_i64().unwrap(),
        s(&choice, "preview_digest"),
    )?;

    // A damaged DB can contain an edge with neither endpoint left. Per-row
    // memory deletion triggers cannot find this owner's orphan.
    f.store.db.execute(
        "INSERT INTO memory_summary_dependencies VALUES(?,?,?,?)",
        rusqlite::params!["simulator", f.lid, "missing-child", "missing-input"],
    )?;
    let counts = |owner: &str| -> Result<Value> {
        Ok(f.store
            .one(
                "SELECT
            (SELECT count(*) FROM memory_summary_dependencies WHERE learner_id=?1) AS edges,
            (SELECT count(*) FROM selective_forget_decisions WHERE learner_id=?1) AS decisions",
                [owner],
            )?
            .unwrap())
    };
    assert_eq!(counts(&f.lid)?, json!({"edges":1,"decisions":1}));
    assert_eq!(counts(&other)?, json!({"edges":1,"decisions":1}));
    f.store.forget(&f.lid, None)?;
    assert_eq!(counts(&f.lid)?, json!({"edges":0,"decisions":0}));
    assert_eq!(counts(&other)?, json!({"edges":1,"decisions":1}));
    assert!(f.store.memory_evidence(&other, &derived).is_ok());
    Ok(())
}

#[test]
fn ordinary_source_revision_blocks_transitive_summary_recall_edits_and_embedding_admission()
-> Result<()> {
    let f = Fixture::new()?;
    let source = f.store.record_education_event(
        &f.lid,
        &f.sid,
        "simulated",
        "learner_statement",
        &json!({"text":"我把新角色叫作琥珀。"}),
    )?;
    let raw = s(&source, "event_id");
    let input = remember(&f.store, &f.lid, "琥珀的原始记录", &[raw])?.unwrap();
    let first = remember(&f.store, &f.lid, "根据原始记录形成的琥珀摘要", &[&f.z])?.unwrap();
    let second = remember(&f.store, &f.lid, "琥珀的第二层摘要", &[&f.z])?.unwrap();
    f.store.register_memory_dependency(&f.lid, &first, &input)?;
    f.store
        .register_memory_dependency(&f.lid, &second, &first)?;
    assert!(f.live(&second));
    let key = EmbeddingProfile::E5NativeFp32.model_key();
    let old_work = f.store.embedding_work(&f.lid, &key, 32)?;
    let old = old_work
        .iter()
        .find(|snapshot| snapshot.memory_id == second)
        .unwrap();
    let mut vector = vec![0.0; EmbeddingProfile::E5NativeFp32.dimension()];
    vector[0] = 1.0;
    assert!(f.store.commit_memory_embedding(old, &key, &vector)?);

    let preview = f.preview("forget_summary", &second)?;
    f.store.revise_education_event(
        &f.lid,
        &f.sid,
        raw,
        "simulated",
        &json!({"text":"我更正角色的名字。"}),
    )?;
    let conflict = f.commit(&preview).unwrap_err();
    assert_eq!(
        Store::selective_forget_repreview(&conflict).unwrap()["action"],
        "preview"
    );
    for id in [&input, &first, &second] {
        assert!(!f.live(id));
    }
    assert!(
        f.store
            .correct_memory(&f.lid, &second, "已失效的旧摘要不能再次提升")
            .is_err()
    );
    assert!(f.live(&f.c));
    let page = f.store.memory_page(&f.lid, None, 100)?.0;
    assert!(
        page.iter()
            .all(|row| row["memory_id"] != first && row["memory_id"] != second)
    );
    assert!(page.iter().any(|row| row["memory_id"] == f.c));
    let recalled = f.store.recall_for_session(&f.sid, "琥珀", 5)?;
    assert!(
        recalled
            .iter()
            .all(|row| row["memory_id"] != first && row["memory_id"] != second)
    );
    assert!(!f.store.commit_memory_embedding(old, &key, &vector)?);
    let fresh: BTreeSet<_> = f
        .store
        .embedding_work(&f.lid, &key, 32)?
        .into_iter()
        .map(|v| v.memory_id)
        .collect();
    assert!(!fresh.contains(&first) && !fresh.contains(&second) && fresh.contains(&f.c));
    Ok(())
}

#[test]
fn upstream_ids_survive_legacy_deletion_and_a_corrupt_cycle_or_unrelated_activity_cannot_admit_a_summary()
-> Result<()> {
    let f = Fixture::new()?;
    let sibling = s(
        &f.store.create_session_with_kind(&f.lid, "story")?,
        "session_id",
    )
    .to_owned();
    let raw = f.store.event(
        &f.lid,
        &sibling,
        "simulated",
        &json!({"text":"同类但无关的另一段故事。"}),
    )?;
    let separate = remember(&f.store, &f.lid, "另一段独立故事", &[&raw])?.unwrap();
    assert!(
        f.store
            .register_memory_dependency(&f.lid, &separate, &f.a)
            .is_err()
    );
    assert!(
        f.store
            .register_memory_dependency(&f.lid, &f.d, &separate)
            .is_err()
    );
    f.store.db.execute(
        "INSERT INTO memory_summary_dependencies VALUES(?,?,?,?)",
        rusqlite::params!["simulator", f.lid, f.a, f.d],
    )?;
    assert!(!f.live(&f.a) && !f.live(&f.d) && f.live(&f.c));
    f.store.db.execute(
        "DELETE FROM memory_summary_dependencies WHERE derived_memory_id=? AND input_memory_id=?",
        rusqlite::params![f.a, f.d],
    )?;
    assert!(f.live(&f.d));
    f.store.forget(&f.lid, Some(&f.a))?;
    assert!(
        f.store
            .one("SELECT 1 FROM memories WHERE memory_id=?", [&f.a])?
            .is_none()
    );
    assert!(f.store.one("SELECT 1 FROM memory_summary_dependencies WHERE derived_memory_id=? AND input_memory_id=?",
        rusqlite::params![f.d,f.a])?.is_some());
    assert!(!f.live(&f.d) && f.live(&separate));
    Ok(())
}
