//! Actual published synthetic bytes and an independently retained decision list.
//! These tests never open the archived originals for writing.
#[path = "support/e13_recovery_archive.rs"]
mod archive;

use ai_tutor::store::{ForgetConfirmationIntentV2, Store, s};
use anyhow::Result;
use archive::{copy_published, published_bytes};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::Value;
use std::path::Path;

const LID: &str = "fixture-learner";
const SID: &str = "fixture-session";

fn history() -> Result<Vec<ForgetConfirmationIntentV2>> {
    let fixture: Value = serde_json::from_slice(&published_bytes("expected.json")?)?;
    Ok(serde_json::from_value(
        fixture["expected_confirmations"].clone(),
    )?)
}

fn read_copy(path: &Path) -> Result<Store> {
    Ok(Store {
        db: Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?,
        namespace: "real".into(),
    })
}

fn schema_rows(db: &Connection) -> Result<Vec<(String, String)>> {
    Ok(db
        .prepare("SELECT name,coalesce(sql,'') FROM sqlite_schema ORDER BY type,name")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

#[test]
fn a_fault_inside_the_released_legacy_copy_rolls_back_ddl_and_data_then_retries_twice() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("upgrade.sqlite3");
    let archive = published_bytes("legacy.sqlite3")?;
    copy_published("legacy.sqlite3", &path)?;
    let db = Connection::open(&path)?;
    db.execute_batch("UPDATE sessions SET status='generating';
        INSERT INTO provider_runs VALUES('running-at-backup','fixture-learner','fixture-session','running','fixture',NULL,0,NULL);
        CREATE TRIGGER fault_during_upgrade BEFORE INSERT ON education_event_meta
        WHEN NEW.event_id='fixture-event' BEGIN SELECT RAISE(ABORT,'e13_migration_injected'); END;")?;
    let schema = schema_rows(&db)?;
    for _ in 0..2 {
        let error = Store::open(&path, "real")
            .err()
            .expect("injected migration fault");
        assert!(
            error.to_string().contains("e13_migration_injected"),
            "{error:#}"
        );
        assert_eq!(schema_rows(&db)?, schema);
        assert_eq!(
            db.query_row("SELECT status,generation FROM sessions", [], |r| Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?
            )))?,
            ("generating".into(), 0)
        );
        assert_eq!(
            db.query_row("SELECT status FROM provider_runs", [], |r| r
                .get::<_, String>(0))?,
            "running"
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM education_event_meta", [], |r| r
                .get::<_, i64>(0))?,
            2
        );
        assert_eq!(
            db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?,
            "ok"
        );
    }
    db.execute_batch("DROP TRIGGER fault_during_upgrade")?;
    drop(db);
    for _ in 0..2 {
        let store = Store::open(&path, "real")?;
        let session = store.session(SID)?;
        assert_eq!(session["generation"], 1);
        assert_eq!(session["status"], "idle");
        assert_eq!(
            store.one("SELECT status FROM provider_runs", [])?.unwrap()["status"],
            "interrupted"
        );
        assert_eq!(
            store
                .db
                .query_row("SELECT count(*) FROM education_event_meta", [], |r| r
                    .get::<_, i64>(0))?,
            3
        );
        assert_eq!(
            store
                .db
                .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?,
            "ok"
        );
    }
    assert_eq!(published_bytes("legacy.sqlite3")?, archive);
    Ok(())
}

#[test]
fn old_and_later_backups_are_audited_against_an_external_exact_decision_list_without_writes()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let trusted = history()?;
    for (file, matched) in [
        ("before-withdrawal.sqlite3", false),
        ("after-withdrawal.sqlite3", true),
    ] {
        let path = dir.path().join(file);
        copy_published(file, &path)?;
        let store = Store::open(&path, "real")?;
        drop(store);
        let read = read_copy(&path)?;
        let original_count: i64 = read.db.query_row(
            "SELECT count(*) FROM forget_confirmation_receipts_v2",
            [],
            |r| r.get(0),
        )?;
        let unresolved = read.audit_restore_decisions_v1(None)?;
        assert_eq!(unresolved["status"], "review_required");
        assert_eq!(unresolved["review_scope"], "entire_namespace");
        let result = read.audit_restore_decisions_v1(Some(&trusted))?;
        assert_eq!(result["integrity"], "ok");
        assert_eq!(
            result["status"],
            if matched {
                "matched_supplied_decisions"
            } else {
                "review_required"
            }
        );
        assert_eq!(result["decision_history"], "supplied");
        let rows = result["decisions"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for (row, intent) in rows.iter().zip(&trusted) {
            assert_eq!(row["confirmation_id"], intent.confirmation_id);
            assert_eq!(row["identity"], serde_json::to_value(&intent.identity)?);
            assert_eq!(row["target_id"], intent.target_id);
            assert_eq!(
                row["status"],
                if matched {
                    "matched"
                } else {
                    "missing_receipt"
                }
            );
        }
        assert_eq!(read.db.total_changes(), 0);
        assert_eq!(
            read.db.query_row(
                "SELECT count(*) FROM forget_confirmation_receipts_v2",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            original_count
        );
        let words: String = read.db.query_row(
            "SELECT json_extract(content,'$.text') FROM events WHERE event_id='fixture-event'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(words, "  我画了鲸。🐋\n");
        let (live_source,live_summary):(bool,bool)=read.db.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE event_id='v1-first'),
            EXISTS(SELECT 1 FROM memories WHERE memory_id='fixture-memory' AND status='active' AND content!='')",[],
            |r|Ok((r.get(0)?,r.get(1)?)))?;
        assert_eq!((live_source, live_summary), (!matched, !matched));
    }
    Ok(())
}

