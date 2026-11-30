//! Versioned learner submissions. Only the live event/turn hold accepted words.
//! A teaching task may encompass the provider policy's explicitly authorized fallback.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SubmissionOriginV2 {
    Typed {},
    ReviewedText {},
    ConfirmedTranscript { receipt_id: String },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TurnSubmissionV2 {
    pub schema_version: u32,
    pub identity: AnswerIdentity,
    pub client_submission_id: String,
    pub text: String,
    pub input_origin: SubmissionOriginV2,
    pub auto_speak: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerSubmissionV2 {
    pub schema_version: u32,
    pub identity: AnswerIdentity,
    pub client_submission_id: String,
    pub text: String,
    pub input_origin: SubmissionOriginV2,
    pub question: AnswerSourceRef,
    pub revision: AnswerRevision,
    #[serde(deserialize_with = "read_submission_hint")]
    pub hint: Option<HintReceiptRef>,
}

// The digest covers the exact v2 wire fields. Require explicit null for nullable fields so a
// client hashing its original DTO gets the same digest. Legacy hint deserialization stays intact.
fn read_submission_hint<'de, D>(reader: D) -> std::result::Result<Option<HintReceiptRef>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct WireHint {
        turn_id: String,
        generation: i64,
        #[serde(deserialize_with = "Option::<i64>::deserialize")]
        sequence: Option<i64>,
    }
    Ok(
        Option::<WireHint>::deserialize(reader)?.map(|hint| HintReceiptRef {
            turn_id: hint.turn_id,
            generation: hint.generation,
            sequence: hint.sequence,
        }),
    )
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SubmissionLookupV2 {
    pub schema_version: u32,
    pub identity: AnswerIdentity,
    pub client_submission_id: String,
}

#[derive(Debug)]
struct SubmissionConflict(&'static str);

impl std::fmt::Display for SubmissionConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for SubmissionConflict {}

pub(super) fn conflict(code: &'static str) -> anyhow::Error {
    SubmissionConflict(code).into()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

fn payload_digest(intent: &impl Serialize) -> Result<String> {
    let mut value = serde_json::to_value(intent)?;
    value.sort_all_objects();
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&value)?)))
}

impl SubmissionOriginV2 {
    // The server resolves this under its recording/control lock. The wire type cannot contain a transcript.
    fn check_verified(&self, verified: &ConfirmedInputSource) -> Result<()> {
        let correct = matches!(
            (self, verified),
            (Self::Typed {}, ConfirmedInputSource::Typed)
                | (Self::ReviewedText {}, ConfirmedInputSource::ReviewedText)
                | (
                    Self::ConfirmedTranscript { .. },
                    ConfirmedInputSource::AsrConfirmed { .. }
                )
        );
        ensure!(correct, conflict("input_origin_mismatch"));
        Ok(())
    }

    fn recording_digest(&self) -> Result<Option<String>> {
        match self {
            Self::ConfirmedTranscript { receipt_id } => {
                ensure!(valid_id(receipt_id), "invalid_recording_receipt");
                Ok(Some(format!("{:x}", Sha256::digest(receipt_id.as_bytes()))))
            }
            _ => Ok(None),
        }
    }
}

impl Store {
    pub fn submission_conflict(error: &anyhow::Error) -> Option<Value> {
        error
            .downcast_ref::<SubmissionConflict>()
            .map(|e| json!({"schema_version":2,"code":e.0}))
    }

