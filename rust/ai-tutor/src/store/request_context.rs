//! An immutable receipt for the evidence actually sent in one tutor request.
//! The receipt contains identities, versions and digests, with no copied text.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

fn fingerprint(value: &Value) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

fn list<'a>(value: &'a Value, field: &str) -> Result<&'a Vec<Value>> {
    value[field]
        .as_array()
        .ok_or_else(|| anyhow!("教学请求的记录列表无效"))
}

// The stored turn can come from an interrupted older client. A single shown
// segment witnesses only its own words. The entire displayed prefix must agree
// with the turn before that turn can be sent as dialogue or as a legacy hint.
const DELIVERED_TURNS_VIEW: &str = "CREATE VIEW tutor_context_delivered_turns AS
    SELECT t.* FROM turns t WHERE t.status IN('shown','speech_started','speech_completed','speech_interrupted')
    AND (t.role='user' OR (t.role='assistant' AND (
        (EXISTS(SELECT 1 FROM tutor_context_whole_displays d WHERE d.turn_id=t.turn_id
            AND d.learner_id=t.learner_id AND d.session_id=t.session_id AND d.generation=t.generation)
         AND NOT EXISTS(SELECT 1 FROM tutor_streams st WHERE st.turn_id=t.turn_id OR st.request_id=t.request_id))
        OR EXISTS(SELECT 1 FROM tutor_streams st JOIN learners l ON l.learner_id=st.learner_id AND l.epoch=st.learner_epoch
            WHERE st.request_id=t.request_id AND st.turn_id=t.turn_id AND st.learner_id=t.learner_id
            AND st.session_id=t.session_id AND st.generation=t.generation
            AND typeof(st.shown_through)='integer' AND st.shown_through>=0
            AND (SELECT COUNT(*)=st.shown_through+1 AND group_concat(prefix.text,'')=t.content
                 FROM (SELECT seg.text FROM tutor_segments seg WHERE seg.request_id=st.request_id
                     AND seg.shown=1 AND typeof(seg.sequence)='integer'
                     AND seg.sequence BETWEEN 0 AND st.shown_through ORDER BY seg.sequence) prefix)))))";

