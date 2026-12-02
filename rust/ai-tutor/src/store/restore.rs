//! Offline comparison of an isolated restore and an independently retained list
//! of decisions. Interactive status continues to require the selected session.
use super::*;

impl Store {
    /// A supplied list covers its exact intents. None means decision history is
    /// unavailable. The migrated candidate can be opened with SQLITE_OPEN_READ_ONLY.
    pub fn audit_restore_decisions_v1(
        &self,
        trusted: Option<&[ForgetConfirmationIntentV2]>,
    ) -> Result<Value> {
        self.read_snapshot(|| {
            let integrity: String = self.db.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            ensure!(integrity == "ok", "restore_integrity_failed");
            ensure!(matches!(self.namespace.as_str(), "real" | "simulator"), "restore_decision_namespace_mismatch");
            let mut decisions = Vec::new();
            let mut review = trusted.is_none();
            for intent in trusted.unwrap_or_default() {
                let status = self.restored_decision_status(intent)?;
                review |= status != "matched";
                decisions.push(json!({
                    "confirmation_id": intent.confirmation_id,
                    "identity": intent.identity,
                    "mode": intent.mode,
                    "target_id": intent.target_id,
                    "status": status,
                }));
            }
            Ok(json!({
                "schema_version": 1, "namespace": self.namespace, "integrity": "ok",
                "decision_history": if trusted.is_some() { "supplied" } else { "unavailable" },
                "status": if review { "review_required" } else { "matched_supplied_decisions" },
                "review_scope": if trusted.is_some() { "listed_decisions" } else { "entire_namespace" },
                "effects_checked": "selected_target",
                "decisions": decisions,
            }))
        })
    }

    fn restored_decision_status(
        &self,
        intent: &ForgetConfirmationIntentV2,
    ) -> Result<&'static str> {
        let id = &intent.identity;
        ensure!(
            id.namespace == self.namespace,
            "restore_decision_namespace_mismatch"
        );
        let digest = intent.payload_digest()?;
        let generation: Option<i64> = self.db.query_row(
            "SELECT MAX(s.generation) FROM learners l JOIN sessions s ON s.learner_id=l.learner_id
             WHERE l.learner_id=? AND l.epoch=? AND s.session_id=? AND s.activity_id=? AND s.generation>=?",
            params![id.learner_id, id.learner_epoch, id.session_id, id.activity_id, id.generation],
            |row| row.get(0),
        )?;
        let Some(generation) = generation else {
            return Ok("owner_unavailable");
        };
        match self.saved_forget_confirmation(intent, &digest) {
            Ok(None) => return Ok("missing_receipt"),
            Err(error) if Store::selective_forget_repreview(&error).is_some() => {
                return Ok("conflicting_receipt");
            }
            Err(error) => return Err(error),
            Ok(Some(receipt)) => {
                if receipt["generation_after"]
                    .as_i64()
                    .is_none_or(|after| after > generation)
                {
                    return Ok("conflicting_receipt");
                }
            }
        }
        let query = if intent.mode == "withdraw_source" {
            "SELECT EXISTS(SELECT 1 FROM events WHERE learner_id=? AND event_id=?)"
        } else {
            "SELECT EXISTS(SELECT 1 FROM memories WHERE learner_id=? AND memory_id=?
             AND (status IS NULL OR status NOT IN('forgotten','withdrawn') OR content IS NOT ''))"
        };
        let present: bool =
            self.db
                .query_row(query, params![id.learner_id, intent.target_id], |row| {
                    row.get(0)
                })?;
        Ok(if present {
            "target_still_present"
        } else {
            "matched"
        })
    }
}
