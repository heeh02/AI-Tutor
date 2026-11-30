//! Real context construction and memory-worker requests. No recognition,
//! consolidation model, browser visibility or physical playback is simulated as real evidence.
use ai_tutor::{
    context::{build_context, session_recall_query},
    kimi::memory_contract::{PROMPT_VERSION, SCHEMA_VERSION},
    memory_worker::{
        CancelFuture, MemoryConsolidator, MemoryWorker, MemoryWorkerMode, MemoryWorkerPolicy,
        ProviderFuture,
    },
    store::{ConfirmedInputSource, Store, s},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex};
use tokio::sync::watch;

struct Lesson {
    _dir: tempfile::TempDir,
    store: Store,
    learner: Value,
    sid: String,
}
impl Lesson {
    fn new(namespace: &str) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("lesson.db"), namespace)?;
        let learner = store.create_learner("Synthetic projection fixture", "zh", "guided")?;
        let session = store.create_session_with_kind(s(&learner, "learner_id"), "curiosity")?;
        Ok(Self {
            _dir: dir,
            store,
            learner,
            sid: s(&session, "session_id").into(),
        })
    }
    fn input(&self, rid: &str, words: &str, origin: ConfirmedInputSource) -> Result<Value> {
        self.store.record_confirmed_learner_input(
            s(&self.learner, "learner_id"),
            &self.sid,
            0,
            rid,
            words,
            origin,
        )
    }
    fn context(&self, event: &Value, words: &str) -> Result<Value> {
        build_context(
            &self.store,
            &self.store.session(&self.sid)?,
            &self.learner,
            words,
            s(event, "event_id"),
            &json!({}),
        )
    }
}

#[test]
fn ungrounded_legacy_checkpoint_and_empty_attempt_do_not_become_child_facts() -> Result<()> {
    let f = Lesson::new("simulator")?;
    let mut state = f.store.session(&f.sid)?["state"].clone();
    state["goal"] = json!("unverified old model goal");
    state["stage"] = json!("completed");
    state["reported_result"] = json!("unverified old success");
    state["pending_step"] = json!("unverified model suggestion");
    state["modules"] = json!(["unverified hardware"]);
    state["modules_source"] = json!("operator_confirmed");
    state["session_preferences"] =
        json!({"explicit_request":"unverified preference","help_style":"direct"});
    state["attempts"] = json!([{"report":"unverified empty-source attempt","source_event_ids":[]}]);
    f.store.checkpoint(&f.sid, &state)?;
    let event = f.input("continue", "继续", ConfirmedInputSource::Typed)?;
    let session = f.store.session(&f.sid)?;
    assert!(!session_recall_query(&f.store, &session, "继续")?.contains("unverified"));
    let context = f.context(&event, "继续")?;
    // The unknown-field names are diagnostic metadata, without the old bodies.
    assert!(!context.to_string().contains("unverified old"));
    assert!(!context.to_string().contains("unverified model"));
    assert!(!context.to_string().contains("unverified hardware"));
    assert!(!context.to_string().contains("unverified preference"));
    assert!(!context.to_string().contains("unverified empty-source"));
    assert_eq!(context["task"]["stage"], "goal_setting");
    assert_eq!(context["task"]["attempts"], json!([]));
    assert_eq!(context["help_style"], "guided");
    assert_eq!(context["current_hardware_status"], "not_applicable");
    assert_eq!(f.store.session(&f.sid)?["state"], state);
    // A retained source changes the interpretation without rewriting history.
    let goal = f.input("goal", "看看月亮", ConfirmedInputSource::Typed)?;
    state["goal"] = json!("看看月亮");
    state["field_evidence"]["goal"] = json!({"source_event_ids":[goal["event_id"]]});
    f.store.checkpoint(&f.sid, &state)?;
    assert_eq!(
        session_recall_query(&f.store, &f.store.session(&f.sid)?, "继续")?,
        "看看月亮"
    );
    assert_eq!(f.context(&event, "继续")?["task"]["goal"], "看看月亮");
    Ok(())
}

