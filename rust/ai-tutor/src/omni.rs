use super::*;
use crate::gpu_resource_policy::resources::{self, ModelLease, ModelRole, ResourcePhase};
use crate::gpu_resource_policy::observations::{self, Endpoint, Metric, Outcome, Temperature};
use std::sync::Arc;
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::task::JoinHandle;
#[path = "omni_owner.rs"]
mod owner;
use owner::{OwnedEndpoint, OwnedProcess};
#[path = "omni_lifecycle.rs"]
mod lifecycle;
pub(super) use lifecycle::OmniTeachingObservation;
use lifecycle::{OmniTeachingPhase, OwnerLifecycle, TransportCall};

const PORT: u16 = 18870;
const MODEL_CHECKPOINT: &str = "Qwen/Qwen2.5-Omni-7B-GPTQ-Int4";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(600);
const OBSERVATION_LIMIT: usize = 32 * 1024;
const TEACHING_RESPONSE_LIMIT: usize = 512 * 1024;
const MULTIMODAL_RESPONSE_LIMIT: usize = 32 * 1024 * 1024;
const MANIFEST_LIMIT: usize = 64 * 1024;
pub(crate) const MODEL: &str = OMNI_MODEL;

fn complete_official_manifest(manifest: &Value) -> bool {
    manifest["repository"] == MODEL_CHECKPOINT && manifest["metadata_only"] == false
}

fn request_budget(remaining: Duration) -> Result<Duration> {
    ensure!(remaining.as_millis() > 0, "omni_deadline");
    Ok(remaining.min(REQUEST_TIMEOUT))
}

fn fixed_code<'a>(value: &'a Value, allowed: &[&str]) -> Option<&'a str> {
    value.as_str().filter(|code| allowed.contains(code))
}

fn sampled_work(value: &Value) -> Option<Value> {
    let operation = fixed_code(&value["operation"], &["chat", "speech", "load", "warmup"])?;
    Some(json!({"work_id": value["work_id"].as_u64()?, "operation": operation}))
}

fn sampled_event(value: &Value) -> Option<Value> {
    let mut entry = sampled_work(value)?;
    let event = value["event"].as_str()?;
    match event {
        "admitted" => {}
        "caller_cancelled" => {
            entry["reason"] = json!(fixed_code(
                &value["reason"],
                &[
                    "disconnect",
                    "deadline",
                    "task_cancelled",
                    "shutdown",
                    "receive_failed",
                ]
            )?);
            entry["phase"] = json!(fixed_code(
                &value["phase"],
                &["queued", "dispatch_pending", "running", "exited"]
            )?);
        }
        "engine_exited" => {
            entry["reason"] = json!(fixed_code(&value["reason"], &["returned", "failed"])?)
        }
        "admission_revoked" => {
            entry["reason"] = json!(fixed_code(&value["reason"], &["before_engine_entry"])?)
        }
        _ => return None,
    }
    entry["event"] = json!(event);
    entry["seq"] = json!(value["seq"].as_u64()?);
    entry["elapsed_ms"] = json!(value["elapsed_ms"].as_u64()?);
    Some(entry)
}

fn runtime_evidence(sample: &Value) -> Option<Value> {
    let instance = sample["instance_id"].as_str()?;
    uuid::Uuid::parse_str(instance).ok()?;
    let raw = sample["events"].as_array()?;
    if sample["schema_version"] != 1 || raw.len() > 64 {
        return None;
    }
    let events: Vec<_> = raw.iter().map(sampled_event).collect::<Option<_>>()?;
    let active = match sample.get("active")? {
        Value::Null => Value::Null,
        work => {
            let mut active = sampled_work(work)?;
            active["caller_cancelled"] = json!(work["caller_cancelled"].as_bool()?);
            active
        }
    };
    Some(
        json!({"schema_version":1, "instance_id":instance, "active":active,
        "queued":sample["queued"].as_u64()?, "events":events}),
    )
}

fn ready_sample(models: &Value) -> Option<Value> {
    let model = models["data"].as_array()?.first()?;
    if models["object"] != "list" || model["id"] != MODEL || model["local"] != true {
        return None;
    }
    let mut status = json!({"phase":"ready", "ready":true});
    if model["teaching_scene_reply"] == "teaching_scene_reply_v1" {
        status["teaching_scene_reply"] = json!("teaching_scene_reply_v1");
    }
    // The public workstation projection only copies known non-content fields.
    if let Some(sample) = runtime_evidence(&models["x_ai_tutor"]["runtime"]) {
        status["runtime"] = sample;
        status["runtime_observed_at"] = json!(now());
    }
    Some(status)
}