#[test]
fn archived_owner_continuations_and_independent_activity_do_not_expand_or_replace_restore_consent()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("later.sqlite3");
    copy_published("after-withdrawal.sqlite3", &path)?;
    let store = Store::open(&path, "real")?;
    let sibling = store.create_session_with_kind(LID, "story")?;
    let sibling_id = s(&sibling, "session_id");
    let sibling_generation = sibling["generation"].as_i64().unwrap();
    let yielded = store.bump(sibling_id, "idle")?;
    let continuation = store.continue_finished_session(
        LID,
        SID,
        "resume-origin",
        sibling_id,
        sibling_generation,
        yielded,
    )?;
    let child = s(&continuation, "session_id");
    assert_ne!(sibling_id, child);
    assert_eq!(store.session_continuation(child)?["source_session_id"], SID);
    assert!(store.session_continuation(sibling_id)?.is_null());
    let trusted = history()?;
    assert!(store.lookup_forget_confirmation_v2(&trusted[0]).is_err());
    drop(store);
    let read = read_copy(&path)?;
    assert_eq!(
        read.audit_restore_decisions_v1(Some(&trusted))?["status"],
        "matched_supplied_decisions"
    );

    let mut conflicts = trusted.clone();
    conflicts[0].preview_digest = "0".repeat(64);
    conflicts[1].confirmation_id = "different-intent-for-absent-source".into();
    let review = read.audit_restore_decisions_v1(Some(&conflicts))?;
    assert_eq!(review["decisions"][0]["status"], "conflicting_receipt");
    assert_eq!(review["decisions"][1]["status"], "missing_receipt");
    assert_eq!(review["review_scope"], "listed_decisions");
    let mut unknown = trusted.clone();
    unknown[0].identity.learner_epoch += 1;
    assert_eq!(
        read.audit_restore_decisions_v1(Some(&unknown))?["decisions"][0]["status"],
        "owner_unavailable"
    );
    unknown[0].identity.namespace = "simulator".into();
    assert!(read.audit_restore_decisions_v1(Some(&unknown)).is_err());
    assert_eq!(read.db.total_changes(), 0);
    drop(read);

    let altered = Connection::open(&path)?;
    altered.execute("UPDATE memories SET content='resurrected test body',status='active' WHERE memory_id=? AND learner_id=?",
        params!["fixture-memory",LID])?;
    drop(altered);
    let read = read_copy(&path)?;
    let mismatch = read.audit_restore_decisions_v1(Some(&trusted))?;
    assert_eq!(mismatch["status"], "review_required");
    assert_eq!(mismatch["decisions"][0]["status"], "target_still_present");
    assert_eq!(mismatch["decisions"][1]["status"], "matched");
    assert_eq!(read.db.total_changes(), 0);
    Ok(())
}

