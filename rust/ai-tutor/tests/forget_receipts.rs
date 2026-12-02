//! Production SQLite transactions and synthetic learner words. No providers.
use ai_tutor::store::{AnswerIdentity, ForgetConfirmationIntentV2, Store, s};
use anyhow::Result;
use rusqlite::params;
use serde_json::{Value, json};
use std::sync::Barrier;

struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    id: AnswerIdentity,
    event: String,
}

impl Fixture {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("confirm.db"), "simulator")?;
        let learner = store.create_learner("synthetic", "zh", "guided")?;
        let lid = s(&learner, "learner_id");
        let session = store.create_session_with_kind(lid, "story")?;
        let sid = s(&session, "session_id");
        let source = store.record_education_event(
            lid,
            sid,
            "simulated",
            "learner_statement",
            &json!({"text":"  秘密灯塔 🪼 verbatim  "}),
        )?;
        let id = AnswerIdentity {
            namespace: "simulator".into(),
            learner_id: lid.into(),
            session_id: sid.into(),
            activity_id: s(&session, "activity_id").into(),
            learner_epoch: 0,
            generation: 0,
        };
        Ok(Self {
            dir,
            store,
            id,
            event: s(&source, "event_id").into(),
        })
    }

    fn running(&self) -> Result<()> {
        self.store.add_turn(
            &self.id.session_id,
            "producing",
            0,
            "user",
            "  秘密灯塔 🪼 verbatim  ",
            "shown",
            std::slice::from_ref(&self.event),
        )?;
        self.store
            .start_run("producing", &self.id.learner_id, &self.id.session_id, 12)?;
        Ok(())
    }

    fn confirmation(&self, tab: &str) -> Result<ForgetConfirmationIntentV2> {
        let preview = self.store.preview_selective_forget(
            &self.id.learner_id,
            "withdraw_source",
            &self.event,
        )?;
        Ok(ForgetConfirmationIntentV2 {
            schema_version: 2,
            confirmation_id: tab.into(),
            identity: self.id.clone(),
            mode: "withdraw_source".into(),
            target_id: self.event.clone(),
            preview_digest: s(&preview, "preview_digest").into(),
        })
    }

    fn count(&self, table: &str) -> Result<i64> {
        Ok(self
            .store
            .db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?)
    }
}

fn code(error: anyhow::Error) -> Value {
    Store::selective_forget_repreview(&error).expect("structured conflict")["code"].clone()
}

