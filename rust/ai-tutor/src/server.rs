//! Loopback-only Rust application coordination, generation isolation and API.
mod auth;
#[cfg(all(test, windows))]
mod diagnostic_sources;
mod http;
mod request;
mod routes;
mod state;
mod turns;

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
    tutor::apply_reply,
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
