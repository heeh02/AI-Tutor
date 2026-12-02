//! Real file-backed SQLite fixtures. All learner data here is synthetic.
use ai_tutor::store::{AnswerIdentity, ForgetConfirmationIntentV2, Store, empty_state, s};
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::{fs, path::Path};

const LID: &str = "fixture-learner";
const SID: &str = "fixture-session";
const ACTIVITY: &str = "fixture-activity";
const WORDS: &str = "  我画了鲸。🐋\n";

// The original positional Store tables had no typed provenance, receipts or activity kinds.
// Keep this literal fixture independent of Store::open and of the current migration SQL.
fn legacy_database(path: &Path) -> Result<()> {
    let db = Connection::open(path)?;
    db.execute_batch("
        CREATE TABLE learners(learner_id TEXT PRIMARY KEY,name TEXT,language TEXT,help_style TEXT,epoch INTEGER DEFAULT 0);
        CREATE TABLE sessions(session_id TEXT PRIMARY KEY,learner_id TEXT,activity_id TEXT,generation INTEGER DEFAULT 0,status TEXT,state TEXT,created_at TEXT);
        CREATE TABLE events(event_id TEXT PRIMARY KEY,learner_id TEXT,session_id TEXT,source_type TEXT,content TEXT,created_at TEXT);
        CREATE TABLE turns(turn_id TEXT PRIMARY KEY,learner_id TEXT,session_id TEXT,request_id TEXT,generation INTEGER,role TEXT,content TEXT,status TEXT,evidence TEXT,created_at TEXT);
        CREATE TABLE memories(memory_id TEXT PRIMARY KEY,learner_id TEXT,activity_scope TEXT,kind TEXT,content TEXT,source_event_ids TEXT,source_type TEXT,scope TEXT,created_at TEXT,updated_at TEXT,status TEXT,supersedes TEXT,epoch INTEGER);
        CREATE TABLE tombstones(id TEXT PRIMARY KEY,learner_id TEXT,epoch INTEGER,created_at TEXT);
        CREATE TABLE provider_runs(request_id TEXT PRIMARY KEY,learner_id TEXT,session_id TEXT,status TEXT,created_at TEXT,latency_ms INTEGER,payload_chars INTEGER,reported_tokens INTEGER);
    ")?;
    db.execute(
        "INSERT INTO learners VALUES(?, 'E12 synthetic', 'zh', 'guided', 0)",
        [LID],
    )?;
    db.execute(
        "INSERT INTO sessions VALUES(?,?,?,0,'idle',?,'2026-01-01')",
        params![SID, LID, ACTIVITY, empty_state().to_string()],
    )?;
    db.execute(
        "INSERT INTO events VALUES('fixture-event',?,?,'learner_report',?,'2026-01-01')",
        params![LID, SID, json!({"text":WORDS}).to_string()],
    )?;
    db.execute("INSERT INTO turns VALUES('fixture-turn',?,?,'fixture-request',0,'user',?,'shown','[\"fixture-event\"]','2026-01-01')",
        params![LID,SID,WORDS])?;
    db.execute("INSERT INTO memories VALUES('fixture-memory',?,'modular_rover','reported_progress',?,'[\"fixture-event\"]','learner_report','current_activity','2026-01-01','2026-01-01','active','[]',0)",
        params![LID,WORDS])?;
    Ok(())
}

// Additional tables present on the 011ae88 v1 question path, before lifecycle rows existed.
fn add_v1_questions(db: &Connection) -> Result<()> {
    db.execute_batch("
        CREATE TABLE education_event_meta(event_id TEXT PRIMARY KEY,learner_id TEXT NOT NULL,session_id TEXT NOT NULL,namespace TEXT NOT NULL,kind TEXT NOT NULL DEFAULT 'legacy_report',version INTEGER NOT NULL DEFAULT 1 CHECK(version>=1),status TEXT NOT NULL DEFAULT 'active' CHECK(status IN('active','invalidated')),supersedes_event_id TEXT);
        CREATE TABLE learner_answer_questions(event_id TEXT PRIMARY KEY,event_version INTEGER NOT NULL,namespace TEXT NOT NULL,learner_id TEXT NOT NULL,session_id TEXT NOT NULL,activity_id TEXT NOT NULL,learner_epoch INTEGER NOT NULL,generation INTEGER NOT NULL);
    ")?;
    for (eid, words) in [
        ("v1-first", "  先前的题目  "),
        ("v1-second", "  新题：π？\n"),
    ] {
        db.execute(
            "INSERT INTO events VALUES(?,?,?,'operator_confirmed',?,'2026-01-02')",
            params![
                eid,
                LID,
                SID,
                json!({"text":words,"education_prompt":"question_v1"}).to_string()
            ],
        )?;
        db.execute("INSERT INTO education_event_meta VALUES(?,?,?,'real','teacher_setting',1,'active',NULL)", params![eid,LID,SID])?;
        db.execute(
            "INSERT INTO learner_answer_questions VALUES(?,1,'real',?,?,?,0,0)",
            params![eid, LID, SID, ACTIVITY],
        )?;
    }
    Ok(())
}

fn identity(store: &Store) -> Result<AnswerIdentity> {
    let row = store.session(SID)?;
    Ok(AnswerIdentity {
        namespace: store.namespace.clone(),
        learner_id: LID.into(),
        session_id: SID.into(),
        activity_id: ACTIVITY.into(),
        learner_epoch: store.learner(LID)?["epoch"].as_i64().unwrap(),
        generation: row["generation"].as_i64().unwrap(),
    })
}

fn row_count(db: &Connection, table: &str) -> Result<i64> {
    Ok(
        db.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })?,
    )
}

