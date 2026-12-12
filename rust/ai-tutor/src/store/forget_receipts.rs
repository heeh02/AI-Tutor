//! One acknowledgement for one exact, owner-bound confirmation. The sole
//! durable result contains the ID-only impact, never source or summary text.
use super::selective_forget::forget_conflict;
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ForgetConfirmationIntentV2 {
    pub schema_version: u8,
    pub confirmation_id: String,
    pub identity: AnswerIdentity,
    pub mode: String,
    pub target_id: String,
    pub preview_digest: String,
}

impl ForgetConfirmationIntentV2 {
    pub(super) fn payload_digest(&self) -> Result<String> {
        ensure!(
            self.schema_version == 2
                && !self.confirmation_id.is_empty()
                && self.confirmation_id.len() <= 128
                && self
                    .confirmation_id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.:".contains(&c))
                && self.identity.learner_epoch >= 0
                && self.identity.generation >= 0
                && matches!(self.mode.as_str(), "forget_summary" | "withdraw_source")
                && !self.target_id.is_empty()
                && self.target_id.len() <= 160
                && self.preview_digest.len() == 64
                && self
                    .preview_digest
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
            "遗忘确认意图或预览摘要无效"
        );
        // The typed fields, including the originally observed generation,
        // determine equality independently of the client's JSON key order.
        let mut payload = serde_json::to_value(self)?;
        payload.sort_all_objects();
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&payload)?)
        ))
    }
}

