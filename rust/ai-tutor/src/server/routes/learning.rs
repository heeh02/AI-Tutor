//! Activity selection, reported events and learning evidence contracts.
use super::super::{Workstation, allowed_keys, text};
use crate::store::s;
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ForgetPreviewV1 {
    identity: crate::store::AnswerIdentity,
    mode: String,
    target_id: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ForgetCommitV1 {
    identity: crate::store::AnswerIdentity,
    mode: String,
    target_id: String,
    learner_epoch: i64,
    preview_digest: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CurrentQuestionV1 {
    identity: crate::store::AnswerIdentity,
}

pub(super) async fn dispatch(
    app: Arc<Workstation>,
    method: &str,
    route: &[&str],
    data: &Value,
) -> Result<Value> {
    match (method, route) {
        ("POST", ["activities", "start"]) => app.start_activity(data).await,
        ("POST", ["learning", "questions"]) => {
            if data.get("schema_version").is_some() {
                let intent =
                    serde_json::from_value::<crate::store::QuestionLifecycleV2>(data.clone())?;
                return app.apply_question_lifecycle_v2(&intent).await;
            }
            let intent = serde_json::from_value::<crate::store::QuestionIntent>(data.clone())?;
            app.record_learning_question(&intent).await
        }
        ("POST", ["learning", "questions", "current"]) => {
            let intent = serde_json::from_value::<CurrentQuestionV1>(data.clone())?;
            app.current_learning_question(&intent.identity).await
        }
        ("POST", ["learning", "answers"]) => {
            if data.get("schema_version").is_some() {
                let intent =
                    serde_json::from_value::<crate::store::AnswerSubmissionV2>(data.clone())?;
                return app.submit_answer_v2(&intent).await;
            }
            if data.get("contract_version").is_some() {
                return app.submit_voice_answer_v1(data).await;
            }
            let intent = serde_json::from_value::<crate::store::AnswerIntent>(data.clone())?;
            ensure!(
                matches!(intent.input, crate::store::AnswerInput::Typed {}),
                "语音作答需要服务端可验证的录音票据"
            );
            app.record_learner_answer(&intent).await
        }
        ("POST", ["learning", "forget", "preview"]) => {
            let intent = serde_json::from_value::<ForgetPreviewV1>(data.clone())?;
            app.preview_selective_forget(&intent.identity, &intent.mode, &intent.target_id)
                .await
        }
        ("POST", ["learning", "forget", "commit"]) => {
            if data.get("schema_version").is_some() {
                let intent = serde_json::from_value::<crate::store::ForgetConfirmationIntentV2>(
                    data.clone(),
                )?;
                return app.commit_forget_confirmation_v2(&intent).await;
            }
            let intent = serde_json::from_value::<ForgetCommitV1>(data.clone())?;
            app.commit_selective_forget(
                &intent.identity,
                &intent.mode,
                &intent.target_id,
                intent.learner_epoch,
                &intent.preview_digest,
            )
            .await
        }
        ("POST", ["learning", "submissions", "status"]) => {
            let query = serde_json::from_value::<crate::store::SubmissionLookupV2>(data.clone())?;
            app.submission_status_v2(&query).await
        }
        ("POST", ["learning", "forget", "status"]) => {
            let intent =
                serde_json::from_value::<crate::store::ForgetConfirmationIntentV2>(data.clone())?;
            app.forget_confirmation_status_v2(&intent).await
        }
        ("POST", ["learning", "questions", "history"]) => {
            let query = serde_json::from_value::<crate::store::QuestionHistoryV2>(data.clone())?;
            app.question_history_v2(&query).await
        }
        ("POST", ["learning", "questions", "detail"]) => {
            let query = serde_json::from_value::<crate::store::QuestionDetailV2>(data.clone())?;
            app.question_detail_v2(&query).await
        }
        ("POST", ["learning", "evidence"]) => {
            let query =
                serde_json::from_value::<crate::store::LearningEvidenceQueryV2>(data.clone())?;
            app.learning_evidence_v2(&query).await
        }
        ("POST", ["activities", aid, "events"]) => {
            allowed_keys(data, &["modules", "source_type", "report"])?;
            let _guard = app.control.lock().await;
            let current = app
                .current
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| anyhow!("请先选择档案"))?;
            let (ns, session) = app.writable(&current.1)?;
            ensure!(s(&session, "activity_id") == *aid, "活动已过期");
            let source = text(data, "source_type", 1, 30)?;
            ensure!(
                ["learner_report", "operator_confirmed", "simulated"].contains(&source),
                "未接入真实硬件"
            );
            ensure!(
                source != "simulated" || ns == "simulator",
                "请使用独立模拟档案"
            );
            let modules = if data["modules"].is_null() {
                None
            } else {
                let modules = data["modules"]
                    .as_array()
                    .ok_or_else(|| anyhow!("模块列表格式不正确"))?;
                ensure!(
                    modules.len() <= 4
                        && modules.iter().all(|m| m
                            .as_str()
                            .is_some_and(
                                |v| ["control", "motor", "distance", "light"].contains(&v)
                            )),
                    "模块值不符合协议"
                );
                Some(modules.clone())
            };
            ensure!(
                data["report"].as_str().unwrap_or("").chars().count() <= 1000,
                "报告过长"
            );
            app.cancel().await?;
            let stores = app.stores.lock().unwrap();
            let store = &stores[&ns];
            let kind = if data["report"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
            {
                "observation"
            } else {
                "learner_statement"
            };
            let event = store.record_education_event(
                s(&session, "learner_id"),
                &current.1,
                source,
                kind,
                data,
            )?;
            let eid = s(&event, "event_id").to_owned();
            let mut fast = store.session(&current.1)?["state"].clone();
            let origin = if ns == "simulator" {
                "simulated"
            } else {
                source
            };
            if let Some(modules) = modules {
                fast["modules"] = json!(modules);
                fast["modules_source"] = json!(origin);
                fast["requires_inventory_confirmation"] = json!(false);
                fast["field_evidence"]["modules"] =
                    json!({"source_event_ids":[eid],"hardware_verified":false});
            }
            if let Some(report) = data["report"]
                .as_str()
                .filter(|report| !report.trim().is_empty())
            {
                fast["reported_result"] = json!(report);
                fast["reported_result_source"] = json!(origin);
                fast["field_evidence"]["reported_result"] =
                    json!({"source_event_ids":[eid],"hardware_verified":false});
                let attempts = fast["attempts"]
                    .as_array_mut()
                    .ok_or_else(|| anyhow!("活动观察列表格式不正确"))?;
                attempts.push(json!({"report":report,"source_event_ids":[eid],"hardware_verified":false,"historical":false,"original_source_type":origin}));
                if attempts.len() > 12 {
                    attempts.drain(..attempts.len() - 12);
                }
            }
            store.checkpoint(&current.1, &fast)?;
            Ok(json!({"event_id":eid,"hardware_verified":false}))
        }
        _ => bail!("接口不存在"),
    }
}
