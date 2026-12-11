//! Loopback-only Rust application coordination, generation isolation and API.
mod auth;
mod http;
mod request;
mod routes;

pub use http::router;
#[cfg(test)]
use http::{api_error, success};
use request::{allowed_keys, text};

#[cfg(test)]
use auth::{authenticated, protect, same_origin};
#[cfg(test)]
use routes::{attach_omni_frame, dispatch};

#[path = "activity_history.rs"]
mod activity_history;
#[cfg(all(test, windows))]
#[path = "background_acp_diagnostic.rs"]
mod background_acp_diagnostic;
#[path = "companion_motion.rs"]
mod companion_motion;
#[path = "final_asr_runtime.rs"]
mod final_asr_runtime;
#[path = "gpu_queue.rs"]
mod gpu_queue;
#[path = "local_asr_runtime.rs"]
mod local_asr_runtime;
#[path = "local_speech_runtime.rs"]
mod local_speech_runtime;
#[path = "memory_retrieval.rs"]
mod memory_retrieval;
#[path = "memory_review.rs"]
mod memory_review;
#[path = "memory_schedule.rs"]
mod memory_schedule;
#[path = "parent_growth.rs"]
mod parent_growth;
#[path = "recording.rs"]
mod recording;
#[cfg(all(test, windows))]
#[path = "segment_playback_diagnostic.rs"]
mod segment_playback_diagnostic;
#[path = "speech_delivery.rs"]
mod speech_delivery;
#[cfg(all(test, windows))]
#[path = "teaching_provider_real_diagnostic.rs"]
mod teaching_provider_real_diagnostic;
#[path = "temporary_help_style.rs"]
mod temporary_help_style;
#[path = "tutor_delivery.rs"]
mod tutor_delivery;
#[path = "voice_loop.rs"]
mod voice_loop;
#[cfg(all(test, windows))]
#[path = "voice_loop_model_diagnostic.rs"]
mod voice_loop_model_diagnostic;
#[cfg(all(test, windows))]
#[path = "voice_loop_soak_diagnostic.rs"]
mod voice_loop_soak_diagnostic;
#[cfg(all(test, windows))]
#[path = "voice_memory_managed_diagnostic.rs"]
mod voice_memory_managed_diagnostic;
use crate::{
    audio::AudioService,
    context::build_context,
    ProviderHub,
    memory_worker::{ForegroundGuard, MemoryWorker},
    preferences::UiPreferences,
    ptz::NativePTZ,
    store::{Store, s, strings, uid},
    tutor::{apply_reply, validate_reply},
    vision::CameraService,
};
use anyhow::{Result, anyhow, bail, ensure};
#[cfg(test)]
use axum::{
    Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, Method, Request, StatusCode},
    middleware,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{Mutex as AsyncMutex, Notify, broadcast, watch},
    task::JoinHandle,
};
use tutor_delivery::DeliveryMode;
#[cfg(test)]
use crate::kimi::KimiProvider;

