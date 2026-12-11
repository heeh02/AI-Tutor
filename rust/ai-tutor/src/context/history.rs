//! Budgeted attempts, acknowledged dialogue and remaining source events, in priority order.
use super::{
    ContextSources, append_evidence, comparison, count, fetch, fits, matches_input_source, source,
};
use crate::store::{s, strings};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::HashSet;

impl ContextSources<'_> {
    pub(super) fn add_attempts(&self, context: &mut Value, state: &Value) -> Result<()> {
        let ContextSources {
            store,
            lid,
            sid,
            session_depths,
        } = *self;
        let attempts = state["attempts"].as_array().cloned().unwrap_or_default();
        for attempt in attempts.iter().rev().take(3) {
            let ids = strings(&attempt["source_event_ids"]);
            let rows = fetch(store, lid, &ids)?;
            if ids.is_empty() || rows.len() != ids.iter().collect::<HashSet<_>>().len() {
                continue;
            }
            let mut trial = context.clone();
            let mut value = attempt.clone();
            let projection = store
                .comparison_context_for_sources(lid, &rows.values().cloned().collect::<Vec<_>>())?;
            if projection["status"] == "unavailable" {
                continue;
            }
            let binding =
                comparison::attach(store, lid, sid, &mut trial, &projection, session_depths)?;
            comparison::bind(&mut value, &binding);
            if value["report"] == context["task"]["reported_result"] {
                value.as_object_mut().unwrap().remove("report");
                value["report_reference"] = json!("task.reported_result");
            }
            trial["task"]["attempts"]
                .as_array_mut()
                .unwrap()
                .insert(0, value);
            for row in rows.values() {
                append_evidence(
                    &mut trial,
                    source(
                        row,
                        Some(json!({"attempt_source_ids":ids,"verbatim":false})),
                        s(row, "session_id") != sid,
                        session_depths,
                    ),
                );
            }
            if fits(&trial) {
                *context = trial
            } else {
                break;
            }
        }
        let attempts_included = context["task"]["attempts"].as_array().unwrap().len();
        count(
            context,
            "omitted_attempts",
            attempts.len() - attempts_included,
        );
        Ok(())
    }

    pub(super) fn add_dialogue(
        &self,
        context: &mut Value,
        session: &Value,
        eid: &str,
        kind: &str,
    ) -> Result<()> {
        let ContextSources {
            store,
            lid,
            sid,
            session_depths,
        } = *self;
        let turns: Vec<_> = session["turns"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|turn| {
                [
                    "shown",
                    "speech_started",
                    "speech_completed",
                    "speech_interrupted",
                ]
                .contains(&s(turn, "status"))
                    && s(turn, "learner_id") == lid
                    && s(turn, "session_id") == sid
                    && !(s(turn, "role") == "user"
                        && strings(&turn["evidence"]).contains(&eid.to_owned()))
            })
            .cloned()
            .collect();
        for turn in turns.iter().rev() {
            if store.one(
                "SELECT 1 FROM tutor_context_delivered_turns WHERE learner_id=? AND session_id=? AND turn_id=?
             AND role=? AND content=? AND status IN('shown','speech_started','speech_completed','speech_interrupted')",
                rusqlite::params![lid,sid,s(turn,"turn_id"),s(turn,"role"),s(turn,"content")],
            )?.is_none() {
                continue;
            }
            let mut value =
                json!({"turn_id":turn["turn_id"],"role":turn["role"],"delivery":turn["status"]});
            if turn["role"] == "assistant"
                && turn["teaching_route"]["thinking"] == "thinking_high"
                && turn["teaching_route"]["provider"] == "deepseek_v4_pro"
                && turn["stream_phase"] == "completed"
            {
                value["senior_teacher"] = json!(true);
            }
            if turn["delivery_mode"] == "segments" {
                value["stream_phase"] = turn["stream_phase"].clone();
                value["reply_complete"] = json!(turn["stream_phase"] == "completed");
                value["delivery_scope"] = json!(
                    "only_acknowledged_displayed_prefix; not_hardware_or_comprehension_evidence"
                );
            }
            if s(turn, "role") == "assistant"
                && turn["content"] == context["task"]["last_delivered_hint"]
            {
                value["text_reference"] = json!("task.last_delivered_hint")
            } else {
                value["text"] = turn["content"].clone()
            }
            let mut trial = context.clone();
            trial["recent_delivered_dialogue"]
                .as_array_mut()
                .unwrap()
                .insert(0, value);
            if s(turn, "role") == "user" {
                let mut rows = fetch(store, lid, &strings(&turn["evidence"]))?;
                if kind != "unknown" {
                    rows.retain(|_, row| matches_input_source(row, sid, kind, s(turn, "content")));
                    if rows.is_empty() {
                        continue;
                    }
                }
                for row in rows.values() {
                    append_evidence(
                        &mut trial,
                        source(
                            row,
                            Some(
                                json!({"turn_id":turn["turn_id"],"verbatim":row["content"]["text"]==turn["content"]}),
                            ),
                            s(row, "session_id") != sid,
                            session_depths,
                        ),
                    );
                }
            }
            if trial["recent_delivered_dialogue"].as_array().unwrap().len() > 8 || !fits(&trial) {
                break;
            }
            *context = trial;
        }
        let history_included = context["recent_delivered_dialogue"]
            .as_array()
            .unwrap()
            .len();
        count(context, "omitted_history", turns.len() - history_included);
        Ok(())
    }

    pub(super) fn add_recent_evidence(&self, context: &mut Value) -> Result<()> {
        let ContextSources {
            store,
            lid,
            sid,
            session_depths,
        } = *self;
        let recent = store.recent_evidence(sid)?;
        for row in recent.iter().rev() {
            if s(row, "learner_id") != lid
                || context["evidence"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["event_id"] == row["event_id"])
            {
                continue;
            }
            let mut trial = context.clone();
            append_evidence(&mut trial, source(row, None, false, session_depths));
            if fits(&trial) {
                *context = trial
            }
        }
        let included: HashSet<_> = context["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| s(r, "event_id").to_owned())
            .collect();
        count(
            context,
            "omitted_evidence",
            recent
                .iter()
                .filter(|r| s(r, "learner_id") == lid && !included.contains(s(r, "event_id")))
                .count(),
        );
        Ok(())
    }
}