#[test]
fn scale_restore_audit_checks_4096_events_8192_turns_and_reports_an_unknown_relation() -> Result<()>
{
    use std::time::Instant;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("scaled.sqlite3");
    copy_published("after-withdrawal.sqlite3", &path)?;
    let store = Store::open(&path, "real")?;
    let sibling = store.create_session_with_kind(LID, "story")?;
    let other = s(&sibling, "session_id");
    let expected = sibling["generation"].as_i64().unwrap();
    let cancelled = store.bump(other, "idle")?;
    let continued =
        store.continue_finished_session(LID, SID, "scale-continue", other, expected, cancelled)?;
    let child = s(&continued, "session_id");
    let child_generation = continued["session"]["generation"].as_i64().unwrap();
    assert_eq!(store.session_continuation(child)?["source_session_id"], SID);
    assert!(store.session_continuation(other)?.is_null());

    // Keep the released data and add three disjoint sets of synthetic log entries.
    // Assistant rows are generated-only. An acknowledged display is never assumed.
    store.db.execute_batch(
        "BEGIN IMMEDIATE; CREATE TEMP TABLE scale_inputs(n INTEGER PRIMARY KEY);
        WITH RECURSIVE numbers(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM numbers WHERE n<4096)
        INSERT INTO scale_inputs SELECT n FROM numbers;",
    )?;
    store.db.execute(
        "INSERT INTO events(event_id,learner_id,session_id,source_type,content,created_at)
         SELECT printf('scale-event-%05d',n),?1,CASE WHEN n%2=0 THEN ?2 ELSE ?3 END,
            'learner_report',json_object('text',printf('synthetic report %d',n)),'scale' FROM scale_inputs",
        params![LID,child,other],
    )?;
    store.db.execute(
        "INSERT INTO turns(turn_id,learner_id,session_id,request_id,generation,role,content,status,evidence,created_at)
         SELECT printf('scale-input-%05d',n),?1,CASE WHEN n%2=0 THEN ?2 ELSE ?3 END,printf('scale-request-%05d',n),
            CASE WHEN n%2=0 THEN ?4 ELSE ?5 END,'user',printf('synthetic report %d',n),'shown',json_array(printf('scale-event-%05d',n)),'scale'
         FROM scale_inputs",params![LID,child,other,child_generation,cancelled],
    )?;
    store.db.execute(
        "INSERT INTO turns(turn_id,learner_id,session_id,request_id,generation,role,content,status,evidence,created_at)
         SELECT printf('scale-reply-%05d',n),?1,CASE WHEN n%2=0 THEN ?2 ELSE ?3 END,printf('scale-request-%05d',n),
            CASE WHEN n%2=0 THEN ?4 ELSE ?5 END,'assistant','synthetic generated reply','generated',json_array(printf('scale-event-%05d',n)),'scale'
         FROM scale_inputs",params![LID,child,other,child_generation,cancelled],
    )?;
    store.db.execute(
        "INSERT INTO memories VALUES('scale-unknown-memory',?,?,'reported_progress','unknown-link-canary',
            '[\"absent-historical-source\"]','learner_report','current_activity','scale','scale','active','[]',0)",
        params![LID,s(&continued,"activity_id")],
    )?;
    store.db.execute_batch("COMMIT")?;
    drop(store);
    let started = Instant::now();
    let store = Store::open(&path, "real")?;
    let migration_micros = started.elapsed().as_micros() as u64;
    assert!(store.memory_evidence(LID, "scale-unknown-memory").is_err());
    assert!(
        store
            .recall_for_session(child, "unknown-link-canary", 8)?
            .iter()
            .all(|r| r["memory_id"] != "scale-unknown-memory")
    );
    let unknown=store.one("SELECT event_id,status FROM memory_source_links WHERE memory_id='scale-unknown-memory'",[])?.unwrap();
    assert_eq!(unknown["status"], "invalidated");
    assert_eq!(unknown["event_id"], "absent-historical-source");
    let counts = store
        .one(
            "SELECT (SELECT count(*) FROM events) AS events,(SELECT count(*) FROM turns) AS turns,
            (SELECT count(*) FROM events WHERE event_id GLOB 'scale-event-*') AS added_events,
            (SELECT count(*) FROM turns WHERE turn_id GLOB 'scale-*') AS added_turns",
            [],
        )?
        .unwrap();
    assert_eq!(counts["added_events"], 4096);
    assert_eq!(counts["added_turns"], 8192);
    drop(store);

    let read = read_copy(&path)?;
    let trusted = history()?;
    let lookup_plan = read.rows(
        "EXPLAIN QUERY PLAN SELECT payload_digest,impact_json FROM forget_confirmation_receipts_v2
        WHERE namespace=? AND learner_id=? AND learner_epoch=? AND confirmation_id=?",
        params!["real", LID, 0, "confirm-summary"],
    )?;
    let event_plan = read.rows(
        "EXPLAIN QUERY PLAN SELECT 1 FROM events WHERE learner_id=? AND event_id=?",
        params![LID, "v1-first"],
    )?;
    for plan in [&lookup_plan, &event_plan] {
        assert!(
            plan.iter().any(|row| s(row, "detail").contains("SEARCH")),
            "{plan:?}"
        );
    }
    let mut samples = Vec::new();
    for _ in 0..3 {
        let started = Instant::now();
        let report = read.audit_restore_decisions_v1(Some(&trusted))?;
        samples.push(started.elapsed().as_micros() as u64);
        assert_eq!(report["status"], "matched_supplied_decisions");
        assert_eq!(report["decisions"].as_array().unwrap().len(), 2);
    }
    assert_eq!(read.db.total_changes(), 0);
    eprintln!(
        "E13_RESTORE_SCALE {}",
        serde_json::json!({
            "counts":counts,"added_events":4096,"added_turns":8192,
            "sqlite":rusqlite::version(),"migration_us":migration_micros,"integrity_and_audit_us":samples,
            "lookup_plan":lookup_plan,"event_plan":event_plan,"expected_missing_relations":1,"unexpected_failures":0
        })
    );
    Ok(())
}