impl Store {
    pub(super) fn migrate_forget_confirmation_receipts_v2(&self) -> Result<()> {
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS forget_confirmation_receipts_v2(
                namespace TEXT NOT NULL, learner_id TEXT NOT NULL, learner_epoch INTEGER NOT NULL,
                confirmation_id TEXT NOT NULL, session_id TEXT NOT NULL, activity_id TEXT NOT NULL,
                generation_before INTEGER NOT NULL, generation_after INTEGER NOT NULL,
                mode TEXT NOT NULL CHECK(mode IN('forget_summary','withdraw_source')), target_id TEXT NOT NULL,
                preview_digest TEXT NOT NULL, payload_digest TEXT NOT NULL, impact_json TEXT NOT NULL,
                CHECK(generation_before>=0 AND generation_after>=generation_before),
                PRIMARY KEY(namespace,learner_id,learner_epoch,confirmation_id));
             CREATE TRIGGER IF NOT EXISTS forget_confirmation_owner_deleted AFTER DELETE ON learners BEGIN
                DELETE FROM forget_confirmation_receipts_v2 WHERE learner_id=OLD.learner_id;
             END;
             CREATE TRIGGER IF NOT EXISTS forget_confirmation_epoch_changed AFTER UPDATE OF epoch ON learners
             WHEN NEW.epoch!=OLD.epoch BEGIN
                DELETE FROM forget_confirmation_receipts_v2 WHERE learner_id=OLD.learner_id AND learner_epoch!=NEW.epoch;
             END;
             CREATE TRIGGER IF NOT EXISTS forget_confirmation_session_deleted AFTER DELETE ON sessions BEGIN
                DELETE FROM forget_confirmation_receipts_v2 WHERE session_id=OLD.session_id AND learner_id=OLD.learner_id;
             END;",
        )?;
        let inconsistent: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM forget_confirmation_receipts_v2 r
                LEFT JOIN learners l ON l.learner_id=r.learner_id AND l.epoch=r.learner_epoch
                LEFT JOIN sessions s ON s.learner_id=r.learner_id AND s.session_id=r.session_id AND s.activity_id=r.activity_id
                WHERE r.namespace!=? OR l.learner_id IS NULL OR s.session_id IS NULL
                   OR length(r.preview_digest)!=64 OR length(r.payload_digest)!=64 OR json_valid(r.impact_json)=0)",
            [&self.namespace],
            |row| row.get(0),
        )?;
        ensure!(!inconsistent, "遗忘确认回执的归属或保存结果无效");
        Ok(())
    }

    fn forget_confirmation_generation(&self, id: &AnswerIdentity) -> Result<i64> {
        if id.namespace == self.namespace {
            let generation: Option<i64> = self.db.query_row(
                "SELECT MAX(s.generation) FROM sessions s JOIN learners l ON l.learner_id=s.learner_id
                  WHERE s.session_id=?1 AND s.learner_id=?2 AND s.activity_id=?3 AND l.epoch=?4
                    AND s.rowid=(SELECT max(rowid) FROM sessions WHERE learner_id=?2)",
                params![id.session_id, id.learner_id, id.activity_id, id.learner_epoch],
                |row| row.get(0),
            )?;
            if let Some(generation) = generation {
                return Ok(generation);
            }
        }
        Err(forget_conflict(
            "confirmation_scope_changed",
            "refresh_identity",
        ))
    }

    pub(super) fn saved_forget_confirmation(
        &self,
        intent: &ForgetConfirmationIntentV2,
        digest: &str,
    ) -> Result<Option<Value>> {
        let id = &intent.identity;
        let Some(saved) = self.one(
            "SELECT session_id,activity_id,generation_before,generation_after,mode,target_id,
                preview_digest,payload_digest,impact_json FROM forget_confirmation_receipts_v2
             WHERE namespace=? AND learner_id=? AND learner_epoch=? AND confirmation_id=?",
            params![
                id.namespace,
                id.learner_id,
                id.learner_epoch,
                intent.confirmation_id
            ],
        )?
        else {
            return Ok(None);
        };
        if saved["session_id"] != id.session_id || saved["activity_id"] != id.activity_id {
            return Err(forget_conflict(
                "confirmation_scope_changed",
                "refresh_identity",
            ));
        }
        if saved["payload_digest"] != digest
            || saved["generation_before"] != id.generation
            || saved["mode"] != intent.mode
            || saved["target_id"] != intent.target_id
            || saved["preview_digest"] != intent.preview_digest
        {
            return Err(forget_conflict(
                "confirmation_payload_mismatch",
                "review_intent",
            ));
        }
        let impact: Value = serde_json::from_str(s(&saved, "impact_json"))?;
        Ok(Some(
            json!({"schema_version":2,"confirmation_id":intent.confirmation_id,"identity":id,
            "mode":intent.mode,"target_id":intent.target_id,"preview_digest":intent.preview_digest,
            "status":"committed","committed":true,"replayed":true,
            "generation_after":saved["generation_after"],"impact":impact}),
        ))
    }

    /// Reads the receipt for this exact intent. Target disappearance and a
    /// different tab's committed intent never become success evidence.
    pub fn lookup_forget_confirmation_v2(
        &self,
        intent: &ForgetConfirmationIntentV2,
    ) -> Result<Value> {
        let digest = intent.payload_digest()?;
        // Scope and receipt must be read from one snapshot. A status lookup
        // needs no writer reservation and works on a read-only connection.
        let snapshot = if self.db.is_autocommit() {
            Some(rusqlite::Transaction::new_unchecked(
                &self.db,
                rusqlite::TransactionBehavior::Deferred,
            )?)
        } else {
            None
        };
        self.forget_confirmation_generation(&intent.identity)?;
        let result = self.saved_forget_confirmation(intent, &digest)?.unwrap_or_else(|| json!({
            "schema_version":2,"confirmation_id":intent.confirmation_id,"identity":intent.identity,
            "mode":intent.mode,"target_id":intent.target_id,"preview_digest":intent.preview_digest,
            "status":"not_found","committed":false,"replayed":false
        }));
        if let Some(snapshot) = snapshot {
            snapshot.commit()?;
        }
        Ok(result)
    }

    /// BEGIN IMMEDIATE serializes a fresh graph compare, erasure, and receipt
    /// insertion. Retrying an already successful intent performs no cleanup.
    pub fn commit_forget_confirmation_v2(
        &self,
        intent: &ForgetConfirmationIntentV2,
    ) -> Result<Value> {
        let digest = intent.payload_digest()?;
        self.tx(|| {
            let id = &intent.identity;
            let current_generation = self.forget_confirmation_generation(id)?;
            if let Some(saved) = self.saved_forget_confirmation(intent, &digest)? {
                return Ok(saved);
            }
            if current_generation != id.generation {
                // Preserve v1's distinguishable "target gone". An unrelated
                // generation change on an extant target requires a fresh preview.
                self.selective_forget_target_exists(&id.learner_id, &intent.mode, &intent.target_id)?;
                return Err(forget_conflict("generation_changed", "refresh_identity"));
            }
            let confirmed = self.commit_selective_forget(&id.learner_id, &intent.mode, &intent.target_id,
                id.learner_epoch, &intent.preview_digest)?;
            let generation_after = self.forget_confirmation_generation(id)?;
            self.db.execute(
                "INSERT INTO forget_confirmation_receipts_v2(namespace,learner_id,learner_epoch,confirmation_id,
                 session_id,activity_id,generation_before,generation_after,mode,target_id,preview_digest,payload_digest,impact_json)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![id.namespace,id.learner_id,id.learner_epoch,intent.confirmation_id,id.session_id,id.activity_id,
                    id.generation,generation_after,intent.mode,intent.target_id,intent.preview_digest,digest,confirmed["impact"].to_string()],
            )?;
            Ok(json!({"schema_version":2,"confirmation_id":intent.confirmation_id,"identity":id,
                "mode":intent.mode,"target_id":intent.target_id,"preview_digest":intent.preview_digest,
                "status":"committed","committed":true,"replayed":false,
                "generation_after":generation_after,"impact":confirmed["impact"]}))
        })
    }
}
