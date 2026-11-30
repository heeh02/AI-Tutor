//! Invoke the production MemoryWorker and versioned Store review against a
//! controlled TCP peer. A connected socket and a complete prompt have separate receipts.
use ai_tutor::{
    kimi::memory_contract::SCHEMA_VERSION,
    memory_worker::{
        CancelFuture, MemoryConsolidator, MemoryWorker, MemoryWorkerMode, MemoryWorkerPolicy,
        ProviderFuture,
    },
    store::{MemoryJobLimits, Store, s},
};
use anyhow::Result;
use rusqlite::params;
use serde_json::{Value, json};
use std::{collections::HashMap, net::SocketAddr, sync::Mutex, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::Notify,
};

struct Fixture {
    _dir: tempfile::TempDir,
    stores: Mutex<HashMap<String, Store>>,
    writer: Store,
    lid: String,
    sid: String,
    source: String,
}

impl Fixture {
    fn new(shared_activity: bool) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("review.sqlite3");
        let store = Store::open(&path, "simulator")?;
        let writer = Store::open(&path, "simulator")?;
        let learner = store.create_learner("synthetic review", "en", "guided")?;
        let lid = s(&learner, "learner_id").to_owned();
        let earlier = store.create_session(&lid)?;
        store.record_education_event(
            &lid,
            s(&earlier, "session_id"),
            "simulated",
            "observation",
            &json!({"text":"OUTSIDE_EARLIER_SESSION"}),
        )?;
        let other = store.create_learner("synthetic control", "en", "guided")?;
        let other_lid = s(&other, "learner_id");
        let other_session = store.create_session(other_lid)?;
        store.record_education_event(
            other_lid,
            s(&other_session, "session_id"),
            "simulated",
            "observation",
            &json!({"text":"OUTSIDE_LEARNER"}),
        )?;
        let current = store.create_session_with_kind(&lid, "curiosity")?;
        let sid = s(&current, "session_id").to_owned();
        if shared_activity {
            // Older unbound sessions can contain the same activity identifier.
            // No explicit continuation to either of these sessions was selected.
            for old in [&earlier, &other_session] {
                store.db.execute(
                    "UPDATE sessions SET activity_id=? WHERE session_id=?",
                    params![s(&current, "activity_id"), s(old, "session_id")],
                )?;
            }
        }
        let source = store.record_education_event(
            &lid,
            &sid,
            "simulated",
            "observation",
            &json!({"text":"SELECTED_ORCHID_V7"}),
        )?;
        let real = Store::open(dir.path().join("namespace-control.sqlite3"), "real")?;
        let control = real.create_learner("synthetic namespace control", "en", "guided")?;
        let control_lid = s(&control, "learner_id");
        let control_session = real.create_session(control_lid)?;
        real.record_education_event(
            control_lid,
            s(&control_session, "session_id"),
            "learner_report",
            "observation",
            &json!({"text":"OUTSIDE_NAMESPACE"}),
        )?;
        Ok(Self {
            _dir: dir,
            stores: Mutex::new(HashMap::from([
                ("simulator".into(), store),
                ("real".into(), real),
            ])),
            writer,
            lid,
            sid,
            source: s(&source, "event_id").to_owned(),
        })
    }

    fn version(&self) -> Result<Value> {
        let snapshot = self.writer.memory_review_snapshot(&self.lid, &self.sid)?;
        Ok(
            json!({"expected_generation":snapshot["generation"],"expected_epoch":snapshot["epoch"],
            "expected_state_revision":snapshot["state_revision"]}),
        )
    }

    fn prepare(&self, expected: &Value) -> Result<String> {
        let prompt = self.writer.prepare_memory_review_if_current(
            &self.lid,
            &self.sid,
            expected,
            &MemoryJobLimits::default(),
            chrono::Utc::now().timestamp_millis(),
        )?;
        Ok(s(&prompt["job"], "job_id").to_owned())
    }

    fn withdraw(&self) -> Result<Value> {
        let p = self
            .writer
            .preview_selective_forget(&self.lid, "withdraw_source", &self.source)?;
        self.writer.commit_selective_forget(
            &self.lid,
            "withdraw_source",
            &self.source,
            p["learner_epoch"].as_i64().unwrap(),
            s(&p, "preview_digest"),
        )
    }
}

struct TcpProvider {
    address: SocketAddr,
    handshake: Notify,
    permit_write: Notify,
    written_request: Mutex<Option<String>>,
}

