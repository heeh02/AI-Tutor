//! Current task fields and learning answers with live source and delivery checks.
use super::{ContextSources, append_evidence, comparison, fetch, fits, source};
use crate::store::{s, strings};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

impl ContextSources<'_> {
    pub(super) fn project_task(
        &self,
        session: &Value,
        kind: &str,
    ) -> Result<(Value, &'static str)> {
        let ContextSources {
            store, lid, sid, ..
        } = *self;
        let state = &session["state"];
        let mut task = json!({});
        for key in [
            "goal",
            "stage",
            "reported_result",
            "pending_step",
            "modules",
            "modules_source",
            "requires_inventory_confirmation",
            "session_preferences",
            "last_delivered_hint",
        ] {
            if let Some(value) = state.get(key) {
                task[key] = value.clone();
            }
        }
        let hint_id = s(state, "last_delivered_turn_id");
        let hint_available = store.delivered_context_hint_available(
            lid,
            sid,
            hint_id,
            s(state, "last_delivered_hint"),
        )?;
        if !hint_available {
            task["last_delivered_hint"] = json!("");
        } else if let Some(phase) = store.delivered_tutor_stream_phase(lid, hint_id)? {
            task["last_delivered_reply_complete"] = json!(phase == "completed");
            task["last_delivered_stream_phase"] = json!(phase);
        }
        if hint_available && !hint_id.is_empty() && !s(&task, "last_delivered_hint").is_empty() {
            task["last_delivered_turn_id"] = json!(hint_id);
        }
        task["field_evidence"] = json!({});
        if let Some(fields) = state["field_evidence"].as_object() {
            for (field, value) in fields {
                if [
                    "goal",
                    "stage",
                    "reported_result",
                    "pending_step",
                    "modules",
                ]
                .contains(&field.as_str())
                    && !strings(&value["source_event_ids"]).is_empty()
                {
                    task["field_evidence"][field] = value.clone();
                }
            }
        }
        for field in ["goal", "stage", "reported_result", "pending_step"] {
            let key = format!("{field}_source");
            if let Some(value) = state.get(&key) {
                task[&key] = value.clone();
            }
        }
        // Older checkpoints could contain model wording without any retained
        // source. Preserve the local record, but do not promote that text to a
        // learner fact or use it as a recall query. Default UI workflow state is
        // explicitly application state, never an observation of learning progress.
        let defaults = crate::store::empty_state();
        let mut unknown = Vec::new();
        for field in [
            "goal",
            "stage",
            "reported_result",
            "pending_step",
            "modules",
        ] {
            if task["field_evidence"][field].is_null() {
                if task[field] != defaults[field] && !task[field].is_null() {
                    unknown.push(field);
                }
                task[field] = defaults[field].clone();
                task.as_object_mut()
                    .unwrap()
                    .remove(&format!("{field}_source"));
            }
        }
        if task["modules"].is_null() {
            task["modules_source"] = json!("unknown");
            task["requires_inventory_confirmation"] = json!(true);
        }
        if strings(&task["session_preferences"]["source_event_ids"]).is_empty() {
            if task["session_preferences"]
                .as_object()
                .is_some_and(|p| !p.is_empty())
            {
                unknown.push("session_preferences");
            }
            task["session_preferences"] = json!({});
        }
        if !unknown.is_empty() {
            task["unverified_legacy_fields"] = json!(unknown);
        }
        // Resolve against live sources, not caller-supplied display metadata. Keep
        // the persisted original and dialogue intact; omit only the current claim.
        if store.pending_step_needs_confirmation(session)? {
            task.as_object_mut().unwrap().remove("pending_step");
            task.as_object_mut().unwrap().remove("pending_step_source");
            task["field_evidence"]
                .as_object_mut()
                .unwrap()
                .remove("pending_step");
            task["pending_step_needs_confirmation"] = json!(true);
        }
        task["attempts"] = json!([]);
        let physical_or_untyped = matches!(kind, "modular_rover" | "unknown");
        if !physical_or_untyped {
            task["requires_inventory_confirmation"] = json!(false);
        }
        let hardware_status = if !task["modules"].is_null() {
            "reported_only"
        } else if physical_or_untyped {
            "unknown"
        } else {
            "not_applicable"
        };
        Ok((task, hardware_status))
    }

    pub(super) fn add_required_evidence(&self, context: &mut Value) -> Result<()> {
        let ContextSources {
            store,
            lid,
            sid,
            session_depths,
        } = *self;
        let mut required = vec![];
        if let Some(fields) = context["task"]["field_evidence"].as_object() {
            for value in fields.values() {
                required.extend(strings(&value["source_event_ids"]));
            }
        }
        required.extend(strings(
            &context["task"]["session_preferences"]["source_event_ids"],
        ));
        let required_rows = fetch(store, lid, &required)?;
        ensure!(
            required.iter().all(|id| required_rows.contains_key(id)),
            "活动状态引用了无效来源"
        );
        let required_comparisons = store.comparison_context_for_sources(
            lid,
            &required_rows.values().cloned().collect::<Vec<_>>(),
        )?;
        for (id, row) in required_rows {
            let fields: Vec<_> = context["task"]["field_evidence"]
                .as_object()
                .unwrap()
                .iter()
                .filter(|(_, value)| strings(&value["source_event_ids"]).contains(&id))
                .map(|(field, _)| field.clone())
                .collect();
            append_evidence(
                context,
                source(
                    &row,
                    Some(
                        json!({"task_fields":fields,"verbatim":false,"meaning":"model-interpreted report; source retained locally"}),
                    ),
                    s(&row, "session_id") != sid,
                    session_depths,
                ),
            );
        }
        let binding = comparison::attach(
            store,
            lid,
            sid,
            context,
            &required_comparisons,
            session_depths,
        )?;
        comparison::bind(&mut context["task"], &binding);
        ensure!(
            fits(context),
            "完整输入与必要事实超过本机上下文上限；未截断事实，请缩短输入或开始新活动"
        );
        Ok(())
    }

    pub(super) fn add_learning_answer(
        &self,
        context: &mut Value,
        event: &Value,
        eid: &str,
    ) -> Result<()> {
        let ContextSources {
            store,
            lid,
            sid,
            session_depths,
        } = *self;
        if event["content"]["answer_record_version"] == 1 {
            // Raw answer words are independent evidence. Conditions such as a
            // shown hint come only from the currently valid relation graph.
            let mut trial = context.clone();
            let answer = match store.learner_answer_evidence(lid, sid, eid) {
                Ok(mut fact) => {
                    // Reply citation validation reads evidence, including when the original
                    // question or answer has fallen outside both recent-history windows.
                    for (field, path) in [
                        ("question", "learning_answer.question.text"),
                        ("previous_answer", "learning_answer.previous_answer.text"),
                    ] {
                        let Some(id) = fact[field]["event_id"].as_str() else {
                            continue;
                        };
                        let row = store
                            .source_events(lid, &[id.to_owned()])?
                            .pop()
                            .ok_or_else(|| anyhow::anyhow!("作答引用的来源已失效"))?;
                        ensure!(
                            row["session_id"] == sid
                                && row["event_version"] == fact[field]["event_version"],
                            "作答引用的来源或版本已变化"
                        );
                        append_evidence(
                            &mut trial,
                            source(
                                &row,
                                Some(json!({"path":path,"verbatim":true})),
                                false,
                                session_depths,
                            ),
                        );
                    }
                    fact["status"] = json!("verified");
                    fact.as_object_mut().unwrap().remove("answer_text");
                    fact["answer_content_reference"] = json!({"path":"user_input","verbatim":true});
                    fact
                }
                Err(_) => json!({"status":"unavailable","event_id":eid,"assessment":"ungraded"}),
            };
            trial["learning_answer"] = answer;
            if fits(&trial) {
                *context = trial;
            } else {
                context["learning_answer"] =
                    json!({"status":"omitted_budget","event_id":eid,"assessment":"ungraded"});
            }
        }
        Ok(())
    }
}
