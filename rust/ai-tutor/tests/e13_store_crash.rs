//! Same real child interruption points as the Workstation suite. Here the two
//! Store calls are in the production startup order and observations use SQLite RO.
#[path = "support/e13_recovery_process.rs"]
mod crash;
use ai_tutor::store::{Store, SubmissionLookupV2};
use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use serde_json::json;

#[tokio::test]
async fn sqlite_process_interruptions_recover_the_exact_durable_facts() -> Result<()> {
    crash::check_matrix("sqlite_process_interruptions_recover_the_exact_durable_facts", |root,intent,startup,cut| async move {
        let path=crash::db_path(&root);
        let owner=Store::open(&path,"simulator")?;
        let report=owner.recover_teaching_outbox()?;
        let mut expected=json!({"schema_version":2,"completed":0,"unknown":0,"cancelled":0,"released_pending":0});
        if startup==1 {
            let key = match cut.name {
                "claimed" => Some("released_pending"),
                "stale_pending"|"stale_claimed" => Some("cancelled"),
                "sending_unsent"|"provider_received"|"wrong_reply"|"stream_without_final" => Some("unknown"),
                "saved_whole_reply"|"saved_stream_final" => Some("completed"),
                _ => None,
            };
            if let Some(key)=key {expected[key]=json!(1);}
        }
        assert_eq!(report,expected,"{} / startup {startup}",cut.name);
        let read=Store {db:Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY)?,namespace:"simulator".into()};
        let lookup=SubmissionLookupV2{schema_version:2,identity:intent.identity.clone(),client_submission_id:intent.client_submission_id.clone()};
        let receipt=read.lookup_submission(&lookup)?;
        assert_eq!(read.replay_turn_submission(&intent)?,receipt);
        assert_eq!(read.db.total_changes(),0);
        Ok(receipt)
    }).await
}