#[test]
fn new_empty_store_and_two_legacy_generations_reopen_without_creating_facts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let empty = dir.path().join("fresh.sqlite3");
    for _ in 0..3 {
        let store = Store::open(&empty, "real")?;
        for table in [
            "learners",
            "events",
            "turns",
            "question_lifecycle_v2",
            "submission_receipts_v2",
            "teaching_outbox_v2",
            "forget_confirmation_receipts_v2",
        ] {
            assert_eq!(row_count(&store.db, table)?, 0, "{table}");
        }
    }
    for has_questions in [false, true] {
        let path = dir.path().join(format!("legacy-{has_questions}.sqlite3"));
        legacy_database(&path)?;
        if has_questions {
            add_v1_questions(&Connection::open(&path)?)?;
        }
        for _ in 0..3 {
            let store = Store::open(&path, "real")?;
            assert_eq!(store.session_activity_kind(SID)?, "unknown");
            let evidence = store.memory_evidence(LID, "fixture-memory")?;
            assert_eq!(evidence["sources"][0]["content"]["text"], WORDS);
            assert_eq!(evidence["sources"][0]["event_kind"], "legacy_report");
            assert_eq!(evidence["source_links"][0]["event_version"], 1);
            assert_eq!(store.session(SID)?["turns"][0]["content"], WORDS);
            assert_eq!(
                row_count(&store.db, "events")?,
                if has_questions { 3 } else { 1 }
            );
            assert_eq!(row_count(&store.db, "turns")?, 1);
            for table in [
                "learner_answer_records",
                "submission_receipts_v2",
                "teaching_outbox_v2",
                "forget_confirmation_receipts_v2",
            ] {
                assert_eq!(row_count(&store.db, table)?, 0);
            }
            let current = store.current_learning_question(&identity(&store)?)?;
            if has_questions {
                assert_eq!(current["question"]["event_id"], "v1-second");
                assert_eq!(current["question"]["text"], "  新题：π？\n");
                assert_eq!(
                    store.rows(
                        "SELECT event_id,status FROM question_lifecycle_v2 ORDER BY history_id",
                        []
                    )?,
                    vec![
                        json!({"event_id":"v1-first","status":"replaced"}),
                        json!({"event_id":"v1-second","status":"open"})
                    ]
                );
            } else {
                assert!(current["question"].is_null());
                assert_eq!(row_count(&store.db, "question_lifecycle_v2")?, 0);
            }
        }
    }
    Ok(())
}

