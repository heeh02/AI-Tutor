//! Versioned learning evidence derived from the active Core scene and C1 registries.
use super::*;
use crate::companion::{MotionExecutionKernel, SCENE_TASK_VERSION, SceneOwner, SceneRuntime};
use anyhow::Context;
use sha2::{Digest, Sha256};
use std::time::Instant;

const KIND: &str = "companion_demonstration";
const REAL_SOURCE: &str = "core_scene_execution";
// companion_scene_task_v1 bounds the complete accepted task prefix at 64 steps.
const MAX_STEPS: usize = 64;
const REPORT_LINK_LIMIT: usize = 16;

fn learning_identity(owner: &SceneOwner) -> Result<AnswerIdentity> {
    let mut id = owner.identity.as_value();
    id["activity_id"] = json!(owner.activity_id);
    Ok(serde_json::from_value(id)?)
}

fn current_task(
    scenes: &mut SceneRuntime,
    c1: &mut MotionExecutionKernel,
    owner: &SceneOwner,
    task_id: &str,
    at: Instant,
) -> Result<Value> {
    ensure!(
        scenes.current_owner() == Some(owner),
        "demonstration_owner_changed"
    );
    c1.registered_rig(&owner.identity, &owner.renderer)?;
    let task = scenes.status(owner, task_id, c1, at)?;
    ensure!(
        scenes.current_owner() == Some(owner)
            && task["protocol_version"] == SCENE_TASK_VERSION
            && task["identity"] == owner.identity.as_value()
            && task["scope"]["activity_id"] == owner.activity_id
            && task["backend"] == json!(owner.backend)
            && task["renderer"] == json!(owner.renderer)
            && task["task_id"] == task_id
            && task["virtual_only"] == true
            && task["actuator_execution"] == false,
        "demonstration_owner_changed"
    );
    Ok(task)
}

/// There is deliberately no wire constructor. This local value can only be issued
/// while Core holds the first actual step for this exact task, goal and owner.
#[derive(Debug)]
pub struct SceneQuestionBinding {
    owner: SceneOwner,
    task_id: String,
    first_step_id: String,
    entity_id: String,
    question: AnswerSourceRef,
}

struct AcceptedDemonstration {
    event_id: String,
    identity: AnswerIdentity,
    content: Value,
}

