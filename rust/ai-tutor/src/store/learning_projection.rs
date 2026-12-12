//! Readable learning-process evidence. A report is not an assessed capability.
use super::*;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearningEvidenceQueryV2 {
    pub schema_version: u32,
    pub identity: AnswerIdentity,
    pub before: Option<i64>,
    pub limit: u32,
}

impl Store {
    /// Parent-authorized history across this learner's activities. It does not
    /// expand the teaching model's current/ancestor/preference recall scope.
    pub fn learning_evidence_page(&self, query: &LearningEvidenceQueryV2) -> Result<Value> {
        self.tx(|| {
            ensure!(query.schema_version == 2 && (1..=32).contains(&query.limit)
                && query.before.is_none_or(|cursor|cursor>0), "invalid_learning_evidence_query");
            let id=&query.identity;
            ensure!(id.namespace==self.namespace && self.learner(&id.learner_id)?["epoch"]==id.learner_epoch,
                "learning_evidence_scope_changed");
            let session=self.session(&id.session_id)?;
            ensure!(session["learner_id"]==id.learner_id && session["activity_id"]==id.activity_id
                && session["generation"]==id.generation,"learning_evidence_scope_changed");
            // Fetch one extra eligible row for keyset pagination; never scan all
            // learner history just to label a bounded page.
            let mut rows=self.rows("SELECT e.rowid AS cursor,e.event_id,m.supersedes_event_id FROM events e
                JOIN education_event_meta m ON m.event_id=e.event_id AND m.learner_id=e.learner_id AND m.session_id=e.session_id
                JOIN sessions s ON s.session_id=e.session_id AND s.learner_id=e.learner_id
                WHERE e.learner_id=?1 AND m.namespace=?2 AND m.status='active'
                    AND m.kind IN('learner_statement','learner_answer','observation','correction','legacy_report')
                    AND e.source_type IN('learner_report','operator_confirmed','simulated')
                    AND (?2='simulator' OR (e.source_type!='simulated' AND COALESCE(json_extract(e.content,'$.synthetic_fixture'),0)!=1))
                    AND (?3 IS NULL OR e.rowid<?3) ORDER BY e.rowid DESC LIMIT ?4",
                params![id.learner_id,self.namespace,query.before,query.limit+1])?;
            let has_more=rows.len()>query.limit as usize;
            rows.truncate(query.limit as usize);
            let next_before=if has_more {rows.last().map(|r|r["cursor"].clone())} else {None};
            let mut records=Vec::new();
            let mut repeats:BTreeMap<(String,String),Vec<Value>>=BTreeMap::new();
            for row in rows {
                let eid=s(&row,"event_id");
                let source=self.source_events(&id.learner_id,&[eid.into()])?.pop()
                    .ok_or_else(||anyhow!("learning_evidence_source_unavailable"))?;
                let content=&source["content"];
                let words=content["text"].as_str().or_else(||content["report"].as_str()).unwrap_or("");
                let sid=s(&source,"session_id");
                let mut record=json!({"event_id":eid,"event_version":source["event_version"],
                    "session_id":sid,"activity_id":source["activity_id"],"activity_kind":self.session_activity_kind(sid)?,
                    "recorded_at":source["created_at"],"source_type":source["source_type"],
                    "event_kind":source["event_kind"],"text":words,"support_level":"unknown",
                    "assessment":{"status":"ungraded","grading_source":null},
                    "interpretation_status":"source_record","synthetic":self.namespace=="simulator",
                    "source_refs":[{"event_id":eid,"event_version":source["event_version"]}]});
                record["evidence_kind"]=json!(match s(&source,"event_kind") {
                    "learner_statement"=>"child_report",
                    "observation"=>"observation_report",
                    "correction"=>"source_correction",
                    "learner_answer"=>"legacy_answer",
                    _=>"historical_report",
                });
                if source["event_kind"]=="learner_answer" && content["answer_record_version"]==1 {
                    match self.learner_answer_evidence(&id.learner_id,sid,eid) {
                        Ok(fact)=> {
                            let category=match s(&fact,"revision_kind") {
                                "transcript_correction"=>"transcript_correction",
                                "knowledge_revision" if fact["support_level"]=="hinted"=>"answer_revised_after_displayed_hint",
                                "knowledge_revision"=>"revised_answer",
                                _ if fact["support_level"]=="hinted"=>"answer_with_displayed_hint",
                                _=>"direct_answer",
                            };
                            record["evidence_kind"]=json!(category);
                            record["interpretation_status"]=json!("verified_links");
                            record["support_level"]=fact["support_level"].clone();
                            record["answer"]=fact;
                        }
                        Err(_)=> {
                            // The raw answer is independently still a fact. Do
                            // not recover removed question/hint text from a cache.
                            record["evidence_kind"]=json!("answer_with_unavailable_context");
                            record["interpretation_status"]=json!("dependency_unavailable");
                        }
                    }
                }
                if source["event_kind"]=="correction" {
                    record["supersedes_event_id"]=row["supersedes_event_id"].clone();
                }
                if source["event_kind"]=="observation" && !words.trim().is_empty()
                    && source["created_at"].as_str().is_some_and(|time| chrono::DateTime::parse_from_rfc3339(time).is_ok()) {
                    repeats.entry((sid.into(),words.into())).or_default().push(json!({
                        "event_id":eid,"event_version":source["event_version"],"recorded_at":source["created_at"]}));
                }
                records.push(record);
            }
            let groups:Vec<_>=repeats.into_values().filter(|items| {
                let times:HashSet<_>=items.iter().filter_map(|i|i["recorded_at"].as_str())
                    .filter_map(|time|chrono::DateTime::parse_from_rfc3339(time).ok())
                    .map(|time|time.with_timezone(&Utc)).collect();
                items.len()>1 && times.len()>1
            }).map(|items|json!({"evidence_kind":"repeated_observation_report",
                "source_refs":items,"same_reported_words":true,
                "interpretation":"repeated_wording_only","independent_observation":"unverified",
                "learning_trend":"unassessed"})).collect();
            Ok(json!({"schema_version":2,"identity":id,"records":records,
                "repeated_observation_groups":groups,"groups_scope":"returned_page",
                "has_more":has_more,"next_before":next_before,
                "demonstrations":self.demonstration_evidence_page(query)?,
                "ability_assessment":"not_inferred","help_evidence_gap":"unknown_does_not_mean_independent"}))
        })
    }

