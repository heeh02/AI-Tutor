//! Workstation actions for explicit learner evidence and a confirmed forgetting preview.
use super::*;
use crate::store::{AnswerIdentity, AnswerIntent, ForgetConfirmationIntentV2, QuestionIntent};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Deserialize)]
struct AffectedTurn {
    session_id: String,
    request_id: String,
    generation: i64,
    turn_id: String,
    role: String,
}

#[derive(Deserialize)]
struct AffectedRequest {
    session_id: String,
    request_id: String,
    generation: i64,
}

#[derive(Deserialize)]
struct ConfirmedImpact {
    affected_turns: Vec<AffectedTurn>,
    tutor_streams: Vec<AffectedRequest>,
    affected_provider_requests: Vec<AffectedRequest>,
    #[serde(default)]
    submission_receipts: Vec<WithdrawnSubmission>,
    #[serde(default)]
    teaching_outbox: Vec<WithdrawnTeachingTask>,
}

#[derive(Deserialize)]
struct WithdrawnSubmission {
    request_id: String,
    session_id: String,
    activity_id: String,
}

#[derive(Deserialize)]
struct WithdrawnTeachingTask {
    request_id: String,
    session_id: String,
}

impl Workstation {
    // Caller holds control. Checking both DB identity and the operation in one
    // write transaction also closes the race with another Store connection.
    fn with_selected_evidence_store<T>(
        &self,
        identity: &AnswerIdentity,
        action: impl FnOnce(&Store) -> Result<T>,
    ) -> Result<T> {
        ensure!(!self.shutting_down.load(Ordering::SeqCst), "工作台正在关闭");
        ensure!(
            self.current
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|(ns, sid)| {
                    ns == &identity.namespace && sid == &identity.session_id
                }),
            "当前学习者或活动已切换"
        );
        let stores = self.stores.lock().unwrap();
        let store = stores
            .get(&identity.namespace)
            .ok_or_else(|| anyhow!("活动空间无效"))?;
        store.tx(|| {
            let session = store.session(&identity.session_id)?;
            ensure!(
                session["learner_id"] == identity.learner_id
                    && session["activity_id"] == identity.activity_id
                    && session["generation"] == identity.generation
                    && store.learner(&identity.learner_id)?["epoch"] == identity.learner_epoch,
                "活动、档案或代次已变化"
            );
            action(store)
        })
    }

    pub(crate) async fn current_learning_question(
        &self,
        identity: &AnswerIdentity,
    ) -> Result<Value> {
        let _guard = self.control.lock().await;
        self.with_selected_evidence_store(identity, |store| {
            store.current_learning_question(identity)
        })
    }

    pub(crate) async fn record_learning_question(&self, intent: &QuestionIntent) -> Result<Value> {
        let _guard = self.control.lock().await;
        let result = self.with_selected_evidence_store(&intent.identity, |store| {
            store.record_learning_question(intent)
        })?;
        self.notify("state.changed");
        Ok(result)
    }

    pub(crate) async fn record_learner_answer(&self, intent: &AnswerIntent) -> Result<Value> {
        let _guard = self.control.lock().await;
        let result = self.with_selected_evidence_store(&intent.identity, |store| {
            store.record_learner_answer(intent)
        })?;
        self.notify("state.changed");
        Ok(result)
    }

    pub(crate) async fn preview_selective_forget(
        &self,
        identity: &AnswerIdentity,
        mode: &str,
        target_id: &str,
    ) -> Result<Value> {
        let _guard = self.control.lock().await;
        let mut preview = self.with_selected_evidence_store(identity, |store| {
            store.preview_selective_forget(&identity.learner_id, mode, target_id)
        })?;
        preview["identity"] = json!(identity);
        Ok(preview)
    }

    pub(crate) async fn commit_selective_forget(
        &self,
        identity: &AnswerIdentity,
        mode: &str,
        target_id: &str,
        expected_epoch: i64,
        preview_digest: &str,
    ) -> Result<Value> {
        let _guard = self.control.lock().await;
        let (mut result, impact) = self.with_selected_evidence_store(identity, |store| {
            let result = store.commit_selective_forget(
                &identity.learner_id,
                mode,
                target_id,
                expected_epoch,
                preview_digest,
            )?;
            // Decode before the outer commit so a code/Store contract mismatch
            // cannot leave a committed operation reported as a failed write.
            let impact = serde_json::from_value::<ConfirmedImpact>(result["impact"].clone())?;
            Ok((result, impact))
        })?;
        result["identity"] = json!(identity);
        result["runtime_cleanup"] = self.retire_forgotten_work(identity, &impact).await;
        self.notify("memory.updated");
        self.notify("state.changed");
        Ok(result)
    }

    pub(crate) async fn forget_confirmation_status_v2(
        &self,
        intent: &ForgetConfirmationIntentV2,
    ) -> Result<Value> {
        let _guard = self.control.lock().await;
        self.with_recovery_evidence_snapshot(&intent.identity, |store| {
            store.lookup_forget_confirmation_v2(intent)
        })
    }

    pub(crate) async fn commit_forget_confirmation_v2(
        &self,
        intent: &ForgetConfirmationIntentV2,
    ) -> Result<Value> {
        let _guard = self.control.lock().await;
        let (mut receipt, cleanup) =
            self.with_recovery_evidence_store(&intent.identity, |store| {
                let receipt = store.commit_forget_confirmation_v2(intent)?;
                // Parse the versioned graph before COMMIT, and never reuse an old
                // cancellation list while replaying a completed confirmation.
                let cleanup = if receipt["replayed"] == true {
                    None
                } else {
                    Some(serde_json::from_value::<ConfirmedImpact>(
                        receipt["impact"].clone(),
                    )?)
                };
                Ok((receipt, cleanup))
            })?;
        if let Some(impact) = cleanup {
            receipt["runtime_cleanup"] =
                self.retire_forgotten_work(&intent.identity, &impact).await;
            self.notify("memory.updated");
            self.notify("state.changed");
        }
        Ok(receipt)
    }

    fn retire_withdrawn_scene_tasks(
        &self,
        identity: &AnswerIdentity,
        impact: &ConfirmedImpact,
    ) -> (Vec<String>, Vec<String>) {
        let mut retired = Vec::new();
        let mut errors = Vec::new();
        let requests: BTreeSet<_> = impact
            .submission_receipts
            .iter()
            .filter(|r| {
                r.session_id == identity.session_id && r.activity_id == identity.activity_id
            })
            .map(|r| &r.request_id)
            .chain(
                impact
                    .teaching_outbox
                    .iter()
                    .filter(|r| r.session_id == identity.session_id)
                    .map(|r| &r.request_id),
            )
            .collect();
        if requests.is_empty() {
            return (retired, errors);
        }
        let mut c1 = self.motion_execution.lock().unwrap();
        let mut scenes = self.motion_scenes.lock().unwrap();
        let Some(owner) = scenes.current_owner().cloned().filter(|o| {
            o.identity.namespace() == identity.namespace
                && o.identity.learner_id() == identity.learner_id
                && o.identity.session_id() == identity.session_id
                && o.identity.as_value()["learner_epoch"] == identity.learner_epoch
                && o.activity_id == identity.activity_id
        }) else {
            return (retired, errors);
        };
        for request_id in requests {
            let task = crate::companion::ActivitySceneCreate::task_id_for_opportunity(request_id);
            if scenes
                .activity_request(&owner, &task)
                .is_ok_and(|r| r.is_some_and(|r| &r.opportunity_id == request_id))
            {
                match scenes.cancel(&owner, &task, &mut c1, Instant::now()) {
                    Ok(view) if view["status"] == "cancelled" => retired.push(task),
                    Err(_) => errors.push(task),
                    _ => {}
                }
            }
        }
        (retired, errors)
    }

    // Store has already removed the affected rows and invalidated the recorded
    // generations. Target live handles only. A running task owns its final drain.
    async fn retire_forgotten_work(
        &self,
        identity: &AnswerIdentity,
        impact: &ConfirmedImpact,
    ) -> Value {
        let sid = &identity.session_id;
        let mut requests: BTreeSet<_> = impact
            .affected_provider_requests
            .iter()
            .filter(|request| &request.session_id == sid)
            .map(|request| (request.request_id.clone(), request.generation))
            .collect();
        let mut turns = BTreeSet::new();
        let mut playback_turns = BTreeSet::new();
        for turn in impact
            .affected_turns
            .iter()
            .filter(|turn| &turn.session_id == sid)
        {
            requests.insert((turn.request_id.clone(), turn.generation));
            turns.insert(turn.turn_id.clone());
            if turn.role == "assistant" {
                playback_turns.insert(turn.turn_id.clone());
            }
        }
        let streams: BTreeSet<_> = impact
            .tutor_streams
            .iter()
            .filter(|stream| &stream.session_id == sid)
            .map(|stream| (stream.request_id.clone(), stream.generation))
            .collect();
        requests.extend(streams.iter().cloned());
        let mut removed = BTreeSet::new();
        self.pending.lock().unwrap().retain(|turn_id, pending| {
            let matches = &pending.sid == sid
                && (turns.contains(turn_id)
                    || requests.contains(&(
                        s(&pending.reply, "request_id").to_owned(),
                        pending.generation,
                    )));
            if matches {
                removed.insert(turn_id.clone());
            }
            !matches
        });
        let mut signals = BTreeSet::new();
        {
            let running = self.running.lock().unwrap();
            for (rid, _) in requests
                .iter()
                .filter(|(_, generation)| *generation == identity.generation)
            {
                if let Some(run) = running.get(rid).filter(|run| &run.sid == sid) {
                    self.teaching_routes.revoke_request(rid);
                    if !run.cancellation.send_replace(true) {
                        self.bump_metric("cancelled");
                    }
                    signals.insert(rid.clone());
                }
            }
        }
        let (retired_scenes, scene_errors) = self.retire_withdrawn_scene_tasks(identity, impact);
        let before = self.audio.speech_epoch();
        let speech_retirement = self.retire_withdrawn_speech_locked(
            &identity.namespace,
            sid,
            &playback_turns,
            &streams,
        );
        for (rid, generation) in &requests {
            self.pause_voice_loop_reply(sid, rid, *generation, "evidence_withdrawn");
        }
        let after = self.audio.speech_epoch();
        let mut provider_requests = BTreeSet::new();
        let mut provider_errors = BTreeSet::new();
        for rid in &signals {
            if self.provider.cancel(rid).await.is_ok() {
                provider_requests.insert(rid);
            } else {
                provider_errors.insert(rid);
            }
        }
        json!({"pending_turn_ids_removed":removed,"running_request_ids_signalled":signals,
            "scene_tasks_cancelled":retired_scenes,"scene_cancel_errors":scene_errors,
            "provider_cancel_requested":provider_requests,"provider_cancel_errors":provider_errors,
            "segment_preemption_requested":streams,"speech_epoch_before":before,"speech_epoch_after":after,
            "speech_owner_checks":{"manual_turn_ids":playback_turns,"stream_requests":streams},"speech_owner_results":speech_retirement})
    }
}

#[cfg(test)]
#[path = "activity_evidence_tests.rs"]
mod tests;