#[test]
fn two_tabs_one_lost_reply_and_restart_only_the_winning_intent_has_a_receipt() -> Result<()> {
    let mut f = Fixture::new()?;
    f.running()?;
    let mine = f.confirmation("tab-A")?;
    let mut theirs = mine.clone();
    theirs.confirmation_id = "tab-B".into();
    assert_eq!(
        f.store.lookup_forget_confirmation_v2(&mine)?["status"],
        "not_found"
    );
    let before = f
        .store
        .preview_selective_forget(&f.id.learner_id, "withdraw_source", &f.event)?;

    // The winning response never reaches the client. Another tab still holds
    // its own confirmation ID for the same target and strictly identical graph.
    let applied = f.store.commit_forget_confirmation_v2(&mine)?;
    assert_eq!(applied["replayed"], false);
    assert_eq!(applied["impact"], before["impact"]);
    assert_eq!(applied["generation_after"], 1);
    assert_eq!(
        code(f.store.commit_forget_confirmation_v2(&theirs).unwrap_err()),
        "target_unavailable"
    );
    assert_eq!(
        f.store.lookup_forget_confirmation_v2(&theirs)?["status"],
        "not_found"
    );
    f.store = Store::open(f.dir.path().join("confirm.db"), "simulator")?;
    f.store
        .start_run("new-independent", &f.id.learner_id, &f.id.session_id, 0)?;
    f.store.bump(&f.id.session_id, "generating")?;
    let mut expected = applied;
    expected["replayed"] = json!(true);
    assert_eq!(f.store.lookup_forget_confirmation_v2(&mine)?, expected);
    assert_eq!(f.store.commit_forget_confirmation_v2(&mine)?, expected);
    assert_eq!(f.store.session(&f.id.session_id)?["generation"], 2);
    assert_eq!(
        f.store
            .one(
                "SELECT status FROM provider_runs WHERE request_id='new-independent'",
                []
            )?
            .unwrap()["status"],
        "running"
    );
    let readonly = Store {
        db: rusqlite::Connection::open_with_flags(
            f.dir.path().join("confirm.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?,
        namespace: "simulator".into(),
    };
    assert_eq!(readonly.lookup_forget_confirmation_v2(&mine)?, expected);
    assert_eq!(
        readonly.lookup_forget_confirmation_v2(&theirs)?["status"],
        "not_found"
    );
    assert_eq!(f.count("forget_confirmation_receipts_v2")?, 1);
    let persisted = f
        .store
        .rows("SELECT * FROM forget_confirmation_receipts_v2", [])?;
    assert!(!json!(persisted).to_string().contains("秘密灯塔"));
    assert!(
        f.store
            .source_events(&f.id.learner_id, std::slice::from_ref(&f.event))?
            .is_empty()
    );

    // Mutating the payload or initiating generation cannot read the result.
    for mutation in ["mode", "target", "preview", "generation"] {
        let mut wrong = mine.clone();
        match mutation {
            "mode" => wrong.mode = "forget_summary".into(),
            "target" => wrong.target_id = "another-id".into(),
            "preview" => wrong.preview_digest = "0".repeat(64),
            _ => wrong.identity.generation = 2,
        }
        assert_eq!(
            code(f.store.lookup_forget_confirmation_v2(&wrong).unwrap_err()),
            "confirmation_payload_mismatch"
        );
        assert_eq!(
            code(f.store.commit_forget_confirmation_v2(&wrong).unwrap_err()),
            "confirmation_payload_mismatch"
        );
    }
    let mut wrong = mine.clone();
    wrong.identity.namespace = "real".into();
    assert_eq!(
        code(f.store.lookup_forget_confirmation_v2(&wrong).unwrap_err()),
        "confirmation_scope_changed"
    );
    f.store.forget(&f.id.learner_id, None)?;
    assert_eq!(
        code(f.store.lookup_forget_confirmation_v2(&mine).unwrap_err()),
        "confirmation_scope_changed"
    );
    assert_eq!(f.count("forget_confirmation_receipts_v2")?, 0);
    assert_eq!(f.count("withdrawn_tutor_requests")?, 0);
    Ok(())
}

#[test]
fn racing_two_connections_create_one_receipt_for_one_id_and_reject_a_different_id() -> Result<()> {
    for same_id in [true, false] {
        let f = Fixture::new()?;
        // Both SQLite connections are opened before work starts. Store::open's
        // explicit restart handling must not interrupt the synthetic live run.
        let other = Store::open(f.dir.path().join("confirm.db"), "simulator")?;
        f.running()?;
        let mine = f.confirmation("first")?;
        let mut theirs = mine.clone();
        if !same_id {
            theirs.confirmation_id = "second".into();
        }
        let barrier = Barrier::new(2);
        let (a, b) = std::thread::scope(|scope| {
            let b = &barrier;
            let their_op = theirs.clone();
            let handle = scope.spawn(move || {
                b.wait();
                other.commit_forget_confirmation_v2(&their_op)
            });
            barrier.wait();
            (
                f.store.commit_forget_confirmation_v2(&mine),
                handle.join().unwrap(),
            )
        });
        if same_id {
            let (a, b) = (a?, b?);
            assert_ne!(a["replayed"], b["replayed"]);
            assert_eq!(a["impact"], b["impact"]);
        } else {
            let (winner, loser, wrong) = match (a, b) {
                (Ok(winner), Err(loser)) => (winner, loser, &theirs),
                (Err(loser), Ok(winner)) => (winner, loser, &mine),
                pair => panic!("expected one winning tab: {pair:?}"),
            };
            assert_eq!(winner["replayed"], false);
            assert_eq!(code(loser), "target_unavailable");
            assert_eq!(
                f.store.lookup_forget_confirmation_v2(wrong)?["status"],
                "not_found"
            );
        }
        assert_eq!(f.count("forget_confirmation_receipts_v2")?, 1);
        assert_eq!(f.store.session(&f.id.session_id)?["generation"], 1);
    }
    Ok(())
}

#[test]
fn receipt_insert_failure_rolls_back_source_turn_run_generation_and_retires_nothing() -> Result<()>
{
    let f = Fixture::new()?;
    f.running()?;
    let op = f.confirmation("atomic")?;
    f.store.db.execute_batch(
        "CREATE TRIGGER injected_receipt_failure BEFORE INSERT ON forget_confirmation_receipts_v2
        BEGIN SELECT RAISE(ABORT,'injected write failure'); END;",
    )?;
    let err = f.store.commit_forget_confirmation_v2(&op).unwrap_err();
    assert!(err.to_string().contains("injected write failure"));
    assert_eq!(
        f.store.lookup_forget_confirmation_v2(&op)?["status"],
        "not_found"
    );
    assert_eq!(f.count("withdrawn_tutor_requests")?, 0);
    assert_eq!(f.count("turns")?, 1);
    assert_eq!(f.count("provider_runs")?, 1);
    assert_eq!(f.store.session(&f.id.session_id)?["generation"], 0);
    let words = f
        .store
        .source_events(&f.id.learner_id, std::slice::from_ref(&f.event))?;
    assert_eq!(words[0]["content"]["text"], "  秘密灯塔 🪼 verbatim  ");
    f.store
        .db
        .execute_batch("DROP TRIGGER injected_receipt_failure")?;
    f.store.commit_forget_confirmation_v2(&op)?;
    assert_eq!(f.count("withdrawn_tutor_requests")?, 1);
    assert!(
        f.store
            .add_turn(
                &f.id.session_id,
                "producing",
                1,
                "assistant",
                "late content",
                "generated",
                &[]
            )
            .is_err()
    );
    assert!(
        f.store
            .start_run("producing", &f.id.learner_id, &f.id.session_id, 1)
            .is_err()
    );
    assert_eq!(f.count("turns")?, 0);
    Ok(())
}

#[test]
fn strict_wire_scope_and_changed_generation_leave_a_live_target_intact() -> Result<()> {
    let f = Fixture::new()?;
    let op = f.confirmation("syntax")?;
    let mut wire = json!(op);
    wire["text"] = json!("forbidden");
    assert!(serde_json::from_value::<ForgetConfirmationIntentV2>(wire).is_err());
    let mut bad = op.clone();
    bad.schema_version = 1;
    assert!(f.store.commit_forget_confirmation_v2(&bad).is_err());
    f.store.bump(&f.id.session_id, "idle")?;
    assert_eq!(
        code(f.store.commit_forget_confirmation_v2(&op).unwrap_err()),
        "generation_changed"
    );
    assert_eq!(f.count("forget_confirmation_receipts_v2")?, 0);
    assert_eq!(
        f.store.db.query_row(
            "SELECT count(*) FROM events WHERE event_id=?",
            params![f.event],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    Ok(())
}
