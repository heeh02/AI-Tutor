//! Explicit question publication and closure. Every replacement has its own immutable source.
use super::submission_receipts::conflict;
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum QuestionOperationV2 {
    Publish {
        text: String,
    },
    Replace {
        question: AnswerSourceRef,
        text: String,
    },
    Close {
        question: AnswerSourceRef,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionLifecycleV2 {
    pub schema_version: u32,
    pub identity: AnswerIdentity,
    pub operation: QuestionOperationV2,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionHistoryV2 {
    pub schema_version: u32,
    pub identity: AnswerIdentity,
    pub before: Option<i64>,
    pub limit: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionDetailV2 {
    pub schema_version: u32,
    pub identity: AnswerIdentity,
    pub question: AnswerSourceRef,
}

impl Store {
    pub(super) fn migrate_question_lifecycle(&self) -> Result<()> {
        self.db.execute_batch("
            CREATE TABLE IF NOT EXISTS question_lifecycle_v2(
                history_id INTEGER PRIMARY KEY AUTOINCREMENT,
                event_id TEXT NOT NULL UNIQUE, event_version INTEGER NOT NULL CHECK(event_version>0),
                namespace TEXT NOT NULL, learner_id TEXT NOT NULL, session_id TEXT NOT NULL, activity_id TEXT NOT NULL,
                status TEXT NOT NULL CHECK(status IN ('open','replaced','closed')),
                replaced_by TEXT, terminal_generation INTEGER CHECK(terminal_generation>=0)
            );
            CREATE UNIQUE INDEX IF NOT EXISTS one_open_question_v2
                ON question_lifecycle_v2(namespace,learner_id,session_id,activity_id) WHERE status='open';
            CREATE INDEX IF NOT EXISTS question_history_v2
                ON question_lifecycle_v2(namespace,learner_id,session_id,activity_id,history_id);
            CREATE TRIGGER IF NOT EXISTS question_lifecycle_binding_v2 BEFORE INSERT ON question_lifecycle_v2
            WHEN NOT EXISTS(SELECT 1 FROM learner_answer_questions q
                JOIN sessions s ON s.session_id=q.session_id AND s.learner_id=q.learner_id AND s.activity_id=q.activity_id
                JOIN events e ON e.event_id=q.event_id AND e.learner_id=q.learner_id AND e.session_id=q.session_id
                JOIN education_event_meta m ON m.event_id=e.event_id AND m.namespace=q.namespace
                    AND m.learner_id=e.learner_id AND m.session_id=e.session_id AND m.version=q.event_version
                WHERE m.kind='teacher_setting'
                    AND e.source_type=CASE q.namespace WHEN 'simulator' THEN 'simulated' ELSE 'operator_confirmed' END
                    AND json_extract(e.content,'$.education_prompt')='question_v1'
                    AND q.event_id=NEW.event_id AND q.event_version=NEW.event_version AND q.namespace=NEW.namespace
                    AND q.learner_id=NEW.learner_id AND q.session_id=NEW.session_id AND q.activity_id=NEW.activity_id)
            BEGIN SELECT RAISE(ABORT,'question_source_unavailable'); END;
            CREATE TRIGGER IF NOT EXISTS question_lifecycle_source_removed_v2 AFTER DELETE ON learner_answer_questions
            BEGIN DELETE FROM question_lifecycle_v2 WHERE event_id=OLD.event_id; END;
            CREATE TRIGGER IF NOT EXISTS question_lifecycle_source_changed_v2 AFTER UPDATE OF status,version ON education_event_meta
            WHEN NEW.status!='active' OR NEW.version!=OLD.version
            BEGIN UPDATE question_lifecycle_v2 SET status='closed' WHERE event_id=OLD.event_id AND status='open'; END;
        ")?;
        // Only backfill once. Reopening the DB must never promote a predecessor after closure or erasure.
        let needs_backfill: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM learner_answer_questions q LEFT JOIN question_lifecycle_v2 p
             ON p.event_id=q.event_id WHERE p.event_id IS NULL)", [], |r| r.get(0))?;
        if needs_backfill {
            self.db.execute("
                WITH old AS (
                    SELECT q.*, q.rowid AS seq,m.status AS source_status,
                        max(CASE WHEN m.status='active' THEN q.rowid END) OVER
                            (PARTITION BY q.namespace,q.learner_id,q.session_id,q.activity_id) AS latest
                    FROM learner_answer_questions q JOIN education_event_meta m ON m.event_id=q.event_id
                    WHERE NOT EXISTS(SELECT 1 FROM question_lifecycle_v2 p WHERE p.event_id=q.event_id)
                )
                INSERT INTO question_lifecycle_v2(event_id,event_version,namespace,learner_id,session_id,activity_id,status)
                SELECT event_id,event_version,namespace,learner_id,session_id,activity_id,
                    CASE WHEN source_status!='active' THEN 'closed'
                         WHEN seq=latest AND NOT EXISTS(SELECT 1 FROM question_lifecycle_v2 p WHERE
                             p.namespace=old.namespace AND p.learner_id=old.learner_id AND
                             p.session_id=old.session_id AND p.activity_id=old.activity_id)
                         THEN 'open' ELSE 'replaced' END
                FROM old ORDER BY seq", [])?;
        }
        let invalid: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM learner_answer_questions q LEFT JOIN question_lifecycle_v2 p
             ON p.event_id=q.event_id AND p.event_version=q.event_version AND p.namespace=q.namespace
             AND p.learner_id=q.learner_id AND p.session_id=q.session_id AND p.activity_id=q.activity_id
             WHERE p.event_id IS NULL UNION ALL SELECT 1 FROM question_lifecycle_v2 p LEFT JOIN learner_answer_questions q
             ON q.event_id=p.event_id WHERE p.namespace!=? OR q.event_id IS NULL)",
            [&self.namespace], |r| r.get(0))?;
        ensure!(!invalid, "题目生命周期的来源归属不完整");
        Ok(())
    }

    pub(super) fn check_question_read_scope(&self, id: &AnswerIdentity) -> Result<()> {
        let valid: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions s JOIN learners l ON l.learner_id=s.learner_id
             WHERE s.session_id=? AND s.activity_id=? AND s.learner_id=? AND l.epoch=? AND s.generation=?)",
            params![id.session_id,id.activity_id,id.learner_id,id.learner_epoch,id.generation], |r| r.get(0))?;
        ensure!(
            id.namespace == self.namespace && valid,
            conflict("submission_scope_unavailable")
        );
        Ok(())
    }

    pub(super) fn register_question_lifecycle(
        &self,
        id: &AnswerIdentity,
        event_id: &str,
        version: i64,
    ) -> Result<()> {
        self.db.execute(
            "UPDATE question_lifecycle_v2 SET status='replaced',replaced_by=?,terminal_generation=?
             WHERE namespace=? AND learner_id=? AND session_id=? AND activity_id=? AND status='open'",
            params![event_id,id.generation,id.namespace,id.learner_id,id.session_id,id.activity_id])?;
        self.db.execute(
            "INSERT INTO question_lifecycle_v2(event_id,event_version,namespace,learner_id,session_id,activity_id,status)
             VALUES(?,?,?,?,?,?,'open')",
            params![event_id,version,id.namespace,id.learner_id,id.session_id,id.activity_id])?;
        Ok(())
    }

    pub(super) fn open_question_ref(&self, id: &AnswerIdentity) -> Result<Option<AnswerSourceRef>> {
        self.one(
            "SELECT p.event_id,p.event_version FROM question_lifecycle_v2 p
             JOIN events e ON e.event_id=p.event_id AND e.learner_id=p.learner_id AND e.session_id=p.session_id
             JOIN education_event_meta m ON m.event_id=p.event_id AND m.namespace=p.namespace AND m.learner_id=p.learner_id
                AND m.session_id=p.session_id AND m.version=p.event_version AND m.status='active'
             WHERE p.namespace=? AND p.learner_id=? AND p.session_id=? AND p.activity_id=? AND p.status='open'
                AND (p.namespace='simulator' OR COALESCE(json_extract(e.content,'$.synthetic_fixture'),0)!=1)",
            params![id.namespace,id.learner_id,id.session_id,id.activity_id])?
            .map(serde_json::from_value).transpose().map_err(Into::into)
    }

    pub(super) fn require_open_question(
        &self,
        id: &AnswerIdentity,
        question: &AnswerSourceRef,
    ) -> Result<()> {
        let current = self.open_question_ref(id)?;
        ensure!(
            current
                .is_some_and(|q| q.event_id == question.event_id
                    && q.event_version == question.event_version),
            conflict("question_not_current")
        );
        Ok(())
    }

    pub fn apply_question_lifecycle(&self, intent: &QuestionLifecycleV2) -> Result<Value> {
        ensure!(intent.schema_version == 2, "unsupported_schema_version");
        self.tx(|| {
            let id=&intent.identity;
            self.check_answer_identity(id)?;
            let text=match &intent.operation {
                QuestionOperationV2::Publish{text} => {
                    ensure!(self.open_question_ref(id)?.is_none(),conflict("question_already_open"));
                    text
                }
                QuestionOperationV2::Replace{question,text} => {
                    self.require_open_question(id,question)?;
                    text
                }
                QuestionOperationV2::Close{question} => {
                    self.require_open_question(id,question)?;
                    let n=self.db.execute(
                        "UPDATE question_lifecycle_v2 SET status='closed',terminal_generation=?
                         WHERE event_id=? AND event_version=? AND status='open'",
                        params![id.generation,question.event_id,question.event_version])?;
                    ensure!(n==1,conflict("question_not_current"));
                    return Ok(json!({"schema_version":2,"identity":id,"status":"closed","question":question}));
                }
            };
            let question=self.record_learning_question(&QuestionIntent{identity:id.clone(),text:text.clone()})?;
            Ok(json!({"schema_version":2,"identity":id,"status":"open","question":question}))
        })
    }

    /// Keyset pages use an immutable, never-reused publication sequence within the selected activity.
    pub fn list_question_history(&self, request: &QuestionHistoryV2) -> Result<Value> {
        ensure!(request.schema_version == 2, "unsupported_schema_version");
        ensure!(
            (1..=32).contains(&request.limit) && request.before.is_none_or(|n| n > 0),
            "invalid_question_page"
        );
        self.tx(|| {
            let id=&request.identity;
            self.check_question_read_scope(id)?;
            let mut rows=self.rows(
                "SELECT p.history_id,p.event_id,p.event_version,p.status,p.replaced_by,p.terminal_generation,
                        q.generation AS published_generation,json_extract(e.content,'$.text') AS text
                 FROM question_lifecycle_v2 p JOIN learner_answer_questions q ON q.event_id=p.event_id
                    AND q.event_version=p.event_version AND q.session_id=p.session_id AND q.learner_id=p.learner_id
                    AND q.namespace=p.namespace AND q.activity_id=p.activity_id
                 JOIN events e ON e.event_id=p.event_id AND e.session_id=p.session_id AND e.learner_id=p.learner_id
                 JOIN education_event_meta m ON m.event_id=e.event_id AND m.namespace=p.namespace AND m.learner_id=p.learner_id
                    AND m.session_id=p.session_id AND m.version=p.event_version AND m.status='active'
                 WHERE p.namespace=?1 AND p.learner_id=?2 AND p.session_id=?3 AND p.activity_id=?4
                    AND p.history_id<coalesce(?5,9223372036854775807) AND m.kind='teacher_setting'
                    AND e.source_type=CASE p.namespace WHEN 'simulator' THEN 'simulated' ELSE 'operator_confirmed' END
                    AND json_extract(e.content,'$.education_prompt')='question_v1'
                    AND (p.namespace='simulator' OR COALESCE(json_extract(e.content,'$.synthetic_fixture'),0)!=1)
                 ORDER BY p.history_id DESC LIMIT ?6",
                params![id.namespace,id.learner_id,id.session_id,id.activity_id,request.before,request.limit+1])?;
            let has_older=rows.len()>request.limit as usize;
            rows.truncate(request.limit as usize);
            let next_before=if has_older { rows.last().and_then(|r|r["history_id"].as_i64()) } else {None};
            Ok(json!({"schema_version":2,"identity":id,"questions":rows,"next_before":next_before}))
        })
    }

    pub fn learning_question_detail(&self, request: &QuestionDetailV2) -> Result<Value> {
        ensure!(request.schema_version == 2, "unsupported_schema_version");
        self.tx(|| {
            let id=&request.identity;
            self.check_question_read_scope(id)?;
            let p=self.one(
                "SELECT status,replaced_by,terminal_generation FROM question_lifecycle_v2
                 WHERE namespace=? AND learner_id=? AND session_id=? AND activity_id=? AND event_id=? AND event_version=?",
                params![id.namespace,id.learner_id,id.session_id,id.activity_id,request.question.event_id,request.question.event_version])?
                .ok_or_else(||conflict("question_unavailable"))?;
            let mut detail=if p["status"]=="open" {
                self.current_learning_question(id)?
            } else {
                self.learner_answer_history(&id.learner_id,&id.session_id,&request.question)?
            };
            ensure!(detail["question"]["event_id"]==request.question.event_id
                && detail["question"]["event_version"]==request.question.event_version,conflict("question_unavailable"));
            detail["schema_version"]=json!(2);
            detail["identity"]=json!(id);
            detail["lifecycle"]=p;
            if detail.get("can_answer").is_none() {
                detail["can_answer"]=json!(false);
                detail["hints"]=json!([]);
            }
            // A removed hint can invalidate the interpretation of a surviving exact answer.
            // Present only its independently live original, never the withdrawn explanation.
            detail["originals_without_context"]=json!(self.original_answers_without_context(id,&request.question,&detail)?);
            Ok(detail)
        })
    }
}
