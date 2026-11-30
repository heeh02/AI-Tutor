//! Actual SQLite interruption shared by isolated Store and full Workstation tests.
#[path = "e13_recovery_lesson.rs"]
mod lesson;
use ai_tutor::{
    context::build_context,
    store::{ConfirmedInputSource, Store, SubmissionOriginV2, TurnSubmissionV2, s},
};
use anyhow::{Context, Result, bail};
use axum::{Json, Router, routing::post};
use lesson::{learner_and_activity, observer};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    env, fs,
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const STAGE: &str = "AI_TUTOR_E13_TEST_CRASH_STAGE";
const ROOT: &str = "AI_TUTOR_E13_TEST_CRASH_ROOT";
const PROVIDER: &str = "AI_TUTOR_E13_TEST_CRASH_PROVIDER";

pub struct Cut {
    pub name: &'static str,
    exit: i32,
    before: Option<&'static str>,
    after: Option<&'static str>,
    posts: usize,
}

const CUTS: &[Cut] = &[
    Cut {
        name: "before_commit",
        exit: 80,
        before: None,
        after: None,
        posts: 0,
    },
    Cut {
        name: "committed_unread",
        exit: 81,
        before: Some("pending"),
        after: Some("pending"),
        posts: 0,
    },
    Cut {
        name: "claimed",
        exit: 82,
        before: Some("claimed"),
        after: Some("pending"),
        posts: 0,
    },
    Cut {
        name: "stale_pending",
        exit: 83,
        before: Some("pending"),
        after: Some("cancelled"),
        posts: 0,
    },
    Cut {
        name: "stale_claimed",
        exit: 84,
        before: Some("claimed"),
        after: Some("cancelled"),
        posts: 0,
    },
    Cut {
        name: "sending_unsent",
        exit: 85,
        before: Some("sending"),
        after: Some("unknown"),
        posts: 0,
    },
    Cut {
        name: "provider_received",
        exit: 86,
        before: Some("sending"),
        after: Some("unknown"),
        posts: 1,
    },
    Cut {
        name: "wrong_reply",
        exit: 87,
        before: Some("sending"),
        after: Some("unknown"),
        posts: 1,
    },
    Cut {
        name: "stream_without_final",
        exit: 88,
        before: Some("sending"),
        after: Some("unknown"),
        posts: 1,
    },
    Cut {
        name: "saved_whole_reply",
        exit: 89,
        before: Some("sending"),
        after: Some("completed"),
        posts: 1,
    },
    Cut {
        name: "saved_stream_final",
        exit: 90,
        before: Some("sending"),
        after: Some("completed"),
        posts: 1,
    },
];

pub fn db_path(root: &Path) -> std::path::PathBuf {
    root.join("runtime/data/simulator.sqlite3")
}

fn db_state(db: &Connection) -> Result<(Option<String>, i64, i64, i64, i64)> {
    Ok(db.query_row(
        "SELECT (SELECT status FROM teaching_outbox_v2), (SELECT count(*) FROM submission_receipts_v2),
            (SELECT count(*) FROM education_event_meta WHERE kind='learner_statement'),
            (SELECT count(*) FROM turns WHERE role='user'), (SELECT count(*) FROM tutor_context_whole_displays)",
        [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)),
    )?)
}