impl AcceptedDemonstration {
    fn read(
        scenes: &mut SceneRuntime,
        c1: &mut MotionExecutionKernel,
        owner: &SceneOwner,
        task_id: &str,
        at: Instant,
    ) -> Result<Option<Self>> {
        let task = current_task(scenes, c1, owner, task_id, at)?;
        if task["status"] != "completed" {
            return Ok(None);
        }
        let prefix = task["completed_prefix"]
            .as_array()
            .context("demonstration_proof_unavailable")?;
        let Some(last) = prefix.last() else {
            // Claim can complete an already-satisfied pose without issuing any motion.
            return Ok(None);
        };
        let effects = &task["verified_effects"];
        if ["observation_seq", "tick", "layout_revision"]
            .iter()
            .any(|k| last[k] != effects[k])
        {
            // A later claim can observe an already-satisfied goal after a replan. The
            // earlier executed substep did not establish these final postconditions.
            return Ok(None);
        }
        let goal = crate::companion::SceneGoal::from_wire(&task["goal"])?;
        ensure!(
            prefix.len() <= MAX_STEPS
                && task["reason"].is_null()
                && task["step"].is_null()
                && task["unconfirmed_step"].is_null()
                && task["verified_interruption"].is_null()
                && effects["source"] == "accepted_scene_observation"
                && effects["arrived"] == true
                && effects["facing"] == true
                && goal.wave == (last["kind"] == "wave"),
            "demonstration_postconditions_unavailable"
        );
        let mut seen = HashSet::new();
        let mut prior_seq = 0;
        let mut steps = Vec::with_capacity(prefix.len());
        for item in prefix {
            let step_id = item["step_id"].as_str().context("demonstration_step_id")?;
            let seq = item["observation_seq"]
                .as_u64()
                .context("demonstration_observation_version")?;
            let tick = item["tick"]
                .as_u64()
                .context("demonstration_observation_version")?;
            let layout = item["layout_revision"]
                .as_u64()
                .context("demonstration_observation_version")?;
            ensure!(
                !step_id.is_empty() && seen.insert(step_id) && seq > prior_seq,
                "demonstration_step_order"
            );
            prior_seq = seq;
            let mut step = json!({"step_id":step_id,"kind":item["kind"],"source":item["source"],
                "observation_seq":seq,"tick":tick,"layout_revision":layout});
            let entity = item["target_entity_id"].as_str().context("demonstration_step_target")?;
            let revision = item["target_revision"].as_u64().context("demonstration_target_revision")?;
            ensure!(entity == goal.target_entity_id, "demonstration_step_target");
            step["target_entity_id"] = json!(entity);
            step["target_revision"] = json!(revision);
            match (s(item, "kind"), s(item, "source")) {
                ("approach_entity" | "face_entity", "accepted_scene_observation") => {}
                ("wave", "c1_renderer_completed") => {
                    let execution = item["c1_execution_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .context("demonstration_wave_execution")?;
                    let receipt = item["c1_receipt_seq"]
                        .as_u64()
                        .filter(|seq| *seq >= 2)
                        .context("demonstration_wave_receipt")?;
                    step["c1_execution_id"] = json!(execution);
                    step["c1_receipt_seq"] = json!(receipt);
                }
                _ => anyhow::bail!("demonstration_step_source"),
            }
            steps.push(step);
        }
        let terminal_step = s(last, "step_id");
        let execution_key = json!([SCENE_TASK_VERSION, owner.as_value(), task_id, terminal_step]);
        let event_id = format!(
            "event_scene_{:x}",
            Sha256::digest(serde_json::to_vec(&execution_key)?)
        );
        let identity = learning_identity(owner)?;
        let content = json!({"demonstration_record_version":1,"contract_version":SCENE_TASK_VERSION,
            "subject":"virtual_companion","identity":identity,"renderer":owner.renderer,"backend":owner.backend,
            "task_id":task_id,"target_entity_id":goal.target_entity_id,"target_entity_revision":null,
            "snapshot_version":null,"max_distance":goal.max_distance,"yaw_tolerance_rad":goal.yaw_tolerance_rad,
            "terminal_step_id":terminal_step,"steps":steps,
            "postconditions":{"arrived":true,"facing":true,"wave":if goal.wave {"verified"}else{"not_requested"},
                "source":"accepted_scene_observation","observation_seq":effects["observation_seq"],
                "tick":effects["tick"],"layout_revision":effects["layout_revision"]},
            "termination":{"status":"completed","reason":"task_postconditions_satisfied","core_reason":task["reason"]}});
        Ok(Some(Self {
            event_id,
            identity,
            content,
        }))
    }
}

impl Store {
    /// Persist only the evidence graph. The education event and its ordinary metadata
    /// are the execution fact and replay barrier, including after selective withdrawal.
    pub(super) fn migrate_demonstrations(&self) -> Result<()> {
        self.db.execute_batch("
            CREATE INDEX IF NOT EXISTS scene_demonstration_event_cursor ON events(learner_id) WHERE event_id GLOB 'event_scene_*';
            CREATE TABLE IF NOT EXISTS scene_demonstration_links(
                event_id TEXT NOT NULL, event_version INTEGER NOT NULL CHECK(event_version>0),
                namespace TEXT NOT NULL, learner_id TEXT NOT NULL, session_id TEXT NOT NULL, activity_id TEXT NOT NULL,
                question_event_id TEXT NOT NULL, question_version INTEGER NOT NULL CHECK(question_version>0),
                hint_turn_id TEXT NOT NULL DEFAULT '', hint_generation INTEGER, hint_sequence INTEGER NOT NULL DEFAULT -1,
                hint_digest TEXT, preceding_answer_id TEXT, preceding_answer_version INTEGER,
                CHECK((hint_turn_id='' AND hint_generation IS NULL AND hint_sequence=-1 AND hint_digest IS NULL)
                   OR (hint_turn_id!='' AND hint_generation>=0 AND hint_sequence>=-1 AND length(hint_digest)=64)),
                CHECK((preceding_answer_id IS NULL)=(preceding_answer_version IS NULL)),
                PRIMARY KEY(event_id,question_event_id,hint_turn_id,hint_sequence));
            CREATE INDEX IF NOT EXISTS scene_demo_question ON scene_demonstration_links(question_event_id);
            CREATE INDEX IF NOT EXISTS scene_demo_hint ON scene_demonstration_links(hint_turn_id,hint_sequence);
            CREATE INDEX IF NOT EXISTS scene_demo_predecessor ON scene_demonstration_links(preceding_answer_id);
            CREATE TRIGGER IF NOT EXISTS scene_demo_source_removed AFTER DELETE ON events BEGIN
                DELETE FROM scene_demonstration_links WHERE OLD.event_id IN(event_id,question_event_id,preceding_answer_id);
            END;
            CREATE TRIGGER IF NOT EXISTS scene_demo_source_retired AFTER UPDATE OF version,status ON education_event_meta
            WHEN NEW.version!=OLD.version OR NEW.status!='active' BEGIN
                DELETE FROM scene_demonstration_links WHERE OLD.event_id IN(event_id,question_event_id,preceding_answer_id);
            END;
            CREATE TRIGGER IF NOT EXISTS scene_demo_hint_removed AFTER DELETE ON learner_answer_shown_turns BEGIN
                DELETE FROM scene_demonstration_links WHERE hint_turn_id=OLD.turn_id AND hint_sequence=OLD.sequence
                    AND question_event_id=OLD.question_event_id;
            END;
            CREATE TRIGGER IF NOT EXISTS scene_demo_turn_removed AFTER DELETE ON turns BEGIN
                DELETE FROM scene_demonstration_links WHERE hint_turn_id=OLD.turn_id;
            END;
            CREATE TRIGGER IF NOT EXISTS scene_demo_session_removed AFTER DELETE ON sessions BEGIN
                DELETE FROM scene_demonstration_links WHERE session_id=OLD.session_id;
            END;
            CREATE TRIGGER IF NOT EXISTS scene_demo_learner_removed AFTER DELETE ON learners BEGIN
                DELETE FROM scene_demonstration_links WHERE learner_id=OLD.learner_id;
            END;")?;
        let foreign: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM scene_demonstration_links WHERE namespace!=?)",
            [&self.namespace],
            |r| r.get(0),
        )?;
        ensure!(!foreign, "demonstration_namespace_mismatch");
        Ok(())
    }

