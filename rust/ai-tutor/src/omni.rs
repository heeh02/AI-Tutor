use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use std::sync::Arc;
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::task::JoinHandle;
#[path = "omni_owner.rs"]
mod owner;
use owner::OwnedProcess;

const PORT: u16 = 18870;
const MODEL_CHECKPOINT: &str = "Qwen/Qwen2.5-Omni-7B-GPTQ-Int4";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
const OBSERVATION_LIMIT: usize = 32 * 1024;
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

const SERVICE_PROGRAMS: [&str; 5] = [
    "server.py",
    "engine.py",
    "contract.py",
    "inference_lifecycle.py",
    "managed_owner.py",
];

fn service_entry(root: &Path) -> Result<PathBuf> {
    let installed = root.join("bin/omni-service");
    let directory = match installed.try_exists()? {
        true => installed,
        false => root.join("scripts/omni-service"),
    };
    ensure!(
        SERVICE_PROGRAMS
            .iter()
            .all(|name| directory.join(name).is_file()),
        "omni_program_bundle_incomplete"
    );
    Ok(directory.join("managed_owner.py"))
}

pub(crate) struct OmniRuntime {
    owner_script: PathBuf,
    client: reqwest::Client,
    token: String,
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
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(2))
            .timeout(REQUEST_TIMEOUT)
            .build()?;
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let (state, _) = watch::channel(json!({"phase":"starting","ready":false}));
        let (stop, _) = watch::channel(false);
        Ok(Arc::new(Self {
            owner_script,
            client,
            token,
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
            .current_dir(root)
            .env_remove("AI_TUTOR_OMNI_TOKEN")
            .env_remove("PYTHONPATH")
            .env_remove("PYTHONHOME")
            .env("AI_TUTOR_OMNI_ATTENTION", "sdpa")
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .env("PYTHONUTF8", "1");
        #[cfg(windows)]
        command.creation_flags(CREATION_NO_WINDOW);
        let child = OwnedProcess::spawn(&mut command, &self.instance, self.port)?;
        *task = Some(handle.spawn(self.clone().run(child, self.stop.subscribe())));
        Ok(())
    }
    async fn run(self: Arc<Self>, mut owner: OwnedProcess, mut stop: watch::Receiver<bool>) {
        self.state
            .send_modify(|state| state["owner"] = owner.evidence());
        let outcome = self.monitor_owned(&mut owner, &mut stop).await;
        // A failed or exited owner invalidates in-flight HTTP work before cleanup.
        self.stop.send_replace(true);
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
    ) -> Result<()> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        // Even an immediate stop can identify this gated interpreter. No start
        // frame is sent after cancellation; a silent/impaired bootstrap is bounded.
        tokio::time::timeout_at(deadline, owner.claim())
            .await
            .map_err(|_| anyhow!("omni_owner_gate_timeout"))??;
        tokio::select! {
            biased;
            _ = stop.wait_for(|requested| *requested) => return Ok(()),
            release = tokio::time::timeout_at(deadline, owner.release_gate(&self.token)) => {
                release.map_err(|_| anyhow!("omni_owner_gate_timeout"))??;
            }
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
            outcome = self.observe() => outcome,
        }
    }
    async fn observe(&self) -> Result<()> {
        let startup_deadline = Instant::now() + Duration::from_secs(600);
        let mut was_ready = false;
        loop {
            if let Some(status) = self.sample_models().await {
                ensure!(status["ready"] == true, "omni_model_start_failed");
                was_ready = true;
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
            } else if Instant::now() >= startup_deadline {
                bail!("omni_readiness_deadline");
            }
            tokio::time::sleep(Duration::from_secs(if was_ready { 2 } else { 1 })).await;
        }
    }
    async fn sample_models(&self) -> Option<Value> {
        let response = self
            .client
            .get(format!("http://127.0.0.1:{}/v1/models", self.port))
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .ok()?;
        if !self.matches_instance(&response) {
            return None;
        }
        if response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE
            && response
                .headers()
                .get("x-ai-tutor-omni-phase")
                .and_then(|phase| phase.to_str().ok())
                == Some("error")
        {
            return Some(json!({"phase":"error", "ready":false}));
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
        status
    }
    pub(crate) fn ready(&self) -> bool {
        !*self.stop.borrow() && self.state.borrow()["ready"] == true
    }
    pub(crate) async fn stop(&self) {
        self.stop.send_replace(true);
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
    pub(crate) async fn infer_with_timeout(
        &self,
        payload: Value,
        remaining: Duration,
    ) -> Result<Value> {
        let mut stop = self.stop.subscribe();
        tokio::select! {
            biased;
            _ = stop.wait_for(|requested| *requested) => bail!("omni_service_stopping"),
            result = self.infer_current(payload, remaining) => {
                ensure!(!*self.stop.borrow(), "omni_service_stopping");
                result
            }
        }
    }
    async fn infer_current(&self, mut payload: Value, remaining: Duration) -> Result<Value> {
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
        let body = serde_json::to_vec(&payload)?;
        ensure!(body.len() <= 16 * 1024 * 1024, "omni_request_too_large");
        let mut authorization = HeaderValue::from_str(&format!("Bearer {}", self.token))?;
        authorization.set_sensitive(true);
        let remaining = request_budget(deadline.saturating_duration_since(Instant::now()))?;
        let response = self
            .client
            .post(format!(
                "http://127.0.0.1:{}/v1/chat/completions",
                self.port
            ))
            .header(AUTHORIZATION, authorization)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header("x-ai-tutor-timeout-ms", remaining.as_millis().to_string())
            .timeout(remaining)
            .body(body)
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() && (!error.is_connect() || Instant::now() >= deadline) {
                    anyhow!("omni_deadline")
                } else {
                    anyhow!("omni_transport_failed")
                }
            })?;
        ensure!(
            response.status() != reqwest::StatusCode::GATEWAY_TIMEOUT,
            "omni_deadline"
        );
        ensure!(
            response.status().as_u16() != 499,
            "omni_client_disconnected"
        );
        ensure!(response.status().is_success(), "omni_request_rejected");
        ensure!(
            self.matches_instance(&response),
            "omni_response_instance_mismatch"
        );
        let bytes = bounded_response(response, 32 * 1024 * 1024).await?;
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
        if let Some(audio) = choices[0]["message"]["audio"].get("data") {
            let data = audio
                .as_str()
                .ok_or_else(|| anyhow!("omni_audio_invalid"))?;
            ensure!(data.len() <= 24 * 1024 * 1024, "omni_audio_too_large");
            let bytes = STANDARD
                .decode(data)
                .map_err(|_| anyhow!("omni_audio_invalid"))?;
            ensure!(
                bytes.len() >= 44 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE",
                "omni_audio_invalid"
            );
            ensure!(
                choices[0]["message"]["audio"]["format"] == "wav"
                    && choices[0]["message"]["audio"]["sample_rate"] == 24000,
                "omni_audio_format"
            );
            ensure!(
                choices[0]["message"]["audio"]["transcript"] == choices[0]["message"]["content"],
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
        let programs = folder.path().join("scripts/omni-service");
        fs::create_dir_all(&programs)?;
        for name in SERVICE_PROGRAMS {
            fs::write(programs.join(name), b"")?;
        }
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
        fs::create_dir_all(&checkout)?;
        for name in SERVICE_PROGRAMS {
            fs::write(checkout.join(name), b"# source")?;
        }
        assert_eq!(
            service_entry(dir.path())?,
            checkout.join("managed_owner.py")
        );
        fs::create_dir_all(&installed)?;
        for name in SERVICE_PROGRAMS {
            fs::write(installed.join(name), b"# installed")?;
        }
        assert_eq!(
            service_entry(dir.path())?,
            installed.join("managed_owner.py")
        );
        fs::remove_file(installed.join("inference_lifecycle.py"))?;
        assert_eq!(
            service_entry(dir.path()).unwrap_err().to_string(),
            "omni_program_bundle_incomplete"
        );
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
    fn test_owner(
        port: u16,
        fixture: Option<&str>,
    ) -> Result<(Arc<OmniRuntime>, OwnedProcess, watch::Receiver<bool>)> {
        let (state, _) = watch::channel(json!({"phase":"starting", "ready":false}));
        let (stop, receiver) = watch::channel(false);
        let runtime = Arc::new(OmniRuntime {
            owner_script: PathBuf::new(),
            client: reqwest::Client::new(),
            token: uuid::Uuid::new_v4().simple().to_string(),
            instance: uuid::Uuid::new_v4().simple().to_string(),
            port,
            state,
            stop,
            task: AsyncMutex::new(None),
        });
        let mut command = tokio::process::Command::new("python3");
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

    #[cfg(unix)]
    async fn fixture_runtime(mode: &str, ready: bool) -> Result<Arc<OmniRuntime>> {
        let port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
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
        runtime.stop().await;
        assert_eq!(runtime.status()["owner"]["endpoint"], "unavailable");
        assert_eq!(runtime.status()["owner"]["forced"], false);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stale_service_identity_cannot_certify_readiness_or_deliver_an_old_reply() -> Result<()>
    {
        let stale = fixture_runtime("stale", false).await?;
        assert!(stale.sample_models().await.is_none());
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
