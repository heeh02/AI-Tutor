//! Recoverable input actions. The receipt is durable; provider execution is a
//! separate, claimed task and an ambiguous send is never automatically repeated.
use super::*;
use crate::store::{
    AnswerIdentity, AnswerSubmissionV2, ConfirmedInputSource, LearningEvidenceQueryV2,
    QuestionDetailV2, QuestionHistoryV2, QuestionLifecycleV2, SubmissionLookupV2,
    SubmissionOriginV2, TurnSubmissionV2,
};

#[derive(Debug)]
struct RecoveryConflict(&'static str);
impl std::fmt::Display for RecoveryConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for RecoveryConflict {}
fn conflict(code: &'static str) -> anyhow::Error {
    RecoveryConflict(code).into()
}

impl Workstation {
    /// The PM-owned route maps this body to 409; invalid wire DTOs remain 400.
    pub(crate) fn learning_recovery_conflict(error: &anyhow::Error) -> Option<Value> {
        error
            .downcast_ref::<RecoveryConflict>()
            .map(|e| json!({"schema_version":2,"code":e.0}))
            .or_else(|| Store::submission_conflict(error))
            .or_else(|| Store::selective_forget_repreview(error).cloned())
            .or_else(|| match error.to_string().as_str() {
                code @ ("voice_answer_question_stale" | "voice_answer_identity_stale") => {
                    Some(json!({"code":code,"detail":code}))
                }
                _ => None,
            })
    }

    // Caller holds control. Receipt reads retain the ORIGINAL generation; the
    // selected namespace, learner, activity and epoch must still be current.
    pub(super) fn with_recovery_evidence_store<T>(
        &self,
        identity: &AnswerIdentity,
        action: impl FnOnce(&Store) -> Result<T>,
    ) -> Result<T> {
        self.with_recovery_evidence_scope(identity, false, action)
    }

    pub(super) fn with_recovery_evidence_snapshot<T>(
        &self,
        identity: &AnswerIdentity,
        action: impl FnOnce(&Store) -> Result<T>,
    ) -> Result<T> {
        self.with_recovery_evidence_scope(identity, true, action)
    }

    fn with_recovery_evidence_scope<T>(
        &self,
        identity: &AnswerIdentity,
        readonly: bool,
        action: impl FnOnce(&Store) -> Result<T>,
    ) -> Result<T> {
        ensure!(
            !self.shutting_down.load(Ordering::SeqCst),
            conflict("workstation_closing")
        );
        ensure!(
            self.current.lock().unwrap().as_ref()
                == Some(&(identity.namespace.clone(), identity.session_id.clone())),
            conflict("submission_scope_unavailable")
        );
        let stores = self.stores.lock().unwrap();
        let store = stores
            .get(&identity.namespace)
            .ok_or_else(|| conflict("submission_scope_unavailable"))?;
        let scoped = || {
            // Status recovery must not depend on parsing unrelated checkpoints
            // or recalling old summaries. Resolve just the stable owner tuple.
            ensure!(
                store
                    .one(
                        "SELECT 1 FROM sessions s JOIN learners l ON l.learner_id=s.learner_id
                 WHERE s.session_id=? AND s.learner_id=? AND s.activity_id=? AND l.epoch=?",
                        rusqlite::params![
                            identity.session_id,
                            identity.learner_id,
                            identity.activity_id,
                            identity.learner_epoch
                        ],
                    )?
                    .is_some(),
                conflict("submission_scope_unavailable")
            );
            action(store)
        };
        if readonly {
            store.read_snapshot(scoped)
        } else {
            store.tx(scoped)
        }
    }

    fn verified_submission_source(
        &self,
        id: &AnswerIdentity,
        origin: &SubmissionOriginV2,
    ) -> Result<ConfirmedInputSource> {
        self.confirmed_turn_source(&id.session_id, Some(origin))
            .map_err(|_| conflict("recording_receipt_unavailable"))
    }

    pub(crate) async fn submission_status_v2(&self, lookup: &SubmissionLookupV2) -> Result<Value> {
        let _guard = self.control.lock().await;
        Ok(self
            .with_recovery_evidence_snapshot(&lookup.identity, |store| {
                store.lookup_submission(lookup)
            })?
            .unwrap_or_else(|| {
                json!({"schema_version":2,"status":"not_found",
                "client_submission_id":lookup.client_submission_id})
            }))
    }

    pub(crate) async fn submit_answer_v2(&self, intent: &AnswerSubmissionV2) -> Result<Value> {
        self.submit_bound_answer(intent, None).await
    }

    pub(crate) async fn submit_bound_answer(
        &self,
        intent: &AnswerSubmissionV2,
        voice_v1_digest: Option<&str>,
    ) -> Result<Value> {
        let _guard = self.control.lock().await;
        let (result, new_write) = self
            .with_recovery_evidence_store(&intent.identity, |store| {
                let receipt = store.commit_verified_answer(intent, voice_v1_digest, || {
                    ensure!(
                        self.audio.status()["recording"] != true,
                        conflict("recording_in_progress")
                    );
                    self.confirmed_answer_source(store, intent)
                        .map_err(|_| conflict("recording_receipt_unavailable"))
                })?;
                let fresh = receipt["replayed"] == false;
                if voice_v1_digest.is_none() {
                    return Ok((receipt, fresh));
                }
                ensure!(
                    receipt["status"] == "accepted",
                    conflict("voice_answer_receipt_unavailable")
                );
                let fact = store
                    .learner_answer_evidence(
                        &intent.identity.learner_id,
                        &intent.identity.session_id,
                        s(&receipt, "event_id"),
                    )
                    .map_err(|_| conflict("voice_answer_receipt_unavailable"))?;
                Ok((fact, fresh))
            })
            .map_err(|error| {
                if voice_v1_digest.is_some() {
                    let details = Self::learning_recovery_conflict(&error);
                    match details.as_ref().and_then(|v| v["code"].as_str()) {
                        Some("submission_generation_changed" | "submission_scope_unavailable") => {
                            return conflict("voice_answer_identity_stale");
                        }
                        Some("question_not_current" | "question_unavailable") => {
                            return conflict("voice_answer_question_stale");
                        }
                        Some("recording_receipt_used" | "recording_receipt_unavailable") => {
                            return conflict("voice_answer_ticket_stale");
                        }
                        Some("submission_payload_conflict") => {
                            return conflict("voice_answer_nonce_conflict");
                        }
                        Some("submission_source_unavailable") => {
                            return conflict("voice_answer_receipt_unavailable");
                        }
                        _ => {}
                    }
                }
                error
            })?;
        if new_write {
            self.consume_answer_recording(&intent.input_origin);
            self.notify("state.changed");
        }
        Ok(result)
    }

    pub(crate) async fn apply_question_lifecycle_v2(
        &self,
        intent: &QuestionLifecycleV2,
    ) -> Result<Value> {
        let _guard = self.control.lock().await;
        let result = self.with_recovery_evidence_store(&intent.identity, |store| {
            store.apply_question_lifecycle(intent)
        })?;
        self.notify("state.changed");
        Ok(result)
    }

    pub(crate) async fn question_history_v2(&self, query: &QuestionHistoryV2) -> Result<Value> {
        let _guard = self.control.lock().await;
        self.with_recovery_evidence_snapshot(&query.identity, |store| {
            store.list_question_history(query)
        })
    }

    pub(crate) async fn question_detail_v2(&self, query: &QuestionDetailV2) -> Result<Value> {
        let _guard = self.control.lock().await;
        self.with_recovery_evidence_snapshot(&query.identity, |store| {
            store.learning_question_detail(query)
        })
    }

    pub(crate) async fn learning_evidence_v2(
        &self,
        query: &LearningEvidenceQueryV2,
    ) -> Result<Value> {
        let _guard = self.control.lock().await;
        self.with_recovery_evidence_snapshot(&query.identity, |store| {
            store.learning_evidence_page(query)
        })
    }

    pub(crate) async fn submit_turn_v2(
        self: &Arc<Self>,
        intent: &TurnSubmissionV2,
    ) -> Result<Value> {
        let _guard = self.control.lock().await;
        // No cancellation, ticket consumption or external call on a retry.
        if let Some(receipt) = self.with_recovery_evidence_store(&intent.identity, |store| {
            store.replay_turn_submission(intent)
        })? {
            return Ok(receipt);
        }
        let id = &intent.identity;
        let (namespace, session) = self.writable(&id.session_id)?;
        ensure!(
            session["generation"] == id.generation,
            conflict("submission_generation_changed")
        );
        ensure!(
            self.audio.status()["recording"] != true,
            conflict("recording_in_progress")
        );
        // Keep the established local forgetting intent out of model traffic.
        // v2 clients use the explicit preview/confirmation control for erasure.
        ensure!(
            !regex::Regex::new(r"^\s*(请)?(忘记|忘掉|删除).+")?.is_match(&intent.text),
            conflict("local_action_required")
        );
        let source = self.verified_submission_source(id, &intent.input_origin)?;
        ensure!(
            self.last_input.lock().unwrap().elapsed() > Duration::from_millis(1500),
            conflict("submission_rate_limited")
        );
        let foreground = self.memory_worker.foreground();
        let prepared_scene = self.prepared_teaching_scene(id, &intent.text);
        self.cancel().await?;
        self.audio.discard_recording();
        let speech_epoch = (self.delivery_mode.segment_speech() && intent.auto_speak)
            .then(|| self.audio.reserve_speech_epoch());
        let (receipt, task) = self.with_recovery_evidence_store(id, |store| {
            let after_cancel = store.session(&id.session_id)?["generation"]
                .as_i64()
                .ok_or_else(|| conflict("submission_generation_changed"))?;
            let receipt = store.commit_turn_submission(intent, Some(after_cancel), source)?;
            if receipt["replayed"] == true {
                return Ok((receipt, None));
            }
            let rid = s(&receipt, "request_id");
            let eid = s(&receipt, "event_id");
            let generation = receipt["generation"]
                .as_i64()
                .ok_or_else(|| anyhow!("invalid_submission_receipt"))?;
            let learner = store.learner(&id.learner_id)?;
            let mut fast = store.session(&id.session_id)?["state"].clone();
            fast["latest_input"] = json!(intent.text);
            temporary_help_style::apply(&mut fast, &intent.text, eid);
            store.checkpoint(&id.session_id, &fast)?;
            let session = store.session(&id.session_id)?;
            let vision = self.camera.status();
            let context = build_context(store, &session, &learner, &intent.text, eid, &vision)?;
            let mut request = json!({"request_id":rid,"learner_id":id.learner_id,
                "session_id":id.session_id,"generation":generation,"context":context});
            if prepared_scene {
                request["_scene_submission"] = json!({"client_submission_id":intent.client_submission_id,
                    "original_generation":id.generation});
            }
            store.start_run(
                rid,
                &id.learner_id,
                &id.session_id,
                request.to_string().chars().count(),
            )?;
            if self.delivery_mode.segments() {
                store.create_tutor_stream_with_speech(
                    &id.session_id,
                    rid,
                    generation,
                    id.learner_epoch,
                    speech_epoch,
                    Some(&intent.client_submission_id),
                )?;
            }
            let token = store
                .claim_teaching_task(rid)?
                .ok_or_else(|| conflict("teaching_claim_unavailable"))?;
            let retrieval = self.local_memory.enabled_for(&namespace).then(|| {
                memory_retrieval::RetrievalBinding::capture(
                    &namespace,
                    &session,
                    &learner,
                    &intent.text,
                    eid,
                    vision,
                )
            });
            let mut receipt = store
                .lookup_submission(&SubmissionLookupV2 {
                    schema_version: 2,
                    identity: id.clone(),
                    client_submission_id: intent.client_submission_id.clone(),
                })?
                .ok_or_else(|| anyhow!("submission_receipt_missing"))?;
            receipt["replayed"] = json!(false);
            Ok((receipt, Some((request, token, retrieval))))
        })?;
        let Some((request, token, retrieval)) = task else {
            return Ok(receipt);
        };
        *self.last_input.lock().unwrap() = Instant::now();
        if let Some(epoch) = speech_epoch {
            self.register_segment_speech_locked(&namespace, &request, id.learner_epoch, epoch);
        }
        self.bump_metric("requests");
        let app = self.clone();
        let sid = id.session_id.clone();
        let epoch = id.learner_epoch;
        let rid = s(&request, "request_id").to_owned();
        let (cancellation, cancelled) = watch::channel(false);
        let (start, gate) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            if gate.await.is_ok() {
                app.run_submission_task(
                    namespace, sid, request, epoch, token, foreground, cancelled, retrieval,
                )
                .await;
            }
        });
        self.running.lock().unwrap().insert(
            rid,
            Running {
                sid: id.session_id.clone(),
                _task: task,
                cancellation,
            },
        );
        let _ = start.send(());
        self.notify("tutor.started");
        Ok(receipt)
    }

    async fn run_submission_task(
        self: Arc<Self>,
        ns: String,
        sid: String,
        mut request: Value,
        epoch: i64,
        token: String,
        foreground: ForegroundGuard,
        mut cancellation: watch::Receiver<bool>,
        retrieval: Option<memory_retrieval::RetrievalBinding>,
    ) {
        let rid = s(&request, "request_id").to_owned();
        let generation = request["generation"].as_i64().unwrap_or(-1);
        let ready = async {
            // The CAS binds the FINAL selected context, including optional
            // semantic retrieval, before the provider is allowed to run.
            self.bind_teaching_scene(&mut request, &mut cancellation).await;
            let prepared = self
                .prepare_memory_context(request, retrieval, &mut cancellation)
                .await?;
            let _control = self.control.lock().await;
            ensure!(
                !*cancellation.borrow() && !self.shutting_down.load(Ordering::SeqCst),
                conflict("teaching_cancelled")
            );
            ensure!(
                self.current.lock().unwrap().as_ref() == Some(&(ns.clone(), sid.clone())),
                conflict("submission_scope_unavailable")
            );
            self.stores.lock().unwrap()[&ns].begin_teaching_send(&prepared, &token)?;
            Ok::<_, anyhow::Error>(prepared)
        }
        .await;
        match ready {
            Ok(prepared) => {
                // Existing C policy, cancellation, delivery and speech owners
                // remain authoritative. A second context check closes withdrawal
                // between handoff and the provider call; it does not re-encode.
                self.clone()
                    .generate(
                        ns.clone(),
                        sid,
                        prepared,
                        epoch,
                        foreground,
                        cancellation,
                        None,
                    )
                    .await;
                let stores = self.stores.lock().unwrap();
                let store = &stores[&ns];
                let run = store.one(
                    "SELECT status FROM provider_runs WHERE request_id=?",
                    [&rid],
                );
                let outcome = match run
                    .as_ref()
                    .ok()
                    .and_then(|r| r.as_ref())
                    .map(|r| s(r, "status"))
                {
                    Some("completed") => "completed",
                    // After handoff, cancellation only proves that this caller
                    // stopped waiting. The provider may already have received the request.
                    _ => "unknown",
                };
                if let Err(error) = store.finish_teaching_task(&rid, &token, outcome) {
                    if Store::submission_conflict(&error).is_none() {
                        self.error(format!("teaching_receipt_write_failed: {error}"));
                    }
                }
                // generate's reply event can precede this durable transition.
                // Wake receipt readers after the final outbox observation too.
                self.notify("state.changed");
            }
            Err(error) => {
                let _control = self.control.lock().await;
                let phase = if *cancellation.borrow() {
                    "cancelled"
                } else {
                    "failed"
                };
                {
                    let stores = self.stores.lock().unwrap();
                    let store = &stores[&ns];
                    let _ = store.finish_teaching_task(&rid, &token, phase);
                    let _ = store.end_run(&rid, phase, 0);
                    if store
                        .session(&sid)
                        .is_ok_and(|s| s["generation"] == generation)
                    {
                        let _ = store
                            .set_status(&sid, if phase == "failed" { "error" } else { "idle" });
                    }
                    if self.delivery_mode.segments() {
                        let _ = store.fail_tutor_stream(
                            &sid,
                            &rid,
                            phase,
                            "submission_context_changed",
                        );
                    }
                }
                if self.delivery_mode.segments() {
                    self.fail_segment_speech_locked(&ns, &sid, &rid, "context_changed")
                        .await;
                }
                self.running.lock().unwrap().remove(&rid);
                if phase == "failed" {
                    self.bump_metric("failed");
                    self.error(error.to_string().chars().take(240).collect());
                }
                self.notify("state.changed");
            }
        }
    }
}

#[cfg(test)]
#[path = "activity_submission_tests.rs"]
pub(super) mod tests;