struct Pending {
    sid: String,
    generation: i64,
    epoch: i64,
    reply: Value,
    _foreground: Option<ForegroundGuard>,
}
struct Running {
    sid: String,
    _task: JoinHandle<()>,
    cancellation: watch::Sender<bool>,
}
pub struct Workstation {
    pub root: PathBuf,
    pub token: String,
    stores: Mutex<HashMap<String, Store>>,
    ui_preferences: Mutex<UiPreferences>,
    current: Mutex<Option<(String, String)>>,
    control: AsyncMutex<()>,
    motion_execution: Mutex<crate::companion::MotionExecutionKernel>,
    motion_sequences: Mutex<companion_motion::MotionSequenceRegistry>,
    motion_scenes: Mutex<crate::companion::SceneRuntime>,
    scene_teaching: Mutex<Option<teaching_scene::Offer>>,
    camera_control: AsyncMutex<()>,
    pending: Mutex<HashMap<String, Pending>>,
    running: Mutex<HashMap<String, Running>>,
    recording: Mutex<Option<recording::RecordingBinding>>,
    completed_transcript: Mutex<Option<recording::CompletedTranscript>>,
    voice_loop: Mutex<voice_loop::VoiceLoopControl>,
    speech_delivery: Mutex<speech_delivery::SpeechDelivery>,
    local_speech: Arc<local_speech_runtime::LocalSpeechRuntime>,
    local_asr: local_asr_runtime::LocalAsrRuntime,
    final_asr: final_asr_runtime::FinalAsrRuntime,
    gpu_queue: Mutex<gpu_queue::GpuQueuePin>,
    pub camera: Arc<CameraService>,
    pub audio: Arc<AudioService>,
    pub ptz: NativePTZ,
    pub provider: Arc<ProviderHub>,
    memory_worker: MemoryWorker,
    local_memory: Arc<memory_retrieval::MemoryRetrievalRuntime>,
    memory_schedule_started: AtomicBool,
    manual_memory_review: Mutex<Option<memory_review::ReviewRun>>,
    metrics: Mutex<Value>,
    errors: Mutex<Vec<Value>>,
    last_input: Mutex<Instant>,
    started: Instant,
    pub shutdown: Notify,
    shutting_down: AtomicBool,
    events: broadcast::Sender<Value>,
    delivery_mode: DeliveryMode,
    teaching_routes: tutor_delivery::TeachingRoutes,
}
impl Workstation {
    pub fn new(root: PathBuf, token: String) -> Result<Arc<Self>> {
        let delivery_mode = DeliveryMode::load(&root)?;
        let mut stores = HashMap::new();
        for ns in ["real", "simulator"] {
            let store = Store::open(root.join(format!("runtime/data/{ns}.sqlite3")), ns)?;
            // Production main already holds the project instance lock here.
            // Do this once at exclusive startup, never on another DB connection.
            store.recover_teaching_outbox()?;
            stores.insert(ns.into(), store);
        }
        let (events, _) = broadcast::channel(16);
        let camera = Arc::new(CameraService::new(root.clone()));
        let ui_preferences = UiPreferences::open(&root.join("runtime/data/workstation.sqlite3"))?;
        let provider = Arc::new(ProviderHub::new_for_workstation(root.clone())?);
        let reader = crate::local_speech::LocalSpeechPolicy::load(&root).ok()
            .and_then(|p| p.omni_voice).and_then(|v| provider.omni_reader(v));
        Ok(Arc::new(Self {
            camera: camera.clone(),
            audio: Arc::new(AudioService::with_workstation_voice(root.clone(), reader)),
            ptz: NativePTZ::with_camera(root.clone(), camera),
            provider,
            memory_worker: MemoryWorker::new(),
            local_memory: Arc::new(memory_retrieval::MemoryRetrievalRuntime::default()),
            memory_schedule_started: AtomicBool::new(false),
            manual_memory_review: Mutex::new(None),
            root,
            token,
            stores: Mutex::new(stores),
            ui_preferences: Mutex::new(ui_preferences),
            current: Mutex::new(None),
            control: AsyncMutex::new(()),
            motion_execution: Mutex::new(crate::companion::MotionExecutionKernel::default()),
            motion_sequences: Mutex::new(companion_motion::MotionSequenceRegistry::default()),
            motion_scenes: Mutex::new(crate::companion::SceneRuntime::default()),
            scene_teaching: Mutex::new(None),
            camera_control: AsyncMutex::new(()),
            pending: Mutex::new(HashMap::new()),
            running: Mutex::new(HashMap::new()),
            recording: Mutex::new(None),
            completed_transcript: Mutex::new(None),
            voice_loop: Mutex::new(voice_loop::VoiceLoopControl::default()),
            speech_delivery: Mutex::new(speech_delivery::SpeechDelivery::default()),
            local_speech: Arc::new(local_speech_runtime::LocalSpeechRuntime::default()),
            local_asr: local_asr_runtime::LocalAsrRuntime::default(),
            final_asr: final_asr_runtime::FinalAsrRuntime::default(),
            gpu_queue: Mutex::new(gpu_queue::GpuQueuePin::default()),
            metrics: Mutex::new(
                json!({"requests":0,"failed":0,"cancelled":0,"retries":0,"consolidation_requests":0,"reported_tokens":null,"last_latency_ms":null}),
            ),
            errors: Mutex::new(vec![]),
            last_input: Mutex::new(Instant::now() - Duration::from_secs(2)),
            started: Instant::now(),
            shutdown: Notify::new(),
            shutting_down: AtomicBool::new(false),
            events,
            delivery_mode,
            teaching_routes: tutor_delivery::TeachingRoutes::from_environment(),
        }))
    }
    fn owner(&self, lid: &str) -> Result<String> {
        let stores = self.stores.lock().unwrap();
        for (ns, store) in stores.iter() {
            if store.learner(lid).is_ok() {
                return Ok(ns.clone());
            }
        }
        bail!("学习者档案不存在")
    }
    fn active(&self, sid: &str) -> Result<(String, Value)> {
        let current = self
            .current
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow!("请先选择学习者档案"))?;
        ensure!(current.1 == sid, "会话已过期，请先选择该档案");
        let session = self.stores.lock().unwrap()[&current.0].session(sid)?;
        Ok((current.0, session))
    }
    fn writable(&self, sid: &str) -> Result<(String, Value)> {
        let current = self.active(sid)?;
        ensure!(
            s(&current.1, "status") != "finished",
            "会话已结束，请开始新活动"
        );
        Ok(current)
    }
    fn bump_metric(&self, key: &str) {
        let mut m = self.metrics.lock().unwrap();
        m[key] = json!(m[key].as_u64().unwrap_or(0) + 1);
    }
    fn notify(&self, kind: &str) {
        let _ = self.events.send(json!({"type":kind}));
    }
    fn error(&self, message: String) {
        let mut errors = self.errors.lock().unwrap();
        errors.push(json!({"message":message,"at":chrono::Utc::now().to_rfc3339()}));
        if errors.len() > 8 {
            errors.remove(0);
        }
    }
    pub fn state(&self) -> Result<Value> {
        let current = self.current.lock().unwrap().clone();
        let stores = self.stores.lock().unwrap();
        let mut learners = vec![];
        let mut persisted = serde_json::Map::new();
        for store in stores.values() {
            learners.extend(store.learners()?);
            for (key, value) in store.run_metrics()?.as_object().into_iter().flatten() {
                let count = persisted.get(key).and_then(Value::as_u64).unwrap_or(0)
                    + value.as_u64().unwrap_or(0);
                persisted.insert(key.clone(), json!(count));
            }
        }
        let (session, parent_digest, companion_identity) = if let Some((ns, sid)) = current {
            let store = &stores[&ns];
            let session = store.session(&sid)?;
            let parent_digest = parent_growth::project(store, &session)?;
            let learner = store.learner(s(&session, "learner_id"))?;
            let identity =
                crate::companion::CompanionIdentity::from_session(&ns, &session, &learner)?;
            (session, parent_digest, Some(identity))
        } else {
            (Value::Null, parent_growth::empty_digest(), None)
        };
        drop(stores);
        let ptz = self.ptz.status();
        let mut camera = self.camera.status();
        camera["ptz"] = ptz.clone();
        let mut metrics = self.metrics.lock().unwrap().clone();
        metrics["uptime_seconds"] = json!(self.started.elapsed().as_secs());
        metrics["runtime_observations"] = crate::gpu_resource_policy::observations::snapshot(&self.root);
        metrics["persisted_requests"] =
            json!(persisted.values().filter_map(Value::as_u64).sum::<u64>());
        metrics["persisted_runs"] = Value::Object(persisted);
        let mut system = sysinfo::System::new();
        let pid = sysinfo::get_current_pid().map_err(anyhow::Error::msg)?;
        system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        metrics["memory_mb"] = system
            .process(pid)
            .map(|p| json!(p.memory() / 1024 / 1024))
            .unwrap_or(Value::Null);
        let local_memory = self.local_memory.status(
            &session,
            &learners,
            self.shutting_down.load(Ordering::SeqCst),
        );
        let mut teaching = self.provider.foreground_status();
        if self.delivery_mode.segments() && self.provider.supports_teaching_scene() {
            teaching["scene_reply_contract"] = json!("teaching_scene_reply_v1");
        }
        let audio = self.audio.status();
        let local_speech = self.local_speech_status();
        let local_asr = self.local_asr_status();
        let final_asr = self.final_asr_status();
        let capabilities = crate::companion::catalog(
            &self.root,
            crate::companion::RuntimeCapabilities {
                teaching: &teaching,
                audio: &audio,
                local_speech: &local_speech,
                local_asr: &local_asr,
                final_asr: &final_asr,
                local_memory: &local_memory,
            },
        );
        let world = match companion_identity.as_ref() {
            Some(identity) => crate::companion::world_snapshot_with_execution(
                identity,
                &camera,
                &mut self.motion_execution.lock().unwrap(),
                Instant::now(),
            ),
            None => crate::companion::world_snapshot(None, &camera, "lite"),
        };
        let scene_capability = json!({
            "available": true,
            "contract_version": "companion_scene_task_v1",
            "backend_id": "kinematic_v1",
            "snapshot_version": "companion_scene_snapshot_room_v1",
            "virtual_only": true,
            "actuator_execution": false,
            "activity_intents": {
                "available": true,
                "contract_version": "companion_activity_scene_intent_v1",
                "proposal_version": "companion_scene_proposal_v1",
                "source_contract": "learning_submission_v2",
                "skills": ["approach_face", "approach_face_wave"],
                "creator": "bound_renderer_bridge",
                "max_steps": 64,
                "max_replans": 4,
                "max_task_duration_ms": 60000,
                "active_pointing": false
            }
        });
        let api_capabilities = json!({
            "submission_recovery": {"available": true, "contract_version": "learning_submission_v2"},
            "question_lifecycle": {"available": true, "contract_version": "question_lifecycle_v2"},
            "forget_confirmation": {"available": true, "contract_version": "forget_confirmation_v2"},
            "learning_evidence": {"available": true, "contract_version": "learning_evidence_v2"},
            "learning_answers": {
                "available": true,
                "contract_version": "learning_answers_v1",
                "voice_input_contract": "voice_answer_v1",
                "voice_submission_contract": "learning_submission_v2"
            },
            "activity_start": {"available": true, "contract_version": "c2_activity_start_v1"},
            "selective_forget": {"available": true, "contract_version": "selective_forget_v1"},
            "confirmed_input": {"available": true, "contract_version": "confirmed_input_v1"},
            "companion_motion": crate::companion::legacy_motion_capability(),
            "companion_scene": scene_capability,
            "model_evidence": {
                "available": true,
                "contract_version": "model_evidence_v1",
                "contract_revision": "ef88b8ee20a1015640db6923bbe5675971d6c755"
            }
        });
        let scene_teaching_proposal = self.current_teaching_scene_offer(&session);
        Ok(json!({
            "learners": learners,
            "session": session,
            "scene_teaching_proposal":scene_teaching_proposal,
            "parent_digest": parent_digest,
            "tutor_delivery": self.delivery_mode.status(),
            "voice_loop": self.voice_loop_status(),
            "ui_preferences": self.ui_preferences.lock().unwrap().get()?,
            "camera": camera,
            "kimi": self.provider.status(),
            "teaching": teaching,
            "teaching_remote_fallback": self.teaching_permission_status(&session),
            "audio": audio,
            "local_speech": local_speech,
            "local_asr": local_asr,
            "final_asr": final_asr,
            "local_memory": local_memory,
            "metrics": metrics,
            "errors": self.errors.lock().unwrap().clone(),
            "ptz": ptz,
            "emotion": {"enabled": false},
            "actuator_execution": false,
            "implementation": "Rust native + Rust WebAssembly",
            "companion": {"capabilities": capabilities, "world": world},
            "capabilities": api_capabilities
        }))
    }
    async fn cancel(&self) -> Result<()> {
        self.pause_voice_loop(None, "manual_action");
        self.cancel_turn().await
    }
    async fn cancel_turn(&self) -> Result<()> {
        self.invalidate_companion_execution_with_scene(&self.motion_execution, &self.motion_scenes, "preempted");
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
    async fn select(&self, lid: &str, resume: bool) -> Result<Value> {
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
    async fn submit_confirmed_turn(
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
    async fn generate(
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
    async fn deliver(&self, sid: &str, tid: &str) -> Result<Value> {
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
    pub async fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        self.invalidate_companion_execution_with_scene(&self.motion_execution, &self.motion_scenes, "shutdown");
        self.completed_transcript.lock().unwrap().take();
        // Stop registered planners before any async cleanup/control wait. The
        // second pass below closes the admission race under the control lock.
        if let Some((namespace, sid)) = self.current.lock().unwrap().as_ref() {
            self.teaching_routes.revoke_session(sid);
            self.provider.cancel_motion_for_session(namespace, sid);
        }
        self.cancel_queued_memory_review();
        self.memory_worker.preempt();
        // Motion, playback and capture invalidation precede teaching locks and
        // owned-model cleanup. A busy lock cannot keep the microphone alive.
        self.ptz.close();
        self.audio.reserve_speech_epoch();
        self.audio.discard_recording();
        self.local_speech.preempt();
        self.local_asr.preempt(&self.audio);
        self.local_memory.preempt();
        let _ = self.final_asr.preempt(&self.audio);
        self.pause_voice_loop(None, "shutdown");
        {
            let _guard = self.control.lock().await;
            self.invalidate_companion_execution_with_scene(&self.motion_execution, &self.motion_scenes, "shutdown");
            if let Some((namespace, sid)) = self.current.lock().unwrap().as_ref() {
                self.teaching_routes.revoke_session(sid);
                self.provider.cancel_motion_for_session(namespace, sid);
            }
        }
        self.ptz.stop_and_wait().await;
        {
            let _guard = self.control.lock().await;
            if let Some(task) = self.invalidate_playback_locked() {
                let _ = task.await;
            }
            if let Err(error) = self.stop_segment_speech_locked("shutdown").await {
                self.error(format!("关闭分句播报状态未保存：{error}"));
            }
        }
    }
    pub async fn close(&self) {
        self.begin_shutdown().await;
        {
            let _guard = self.control.lock().await;
            let _ = self.cancel().await;
        }
        tokio::join!(
            self.close_local_asr(),
            self.close_local_speech(),
            self.close_final_asr(),
            async {
                if let Err(error) = self.stop_local_memory().await {
                    self.error(error.to_string());
                }
            }
        );
        self.audio.close().await;
        if let Err(error) = self.provider.close().await {
            self.error(format!("Teaching cleanup incomplete: {error}"));
        }
        self.close_memory_review().await;
        // Server tasks may still need control for their stale-result check.
        // Let them finish after provider cleanup without holding that lock.
        let drain_started = Instant::now();
        while !self.running.lock().unwrap().is_empty() {
            if drain_started.elapsed() >= Duration::from_secs(5) {
                self.error("关闭时仍有教学任务在收尾".into());
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.camera.close();
        self.ptz.close();
        for store in self.stores.lock().unwrap().values() {
            let _ = store.checkpoint_wal();
        }
    }
}

#[cfg(test)]
#[path = "experiment_api_tests.rs"]
mod experiment_api_tests;

#[path = "teaching_scene.rs"]
mod teaching_scene;

#[cfg(test)]
#[path = "integration_contract_tests.rs"]
mod integration_contract_tests;

#[cfg(test)]
#[path = "help_preference_api_tests.rs"]
mod help_preference_api_tests;

#[cfg(test)]
#[path = "voice_loop_integration_tests.rs"]
mod voice_loop_integration_tests;

#[cfg(test)]
mod tests;