#[test]
fn orphan_v1_question_aborts_the_whole_upgrade_then_repair_allows_one_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("broken-v1.sqlite3");
    legacy_database(&path)?;
    let legacy = Connection::open(&path)?;
    add_v1_questions(&legacy)?;
    legacy.execute(
        "INSERT INTO learner_answer_questions VALUES('missing-source',1,'real',?,?,?,0,0)",
        params![LID, SID, ACTIVITY],
    )?;
    legacy.execute(
        "UPDATE sessions SET status='generating' WHERE session_id=?",
        [SID],
    )?;
    legacy.execute(
        "INSERT INTO provider_runs VALUES('fixture-run',?,?,'running','2026-01-02',0,0,0)",
        params![LID, SID],
    )?;
    let before = row_count(&legacy, "sqlite_schema")?;
    for _ in 0..2 {
        assert!(Store::open(&path, "real").is_err());
        assert_eq!(row_count(&legacy, "sqlite_schema")?, before);
        assert_eq!(
            legacy.query_row("SELECT status,generation FROM sessions", [], |r| Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?
            )))?,
            ("generating".into(), 0)
        );
        assert_eq!(
            legacy.query_row("SELECT status FROM provider_runs", [], |r| r
                .get::<_, String>(0))?,
            "running"
        );
        assert_eq!(row_count(&legacy, "education_event_meta")?, 2);
    }
    legacy.execute(
        "DELETE FROM learner_answer_questions WHERE event_id='missing-source'",
        [],
    )?;
    drop(legacy);
    for _ in 0..2 {
        let reopened = Store::open(&path, "real")?;
        assert_eq!(reopened.session(SID)?["generation"], 1);
        assert_eq!(reopened.session(SID)?["status"], "idle");
        assert_eq!(
            reopened
                .one("SELECT status FROM provider_runs", [])?
                .unwrap()["status"],
            "interrupted"
        );
        assert_eq!(
            reopened.current_learning_question(&identity(&reopened)?)?["question"]["event_id"],
            "v1-second"
        );
        assert_eq!(row_count(&reopened.db, "education_event_meta")?, 3);
    }
    Ok(())
}

#[test]
fn legacy_missing_source_is_excluded_and_a_foreign_namespace_cannot_be_opened() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("broken-links.sqlite3");
    legacy_database(&path)?;
    let legacy = Connection::open(&path)?;
    legacy.execute(
        "UPDATE memories SET source_event_ids='[\"missing-event\"]'",
        [],
    )?;
    drop(legacy);
    let store = Store::open(&path, "real")?;
    assert!(store.memory_evidence(LID, "fixture-memory").is_err());
    assert!(store.recall_for_session(SID, WORDS, 5)?.is_empty());
    assert_eq!(
        store.one("SELECT event_id,status FROM memory_source_links", [])?,
        Some(json!({"event_id":"missing-event","status":"invalidated"}))
    );
    assert_eq!(
        store.source_events(LID, &["fixture-event".into()])?.len(),
        1
    );
    drop(store);
    let offline = Connection::open(&path)?;
    offline.execute("UPDATE memory_source_links SET namespace='simulator'", [])?;
    drop(offline);
    for namespace in ["real", "simulator"] {
        assert!(Store::open(&path, namespace).is_err());
    }
    Ok(())
}

fn snapshot(store: &Store, path: &Path) -> Result<()> {
    store.db.execute(
        "VACUUM INTO ?",
        [path.to_str().context("UTF-8 fixture path")?],
    )?;
    Ok(())
}

fn confirmation(
    store: &Store,
    mode: &str,
    target_id: &str,
    nonce: &str,
) -> Result<ForgetConfirmationIntentV2> {
    let preview = store.preview_selective_forget(LID, mode, target_id)?;
    Ok(ForgetConfirmationIntentV2 {
        schema_version: 2,
        confirmation_id: nonce.into(),
        identity: identity(store)?,
        mode: mode.into(),
        target_id: target_id.into(),
        preview_digest: s(&preview, "preview_digest").into(),
    })
}