async fn bounded_response(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    ensure!(
        response
            .content_length()
            .is_none_or(|length| length <= limit as u64),
        "omni_response_too_large"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        if error.is_timeout() {
            anyhow!("omni_deadline")
        } else {
            anyhow!("omni_response_failed")
        }
    })? {
        ensure!(
            chunk.len() <= limit - bytes.len(),
            "omni_response_too_large"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

const SERVICE_FILES: [&str; 9] = [
    "server.py",
    "engine.py",
    "contract.py",
    "inference_lifecycle.py",
    "managed_owner.py",
    "vendor/__init__.py",
    "vendor/modeling_qwen2_5_omni_low_VRAM_mode.py",
    "vendor/source.json",
    "vendor/QWEN_LICENSE",
];

fn service_entry(root: &Path) -> Result<PathBuf> {
    let installed = root.join("bin/omni-service");
    let directory = match installed.try_exists()? {
        true => installed,
        false => root.join("scripts/omni-service"),
    };
    ensure!(
        SERVICE_FILES
            .iter()
            .all(|name| directory.join(name).is_file()),
        "omni_program_bundle_incomplete"
    );
    Ok(directory.join("managed_owner.py"))
}

pub(crate) struct OmniRuntime {
    lifecycle: Arc<OwnerLifecycle>,
    owner_script: PathBuf,
    endpoint: Mutex<Option<Arc<OwnedEndpoint>>>,
    instance: String,
    port: u16,
    state: watch::Sender<Value>,
    stop: watch::Sender<bool>,
    task: AsyncMutex<Option<JoinHandle<()>>>,
}
impl OmniRuntime {
    pub(crate) fn prepare(root: &Path) -> Result<Arc<Self>> {
        for relative in [
            "runtime/omni-runtime/Scripts/python.exe",
            "models/qwen-omni/download-manifest.json",
        ] {
            ensure!(root.join(relative).is_file(), "omni_runtime_missing");
        }
        let owner_script = service_entry(root)?;
        let file = fs::File::open(root.join("models/qwen-omni/download-manifest.json"))?;
        let mut manifest = Vec::new();
        std::io::Read::read_to_end(
            &mut std::io::Read::take(file, MANIFEST_LIMIT as u64 + 1),
            &mut manifest,
        )?;
        ensure!(
            manifest.len() <= MANIFEST_LIMIT,
            "omni_model_manifest_too_large"
        );
        let manifest: Value = serde_json::from_slice(&manifest)?;
        ensure!(complete_official_manifest(&manifest), "omni_model_manifest");
        let (state, _) = watch::channel(json!({"phase":"starting","ready":false}));
        let (stop, _) = watch::channel(false);
        Ok(Arc::new(Self {
            lifecycle: Arc::new(OwnerLifecycle::new()),
            owner_script,
            endpoint: Mutex::new(None),
            instance: uuid::Uuid::new_v4().simple().to_string(),
            port: PORT,
            state,
            stop,
            task: AsyncMutex::new(None),
        }))
    }
    pub(crate) fn start(self: &Arc<Self>, root: &Path) -> Result<()> {
        let mut task = self
            .task
            .try_lock()
            .map_err(|_| anyhow!("omni_already_started"))?;
        ensure!(
            task.is_none() && !*self.stop.borrow(),
            "omni_already_started"
        );
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|_| anyhow!("omni_async_runtime_required"))?;
        *task = Some(
            handle.spawn(
                self.clone()
                    .start_owned(root.to_owned(), self.stop.subscribe()),
            ),
        );
        Ok(())
    }

    async fn start_owned(self: Arc<Self>, root: PathBuf, mut stop: watch::Receiver<bool>) {
        observations::begin(&root, &self.instance, 0, Metric::ModelReady, Endpoint::Omni, Temperature::Cold);
        let deadline = tokio::time::Instant::now() + STARTUP_TIMEOUT;
        self.state
            .send_modify(|state| state["phase"] = json!("waiting_for_resource"));
        let lease = resources::acquire(&root, ModelRole::Omni, deadline, async {
            let _ = stop.wait_for(|requested| *requested).await;
        })
        .await;
        let mut lease = match lease {
            Ok(lease) => lease,
            Err(error) => {
                self.state.send_modify(|state| {
                    if *stop.borrow() {
                        state["phase"] = json!("stopped");
                    } else {
                        state["phase"] = json!("error");
                        state["error"] = json!(error.to_string());
                    }
                });
                observations::finish(&root, &self.instance, 0, Metric::ModelReady,
                    if *stop.borrow() { Outcome::Cancelled } else { Outcome::Failed });
                self.invalidate();
                return;
            }
        };
        self.lifecycle.acquired(lease.id());
        if *stop.borrow() {
            observations::finish(&root, &self.instance, 0, Metric::ModelReady, Outcome::Cancelled);
            lease.finish(true);
            self.lifecycle.finish_lease(true);
            self.state
                .send_modify(|state| state["phase"] = json!("stopped"));
            return;
        }
        lease.phase(ResourcePhase::Loading);
        self.state
            .send_modify(|state| state["phase"] = json!("starting"));
        let mut command =
            tokio::process::Command::new(root.join("runtime/omni-runtime/Scripts/python.exe"));
        command
            .arg("-S")
            .arg("-u")
            .arg(&self.owner_script)
            .arg("--port")
            .arg(self.port.to_string())
            .arg("--instance")
            .arg(&self.instance)
            .current_dir(&root)
            .env_remove("AI_TUTOR_OMNI_TOKEN")
            .env_remove("PYTHONPATH")
            .env_remove("PYTHONHOME")
            .env("AI_TUTOR_OMNI_ATTENTION", "sdpa")
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .env("PYTHONUTF8", "1");
        #[cfg(windows)]
        command.creation_flags(CREATION_NO_WINDOW);
        match OwnedProcess::spawn(&mut command, &self.instance, self.port) {
            Ok(child) => self.run_owned(child, stop, lease, deadline, Some(&root)).await,
            Err(error) => {
                observations::finish(&root, &self.instance, 0, Metric::ModelReady, Outcome::Failed);
                lease.finish(true); // spawn returned no process handle.
                self.lifecycle.finish_lease(true);
                self.invalidate();
                self.state.send_modify(|state| {
                    state["phase"] = json!("error");
                    state["error"] = json!(error.to_string());
                });
            }
        }
    }
    fn invalidate(&self) {
        self.stop.send_replace(true);
        self.endpoint.lock().unwrap().take();
    }
    async fn run_owned(
        self: Arc<Self>,
        mut owner: OwnedProcess,
        mut stop: watch::Receiver<bool>,
        mut lease: ModelLease,
        deadline: tokio::time::Instant,
        observation_root: Option<&Path>,
    ) {
        self.lifecycle.mark("launcher_spawned");
        self.state
            .send_modify(|state| state["owner"] = owner.evidence());
        let outcome = self
            .monitor_owned(&mut owner, &mut stop, &mut lease, deadline, observation_root)
            .await;
        if let Some(root) = observation_root {
            // If readiness already finished the measurement, this is a no-op.
            observations::finish(root, &self.instance, 0, Metric::ModelReady,
                if outcome.is_err() { Outcome::Failed } else { Outcome::Cancelled });
        }
        // A failed or exited owner invalidates in-flight HTTP work before cleanup.
        self.invalidate();
        self.lifecycle.mark("stopping");
        lease.phase(ResourcePhase::Stopping);
        self.state.send_modify(|state| {
            state["ready"] = json!(false);
            state["phase"] = json!("stopping");
        });
        owner
            .stop(|evidence| {
                self.state.send_modify(|state| {
                    state["process_exit_confirmed"] =
                        json!(evidence["direct_child_exit"] == "confirmed");
                    state["owner"] = evidence;
                })
            })
            .await;
        let confirmed = owner.stopped();
        lease.finish(confirmed);
        self.lifecycle.finish_lease(confirmed);
        self.state.send_modify(|state| {
            if !owner.stopped() {
                state["phase"] = json!("stop_unconfirmed");
                state["error"] = json!(
                    outcome
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| "omni_process_observe_failed".to_string())
                );
            } else if let Err(error) = outcome {
                state["phase"] = json!("error");
                state["error"] = json!(error.to_string());
            } else {
                state["phase"] = json!("stopped");
            }
        });
    }
    async fn monitor_owned(
        &self,
        owner: &mut OwnedProcess,
        stop: &mut watch::Receiver<bool>,
        lease: &mut ModelLease,
        startup_deadline: tokio::time::Instant,
        observation_root: Option<&Path>,
    ) -> Result<()> {
        let deadline = startup_deadline.min(tokio::time::Instant::now() + Duration::from_secs(8));
        // Even an immediate stop can identify this gated interpreter. No start
        // frame is sent after cancellation; a silent/impaired bootstrap is bounded.
        tokio::time::timeout_at(deadline, owner.claim())
            .await
            .map_err(|_| anyhow!("omni_owner_gate_timeout"))??;
        self.lifecycle.mark("interpreter_claimed");
        let endpoint = tokio::select! {
            biased;
            _ = stop.wait_for(|requested| *requested) => return Ok(()),
            release = tokio::time::timeout_at(deadline, owner.release_gate(self.lifecycle.clone())) =>
                release.map_err(|_| anyhow!("omni_owner_gate_timeout"))??,
        };
        self.lifecycle.mark("endpoint_bound");
        {
            let mut slot = self.endpoint.lock().unwrap();
            if *stop.borrow() {
                return Ok(());
            }
            *slot = Some(Arc::new(endpoint));
        }
        self.state
            .send_modify(|state| state["owner"] = owner.evidence());
        tokio::select! {
            biased;
            _ = stop.wait_for(|requested| *requested) => Ok(()),
            status = owner.child.wait() => match status {
                Ok(status) => Err(anyhow!("omni_service_exited:{status}")),
                Err(_) => Err(anyhow!("omni_process_observe_failed")),
            },
            outcome = self.observe(lease, startup_deadline, observation_root) => outcome,
        }
    }
    async fn observe(
        &self,
        lease: &mut ModelLease,
        startup_deadline: tokio::time::Instant,
        observation_root: Option<&Path>,
    ) -> Result<()> {
        let mut was_ready = false;
        loop {
            let sample = if was_ready {
                self.sample_models().await?
            } else {
                ensure!(
                    tokio::time::Instant::now() < startup_deadline,
                    "omni_readiness_deadline"
                );
                tokio::time::timeout_at(startup_deadline, self.sample_models())
                    .await
                    .map_err(|_| anyhow!("omni_readiness_deadline"))??
            };
            if let Some(status) = sample {
                let phase = match status["phase"].as_str() {
                    Some("ready") => {
                        if !was_ready {
                            self.lifecycle.mark("model_ready");
                            if let Some(root) = observation_root {
                                observations::finish(root, &self.instance, 0, Metric::ModelReady, Outcome::Observed);
                            }
                        }
                        was_ready = true;
                        ResourcePhase::Resident
                    }
                    Some("loading") => ResourcePhase::Loading,
                    Some("warming") => ResourcePhase::Warming,
                    _ => bail!("omni_model_start_failed"),
                };
                lease.phase(phase);
                self.state.send_modify(|state| {
                    let owner = state["owner"].take();
                    *state = status;
                    state["owner"] = owner;
                });
            } else if was_ready {
                self.state.send_modify(|state| {
                    state["phase"] = json!("unreachable");
                    state["ready"] = json!(false);
                });
            }
            if was_ready {
                tokio::time::sleep(Duration::from_secs(2)).await;
            } else {
                tokio::time::sleep_until(
                    startup_deadline.min(tokio::time::Instant::now() + Duration::from_secs(1)),
                )
                .await;
            }
        }
    }
    async fn sample_models(&self) -> Result<Option<Value>> {
        let Some(endpoint) = self.endpoint.lock().unwrap().clone() else {
            return Ok(None);
        };
        let response = match endpoint
            .models()
            .timeout(Duration::from_secs(2))
            .send()
            .await
        {
            Ok(response) => response,
            // The claimed Python process already bound its listener. A timeout
            // is possible during service startup; a rejected TLS connection or
            // a missing listener invalidates this generation.
            Err(error) if error.is_connect() && !error.is_timeout() => {
                bail!("omni_endpoint_unverified")
            }
            Err(_) => return Ok(None),
        };
        Ok(self.project_models(response).await)
    }

    async fn project_models(&self, response: reqwest::Response) -> Option<Value> {
        if !self.matches_instance(&response) {
            return None;
        }
        if response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE {
            let phase = response
                .headers()
                .get("x-ai-tutor-omni-phase")?
                .to_str()
                .ok()?;
            return matches!(phase, "loading" | "warming" | "error")
                .then(|| json!({"phase":phase, "ready":false}));
        }
        if !response.status().is_success() {
            return None;
        }
        let bytes = bounded_response(response, OBSERVATION_LIMIT).await.ok()?;
        let models: Value = serde_json::from_slice(&bytes).ok()?;
        let runtime = &models["x_ai_tutor"]["runtime"];
        if !runtime.is_null() && runtime["instance_id"] != self.instance {
            return None;
        }
        ready_sample(&models)
    }
    fn matches_instance(&self, response: &reqwest::Response) -> bool {
        response
            .headers()
            .get("x-ai-tutor-omni-instance")
            .and_then(|id| id.to_str().ok())
            == Some(self.instance.as_str())
    }
    pub(crate) fn status(&self) -> Value {
        let mut status = self.state.borrow().clone();
        if *self.stop.borrow() && status["ready"] == true {
            status["ready"] = json!(false);
            status["phase"] = json!("stopping");
        }
        status["model"] = json!(MODEL);
        status["local"] = json!(true);
        status["owner_lifecycle"] = self.lifecycle.snapshot(&self.instance);
        status
    }
    pub(crate) fn ready(&self) -> bool {
        !*self.stop.borrow() && self.state.borrow()["ready"] == true
    }
    pub(crate) async fn stop(&self) {
        self.invalidate();
        let join = async {
            let mut task = self.task.lock().await;
            if let Some(handle) = task.as_mut() {
                let joined = handle.await;
                task.take();
                if joined.is_err() {
                    self.state.send_modify(|state| {
                        state["phase"] = json!("stop_unconfirmed");
                        state["ready"] = json!(false);
                    });
                }
            }
        };
        if tokio::time::timeout(Duration::from_secs(5), join)
            .await
            .is_err()
        {
            self.state.send_modify(|state| {
                if !matches!(
                    state["phase"].as_str(),
                    Some("stopped" | "error" | "stop_unconfirmed")
                ) {
                    state["phase"] = json!("stop_timeout");
                    state["ready"] = json!(false);
                }
            });
        }
    }
    pub(crate) async fn infer(&self, payload: Value) -> Result<Value> {
        self.infer_with_timeout(payload, REQUEST_TIMEOUT).await
    }

    pub(crate) async fn read_verbatim(&self, text: &str, voice: &str, speed: f32) -> Result<Vec<u8>> {
        ensure!(self.ready(), "omni_not_ready");
        ensure!((1..=320).contains(&text.chars().count()), "omni_speech_length");
        let endpoint = self.endpoint.lock().unwrap().clone().ok_or_else(|| anyhow!("omni_service_stopping"))?;
        let observation = OmniTeachingObservation::new();
        let request = endpoint.speech().timeout(Duration::from_secs(90))
            .header("x-ai-tutor-timeout-ms", "90000")
            .header("x-ai-tutor-omni-call", observation.call_id())
            .json(&json!({"model":MODEL,"input":text,"voice":voice,"speed":speed,"response_format":"wav"}));
        let call = TransportCall::dispatch(&self.lifecycle, &self.instance, &observation)?;
        let response = request.send().await.map_err(|error| {
            if error.is_connect() { call.finish(OmniTeachingPhase::NotAccepted); }
            error
        })?;
        ensure!(self.matches_instance(&response), "omni_response_instance_mismatch");
        call.headers(response.status().as_u16());
        ensure!(response.status().is_success(), "omni_speech_generation_failed");
        ensure!(response.headers().get("x-speech-validation").and_then(|h| h.to_str().ok()) == Some("model_text_match_only"),
            "omni_speech_not_verified");
        if speed != 1.0 {
            let applied = response.headers().get("x-speech-speed").and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<f32>().ok());
            ensure!(applied == Some(speed), "omni_speech_speed_not_verified");
        }
        ensure!(response.headers().get("content-type").and_then(|h| h.to_str().ok()).and_then(|v| v.split(';').next()) == Some("audio/wav"),
            "omni_speech_media_type");
        let bytes = bounded_response(response, crate::audio::MAX_OMNI_WAV_BYTES).await?;
        call.finish(OmniTeachingPhase::ResponseComplete);
        Ok(bytes)
    }
    pub(crate) async fn infer_with_timeout(
        &self,
        payload: Value,
        remaining: Duration,
    ) -> Result<Value> {
        self.infer_bounded(payload, remaining, MULTIMODAL_RESPONSE_LIMIT, &OmniTeachingObservation::new())
            .await
    }
    pub(crate) async fn infer_teaching_with_timeout(
        &self,
        payload: Value,
        remaining: Duration,
    ) -> Result<Value> {
        self.infer_teaching_observed(payload, remaining, &OmniTeachingObservation::new()).await
    }
    pub(crate) async fn infer_teaching_observed(
        &self, payload: Value, remaining: Duration, observation: &OmniTeachingObservation,
    ) -> Result<Value> {
        self.infer_bounded(payload, remaining, TEACHING_RESPONSE_LIMIT, observation).await
    }
    async fn infer_bounded(
        &self,
        payload: Value,
        remaining: Duration,
        limit: usize,
        observation: &OmniTeachingObservation,
    ) -> Result<Value> {
        let mut stop = self.stop.subscribe();
        tokio::select! {
            biased;
            _ = stop.wait_for(|requested| *requested) => bail!("omni_service_stopping"),
            result = self.infer_current(payload, remaining, limit, observation) => {
                ensure!(!*self.stop.borrow(), "omni_service_stopping");
                result
            }
        }
    }
    async fn infer_current(
        &self,
        mut payload: Value,
        remaining: Duration,
        limit: usize,
        observation: &OmniTeachingObservation,
    ) -> Result<Value> {
        let deadline = Instant::now() + request_budget(remaining)?;
        ensure!(self.ready(), "omni_not_ready");
        ensure!(
            payload["messages"]
                .as_array()
                .is_some_and(|messages| !messages.is_empty() && messages.len() <= 16),
            "omni_messages_invalid"
        );
        payload["model"] = json!(MODEL);
        payload["stream"] = json!(false);
        let audio_requested = payload["modalities"]
            .as_array()
            .is_some_and(|modes| modes.iter().any(|mode| mode == "audio"));
        let body = serde_json::to_vec(&payload)?;
        drop(payload);
        ensure!(body.len() <= 16 * 1024 * 1024, "omni_request_too_large");
        let remaining = request_budget(deadline.saturating_duration_since(Instant::now()))?;
        let endpoint = self
            .endpoint
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow!("omni_service_stopping"))?;
        let request = endpoint
            .chat()
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header("x-ai-tutor-timeout-ms", remaining.as_millis().to_string())
            .timeout(remaining)
            .header("x-ai-tutor-omni-call", observation.call_id())
            .body(body);
        let call = TransportCall::dispatch(&self.lifecycle, &self.instance, observation)?;
        let response = request.send()
            .await
            .map_err(|error| {
                if error.is_timeout() && (!error.is_connect() || Instant::now() >= deadline) {
                    anyhow!("omni_deadline")
                } else if error.is_connect() {
                    // TCP/TLS setup failed before the owned HTTP request could be sent.
                    call.finish(OmniTeachingPhase::NotAccepted);
                    anyhow!("omni_transport_failed")
                } else {
                    // EOF, reset, or other transport loss after handing off the POST.
                    anyhow!("omni_delivery_unknown")
                }
            })?;
        let matching_instance = self.matches_instance(&response);
        if matching_instance {
            call.headers(response.status().as_u16());
        }
        ensure!(
            response.status() != reqwest::StatusCode::GATEWAY_TIMEOUT,
            "omni_deadline"
        );
        ensure!(
            response.status().as_u16() != 499,
            "omni_client_disconnected"
        );
        ensure!(matching_instance, "omni_response_instance_mismatch");
        if response.status().is_server_error() {
            let status = response.status();
            let detail = bounded_response(response, 4096)
                .await
                .ok()
                .and_then(|body| serde_json::from_slice::<Value>(&body).ok());
            let code = detail
                .as_ref()
                .and_then(|body| body["error"]["code"].as_str());
            if status.as_u16() == 503 && matches!(code, Some("model_not_ready" | "service_busy" | "service_stopping")) {
                call.finish(OmniTeachingPhase::NotAccepted);
            }
            match (status.as_u16(), code) {
                (503, Some("model_not_ready" | "service_busy")) => bail!("omni_not_ready"),
                (503, Some("service_stopping")) => bail!("omni_service_stopping"),
                // The sidecar can return an internal error after losing its caller
                // monitor while an engine thread is still running.
                _ => bail!("omni_delivery_unknown"),
            }
        }
        ensure!(response.status().is_success(), "omni_request_rejected");
        let bytes = bounded_response(response, limit).await?;
        call.finish(OmniTeachingPhase::ResponseComplete);
        let value: Value = serde_json::from_slice(&bytes)?;
        ensure!(
            value["model"] == MODEL && value["x_ai_tutor"]["local_inference"] == true,
            "omni_response_model_mismatch"
        );
        let choices = value["choices"]
            .as_array()
            .ok_or_else(|| anyhow!("omni_choices_invalid"))?;
        ensure!(
            choices.len() == 1 && choices[0]["finish_reason"] == "stop",
            "omni_incomplete_response"
        );
        ensure!(
            choices[0]["message"]["content"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty()),
            "omni_empty_response"
        );
        let audio = &choices[0]["message"]["audio"];
        if audio_requested || !audio.is_null() {
            let data = audio["data"]
                .as_str()
                .ok_or_else(|| anyhow!("omni_audio_invalid"))?;
            crate::audio::validate_omni_wav(data)?;
            ensure!(
                audio["format"] == "wav" && audio["sample_rate"] == 24000,
                "omni_audio_format"
            );
            ensure!(
                audio["transcript"] == choices[0]["message"]["content"],
                "omni_audio_text_mismatch"
            );
        }
        ensure!(Instant::now() < deadline, "omni_deadline");
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_service_bundle(directory: &Path, contents: &[u8]) -> Result<()> {
        fs::create_dir_all(directory.join("vendor"))?;
        for name in SERVICE_FILES {
            fs::write(directory.join(name), contents)?;
        }
        Ok(())
    }

    #[cfg(any(unix, windows))]
    impl OmniRuntime {
        async fn run(self: Arc<Self>, owner: OwnedProcess, stop: watch::Receiver<bool>) {
            let project = tempfile::tempdir().unwrap();
            let deadline = tokio::time::Instant::now() + STARTUP_TIMEOUT;
            let lease = resources::acquire(
                project.path(),
                ModelRole::Omni,
                deadline,
                std::future::pending(),
            )
            .await
            .unwrap();
            self.lifecycle.acquired(lease.id());
            self.run_owned(owner, stop, lease, deadline, None).await;
        }
    }

    #[test]
    fn manifest_requires_the_complete_official_qwen_repository() {
        assert!(complete_official_manifest(&json!({
            "repository":MODEL_CHECKPOINT,"metadata_only":false
        })));
        for manifest in [
            json!({"repository":"Qwen2.5-Omni-7B-GPTQ-Int4","metadata_only":false}),
            json!({"repository":"unofficial/fork","metadata_only":false}),
            json!({"repository":MODEL_CHECKPOINT,"metadata_only":true}),
        ] {
            assert!(!complete_official_manifest(&manifest));
        }
    }

    #[test]
    fn prepare_rejects_oversized_manifest_before_launching_anything() -> Result<()> {
        let folder = tempfile::tempdir()?;
        for relative in [
            "runtime/omni-runtime/Scripts/python.exe",
            "models/qwen-omni/download-manifest.json",
        ] {
            let path = folder.path().join(relative);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, b"")?;
        }
        write_service_bundle(&folder.path().join("scripts/omni-service"), b"")?;
        fs::write(
            folder
                .path()
                .join("models/qwen-omni/download-manifest.json"),
            vec![b' '; MANIFEST_LIMIT + 1],
        )?;
        let error = OmniRuntime::prepare(folder.path())
            .err()
            .expect("oversized manifest accepted");
        assert_eq!(error.to_string(), "omni_model_manifest_too_large");
        Ok(())
    }

    #[test]
    fn installed_owner_requires_one_complete_bundle_and_never_mixes_checkout_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let checkout = dir.path().join("scripts/omni-service");
        let installed = dir.path().join("bin/omni-service");
        write_service_bundle(&checkout, b"# source")?;
        assert_eq!(
            service_entry(dir.path())?,
            checkout.join("managed_owner.py")
        );
        write_service_bundle(&installed, b"# installed")?;
        assert_eq!(
            service_entry(dir.path())?,
            installed.join("managed_owner.py")
        );
        for name in SERVICE_FILES {
            let file = installed.join(name);
            fs::remove_file(&file)?;
            assert_eq!(
                service_entry(dir.path()).unwrap_err().to_string(),
                "omni_program_bundle_incomplete",
                "accepted missing {name} despite the incomplete installed directory"
            );
            fs::write(file, b"# installed")?;
        }
        Ok(())
    }

    #[test]
    fn budget_clamps_long_calls_and_rejects_exhausted_time_before_dispatch() {
        assert!(request_budget(Duration::ZERO).is_err());
        assert!(request_budget(Duration::from_micros(999)).is_err());
        assert_eq!(
            request_budget(Duration::from_millis(1)).unwrap(),
            Duration::from_millis(1)
        );
        assert_eq!(
            request_budget(Duration::from_secs(90)).unwrap(),
            Duration::from_secs(90)
        );
        assert_eq!(request_budget(Duration::MAX).unwrap(), REQUEST_TIMEOUT);
    }

    #[tokio::test]
    async fn chunked_oversize_is_rejected_before_server_finishes_sending() -> Result<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let (done, hold) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let (mut connection, _) = listener.accept().await?;
            let mut request = [0; 1024];
            connection.read(&mut request).await?;
            connection.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nabcd\r\n5\r\nefghi\r\n").await?;
            let _ = hold.await;
            Ok::<(), std::io::Error>(())
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()?;
        let response = client
            .get(format!("http://127.0.0.1:{port}/synthetic"))
            .send()
            .await?;
        assert!(response.content_length().is_none());
        let error = tokio::time::timeout(Duration::from_secs(1), bounded_response(response, 8))
            .await?
            .unwrap_err();
        assert_eq!(error.to_string(), "omni_response_too_large");
        let _ = done.send(());
        server.await??;
        Ok(())
    }

    #[test]
    fn ready_observations_keep_legacy_models_and_project_only_known_facts() {
        let mut models = json!({"object":"list", "data":[{"id":MODEL,"local":true}]});
        assert_eq!(
            ready_sample(&models).unwrap(),
            json!({"phase":"ready", "ready":true})
        );
        let sample = json!({"schema_version":1, "instance_id":uuid::Uuid::new_v4().simple().to_string(),
            "queued":1, "active":{"work_id":3,"operation":"chat","caller_cancelled":true},
            "events":[{"seq":7,"elapsed_ms":95,"work_id":3,"operation":"chat","event":"caller_cancelled",
                "phase":"running","reason":"disconnect"}]});
        models["data"][0]["teaching_scene_reply"] = json!("future_version");
        assert!(ready_sample(&models).unwrap().get("teaching_scene_reply").is_none());
        models["data"][0]["teaching_scene_reply"] = json!("teaching_scene_reply_v1");
        assert_eq!(ready_sample(&models).unwrap()["teaching_scene_reply"], "teaching_scene_reply_v1");
        models["x_ai_tutor"]["runtime"] = sample.clone();
        models["x_ai_tutor"]["runtime"]["unexpected_content"] = json!("synthetic private content");
        models["x_ai_tutor"]["runtime"]["events"][0]["arbitrary"] =
            json!("synthetic private content");
        assert_eq!(ready_sample(&models).unwrap()["runtime"], sample);
        models["x_ai_tutor"]["runtime"]["events"][0]["reason"] = json!("synthetic private content");
        assert!(ready_sample(&models).unwrap().get("runtime").is_none());
        models["data"][0]["local"] = json!(false);
        assert!(ready_sample(&models).is_none());
    }

    #[cfg(unix)]
    fn fixture_python() -> PathBuf {
        PathBuf::from("python3")
    }

    #[cfg(windows)]
    fn fixture_python() -> PathBuf {
        std::env::var_os("AI_TUTOR_C5_WINDOWS_PYTHON")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../runtime/omni-runtime/Scripts/python.exe")
            })
    }

    #[cfg(any(unix, windows))]
    fn test_owner(
        port: u16,
        fixture: Option<&str>,
    ) -> Result<(Arc<OmniRuntime>, OwnedProcess, watch::Receiver<bool>)> {
        let (state, _) = watch::channel(json!({"phase":"starting", "ready":false}));
        let (stop, receiver) = watch::channel(false);
        let runtime = Arc::new(OmniRuntime {
            lifecycle: Arc::new(OwnerLifecycle::new()),
            owner_script: PathBuf::new(),
            endpoint: Mutex::new(None),
            instance: uuid::Uuid::new_v4().simple().to_string(),
            port,
            state,
            stop,
            task: AsyncMutex::new(None),
        });
        let mut command = tokio::process::Command::new(fixture_python());
        #[cfg(windows)]
        command.creation_flags(CREATION_NO_WINDOW);
        let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/omni-service");
        command.args(["-S", "-u"]);
        if let Some(mode) = fixture {
            command.arg(scripts.join("test_managed_owner.py")).args([
                "--fixture",
                mode,
                &runtime.instance,
                &port.to_string(),
            ]);
        } else {
            command.arg(scripts.join("managed_owner.py")).args([
                "--instance",
                &runtime.instance,
                "--port",
                &port.to_string(),
            ]);
        }
        let owned = OwnedProcess::spawn(&mut command, &runtime.instance, port)?;
        Ok((runtime, owned, receiver))
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stop_confirms_its_child_exit_and_leaves_unrelated_process_running() -> Result<()> {
        let (runtime, owned, receiver) = test_owner(PORT, None)?;
        let mut unrelated = tokio::process::Command::new("sleep")
            .arg("30")
            .kill_on_drop(true)
            .spawn()?;
        *runtime.task.lock().await = Some(tokio::spawn(runtime.clone().run(owned, receiver)));
        runtime.stop().await;
        let status = runtime.status();
        assert_eq!(status["phase"], "stopped");
        assert_eq!(status["process_exit_confirmed"], true);
        assert_eq!(status["owner"]["interpreter_exit"], "confirmed");
        assert_eq!(status["owner"]["managed_descendants_exit"], "unobserved");
        assert_eq!(status["owner"]["forced"], false);
        runtime.stop().await;
        assert_eq!(runtime.status(), status);
        assert!(unrelated.try_wait()?.is_none());
        unrelated.kill().await?;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn occupied_port_is_preserved_without_sending_a_model_or_credential_request() -> Result<()>
    {
        let foreign = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        foreign.set_nonblocking(true)?;
        let (runtime, owned, receiver) = test_owner(foreign.local_addr()?.port(), None)?;
        tokio::time::timeout(Duration::from_secs(9), runtime.clone().run(owned, receiver)).await?;
        let status = runtime.status();
        assert_eq!(status["phase"], "error");
        assert_eq!(status["error"], "omni_port_occupied");
        assert_eq!(status["owner"]["endpoint"], "occupied");
        assert_eq!(status["owner"]["direct_child_exit"], "confirmed");
        assert_eq!(status["owner"]["gpu_memory"], "unobserved");
        assert_eq!(
            foreign.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        Ok(())
    }

    #[cfg(any(unix, windows))]
    async fn fixture_runtime(mode: &str, ready: bool) -> Result<Arc<OmniRuntime>> {
        let port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
        fixture_at(port, mode, ready).await
    }

    #[cfg(any(unix, windows))]
    async fn fixture_at(port: u16, mode: &str, ready: bool) -> Result<Arc<OmniRuntime>> {
        let (runtime, owned, receiver) = test_owner(port, Some(mode))?;
        let mut observed = runtime.state.subscribe();
        *runtime.task.lock().await = Some(tokio::spawn(runtime.clone().run(owned, receiver)));
        tokio::time::timeout(
            Duration::from_secs(6),
            observed.wait_for(|s| {
                s["owner"]["endpoint"] == "bound_by_interpreter" && (!ready || s["ready"] == true)
            }),
        )
        .await??;
        Ok(runtime)
    }

    #[cfg(any(unix, windows))]
    fn message(text: &str) -> Value {
        json!({"messages":[{"role":"user","content":text}]})
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    #[cfg_attr(windows, ignore = "requires the candidate Windows Python venv")]
    async fn owned_work_pipe_correlates_dispatch_and_worker_exit_independently() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let release = dir.path().join("return-worker");
        let runtime = fixture_runtime(&format!("observed-work={}", release.display()), true).await?;
        async fn wait_work(runtime: &OmniRuntime, id: &str, event: &str) -> Result<()> {
            tokio::time::timeout(Duration::from_secs(4), async {
                loop {
                    if runtime.status()["owner_lifecycle"]["work_events"].as_array().unwrap()
                        .iter().any(|v| v["call_id"] == id && v["event"] == event) { return; }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await?;
            Ok(())
        }
        let checked = async {
            let first = OmniTeachingObservation::new();
            let observe = first.clone();
            let active = runtime.clone();
            let task = tokio::spawn(async move {
                active.infer_teaching_observed(message("hold-observed-work"), Duration::from_secs(8), &observe).await
            });
            wait_work(&runtime, first.call_id(), "engine_started").await?;
            task.abort();
            let _ = task.await;
            assert_eq!(first.phase(), OmniTeachingPhase::DeliveryUnknown);
            assert_eq!(first.evidence()["instance_id"],runtime.instance);
            wait_work(&runtime, first.call_id(), "caller_cancelled").await?;
            let held = runtime.status()["owner_lifecycle"].clone();
            assert_eq!(held["work_observation"], "negotiated");
            assert_eq!(held["lease"],"held");
            assert!(held["lease_id"].as_u64().is_some());
            assert!(held["transport_events"].as_array().unwrap().iter()
                .any(|v| v["call_id"]==first.call_id() && v["event"]=="waiter_ended_unknown"));
            assert!(!held["work_events"].as_array().unwrap().iter()
                .any(|v| v["call_id"]==first.call_id() && v["event"]=="engine_exited"));
            std::fs::write(&release,b"done")?;
            wait_work(&runtime, first.call_id(), "engine_exited").await?;
            let second=OmniTeachingObservation::new();
            runtime.infer_teaching_observed(message("fresh followup"),Duration::from_secs(4),&second).await?;
            assert_eq!(second.phase(),OmniTeachingPhase::ResponseComplete);
            assert_eq!(second.response_status(),Some(200));
            assert_ne!(second.call_id(),first.call_id());
            let wav=runtime.read_verbatim("test speech", "Chelsie", 0.85).await?;
            assert_eq!(&wav[..4], b"RIFF");
            assert_eq!(wav.len(),44+480*2);
            let facts=runtime.status()["owner_lifecycle"].clone();
            let speech=facts["work_events"].as_array().unwrap().iter()
                .find(|v| v["event"]=="engine_exited" && v["operation"]=="speech").unwrap();
            assert!(facts["transport_events"].as_array().unwrap().iter()
                .any(|v| v["call_id"] == speech["call_id"] && v["event"]=="response_complete"));
            let status=runtime.status()["owner_lifecycle"].to_string();
            assert!(!status.contains("hold-observed-work") && !status.contains("fresh followup"));
            Ok::<(),anyhow::Error>(())
        }.await;
        std::fs::write(&release,b"done")?;
        runtime.stop().await;
        checked?;
        assert_eq!(runtime.status()["owner_lifecycle"]["lease"],"released");
        Ok(())
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    #[cfg_attr(windows, ignore = "requires the candidate Windows Python venv")]
    async fn older_sidecar_with_no_work_observer_keeps_private_tls_teaching() -> Result<()> {
        let runtime = fixture_runtime("old-observer", true).await?;
        let reply=runtime.infer(message("still teach")).await;
        runtime.stop().await;
        assert_eq!(reply?["choices"][0]["message"]["content"],"synthetic");
        let lifecycle=runtime.status()["owner_lifecycle"].clone();
        assert_eq!(lifecycle["work_observation"],"unsupported");
        assert_eq!(lifecycle["work_events"], json!([]));
        assert_eq!(lifecycle["lease"],"released");
        Ok(())
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    #[cfg_attr(windows, ignore = "requires the candidate Windows Python venv")]
    async fn authenticated_keepalive_and_fresh_connection_each_deliver_to_owned_service()
    -> Result<()> {
        let runtime = fixture_runtime("pool", true).await?;
        let first = runtime.infer(message("synthetic-pool")).await?;
        let second = runtime.infer(message("close-pool")).await?;
        let third = runtime.infer(message("synthetic-reconnect")).await?;
        assert!(first["fixture_connection"].is_number());
        assert_eq!(first["fixture_connection"], second["fixture_connection"]);
        assert_ne!(second["fixture_connection"], third["fixture_connection"]);
        runtime.stop().await;
        Ok(())
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    #[cfg_attr(windows, ignore = "requires the candidate Windows Python venv")]
    async fn recycled_port_receives_zero_http_bytes_before_owner_exit_is_observed() -> Result<()> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let runtime = fixture_runtime("retire-listener", true).await?;
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/omni-service/test_managed_owner.py");
        let mut foreign = tokio::process::Command::new(fixture_python())
            .args(["-S", "-u"])
            .arg(script)
            .arg("--replacement")
            .arg(runtime.port.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut events = BufReader::new(foreign.stdout.take().unwrap()).lines();
        async fn event(
            events: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
        ) -> Result<Value> {
            let line = tokio::time::timeout(Duration::from_secs(6), events.next_line())
                .await??
                .ok_or_else(|| anyhow!("replacement_fixture_exited"))?;
            Ok(serde_json::from_str(&line)?)
        }
        assert_eq!(event(&mut events).await?["event"], "prepared");
        // A real validated POST returns on the old channel, and its interpreter
        // stays alive after closing its listener. Reuse the exact port immediately.
        runtime
            .infer(message("close owned fixture listener"))
            .await?;
        foreign.stdin.as_mut().unwrap().write_all(b"bind\n").await?;
        assert_eq!(event(&mut events).await?["event"], "listening");
        let error = runtime
            .infer(message("synthetic private learner content"))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "omni_transport_failed");
        let received = event(&mut events).await?;
        assert_eq!(
            received,
            json!({"event":"connection","tls_established":false,
                                    "first_record":"tls_handshake","http_bytes":0})
        );
        assert!(foreign.try_wait()?.is_none());
        runtime.stop().await;
        assert_eq!(runtime.status()["owner"]["endpoint"], "occupied");
        assert!(foreign.try_wait()?.is_none());
        foreign.stdin.take();
        assert!(
            tokio::time::timeout(Duration::from_secs(5), foreign.wait())
                .await??
                .success()
        );
        Ok(())
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    #[cfg_attr(windows, ignore = "requires the candidate Windows Python venv")]
    async fn prior_pipe_proof_and_retired_tls_client_cannot_authorize_new_instance() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let record = temp.path().join("synthetic-challenge");
        let old = fixture_runtime(&format!("record-proof={}", record.display()), true).await?;
        let stale = old.endpoint.lock().unwrap().clone().unwrap();
        let port = old.port;
        old.stop().await;
        assert!(old.endpoint.lock().unwrap().is_none());
        let (replay, owned, receiver) =
            test_owner(port, Some(&format!("replay-proof={}", record.display())))?;
        tokio::time::timeout(Duration::from_secs(6), replay.clone().run(owned, receiver)).await?;
        assert_eq!(replay.status()["error"], "omni_interpreter_proof_failed");
        assert!(replay.endpoint.lock().unwrap().is_none());
        let new = fixture_at(port, "wire", true).await?;
        assert_ne!(old.instance, new.instance);
        assert!(
            stale
                .chat()
                .json(&message("synthetic stale call"))
                .send()
                .await
                .is_err()
        );
        assert_eq!(
            new.infer(message("new owner")).await?["choices"][0]["message"]["content"],
            "synthetic"
        );
        new.stop().await;
        Ok(())
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    #[cfg_attr(windows, ignore = "requires the candidate Windows Python venv")]
    async fn owned_omni_post_read_in_full_before_connection_loss_has_unknown_delivery() -> Result<()>
    {
        let folder = tempfile::tempdir()?;
        let received = folder.path().join("received");
        let mode = format!("drop-after-body={}", received.display());
        let runtime = fixture_runtime(&mode, true).await?;
        let error = runtime
            .infer_teaching_with_timeout(message("test-missing-reply"), Duration::from_secs(3))
            .await
            .unwrap_err();
        runtime.stop().await;
        assert_eq!(error.to_string(), "omni_delivery_unknown");
        assert_eq!(fs::read(received)?, b"POST\n");
        Ok(())
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    #[cfg_attr(windows, ignore = "requires the candidate Windows Python venv")]
    async fn owner_exit_after_tls_headers_before_body_cannot_retarget_inflight_stream() -> Result<()>
    {
        let runtime = fixture_runtime("exit-before-body", true).await?;
        let endpoint = runtime.endpoint.lock().unwrap().clone().unwrap();
        let mut status = runtime.state.subscribe();
        let (release, hold) = tokio::sync::oneshot::channel();
        let marker = b"synthetic content held by the caller";
        let upload = futures_util::stream::once(async move {
            hold.await.map_err(std::io::Error::other)?;
            Ok::<_, std::io::Error>(&marker[..])
        });
        let request = tokio::spawn(async move {
            endpoint
                .chat()
                .header(reqwest::header::CONTENT_LENGTH, marker.len())
                .body(reqwest::Body::wrap_stream(upload))
                .send()
                .await
        });
        // The child exits at the first authenticated POST headers, before its body reader.
        tokio::time::timeout(
            Duration::from_secs(6),
            status.wait_for(|s| {
                s["phase"] == "error" && s["owner"]["interpreter_exit"] == "confirmed"
            }),
        )
        .await??;
        let replacement =
            tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, runtime.port)).await?;
        let _ = release.send(());
        assert!(
            tokio::time::timeout(Duration::from_secs(2), request)
                .await??
                .is_err()
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(200), replacement.accept())
                .await
                .is_err()
        );
        runtime.stop().await;
        Ok(())
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    #[cfg_attr(windows, ignore = "requires the candidate Windows Python venv")]
    async fn missing_transport_and_invalid_private_anchor_never_create_client() -> Result<()> {
        let port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
        for (mode, reason) in [
            ("legacy", "omni_transport_version"),
            ("bad-anchor", "omni_transport_identity_invalid"),
        ] {
            let (runtime, owned, receiver) = test_owner(port, Some(mode))?;
            tokio::time::timeout(Duration::from_secs(8), runtime.clone().run(owned, receiver))
                .await?;
            assert_eq!(runtime.status()["error"], reason);
            assert!(runtime.endpoint.lock().unwrap().is_none());
            assert_eq!(runtime.status()["owner"]["interpreter_exit"], "confirmed");
        }
        Ok(())
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    #[cfg_attr(windows, ignore = "requires the candidate Windows Python venv")]
    async fn teaching_envelope_and_pcm_structure_are_checked_on_authenticated_wire() -> Result<()> {
        let runtime = fixture_runtime("oversize-teaching", true).await?;
        let error = runtime
            .infer_teaching_with_timeout(message("test"), Duration::from_secs(3))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "omni_response_too_large");
        let raw = runtime.infer(message("test raw cap")).await?;
        assert_eq!(
            raw["choices"][0]["message"]["content"]
                .as_str()
                .unwrap()
                .len(),
            TEACHING_RESPONSE_LIMIT
        );
        runtime.stop().await;
        let audio = fixture_runtime("bad-wav", true).await?;
        assert_eq!(
            audio
                .infer(message("malformed fixture PCM"))
                .await
                .unwrap_err()
                .to_string(),
            "omni_audio_container"
        );
        audio.stop().await;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn authenticated_owned_endpoint_recovers_and_cannot_be_started_twice() -> Result<()> {
        let runtime = fixture_runtime("wire", true).await?;
        assert_eq!(
            runtime.start(Path::new("unused")).unwrap_err().to_string(),
            "omni_already_started"
        );
        assert_eq!(runtime.status()["runtime"]["instance_id"], runtime.instance);
        let response = runtime
            .infer(json!({"messages":[{"role":"user","content":"synthetic"}]}))
            .await?;
        assert_eq!(response["choices"][0]["message"]["content"], "synthetic");
        let mut missing_audio = message("synthetic audio request");
        missing_audio["modalities"] = json!(["text", "audio"]);
        assert_eq!(
            runtime.infer(missing_audio).await.unwrap_err().to_string(),
            "omni_audio_invalid"
        );
        runtime.stop().await;
        assert_eq!(runtime.status()["owner"]["endpoint"], "unavailable");
        assert_eq!(runtime.status()["owner"]["forced"], false);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn production_start_waits_before_spawn_retries_after_failure_and_holds_lease_through_stop()
    -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let bin = root.join("runtime/omni-runtime/Scripts/python.exe");
        fs::create_dir_all(bin.parent().unwrap())?;
        let interpreter = std::process::Command::new(fixture_python())
            .args(["-c", "import sys; print(sys.executable)"])
            .output()?;
        ensure!(interpreter.status.success(), "fixture_python_missing");
        std::os::unix::fs::symlink(std::str::from_utf8(&interpreter.stdout)?.trim(), bin)?;
        let model = root.join("models/qwen-omni");
        fs::create_dir_all(&model)?;
        fs::write(
            model.join("download-manifest.json"),
            serde_json::to_vec(&json!({"repository":MODEL_CHECKPOINT,"metadata_only":false}))?,
        )?;
        let bundle = root.join("bin/omni-service");
        write_service_bundle(&bundle, b"")?;
        let scripts = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/omni-service")
            .canonicalize()?;
        fs::write(
            bundle.join("managed_owner.py"),
            format!(
                r#"
import argparse, asyncio, sys
from pathlib import Path
sys.path.insert(0, {})
from test_managed_owner import fixture
args = argparse.ArgumentParser()
args.add_argument("--instance")
args.add_argument("--port", type=int)
options = args.parse_args()
with open("spawned", "a") as launches:
    print(options.instance, file=launches)
raise SystemExit(asyncio.run(fixture(Path("fixture-mode").read_text(), options.instance, options.port)))
"#,
                json!(scripts)
            ),
        )?;
        let port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
        let prepared = || -> Result<Arc<OmniRuntime>> {
            let mut runtime = OmniRuntime::prepare(root)?;
            Arc::get_mut(&mut runtime).unwrap().port = port;
            runtime.start(root)?;
            Ok(runtime)
        };
        let occupied = resources::acquire(
            root,
            ModelRole::FinalAsr,
            tokio::time::Instant::now() + Duration::from_secs(2),
            std::future::pending(),
        )
        .await?;
        let waiting = prepared()?;
        tokio::time::timeout(Duration::from_secs(3), async {
            while resources::snapshot(root)["queued"] != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        waiting.stop().await;
        assert!(!root.join("spawned").exists());
        assert_eq!(resources::snapshot(root)["active"][0]["role"], "final_asr");
        occupied.finish(true);

        fs::write(root.join("fixture-mode"), "model-failed")?;
        let failed = prepared()?;
        let mut state = failed.state.subscribe();
        tokio::time::timeout(
            Duration::from_secs(8),
            state.wait_for(|s| s["phase"] == "error"),
        )
        .await??;
        assert_eq!(failed.status()["error"], "omni_model_start_failed");
        assert!(
            resources::snapshot(root)["active"]
                .as_array()
                .unwrap()
                .is_empty()
        );

        fs::write(root.join("fixture-mode"), "hold-stop")?;
        let retried = prepared()?;
        let mut state = retried.state.subscribe();
        tokio::time::timeout(
            Duration::from_secs(8),
            state.wait_for(|s| s["ready"] == true),
        )
        .await??;
        assert_eq!(resources::snapshot(root)["active"][0]["phase"], "resident");
        assert_ne!(failed.instance, retried.instance);
        assert_eq!(
            retried.infer(message("synthetic retry")).await?["choices"][0]["message"]["content"],
            "synthetic"
        );
        let waiter = tokio::spawn({
            let runtime = retried.clone();
            async move { runtime.stop().await }
        });
        tokio::time::timeout(
            Duration::from_secs(2),
            state.wait_for(|s| s["phase"] == "stopping"),
        )
        .await??;
        waiter.abort();
        let _ = waiter.await;
        assert_eq!(resources::snapshot(root)["active"][0]["phase"], "stopping");
        retried.stop().await;
        assert_eq!(retried.status()["owner"]["interpreter_exit"], "confirmed");
        assert_eq!(retried.status()["owner"]["forced"], true);
        assert!(
            resources::snapshot(root)["active"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(fs::read_to_string(root.join("spawned"))?.lines().count(), 2);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stale_service_identity_cannot_certify_readiness_or_deliver_an_old_reply() -> Result<()>
    {
        let stale = fixture_runtime("stale", false).await?;
        assert!(stale.sample_models().await?.is_none());
        assert!(!stale.ready());
        stale.stop().await;
        let old_answer = fixture_runtime("stale-answer", true).await?;
        let err = old_answer
            .infer(json!({"messages":[{"role":"user","content":"synthetic"}]}))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "omni_response_instance_mismatch");
        old_answer.stop().await;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancelled_stop_waiter_retains_cleanup_and_only_escalates_after_grace() -> Result<()> {
        let runtime = fixture_runtime("hang", false).await?;
        let mut states = runtime.state.subscribe();
        let caller = tokio::spawn({
            let runtime = runtime.clone();
            async move { runtime.stop().await }
        });
        tokio::time::timeout(
            Duration::from_secs(2),
            states.wait_for(|s| s["phase"] == "stopping"),
        )
        .await??;
        caller.abort();
        let _ = caller.await;
        assert_eq!(runtime.status()["owner"]["forced"], false);
        runtime.stop().await;
        let status = runtime.status();
        assert_eq!(status["phase"], "stopped");
        assert_eq!(status["owner"]["forced"], true);
        assert_eq!(status["owner"]["interpreter_exit"], "confirmed");
        assert_eq!(status["owner"]["endpoint"], "unavailable");
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn invalid_private_proof_never_authorizes_start_or_interpreter_exit_claim() -> Result<()>
    {
        let (runtime, owned, rx) = test_owner(PORT, Some("wrong-proof"))?;
        tokio::time::timeout(Duration::from_secs(6), runtime.clone().run(owned, rx)).await?;
        let status = runtime.status();
        assert_eq!(status["error"], "omni_interpreter_proof_failed");
        assert_eq!(status["phase"], "stop_unconfirmed");
        assert_eq!(status["process_exit_confirmed"], true);
        assert_eq!(status["owner"]["interpreter_exit"], "unobserved");
        assert_eq!(status["owner"]["endpoint"], "unobserved");
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn model_start_failure_observation_retires_owned_service_before_readiness_deadline()
    -> Result<()> {
        let port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
        let (runtime, owned, rx) = test_owner(port, Some("model-failed"))?;
        tokio::time::timeout(Duration::from_secs(6), runtime.clone().run(owned, rx)).await?;
        let status = runtime.status();
        assert_eq!(status["error"], "omni_model_start_failed");
        assert_eq!(status["owner"]["interpreter_exit"], "confirmed");
        assert_eq!(status["owner"]["endpoint"], "unavailable");
        assert_eq!(status["owner"]["forced"], false);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn wire_disconnect_and_inflight_owner_stop_are_distinct_terminal_results() -> Result<()> {
        let payload = json!({"messages":[{"role":"user","content":"synthetic"}]});
        let disconnected = fixture_runtime("http499", true).await?;
        assert_eq!(
            disconnected
                .infer(payload.clone())
                .await
                .unwrap_err()
                .to_string(),
            "omni_client_disconnected"
        );
        disconnected.stop().await;
        let runtime = fixture_runtime("late-stop", true).await?;
        let request = tokio::spawn({
            let owner = runtime.clone();
            async move { owner.infer(payload).await }
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            while !runtime
                .sample_models()
                .await
                .ok()
                .flatten()
                .is_some_and(|s| s["runtime"]["active"]["operation"] == "chat")
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        runtime.stop().await;
        assert_eq!(
            request.await?.unwrap_err().to_string(),
            "omni_service_stopping"
        );
        assert_eq!(
            runtime.infer(json!({})).await.unwrap_err().to_string(),
            "omni_service_stopping"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unexpected_owned_child_exit_invalidates_a_still_open_http_call() -> Result<()> {
        let runtime = fixture_runtime("exit-during-request", true).await?;
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            runtime.infer(json!({"messages":[{"role":"user","content":"synthetic"}]})),
        )
        .await?
        .unwrap_err();
        assert_eq!(error.to_string(), "omni_service_stopping");
        runtime.stop().await;
        let status = runtime.status();
        assert_eq!(status["phase"], "error");
        assert_eq!(status["owner"]["direct_child_exit"], "confirmed");
        assert_eq!(status["owner"]["forced"], false);
        Ok(())
    }
}