#[test]
fn legacy_audio_status_is_not_a_text_display_witness_but_late_shown_is() -> Result<()> {
    let f = Lesson::new("simulator")?;
    let input = f.input("current", "这个故事怎么继续？", ConfirmedInputSource::Typed)?;
    let tid = f.store.add_turn(
        &f.sid,
        "hint",
        0,
        "assistant",
        "ONLY AFTER SHOWN",
        "generated",
        &[],
    )?;
    // This is a software state receipt, not a physical audio assertion.
    f.store.acknowledge(&f.sid, &tid, "speech_started")?;
    let unheard = f.context(&input, "这个故事怎么继续？")?;
    assert!(!unheard.to_string().contains("ONLY AFTER SHOWN"));
    f.store.acknowledge(&f.sid, &tid, "shown")?;
    let shown = f.context(&input, "这个故事怎么继续？")?;
    assert_eq!(shown["task"]["last_delivered_hint"], "ONLY AFTER SHOWN");
    assert!(
        shown["recent_delivered_dialogue"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["turn_id"] == tid)
    );
    let revision = f.store.state_revision(&f.sid)?;
    f.store.acknowledge(&f.sid, &tid, "shown")?;
    assert_eq!(f.store.state_revision(&f.sid)?, revision);
    Ok(())
}

struct Capture(Mutex<Option<Value>>);
impl MemoryConsolidator for Capture {
    fn consolidate<'a>(
        &'a self,
        request: &'a Value,
        started: watch::Sender<bool>,
    ) -> ProviderFuture<'a> {
        Box::pin(async move {
            *self.0.lock().unwrap() = Some(request.clone());
            started.send_replace(true);
            Ok(json!({"schema_version":SCHEMA_VERSION,"candidates":[]}))
        })
    }
    fn cancel<'a>(&'a self, _id: &'a str) -> CancelFuture<'a> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn foreground_and_background_keep_accepted_words_and_remove_raw_asr() -> Result<()> {
    let f = Lesson::new("simulator")?;
    let accepted = "  小鲸鱼看见月亮\n";
    let original = "PRIVATE WRONG ASR 金鱼";
    let event = f.input(
        "voice",
        accepted,
        ConfirmedInputSource::AsrConfirmed {
            transcript: original.into(),
        },
    )?;
    let current = f.input("next", "继续", ConfirmedInputSource::Typed)?;
    let foreground = f.context(&current, "继续")?;
    assert!(!foreground.to_string().contains(original));
    assert!(foreground.to_string().contains("小鲸鱼看见月亮"));
    let lid = s(&f.learner, "learner_id");
    let eid = s(&event, "event_id");
    let source = f.store.source_events(lid, &[eid.into()])?.pop().unwrap();
    assert_eq!(source["content"]["asr_transcript"], original);
    let job = f.store.enqueue_memory_job(
        lid,
        &f.sid,
        &[eid.into()],
        PROMPT_VERSION,
        &Default::default(),
        chrono::Utc::now().timestamp_millis(),
    )?;
    let stores = Mutex::new(HashMap::from([("simulator".into(), f.store)]));
    let provider = Capture(Mutex::new(None));
    let result = MemoryWorker::new()
        .run_job(
            &stores,
            &provider,
            "simulator",
            &MemoryWorkerPolicy {
                mode: MemoryWorkerMode::OptInSimulator,
                ..Default::default()
            },
            s(&job, "job_id"),
        )
        .await?;
    assert_eq!(result["status"], "shadow_staged");
    let background = provider.0.lock().unwrap().clone().unwrap();
    assert!(!background.to_string().contains(original));
    assert_eq!(
        background["context"]["sources"][0]["content"]["text"],
        accepted
    );
    let fg = foreground["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["event_id"] == eid)
        .unwrap();
    for field in ["event_id", "event_kind", "event_version", "source_type"] {
        assert_eq!(fg[field], background["context"]["sources"][0][field]);
    }
    assert_eq!(
        background["context"]["sources"][0]["content"]["input_source"],
        "asr_confirmed"
    );
    Ok(())
}

#[test]
fn real_background_jobs_reject_operator_fixture_sources_before_claim_or_send() -> Result<()> {
    let f = Lesson::new("real")?;
    let lid = s(&f.learner, "learner_id");
    let event = f.store.record_education_event(
        lid,
        &f.sid,
        "learner_report",
        "observation",
        &json!({"text":"operator synthetic data","synthetic_fixture":true}),
    )?;
    assert!(
        f.store
            .enqueue_memory_job(
                lid,
                &f.sid,
                &[s(&event, "event_id").into()],
                PROMPT_VERSION,
                &Default::default(),
                chrono::Utc::now().timestamp_millis()
            )
            .is_err()
    );
    assert_eq!(
        f.store
            .one("SELECT COUNT(*) AS n FROM memory_jobs", [])?
            .unwrap()["n"],
        0
    );
    Ok(())
}
