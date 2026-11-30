//! A retained report, explicit continuation and local vector all derive from
//! one synthetic ancestor. The current learner input is independently sourced.
use ai_tutor::{
    context::build_context,
    kimi::memory_contract::PROMPT_VERSION,
    memory_embedding::EmbeddingProfile,
    store::{
        AnswerIdentity, CandidateRanking, ConfirmedInputSource, ForgetConfirmationIntentV2,
        LearningEvidenceQueryV2, MemoryJobLimits, QueryEmbedding, Store, s,
    },
};
use anyhow::Result;
use serde_json::{Value, json};

const WORDS: &str = "Orchid observation: violet mark 7462.";

#[test]
fn withdrawing_a_continued_source_retires_its_live_context_shadow_and_both_retrieval_paths()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.sqlite3");
    let store = Store::open(&path, "simulator")?;
    let peer = Store::open(&path, "simulator")?;
    let learner = store.create_learner("synthetic continuation", "en", "guided")?;
    let lid = s(&learner, "learner_id");
    let parent = store.create_session_with_kind(lid, "curiosity")?;
    let ancestor = s(&parent, "session_id");
    let source = store.record_education_event(
        lid,
        ancestor,
        "simulated",
        "learner_statement",
        &json!({"text":WORDS}),
    )?;
    let eid = s(&source, "event_id");
    let mut state = parent["state"].clone();
    state["goal"] = json!(WORDS);
    state["field_evidence"]["goal"] = json!({"source_event_ids":[eid]});
    store.checkpoint(ancestor, &state)?;
    let memory = |words: &str| -> Result<String> {
        Ok(store.add_memory(lid,
        &json!({"kind":"reported_progress","scope":"current_activity","content":words,"source_event_ids":[eid]}),0)?.unwrap())
    };
    let shared = memory("Orchid summary that stays until its source goes")?;
    let first = memory("Orchid summary explicitly forgotten")?;
    let summary = peer.preview_selective_forget(lid, "forget_summary", &first)?;
    peer.commit_selective_forget(
        lid,
        "forget_summary",
        &first,
        0,
        s(&summary, "preview_digest"),
    )?;
    assert_eq!(
        store.source_events(lid, &[eid.to_owned()])?[0]["content"]["text"],
        WORDS
    );
    assert_eq!(
        store.memory_evidence(lid, &shared)?["sources"][0]["event_id"],
        eid
    );

    store.finish_session(ancestor)?;
    let old_generation = store.session(ancestor)?["generation"].as_i64().unwrap();
    let cancelled = store.bump(ancestor, "idle")?;
    let continued = store.continue_finished_session(
        lid,
        ancestor,
        "explicit-revisit",
        ancestor,
        old_generation,
        cancelled,
    )?;
    let sid = s(&continued, "session_id");
    let child = store.session(sid)?;
    let selection = child["continuation"]["selection_event_id"].clone();
    assert_eq!(child["continuation"]["goal"]["text"], WORDS);
    let input = store.record_confirmed_learner_input(
        lid,
        sid,
        child["generation"].as_i64().unwrap(),
        "e13-independent-request",
        "Continue",
        ConfirmedInputSource::Typed,
    )?;
    let user_eid = s(&input, "event_id");
    let context = || -> Result<Value> {
        build_context(
            &store,
            &store.session(sid)?,
            &learner,
            "Continue",
            user_eid,
            &json!({}),
        )
    };
    let identity = || -> Result<AnswerIdentity> {
        Ok(AnswerIdentity {
            namespace: "simulator".into(),
            learner_id: lid.into(),
            learner_epoch: 0,
            session_id: sid.into(),
            activity_id: s(&child, "activity_id").into(),
            generation: store.session(sid)?["generation"].as_i64().unwrap(),
        })
    };
    let report = || -> Result<Value> {
        store.learning_evidence_page(&LearningEvidenceQueryV2 {
            schema_version: 2,
            identity: identity()?,
            before: None,
            limit: 32,
        })
    };
    let prepared_context = context()?;
    assert!(prepared_context.to_string().contains(WORDS));
    assert!(report()?.to_string().contains(WORDS));
    store.start_run("e13-independent-request", lid, sid, 0)?;
    store.bind_tutor_context(
        &json!({"request_id":"e13-independent-request","learner_id":lid,"session_id":sid,
        "generation":child["generation"],"context":prepared_context}),
    )?;
    let profile = EmbeddingProfile::E5NativeFp32;
    let key = profile.model_key();
    let pending = peer
        .embedding_work(lid, &key, 20)?
        .into_iter()
        .find(|item| item.memory_id == shared)
        .unwrap();
    let mut vector = vec![0.0; profile.dimension()];
    vector[0] = 1.0;
    assert!(peer.commit_memory_embedding(&pending, &key, &vector)?);
    let lookup_vector = || {
        store.recall_candidates_for_session_ranked(
            sid,
            "Orchid",
            QueryEmbedding {
                model_key: &key,
                values: &vector,
            },
            5,
            CandidateRanking::DenseOnly,
        )
    };
    assert!(
        lookup_vector()?
            .iter()
            .any(|row| row.memory["memory_id"] == shared)
    );
    assert!(
        store
            .recall_for_session(sid, "Orchid", 5)?
            .iter()
            .any(|row| row["memory_id"] == shared)
    );

    let limits = MemoryJobLimits::default();
    let stamp = chrono::Utc::now().timestamp_millis();
    let job =
        peer.enqueue_memory_job(lid, ancestor, &[eid.into()], PROMPT_VERSION, &limits, stamp)?;
    let jid = s(&job, "job_id");
    let claim = peer
        .claim_memory_job_for("staging-worker", &limits, stamp + 1, jid)?
        .unwrap();
    let candidates=peer.stage_memory_candidates(&claim["receipt"],&[json!({"kind":"learning_goal",
        "claim_type":"stated_goal","content":WORDS,"scope":"current_activity","source_event_ids":[eid],
        "source_event_versions":{eid:source["event_version"]},"source_quotes":[{"event_id":eid,"quote":WORDS}],
        "support_level":"unknown","importance":{"goal_relevance":1,"continuity":1,"novel_change":0,"explicit_request":0}})],stamp+2)?;
    let cid = s(&candidates[0], "candidate_id");
    let preview = store.preview_selective_forget(lid, "withdraw_source", eid)?;
    assert!(
        preview["impact"]["candidate_ids"]
            .as_array()
            .unwrap()
            .contains(&json!(cid))
    );
    assert!(
        preview["impact"]["embedding_indexes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["memory_id"] == shared)
    );
    assert!(
        preview["impact"]["request_inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["request_id"] == "e13-independent-request")
    );
    let intent = ForgetConfirmationIntentV2 {
        schema_version: 2,
        confirmation_id: "ancestor-withdrawal".into(),
        identity: identity()?,
        mode: "withdraw_source".into(),
        target_id: eid.into(),
        preview_digest: s(&preview, "preview_digest").into(),
    };
    store.commit_forget_confirmation_v2(&intent)?;
    assert_eq!(
        peer.lookup_forget_confirmation_v2(&intent)?["impact"],
        preview["impact"]
    );
    assert!(!peer.commit_memory_embedding(&pending, &key, &vector)?);
    assert!(lookup_vector()?.is_empty());
    assert!(store.recall_for_session(sid, "Orchid", 5)?.is_empty());
    assert!(store.memory_evidence(lid, &shared).is_err());
    assert!(!report()?.to_string().contains(WORDS));
    assert!(!context()?.to_string().contains(WORDS));
    assert!(
        !store
            .session_catalog(lid, None, 20)?
            .to_string()
            .contains(WORDS)
    );
    assert_eq!(
        store.session(sid)?["continuation"]["selection_event_id"],
        selection
    );
    assert_eq!(
        store.source_events(lid, &[user_eid.into()])?[0]["content"]["text"],
        "Continue"
    );
    assert_eq!(peer.memory_job_status(lid, jid)?["status"], "invalidated");
    assert!(peer.memory_job_status(lid, jid)?["candidates"][0]["payload"].is_null());
    assert!(
        peer.review_memory_candidate(lid, ancestor, cid, "retain", stamp + 3)
            .is_err()
    );
    assert!(
        !peer
            .memory_review_snapshot(lid, ancestor)?
            .to_string()
            .contains(WORDS)
    );
    Ok(())
}