impl MemoryConsolidator for TcpProvider {
    fn consolidate<'a>(
        &'a self,
        request: &'a Value,
        started: tokio::sync::watch::Sender<bool>,
    ) -> ProviderFuture<'a> {
        Box::pin(async move {
            let mut socket = BufReader::new(TcpStream::connect(self.address).await?);
            started.send_replace(true);
            self.handshake.notify_one();
            self.permit_write.notified().await;
            let mut prompt = serde_json::to_vec(request)?;
            prompt.push(b'\n');
            socket.get_mut().write_all(&prompt).await?;
            *self.written_request.lock().unwrap() = Some(s(request, "request_id").to_owned());
            let mut result = String::new();
            socket.read_line(&mut result).await?;
            Ok(serde_json::from_str(&result)?)
        })
    }

    fn prompt_write_completed(&self, request: &Value) -> bool {
        self.written_request.lock().unwrap().as_deref() == Some(s(request, "request_id"))
    }

    fn cancel<'a>(&'a self, _: &'a str) -> CancelFuture<'a> {
        Box::pin(async { Ok(()) })
    }
}

fn candidate_response(request: &Value) -> Value {
    let source = &request["context"]["sources"][0];
    let id = s(source, "event_id");
    let text = &source["content"]["text"];
    json!({"schema_version":SCHEMA_VERSION,"candidates":[{"kind":"trial_observation","claim_type":"reported_observation",
        "content":text,"scope":"current_activity","source_event_ids":[id],"source_event_versions":{id:source["event_version"]},
        "source_quotes":[{"event_id":id,"quote":text}],"support_level":"unknown",
        "importance":{"goal_relevance":1,"continuity":1,"novel_change":1,"explicit_request":0}}]})
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Interleaving {
    BeforeWrite,
    AfterWrite,
    CollidingActivity,
    Retain,
}

async fn exercise(order: Interleaving) -> Result<()> {
    let f = Fixture::new(order == Interleaving::CollidingActivity)?;
    let job = f.prepare(&f.version()?)?;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let provider = TcpProvider {
        address: listener.local_addr()?,
        handshake: Notify::new(),
        permit_write: Notify::new(),
        written_request: Mutex::new(None),
    };
    let policy = MemoryWorkerPolicy {
        mode: MemoryWorkerMode::OptInSimulator,
        limits: MemoryJobLimits::default(),
    };
    let worker = MemoryWorker::new();
    let task = worker.run_job(&f.stores, &provider, "simulator", &policy, &job);
    let peer = async {
        let (socket, _) = listener.accept().await?;
        let mut socket = BufReader::new(socket);
        provider.handshake.notified().await;
        let handshake_preview =
            f.writer
                .preview_selective_forget(&f.lid, "withdraw_source", &f.source)?;
        let mut request = String::new();
        if order == Interleaving::BeforeWrite {
            let receipt = f.withdraw()?;
            let attempt = &receipt["impact"]["active_job_attempts"][0];
            assert_eq!(attempt["status"], "started");
            assert!(attempt["prompt_write_completed"].is_null());
            provider.permit_write.notify_one();
            // The connected peer sees EOF with no prompt bytes.
            assert_eq!(socket.read_line(&mut request).await?, 0);
            return Ok::<_, anyhow::Error>(());
        }
        provider.permit_write.notify_one();
        assert!(socket.read_line(&mut request).await? > 0);
        let delivered: Value = serde_json::from_str(&request)?;
        assert_eq!(delivered["learner_id"], f.lid);
        assert_eq!(delivered["session_id"], f.sid);
        assert_eq!(delivered["context"]["namespace"], "simulator");
        let sources = delivered["context"]["sources"].as_array().unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0]["event_id"], f.source);
        assert_eq!(sources[0]["content"]["text"], "SELECTED_ORCHID_V7");
        assert!(!request.contains("OUTSIDE_"));
        if order == Interleaving::AfterWrite {
            let stale = f
                .writer
                .commit_selective_forget(
                    &f.lid,
                    "withdraw_source",
                    &f.source,
                    0,
                    s(&handshake_preview, "preview_digest"),
                )
                .unwrap_err();
            assert_eq!(
                Store::selective_forget_repreview(&stale).unwrap()["code"],
                "stale_preview"
            );
            let receipt = f.withdraw()?;
            assert_eq!(
                receipt["impact"]["active_job_attempts"][0]["prompt_write_completed"],
                true
            );
        }
        let mut reply = serde_json::to_vec(&candidate_response(&delivered))?;
        reply.push(b'\n');
        socket.get_mut().write_all(&reply).await?;
        Ok(())
    };
    let (result, peer) =
        tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(task, peer) }).await?;
    peer?;
    let status = f.writer.memory_job_status(&f.lid, &job)?;
    assert_eq!(status["attempts"], 1);
    assert!(status["attempt_receipts"][0]["started_at_ms"].is_number());
    assert_eq!(
        status["attempt_receipts"][0]["prompt_written_at_ms"].is_number(),
        order != Interleaving::BeforeWrite
    );
    assert!(f.writer.memories(&f.lid)?.is_empty());
    if matches!(
        order,
        Interleaving::Retain | Interleaving::CollidingActivity
    ) {
        assert_eq!(result?["status"], "shadow_staged");
        let review = f.writer.memory_review_snapshot(&f.lid, &f.sid)?;
        assert_eq!(review["candidates"].as_array().unwrap().len(), 1);
        let can_retain = order == Interleaving::Retain;
        assert_eq!(review["candidates"][0]["can_retain"], can_retain);
        let cid = s(&review["candidates"][0], "candidate_id");
        let retained = f.writer.review_memory_candidate(
            &f.lid,
            &f.sid,
            cid,
            "retain",
            chrono::Utc::now().timestamp_millis(),
        );
        if can_retain {
            let retained = retained?;
            assert_eq!(retained["status"], "applied");
            let evidence = f
                .writer
                .memory_evidence(&f.lid, s(&retained, "memory_id"))?;
            assert_eq!(evidence["sources"].as_array().unwrap().len(), 1);
            assert_eq!(evidence["sources"][0]["session_id"], f.sid);
        } else {
            // The provider saw this one selected session, but a persistent
            // current-activity memory cannot name the ambiguous activity ID.
            assert!(retained.is_err());
            assert!(f.writer.memories(&f.lid)?.is_empty());
        }
        f.withdraw()?;
        assert!(
            f.writer
                .review_memory_candidate(
                    &f.lid,
                    &f.sid,
                    cid,
                    "retain",
                    chrono::Utc::now().timestamp_millis()
                )
                .is_err()
        );
        assert!(
            f.writer.memory_review_snapshot(&f.lid, &f.sid)?["candidates"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    } else {
        assert_eq!(result?["status"], "invalidated");
        assert_eq!(status["status"], "invalidated");
        assert_eq!(status["source_snapshot"], json!([]));
        assert_eq!(status["candidates"], json!([]));
    }
    assert_eq!(
        f.stores.lock().unwrap()["real"].db.query_row(
            "SELECT count(*) FROM memory_job_attempts",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    Ok(())
}

#[tokio::test]
async fn withdrawn_after_handshake_and_before_prompt_sends_no_payload_bytes() -> Result<()> {
    exercise(Interleaving::BeforeWrite).await
}

#[tokio::test]
async fn withdrawn_after_prompt_write_preserves_transmission_and_discards_late_reply() -> Result<()>
{
    exercise(Interleaving::AfterWrite).await
}

#[tokio::test]
async fn same_activity_id_does_not_expand_a_review_or_authorize_ambiguous_retention() -> Result<()>
{
    exercise(Interleaving::CollidingActivity).await
}

#[tokio::test]
async fn explicit_retain_persists_a_candidate_with_an_unambiguous_activity() -> Result<()> {
    exercise(Interleaving::Retain).await
}

#[test]
fn manual_review_checks_the_original_versions_inside_the_selection_transaction() -> Result<()> {
    let f = Fixture::new(false)?;
    let expected = f.version()?;
    for field in [
        "expected_generation",
        "expected_epoch",
        "expected_state_revision",
    ] {
        let mut stale = expected.clone();
        stale[field] = json!(expected[field].as_i64().unwrap() + 1);
        assert!(f.prepare(&stale).is_err());
    }
    let state = f.writer.session(&f.sid)?["state"].clone();
    f.stores.lock().unwrap()["simulator"].checkpoint(&f.sid, &state)?;
    assert!(f.prepare(&expected).is_err());
    assert_eq!(
        f.writer
            .db
            .query_row("SELECT count(*) FROM memory_jobs", [], |r| r
                .get::<_, i64>(0))?,
        0
    );
    assert!(!f.prepare(&f.version()?)?.is_empty());
    Ok(())
}

#[test]
fn real_review_skips_marked_fixtures_without_blocking_eligible_sources() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::open(dir.path().join("policy.db"), "real")?;
    let learner = store.create_learner("synthetic policy test", "en", "guided")?;
    let lid = s(&learner, "learner_id");
    let session = store.create_session(lid)?;
    let sid = s(&session, "session_id");
    store.record_education_event(
        lid,
        sid,
        "learner_report",
        "observation",
        &json!({"text":"marked fixture", "synthetic_fixture":true}),
    )?;
    let allowed = store.record_education_event(
        lid,
        sid,
        "learner_report",
        "observation",
        &json!({"text":"unmarked control"}),
    )?;
    let snapshot = store.prepare_memory_review(lid, sid, &Default::default(), 0)?;
    let job = store.memory_job_status(lid, s(&snapshot["job"], "job_id"))?;
    assert_eq!(
        job["source_snapshot"],
        json!([{"event_id":allowed["event_id"],"event_version":allowed["event_version"]}])
    );
    let discovery = store.discover_memory_jobs("policy-test", &Default::default(), false, 1)?;
    assert_eq!(discovery["enqueued_or_existing"], 1);
    let automatic = store
        .one(
            "SELECT source_snapshot FROM memory_jobs WHERE prompt_version='policy-test'",
            [],
        )?
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(s(&automatic, "source_snapshot"))?,
        job["source_snapshot"]
    );
    Ok(())
}
