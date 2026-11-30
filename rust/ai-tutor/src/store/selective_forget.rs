//! Selective erasure follows recorded input edges. A memory's other source IDs
//! and the history of its replacements do not enter the withdrawal set.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};

const SUMMARY: &str = "forget_summary";
const SOURCE: &str = "withdraw_source";

#[derive(Debug)]
struct SelectiveForgetConflict(Value);

impl std::fmt::Display for SelectiveForgetConflict {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(if self.0["code"] == "stale_preview" {
            "影响预览已过期，请重新确认最新影响"
        } else {
            "所选目标已不可用，请重新选择"
        })
    }
}

impl std::error::Error for SelectiveForgetConflict {}

fn unavailable_target() -> SelectiveForgetConflict {
    SelectiveForgetConflict(
        json!({"code":"target_unavailable","action":"refresh_targets","preview":null}),
    )
}

fn digest(value: &Value) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

fn summary_key(kind: &str, scope: &str, content: &str, ids: &[String]) -> Result<String> {
    let sources: BTreeSet<_> = ids.iter().collect();
    digest(&json!([1, kind, scope, content, sources]))
}

fn ids(rows: &[Value], key: &str) -> Vec<String> {
    rows.iter().map(|row| s(row, key).to_owned()).collect()
}

struct StateChange {
    sid: String,
    revision: i64,
    fields: Vec<String>,
    state: Value,
}

struct ForgetPlan {
    preview: Value,
    memories: Vec<Value>,
    turns: Vec<Value>,
    states: Vec<StateChange>,
    candidates: Vec<String>,
    retained_applications: Vec<Value>,
    runs: Vec<String>,
    jobs: Vec<String>,
    cancelled_sessions: Vec<String>,
    indexes: Vec<Value>,
}

