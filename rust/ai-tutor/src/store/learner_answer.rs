//! Explicit question/answer evidence. Source text stays in events and turns.
use super::submission_receipts::conflict;
use super::*;
use anyhow::bail;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerIdentity {
    pub namespace: String,
    pub learner_id: String,
    pub session_id: String,
    pub activity_id: String,
    pub learner_epoch: i64,
    pub generation: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerSourceRef {
    pub event_id: String,
    pub event_version: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionIntent {
    pub identity: AnswerIdentity,
    pub text: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AnswerInput {
    Typed {},
    AsrConfirmed {
        transcript: String,
    },
    // The v2 adapter resolves this source after checking its strict public intent.
    #[serde(skip)]
    ReviewedText {},
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AnswerRevision {
    Initial {},
    KnowledgeRevision { previous: AnswerSourceRef },
    TranscriptCorrection { previous: AnswerSourceRef },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HintReceiptRef {
    pub turn_id: String,
    pub generation: i64,
    pub sequence: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerIntent {
    pub identity: AnswerIdentity,
    pub request_id: String,
    pub question: AnswerSourceRef,
    pub text: String,
    pub input: AnswerInput,
    pub revision: AnswerRevision,
    pub hint: Option<HintReceiptRef>,
}

pub(super) fn valid_words(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= limit
}

fn is_registered_question(source: &Value) -> bool {
    source["event_kind"] == "teacher_setting"
        && source["content"]["education_prompt"] == "question_v1"
}

impl Store {
    pub(crate) fn is_explicit_question_or_answer(source: &Value) -> bool {
        is_registered_question(source) || source["content"]["answer_record_version"] == 1
    }

    pub(super) fn migrate_learner_answers(&self) -> Result<()> {
        self.db.execute_batch("
            CREATE TABLE IF NOT EXISTS learner_answer_questions(
                event_id TEXT PRIMARY KEY, event_version INTEGER NOT NULL,
                namespace TEXT NOT NULL, learner_id TEXT NOT NULL, session_id TEXT NOT NULL,
                activity_id TEXT NOT NULL, learner_epoch INTEGER NOT NULL, generation INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS learner_question_session ON learner_answer_questions(learner_id,session_id);
            CREATE TABLE IF NOT EXISTS learner_answer_records(
                answer_event_id TEXT PRIMARY KEY, answer_version INTEGER NOT NULL,
                namespace TEXT NOT NULL, learner_id TEXT NOT NULL, session_id TEXT NOT NULL,
                activity_id TEXT NOT NULL, learner_epoch INTEGER NOT NULL, generation INTEGER NOT NULL,
                turn_id TEXT NOT NULL UNIQUE, request_id TEXT NOT NULL,
                question_event_id TEXT NOT NULL, question_version INTEGER NOT NULL,
                revision_kind TEXT NOT NULL, previous_event_id TEXT, previous_version INTEGER,
                hint_turn_id TEXT, hint_generation INTEGER, hint_sequence INTEGER, hint_digest TEXT,
                UNIQUE(namespace,learner_id,request_id)
            );
            CREATE INDEX IF NOT EXISTS learner_answer_question ON learner_answer_records(question_event_id);
            CREATE INDEX IF NOT EXISTS learner_answer_previous ON learner_answer_records(previous_event_id);
            CREATE INDEX IF NOT EXISTS learner_answer_hint ON learner_answer_records(hint_turn_id);
            CREATE VIEW IF NOT EXISTS learner_answer_citations AS
                SELECT event_id AS source_id,event_id AS question_event_id,learner_id,session_id FROM learner_answer_questions
                UNION ALL SELECT answer_event_id,question_event_id,learner_id,session_id FROM learner_answer_records;
            CREATE TABLE IF NOT EXISTS learner_answer_shown_turns(
                turn_id TEXT NOT NULL, sequence INTEGER NOT NULL, question_event_id TEXT NOT NULL,
                preceding_answer_id TEXT, PRIMARY KEY(turn_id,sequence,question_event_id)
            );
            CREATE TRIGGER IF NOT EXISTS learner_answer_shown AFTER UPDATE OF status ON turns
            WHEN NEW.role='assistant' AND NEW.status='shown' AND OLD.status!='shown'
              AND NOT EXISTS(SELECT 1 FROM tutor_streams ts WHERE ts.turn_id=NEW.turn_id)
              AND json_valid(NEW.evidence) BEGIN
                INSERT OR IGNORE INTO learner_answer_shown_turns
                    SELECT NEW.turn_id,-1,c.question_event_id,(SELECT a.answer_event_id FROM learner_answer_records a
                        WHERE a.question_event_id=c.question_event_id ORDER BY a.rowid DESC LIMIT 1)
                    FROM learner_answer_citations c JOIN json_each(NEW.evidence) ref ON ref.value=c.source_id
                    WHERE c.session_id=NEW.session_id AND c.learner_id=NEW.learner_id;
            END;
            CREATE TRIGGER IF NOT EXISTS learner_answer_segment_shown AFTER UPDATE OF shown ON tutor_segments
            WHEN NEW.shown=1 AND OLD.shown=0 AND json_valid(NEW.evidence) BEGIN
                INSERT OR IGNORE INTO learner_answer_shown_turns
                    SELECT st.turn_id,NEW.sequence,c.question_event_id,(SELECT a.answer_event_id FROM learner_answer_records a
                        WHERE a.question_event_id=c.question_event_id ORDER BY a.rowid DESC LIMIT 1)
                    FROM tutor_streams st JOIN learner_answer_citations c ON c.learner_id=st.learner_id AND c.session_id=st.session_id
                    JOIN json_each(NEW.evidence) ref ON ref.value=c.source_id WHERE st.request_id=NEW.request_id;
            END;
            CREATE TRIGGER IF NOT EXISTS learner_answer_segment_changed
            AFTER UPDATE OF request_id,sequence,text,evidence,shown ON tutor_segments
            WHEN NEW.request_id IS NOT OLD.request_id OR NEW.sequence IS NOT OLD.sequence
              OR NEW.text IS NOT OLD.text OR NEW.evidence IS NOT OLD.evidence OR NEW.shown=0 BEGIN
                DELETE FROM learner_answer_shown_turns WHERE sequence=OLD.sequence
                  AND turn_id=(SELECT turn_id FROM tutor_streams WHERE request_id=OLD.request_id);
            END;
            CREATE TRIGGER IF NOT EXISTS learner_answer_segment_deleted AFTER DELETE ON tutor_segments BEGIN
                DELETE FROM learner_answer_shown_turns WHERE sequence=OLD.sequence
                  AND turn_id=(SELECT turn_id FROM tutor_streams WHERE request_id=OLD.request_id);
            END;
            CREATE TRIGGER IF NOT EXISTS learner_answer_shown_changed
            AFTER UPDATE OF learner_id,session_id,generation,role,content,evidence ON turns
            WHEN NEW.learner_id IS NOT OLD.learner_id OR NEW.session_id IS NOT OLD.session_id
              OR NEW.generation IS NOT OLD.generation OR NEW.role IS NOT OLD.role
              OR NEW.content IS NOT OLD.content OR NEW.evidence IS NOT OLD.evidence
            BEGIN DELETE FROM learner_answer_shown_turns WHERE turn_id=OLD.turn_id AND sequence=-1; END;
            CREATE TRIGGER IF NOT EXISTS learner_answer_turn_deleted AFTER DELETE ON turns BEGIN
                DELETE FROM learner_answer_shown_turns WHERE turn_id=OLD.turn_id;
            END;
            CREATE TRIGGER IF NOT EXISTS learner_answer_event_deleted AFTER DELETE ON events BEGIN
                DELETE FROM learner_answer_records WHERE answer_event_id=OLD.event_id;
                DELETE FROM learner_answer_questions WHERE event_id=OLD.event_id;
                DELETE FROM learner_answer_shown_turns WHERE question_event_id=OLD.event_id OR preceding_answer_id=OLD.event_id;
            END;
            CREATE TRIGGER IF NOT EXISTS learner_answer_session_deleted AFTER DELETE ON sessions BEGIN
                DELETE FROM learner_answer_records WHERE session_id=OLD.session_id;
                DELETE FROM learner_answer_questions WHERE session_id=OLD.session_id;
                DELETE FROM learner_answer_shown_turns WHERE turn_id IN
                    (SELECT turn_id FROM turns WHERE session_id=OLD.session_id);
            END;
            CREATE TRIGGER IF NOT EXISTS learner_answer_learner_deleted AFTER DELETE ON learners BEGIN
                DELETE FROM learner_answer_records WHERE learner_id=OLD.learner_id;
                DELETE FROM learner_answer_questions WHERE learner_id=OLD.learner_id;
                DELETE FROM learner_answer_shown_turns WHERE turn_id IN
                    (SELECT turn_id FROM turns WHERE learner_id=OLD.learner_id);
            END;")?;
        for table in ["learner_answer_questions", "learner_answer_records"] {
            let wrong: bool = self.db.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE namespace!=?)"),
                [&self.namespace],
                |r| r.get(0),
            )?;
            ensure!(!wrong, "作答记录的数据空间不匹配");
        }
        Ok(())
    }

    pub(super) fn check_answer_identity(&self, id: &AnswerIdentity) -> Result<()> {
        ensure!(
            id.namespace == self.namespace && id.generation >= 0 && id.learner_epoch >= 0,
            conflict("submission_scope_unavailable")
        );
        let live: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions s JOIN learners l ON s.learner_id=l.learner_id
                WHERE s.session_id=?1 AND s.learner_id=?2 AND s.activity_id=?3 AND s.generation=?4
                  AND l.epoch=?5 AND s.status!='finished' AND s.rowid=(SELECT MAX(rowid)
                        FROM sessions WHERE learner_id=?2 AND status!='finished'))",
            params![
                id.session_id,
                id.learner_id,
                id.activity_id,
                id.generation,
                id.learner_epoch
            ],
            |r| r.get(0),
        )?;
        ensure!(live, conflict("submission_generation_changed"));
        Ok(())
    }

    /// Registers a question explicitly authored/confirmed by the operator.
    /// Registration alone is not a display receipt.
    pub fn record_learning_question(&self, intent: &QuestionIntent) -> Result<Value> {
        let id = &intent.identity;
        ensure!(valid_words(&intent.text, 4000), "题目为空或过长");
        self.tx(|| {
            self.check_answer_identity(id)?;
            let event = self.record_education_event(&id.learner_id,&id.session_id,"operator_confirmed",
                "teacher_setting",&json!({"text":intent.text,"education_prompt":"question_v1"}))?;
            self.db.execute("INSERT INTO learner_answer_questions VALUES(?,?,?,?,?,?,?,?)",
                params![s(&event,"event_id"),event["event_version"].as_i64(),id.namespace,id.learner_id,
                    id.session_id,id.activity_id,id.learner_epoch,id.generation])?;
            self.register_question_lifecycle(id, s(&event,"event_id"), event["event_version"].as_i64().ok_or_else(||anyhow!("题目来源版本无效"))?)?;
            Ok(json!({"event_id":event["event_id"],"event_version":event["event_version"],"text":intent.text}))
        })
    }

    pub(super) fn live_answer_question(
        &self,
        lid: &str,
        sid: &str,
        question: &AnswerSourceRef,
    ) -> Result<Value> {
        let source=self.one(
            "SELECT e.content,e.event_id,m.version AS event_version,s.activity_id
             FROM learner_answer_questions q
             JOIN sessions s ON s.session_id=q.session_id AND s.learner_id=q.learner_id AND s.activity_id=q.activity_id
             JOIN events e ON e.event_id=q.event_id AND e.session_id=s.session_id AND e.learner_id=s.learner_id
             JOIN education_event_meta m ON m.event_id=e.event_id AND m.namespace=q.namespace
                 AND m.session_id=e.session_id AND m.learner_id=e.learner_id AND m.version=q.event_version
             WHERE q.learner_id=? AND q.session_id=? AND q.namespace=? AND q.event_id=? AND q.event_version=?
                 AND m.status='active' AND m.kind='teacher_setting' AND e.source_type=?
                 AND (q.namespace='simulator' OR COALESCE(json_extract(e.content,'$.synthetic_fixture'),0)!=1)",
             params![lid,sid,self.namespace,question.event_id,question.event_version,
                 if self.namespace=="simulator" {"simulated"} else {"operator_confirmed"}])?
             .ok_or_else(||anyhow!("题目来源、版本或活动已失效"))?;
        let content: Value = serde_json::from_str(s(&source, "content"))?;
        ensure!(
            content["education_prompt"] == "question_v1",
            "题目没有明确来源"
        );
        Ok(
            json!({"event_id":source["event_id"],"event_version":source["event_version"],"text":content["text"],"activity_id":source["activity_id"]}),
        )
    }

    // A later speech-only status is insufficient for a whole-turn text receipt.
    // A streamed hint names precisely one shown segment, never its hidden tail.
    pub(super) fn answer_hint(
        &self,
        lid: &str,
        sid: &str,
        hint: &HintReceiptRef,
        question: &str,
        previous: Option<&str>,
    ) -> Result<Value> {
        let turn = self
            .one(
                "SELECT t.generation,t.content,t.evidence,
                EXISTS(SELECT 1 FROM tutor_streams ts WHERE ts.turn_id=t.turn_id) AS streamed
             FROM turns t JOIN learner_answer_shown_turns r ON r.turn_id=t.turn_id AND r.sequence=?1
             WHERE t.learner_id=?2 AND t.session_id=?3 AND t.turn_id=?4 AND t.role='assistant'
               AND r.question_event_id=?5 AND r.preceding_answer_id IS ?6",
                params![
                    hint.sequence.unwrap_or(-1),
                    lid,
                    sid,
                    hint.turn_id,
                    question,
                    previous
                ],
            )?
            .ok_or_else(|| anyhow!("提示回复没有本活动的文字显示回执"))?;
        ensure!(
            turn["generation"] == hint.generation,
            "提示回复的代次或先后关系不符"
        );
        let body = match hint.sequence {
            None => {
                ensure!(turn["streamed"] == 0, "整段提示缺少文字显示回执");
                turn
            }
            Some(seq) => {
                ensure!(seq >= 0 && turn["streamed"] == 1, "提示分段无效");
                self.one(
                    "SELECT seg.text AS content,seg.evidence FROM tutor_streams st
                    JOIN tutor_segments seg ON seg.request_id=st.request_id
                    WHERE st.turn_id=? AND st.learner_id=? AND st.session_id=? AND st.generation=?
                      AND seg.sequence=? AND st.shown_through>=seg.sequence AND seg.shown=1",
                    params![hint.turn_id, lid, sid, hint.generation, seq],
                )?
                .ok_or_else(|| anyhow!("提示分段缺少文字显示回执"))?
            }
        };
        let cites: Vec<String> = serde_json::from_str(s(&body, "evidence"))?;
        ensure!(
            cites
                .iter()
                .any(|id| id == question || previous == Some(id)),
            "提示没有引用这道题或前次作答"
        );
        let text = s(&body, "content");
        ensure!(!text.trim().is_empty(), "已交付提示为空");
        Ok(
            json!({"turn_id":hint.turn_id,"generation":hint.generation,"sequence":hint.sequence,
            "text":text,"delivery":"shown","digest":format!("{:x}",Sha256::digest(text.as_bytes()))}),
        )
    }

    /// This is a dedicated answer entry. An ordinary tutor turn remains a learner_statement.
    pub fn record_learner_answer(&self, intent: &AnswerIntent) -> Result<Value> {
        let id = &intent.identity;
        ensure!(valid_words(&intent.text, 4000), "作答为空或过长");
        ensure!(
            !intent.request_id.is_empty()
                && intent.request_id.len() <= 96
                && intent
                    .request_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)),
            "作答请求编号无效"
        );
        self.tx(|| {
            self.check_answer_identity(id)?;
            self.require_open_question(id,&intent.question)?;
            self.live_answer_question(&id.learner_id,&id.session_id,&intent.question)?;
            let already:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM turns WHERE request_id=? AND role='user')",
                [&intent.request_id], |r| r.get(0))?;
            ensure!(!already,"该请求已保存，请核对已有作答");
            let latest=self.one("SELECT answer_event_id,answer_version FROM learner_answer_records
                WHERE namespace=? AND learner_id=? AND session_id=? AND question_event_id=? ORDER BY rowid DESC LIMIT 1",
                params![id.namespace,id.learner_id,id.session_id,intent.question.event_id])?;
            let (kind,prior) = match &intent.revision {
                AnswerRevision::Initial {} => ("initial",None),
                AnswerRevision::KnowledgeRevision {previous} => ("knowledge_revision",Some(previous)),
                AnswerRevision::TranscriptCorrection {previous} => ("transcript_correction",Some(previous)),
            };
            if let Some(previous)=prior {
                ensure!(latest.as_ref().is_some_and(|last|last["answer_event_id"]==previous.event_id && last["answer_version"]==previous.event_version),
                    "订正必须引用本题当前的前次作答和版本");
                let earlier=self.learner_answer_evidence(&id.learner_id,&id.session_id,&previous.event_id)?;
                if kind=="transcript_correction" {
                    ensure!(intent.hint.is_none() && (earlier["input_source"]=="asr_confirmed" || earlier["revision_kind"]=="transcript_correction"),
                        "转写更正必须关联已有语音作答，不能作为提示后的知识订正");
                }
            } else {
                ensure!(latest.is_none(),"本题已有作答，请明确订正关系");
            }
            let hint=intent.hint.as_ref().map(|hint| {
                ensure!(hint.generation<=id.generation,"提示回复代次晚于作答");
                self.answer_hint(&id.learner_id,&id.session_id,hint,&intent.question.event_id,
                    prior.map(|p|p.event_id.as_str()))
            }).transpose()?;
            let support=if hint.is_some() {"hinted"} else {"unknown"};
            let mut content=json!({"text":intent.text,"answer_record_version":1,"support_level":support});
            match &intent.input {
                AnswerInput::Typed {} => content["input_source"]=json!("typed"),
                AnswerInput::ReviewedText {} => content["input_source"]=json!("reviewed_text"),
                AnswerInput::AsrConfirmed {transcript} =>{
                    ensure!(valid_words(transcript,4000),"转写原文为空或过长");
                    content["input_source"]=json!("asr_confirmed");
                    content["asr_transcript"]=json!(transcript);
                    content["asr_edit"]=json!(if transcript == &intent.text {"unchanged"} else {"corrected"});
                }
            }
            let event=self.record_education_event(&id.learner_id,&id.session_id,"learner_report","learner_answer",&content)?;
            let eid=s(&event,"event_id").to_owned();
            let tid=self.add_turn(&id.session_id,&intent.request_id,id.generation,"user",&intent.text,"shown",std::slice::from_ref(&eid))?;
            self.db.execute("INSERT INTO learner_answer_records VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",params![
                eid,event["event_version"].as_i64(),id.namespace,id.learner_id,id.session_id,id.activity_id,id.learner_epoch,id.generation,
                tid,intent.request_id,intent.question.event_id,intent.question.event_version,kind,prior.map(|p|&p.event_id),prior.map(|p|p.event_version),
                intent.hint.as_ref().map(|h|&h.turn_id),intent.hint.as_ref().map(|h|h.generation),intent.hint.as_ref().and_then(|h|h.sequence),
                hint.as_ref().map(|h|s(h,"digest"))])?;
            self.learner_answer_evidence(&id.learner_id,&id.session_id,&eid)
        })
    }

    fn answer_record(&self, lid: &str, sid: &str, eid: &str) -> Result<Value> {
        self.one("SELECT a.*,e.content,old_turn.rowid AS previous_turn_order,t.rowid AS turn_order
            FROM learner_answer_records a
            JOIN sessions s ON s.learner_id=a.learner_id AND s.session_id=a.session_id AND s.activity_id=a.activity_id
            JOIN events e ON e.event_id=a.answer_event_id AND e.learner_id=a.learner_id AND e.session_id=a.session_id
            JOIN education_event_meta m ON m.event_id=e.event_id AND m.session_id=e.session_id AND m.learner_id=e.learner_id
                AND m.namespace=a.namespace AND m.version=a.answer_version AND m.status='active' AND m.kind='learner_answer'
            JOIN turns t ON t.turn_id=a.turn_id AND t.learner_id=a.learner_id AND t.session_id=a.session_id
                AND t.generation=a.generation AND t.request_id=a.request_id AND t.role='user'
                AND t.content=json_extract(e.content,'$.text') AND t.evidence=json_array(e.event_id)
            LEFT JOIN learner_answer_records old ON old.answer_event_id=a.previous_event_id AND old.answer_version=a.previous_version
                AND old.namespace=a.namespace AND old.learner_id=a.learner_id AND old.session_id=a.session_id
                AND old.question_event_id=a.question_event_id AND old.question_version=a.question_version
            LEFT JOIN turns old_turn ON old_turn.turn_id=old.turn_id
            WHERE a.namespace=? AND a.learner_id=? AND a.session_id=? AND a.answer_event_id=? AND e.source_type=?
                AND (a.namespace='simulator' OR COALESCE(json_extract(e.content,'$.synthetic_fixture'),0)!=1)",
            params![self.namespace,lid,sid,eid,if self.namespace=="simulator" {"simulated"} else {"learner_report"}])?
            .ok_or_else(||anyhow!("作答原文、来源版本或引用回合已失效"))
    }

    /// Parent-compatible, live facts. Historic answers do not require the session to remain open.
    pub fn learner_answer_evidence(&self, lid: &str, sid: &str, event_id: &str) -> Result<Value> {
        self.tx(|| {
            let first=self.answer_record(lid,sid,event_id)?;
            let reference=AnswerSourceRef{event_id:s(&first,"question_event_id").into(),
                event_version:first["question_version"].as_i64().unwrap()};
            let question=self.live_answer_question(lid,sid,&reference)?;
            let mut current=first;
            let mut seen=HashSet::new();
            let mut result=Value::Null;
            loop {
                let eid=s(&current,"answer_event_id");
                ensure!(seen.insert(eid.to_owned()),"作答订正关系存在循环");
                let content:Value=serde_json::from_str(s(&current,"content"))?;
                ensure!(content["answer_record_version"]==1,"作答来源协议无效");
                let prev=current["previous_event_id"].as_str();
                let old_order=current["previous_turn_order"].as_i64();
                ensure!(prev.is_some()==old_order.is_some() && old_order.is_none_or(|p|p<current["turn_order"].as_i64().unwrap()),
                    "前次作答或订正先后关系已失效");
                let hint=if let Some(tid)=current["hint_turn_id"].as_str() {
                    let hint=HintReceiptRef{turn_id:tid.into(),generation:current["hint_generation"].as_i64().ok_or_else(||anyhow!("提示缺少代次"))?,
                        sequence:current["hint_sequence"].as_i64()};
                    let mut fact=self.answer_hint(lid,sid,&hint,&reference.event_id,prev)?;
                    ensure!(fact["digest"]==current["hint_digest"],"显示过的提示文字已变化");
                    fact.as_object_mut().unwrap().remove("digest");
                    Some(fact)
                } else {None};
                let support=if hint.is_some() {"hinted"} else {"unknown"};
                ensure!(content["support_level"]==support,"作答帮助条件与显示回执不符");
                if result.is_null() {
                    result=json!({"schema_version":1,"event_id":eid,"event_version":current["answer_version"],
                        "turn_id":current["turn_id"],"namespace":self.namespace,"learner_id":lid,"session_id":sid,
                        "activity_id":current["activity_id"],"learner_epoch":current["learner_epoch"],"generation":current["generation"],
                        "question":question,"answer_text":content["text"],"input_source":content["input_source"],
                        "revision_kind":current["revision_kind"],"previous_answer":prev.map(|id|json!({"event_id":id,"event_version":current["previous_version"]})),
                        "hint":hint,"support_level":support,"assessment":"ungraded"});
                    if let Some(edit) = content.get("asr_edit") {
                        result["asr_edit"] = edit.clone();
                    }
                } else if seen.len()==2 {
                    result["previous_answer"]["text"]=content["text"].clone();
                }
                let Some(previous)=prev else {break};
                let next=self.answer_record(lid,sid,previous)?;
                ensure!(next["answer_version"]==current["previous_version"] && next["question_event_id"]==reference.event_id
                    && next["question_version"]==reference.event_version,"前次作答的来源或题目已变化");
                current=next;
            }
            Ok(result)
        })
    }

    /// Read the latest operator-registered question for the specified activity.
    /// Hint options come only from persisted display transitions and are rechecked on write.
    pub fn current_learning_question(&self, identity: &AnswerIdentity) -> Result<Value> {
        self.tx(|| {
            let lid = &identity.learner_id;
            let sid = &identity.session_id;
            self.check_question_read_scope(identity)?;
            let question = self.open_question_ref(identity)?;
            let Some(question) = question else {
                return Ok(json!({"schema_version":1,"identity":identity,"question":null,"attempts":[],
                    "hints":[],"latest_request_id":null,"has_older":false,"unavailable_attempts":0,"can_answer":false}));
            };
            let source = question;
            let mut history = self.learner_answer_history(lid,sid,&source)?;
            let latest = self.one("SELECT a.answer_event_id,COALESCE(r.client_submission_id,a.request_id) AS request_id
                FROM learner_answer_records a LEFT JOIN submission_receipts_v2 r ON r.event_id=a.answer_event_id
                WHERE a.namespace=? AND a.learner_id=? AND a.session_id=? AND a.question_event_id=?
                ORDER BY a.rowid DESC LIMIT 1",
                params![self.namespace,lid,sid,source.event_id])?;
            let previous = latest.as_ref().and_then(|r| r["answer_event_id"].as_str());
            let last_visible = history["attempts"].as_array().and_then(|a| a.last()).and_then(|a| a["event_id"].as_str());
            let can_answer = previous == last_visible && self.check_answer_identity(identity).is_ok();
            let mut hints = Vec::new();
            if can_answer {
                let shown = self.rows(
                    "SELECT t.turn_id,t.generation,CASE WHEN r.sequence<0 THEN NULL ELSE r.sequence END AS sequence
                     FROM learner_answer_shown_turns r JOIN turns t ON t.turn_id=r.turn_id AND t.role='assistant'
                     WHERE t.learner_id=? AND t.session_id=? AND r.question_event_id=? AND r.preceding_answer_id IS ?
                     ORDER BY t.rowid DESC,r.sequence DESC LIMIT 12",params![lid,sid,source.event_id,previous])?;
                for row in shown {
                    let receipt: HintReceiptRef = serde_json::from_value(row)?;
                    if let Ok(hint) = self.answer_hint(lid,sid,&receipt,&source.event_id,previous) {
                        hints.push(json!({"receipt":receipt,"text":hint["text"]}));
                    }
                }
            }
            history["hints"] = json!(hints);
            history["identity"] = json!(identity);
            history["can_answer"] = json!(can_answer);
            history["latest_request_id"] = json!(latest.as_ref().and_then(|r|r["request_id"].as_str()));
            Ok(history)
        })
    }

    pub fn learner_answer_history(
        &self,
        lid: &str,
        sid: &str,
        question: &AnswerSourceRef,
    ) -> Result<Value> {
        self.tx(|| {
            let fact=self.live_answer_question(lid,sid,question)?;
            let mut rows=self.rows("SELECT answer_event_id FROM learner_answer_records WHERE namespace=? AND learner_id=?
                AND session_id=? AND question_event_id=? AND question_version=? ORDER BY rowid DESC LIMIT 33",
                params![self.namespace,lid,sid,question.event_id,question.event_version])?;
            let has_older=rows.len()>32;
            rows.truncate(32);
            let mut attempts=Vec::new();
            let mut unavailable=0;
            for row in rows.iter().rev() {
                match self.learner_answer_evidence(lid,sid,s(row,"answer_event_id")) {
                    Ok(attempt)=>attempts.push(attempt),
                    Err(_) => unavailable += 1,
                }
            }
            Ok(json!({"schema_version":1,"question":fact,"attempts":attempts,"has_older":has_older,"unavailable_attempts":unavailable}))
        })
    }

    pub(super) fn original_answers_without_context(
        &self,
        identity: &AnswerIdentity,
        question: &AnswerSourceRef,
        detail: &Value,
    ) -> Result<Vec<Value>> {
        if detail["unavailable_attempts"] == 0 {
            return Ok(Vec::new());
        }
        let verified: HashSet<_> = detail["attempts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a["event_id"].as_str())
            .collect();
        let rows=self.rows(
            "SELECT answer_event_id FROM learner_answer_records WHERE namespace=? AND learner_id=? AND session_id=?
             AND activity_id=? AND question_event_id=? AND question_version=? ORDER BY rowid DESC LIMIT 32",
            params![identity.namespace,identity.learner_id,identity.session_id,identity.activity_id,question.event_id,question.event_version])?;
        let mut originals = Vec::new();
        for item in rows.iter().rev() {
            let eid = s(item, "answer_event_id");
            if verified.contains(eid) {
                continue;
            }
            if let Ok(row) = self.answer_record(&identity.learner_id, &identity.session_id, eid) {
                let content: Value = serde_json::from_str(s(&row, "content"))?;
                originals.push(json!({"event_id":eid,"event_version":row["answer_version"],"turn_id":row["turn_id"],
                    "answer_text":content["text"],"input_source":content["input_source"],"context_status":"unavailable",
                    "support_level":"unknown","assessment":"ungraded"}));
            }
        }
        Ok(originals)
    }

    /// A deterministic fact from the question, submitted answer and exact delivery record.
    /// The original source event remains independently available for longer verbatim quotations.
    pub fn learner_answer_candidate(&self, lid: &str, sid: &str, event_id: &str) -> Result<Value> {
        let fact = self.learner_answer_evidence(lid, sid, event_id)?;
        let question = s(&fact["question"], "text");
        let words = s(&fact, "answer_text");
        let previous = s(&fact["previous_answer"], "text");
        let core = match s(&fact, "revision_kind") {
            "initial" => format!("首次提交的答案原文是「{words}」"),
            "knowledge_revision" => format!("前次答案原文是「{previous}」，本次改答「{words}」"),
            "transcript_correction" => format!("将前次转写记录「{previous}」更正为「{words}」"),
            _ => bail!("作答关系无效"),
        };
        let support = if fact["hint"].is_object() {
            "本次作答前有提示文字显示回执。"
        } else {
            "本次作答的帮助程度未确定。"
        };
        let content = format!("题目「{question}」。{core}。{support}");
        ensure!(
            content.chars().count() <= 600 && words.chars().count() <= 800,
            "作答原文超过单条记忆上限，请查看来源记录"
        );
        Ok(
            json!({"kind":"concept_evidence","claim_type":"task_specific_response","scope":"current_activity",
            "content":content,"source_event_ids":[event_id],"source_event_versions":{(event_id):fact["event_version"]},
            "source_quotes":[{"event_id":event_id,"quote":words}],"support_level":fact["support_level"],
            "importance":{"goal_relevance":0,"continuity":0,"novel_change":0,"explicit_request":0}}),
        )
    }

    pub(super) fn validate_structured_answer_candidate(
        &self,
        candidate: &Value,
        sources: &[Value],
    ) -> Result<()> {
        // A registered prompt identifies the task. Its author never submitted a learner answer.
        // Canonical candidates cite the learner's submission and follow its verified question link.
        ensure!(
            !sources.iter().any(is_registered_question),
            "题目来源不能作为学习者表现或意图的证据，请引用实际作答"
        );
        let structured: Vec<_> = sources
            .iter()
            .filter(|s| s["content"]["answer_record_version"] == 1)
            .collect();
        if structured.is_empty() {
            return Ok(());
        }
        ensure!(
            structured.len() == 1 && sources.len() == 1,
            "多个作答来源请分别保存可核实原话"
        );
        let event = structured[0];
        let exact = self.learner_answer_candidate(
            s(event, "learner_id"),
            s(event, "session_id"),
            s(event, "event_id"),
        )?;
        ensure!(
            matches!(
                s(candidate, "kind"),
                "concept_evidence" | "reported_progress"
            ) && candidate["scope"] == exact["scope"]
                && candidate["content"] == exact["content"]
                && candidate["source_event_ids"] == exact["source_event_ids"]
                && candidate["source_event_versions"] == exact["source_event_versions"]
                && candidate
                    .get("support_level")
                    .is_none_or(|level| level == &exact["support_level"]),
            "作答候选待核对，请保留有来源的原答、订正及提示显示条件"
        );
        Ok(())
    }

    /// No call to memory_evidence: this is also used by memory_evidence itself.
    pub(super) fn structured_answer_sources_current(&self, sources: &[Value]) -> Result<bool> {
        Ok(sources
            .iter()
            .filter(|row| row["content"]["answer_record_version"] == 1)
            .all(|row| {
                self.learner_answer_evidence(
                    s(row, "learner_id"),
                    s(row, "session_id"),
                    s(row, "event_id"),
                )
                .is_ok()
            }))
    }

    /// Withdrawal affects the derivatives of these answers, not the unselected answer sources themselves.
    pub(super) fn answer_events_dependent_on_source(
        &self,
        lid: &str,
        source_id: &str,
        withdrawn_turn_ids: &[String],
    ) -> Result<Vec<String>> {
        let rows=self.forget_impact_rows("WITH RECURSIVE affected(id) AS (
                SELECT answer_event_id FROM learner_answer_records WHERE namespace=?1 AND learner_id=?2
                    AND (question_event_id=?3 OR previous_event_id=?3 OR hint_turn_id IN (SELECT value FROM json_each(?4)))
                UNION
                SELECT a.answer_event_id FROM learner_answer_records a JOIN affected p ON a.previous_event_id=p.id
                    WHERE a.namespace=?1 AND a.learner_id=?2)
            SELECT id FROM affected WHERE id!=?3 ORDER BY id", params![self.namespace,lid,source_id,json!(withdrawn_turn_ids).to_string()])?;
        Ok(rows.iter().map(|row| s(row, "id").to_owned()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kimi::tutor_segments::SegmentDecoder;

    #[test]
    fn only_the_exact_segment_displayed_after_the_previous_answer_can_support_a_revision()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("answer-segments.db"), "simulator")?;
        let user = store.create_learner("A", "zh", "guided")?;
        let lid = s(&user, "learner_id");
        let session = store.create_session_with_kind(lid, "curiosity")?;
        let sid = s(&session, "session_id");
        let generation = store.bump(sid, "generating")?;
        let identity = AnswerIdentity {
            namespace: "simulator".into(),
            learner_id: lid.into(),
            session_id: sid.into(),
            activity_id: s(&session, "activity_id").into(),
            learner_epoch: 0,
            generation,
        };
        let question = store.record_learning_question(&QuestionIntent {
            identity: identity.clone(),
            text: "这两个分数的和是多少？".into(),
        })?;
        let qid = s(&question, "event_id");
        let stream = "hint-stream";
        let tid = store.create_tutor_stream(sid, stream, generation, 0)?;
        let request = json!({"request_id":stream,"context":{"evidence":[{"event_id":qid}]}});
        let mut decoder = SegmentDecoder::new(&request, generation as u64)?;
        for (sequence, text) in ["先读一遍题。", "试试把分母化为六。"].iter().enumerate()
        {
            let line = format!(
                "{}\n",
                json!({"schema_version":"1.0","type":"segment","request_id":stream,
                "sequence":sequence,"text":text,"used_evidence_ids":[qid]})
            );
            let segments = decoder.push(line.as_bytes())?;
            assert_eq!(segments.len(), 1);
            store.append_tutor_segment(sid, stream, &segments[0])?;
        }
        store.ack_tutor_segment(sid, stream, generation, 0)?;
        let mut answer = AnswerIntent {
            identity,
            request_id: "answer-a".into(),
            question: AnswerSourceRef {
                event_id: qid.into(),
                event_version: 1,
            },
            text: "2/5".into(),
            input: AnswerInput::Typed {},
            revision: AnswerRevision::Initial {},
            hint: None,
        };
        let first = store.record_learner_answer(&answer)?;
        answer.request_id = "answer-b".into();
        answer.text = "5/6".into();
        answer.revision = AnswerRevision::KnowledgeRevision {
            previous: AnswerSourceRef {
                event_id: s(&first, "event_id").into(),
                event_version: 1,
            },
        };
        for sequence in [None, Some(0), Some(1)] {
            answer.hint = Some(HintReceiptRef {
                turn_id: tid.clone(),
                generation,
                sequence,
            });
            assert!(
                store.record_learner_answer(&answer).is_err(),
                "{sequence:?}"
            );
        }
        store.ack_tutor_segment(sid, stream, generation, 1)?;
        let revised = store.record_learner_answer(&answer)?;
        assert_eq!(revised["hint"]["text"], "试试把分母化为六。");
        assert_eq!(revised["hint"]["sequence"], 1);
        assert_eq!(revised["support_level"], "hinted");
        let rid = s(&revised, "event_id").to_owned();
        assert_eq!(
            store.answer_events_dependent_on_source(lid, s(&first, "event_id"), &[])?,
            vec![rid.clone()]
        );
        assert_eq!(
            store.answer_events_dependent_on_source(lid, "unrelated", &[tid])?,
            vec![rid]
        );
        assert_eq!(
            store
                .answer_events_dependent_on_source(lid, qid, &[])?
                .len(),
            2
        );
        Ok(())
    }
}