    /// Caller keeps Workstation control and both execution locks until this returns.
    /// No externally supplied observation, status envelope or receipt is accepted here.
    pub fn project_scene_demonstration(
        &self,
        scenes: &mut SceneRuntime,
        c1: &mut MotionExecutionKernel,
        owner: &SceneOwner,
        task_id: &str,
        at: Instant,
    ) -> Result<Option<Value>> {
        let Some(proof) = AcceptedDemonstration::read(scenes, c1, owner, task_id, at)? else {
            return Ok(None);
        };
        self.tx(|| {
            let id = &proof.identity;
            self.check_answer_identity(id)?;
            let source = if self.namespace == "simulator" {"simulated"} else {REAL_SOURCE};
            let existing = self.one("SELECT m.kind,m.version,m.status,m.namespace,m.learner_id,m.session_id,e.source_type,e.content
                FROM education_event_meta m LEFT JOIN events e ON e.event_id=m.event_id AND e.learner_id=m.learner_id AND e.session_id=m.session_id
                WHERE m.event_id=?",[&proof.event_id])?;
            if let Some(existing) = existing {
                ensure!(existing["namespace"] == id.namespace && existing["learner_id"] == id.learner_id
                    && existing["session_id"] == id.session_id && existing["kind"] == KIND && existing["version"] == 1,
                    "demonstration_execution_conflict");
                if existing["status"] != "active" { return Ok(None); }
                ensure!(existing["source_type"] == source && serde_json::from_str::<Value>(s(&existing,"content"))? == proof.content,
                    "demonstration_execution_conflict");
            } else {
                self.db.execute("INSERT INTO events(event_id,learner_id,session_id,source_type,content,created_at) VALUES(?,?,?,?,?,?)",
                    params![proof.event_id,id.learner_id,id.session_id,source,proof.content.to_string(),now()])?;
                ensure!(self.db.execute("UPDATE education_event_meta SET kind=? WHERE event_id=? AND kind='legacy_report' AND status='active'",
                    params![KIND,proof.event_id])? == 1,"demonstration_source_unavailable");
            }
            Ok(Some(json!({"event_id":proof.event_id,"event_version":1,"task_id":task_id,"terminal_step_id":proof.content["terminal_step_id"]})))
        })
    }

    /// A teaching-intent adapter can retain this local token when its selected
    /// question and the first issued step coexist. A bare room action has no token.
    pub fn capture_scene_question(
        &self,
        scenes: &mut SceneRuntime,
        c1: &mut MotionExecutionKernel,
        owner: &SceneOwner,
        task_id: &str,
        question: &AnswerSourceRef,
        at: Instant,
    ) -> Result<SceneQuestionBinding> {
        let task = current_task(scenes, c1, owner, task_id, at)?;
        ensure!(
            task["status"] == "awaiting_result"
                && task["steps_issued"] == 1
                && task["completed_prefix"]
                    .as_array()
                    .is_some_and(Vec::is_empty),
            "demonstration_question_requires_first_step"
        );
        let identity = learning_identity(owner)?;
        self.tx(|| {
            self.check_answer_identity(&identity)?;
            self.require_open_question(&identity, question)?;
            self.live_answer_question(&identity.learner_id, &identity.session_id, question)?;
            Ok(SceneQuestionBinding {
                owner: owner.clone(),
                task_id: task_id.into(),
                first_step_id: task["step"]["step_id"]
                    .as_str()
                    .context("demonstration_step_id")?
                    .into(),
                entity_id: task["goal"]["target_entity_id"]
                    .as_str()
                    .context("demonstration_entity")?
                    .into(),
                question: question.clone(),
            })
        })
    }

    pub fn link_scene_question(
        &self,
        binding: &SceneQuestionBinding,
        demonstration: &AnswerSourceRef,
    ) -> Result<()> {
        let id = learning_identity(&binding.owner)?;
        self.tx(|| {
            self.check_answer_identity(&id)?;
            self.require_open_question(&id,&binding.question)?;
            self.live_answer_question(&id.learner_id,&id.session_id,&binding.question)?;
            let source = self.source_events(&id.learner_id,std::slice::from_ref(&demonstration.event_id))?.pop().context("demonstration_source_unavailable")?;
            let content=&source["content"];
            ensure!(Self::demonstration_context_fact(&source).is_some() && source["event_version"] == demonstration.event_version
                && content["identity"] == json!(id) && content["renderer"] == json!(binding.owner.renderer)
                && content["backend"] == json!(binding.owner.backend) && content["task_id"] == binding.task_id
                && content["target_entity_id"] == binding.entity_id && content["steps"][0]["step_id"] == binding.first_step_id,
                "demonstration_question_binding_changed");
            self.db.execute("INSERT INTO scene_demonstration_links(event_id,event_version,namespace,learner_id,session_id,activity_id,question_event_id,question_version)
                VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(event_id,question_event_id,hint_turn_id,hint_sequence) DO NOTHING",
                params![demonstration.event_id,demonstration.event_version,id.namespace,id.learner_id,id.session_id,id.activity_id,
                    binding.question.event_id,binding.question.event_version])?;
            Ok(())
        })
    }

    /// Compact model-facing projection. Task receipts, backend IDs, frames and independently
    /// revocable question/hint links are not part of this input.
    pub fn demonstration_context_fact(source: &Value) -> Option<Value> {
        let content = &source["content"];
        let id = &content["identity"];
        let source_type = match id["namespace"].as_str()? {
            "real" => REAL_SOURCE,
            "simulator" => "simulated",
            _ => return None,
        };
        if source["event_kind"] != KIND
            || source["event_status"] != "active"
            || source["source_type"] != source_type
            || source["event_version"] != 1
            || content["demonstration_record_version"] != 1
            || content["contract_version"] != SCENE_TASK_VERSION
            || content["subject"] != "virtual_companion"
            || id["learner_id"] != source["learner_id"]
            || id["session_id"] != source["session_id"]
            || id["activity_id"] != source["activity_id"]
        {
            return None;
        }
        let effects = &content["postconditions"];
        Some(
            json!({"subject":"virtual_companion","contract_version":SCENE_TASK_VERSION,
            "task_id":content["task_id"],"target_entity_id":content["target_entity_id"],
            "postconditions":{"arrived":effects["arrived"],"facing":effects["facing"],"wave":effects["wave"]}}),
        )
    }

    /// Derive links at the existing display transaction. Both the demonstrated event and
    /// this question (or its answer) must be actual citations of the same displayed text.
    pub(super) fn link_displayed_scene_demonstrations(
        &self,
        sid: &str,
        tid: &str,
        sequence: Option<i64>,
    ) -> Result<()> {
        let Some(turn)=self.one("SELECT d.generation,d.evidence FROM tutor_context_delivered_turns d
            WHERE d.session_id=?1 AND d.turn_id=?2 AND d.role='assistant' AND ?3 IS NULL
                AND NOT EXISTS(SELECT 1 FROM tutor_streams WHERE turn_id=d.turn_id)
            UNION ALL SELECT st.generation,seg.evidence FROM tutor_streams st JOIN tutor_segments seg ON seg.request_id=st.request_id
            WHERE st.session_id=?1 AND st.turn_id=?2 AND seg.sequence=?3 AND seg.shown=1 AND st.shown_through>=seg.sequence",
            params![sid,tid,sequence])? else { return Ok(()) };
        let generation = turn["generation"]
            .as_i64()
            .context("demonstration_display_generation")?;
        let hint = HintReceiptRef {
            turn_id: tid.into(),
            generation,
            sequence,
        };
        let rows = self.rows("SELECT DISTINCT d.event_id,m.version AS event_version,d.learner_id,s.activity_id,
                q.event_id AS question_event_id,q.event_version AS question_version,h.preceding_answer_id,a.answer_version AS preceding_answer_version
            FROM json_each(?1) cited JOIN events d ON d.event_id=cited.value
            JOIN education_event_meta m ON m.event_id=d.event_id AND m.learner_id=d.learner_id AND m.session_id=d.session_id
            JOIN sessions s ON s.session_id=d.session_id AND s.learner_id=d.learner_id JOIN learners l ON l.learner_id=s.learner_id
            JOIN learner_answer_shown_turns h ON h.turn_id=?2 AND h.sequence=?3
            JOIN question_lifecycle_v2 q ON q.event_id=h.question_event_id AND q.status='open' AND q.namespace=m.namespace
                AND q.learner_id=d.learner_id AND q.session_id=d.session_id AND q.activity_id=s.activity_id
            JOIN events qe ON qe.event_id=q.event_id AND qe.learner_id=q.learner_id AND qe.session_id=q.session_id
            LEFT JOIN learner_answer_records a ON a.answer_event_id=h.preceding_answer_id AND a.namespace=q.namespace
                AND a.session_id=q.session_id AND a.learner_id=q.learner_id AND a.question_event_id=q.event_id AND a.question_version=q.event_version
            WHERE d.session_id=?4 AND s.generation=?5 AND s.status!='finished' AND m.namespace=?6 AND m.status='active'
                AND m.kind='companion_demonstration' AND m.version=1 AND qe.rowid<=d.rowid
                AND d.source_type=CASE m.namespace WHEN 'real' THEN 'core_scene_execution' ELSE 'simulated' END
                AND json_extract(d.content,'$.identity.activity_id')=s.activity_id AND json_extract(d.content,'$.identity.learner_epoch')=l.epoch
                AND json_extract(d.content,'$.identity.generation')<=s.generation AND (h.preceding_answer_id IS NULL OR a.answer_event_id IS NOT NULL)
                AND NOT EXISTS(SELECT 1 FROM scene_demonstration_links b WHERE b.event_id=d.event_id AND b.question_event_id!=q.event_id)",
            params![s(&turn,"evidence"),tid,sequence.unwrap_or(-1),sid,generation,self.namespace])?;
        for row in rows {
            let lid = s(&row, "learner_id");
            let question = AnswerSourceRef {
                event_id: s(&row, "question_event_id").into(),
                event_version: row["question_version"]
                    .as_i64()
                    .context("demonstration_question_version")?,
            };
            let previous = row["preceding_answer_id"].as_str();
            self.live_answer_question(lid, sid, &question)?;
            let shown = self.answer_hint(lid, sid, &hint, &question.event_id, previous)?;
            self.db.execute("INSERT INTO scene_demonstration_links(event_id,event_version,namespace,learner_id,session_id,activity_id,
                    question_event_id,question_version,hint_turn_id,hint_generation,hint_sequence,hint_digest,preceding_answer_id,preceding_answer_version)
                VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(event_id,question_event_id,hint_turn_id,hint_sequence) DO NOTHING",
                params![s(&row,"event_id"),row["event_version"].as_i64(),self.namespace,lid,sid,s(&row,"activity_id"),
                    question.event_id,question.event_version,tid,generation,sequence.unwrap_or(-1),s(&shown,"digest"),previous,row["preceding_answer_version"].as_i64()])?;
        }
        Ok(())
    }