impl Store {
    pub(super) fn migrate_tutor_request_contexts(&self) -> Result<()> {
        let new_display_ledger = self.one(
            "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='tutor_context_whole_displays'", [])?.is_none();
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS tutor_request_contexts(
                request_id TEXT PRIMARY KEY, namespace TEXT NOT NULL, learner_id TEXT NOT NULL, session_id TEXT NOT NULL,
                generation INTEGER NOT NULL, learner_epoch INTEGER NOT NULL, snapshot_digest TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS tutor_request_context_inputs(
                request_id TEXT NOT NULL, namespace TEXT NOT NULL, learner_id TEXT NOT NULL,
                input_kind TEXT NOT NULL CHECK(input_kind IN('event','memory','turn','answer','legacy_hint')), input_id TEXT NOT NULL,
                event_version INTEGER, input_digest TEXT NOT NULL, PRIMARY KEY(request_id,input_kind,input_id));
             CREATE INDEX IF NOT EXISTS tutor_context_input ON tutor_request_context_inputs(namespace,learner_id,input_kind,input_id);
             CREATE TABLE IF NOT EXISTS tutor_context_whole_displays(
                turn_id TEXT PRIMARY KEY, learner_id TEXT NOT NULL,session_id TEXT NOT NULL,generation INTEGER NOT NULL);
             CREATE TRIGGER IF NOT EXISTS tutor_context_display_insert AFTER INSERT ON turns
             WHEN NEW.role='assistant' AND NEW.status='shown' AND NEW.content!='' BEGIN
                INSERT INTO tutor_context_whole_displays VALUES(NEW.turn_id,NEW.learner_id,NEW.session_id,NEW.generation);
             END;
             CREATE TRIGGER IF NOT EXISTS tutor_context_display_update AFTER UPDATE OF status,learner_id,session_id,generation,role,content ON turns BEGIN
                DELETE FROM tutor_context_whole_displays WHERE turn_id=OLD.turn_id AND (NEW.learner_id IS NOT OLD.learner_id
                  OR NEW.session_id IS NOT OLD.session_id OR NEW.generation IS NOT OLD.generation OR NEW.role IS NOT OLD.role
                  OR NEW.content IS NOT OLD.content OR NEW.status IN('cancelled','generating','generated'));
                INSERT OR IGNORE INTO tutor_context_whole_displays
                  SELECT NEW.turn_id,NEW.learner_id,NEW.session_id,NEW.generation WHERE NEW.role='assistant'
                  AND OLD.status!='shown' AND NEW.status='shown' AND NEW.content=OLD.content AND NEW.content!=''
                  AND NEW.learner_id=OLD.learner_id AND NEW.session_id=OLD.session_id AND NEW.generation=OLD.generation
                  AND NOT EXISTS(SELECT 1 FROM tutor_streams WHERE turn_id=NEW.turn_id);
             END;
             CREATE TRIGGER IF NOT EXISTS tutor_context_display_delete AFTER DELETE ON turns BEGIN
                DELETE FROM tutor_context_whole_displays WHERE turn_id=OLD.turn_id;
             END;
             CREATE TRIGGER IF NOT EXISTS tutor_context_display_session_delete AFTER DELETE ON sessions BEGIN
                DELETE FROM tutor_context_whole_displays WHERE session_id=OLD.session_id AND learner_id=OLD.learner_id;
             END;
             CREATE TRIGGER IF NOT EXISTS tutor_context_display_owner_delete AFTER DELETE ON learners BEGIN
                DELETE FROM tutor_context_whole_displays WHERE learner_id=OLD.learner_id;
             END;
             CREATE TABLE IF NOT EXISTS withdrawn_tutor_requests(
                namespace TEXT NOT NULL,learner_id TEXT NOT NULL,session_id TEXT NOT NULL,request_id TEXT NOT NULL,
                PRIMARY KEY(learner_id,session_id,request_id,namespace));
             CREATE TRIGGER IF NOT EXISTS withdrawn_tutor_run_insert BEFORE INSERT ON provider_runs
             WHEN EXISTS(SELECT 1 FROM withdrawn_tutor_requests WHERE learner_id=NEW.learner_id
                AND session_id=NEW.session_id AND request_id=NEW.request_id) BEGIN
                SELECT RAISE(ABORT,'withdrawn tutor request');
             END;
             CREATE TRIGGER IF NOT EXISTS withdrawn_tutor_turn_insert BEFORE INSERT ON turns
             WHEN NEW.role='assistant' AND EXISTS(SELECT 1 FROM withdrawn_tutor_requests WHERE learner_id=NEW.learner_id
                AND session_id=NEW.session_id AND request_id=NEW.request_id) BEGIN
                SELECT RAISE(ABORT,'withdrawn tutor response');
             END;
             CREATE TRIGGER IF NOT EXISTS withdrawn_tutor_session_delete AFTER DELETE ON sessions BEGIN
                DELETE FROM withdrawn_tutor_requests WHERE session_id=OLD.session_id AND learner_id=OLD.learner_id;
             END;
             CREATE TRIGGER IF NOT EXISTS withdrawn_tutor_owner_delete AFTER DELETE ON learners BEGIN
                DELETE FROM withdrawn_tutor_requests WHERE learner_id=OLD.learner_id;
             END;
             CREATE TRIGGER IF NOT EXISTS tutor_context_run_delete AFTER DELETE ON provider_runs BEGIN
                DELETE FROM tutor_request_contexts WHERE learner_id=OLD.learner_id AND session_id=OLD.session_id AND request_id=OLD.request_id;
             END;
             CREATE TRIGGER IF NOT EXISTS tutor_context_delete AFTER DELETE ON tutor_request_contexts BEGIN
                DELETE FROM tutor_request_context_inputs WHERE request_id=OLD.request_id AND namespace=OLD.namespace AND learner_id=OLD.learner_id;
             END;
             CREATE TRIGGER IF NOT EXISTS tutor_context_session_delete AFTER DELETE ON sessions BEGIN
                DELETE FROM tutor_request_contexts WHERE learner_id=OLD.learner_id AND session_id=OLD.session_id;
             END;
             CREATE TRIGGER IF NOT EXISTS tutor_context_owner_delete AFTER DELETE ON learners BEGIN
                DELETE FROM tutor_request_contexts WHERE learner_id=OLD.learner_id;
                DELETE FROM tutor_request_context_inputs WHERE learner_id=OLD.learner_id;
             END;"
        )?;
        let prior_view = self.one("SELECT sql FROM sqlite_schema WHERE type='view' AND name='tutor_context_delivered_turns'", [])?;
        if prior_view.as_ref().and_then(|row| row["sql"].as_str()) != Some(DELIVERED_TURNS_VIEW) {
            self.db
                .execute_batch("DROP VIEW IF EXISTS tutor_context_delivered_turns")?;
            self.db.execute_batch(DELIVERED_TURNS_VIEW)?;
        }
        if new_display_ledger {
            // A legacy speech transition alone is ambiguous. Keep identifiable
            // prior whole-text displays and the exact old question receipts.
            self.db.execute_batch("INSERT INTO tutor_context_whole_displays
                SELECT t.turn_id,t.learner_id,t.session_id,t.generation FROM turns t
                WHERE t.role='assistant' AND t.content!='' AND NOT EXISTS(SELECT 1 FROM tutor_streams WHERE turn_id=t.turn_id)
                AND (t.status='shown' OR EXISTS(SELECT 1 FROM learner_answer_shown_turns h
                    WHERE h.turn_id=t.turn_id AND h.sequence=-1));")?;
        }
        let foreign: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM tutor_request_contexts WHERE namespace!=?1
            UNION ALL SELECT 1 FROM tutor_request_context_inputs WHERE namespace!=?1
            UNION ALL SELECT 1 FROM withdrawn_tutor_requests WHERE namespace!=?1)",
            [&self.namespace],
            |row| row.get(0),
        )?;
        ensure!(!foreign, "请求上下文记录空间不一致");
        Ok(())
    }

    pub(super) fn clear_tutor_request_contexts(&self, lid: &str) -> Result<()> {
        self.db.execute(
            "DELETE FROM tutor_context_whole_displays WHERE learner_id=?",
            [lid],
        )?;
        self.db.execute(
            "DELETE FROM withdrawn_tutor_requests WHERE learner_id=?",
            [lid],
        )?;
        self.db.execute(
            "DELETE FROM tutor_request_contexts WHERE learner_id=?",
            [lid],
        )?;
        self.db.execute(
            "DELETE FROM tutor_request_context_inputs WHERE learner_id=?",
            [lid],
        )?;
        Ok(())
    }

    /// Remember only the affected logical request identities. A late whole
    /// reply can race after the run and its context receipt have been erased.
    pub(super) fn retire_tutor_request_ids(
        &self,
        lid: &str,
        runs: &[String],
        turns: &[Value],
    ) -> Result<()> {
        let turn_ids: Vec<_> = turns.iter().map(|turn| s(turn, "turn_id")).collect();
        self.db.execute(
            "INSERT OR IGNORE INTO withdrawn_tutor_requests(namespace,learner_id,session_id,request_id)
             SELECT ?1,learner_id,session_id,request_id FROM provider_runs
               WHERE learner_id=?2 AND request_id IN(SELECT value FROM json_each(?3))
             UNION SELECT ?1,learner_id,session_id,request_id FROM turns
               WHERE learner_id=?2 AND turn_id IN(SELECT value FROM json_each(?4))",
            params![self.namespace,lid,json!(runs).to_string(),json!(turn_ids).to_string()])?;
        Ok(())
    }

    /// Called only for an actual whole-turn shown acknowledgement after the
    /// public delivery state already says shown/speech. Preserve audio state
    /// and capture the question/previous-answer relation at this first display.
    pub(super) fn acknowledge_existing_whole_display(
        &self,
        session: &Value,
        turn: &Value,
    ) -> Result<()> {
        let tid = s(turn, "turn_id");
        let inserted = self.db.execute(
            "INSERT OR IGNORE INTO tutor_context_whole_displays(turn_id,learner_id,session_id,generation)
             SELECT turn_id,learner_id,session_id,generation FROM turns WHERE turn_id=? AND role='assistant'
               AND content!='' AND status IN('shown','speech_started','speech_completed','speech_interrupted')
               AND NOT EXISTS(SELECT 1 FROM tutor_streams WHERE turn_id=?)",params![tid,tid])?;
        if inserted != 0 {
            self.db.execute(
                "INSERT OR IGNORE INTO learner_answer_shown_turns(turn_id,sequence,question_event_id,preceding_answer_id)
                 SELECT t.turn_id,-1,c.question_event_id,(SELECT a.answer_event_id FROM learner_answer_records a
                     WHERE a.question_event_id=c.question_event_id ORDER BY a.rowid DESC LIMIT 1)
                 FROM turns t JOIN json_each(t.evidence) e
                 JOIN learner_answer_citations c ON c.source_id=e.value AND c.learner_id=t.learner_id AND c.session_id=t.session_id
                 WHERE t.turn_id=?",[tid])?;
            let mut state = session["state"].clone();
            if state["last_delivered_turn_id"] != tid
                || state["last_delivered_hint"] != turn["content"]
            {
                state["last_delivered_turn_id"] = json!(tid);
                state["last_delivered_hint"] = turn["content"].clone();
                self.checkpoint(s(session, "session_id"), &state)?;
            }
        }
        Ok(())
    }

    /// A legacy scalar with no turn ID still needs a matching delivered reply.
    pub(crate) fn delivered_context_hint_available(
        &self,
        lid: &str,
        sid: &str,
        turn_id: &str,
        text: &str,
    ) -> Result<bool> {
        if text.is_empty() {
            return Ok(false);
        }
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM tutor_context_delivered_turns WHERE learner_id=?1 AND session_id=?2 AND role='assistant'
              AND (?3='' OR turn_id=?3) AND content=?4 AND status IN('shown','speech_started','speech_completed','speech_interrupted'))",
            params![lid,sid,turn_id,text], |row| row.get(0))?)
    }

    /// Called with the final lexical or semantic request, before handing it to a provider.
    pub fn bind_tutor_context(&self, request: &Value) -> Result<()> {
        self.tx(|| {
            let rid=s(request,"request_id");
            let lid=s(request,"learner_id");
            let sid=s(request,"session_id");
            let context=&request["context"];
            let generation=request["generation"].as_i64().ok_or_else(||anyhow!("请求代次无效"))?;
            let epoch=context["learner_epoch"].as_i64().ok_or_else(||anyhow!("请求档案版本无效"))?;
            ensure!(!rid.is_empty() && context["namespace"]==self.namespace,"请求空间或标识不一致");
            let owner=self.one("SELECT s.activity_id,s.state FROM provider_runs r
                JOIN sessions s ON s.learner_id=r.learner_id AND s.session_id=r.session_id JOIN learners l ON l.learner_id=s.learner_id
                WHERE r.request_id=? AND r.learner_id=? AND r.session_id=? AND r.status='running' AND s.status!='finished'
                AND s.generation=? AND l.epoch=?",params![rid,lid,sid,generation,epoch])?.ok_or_else(||anyhow!("教学请求已失效或归属不符"))?;
            ensure!(owner["activity_id"]==context["activity_id"],"教学请求活动实例不符");
            let state:Value=serde_json::from_str(s(&owner,"state"))?;
            let chain = self.continuation_chain(sid)?;
            let mut allowed = HashSet::from([s(&owner,"activity_id").to_owned()]);
            for link in &chain { allowed.insert(s(link,"source_activity_id").to_owned()); }
            let mut required_ancestry = 0;
            let mut outside=BTreeSet::new();
            let mut inputs=BTreeMap::new();
            for compact in list(context,"slow_memory")? {
                let mid=s(compact,"memory_id");
                let evidence=self.memory_evidence(lid,mid)?;
                let memory=&evidence["memory"];
                ensure!(evidence["comparison_context"]["status"]!="unavailable"
                    && self.admitted_memory_evidence(&evidence,Some(&allowed))?, "请求引用了无权使用的摘要");
                for field in ["memory_id","kind","content","scope","source_type","activity_scope","status","source_event_ids"] {
                    ensure!(compact[field]==memory[field],"请求摘要内容或身份已变化");
                }
                ensure!(compact["activity_binding"]==evidence["activity_binding"],"请求摘要活动已变化");
                ensure!(compact["historical"]==true && compact["education_metadata"]==evidence["education_metadata"],
                    "请求摘要的证据等级已变化");
                let comparison=&evidence["comparison_context"];
                if comparison["status"]=="complete" {
                    let ids:Vec<_>=list(comparison,"items")?.iter().map(|item|s(item,"comparison_id")).collect();
                    ensure!(compact["comparison_context_status"]=="complete" && compact["comparison_context_ids"]==json!(ids),
                        "请求摘要的比较依据已变化");
                } else {
                    ensure!(compact["comparison_context_status"].is_null() && compact["comparison_context_ids"].is_null(),
                        "请求摘要含未核实的比较依据");
                }
                let mut versions=json!({});
                for link in list(&evidence,"source_links")? {
                    versions[s(link,"event_id")]=link["event_version"].clone();
                }
                ensure!(compact["source_event_versions"]==versions,"请求摘要来源版本已变化");
                if memory["scope"]=="cross_session_explicit" { outside.extend(strings(&memory["source_event_ids"])); }
                ensure!(inputs.insert(("memory",mid.to_owned()),(None,fingerprint(compact)?)).is_none(),"请求摘要重复");
            }
            // Older sessions may already contain externally sourced fields. Only
            // an actual persisted reference included by this context can justify it.
            let task=&context["task"];
            let mut task_sources=BTreeSet::new();
            let defaults = empty_state();
            for field in ["goal","stage","reported_result","pending_step","modules"] {
                let reference=&task["field_evidence"][field];
                if !reference.is_null() {
                    let sources = strings(&reference["source_event_ids"]);
                    ensure!(!sources.is_empty() && *reference==state["field_evidence"][field] && task[field]==state[field],
                        "活动状态证据已变化");
                    task_sources.extend(sources);
                } else {
                    let omitted_pending = field=="pending_step" && task.get(field).is_none()
                        && task["pending_step_needs_confirmation"]==true;
                    ensure!(task[field]==defaults[field] || omitted_pending, "活动状态缺少可核验的来源");
                }
            }
            let preferences=&task["session_preferences"];
            let sources=strings(&preferences["source_event_ids"]);
            if sources.is_empty() {
                ensure!(preferences.as_object().is_some_and(|p|p.is_empty())
                    && strings(&state["session_preferences"]["source_event_ids"]).is_empty(),
                    "请求中的活动偏好缺少可核验的来源");
            } else {
                ensure!(*preferences==state["session_preferences"],"本次偏好已变化");
                task_sources.extend(sources);
            }
            for attempt in task["attempts"].as_array().into_iter().flatten() {
                let reference=&attempt["source_event_ids"];
                let sources=strings(reference);
                let report=if attempt["report_reference"]=="task.reported_result" { &task["reported_result"] } else { &attempt["report"] };
                let live=state["attempts"].as_array().into_iter().flatten().any(|row|
                    row["source_event_ids"]==*reference && row["report"]==*report);
                ensure!(!sources.is_empty() && live,"本次尝试的来源已变化");
                task_sources.extend(sources);
            }
            outside.extend(task_sources.iter().cloned());
            if !outside.is_empty() {
                let original:Vec<_>=outside.iter().cloned().collect();
                for chunk in original.chunks(100) {
                    let projection=self.comparison_context_for_sources(lid,&self.source_events(lid,chunk)?)?;
                    for item in projection["items"].as_array().into_iter().flatten() {
                        outside.extend(list(item,"source_links")?.iter().map(|link|s(link,"event_id").to_owned()));
                    }
                }
            }
            let kind=self.session_activity_kind(sid)?;
            let mut current=false;
            for projected in list(context,"evidence")? {
                let eid=s(projected,"event_id");
                let row=self.source_events(lid,&[eid.to_owned()])?.pop().ok_or_else(||anyhow!("请求来源已失效"))?;
                let depth = if row["session_id"] == sid { Some(0) } else {
                    chain.iter().position(|link| link["source_session_id"] == row["session_id"]).map(|i| i+1)
                };
                // An old database can repeat an activity ID across distinct sessions.
                // Only an actual session in the selected chain or an explicitly
                // included state, comparison or preference source authorizes this row.
                ensure!(depth.is_some() || outside.contains(eid), "请求来源不属于授权活动");
                let relation = match depth { Some(0) => "current", Some(_) => "selected_ancestor", None => "outside_selected_chain" };
                ensure!(projected["session_relation"] == relation && projected["ancestor_depth"] == json!(depth),
                    "请求历史活动的续做授权已变化");
                required_ancestry = required_ancestry.max(depth.unwrap_or(0));
                for field in ["event_kind","event_version","event_status","source_type","session_id","activity_id"] {
                    ensure!(row[field]==projected[field],"请求来源版本或身份不一致");
                }
                if let Some(content)=projected.get("content") {
                    ensure!(*content==model_source_projection(&row)["content"],"请求中的原话已变化");
                }
                if eid==s(context,"current_user_event_id") {
                    ensure!(row["session_id"]==sid && row["content"]["text"]==context["user_input"] &&
                        (kind=="unknown" || matches!(s(&row,"event_kind"),"learner_statement"|"learner_answer")),"本次输入来源不一致");
                    current=true;
                }
                ensure!(inputs.insert(("event",eid.to_owned()),(row["event_version"].as_i64(),fingerprint(projected)?)).is_none(),"请求来源重复");
            }
            ensure!(task_sources.into_iter().all(|id| inputs.contains_key(&("event",id))),
                "请求中的活动状态缺少实际采用的来源");
            if !context["comparison_contexts"].is_null() {
                let mut seen = BTreeSet::new();
                for item in list(context,"comparison_contexts")? {
                    let links = list(item,"source_links")?;
                    let first = links.first().ok_or_else(|| anyhow!("比较记录缺少来源"))?;
                    let sources = self.source_events(lid, &[s(first,"event_id").to_owned()])?;
                    let live = self.comparison_context_for_sources(lid,&sources)?;
                    ensure!(seen.insert(s(item,"comparison_id")) && live["status"]=="complete"
                        && list(&live,"items")?.contains(item) && links.iter().all(|link|
                            inputs.get(&("event",s(link,"event_id").to_owned())).is_some_and(|(version,_)|
                                *version==link["event_version"].as_i64())),
                        "请求比较背景或引用来源已变化");
                }
            }
            if let Some(recall) = context.get("activity_recall") {
                let rows=recall.as_array().filter(|rows|!rows.is_empty() && rows.len()<=4)
                    .ok_or_else(||anyhow!("请求活动回顾无效"))?;
                let depths=std::iter::once((sid.to_owned(),0)).chain(chain.iter().take(4).enumerate()
                    .map(|(i,link)|(s(link,"source_session_id").to_owned(),i+1))).collect();
                let actual=self.selected_recall_items(lid,s(context,"current_user_event_id"),&depths)?;
                let mut seen=BTreeSet::new();
                for row in rows {
                    let eid=s(row,"source_event_id");
                    ensure!(seen.insert((s(row,"kind"),s(row,"subject"))) && actual.contains(row)
                        && inputs.get(&("event",eid.to_owned())).is_some_and(|(v,_)|*v==row["source_version"].as_i64()),
                        "请求中的作品名、观察或计划已变化");
                    for link in row["name_lineage"].as_array().into_iter().flatten() {
                        ensure!(inputs.get(&("event",s(link,"event_id").to_owned())).is_some_and(|(v,_)|
                            *v==link["event_version"].as_i64()),"更名缺少所引用的已核实原话");
                    }
                }
            }
            let continuation = &context["continuation"];
            if !continuation.is_null() {
                let original = self.session_continuation(sid)?;
                ensure!(original.is_object(), "续做活动已失效");
                let compact = continuation["summaries_omitted_for_budget"] == true;
                for field in ["client_submission_id","source_session_id","source_activity_id","source_activity_kind",
                    "historical","requires_inventory_confirmation"] {
                    ensure!(continuation[field] == original[field], "请求采用的续做身份已变化");
                }
                if !compact {
                    for field in ["selection_event_id","selection_event_version","ancestor_count","goal","pending_step","pending_resolution"] {
                        ensure!(continuation[field] == original[field], "请求采用的续做记录已变化");
                    }
                    // The full projection discloses the actual ancestor count.
                    required_ancestry = chain.len();
                } else {
                    required_ancestry = required_ancestry.max(1);
                }
            }
            // These are actual authorization inputs, even when a budgeted
            // context omits the selection event's words from the model prompt.
            for link in chain.iter().take(required_ancestry) {
                let eid = s(link,"selection_event_id").to_owned();
                inputs.entry(("event",eid.clone())).or_insert((link["selection_event_version"].as_i64(),
                    fingerprint(&json!(["continuation_authorization",eid,link["selection_event_version"]]))?));
            }
            ensure!(current,"教学请求缺少本次输入来源");
            ensure!(self.one("SELECT 1 FROM turns t WHERE t.learner_id=? AND t.session_id=? AND t.request_id=?
                AND t.generation=? AND t.role='user' AND t.content=? AND EXISTS
                (SELECT 1 FROM json_each(t.evidence) WHERE value=?)",
                params![lid,sid,rid,generation,s(context,"user_input"),s(context,"current_user_event_id")])?.is_some(),
                "教学请求与实际提交回合不符");
            let answer=&context["learning_answer"];
            if answer["status"]=="verified" {
                let aid=s(answer,"event_id");
                ensure!(aid==s(context,"current_user_event_id"),"本次作答身份不符");
                let mut current=self.learner_answer_evidence(lid,sid,aid)?;
                current["status"]=json!("verified");
                current.as_object_mut().unwrap().remove("answer_text");
                current["answer_content_reference"]=json!({"path":"user_input","verbatim":true});
                ensure!(current==*answer,"教学请求中的作答关系已失效");
                inputs.insert(("answer",aid.to_owned()),(answer["event_version"].as_i64(),fingerprint(answer)?));
            }
            for compact in list(context,"slow_memory")? {
                ensure!(strings(&compact["source_event_ids"]).into_iter().all(|id|inputs.contains_key(&("event",id))),
                    "请求摘要缺少已核实的原始来源");
            }
            for turn in list(context,"recent_delivered_dialogue")? {
                let tid=s(turn,"turn_id");
                let text=if turn["text_reference"]=="task.last_delivered_hint" {s(task,"last_delivered_hint")} else {s(turn,"text")};
                self.verify_context_turn(lid,sid,tid,s(turn,"role"),s(turn,"delivery"),text)?;
                ensure!(inputs.insert(("turn",tid.to_owned()),(None,fingerprint(&json!([tid,text]))?)).is_none(),"请求对话回合重复");
            }
            if answer["status"]=="verified" && answer["hint"].is_object() {
                // learner_answer_evidence verified the exact displayed whole
                // turn or segment even if it falls outside recent dialogue.
                let hint=&answer["hint"];
                let tid=s(hint,"turn_id");
                ensure!(!tid.is_empty(),"作答缺少提示回合");
                inputs.entry(("turn",tid.to_owned())).or_insert((None,fingerprint(hint)?));
            }
            let hint=s(task,"last_delivered_hint");
            if !hint.is_empty() {
                ensure!(s(&state,"last_delivered_hint")==hint,"请求显示提示已经变化");
                let tid=s(&state,"last_delivered_turn_id");
                ensure!(s(task,"last_delivered_turn_id")==tid,"请求提示的显示回合已变化");
                if tid.is_empty() {
                    let witnesses = self.forget_impact_rows("SELECT turn_id FROM tutor_context_delivered_turns WHERE learner_id=? AND session_id=? AND role='assistant' AND content=?
                        AND status IN('shown','speech_started','speech_completed','speech_interrupted') ORDER BY turn_id",
                        params![lid,sid,hint])?;
                    ensure!(!witnesses.is_empty(),"旧提示缺少真实交付记录");
                    for witness in witnesses {
                        let id=s(&witness,"turn_id").to_owned();
                        inputs.insert(("legacy_hint",id.clone()),(None,fingerprint(&json!([id,hint]))?));
                    }
                } else {
                    self.verify_context_turn(lid,sid,tid,"assistant","",hint)?;
                    inputs.entry(("turn",tid.to_owned())).or_insert((None,fingerprint(&json!([tid,hint]))?));
                }
            }
            let snapshot=fingerprint(request)?;
            if let Some(existing)=self.one("SELECT * FROM tutor_request_contexts WHERE request_id=?",[rid])? {
                ensure!(existing["namespace"]==self.namespace && existing["learner_id"]==lid && existing["session_id"]==sid
                    && existing["generation"]==generation && existing["learner_epoch"]==epoch && existing["snapshot_digest"]==snapshot,
                    "同一教学请求不可绑定不同上下文");
                return Ok(());
            }
            self.db.execute("INSERT INTO tutor_request_contexts VALUES(?,?,?,?,?,?,?)",
                params![rid,self.namespace,lid,sid,generation,epoch,snapshot])?;
            for ((kind,id),(version,hash)) in inputs {
                self.db.execute("INSERT INTO tutor_request_context_inputs VALUES(?,?,?,?,?,?,?)",
                    params![rid,self.namespace,lid,kind,id,version,hash])?;
            }
            Ok(())
        })
    }

    fn verify_context_turn(
        &self,
        lid: &str,
        sid: &str,
        tid: &str,
        role: &str,
        status: &str,
        text: &str,
    ) -> Result<()> {
        ensure!(self.one("SELECT 1 FROM tutor_context_delivered_turns WHERE learner_id=? AND session_id=? AND turn_id=? AND role=? AND content=?
            AND status IN('shown','speech_started','speech_completed','speech_interrupted') AND (?6='' OR status=?6)",
            params![lid,sid,tid,role,text,status])?.is_some(),"请求引用的已显示回合已变化");
        Ok(())
    }
}