impl Store {
    pub(super) fn migrate_selective_forget(&self) -> Result<()> {
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS memory_summary_dependencies(
                namespace TEXT NOT NULL, learner_id TEXT NOT NULL, derived_memory_id TEXT NOT NULL,
                input_memory_id TEXT NOT NULL, CHECK(derived_memory_id!=input_memory_id),
                PRIMARY KEY(namespace,learner_id,derived_memory_id,input_memory_id));
             CREATE INDEX IF NOT EXISTS memory_summary_input
                ON memory_summary_dependencies(namespace,learner_id,input_memory_id);
             CREATE TABLE IF NOT EXISTS selective_forget_decisions(
                namespace TEXT NOT NULL, learner_id TEXT NOT NULL, signature TEXT NOT NULL,
                PRIMARY KEY(namespace,learner_id,signature));
             DROP TRIGGER IF EXISTS selective_memory_deleted;
             CREATE TRIGGER selective_memory_deleted AFTER DELETE ON memories BEGIN
                DELETE FROM memory_summary_dependencies WHERE learner_id=OLD.learner_id AND derived_memory_id=OLD.memory_id;
             END;
             CREATE TRIGGER IF NOT EXISTS selective_learner_deleted AFTER DELETE ON learners BEGIN
                DELETE FROM memory_summary_dependencies WHERE learner_id=OLD.learner_id;
                DELETE FROM selective_forget_decisions WHERE learner_id=OLD.learner_id;
             END;",
        )?;
        let foreign: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM memory_summary_dependencies WHERE namespace!=?1
             UNION ALL SELECT 1 FROM selective_forget_decisions WHERE namespace!=?1)",
            [&self.namespace],
            |row| row.get(0),
        )?;
        ensure!(!foreign, "选择性遗忘元数据空间不一致");
        Ok(())
    }

    pub(super) fn summary_is_suppressed(
        &self,
        lid: &str,
        kind: &str,
        scope: &str,
        content: &str,
        source_ids: &[String],
    ) -> Result<bool> {
        let signature = summary_key(kind, scope, content, source_ids)?;
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM selective_forget_decisions
             WHERE namespace=? AND learner_id=? AND signature=?)",
            params![self.namespace, lid, signature],
            |row| row.get(0),
        )?)
    }

    /// Trusted producer hook. Call in the transaction that creates the
    /// derivative when a summary actually supplies an input to another one.
    pub fn register_memory_dependency(
        &self,
        lid: &str,
        derived_mid: &str,
        input_mid: &str,
    ) -> Result<()> {
        self.tx(|| {
            ensure!(derived_mid != input_mid, "摘要不能依赖自身");
            let derived = self.memory_evidence(lid, derived_mid)?;
            let input = self.memory_evidence(lid, input_mid)?;
            ensure!(
                self.summary_input_allowed(lid, &derived, &input)?,
                "摘要输入不属于当前可核实的活动范围"
            );
            let cycle: bool = self.db.query_row(
                "WITH RECURSIVE inputs(id) AS (SELECT ?3 UNION
                 SELECT d.input_memory_id FROM memory_summary_dependencies d JOIN inputs i
                 ON d.derived_memory_id=i.id WHERE d.namespace=?1 AND d.learner_id=?2)
                 SELECT EXISTS(SELECT 1 FROM inputs WHERE id=?4)",
                params![self.namespace, lid, input_mid, derived_mid],
                |row| row.get(0),
            )?;
            ensure!(!cycle, "摘要依赖形成循环");
            self.db.execute(
                "INSERT OR IGNORE INTO memory_summary_dependencies VALUES(?,?,?,?)",
                params![self.namespace, lid, derived_mid, input_mid],
            )?;
            Ok(())
        })
    }

    fn summary_input_allowed(&self, lid: &str, derived: &Value, input: &Value) -> Result<bool> {
        if derived["comparison_context"]["status"] == "unavailable"
            || input["comparison_context"]["status"] == "unavailable"
            || !self.admitted_memory_evidence(derived, None)?
        {
            return Ok(false);
        }
        if derived["memory"]["scope"] == "cross_session_explicit" {
            return Ok(input["memory"]["scope"] == "cross_session_explicit"
                && self.admitted_memory_evidence(input, None)?);
        }
        let Some(session) = self.one(
            "SELECT session_id FROM sessions WHERE learner_id=? AND activity_id=?
             GROUP BY learner_id,activity_id HAVING COUNT(*)=1",
            params![lid, s(&derived["activity_binding"], "activity_id")],
        )?
        else {
            return Ok(false);
        };
        let (owner, allowed) = self.session_memory_activities(s(&session, "session_id"))?;
        Ok(owner == lid && self.admitted_memory_evidence(input, Some(&allowed))?)
    }

    /// Resolve the actual input DAG against the same evidence, comparison
    /// and activity rules as a direct read. A missing input fails closed
    /// after a legacy hard deletion. Ordinary replacement history is separate.
    pub(super) fn summary_dependencies_current(&self, lid: &str, mid: &str) -> Result<bool> {
        let edges = self.rows(
            "WITH RECURSIVE nodes(id) AS (SELECT ?3 UNION
             SELECT d.input_memory_id FROM memory_summary_dependencies d JOIN nodes n ON d.derived_memory_id=n.id
             WHERE d.namespace=?1 AND d.learner_id=?2)
             SELECT d.derived_memory_id,d.input_memory_id FROM memory_summary_dependencies d
             JOIN nodes n ON n.id=d.derived_memory_id WHERE d.namespace=?1 AND d.learner_id=?2",
            params![self.namespace,lid,mid])?;
        if edges.is_empty() {
            return Ok(true);
        }
        // Topological traversal also rejects a corrupt circular graph without
        // recursing on the Rust stack or expanding every path through a DAG.
        let mut input_counts: HashMap<&str, usize> = HashMap::new();
        let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();
        for edge in &edges {
            let derived = s(edge, "derived_memory_id");
            let input = s(edge, "input_memory_id");
            *input_counts.entry(derived).or_default() += 1;
            input_counts.entry(input).or_default();
            dependents.entry(input).or_default().push(derived);
        }
        let mut available: Vec<_> = input_counts
            .iter()
            .filter_map(|(&id, &count)| (count == 0).then_some(id))
            .collect();
        let mut visited = 0;
        let mut evidence = HashMap::new();
        while let Some(input) = available.pop() {
            let Ok(direct) = self.direct_memory_evidence(lid, input) else {
                return Ok(false);
            };
            evidence.insert(input, direct);
            visited += 1;
            for &dependent in dependents.get(input).into_iter().flatten() {
                let remaining = input_counts.get_mut(dependent).unwrap();
                *remaining -= 1;
                if *remaining == 0 {
                    available.push(dependent);
                }
            }
        }
        if visited != input_counts.len() {
            return Ok(false);
        }
        for edge in &edges {
            let derived = &evidence[s(edge, "derived_memory_id")];
            let input = &evidence[s(edge, "input_memory_id")];
            if !self.summary_input_allowed(lid, derived, input)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Ordinary edits cannot replace an explicit learner answer, even if it
    /// is an upstream input to the selected summary rather than a direct event.
    pub(super) fn summary_contains_structured_answer(&self, lid: &str, mid: &str) -> Result<bool> {
        Ok(self.db.query_row(
            "WITH RECURSIVE nodes(id) AS (SELECT ?3 UNION
             SELECT d.input_memory_id FROM memory_summary_dependencies d JOIN nodes n ON d.derived_memory_id=n.id
             WHERE d.namespace=?1 AND d.learner_id=?2)
             SELECT EXISTS(SELECT 1 FROM nodes n JOIN memory_source_links l ON l.memory_id=n.id
                LEFT JOIN learner_answer_records a ON a.answer_event_id=l.event_id AND a.namespace=l.namespace AND a.learner_id=l.learner_id
                LEFT JOIN events e ON e.event_id=l.event_id AND e.learner_id=l.learner_id
                WHERE l.learner_id=?2 AND l.namespace=?1 AND (a.answer_event_id IS NOT NULL OR
                    (json_valid(e.content) AND json_extract(e.content,'$.answer_record_version')=1)))",
            params![self.namespace,lid,mid], |row|row.get(0))?)
    }

    /// HTTP owners can map a stale confirmation to a refresh action without
    /// parsing a localized message. The embedded preview contains no raw text.
    pub fn selective_forget_repreview(error: &anyhow::Error) -> Option<&Value> {
        error
            .downcast_ref::<SelectiveForgetConflict>()
            .map(|conflict| &conflict.0)
    }

    /// A preview contains identities and reasons only. Neither the preview
    /// nor a suppression decision stores a copy of the original text.
    pub fn preview_selective_forget(
        &self,
        lid: &str,
        mode: &str,
        target_id: &str,
    ) -> Result<Value> {
        self.tx(|| Ok(self.selective_forget_plan(lid, mode, target_id)?.preview))
    }

    fn selective_forget_plan(&self, lid: &str, mode: &str, target: &str) -> Result<ForgetPlan> {
        ensure!(
            matches!(mode, SUMMARY | SOURCE) && !target.is_empty() && target.len() <= 160,
            "选择性遗忘目标无效"
        );
        let epoch = self.learner(lid)?["epoch"]
            .as_i64()
            .ok_or_else(|| anyhow!("档案版本无效"))?;
        let source = if mode == SOURCE {
            Some(self.one(
                "SELECT e.*,m.version,m.status,m.kind,m.supersedes_event_id FROM events e
                 JOIN education_event_meta m ON m.event_id=e.event_id AND m.learner_id=e.learner_id AND m.session_id=e.session_id
                 JOIN sessions s ON s.session_id=e.session_id AND s.learner_id=e.learner_id
                 WHERE e.learner_id=? AND e.event_id=? AND m.namespace=?",
                params![lid,target,self.namespace])?.ok_or_else(unavailable_target)?)
        } else {
            if self
                .one(
                    "SELECT 1 FROM memories WHERE learner_id=? AND memory_id=?
                AND status NOT IN('forgotten','withdrawn')",
                    params![lid, target],
                )?
                .is_none()
            {
                return Err(unavailable_target().into());
            }
            None
        };
        let direct_turns = if source.is_some() {
            self.turns_using_source(lid, target)?
        } else {
            Vec::new()
        };
        let mut turn_ids: BTreeSet<String> = ids(&direct_turns, "turn_id").into_iter().collect();
        let raw = if source.is_some() { target } else { "" };
        // Reading an affected summary can produce a shown hint, which can
        // condition an answer, which in turn can supply another summary and reply.
        // Grow only actual registered inputs and outputs until no new turn is found.
        let (answers, memories, context_requests) = loop {
            let answers = self.answer_events_dependent_on_source(
                lid,
                raw,
                &turn_ids.iter().cloned().collect::<Vec<_>>(),
            )?;
            let memories = self.selective_memory_rows(lid, mode, target, &answers)?;
            let contexts=self.rows("SELECT c.*,r.status AS run_status FROM tutor_request_contexts c
                JOIN provider_runs r ON r.request_id=c.request_id AND r.session_id=c.session_id AND r.learner_id=c.learner_id
                WHERE c.namespace=?1 AND c.learner_id=?2 AND EXISTS(SELECT 1 FROM tutor_request_context_inputs i
                    WHERE i.request_id=c.request_id AND i.namespace=c.namespace AND i.learner_id=c.learner_id AND (
                        (i.input_kind='event' AND i.input_id=?3) OR
                        (i.input_kind='memory' AND i.input_id IN(SELECT value FROM json_each(?4))) OR
                        (i.input_kind='turn' AND i.input_id IN(SELECT value FROM json_each(?5))) OR
                        (i.input_kind='legacy_hint' AND i.input_id IN(SELECT value FROM json_each(?5)) AND NOT EXISTS(
                            SELECT 1 FROM tutor_request_context_inputs w JOIN turns wt ON wt.turn_id=w.input_id AND wt.learner_id=c.learner_id AND wt.session_id=c.session_id
                            WHERE w.request_id=c.request_id AND w.namespace=c.namespace AND w.learner_id=c.learner_id AND w.input_kind='legacy_hint'
                                AND w.input_id NOT IN(SELECT value FROM json_each(?5)))) OR
                        (i.input_kind='answer' AND i.input_id IN(SELECT value FROM json_each(?6)))))
                ORDER BY c.request_id",
                params![self.namespace,lid,raw,json!(ids(&memories,"memory_id")).to_string(),
                    json!(turn_ids).to_string(),json!(answers).to_string()])?;
            let bound = ids(&contexts, "request_id");
            let outputs=self.rows("SELECT t.turn_id FROM turns t JOIN tutor_request_contexts c
                ON c.request_id=t.request_id AND c.session_id=t.session_id AND c.learner_id=t.learner_id AND c.generation=t.generation
                WHERE c.namespace=? AND c.learner_id=? AND t.role='assistant'
                    AND c.request_id IN(SELECT value FROM json_each(?))",params![self.namespace,lid,json!(bound).to_string()])?;
            let before = turn_ids.len();
            turn_ids.extend(ids(&outputs, "turn_id"));
            if turn_ids.len() == before {
                break (answers, memories, contexts);
            }
        };
        let turns = self.rows(
            "SELECT * FROM turns WHERE learner_id=? AND turn_id IN(SELECT value FROM json_each(?))
            ORDER BY turn_id",
            params![lid, json!(turn_ids).to_string()],
        )?;
        let context_ids = ids(&context_requests, "request_id");
        let cjson = json!(context_ids).to_string();
        let ajson = json!(answers).to_string();
        let answer_versions = self.rows(
            "SELECT event_id,version,status FROM education_event_meta WHERE namespace=? AND learner_id=?
             AND event_id IN (SELECT value FROM json_each(?)) ORDER BY event_id",
            params![self.namespace, lid, ajson],
        )?;
        let mids = ids(&memories, "memory_id");
        let mjson = json!(mids).to_string();
        let links = self.rows("SELECT l.memory_id,l.event_id,l.event_version,l.status,
                e.version AS live_version,e.status AS live_status FROM memory_source_links l
                LEFT JOIN education_event_meta e ON e.event_id=l.event_id AND e.learner_id=l.learner_id AND e.namespace=l.namespace
                WHERE l.namespace=? AND l.learner_id=? AND l.memory_id IN (SELECT value FROM json_each(?))
                ORDER BY l.memory_id,l.event_id",params![self.namespace,lid,mjson])?;
        let edges = self.rows("SELECT derived_memory_id,input_memory_id FROM memory_summary_dependencies
            WHERE namespace=? AND learner_id=? AND derived_memory_id IN (SELECT value FROM json_each(?))
            ORDER BY derived_memory_id,input_memory_id",params![self.namespace,lid,mjson])?;
        // A preserved input still supplies evidence for the selected summary.
        // Bind its current versions and actual upstream edges to the preview.
        let input_versions = if edges.is_empty() {
            Vec::new()
        } else {
            self.rows("WITH RECURSIVE inputs(id) AS (
                SELECT d.input_memory_id FROM memory_summary_dependencies d WHERE d.namespace=?1 AND d.learner_id=?2
                   AND d.derived_memory_id IN (SELECT value FROM json_each(?3)) UNION
                SELECT d.input_memory_id FROM inputs i JOIN memory_summary_dependencies d ON d.derived_memory_id=i.id
                   WHERE d.namespace=?1 AND d.learner_id=?2)
                SELECT i.id,m.status,m.content,d.input_memory_id,l.event_id,l.event_version,l.status AS link_status,
                    em.version AS live_version,em.status AS live_status FROM inputs i
                LEFT JOIN memories m ON m.memory_id=i.id AND m.learner_id=?2
                LEFT JOIN memory_summary_dependencies d ON d.derived_memory_id=i.id AND d.namespace=?1 AND d.learner_id=?2
                LEFT JOIN memory_source_links l ON l.memory_id=i.id AND l.namespace=?1 AND l.learner_id=?2
                LEFT JOIN education_event_meta em ON em.event_id=l.event_id AND em.namespace=l.namespace AND em.learner_id=l.learner_id
                ORDER BY i.id,d.input_memory_id,l.event_id",params![self.namespace,lid,mjson])?
        };
        let indexes = self.rows("SELECT me.memory_id,me.model_key,me.memory_digest,me.source_digest,me.learner_epoch
            FROM memory_embeddings me WHERE me.namespace=?1 AND me.learner_id=?2 AND (
              me.memory_id IN (SELECT value FROM json_each(?3)) OR (?4='withdraw_source' AND EXISTS(
                SELECT 1 FROM memory_source_links l JOIN experiment_comparisons c ON c.learner_id=l.learner_id
                 AND c.namespace=l.namespace AND c.active=1 AND l.event_id IN(c.observation_id,c.untested_id,c.pending_id)
                WHERE l.memory_id=me.memory_id AND l.namespace=me.namespace AND l.learner_id=me.learner_id
                  AND ?5 IN(c.observation_id,c.untested_id,c.pending_id))))
            ORDER BY me.memory_id,me.model_key",params![self.namespace,lid,mjson,mode,target])?;
        let tids = turn_ids;
        let tjson = json!(tids).to_string();
        let states = self.selective_state_changes(lid, source.as_ref(), &mids, &tids)?;
        let runs = self.rows("SELECT r.request_id,r.session_id,r.status,
            COALESCE(c.generation,(SELECT max(t.generation) FROM turns t WHERE t.learner_id=r.learner_id
                AND t.session_id=r.session_id AND t.request_id=r.request_id AND t.turn_id IN(SELECT value FROM json_each(?2)))) AS generation
            FROM provider_runs r LEFT JOIN tutor_request_contexts c ON c.request_id=r.request_id AND c.learner_id=r.learner_id
                AND c.session_id=r.session_id AND c.namespace=?4 WHERE r.learner_id=?1 AND
                (r.request_id IN(SELECT value FROM json_each(?3)) OR EXISTS(SELECT 1 FROM turns t WHERE t.learner_id=r.learner_id
                 AND t.session_id=r.session_id AND t.request_id=r.request_id AND t.turn_id IN(SELECT value FROM json_each(?2))))
            ORDER BY r.request_id",params![lid,tjson,cjson,self.namespace])?;
        // An old unfinished turn cannot cancel independent work in the
        // current generation. A live speech gate can outlive text delivery.
        let cancellation_bindings = self.rows(
            "SELECT s.session_id,s.generation,l.epoch FROM sessions s JOIN learners l ON l.learner_id=s.learner_id
             WHERE s.learner_id=?1 AND (EXISTS(SELECT 1 FROM tutor_request_contexts c JOIN provider_runs r ON r.request_id=c.request_id
                AND r.learner_id=c.learner_id AND r.session_id=c.session_id WHERE c.namespace=?4 AND c.learner_id=s.learner_id
                AND c.session_id=s.session_id AND c.generation=s.generation AND c.learner_epoch=l.epoch
                AND r.status='running' AND c.request_id IN (SELECT value FROM json_each(?3)))
                OR EXISTS(SELECT 1 FROM turns t WHERE t.session_id=s.session_id
                AND t.learner_id=s.learner_id AND t.generation=s.generation AND t.turn_id IN(SELECT value FROM json_each(?2))
                AND (t.status IN('generated','generating','speech_started')
                  OR EXISTS(SELECT 1 FROM provider_runs r WHERE r.request_id=t.request_id AND r.session_id=t.session_id
                    AND r.learner_id=t.learner_id AND r.status='running')
                  OR EXISTS(SELECT 1 FROM tutor_streams st WHERE st.turn_id=t.turn_id AND st.learner_id=t.learner_id
                    AND st.session_id=t.session_id AND st.generation=s.generation AND st.learner_epoch=l.epoch
                    AND (st.phase IN('generating','final_pending') OR st.speech_gate='open')))))
             ORDER BY s.session_id",params![lid,tjson,cjson,self.namespace])?;
        let cancelled = ids(&cancellation_bindings, "session_id");
        let deliveries = self.rows(
            "SELECT st.*,CASE WHEN st.turn_id IN(SELECT value FROM json_each(?2)) THEN 'turn_erased'
                    ELSE 'generation_cancelled' END AS reason
             FROM tutor_streams st JOIN sessions s ON s.session_id=st.session_id AND s.learner_id=st.learner_id
             JOIN turns t ON t.turn_id=st.turn_id AND t.learner_id=st.learner_id AND t.session_id=st.session_id
             WHERE st.learner_id=?1 AND (st.turn_id IN(SELECT value FROM json_each(?2)) OR
                (s.session_id IN(SELECT value FROM json_each(?3)) AND st.generation!=s.generation+1
                 AND (st.phase IN('generating','final_pending') OR st.speech_gate='open' OR
                      (st.phase!='completed' AND (t.status!=CASE WHEN t.content='' THEN 'cancelled' ELSE 'shown' END OR
                        EXISTS(SELECT 1 FROM tutor_segments seg WHERE seg.request_id=st.request_id AND seg.shown=0))))))
             ORDER BY st.request_id",params![lid,tjson,json!(cancelled).to_string()])?;
        let delivery_ids = ids(&deliveries, "request_id");
        let segments = self.rows(
            "SELECT seg.*,CASE WHEN st.turn_id IN(SELECT value FROM json_each(?2)) THEN 'turn_erased'
                    WHEN seg.shown=0 AND st.phase!='completed' THEN 'pending_segment_cancelled'
                    ELSE 'speech_interrupted' END AS reason
             FROM tutor_segments seg JOIN tutor_streams st ON st.request_id=seg.request_id
             WHERE st.learner_id=?1 AND st.request_id IN(SELECT value FROM json_each(?3))
                AND (st.turn_id IN(SELECT value FROM json_each(?2)) OR (seg.shown=0 AND st.phase!='completed')
                    OR (st.speech_gate='open' AND seg.speech_state IN('reserved','started')))
             ORDER BY st.request_id,seg.sequence",params![lid,tjson,json!(delivery_ids).to_string()])?;
        let changed_sids: BTreeSet<_> = states
            .iter()
            .map(|state| state.sid.as_str())
            .chain(cancelled.iter().map(String::as_str))
            .collect();
        let jobs = self.rows(
            "SELECT job_id,status,epoch,generation,state_revision,source_snapshot FROM memory_jobs j
             WHERE learner_id=?1 AND namespace=?2 AND status!='invalidated' AND (
                EXISTS(SELECT 1 FROM json_each(j.source_snapshot) WHERE
                    (?3='withdraw_source' AND json_extract(value,'$.event_id')=?4) OR
                    json_extract(value,'$.event_id') IN (SELECT value FROM json_each(?6)))
                OR (j.status IN('pending','leased','shadow_ready') AND session_id IN (SELECT value FROM json_each(?5))))
             ORDER BY job_id",params![lid,self.namespace,mode,target,json!(changed_sids).to_string(),ajson])?;
        let job_ids = ids(&jobs, "job_id");
        let candidates = self.rows("SELECT candidate_id,job_id,memory_id,status,payload FROM education_memory_candidates
            WHERE namespace=? AND learner_id=? AND status!='invalidated' AND (memory_id IN (SELECT value FROM json_each(?))
              OR job_id IN (SELECT value FROM json_each(?))) ORDER BY candidate_id",
            params![self.namespace,lid,mjson,json!(job_ids).to_string()])?;
        let affected_mids: BTreeSet<_> = mids.iter().map(String::as_str).collect();
        let mut candidate_ids = Vec::new();
        let mut retained_applications = Vec::new();
        for candidate in &candidates {
            if self.independent_applied_candidate(lid, candidate, &affected_mids) {
                retained_applications.push(candidate.clone());
            } else {
                candidate_ids.push(s(candidate, "candidate_id").to_owned());
            }
        }
        let comparisons = if source.is_some() {
            self.rows("SELECT comparison_id FROM experiment_comparisons WHERE namespace=? AND learner_id=? AND active=1
                AND ? IN(observation_id,untested_id,pending_id) ORDER BY comparison_id",params![self.namespace,lid,target])?
        } else {
            Vec::new()
        };
        let continuations = if source.is_some() {
            self.rows("SELECT session_id FROM session_continuations WHERE namespace=? AND learner_id=? AND selection_event_id=?
                ORDER BY session_id",params![self.namespace,lid,target])?
        } else {
            Vec::new()
        };
        let state_versions: Vec<_> = states
            .iter()
            .map(|v| json!([v.sid, v.revision, v.fields, v.state]))
            .collect();
        let preview_digest = digest(&json!([
            1,
            self.namespace,
            lid,
            epoch,
            mode,
            target,
            source,
            memories,
            links,
            edges,
            input_versions,
            indexes,
            turns,
            state_versions,
            jobs,
            candidates,
            runs,
            context_requests,
            comparisons,
            continuations,
            answers,
            answer_versions,
            cancellation_bindings,
            deliveries,
            segments,
            candidate_ids
        ]))?;
        let memory_impact: Vec<_> = memories
            .iter()
            .map(|m| json!({"id":m["memory_id"],"reason":m["reason"]}))
            .collect();
        let state_impact: Vec<_> = states
            .iter()
            .map(|v| json!({"session_id":v.sid,"fields":v.fields}))
            .collect();
        let index_impact: Vec<_> = indexes
            .iter()
            .map(|v| json!({"memory_id":v["memory_id"],"model_key":v["model_key"]}))
            .collect();
        let run_ids = ids(&runs, "request_id");
        let provider_bindings: Vec<_>=runs.iter().filter(|r|{
            let current=cancellation_bindings.iter().any(|session|session["session_id"]==r["session_id"]
                && session["generation"]==r["generation"]);
            current && (r["status"]=="running" || turns.iter().any(|t| t["request_id"]==r["request_id"]
                && matches!(s(t,"status"),"generated"|"generating"|"speech_started")) ||
                deliveries.iter().any(|st|st["request_id"]==r["request_id"]
                    && (st["speech_gate"]=="open" || matches!(s(st,"phase"),"generating"|"final_pending"))))
        }).map(|r|json!({
            "request_id":r["request_id"],"session_id":r["session_id"],"generation":r["generation"]
        })).collect();
        let turn_bindings: Vec<_> = turns
            .iter()
            .map(|row| {
                json!({
                    "turn_id":row["turn_id"],"request_id":row["request_id"],
                    "session_id":row["session_id"],"generation":row["generation"],
                    "role":row["role"],"status":row["status"]
                })
            })
            .collect();
        let stream_impact: Vec<_> = deliveries.iter().map(|row|
            json!({"request_id":row["request_id"],"turn_id":row["turn_id"],"session_id":row["session_id"],
                "generation":row["generation"],"reason":row["reason"]})
        ).collect();
        let segment_impact: Vec<_> = segments.iter().map(|row|
            json!({"request_id":row["request_id"],"sequence":row["sequence"],"reason":row["reason"]})
        ).collect();
        let preview = json!({"schema_version":1,"namespace":self.namespace,"learner_id":lid,"learner_epoch":epoch,
            "mode":mode,"target_id":target,"preview_digest":preview_digest,
            "target_event_version":source.as_ref().map(|event| &event["version"]),
            "impact":{"source_event_ids":source.iter().map(|_|target).collect::<Vec<_>>(),"memories":memory_impact,
                "summary_dependencies":edges,"turn_ids":tids,"affected_turns":turn_bindings,
                "state_fields":state_impact,"embedding_indexes":index_impact,
                "job_ids":job_ids,"candidate_ids":candidate_ids,"provider_request_ids":run_ids,"affected_provider_requests":provider_bindings,
                "tutor_streams":stream_impact,"tutor_segments":segment_impact,
                "answer_event_ids_losing_context":answers,"sessions_cancelling_pending_work":cancelled,
                "comparison_ids":ids(&comparisons,"comparison_id"),"continuation_session_ids":ids(&continuations,"session_id")}});
        Ok(ForgetPlan {
            preview,
            memories,
            turns,
            states,
            candidates: candidate_ids,
            retained_applications,
            runs: run_ids,
            jobs: job_ids,
            cancelled_sessions: cancelled,
            indexes,
        })
    }

    fn selective_memory_rows(
        &self,
        lid: &str,
        mode: &str,
        target: &str,
        answers: &[String],
    ) -> Result<Vec<Value>> {
        let ajson = json!(answers).to_string();
        self.rows(
            "WITH RECURSIVE roots(id) AS (
                SELECT memory_id FROM memories WHERE learner_id=?2 AND memory_id=?4 AND ?3='forget_summary'
                UNION SELECT memory_id FROM memory_source_links WHERE namespace=?1 AND learner_id=?2
                    AND ((?3='withdraw_source' AND event_id=?4) OR event_id IN (SELECT value FROM json_each(?5)))),
             affected(id) AS (SELECT id FROM roots UNION
                SELECT d.derived_memory_id FROM memory_summary_dependencies d JOIN affected a ON d.input_memory_id=a.id
                WHERE d.namespace=?1 AND d.learner_id=?2)
             SELECT m.*,CASE WHEN m.memory_id NOT IN (SELECT id FROM roots) THEN 'derived_from_summary'
                    WHEN ?3='forget_summary' AND m.memory_id=?4 THEN 'selected_summary'
                    WHEN ?3='withdraw_source' AND EXISTS(SELECT 1 FROM memory_source_links l WHERE l.namespace=?1 AND l.learner_id=?2
                        AND l.memory_id=m.memory_id AND l.event_id=?4) THEN 'cites_source' ELSE 'answer_evidence_withdrawn' END AS reason
             FROM affected a JOIN memories m ON m.memory_id=a.id WHERE m.learner_id=?2
                AND m.status NOT IN('forgotten','withdrawn') ORDER BY m.memory_id",
            params![self.namespace,lid,mode,target,ajson],
        )
    }

    fn independent_applied_candidate(
        &self,
        lid: &str,
        candidate: &Value,
        affected: &BTreeSet<&str>,
    ) -> bool {
        let mid = s(candidate, "memory_id");
        if candidate["status"] != "applied" || affected.contains(mid) {
            return false;
        }
        let Ok(payload) = serde_json::from_str::<Value>(s(candidate, "payload")) else {
            return false;
        };
        let Ok(evidence) = self.memory_evidence(lid, mid) else {
            return false;
        };
        let Some(sources) = evidence["sources"].as_array() else {
            return false;
        };
        let cited: BTreeSet<_> = strings(&payload["source_event_ids"]).into_iter().collect();
        let linked: BTreeSet<_> = ids(sources, "event_id").into_iter().collect();
        cited == linked && self.validate_education_candidate(&payload, sources).is_ok()
    }

    fn turns_using_source(&self, lid: &str, target: &str) -> Result<Vec<Value>> {
        self.rows(
            "WITH direct AS (SELECT t.turn_id,t.request_id,t.session_id,t.role FROM turns t
                WHERE t.learner_id=?1 AND (EXISTS(SELECT 1 FROM json_each(t.evidence) WHERE value=?2)
                OR EXISTS(SELECT 1 FROM tutor_streams st JOIN tutor_segments seg ON seg.request_id=st.request_id
                    JOIN json_each(seg.evidence) j ON j.value=?2 WHERE st.turn_id=t.turn_id)))
             SELECT t.* FROM turns t WHERE t.learner_id=?1 AND (t.turn_id IN(SELECT turn_id FROM direct)
                OR (t.role='assistant' AND EXISTS(SELECT 1 FROM direct d WHERE d.role='user'
                    AND d.session_id=t.session_id AND d.request_id=t.request_id)))
             ORDER BY t.turn_id",params![lid,target])
    }

    fn selective_state_changes(
        &self,
        lid: &str,
        source: Option<&Value>,
        memories: &[String],
        turns: &BTreeSet<String>,
    ) -> Result<Vec<StateChange>> {
        let mut result = Vec::new();
        let defaults = empty_state();
        for row in self.rows("SELECT s.session_id,s.state,v.revision FROM sessions s
                JOIN session_state_versions v ON v.session_id=s.session_id AND v.learner_id=s.learner_id
                WHERE s.learner_id=? AND v.namespace=? ORDER BY s.session_id",params![lid,self.namespace])? {
            let sid = s(&row,"session_id");
            let mut state: Value = serde_json::from_str(s(&row,"state"))?;
            let mut fields = Vec::new();
            if let Some(source) = source {
                let target = &source["event_id"];
                let cites = |refs:&Value| refs.as_array().is_some_and(|list| list.contains(target));
                for field in ["goal","stage","reported_result","pending_step","modules"] {
                    if cites(&state["field_evidence"][field]["source_event_ids"]) {
                        state[field] = defaults[field].clone();
                        state.as_object_mut().unwrap().remove(&format!("{field}_source"));
                        state["field_evidence"].as_object_mut().unwrap().remove(field);
                        if field=="modules" {
                            state["modules_source"] = json!("unknown");
                            state["requires_inventory_confirmation"] = json!(
                                matches!(self.session_activity_kind(sid)?.as_str(),"unknown"|"modular_rover"));
                        }
                        fields.push(field.to_owned());
                    }
                }
                if let Some(attempts) = state.get_mut("attempts").and_then(Value::as_array_mut) {
                    let before = attempts.len();
                    attempts.retain(|attempt| !cites(&attempt["source_event_ids"]));
                    if before != attempts.len() { fields.push("attempts".into()); }
                }
                if cites(&state["session_preferences"]["source_event_ids"]) {
                    state["session_preferences"] = json!({});
                    fields.push("session_preferences".into());
                }
                // This legacy scalar carries no event ID. Check the latest
                // actual matching learner turn in this session before clearing it.
                let latest = s(&state,"latest_input");
                if source["session_id"] == sid && !latest.is_empty() {
                    if let Some(turn) = self.one("SELECT turn_id FROM turns WHERE learner_id=? AND session_id=?
                        AND role='user' AND content=? ORDER BY rowid DESC LIMIT 1",params![lid,sid,latest])? {
                        if turns.contains(s(&turn,"turn_id")) {
                            state["latest_input"] = json!("");
                            fields.push("latest_input".into());
                        }
                    }
                }
            }
                let hint_turn = s(&state,"last_delivered_turn_id");
                let mut remove_hint = turns.contains(hint_turn);
                let hint = s(&state,"last_delivered_hint");
                if hint_turn.is_empty() && !hint.is_empty() && !turns.is_empty() {
                    let delivered = self.rows("SELECT turn_id FROM turns WHERE learner_id=? AND session_id=?
                        AND role='assistant' AND status IN('shown','speech_started','speech_completed','speech_interrupted')
                        AND content=?",params![lid,sid,hint])?;
                    remove_hint = !delivered.is_empty() && delivered.iter().all(|row| turns.contains(s(row,"turn_id")));
                }
                if remove_hint {
                    state["last_delivered_hint"] = json!("");
                    state.as_object_mut().unwrap().remove("last_delivered_turn_id");
                    fields.push("last_delivered_hint".into());
                }
            if let Some(finished) = state.get_mut("finish_memory_ids").and_then(Value::as_array_mut) {
                let before = finished.len();
                finished.retain(|value| !memories.iter().any(|id| value == id));
                if finished.len()!=before { fields.push("finish_memory_ids".into()); }
            }
            if !fields.is_empty() {
                result.push(StateChange {sid:sid.into(),revision:row["revision"].as_i64().unwrap(),fields,state});
            }
        }
        Ok(result)
    }

    /// Confirm only the graph shown in this preview. BEGIN IMMEDIATE also
    /// serializes simultaneous confirmations made through separate connections.
    pub fn commit_selective_forget(
        &self,
        lid: &str,
        mode: &str,
        target_id: &str,
        expected_epoch: i64,
        preview_digest: &str,
    ) -> Result<Value> {
        self.tx(|| {
            let plan = self.selective_forget_plan(lid,mode,target_id)?;
            if plan.preview["learner_epoch"] != expected_epoch || plan.preview["preview_digest"] != preview_digest {
                return Err(SelectiveForgetConflict(json!({
                    "code":"stale_preview","action":"preview","preview":plan.preview
                })).into());
            }
            for memory in &plan.memories {
                let sources = strings(&serde_json::from_str::<Value>(s(memory,"source_event_ids"))?);
                let signature = summary_key(s(memory,"kind"),s(memory,"scope"),s(memory,"content"),&sources)?;
                self.db.execute("INSERT OR IGNORE INTO selective_forget_decisions VALUES(?,?,?)",
                    params![self.namespace,lid,signature])?;
                // Preserve the ID and correction lineage. Existing triggers
                // invalidate source links and physically remove cached vectors.
                let changed = self.db.execute("UPDATE memories SET content='',status=? WHERE learner_id=? AND memory_id=?",
                    params![if mode==SUMMARY {"forgotten"} else {"withdrawn"},lid,s(memory,"memory_id")])?;
                ensure!(changed==1, "摘要影响范围已变化");
            }
            for candidate in &plan.candidates {
                self.db.execute("UPDATE education_memory_candidates SET status='invalidated',payload=NULL
                    WHERE namespace=? AND learner_id=? AND candidate_id=?",params![self.namespace,lid,candidate])?;
            }
            for job in &plan.jobs {
                self.db.execute("UPDATE memory_jobs SET status='invalidated',source_snapshot='[]',
                    lease_owner=NULL,lease_token=NULL,lease_until_ms=NULL WHERE namespace=? AND learner_id=? AND job_id=?",
                    params![self.namespace,lid,job])?;
            }
            for index in &plan.indexes {
                self.db.execute("DELETE FROM memory_embeddings WHERE namespace=? AND learner_id=? AND memory_id=? AND model_key=?",
                    params![self.namespace,lid,s(index,"memory_id"),s(index,"model_key")])?;
            }
            for turn in &plan.turns {
                self.db.execute("DELETE FROM turns WHERE learner_id=? AND turn_id=?",params![lid,s(turn,"turn_id")])?;
            }
            for rid in &plan.runs {
                self.db.execute("DELETE FROM provider_runs WHERE learner_id=? AND request_id=?",params![lid,rid])?;
            }
            for state in &plan.states {
                self.checkpoint(&state.sid,&state.state)?;
            }
            for sid in &plan.cancelled_sessions {
                self.db.execute("UPDATE sessions SET generation=generation+1,
                    status=CASE WHEN status='finished' THEN 'finished' ELSE 'idle' END WHERE learner_id=? AND session_id=?",
                    params![lid,sid])?;
            }
            if mode==SOURCE {
                let changed = self.db.execute("DELETE FROM events WHERE learner_id=? AND event_id=?",params![lid,target_id])?;
                ensure!(changed==1, "待撤回来源已失效");
            }
            // Invalidating a whole job also clears every candidate in its
            // original snapshot. Restore only already-applied candidates
            // whose own confirmed summary and every cited source survived.
            for candidate in &plan.retained_applications {
                ensure!(self.independent_applied_candidate(lid,candidate,&BTreeSet::new()),
                    "独立已核实摘要的来源已变化");
                let changed = self.db.execute(
                    "UPDATE education_memory_candidates SET status='applied',payload=?
                     WHERE namespace=? AND learner_id=? AND candidate_id=? AND memory_id=? AND status='invalidated'",
                    params![s(candidate,"payload"),self.namespace,lid,s(candidate,"candidate_id"),s(candidate,"memory_id")])?;
                ensure!(changed==1,"独立已核实摘要的审核记录已变化");
            }
            let mut result = plan.preview;
            result["committed"] = json!(true);
            Ok(result)
        })
    }
}