    pub(super) fn demonstration_forget_impact(
        &self,
        lid: &str,
        source: Option<&str>,
        turn_ids: &[String],
    ) -> Result<Vec<Value>> {
        if source.is_none() && turn_ids.is_empty() {
            return Ok(vec![]);
        }
        self.forget_impact_rows("SELECT * FROM scene_demonstration_links WHERE namespace=?1 AND learner_id=?2
            AND (event_id=?3 OR question_event_id=?3 OR preceding_answer_id=?3 OR hint_turn_id IN(SELECT value FROM json_each(?4)))
            ORDER BY event_id,question_event_id,hint_turn_id,hint_sequence",params![self.namespace,lid,source,json!(turn_ids).to_string()])
    }

    fn displayed_hint_playback(
        &self,
        lid: &str,
        sid: &str,
        hint: &HintReceiptRef,
    ) -> Result<Option<Value>> {
        let Some(seq) = hint.sequence else {
            return Ok(None);
        };
        let Some(row)=self.one("SELECT st.request_id,seg.speech_started_receipt,seg.speech_attempt_id FROM tutor_streams st
            JOIN tutor_segments seg ON seg.request_id=st.request_id WHERE st.learner_id=? AND st.session_id=? AND st.turn_id=?
                AND st.generation=? AND seg.sequence=? AND seg.speech_started_receipt IS NOT NULL",
            params![lid,sid,hint.turn_id,hint.generation,seq])? else {return Ok(None)};
        // Reuse the playback owner's validation before projecting even a start milestone.
        self.tutor_speech_state(sid, s(&row, "request_id"))?;
        let start: Value = serde_json::from_str(s(&row, "speech_started_receipt"))?;
        Ok(Some(
            json!({"subject":"audio_engine","source":"segment_speech_started_receipt","version":1,
            "request_id":row["request_id"],"generation":hint.generation,"sequence":seq,"attempt_id":row["speech_attempt_id"],
            "playback_id":start["playback_id"],"audio_epoch":start["epoch"],"milestone":start["milestone"],
            "engine_kind":start["engine_kind"],"speaker_output_measured":false}),
        ))
    }

    pub(super) fn demonstration_links_for_report(&self, source: &Value) -> Result<Value> {
        let lid = s(source, "learner_id");
        let sid = s(source, "session_id");
        let mut rows=self.rows("SELECT * FROM scene_demonstration_links WHERE event_id=? AND event_version=? AND namespace=?
            AND learner_id=? AND session_id=? AND activity_id=? ORDER BY question_event_id,hint_turn_id,hint_sequence LIMIT ?",
            params![s(source,"event_id"),source["event_version"].as_i64(),self.namespace,lid,sid,s(source,"activity_id"),REPORT_LINK_LIMIT+1])?;
        let more = rows.len() > REPORT_LINK_LIMIT;
        rows.truncate(REPORT_LINK_LIMIT);
        let mut links = Vec::new();
        for row in rows {
            let question = AnswerSourceRef {
                event_id: s(&row, "question_event_id").into(),
                event_version: row["question_version"]
                    .as_i64()
                    .context("demonstration_question_version")?,
            };
            let Ok(question_fact) = self.live_answer_question(lid, sid, &question) else {
                continue;
            };
            let mut link =
                json!({"relation":"question_bound_at_first_step","question":question_fact});
            if !s(&row, "hint_turn_id").is_empty() {
                let hint = HintReceiptRef {
                    turn_id: s(&row, "hint_turn_id").into(),
                    generation: row["hint_generation"]
                        .as_i64()
                        .context("demonstration_display_generation")?,
                    sequence: row["hint_sequence"].as_i64().filter(|n| *n >= 0),
                };
                let previous = row["preceding_answer_id"].as_str();
                let Ok(fact) = self.answer_hint(lid, sid, &hint, &question.event_id, previous)
                else {
                    continue;
                };
                if fact["digest"] != row["hint_digest"] {
                    continue;
                }
                let prior = if let Some(previous) = previous {
                    let live = self.source_events(lid, &[previous.into()])?;
                    if !live.first().is_some_and(|v| {
                        v["event_kind"] == "learner_answer"
                            && v["event_version"] == row["preceding_answer_version"]
                            && v["session_id"] == sid
                    }) {
                        continue;
                    }
                    Some(
                        json!({"event_id":previous,"event_version":row["preceding_answer_version"]}),
                    )
                } else {
                    None
                };
                link["relation"] = json!("co_cited_in_displayed_hint");
                link["hint"] = json!({"subject":"tutor_text","source":if hint.sequence.is_some(){"shown_segment"}else{"shown_whole_turn"},
                    "version":1,"turn_id":hint.turn_id,"generation":hint.generation,"sequence":hint.sequence,"digest":fact["digest"],
                    "delivery":"shown","text":fact["text"]});
                link["preceding_answer"] = json!(prior);
                link["playback"] = json!(self.displayed_hint_playback(lid, sid, &hint)?);
            }
            links.push(link);
        }
        Ok(json!({"items":links,"has_more":more}))
    }
}