    /// The v2 UI validates every item of its original records array. Page the
    /// versioned extension from the same event ledger with an independent cursor.
    fn demonstration_evidence_page(&self, query: &LearningEvidenceQueryV2) -> Result<Value> {
        let lid = &query.identity.learner_id;
        let mut rows=self.rows("SELECT e.rowid AS cursor,e.event_id FROM events e INDEXED BY scene_demonstration_event_cursor
            JOIN education_event_meta m ON m.event_id=e.event_id AND m.learner_id=e.learner_id AND m.session_id=e.session_id
            JOIN sessions s ON s.session_id=e.session_id AND s.learner_id=e.learner_id
            WHERE e.learner_id=?1 AND e.event_id GLOB 'event_scene_*' AND m.namespace=?2 AND m.status='active' AND m.kind='companion_demonstration'
                AND e.source_type=CASE ?2 WHEN 'real' THEN 'core_scene_execution' ELSE 'simulated' END
                AND (?2='simulator' OR COALESCE(json_extract(e.content,'$.synthetic_fixture'),0)!=1)
                AND e.rowid<=COALESCE(?3-1,9223372036854775807) ORDER BY e.rowid DESC LIMIT ?4",
            params![lid,self.namespace,query.before,query.limit+1])?;
        let has_more = rows.len() > query.limit as usize;
        rows.truncate(query.limit as usize);
        let next_before = if has_more {
            rows.last().map(|r| &r["cursor"])
        } else {
            None
        };
        let mut records = Vec::with_capacity(rows.len());
        for row in &rows {
            let eid = s(row, "event_id");
            let source = self
                .source_events(lid, &[eid.into()])?
                .pop()
                .ok_or_else(|| anyhow!("demonstration_source_unavailable"))?;
            ensure!(
                Self::demonstration_context_fact(&source).is_some(),
                "demonstration_source_unavailable"
            );
            records.push(json!({"event_id":eid,"event_version":source["event_version"],
                "session_id":source["session_id"],"activity_id":source["activity_id"],"activity_kind":self.session_activity_kind(s(&source,"session_id"))?,
                "recorded_at":source["created_at"],"source_type":source["source_type"],"event_kind":source["event_kind"],
                "assessment":{"status":"ungraded","grading_source":null},"synthetic":self.namespace=="simulator",
                "source_refs":[{"event_id":eid,"event_version":source["event_version"]}],"fact_subject":"virtual_companion",
                "evidence_kind":"virtual_demonstration","interpretation_status":"verified_execution",
                "demonstration":source["content"],"links":self.demonstration_links_for_report(&source)?}));
        }
        Ok(
            json!({"schema_version":1,"records":records,"has_more":has_more,"next_before":next_before}),
        )
    }
}
