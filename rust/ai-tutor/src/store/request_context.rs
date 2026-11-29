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

impl Store {
    pub(super) fn migrate_tutor_request_contexts(&self) -> Result<()> {
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS tutor_request_contexts(
                request_id TEXT PRIMARY KEY, namespace TEXT NOT NULL, learner_id TEXT NOT NULL, session_id TEXT NOT NULL,
                generation INTEGER NOT NULL, learner_epoch INTEGER NOT NULL, snapshot_digest TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS tutor_request_context_inputs(
                request_id TEXT NOT NULL, namespace TEXT NOT NULL, learner_id TEXT NOT NULL,
                input_kind TEXT NOT NULL CHECK(input_kind IN('event','memory','turn','answer','legacy_hint')), input_id TEXT NOT NULL,
                event_version INTEGER, input_digest TEXT NOT NULL, PRIMARY KEY(request_id,input_kind,input_id));
             CREATE INDEX IF NOT EXISTS tutor_context_input ON tutor_request_context_inputs(namespace,learner_id,input_kind,input_id);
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
        let foreign: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM tutor_request_contexts WHERE namespace!=?1
            UNION ALL SELECT 1 FROM tutor_request_context_inputs WHERE namespace!=?1)",
            [&self.namespace],
            |row| row.get(0),
        )?;
        ensure!(!foreign, "请求上下文记录空间不一致");
        Ok(())
    }

    pub(super) fn clear_tutor_request_contexts(&self, lid: &str) -> Result<()> {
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
            let (_,allowed)=self.session_memory_activities(sid)?;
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
            for field in ["goal","stage","reported_result","pending_step","modules"] {
                let reference=&task["field_evidence"][field];
                if !reference.is_null() {
                    ensure!(*reference==state["field_evidence"][field] && task[field]==state[field],"活动状态证据已变化");
                    outside.extend(strings(&reference["source_event_ids"]));
                }
            }
            if !task["session_preferences"].is_null() {
                ensure!(task["session_preferences"]==state["session_preferences"],"本次偏好已变化");
                outside.extend(strings(&task["session_preferences"]["source_event_ids"]));
            }
            for attempt in task["attempts"].as_array().into_iter().flatten() {
                let reference=&attempt["source_event_ids"];
                let report=if attempt["report_reference"]=="task.reported_result" { &task["reported_result"] } else { &attempt["report"] };
                let live=state["attempts"].as_array().into_iter().flatten().any(|row|
                    row["source_event_ids"]==*reference && row["report"]==*report);
                ensure!(live,"本次尝试的来源已变化");
                outside.extend(strings(reference));
            }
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
                ensure!(allowed.contains(s(&row,"activity_id")) || outside.contains(eid), "请求来源不属于授权活动");
                for field in ["event_kind","event_version","event_status","source_type","session_id","activity_id"] {
                    ensure!(row[field]==projected[field],"请求来源版本或身份不一致");
                }
                if let Some(content)=projected.get("content") {
                    ensure!(*content==model_evidence_content(&row["content"]),"请求中的原话已变化");
                }
                if eid==s(context,"current_user_event_id") {
                    ensure!(row["session_id"]==sid && row["content"]["text"]==context["user_input"] &&
                        (kind=="unknown" || matches!(s(&row,"event_kind"),"learner_statement"|"learner_answer")),"本次输入来源不一致");
                    current=true;
                }
                ensure!(inputs.insert(("event",eid.to_owned()),(row["event_version"].as_i64(),fingerprint(projected)?)).is_none(),"请求来源重复");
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
                    for witness in self.rows("SELECT turn_id FROM turns WHERE learner_id=? AND session_id=? AND role='assistant' AND content=?
                        AND status IN('shown','speech_started','speech_completed','speech_interrupted') ORDER BY turn_id",
                        params![lid,sid,hint])? {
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
        ensure!(self.one("SELECT 1 FROM turns WHERE learner_id=? AND session_id=? AND turn_id=? AND role=? AND content=?
            AND status IN('shown','speech_started','speech_completed','speech_interrupted') AND (?6='' OR status=?6)",
            params![lid,sid,tid,role,text,status])?.is_some(),"请求引用的已显示回合已变化");
        Ok(())
    }
}