fn session_state(db: &Connection, intent: &TurnSubmissionV2) -> Result<(i64, String)> {
    let id = &intent.identity;
    Ok(db.query_row(
        "SELECT s.generation,s.status FROM sessions s JOIN learners l ON l.learner_id=s.learner_id
         WHERE s.session_id=? AND s.learner_id=? AND s.activity_id=? AND l.epoch=?",
        params![
            id.session_id,
            id.learner_id,
            id.activity_id,
            id.learner_epoch
        ],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

async fn interrupt(cut: &Cut, root: &Path) -> Result<()> {
    let intent: TurnSubmissionV2 = serde_json::from_slice(&fs::read(root.join("intent.json"))?)?;
    let id = &intent.identity;
    let store = Store::open(db_path(root), "simulator")?;
    if cut.name == "before_commit" {
        // Production composes Store mutations under one outer IMMEDIATE transaction.
        store.db.execute_batch("BEGIN IMMEDIATE")?;
    }
    let receipt = store.commit_turn_submission(&intent, None, ConfirmedInputSource::Typed)?;
    let rid = s(&receipt, "request_id");
    let generation = receipt["generation"].as_i64().unwrap();
    match cut.name {
        "before_commit" => {
            assert_eq!(db_state(&store.db)?, (Some("pending".into()), 1, 1, 1, 0));
            assert_eq!(db_state(&observer(&db_path(root))?)?, (None, 0, 0, 0, 0));
        }
        "committed_unread" => assert!(store.db.is_autocommit()),
        "stale_pending" => {
            store.bump(&id.session_id, "idle")?;
        }
        _ => {
            let context = build_context(
                &store,
                &store.session(&id.session_id)?,
                &store.learner(&id.learner_id)?,
                &intent.text,
                s(&receipt, "event_id"),
                &json!({}),
            )?;
            let request = json!({"request_id":rid,"learner_id":id.learner_id,"session_id":id.session_id,
                "generation":generation,"context":context});
            store.start_run(
                rid,
                &id.learner_id,
                &id.session_id,
                request.to_string().chars().count(),
            )?;
            let token = store
                .claim_teaching_task(rid)?
                .context("missing teaching claim")?;
            if cut.name == "stale_claimed" {
                store.bump(&id.session_id, "idle")?;
            } else if cut.name != "claimed" {
                store.begin_teaching_send(&request, &token)?;
                if cut.posts != 0 {
                    let url = env::var(PROVIDER)?;
                    reqwest::Client::builder()
                        .no_proxy()
                        .build()?
                        .post(url)
                        .json(&request)
                        .send()
                        .await?
                        .error_for_status()?;
                }
                match cut.name {
                    "wrong_reply" | "saved_whole_reply" => {
                        let response_to = if cut.name == "wrong_reply" {
                            "another-request"
                        } else {
                            rid
                        };
                        store.add_turn(
                            &id.session_id,
                            response_to,
                            generation,
                            "assistant",
                            "只保存，尚未展示",
                            "generated",
                            &[],
                        )?;
                        store.end_run(rid, "completed", 1)?;
                    }
                    "stream_without_final" | "saved_stream_final" => {
                        let turn = store.add_turn(
                            &id.session_id,
                            rid,
                            generation,
                            "assistant",
                            "",
                            "generating",
                            &[],
                        )?;
                        let final_validated = cut.name == "saved_stream_final";
                        store.db.execute(
                            "INSERT INTO tutor_streams(request_id,turn_id,session_id,learner_id,generation,
                                learner_epoch,phase,final_validated,created_at) VALUES(?,?,?,?,?,?,?,?,'fixture')",
                            params![rid,turn,id.session_id,id.learner_id,generation,id.learner_epoch,
                                if final_validated {"final_pending"} else {"generating"},final_validated])?;
                        store.end_run(rid, "completed", 1)?;
                    }
                    "sending_unsent" | "provider_received" => (),
                    _ => bail!("unknown crash boundary"),
                }
            }
        }
    }
    std::process::exit(cut.exit);
}

pub async fn check_matrix<F, Fut>(name: &str, read_replay: F) -> Result<()>
where
    F: Fn(PathBuf, TurnSubmissionV2, usize, &'static Cut) -> Fut,
    Fut: Future<Output = Result<Option<Value>>>,
{
    if let Some(stage) = env::var_os(STAGE) {
        let cut = CUTS
            .iter()
            .find(|cut| stage == std::ffi::OsStr::new(cut.name))
            .context("unknown test stage")?;
        return interrupt(
            cut,
            Path::new(&env::var_os(ROOT).context("missing child root")?),
        )
        .await;
    }
    let received = Arc::new(Mutex::new(Vec::<String>::new()));
    let logged = received.clone();
    let sink = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(data): Json<Value>| {
            let logged = logged.clone();
            async move {
                logged
                    .lock()
                    .unwrap()
                    .push(s(&data, "request_id").to_owned());
                Json(json!({"fixture":"received"}))
            }
        }),
    );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let provider = format!("http://{}/v1/chat/completions", socket.local_addr()?);
    let server = tokio::spawn(async move { axum::serve(socket, sink).await });

    for cut in CUTS {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let db = db_path(root);
        let store = Store::open(&db, "simulator")?;
        let intent = TurnSubmissionV2 {
            schema_version: 2,
            identity: learner_and_activity(&store)?,
            client_submission_id: "crash-input".into(),
            text: "  讲一段鲸鱼的故事。🐋\n".into(),
            input_origin: SubmissionOriginV2::Typed {},
            auto_speak: false,
        };
        drop(store);
        fs::write(root.join("intent.json"), serde_json::to_vec(&intent)?)?;
        let initial_calls = received.lock().unwrap().len();
        let output = tokio::process::Command::new(env::current_exe()?)
            .args(["--exact", name, "--nocapture"])
            .env(STAGE, cut.name)
            .env(ROOT, root)
            .env(PROVIDER, &provider)
            .output()
            .await?;
        assert_eq!(
            output.status.code(),
            Some(cut.exit),
            "{}: {} {}",
            cut.name,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let read = observer(&db)?;
        let facts = i64::from(cut.before.is_some());
        let base = intent.identity.generation;
        // A persisted receipt always projects the original input generations.
        // Read the owner's live generation independently at every process boundary.
        let (before_generation, before_status, recovered_generation) = match cut.after {
            None => (base, "idle", base),
            Some("pending") => (base + 1, "generating", base + 1),
            Some("cancelled") => (base + 2, "idle", base + 2),
            _ => (base + 1, "generating", base + 2),
        };
        assert_eq!(
            session_state(&read, &intent)?,
            (before_generation, before_status.into()),
            "{} / after process exit",
            cut.name
        );
        assert_eq!(
            db_state(&read)?,
            (cut.before.map(str::to_string), facts, facts, facts, 0),
            "{}",
            cut.name
        );
        let expect_saved = cut.after == Some("completed");
        assert_eq!(
            read.query_row(
                "SELECT EXISTS(SELECT 1 FROM teaching_saved_completion_v2)",
                [],
                |r| r.get::<_, bool>(0)
            )?,
            expect_saved,
            "{}",
            cut.name
        );
        let original_run_count: i64 =
            read.query_row("SELECT count(*) FROM provider_runs", [], |r| r.get(0))?;
        drop(read);

        let mut recovered = None;
        for startup in 1..=2 {
            let response = read_replay(root.to_path_buf(), intent.clone(), startup, cut).await?;
            // Observe the persisted effects after the startup/read/replay sequence on a true read-only SQLite connection.
            let read = observer(&db)?;
            assert_eq!(
                session_state(&read, &intent)?,
                (recovered_generation, "idle".into()),
                "{} / startup {startup}",
                cut.name
            );
            let expected = cut.after.map(str::to_string);
            assert_eq!(
                db_state(&read)?,
                (expected.clone(), facts, facts, facts, 0),
                "{} / startup {startup}",
                cut.name
            );
            let version: Option<i64> =
                read.query_row("SELECT max(version) FROM teaching_outbox_v2", [], |r| {
                    r.get(0)
                })?;
            let claim_tokens: i64 = read.query_row(
                "SELECT count(claim_token) FROM teaching_outbox_v2",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(claim_tokens, 0);
            if let Some(state) = expected {
                let reply = response
                    .as_ref()
                    .context("missing accepted receipt after recovery")?;
                assert_eq!(reply["teaching"]["state"], state);
                assert_eq!(reply["status"], "accepted");
                assert_eq!(reply["original_generation"], intent.identity.generation);
                assert_eq!(reply["generation"], intent.identity.generation + 1);
                let row: (String,String,i64) = read.query_row(
                    "SELECT t.content,json_extract(e.content,'$.text'),m.version FROM submission_receipts_v2 r
                     JOIN turns t USING(turn_id) JOIN events e USING(event_id) JOIN education_event_meta m USING(event_id)",
                    [], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
                assert_eq!(
                    row,
                    (
                        intent.text.clone(),
                        intent.text.clone(),
                        reply["event_version"].as_i64().unwrap()
                    )
                );
                if cut.posts != 0 {
                    assert_eq!(
                        received.lock().unwrap()[initial_calls],
                        s(&reply, "request_id")
                    );
                }
            } else {
                assert!(response.is_none());
            }
            assert_eq!(
                read.query_row("SELECT count(*) FROM provider_runs", [], |r| r
                    .get::<_, i64>(0))?,
                original_run_count
            );
            assert_eq!(received.lock().unwrap().len() - initial_calls, cut.posts);
            if startup == 1 {
                recovered = Some((response, version));
            } else {
                assert_eq!(recovered, Some((response, version)));
            }
        }
        eprintln!(
            "E13_CRASH {}",
            json!({"boundary":cut.name,"exit":cut.exit,"outbox_after":cut.after,
            "received_posts":cut.posts,"exclusive_startups":2})
        );
    }
    server.abort();
    Ok(())
}