    pub(super) fn migrate_submission_receipts(&self) -> Result<()> {
        self.db.execute_batch("
            CREATE TABLE IF NOT EXISTS submission_receipts_v2(
                submission_id TEXT PRIMARY KEY NOT NULL, request_id TEXT NOT NULL UNIQUE,
                namespace TEXT NOT NULL, learner_id TEXT NOT NULL, learner_epoch INTEGER NOT NULL CHECK(learner_epoch>=0),
                session_id TEXT NOT NULL, activity_id TEXT NOT NULL, client_submission_id TEXT NOT NULL,
                kind TEXT NOT NULL CHECK(kind IN('turn','answer')),payload_digest TEXT NOT NULL CHECK(length(payload_digest)=64),
                original_generation INTEGER NOT NULL CHECK(original_generation>=0),generation INTEGER NOT NULL,
                event_id TEXT NOT NULL UNIQUE, event_version INTEGER NOT NULL CHECK(event_version>0), turn_id TEXT NOT NULL UNIQUE,
                recording_digest TEXT CHECK(length(recording_digest)=64),status TEXT NOT NULL CHECK(status IN('accepted','revoked')),
                CHECK((kind='answer' AND generation=original_generation)
                    OR (kind='turn' AND generation IN(original_generation+1,original_generation+2))),
                UNIQUE(namespace,learner_id,client_submission_id), UNIQUE(namespace,recording_digest)
            );
            CREATE TABLE IF NOT EXISTS teaching_outbox_v2(
                request_id TEXT PRIMARY KEY NOT NULL,auto_speak INTEGER NOT NULL CHECK(auto_speak IN(0,1)),
                status TEXT NOT NULL CHECK(status IN('pending','claimed','sending','completed','failed','cancelled','unknown','revoked')),
                claim_token TEXT UNIQUE,version INTEGER NOT NULL CHECK(version>0),
                CHECK((status IN('claimed','sending'))=(claim_token IS NOT NULL))
            );
            CREATE INDEX IF NOT EXISTS teaching_outbox_state_v2 ON teaching_outbox_v2(status,request_id);
            CREATE VIEW IF NOT EXISTS submission_live_fact_v2 AS
                SELECT r.request_id FROM submission_receipts_v2 r
                JOIN events e ON e.event_id=r.event_id AND e.learner_id=r.learner_id AND e.session_id=r.session_id
                JOIN education_event_meta m ON m.event_id=e.event_id AND m.learner_id=e.learner_id
                    AND m.session_id=e.session_id AND m.namespace=r.namespace AND m.status='active'
                    AND m.version=r.event_version AND m.kind=CASE r.kind WHEN 'turn' THEN 'learner_statement' ELSE 'learner_answer' END
                JOIN turns t ON t.turn_id=r.turn_id AND t.learner_id=r.learner_id AND t.session_id=r.session_id
                    AND t.request_id=r.request_id AND t.generation=r.generation AND t.role='user'
                    AND t.content=json_extract(e.content,'$.text') AND t.evidence=json_array(r.event_id)
                JOIN sessions s ON s.session_id=r.session_id AND s.learner_id=r.learner_id AND s.activity_id=r.activity_id
                WHERE r.status='accepted' AND e.source_type=CASE WHEN r.namespace='simulator' THEN 'simulated' ELSE 'learner_report' END;
            CREATE VIEW IF NOT EXISTS teaching_dispatchable_v2 AS
                SELECT r.request_id FROM submission_receipts_v2 r JOIN submission_live_fact_v2 live USING(request_id)
                JOIN sessions s ON s.session_id=r.session_id AND s.learner_id=r.learner_id AND s.activity_id=r.activity_id
                    AND s.generation=r.generation AND s.status!='finished'
                JOIN learners l ON l.learner_id=r.learner_id AND l.epoch=r.learner_epoch
                WHERE r.kind='turn' AND s.rowid=(SELECT max(rowid) FROM sessions WHERE learner_id=l.learner_id);
            CREATE VIEW IF NOT EXISTS teaching_saved_completion_v2 AS
                SELECT r.request_id FROM submission_receipts_v2 r JOIN submission_live_fact_v2 f USING(request_id)
                JOIN provider_runs p ON p.request_id=r.request_id AND p.learner_id=r.learner_id
                    AND p.session_id=r.session_id AND p.status='completed'
                JOIN turns t ON t.request_id=r.request_id AND t.learner_id=r.learner_id AND t.session_id=r.session_id
                    AND t.generation=r.generation AND t.role='assistant'
                LEFT JOIN tutor_streams st ON st.request_id=r.request_id
                WHERE r.kind='turn' AND ((st.request_id IS NULL AND length(t.content)>0)
                    OR (st.turn_id=t.turn_id AND st.session_id=r.session_id AND st.learner_id=r.learner_id
                        AND st.generation=r.generation AND st.learner_epoch=r.learner_epoch AND st.final_validated=1));
            CREATE TRIGGER IF NOT EXISTS submission_live_insert_v2 AFTER INSERT ON submission_receipts_v2
            WHEN NOT EXISTS(SELECT 1 FROM submission_live_fact_v2 WHERE request_id=NEW.request_id)
            BEGIN SELECT RAISE(ABORT,'submission_source_unavailable'); END;
            CREATE TRIGGER IF NOT EXISTS teaching_owner_insert_v2 BEFORE INSERT ON teaching_outbox_v2
            WHEN NOT EXISTS(SELECT 1 FROM teaching_dispatchable_v2 WHERE request_id=NEW.request_id)
            BEGIN SELECT RAISE(ABORT,'teaching_owner_unavailable'); END;
            CREATE TRIGGER IF NOT EXISTS submission_revoke_event_v2 AFTER DELETE ON events BEGIN
                UPDATE submission_receipts_v2 SET status='revoked' WHERE event_id=OLD.event_id AND status='accepted'; END;
            CREATE TRIGGER IF NOT EXISTS submission_revoke_turn_v2 AFTER DELETE ON turns BEGIN
                UPDATE submission_receipts_v2 SET status='revoked' WHERE turn_id=OLD.turn_id AND status='accepted'; END;
            CREATE TRIGGER IF NOT EXISTS submission_revoke_metadata_v2 AFTER UPDATE OF status,version ON education_event_meta
            WHEN NEW.status!='active' OR NEW.version!=OLD.version BEGIN
                UPDATE submission_receipts_v2 SET status='revoked' WHERE event_id=OLD.event_id AND status='accepted'; END;
            CREATE TRIGGER IF NOT EXISTS submission_retire_teaching_v2 AFTER UPDATE OF status ON submission_receipts_v2
            WHEN NEW.status='revoked' AND OLD.status='accepted' BEGIN
                UPDATE teaching_outbox_v2 SET status='revoked',claim_token=NULL,version=version+1
                    WHERE request_id=NEW.request_id AND status!='revoked'; END;
            CREATE TRIGGER IF NOT EXISTS submission_remove_task_v2 AFTER DELETE ON submission_receipts_v2 BEGIN
                DELETE FROM teaching_outbox_v2 WHERE request_id=OLD.request_id; END;
            CREATE TRIGGER IF NOT EXISTS submission_remove_session_v2 AFTER DELETE ON sessions BEGIN
                DELETE FROM submission_receipts_v2 WHERE learner_id=OLD.learner_id AND session_id=OLD.session_id; END;
            CREATE TRIGGER IF NOT EXISTS submission_remove_learner_v2 AFTER DELETE ON learners BEGIN
                DELETE FROM submission_receipts_v2 WHERE learner_id=OLD.learner_id; END;
        ")?;
        let invalid:bool=self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM submission_receipts_v2 r
                LEFT JOIN sessions s ON s.session_id=r.session_id AND s.learner_id=r.learner_id AND s.activity_id=r.activity_id
                LEFT JOIN learners l ON l.learner_id=r.learner_id
                WHERE r.namespace!=?1 OR s.session_id IS NULL OR l.learner_id IS NULL OR
                    (r.status='accepted' AND NOT EXISTS(SELECT 1 FROM submission_live_fact_v2 f WHERE f.request_id=r.request_id))
              UNION ALL SELECT 1 FROM teaching_outbox_v2 o LEFT JOIN submission_receipts_v2 r
                ON r.request_id=o.request_id AND r.kind='turn' WHERE r.request_id IS NULL OR (r.status='revoked' AND o.status!='revoked')
              UNION ALL SELECT 1 FROM submission_receipts_v2 r LEFT JOIN teaching_outbox_v2 o USING(request_id)
                WHERE r.kind='turn' AND o.request_id IS NULL)",
            [&self.namespace],|r|r.get(0))?;
        ensure!(!invalid, "submission_storage_inconsistent");
        Ok(())
    }

    pub(super) fn clear_submission_receipts(&self, lid: &str) -> Result<()> {
        self.db.execute(
            "DELETE FROM submission_receipts_v2 WHERE namespace=? AND learner_id=?",
            params![self.namespace, lid],
        )?;
        Ok(())
    }

    fn check_submission_scope(&self, version: u32, id: &AnswerIdentity, nonce: &str) -> Result<()> {
        ensure!(version == 2, "unsupported_schema_version");
        ensure!(
            valid_id(nonce) && id.learner_epoch >= 0 && id.generation >= 0,
            "invalid_submission_identity"
        );
        ensure!(
            id.namespace == self.namespace,
            conflict("submission_scope_unavailable")
        );
        let live: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions s JOIN learners l ON l.learner_id=s.learner_id
             WHERE s.learner_id=?1 AND l.epoch=?2 AND s.session_id=?3 AND s.activity_id=?4
                AND s.rowid=(SELECT max(rowid) FROM sessions WHERE learner_id=?1))",
            params![
                id.learner_id,
                id.learner_epoch,
                id.session_id,
                id.activity_id
            ],
            |r| r.get(0),
        )?;
        ensure!(live, conflict("submission_scope_unavailable"));
        Ok(())
    }

    fn submission_row(&self, id: &AnswerIdentity, nonce: &str) -> Result<Option<Value>> {
        self.one(
            "SELECT r.*,o.status AS teaching_state FROM submission_receipts_v2 r LEFT JOIN teaching_outbox_v2 o USING(request_id)
             WHERE r.namespace=? AND r.learner_id=? AND r.client_submission_id=?",
            params![id.namespace,id.learner_id,nonce])
    }

    fn receipt_projection(&self, row: &Value, replayed: bool) -> Result<Value> {
        if row["status"] == "accepted" {
            let live: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM submission_live_fact_v2 WHERE request_id=?)",
                [s(row, "request_id")],
                |r| r.get(0),
            )?;
            ensure!(live, conflict("submission_source_unavailable"));
        }
        let teaching = match s(row, "kind") {
            "turn" => row["teaching_state"]
                .as_str()
                .ok_or_else(|| anyhow!("submission_storage_inconsistent"))?,
            _ => "not_requested",
        };
        Ok(
            json!({"schema_version":2,"submission_id":row["submission_id"],"client_submission_id":row["client_submission_id"],
            "kind":row["kind"],"payload_digest":row["payload_digest"],"original_generation":row["original_generation"],
            "generation":row["generation"],"request_id":row["request_id"],"event_id":row["event_id"],
            "event_version":row["event_version"],"turn_id":row["turn_id"],"status":row["status"],
            "teaching":{"state":teaching},"replayed":replayed}),
        )
    }

    fn existing_submission(
        &self,
        version: u32,
        id: &AnswerIdentity,
        nonce: &str,
        intent_digest: Option<&str>,
    ) -> Result<Option<Value>> {
        self.check_submission_scope(version, id, nonce)?;
        let Some(row) = self.submission_row(id, nonce)? else {
            return Ok(None);
        };
        ensure!(
            row["learner_epoch"] == id.learner_epoch
                && row["session_id"] == id.session_id
                && row["activity_id"] == id.activity_id,
            conflict("submission_scope_unavailable")
        );
        if let Some(hash) = intent_digest {
            ensure!(
                row["payload_digest"] == hash,
                conflict("submission_payload_conflict")
            );
        }
        ensure!(
            row["original_generation"] == id.generation,
            conflict("submission_generation_changed")
        );
        Ok(Some(self.receipt_projection(&row, true)?))
    }

    pub fn lookup_submission(&self, lookup: &SubmissionLookupV2) -> Result<Option<Value>> {
        self.read_snapshot(|| {
            self.existing_submission(
                lookup.schema_version,
                &lookup.identity,
                &lookup.client_submission_id,
                None,
            )
        })
    }

    /// A successful replay is read before validating a new generation or inspecting a recording.
    /// If no receipt exists, preflight the fresh intent before runtime cancellation can retire a ticket.
    pub fn replay_turn_submission(&self, intent: &TurnSubmissionV2) -> Result<Option<Value>> {
        let hash = payload_digest(intent)?;
        self.read_snapshot(|| {
            let receipt = self.existing_submission(
                intent.schema_version,
                &intent.identity,
                &intent.client_submission_id,
                Some(&hash),
            )?;
            if receipt.is_none() {
                self.preflight_fresh_submission(
                    &intent.identity,
                    &intent.text,
                    &intent.input_origin,
                )?;
            }
            Ok(receipt)
        })
    }

    pub fn replay_answer_submission(&self, intent: &AnswerSubmissionV2) -> Result<Option<Value>> {
        let hash = payload_digest(intent)?;
        self.read_snapshot(|| {
            let receipt = self.existing_submission(
                intent.schema_version,
                &intent.identity,
                &intent.client_submission_id,
                Some(&hash),
            )?;
            if receipt.is_none() {
                self.preflight_fresh_submission(
                    &intent.identity,
                    &intent.text,
                    &intent.input_origin,
                )?;
                self.require_open_question(&intent.identity, &intent.question)?;
            }
            Ok(receipt)
        })
    }

    fn preflight_fresh_submission(
        &self,
        id: &AnswerIdentity,
        text: &str,
        origin: &SubmissionOriginV2,
    ) -> Result<()> {
        self.check_answer_identity(id)?;
        ensure!(
            super::learner_answer::valid_words(text, 4000),
            "invalid_submission_text"
        );
        self.available_recording(origin)?;
        Ok(())
    }

    fn available_recording(&self, origin: &SubmissionOriginV2) -> Result<Option<String>> {
        let hash = origin.recording_digest()?;
        if let Some(hash) = &hash {
            let used: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM submission_receipts_v2 WHERE namespace=? AND recording_digest=?)",
                params![self.namespace,hash],
                |row| row.get(0),
            )?;
            ensure!(!used, conflict("recording_receipt_used"));
        }
        Ok(hash)
    }

    /// Caller holds workstation control and has already looked for a successful replay before resolving a recording.
    /// None is a direct write at the original generation; Some is the exact idle generation yielded by cancellation.
    pub fn commit_turn_submission(
        &self,
        intent: &TurnSubmissionV2,
        after_cancel: Option<i64>,
        source: ConfirmedInputSource,
    ) -> Result<Value> {
        let id = &intent.identity;
        let hash = payload_digest(intent)?;
        self.tx(|| {
            if let Some(receipt)=self.existing_submission(intent.schema_version,id,&intent.client_submission_id,Some(&hash))? {
                return Ok(receipt);
            }
            intent.input_origin.check_verified(&source)?;
            let recording = self.available_recording(&intent.input_origin)?;
            let current=after_cancel.unwrap_or(id.generation);
            let owns_cancel=after_cancel.is_none() || id.generation.checked_add(1)==after_cancel;
            let exact:bool=self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE session_id=? AND generation=? AND status!='finished'
                 AND (? IS NULL OR status='idle'))",params![id.session_id,current,after_cancel],|r|r.get(0))?;
            ensure!(owns_cancel && exact && current<i64::MAX,conflict("submission_generation_changed"));
            let generation=self.bump(&id.session_id,"generating")?;
            let rid=uid("request");
            let event=self.record_confirmed_learner_input(&id.learner_id,&id.session_id,generation,&rid,&intent.text,source)?;
            self.save_submission(id,&intent.client_submission_id,&rid,"turn",&hash,generation,&event,recording.as_deref())?;
            self.db.execute("INSERT INTO teaching_outbox_v2(request_id,auto_speak,status,version) VALUES(?,?,'pending',1)",
                params![rid,intent.auto_speak])?;
            self.new_submission_projection(id,&intent.client_submission_id)
        })
    }

    pub fn commit_answer_submission(
        &self,
        intent: &AnswerSubmissionV2,
        source: ConfirmedInputSource,
    ) -> Result<Value> {
        self.commit_verified_answer(intent, None, || Ok(source))
    }

    /// The input owner is consulted only for a new intent, inside the same write
    /// transaction as replay, consumption, question validation and the answer.
    /// The v1 compatibility wire supplies the digest of its original JSON.
    pub(crate) fn commit_verified_answer(
        &self,
        intent: &AnswerSubmissionV2,
        original_digest: Option<&str>,
        resolve_source: impl FnOnce() -> Result<ConfirmedInputSource>,
    ) -> Result<Value> {
        let id = &intent.identity;
        let hash = match original_digest {
            Some(digest) => digest.to_owned(),
            None => payload_digest(intent)?,
        };
        self.tx(|| {
            if let Some(receipt) = self.existing_submission(
                intent.schema_version,
                id,
                &intent.client_submission_id,
                Some(&hash),
            )? {
                return Ok(receipt);
            }
            self.check_answer_identity(id)?;
            self.require_open_question(id, &intent.question)?;
            let recording = self.available_recording(&intent.input_origin)?;
            let source = resolve_source()?;
            intent.input_origin.check_verified(&source)?;
            let input = match source {
                ConfirmedInputSource::Typed => AnswerInput::Typed {},
                ConfirmedInputSource::ReviewedText => AnswerInput::ReviewedText {},
                ConfirmedInputSource::AsrConfirmed { transcript } => {
                    AnswerInput::AsrConfirmed { transcript }
                }
                ConfirmedInputSource::Unspecified => return Err(conflict("input_origin_mismatch")),
            };
            let rid = uid("request");
            let event = self.record_learner_answer(&AnswerIntent {
                identity: id.clone(),
                request_id: rid.clone(),
                question: intent.question.clone(),
                text: intent.text.clone(),
                input,
                revision: intent.revision.clone(),
                hint: intent.hint.clone(),
            })?;
            self.save_submission(
                id,
                &intent.client_submission_id,
                &rid,
                "answer",
                &hash,
                id.generation,
                &event,
                recording.as_deref(),
            )?;
            self.new_submission_projection(id, &intent.client_submission_id)
        })
    }

    fn save_submission(
        &self,
        id: &AnswerIdentity,
        nonce: &str,
        rid: &str,
        kind: &str,
        hash: &str,
        generation: i64,
        event: &Value,
        recording: Option<&str>,
    ) -> Result<()> {
        self.db.execute(
            "INSERT INTO submission_receipts_v2(submission_id,request_id,namespace,learner_id,learner_epoch,session_id,activity_id,
                 client_submission_id,kind,payload_digest,original_generation,generation,event_id,event_version,turn_id,recording_digest,status)
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,'accepted')",
            params![uid("submission"),rid,id.namespace,id.learner_id,id.learner_epoch,id.session_id,id.activity_id,nonce,kind,hash,
                id.generation,generation,s(event,"event_id"),event["event_version"].as_i64(),s(event,"turn_id"),recording])?;
        Ok(())
    }

    fn new_submission_projection(&self, id: &AnswerIdentity, nonce: &str) -> Result<Value> {
        let row = self
            .submission_row(id, nonce)?
            .ok_or_else(|| anyhow!("submission_storage_inconsistent"))?;
        self.receipt_projection(&row, false)
    }

    /// A token only reserves a local logical task. An external call requires begin_teaching_send.
    pub fn claim_teaching_task(&self, request_id: &str) -> Result<Option<String>> {
        self.tx(|| {
            let token = uid("claim");
            let changed = self.db.execute(
                "UPDATE teaching_outbox_v2 SET status='claimed',claim_token=?1,version=version+1
                 WHERE request_id=?2 AND status='pending' AND EXISTS
                    (SELECT 1 FROM teaching_dispatchable_v2 WHERE request_id=?2)",
                params![token, request_id],
            )?;
            if changed == 1 {
                return Ok(Some(token));
            }
            // A stale pending job cannot be started by a subsequent retry.
            self.db.execute(
                "UPDATE teaching_outbox_v2 SET status='cancelled',version=version+1
                WHERE request_id=?1 AND status='pending' AND NOT EXISTS
                    (SELECT 1 FROM teaching_dispatchable_v2 WHERE request_id=?1)",
                [request_id],
            )?;
            Ok(None)
        })
    }

    /// Revalidate the exact provider-bound context in the same transaction that hands off the task.
    pub fn begin_teaching_send(&self, request: &Value, token: &str) -> Result<()> {
        let rid = s(request, "request_id");
        self.tx(|| {
            let owned: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM teaching_outbox_v2 o JOIN teaching_dispatchable_v2 d USING(request_id)
                 WHERE o.request_id=? AND o.status='claimed' AND o.claim_token=?)",
                params![rid, token],
                |r| r.get(0),
            )?;
            ensure!(owned, conflict("teaching_claim_unavailable"));
            self.bind_tutor_context(request)?;
            let changed = self.db.execute(
                "UPDATE teaching_outbox_v2 SET status='sending',version=version+1
                 WHERE request_id=? AND status='claimed' AND claim_token=?",
                params![rid, token],
            )?;
            ensure!(changed == 1, conflict("teaching_claim_unavailable"));
            Ok(())
        })
    }

    /// Completion comes from the runtime's observed result. A post-handoff ambiguous failure is unknown.
    pub fn finish_teaching_task(&self, request_id: &str, token: &str, outcome: &str) -> Result<()> {
        ensure!(
            matches!(outcome, "completed" | "failed" | "cancelled" | "unknown"),
            "invalid_teaching_outcome"
        );
        self.tx(|| {
            let changed=self.db.execute(
                "UPDATE teaching_outbox_v2 SET status=CASE WHEN status='sending' AND ?1='cancelled'
                    THEN 'unknown' ELSE ?1 END,claim_token=NULL,version=version+1
                 WHERE request_id=?2 AND claim_token=?3 AND
                    (status='sending' OR (status='claimed' AND ?1 IN ('failed','cancelled')))
                    AND (?1!='completed' OR EXISTS(SELECT 1 FROM teaching_saved_completion_v2 WHERE request_id=?2))",
                params![outcome,request_id,token])?;
            ensure!(changed==1,conflict("teaching_transition_unavailable"));
            Ok(())
        })
    }

    /// Startup retires volatile work. A still-dispatchable, never-sent job owns the
    /// current generation until exclusive recovery releases its previous claim.
    pub(super) fn recover_interrupted_session_generations(&self) -> Result<()> {
        self.db.execute(
            "UPDATE sessions SET status='idle',generation=generation+CASE WHEN EXISTS(
                SELECT 1 FROM submission_receipts_v2 r JOIN teaching_outbox_v2 o USING(request_id)
                JOIN teaching_dispatchable_v2 d USING(request_id)
                WHERE r.session_id=sessions.session_id AND r.learner_id=sessions.learner_id
                    AND o.status IN('pending','claimed')
            ) THEN 0 ELSE 1 END WHERE status='generating'",
            [],
        )?;
        Ok(())
    }

    /// Only the process that has established exclusive runtime startup may recover abandoned work.
    /// Opening another SQLite connection must not surrender a live dispatcher's claim.
    pub fn recover_teaching_outbox(&self) -> Result<Value> {
        self.tx(|| {
            // A validated reply and its completed provider run may already be durable when the
            // process dies between generate() returning and storing the final outbox transition.
            let completed=self.db.execute("UPDATE teaching_outbox_v2 SET status='completed',claim_token=NULL,version=version+1
                WHERE status='sending' AND EXISTS(SELECT 1 FROM teaching_saved_completion_v2 c
                    WHERE c.request_id=teaching_outbox_v2.request_id)",[])?;
            let unknown=self.db.execute("UPDATE teaching_outbox_v2 SET status='unknown',claim_token=NULL,version=version+1
                WHERE status='sending'",[])?;
            let cancelled=self.db.execute("UPDATE teaching_outbox_v2 SET status='cancelled',claim_token=NULL,version=version+1
                WHERE status IN('pending','claimed') AND NOT EXISTS(SELECT 1 FROM teaching_dispatchable_v2 d
                    WHERE d.request_id=teaching_outbox_v2.request_id)",[])?;
            let pending=self.db.execute("UPDATE teaching_outbox_v2 SET status='pending',claim_token=NULL,version=version+1
                WHERE status='claimed'",[])?;
            Ok(json!({"schema_version":2,"completed":completed,"unknown":unknown,"cancelled":cancelled,"released_pending":pending}))
        })
    }

    /// Called by the forget planner inside its transaction. Only actual source/own-turn withdrawals revoke
    /// an independent submission. A forgotten input in the final model context retires its teaching task.
    pub(super) fn submission_forget_impact(
        &self,
        lid: &str,
        source_event_ids: &[String],
        turn_ids: &[String],
        context_request_ids: &[String],
    ) -> Result<Value> {
        let sources = json!(source_event_ids).to_string();
        let turns = json!(turn_ids).to_string();
        let contexts = json!(context_request_ids).to_string();
        let receipts=self.forget_impact_rows(
            "SELECT request_id,client_submission_id,session_id,activity_id,event_id,event_version,turn_id,status
             FROM submission_receipts_v2 WHERE namespace=?1 AND learner_id=?2 AND status='accepted' AND
                (event_id IN (SELECT value FROM json_each(?3)) OR turn_id IN (SELECT value FROM json_each(?4)))
             ORDER BY request_id",
            params![self.namespace,lid,sources,turns])?;
        let outbox=self.forget_impact_rows(
            "SELECT o.request_id,r.session_id,o.status,o.version FROM teaching_outbox_v2 o
             JOIN submission_receipts_v2 r ON r.request_id=o.request_id
             WHERE r.namespace=?1 AND r.learner_id=?2 AND o.status!='revoked' AND
                (r.event_id IN (SELECT value FROM json_each(?3)) OR r.turn_id IN (SELECT value FROM json_each(?4))
                 OR o.request_id IN (SELECT value FROM json_each(?5))) ORDER BY o.request_id",
            params![self.namespace,lid,sources,turns,contexts])?;
        Ok(json!({"submission_receipts":receipts,"teaching_outbox":outbox}))
    }

    /// Call before removing the source or turn so the versioned transitions exactly match the preview.
    pub(super) fn revoke_submission_impact(&self, lid: &str, impact: &Value) -> Result<()> {
        for task in impact["teaching_outbox"]
            .as_array()
            .ok_or_else(|| anyhow!("invalid_submission_impact"))?
        {
            let changed=self.db.execute(
                "UPDATE teaching_outbox_v2 SET status='revoked',claim_token=NULL,version=version+1
                 WHERE request_id=?1 AND status=?2 AND version=?3 AND EXISTS(SELECT 1 FROM submission_receipts_v2
                    WHERE request_id=?1 AND namespace=?4 AND learner_id=?5)",
                params![s(task,"request_id"),s(task,"status"),task["version"].as_i64(),self.namespace,lid])?;
            ensure!(changed == 1, "stale_submission_impact");
        }
        for receipt in impact["submission_receipts"]
            .as_array()
            .ok_or_else(|| anyhow!("invalid_submission_impact"))?
        {
            let changed=self.db.execute(
                "UPDATE submission_receipts_v2 SET status='revoked'
                 WHERE namespace=? AND learner_id=? AND request_id=? AND event_id=? AND event_version=? AND turn_id=? AND status='accepted'",
                params![self.namespace,lid,s(receipt,"request_id"),s(receipt,"event_id"),receipt["event_version"].as_i64(),s(receipt,"turn_id")])?;
            ensure!(changed == 1, "stale_submission_impact");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_utf8_dto_examples_match_the_independently_computed_sha256() -> Result<()> {
        let turn: TurnSubmissionV2 = serde_json::from_value(json!({
            "schema_version":2,"identity":{"namespace":"simulator","learner_id":"sim_child","session_id":"session_story",
                "activity_id":"activity_story","learner_epoch":0,"generation":7},"client_submission_id":"story_input_1",
            "text":" 让小鲸鱼去找月亮\n","input_origin":{"kind":"typed"},"auto_speak":false}))?;
        let answer: AnswerSubmissionV2 = serde_json::from_value(json!({
            "schema_version":2,"identity":{"namespace":"simulator","learner_id":"sim_child","session_id":"session_math",
                "activity_id":"activity_math","learner_epoch":0,"generation":3},"client_submission_id":"answer_1",
            "question":{"event_id":"question_1","event_version":1},"text":" 2/5 ",
            "input_origin":{"kind":"confirmed_transcript","receipt_id":"recording_server_1"},"revision":{"kind":"initial"},"hint":null}))?;
        assert_eq!(
            payload_digest(&turn)?,
            "b8419c551332649cfd47fa5cbe9a38956d407f0fbdbc944712ae4263850c8042"
        );
        assert_eq!(
            payload_digest(&answer)?,
            "e1fe51f16a515c1b0ae093fd8c4178afdc6af05519cfa54f1de7e5a40fc84829"
        );
        Ok(())
    }
}
