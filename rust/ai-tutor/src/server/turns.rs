//! Active-session turn lifecycle from input confirmation through generation and acknowledged delivery.
use super::{
    Pending, Running, Workstation, memory_retrieval, recording, temporary_help_style, voice_loop,
};
use crate::{
    context::build_context,
    memory_worker::ForegroundGuard,
    store::{s, strings, uid},
    tutor::{apply_reply, validate_reply},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
use tokio::sync::watch;

impl Workstation {
    pub(super) async fn cancel(&self) -> Result<()> {
        self.pause_voice_loop(None, "manual_action");
        self.cancel_turn().await
    }
    pub(super) async fn cancel_turn(&self) -> Result<()> {
        self.invalidate_companion_execution_with_scene(
            &self.motion_execution,
            &self.motion_scenes,
            "preempted",
        );
        self.completed_transcript.lock().unwrap().take();
        let current = self.current.lock().unwrap().clone();
        if let Some((namespace, sid)) = &current {
            self.teaching_routes.revoke_session(sid);
            self.provider.cancel_motion_for_session(namespace, sid);
        }
        self.cancel_queued_memory_review();
        self.memory_worker.preempt();
        let _ = self.stop_playback_locked_reason("superseded").await;
        if let Some((namespace, sid)) = current {
            self.stores.lock().unwrap()[&namespace].bump(&sid, "idle")?;
            let cancelled: Vec<_> = {
                let running = self.running.lock().unwrap();
                running
                    .iter()
                    .filter(|(_, v)| v.sid == sid)
                    .map(|(id, run)| {
                        let first = !*run.cancellation.borrow();
                        let _ = run.cancellation.send(true);
                        (id.clone(), first)
                    })
                    .collect()
            };
            for (id, first) in cancelled {
                self.provider.cancel(&id).await?;
                // Keep the task registered while it drains provider cleanup.
                // Never await this server task while holding control: its final
                // stale-generation check also needs that lock.
                if first {
                    self.bump_metric("cancelled");
                }
            }
            self.pending.lock().unwrap().retain(|_, p| p.sid != sid);
        }
        Ok(())
    }
    pub(super) async fn select(&self, lid: &str, resume: bool) -> Result<Value> {
        let _foreground = self.memory_worker.foreground();
        self.ptz.stop();
        let _camera_guard = self.camera_control.lock().await;
        self.ptz.stop_and_wait().await;
        let _guard = self.control.lock().await;
        self.cancel().await?;
        self.audio.discard_recording();
        let namespace = self.owner(lid)?;
        let stores = self.stores.lock().unwrap();
        let store = &stores[&namespace];
        let existing = if resume {
            store.latest_session(lid)?
        } else {
            None
        };
        let mut session = match existing {
            Some(session) => session,
            None => store.create_session(lid)?,
        };
        let sid = s(&session, "session_id").to_owned();
        session["state"]["modules"] = Value::Null;
        session["state"]["modules_source"] = json!("unknown");
        session["state"]["requires_inventory_confirmation"] = json!(true);
        if let Some(e) = session["state"]["field_evidence"].as_object_mut() {
            e.remove("modules");
        }
        store.checkpoint(&sid, &session["state"])?;
        *self.current.lock().unwrap() = Some((namespace, sid.clone()));
        self.notify("state.changed");
        store.session(&sid)
    }
    pub(super) async fn submit_confirmed_turn(
        self: &Arc<Self>,
        sid: &str,
        text: &str,
        auto_speak: bool,
        client_submission_id: Option<&str>,
        expected_generation: Option<i64>,
        loop_tag: Option<&voice_loop::LoopTag>,
        recording_generation: Option<u64>,
        input_origin: Option<&recording::TurnInputOrigin>,
    ) -> Result<Value> {
        let _guard = self.control.lock().await;
        ensure!(!self.shutting_down.load(Ordering::SeqCst), "工作台正在关闭");
        let (ns, session) = self.writable(sid)?;
        recording::check_expected_generation(&session, expected_generation)?;
        ensure!(self.audio.status()["recording"] != true, "请先结束录音");
        ensure!(
            loop_tag.is_none() || input_origin.is_none(),
            "自动语音输入不可覆盖来源"
        );
        let mut loop_operation = None;
        if let Some(tag) = loop_tag {
            ensure!(expected_generation.is_some(), "自动发送缺少会话代次");
            self.begin_loop_submit(
                tag,
                sid,
                recording_generation,
                text,
                auto_speak,
                client_submission_id,
            )?;
            loop_operation = Some(self.loop_operation(tag));
        }
        // Resolve the server-owned recording receipt before cancellation retires
        // the old generation; never accept an original transcript from a client.
        let source = if loop_tag.is_some() {
            crate::store::ConfirmedInputSource::AsrConfirmed {
                transcript: text.to_owned(),
            }
        } else {
            self.confirmed_turn_source(sid, input_origin)?
        };
        {
            let mut last = self.last_input.lock().unwrap();
            ensure!(
                last.elapsed() > Duration::from_millis(1500),
                "输入过于频繁，请稍后"
            );
            *last = Instant::now();
        }
        let foreground = self.memory_worker.foreground();
        if loop_tag.is_some() {
            self.cancel_turn().await?;
        } else {
            self.cancel().await?;
        }
        if let Some(tag) = loop_tag {
            self.loop_generation(tag, sid)?;
        }
        self.audio.discard_recording();
        if regex::Regex::new(
            r"^\s*(请)?(忘记|忘掉|删除)(我的)?(全部|所有)(记忆|记录|信息)?[。！!\s]*$",
        )?
        .is_match(text)
        {
            self.pause_voice_loop(loop_tag, "local_action");
            let lid = s(&session, "learner_id");
            self.provider.cleanup_owned(lid).await?;
            self.stores.lock().unwrap()[&ns].forget(lid, None)?;
            return Ok(json!({"request_id":null,"local_action":"已删除该档案的记忆与活动记录"}));
        }
        if regex::Regex::new(r"^\s*(请)?(忘记|忘掉|删除).+")?.is_match(text) {
            self.pause_voice_loop(loop_tag, "local_action");
            return Ok(
                json!({"request_id":null,"local_action":"请在学习记忆中选择具体条目并忘记，或发送“忘记全部记忆”。本次请求未发送远程模型。"}),
            );
        }
        let speech_epoch = (self.delivery_mode.segment_speech() && auto_speak)
            .then(|| self.audio.reserve_speech_epoch());
        let (request, epoch, retrieval) = {
            let stores = self.stores.lock().unwrap();
            let store = &stores[&ns];
            let generation = store.bump(sid, "generating")?;
            let learner = store.learner(s(&session, "learner_id"))?;
            let rid = uid("request");
            let event = store.record_confirmed_learner_input(
                s(&learner, "learner_id"),
                sid,
                generation,
                &rid,
                text,
                source,
            )?;
            let eid = s(&event, "event_id").to_owned();
            let mut fast = store.session(sid)?["state"].clone();
            fast["latest_input"] = json!(text);
            temporary_help_style::apply(&mut fast, text, &eid);
            store.checkpoint(sid, &fast)?;
            let session = store.session(sid)?;
            let vision = self.camera.status();
            let context = match build_context(store, &session, &learner, text, &eid, &vision) {
                Ok(v) => v,
                Err(e) => {
                    store.set_status(sid, "error")?;
                    return Err(e);
                }
            };
            let request = json!({"request_id":rid,"learner_id":learner["learner_id"],"session_id":sid,"generation":generation,"context":context});
            store.start_run(
                &rid,
                s(&learner, "learner_id"),
                sid,
                request.to_string().chars().count(),
            )?;
            if self.delivery_mode.segments() {
                store.create_tutor_stream_with_speech(
                    sid,
                    &rid,
                    generation,
                    learner["epoch"].as_i64().unwrap_or(0),
                    speech_epoch,
                    client_submission_id,
                )?;
            }
            let retrieval = self.local_memory.enabled_for(&ns).then(|| {
                memory_retrieval::RetrievalBinding::capture(
                    &ns, &session, &learner, text, &eid, vision,
                )
            });
            (request, learner["epoch"].as_i64().unwrap_or(0), retrieval)
        };
        if let Some(speech_epoch) = speech_epoch {
            self.register_segment_speech_locked(&ns, &request, epoch, speech_epoch);
        }
        if let Some(tag) = loop_tag {
            let reply = voice_loop::LoopReply {
                session_id: sid.into(),
                request_id: s(&request, "request_id").into(),
                generation: request["generation"].as_i64().unwrap_or(-1),
                audio_epoch: speech_epoch.unwrap(),
            };
            if let Err(error) = self.loop_reply_registered(tag, reply) {
                self.stop_segment_speech_locked("user").await?;
                self.stores.lock().unwrap()[&ns].set_status(sid, "idle")?;
                self.stores.lock().unwrap()[&ns].end_run(
                    s(&request, "request_id"),
                    "cancelled",
                    0,
                )?;
                return Err(error);
            }
        }
        self.bump_metric("requests");
        let rid = s(&request, "request_id").to_owned();
        let generation = request["generation"].clone();
        let app = self.clone();
        let request_clone = request.clone();
        let ns_clone = ns.clone();
        let sid_clone = sid.to_owned();
        let (cancellation, cancelled) = watch::channel(false);
        let (start_send, start_receive) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            if start_receive.await.is_err() {
                return;
            }
            app.generate(
                ns_clone,
                sid_clone,
                request_clone,
                epoch,
                foreground,
                cancelled,
                retrieval,
            )
            .await;
        });
        self.running.lock().unwrap().insert(
            rid.clone(),
            Running {
                sid: sid.into(),
                _task: task,
                cancellation,
            },
        );
        let _ = start_send.send(());
        if let Some(operation) = &mut loop_operation {
            operation.complete();
        }
        self.notify("tutor.started");
        Ok(
            json!({"session_id":sid,"request_id":rid,"generation":generation,"voice_loop":loop_tag.map(|tag|self.voice_loop_echo(tag)).transpose()?,"delivery_mode":self.delivery_mode.name(),
                "speech_gate":if speech_epoch.is_some(){"open"}else{"disabled"},"client_submission_id":client_submission_id}),
        )
    }
    pub(super) async fn generate(
        self: Arc<Self>,
        ns: String,
        sid: String,
        request: Value,
        epoch: i64,
        foreground: ForegroundGuard,
        mut cancellation: watch::Receiver<bool>,
        retrieval: Option<memory_retrieval::RetrievalBinding>,
    ) {
        let start = Instant::now();
        let rid = s(&request, "request_id").to_owned();
        let generation = request["generation"].as_i64().unwrap_or(0);
        let prepared = self
            .prepare_memory_context(request, retrieval, &mut cancellation)
            .await;
        let result = match prepared {
            Err(error) => {
                if self.delivery_mode.segments() {
                    self.preempt_segment_speech(&sid, &rid, generation);
                    let _guard = self.control.lock().await;
                    let phase = if *cancellation.borrow() {
                        "cancelled"
                    } else {
                        "failed"
                    };
                    let _ = self.stores.lock().unwrap()[&ns].fail_tutor_stream(
                        &sid,
                        &rid,
                        phase,
                        "memory_context_changed",
                    );
                    self.fail_segment_speech_locked(&ns, &sid, &rid, "context_changed")
                        .await;
                }
                Err(error)
            }
            Ok(request) => {
                if self.delivery_mode.segments() {
                    self.generate_stream(&ns, &sid, &request, epoch, foreground, &mut cancellation)
                        .await
                } else {
                    async {
                        let reply = self
                            .generate_whole_cancellable(&request, &mut cancellation)
                            .await?;
                        validate_reply(&reply, &request)?;
                        let _guard = self.control.lock().await;
                        let current = self.current.lock().unwrap().clone();
                        let stores = self.stores.lock().unwrap();
                        let store = &stores[&ns];
                        let session = store.session(&sid)?;
                        ensure!(
                            current == Some((ns.clone(), sid.clone()))
                                && session["generation"] == generation
                                && store.learner(s(&session, "learner_id"))?["epoch"] == epoch,
                            "已取消的旧回复"
                        );
                        let tid = store.add_turn(
                            &sid,
                            &rid,
                            generation,
                            "assistant",
                            s(&reply, "reply_text"),
                            "generated",
                            &strings(&reply["used_evidence_ids"]),
                        )?;
                        let mut pending = self.pending.lock().unwrap();
                        pending.insert(
                            tid,
                            Pending {
                                sid: sid.clone(),
                                generation,
                                epoch,
                                reply,
                                _foreground: Some(foreground),
                            },
                        );
                        if pending.len() > 24 {
                            if let Some(id) = pending.keys().next().cloned() {
                                pending.remove(&id);
                            }
                        }
                        store.set_status(&sid, "idle")?;
                        Ok::<(), anyhow::Error>(())
                    }
                    .await
                }
            }
        };
        let status = match result {
            Ok(()) => {
                self.notify("tutor.reply");
                "completed"
            }
            Err(_) if *cancellation.borrow() => "cancelled",
            Err(error) => {
                self.bump_metric("failed");
                self.error(error.to_string().chars().take(240).collect());
                let stores = self.stores.lock().unwrap();
                if let Ok(session) = stores[&ns].session(&sid) {
                    if session["generation"] == generation {
                        let _ = stores[&ns].set_status(&sid, "error");
                    }
                }
                self.notify("system.error");
                "failed"
            }
        };
        let elapsed = start.elapsed().as_millis() as u64;
        self.metrics.lock().unwrap()["last_latency_ms"] = json!(elapsed);
        let _ = self.stores.lock().unwrap()[&ns].end_run(&rid, status, elapsed);
        self.running.lock().unwrap().remove(&rid);
    }
    pub(super) async fn deliver(&self, sid: &str, tid: &str) -> Result<Value> {
        let _guard = self.control.lock().await;
        let (ns, session) = self.writable(sid)?;
        let stores = self.stores.lock().unwrap();
        let store = &stores[&ns];
        ensure!(
            !store.is_tutor_stream_turn(tid)?,
            "分句回复必须逐段确认显示"
        );
        let mut pending_replies = self.pending.lock().unwrap();
        store.tx(|| {
            store.acknowledge(sid, tid, "shown")?;
            if let Some(pending) = pending_replies.get(tid) {
                ensure!(
                    pending.sid == sid
                        && pending.generation == session["generation"].as_i64().unwrap_or(-1)
                        && pending.epoch
                            == store.learner(s(&session, "learner_id"))?["epoch"]
                                .as_i64()
                                .unwrap_or(-1),
                    "回复已过期"
                );
                apply_reply(store, sid, &pending.reply, pending.epoch)?;
            }
            Ok(())
        })?;
        // Retain the candidate until the acknowledgement and all memory updates
        // commit. A retry after a storage failure must still apply the reply.
        pending_replies.remove(tid);
        self.notify("memory.updated");
        Ok(json!({"ok":true}))
    }
}
