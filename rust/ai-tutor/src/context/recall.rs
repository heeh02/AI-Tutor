//! Historical continuation and selected memories share the remaining whole-record budget.
use super::{
    ContextSources, add_selected_learner_words, append_evidence, comparison, count, fetch, fits,
    source,
};
use crate::store::{CandidateRanking, QueryEmbedding, s, strings};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::HashSet;

impl ContextSources<'_> {
    pub(super) fn add_continuation(&self, context: &mut Value) -> Result<()> {
        let ContextSources {
            store,
            lid,
            sid,
            session_depths,
        } = *self;
        let continuation = store.session_continuation(sid)?;
        if !continuation.is_null() {
            let mut trial = context.clone();
            trial["continuation"] = continuation.clone();
            let mut ids = vec![s(&continuation, "selection_event_id").to_owned()];
            for field in ["goal", "pending_step", "pending_resolution"] {
                ids.extend(strings(&continuation[field]["source_event_ids"]));
            }
            ids.sort();
            ids.dedup();
            let rows = fetch(store, lid, &ids)?;
            ensure!(rows.len() == ids.len(), "续做历史来源已失效");
            let resolution_ids: HashSet<_> =
                strings(&continuation["pending_resolution"]["source_event_ids"])
                    .into_iter()
                    .collect();
            for row in rows.values() {
                let reference = if resolution_ids.contains(s(row, "event_id")) {
                    None
                } else {
                    Some(json!({"path":"continuation","verbatim":false,
                    "meaning":"explicit selection and sourced historical goal/plan; not completed work or current hardware"}))
                };
                append_evidence(
                    &mut trial,
                    source(row, reference, s(row, "session_id") != sid, session_depths),
                );
            }
            let projection = store
                .comparison_context_for_sources(lid, &rows.values().cloned().collect::<Vec<_>>())?;
            let binding =
                comparison::attach(store, lid, sid, &mut trial, &projection, session_depths)?;
            comparison::bind(&mut trial["continuation"], &binding);
            if fits(&trial) {
                *context = trial;
            } else {
                // Keep the exact selected identity visible even if optional historical
                // summaries cannot fit beside required current facts.
                let mut compact = context.clone();
                compact["continuation"] = json!({"client_submission_id":continuation["client_submission_id"],
                    "source_session_id":continuation["source_session_id"],"source_activity_id":continuation["source_activity_id"],
                    "source_activity_kind":continuation["source_activity_kind"],"historical":true,
                    "requires_inventory_confirmation":continuation["requires_inventory_confirmation"],"summaries_omitted_for_budget":true});
                if fits(&compact) {
                    *context = compact;
                }
                count(context, "omitted_continuation", 1);
            }
            add_selected_learner_words(
                store,
                context,
                lid,
                s(&continuation, "source_session_id"),
                session_depths,
            )?;
        }
        Ok(())
    }

    pub(super) fn add_memories(
        &self,
        context: &mut Value,
        query: &str,
        semantic: Option<(QueryEmbedding<'_>, CandidateRanking)>,
    ) -> Result<()> {
        let ContextSources {
            store,
            lid,
            sid,
            session_depths,
        } = *self;
        let recalled = match semantic {
            Some((embedding, ranking)) => {
                // Explicit teaching preferences are instructions from the learner,
                // not topical facts to discard for a low cosine score. Keep their
                // live-source authorization and the original shared whole-record budget.
                let preferences = store.explicit_help_preferences_for_session(sid)?;
                let dense = store
                    .recall_candidates_for_session_ranked(sid, query, embedding, 5, ranking)?;
                let mut selected = Vec::new();
                let mut seen = HashSet::new();
                let mut remaining = 2400;
                for memory in preferences
                    .into_iter()
                    .chain(dense.into_iter().map(|candidate| candidate.memory))
                {
                    if selected.len() == 5 {
                        break;
                    }
                    let size = s(&memory, "content").chars().count();
                    let id = s(&memory, "memory_id").to_owned();
                    if size <= remaining && seen.insert(id) {
                        remaining -= size;
                        selected.push(memory);
                    }
                }
                selected
            }
            None => store.recall_for_session(sid, query, 5)?,
        };
        let mut omitted_memories = 0;
        for memory in recalled {
            ensure!(s(&memory, "learner_id") == lid, "召回包含其他学习者记录");
            let evidence = match store.memory_evidence(lid, s(&memory, "memory_id")) {
                Ok(value) => value,
                Err(_) => {
                    omitted_memories += 1;
                    continue;
                }
            };
            if evidence["comparison_context"]["status"] == "unavailable" {
                omitted_memories += 1;
                continue;
            }
            let mut compact = json!({"historical":true});
            for key in [
                "memory_id",
                "kind",
                "content",
                "source_type",
                "source_event_ids",
                "scope",
                "status",
                "activity_scope",
            ] {
                compact[key] = memory[key].clone();
            }
            compact["source_event_versions"] = json!({});
            compact["activity_binding"] = evidence["activity_binding"].clone();
            if evidence["education_metadata"].is_object() {
                compact["education_metadata"] = evidence["education_metadata"].clone();
            }
            for link in evidence["source_links"].as_array().into_iter().flatten() {
                compact["source_event_versions"][s(link, "event_id")] =
                    link["event_version"].clone();
            }
            let ids = strings(&compact["source_event_ids"]);
            let rows = fetch(store, lid, &ids)?;
            if ids.is_empty() || rows.len() != ids.iter().collect::<HashSet<_>>().len() {
                omitted_memories += 1;
                continue;
            }
            let mut trial = context.clone();
            let binding = comparison::attach(
                store,
                lid,
                sid,
                &mut trial,
                &evidence["comparison_context"],
                session_depths,
            )?;
            comparison::bind(&mut compact, &binding);
            trial["slow_memory"]
                .as_array_mut()
                .unwrap()
                .push(compact.clone());
            for row in rows.values() {
                append_evidence(
                    &mut trial,
                    source(
                        row,
                        Some(
                            json!({"memory_id":compact["memory_id"],"verbatim":false,"meaning":"historical summary, not current hardware"}),
                        ),
                        true,
                        session_depths,
                    ),
                );
            }
            if fits(&trial) {
                *context = trial
            } else {
                omitted_memories += 1
            }
        }
        count(context, "omitted_memories", omitted_memories);
        Ok(())
    }
}