fn recovery_fixture(dir: &Path) -> Result<Value> {
    let path = dir.join("legacy.sqlite3");
    legacy_database(&path)?;
    add_v1_questions(&Connection::open(&path)?)?;
    // Preserve an independent, never-upgraded copy for F; the working copy is closed here.
    let working = dir.join("live.sqlite3");
    fs::copy(&path, &working)?;
    let store = Store::open(&working, "real")?;
    snapshot(&store, &dir.join("before-withdrawal.sqlite3"))?;
    // Pin the old WAL snapshot on a second real connection while both confirmations commit.
    let reader = Connection::open_with_flags(&working, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    reader.execute_batch("BEGIN")?;
    assert_eq!(row_count(&reader, "forget_confirmation_receipts_v2")?, 0);
    let forget = confirmation(
        &store,
        "forget_summary",
        "fixture-memory",
        "confirm-summary",
    )?;
    let forget_result = store.commit_forget_confirmation_v2(&forget)?;
    assert_eq!(forget_result["impact"]["source_event_ids"], json!([]));
    let withdraw = confirmation(&store, "withdraw_source", "v1-first", "confirm-source")?;
    let withdraw_result = store.commit_forget_confirmation_v2(&withdraw)?;
    assert_eq!(
        withdraw_result["impact"]["source_event_ids"],
        json!(["v1-first"])
    );
    snapshot(&store, &dir.join("after-withdrawal.sqlite3"))?;
    assert_eq!(row_count(&reader, "forget_confirmation_receipts_v2")?, 0);
    reader.execute_batch("ROLLBACK")?;
    assert_eq!(row_count(&reader, "forget_confirmation_receipts_v2")?, 2);
    drop(reader);
    drop(store);

    let older = Store::open(dir.join("before-withdrawal.sqlite3"), "real")?;
    let restored = Store::open(dir.join("after-withdrawal.sqlite3"), "real")?;
    for (intent, committed) in [(&forget, &forget_result), (&withdraw, &withdraw_result)] {
        assert_eq!(
            older.lookup_forget_confirmation_v2(intent)?["status"],
            "not_found"
        );
        let lookup = restored.lookup_forget_confirmation_v2(intent)?;
        assert_eq!(lookup["status"], "committed");
        assert_eq!(lookup["impact"], committed["impact"]);
    }
    assert!(restored.memory_evidence(LID, "fixture-memory").is_err());
    assert!(
        restored
            .source_events(LID, &["v1-first".into()])?
            .is_empty()
    );
    assert_eq!(
        restored.source_events(LID, &["fixture-event".into()])?[0]["content"]["text"],
        WORDS
    );
    let candidate = json!({"kind":"reported_progress","scope":"current_activity","content":WORDS,"source_event_ids":["fixture-event"]});
    assert!(restored.add_memory(LID, &candidate, 0)?.is_none());
    assert_eq!(
        restored.current_learning_question(&identity(&restored)?)?["question"]["event_id"],
        "v1-second"
    );
    let integrity: String = restored
        .db
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    assert_eq!(integrity, "ok");
    Ok(
        json!({"namespace":"real","synthetic":true,"expected_confirmations":[forget,withdraw],"active_sources":["fixture-event","v1-second"],"withdrawn":"v1-first","suppressed_summary":"fixture-memory"}),
    )
}

#[test]
fn backup_after_commit_restores_both_decisions_and_an_earlier_snapshot_lacks_the_receipts()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    recovery_fixture(dir.path())?;
    Ok(())
}

#[test]
#[ignore = "set AI_TUTOR_E12_FIXTURE_DIR to a new directory to export synthetic fixtures"]
fn export_e12_sqlite_fixtures() -> Result<()> {
    let dir =
        std::env::var_os("AI_TUTOR_E12_FIXTURE_DIR").context("set AI_TUTOR_E12_FIXTURE_DIR")?;
    let dir = Path::new(&dir);
    fs::create_dir(dir).context("use a new directory for fixture export")?;
    drop(Store::open(dir.join("empty.sqlite3"), "real")?);
    let manifest = recovery_fixture(dir)?;
    fs::write(
        dir.join("expected.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(())
}
