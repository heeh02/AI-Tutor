use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::task::JoinHandle;

const ENDPOINT: &str = "http://127.0.0.1:18870";
const MODEL_CHECKPOINT: &str = "Qwen/Qwen2.5-Omni-7B-GPTQ-Int4";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
const OBSERVATION_LIMIT: usize = 32 * 1024;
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

pub(crate) struct OmniRuntime {
    client: reqwest::Client,
    token: String,
    state: watch::Sender<Value>,
    stop: watch::Sender<bool>,
    task: AsyncMutex<Option<JoinHandle<()>>>,
}
impl OmniRuntime {
    pub(crate) fn prepare(root: &Path) -> Result<Arc<Self>> {
        for relative in [
            "runtime/omni-runtime/Scripts/python.exe",
            "scripts/omni-service/server.py",
            "models/qwen-omni/download-manifest.json",
        ] {
            ensure!(root.join(relative).is_file(), "omni_runtime_missing");
        }
        let manifest = fs::read(root.join("models/qwen-omni/download-manifest.json"))?;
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
            client,
            token,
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
            .arg(root.join("scripts/omni-service/server.py"))
            .arg("--port")
            .arg("18870")
            .current_dir(root)
            .env("AI_TUTOR_OMNI_TOKEN", &self.token)
            .env("AI_TUTOR_OMNI_ATTENTION", "sdpa")
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .env("PYTHONUTF8", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(CREATION_NO_WINDOW);
        let child = command
            .spawn()
            .map_err(|_| anyhow!("omni_process_spawn_failed"))?;
        *task = Some(handle.spawn(self.clone().run(
            child,
            self.stop.subscribe(),
            root.join("runtime/omni-service.log"),
        )));
        Ok(())
    }
    async fn run(
        self: Arc<Self>,
        mut child: tokio::process::Child,
        mut stop: watch::Receiver<bool>,
        log_path: PathBuf,
    ) {
        let log_task = child
            .stderr
            .take()
            .map(|stderr| tokio::spawn(drain_log(stderr, log_path)));
        let outcome = tokio::select! {
            biased;
            _ = stop.wait_for(|requested| *requested) => Ok(()),
            status = child.wait() => match status {
                Ok(status) => Err(anyhow!("omni_service_exited:{status}")),
                Err(_) => Err(anyhow!("omni_process_observe_failed")),
            },
            outcome = self.observe() => outcome,
        };
        self.state.send_modify(|state| {
            state["ready"] = json!(false);
            state["phase"] = json!("stopping");
        });
        // Only this Child handle is ours. A kill request alone does not confirm exit.
        let _ = child.start_kill();
        let reaped = child.wait().await.is_ok();
        self.state.send_modify(|state| {
            state["process_exit_confirmed"] = json!(reaped);
            if !reaped {
                state["phase"] = json!("stop_unconfirmed");
                state["error"] = json!("omni_process_observe_failed");
            } else if let Err(error) = outcome {
                state["phase"] = json!("error");
                state["error"] = json!(error.to_string());
            } else {
                state["phase"] = json!("stopped");
            }
        });
        if let Some(task) = log_task {
            let _ = task.await;
        }
    }
    async fn observe(&self) -> Result<()> {
        let startup_deadline = Instant::now() + Duration::from_secs(600);
        let mut was_ready = false;
        loop {
            if let Some(status) = self.sample_models().await {
                was_ready = true;
                self.state.send_replace(status);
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
        let mut response = self
            .client
            .get(format!("{ENDPOINT}/v1/models"))
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if chunk.len() > OBSERVATION_LIMIT - bytes.len() {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        ready_sample(&serde_json::from_slice(&bytes).ok()?)
    }
    pub(crate) fn status(&self) -> Value {
        let mut status = self.state.borrow().clone();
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
                if state["process_exit_confirmed"] != true {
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
        mut payload: Value,
        remaining: Duration,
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
        let body = serde_json::to_vec(&payload)?;
        ensure!(body.len() <= 16 * 1024 * 1024, "omni_request_too_large");
        let mut authorization = HeaderValue::from_str(&format!("Bearer {}", self.token))?;
        authorization.set_sensitive(true);
        let remaining = request_budget(deadline.saturating_duration_since(Instant::now()))?;
        let response = self
            .client
            .post(format!("{ENDPOINT}/v1/chat/completions"))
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
        ensure!(response.status().is_success(), "omni_request_rejected");
        ensure!(
            response
                .content_length()
                .is_none_or(|length| length <= 32 * 1024 * 1024),
            "omni_response_too_large"
        );
        let bytes = response.bytes().await.map_err(|error| {
            if error.is_timeout() {
                anyhow!("omni_deadline")
            } else {
                anyhow!("omni_response_failed")
            }
        })?;
        ensure!(bytes.len() <= 32 * 1024 * 1024, "omni_response_too_large");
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
    #[tokio::test]
    async fn stop_confirms_its_child_exit_and_leaves_unrelated_process_running() -> Result<()> {
        let (state, _) = watch::channel(json!({"phase":"starting", "ready":false}));
        let (stop, receiver) = watch::channel(false);
        let runtime = Arc::new(OmniRuntime {
            client: reqwest::Client::new(),
            token: String::new(),
            state,
            stop,
            task: AsyncMutex::new(None),
        });
        let sleeper = || {
            tokio::process::Command::new("sleep")
                .arg("30")
                .kill_on_drop(true)
                .spawn()
        };
        let owned = sleeper()?;
        let mut unrelated = sleeper()?;
        *runtime.task.lock().await = Some(tokio::spawn(runtime.clone().run(
            owned,
            receiver,
            PathBuf::new(),
        )));
        runtime.stop().await;
        let status = runtime.status();
        assert_eq!(status["phase"], "stopped");
        assert_eq!(status["process_exit_confirmed"], true);
        assert!(unrelated.try_wait()?.is_none());
        unrelated.kill().await?;
        Ok(())
    }
}

async fn drain_log(mut reader: tokio::process::ChildStderr, path: PathBuf) {
    let mut output = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(size) => {
                output.extend_from_slice(&buffer[..size]);
                if output.len() > 64 * 1024 {
                    let excess = output.len() - 64 * 1024;
                    output.drain(..excess);
                }
            }
        }
    }
    let _ = tokio::fs::write(path, output).await;
}
