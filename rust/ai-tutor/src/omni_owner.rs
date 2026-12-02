//! A private bootstrap pipe binds the listener and model to the interpreter we own.
#[cfg(windows)]
use crate::local_asr::{ManagedInterpreter, ManagedProcessJob};
use anyhow::{Result, anyhow, bail, ensure};
use super::lifecycle::{OwnerLifecycle, VERSION as WORK_OBSERVATION};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    process::{Child, ChildStdin, ChildStdout, Command},
    time::Instant,
};

const FRAME_BYTES: u64 = 1024;
const GRACE: Duration = Duration::from_secs(3);
const TRANSPORT: &str = "omni_tls_v2";

pub(super) struct OwnedEndpoint {
    client: reqwest::Client,
    token: String,
    port: u16,
}

impl OwnedEndpoint {
    fn from_bound(frame: &Value, token: String, port: u16) -> Result<Self> {
        ensure!(frame["transport"] == TRANSPORT, "omni_transport_version");
        let encoded = frame["ca_der"]
            .as_str()
            .ok_or_else(|| anyhow!("omni_transport_identity_invalid"))?;
        let der = STANDARD
            .decode(encoded)
            .map_err(|_| anyhow!("omni_transport_identity_invalid"))?;
        let ca = reqwest::Certificate::from_der(&der)
            .map_err(|_| anyhow!("omni_transport_identity_invalid"))?;
        // rustls' HTTP/1 client does not enable 0-RTT. On every new TCP socket,
        // including a pool reconnect, TLS must verify this owner's IP SAN and key.
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .tls_built_in_root_certs(false)
            .add_root_certificate(ca)
            .min_tls_version(reqwest::tls::Version::TLS_1_3)
            .https_only(true)
            .http1_only()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(2))
            .timeout(super::REQUEST_TIMEOUT)
            .build()
            .map_err(|_| anyhow!("omni_transport_identity_invalid"))?;
        Ok(Self {
            client,
            token,
            port,
        })
    }

    pub fn models(&self) -> reqwest::RequestBuilder {
        self.client
            .get(format!("https://127.0.0.1:{}/v1/models", self.port))
            .bearer_auth(&self.token)
    }

    pub fn chat(&self) -> reqwest::RequestBuilder {
        self.client
            .post(format!(
                "https://127.0.0.1:{}/v1/chat/completions",
                self.port
            ))
            .bearer_auth(&self.token)
    }

    pub fn speech(&self) -> reqwest::RequestBuilder {
        self.client.post(format!("https://127.0.0.1:{}/v1/audio/speech", self.port))
            .bearer_auth(&self.token)
    }
}

async fn next_frame(reader: &mut (impl AsyncBufRead + Unpin)) -> Result<Option<Value>> {
    let mut data = Vec::new();
    let size = reader
        .take(FRAME_BYTES + 1)
        .read_until(b'\n', &mut data)
        .await?;
    if size == 0 {
        return Ok(None);
    }
    ensure!(
        size as u64 <= FRAME_BYTES && data.last() == Some(&b'\n'),
        "omni_owner_frame_invalid"
    );
    serde_json::from_slice(&data).map(Some).map_err(|_| anyhow!("omni_owner_frame_invalid"))
}

async fn read_frame(reader: &mut (impl AsyncBufRead + Unpin)) -> Result<Value> {
    next_frame(reader).await?.ok_or_else(|| anyhow!("omni_owner_pipe_closed"))
}

async fn probe_retired_endpoint(port: u16) -> std::io::Result<TcpStream> {
    let socket = tokio::net::TcpSocket::new_v4()?;
    #[cfg(windows)]
    {
        use std::{mem::size_of, os::windows::io::AsRawSocket, ptr};
        use windows_sys::Win32::Networking::WinSock::{
            SIO_TCP_INITIAL_RTO, TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS,
            TCP_INITIAL_RTO_PARAMETERS, WSAIoctl,
        };
        // Windows otherwise retries an already refused loopback SYN for ~2s.
        // Affect only this probe; its result must still come from connect().
        let options = TCP_INITIAL_RTO_PARAMETERS {
            Rtt: 0,
            MaxSynRetransmissions: TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS as u8,
        };
        let mut returned = 0;
        // SAFETY: this is a synchronous ioctl on a live socket; the input
        // struct and output count live throughout the call.
        unsafe {
            WSAIoctl(socket.as_raw_socket() as usize, SIO_TCP_INITIAL_RTO,
                ptr::from_ref(&options).cast(), size_of::<TCP_INITIAL_RTO_PARAMETERS>() as u32,
                ptr::null_mut(), 0, &mut returned, ptr::null_mut(), None);
        }
    }
    socket.connect(([127, 0, 0, 1], port).into()).await
}

async fn observe_work(mut reader: impl AsyncBufRead + Unpin, instance: String, lifecycle: Arc<OwnerLifecycle>) {
    loop {
        match next_frame(&mut reader).await {
            Ok(Some(frame)) if frame["schema_version"] == 1 && frame["instance_id"] == instance
                && frame["event"] == "work_observed" => {
                if lifecycle.worker(&frame["work"]).is_none() {
                    lifecycle.mark("worker_event_rejected");
                }
            }
            Ok(None) => {
                lifecycle.mark("observer_eof");
                return;
            }
            _ => {
                // Close the diagnostic pipe. A malformed private observation is
                // not authority to stop an in-flight worker or release the lease.
                lifecycle.mark("observer_invalid_frame");
                return;
            }
        }
    }
}

pub(super) struct OwnedProcess {
    pub child: Child,
    instance: String,
    port: u16,
    input: Option<ChildStdin>,
    output: Option<BufReader<ChildStdout>>,
    observer: Option<tokio::task::JoinHandle<()>>,
    #[cfg(windows)]
    job: ManagedProcessJob,
    #[cfg(windows)]
    launcher_attached: bool,
    #[cfg(windows)]
    interpreter: Option<ManagedInterpreter>,
    identified: bool,
    claimed: bool,
    reaped: bool,
    forced: bool,
    endpoint: &'static str,
}

impl OwnedProcess {
    pub fn spawn(command: &mut Command, instance: &str, port: u16) -> Result<Self> {
        #[cfg(windows)]
        let job = ManagedProcessJob::new().map_err(|_| anyhow!("omni_job_create_failed"))?;
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| anyhow!("omni_process_spawn_failed"))?;
        let input = child.stdin.take();
        let output = child.stdout.take().map(BufReader::new);
        Ok(Self {
            child,
            instance: instance.to_owned(),
            port,
            input,
            output,
            observer: None,
            #[cfg(windows)]
            job,
            #[cfg(windows)]
            launcher_attached: false,
            #[cfg(windows)]
            interpreter: None,
            identified: false,
            claimed: false,
            reaped: false,
            forced: false,
            endpoint: "unobserved",
        })
    }

    async fn event(&mut self) -> Result<Value> {
        let reader = self
            .output
            .as_mut()
            .ok_or_else(|| anyhow!("omni_owner_pipe_missing"))?;
        let value = read_frame(reader).await?;
        ensure!(
            value["schema_version"] == 1 && value["instance_id"] == self.instance,
            "omni_owner_instance_mismatch"
        );
        Ok(value)
    }

    async fn send(&mut self, mut frame: Value) -> Result<()> {
        frame["schema_version"] = json!(1);
        frame["instance_id"] = json!(self.instance);
        let mut data = serde_json::to_vec(&frame)?;
        data.push(b'\n');
        ensure!(data.len() as u64 <= FRAME_BYTES, "omni_owner_frame_invalid");
        let input = self
            .input
            .as_mut()
            .ok_or_else(|| anyhow!("omni_owner_pipe_missing"))?;
        input.write_all(&data).await?;
        input.flush().await?;
        Ok(())
    }

    #[cfg(windows)]
    fn attach_launcher(&mut self) -> Result<()> {
        self.job
            .attach(&self.child)
            .map_err(|_| anyhow!("omni_launcher_job_attach_failed"))?;
        self.launcher_attached = true;
        Ok(())
    }

    pub async fn claim(&mut self) -> Result<()> {
        #[cfg(windows)]
        self.attach_launcher()?;
        let first = self.event().await?;
        self.claim_identified(first).await
    }

    async fn claim_identified(&mut self, first: Value) -> Result<()> {
        ensure!(first["event"] == "awaiting_owner", "omni_owner_gate_order");
        let pid = first["interpreter_pid"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n != 0)
            .ok_or_else(|| anyhow!("omni_owner_invalid_pid"))?;
        #[cfg(windows)]
        {
            self.interpreter = Some(
                ManagedInterpreter::open(pid)
                    .map_err(|_| anyhow!("omni_interpreter_open_failed"))?,
            );
        }
        #[cfg(not(windows))]
        ensure!(
            self.child.id() == Some(pid),
            "omni_nonwindows_interpreter_not_direct"
        );
        // Keep the same OS handle across this challenge. A reused PID cannot
        // produce the original live interpreter's response on our private pipe.
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        self.send(json!({"op":"identify","challenge":nonce}))
            .await?;
        let reply = self.event().await?;
        ensure!(
            reply["event"] == "identity_confirmed"
                && reply["challenge"] == nonce
                && reply["interpreter_pid"] == pid,
            "omni_interpreter_proof_failed"
        );
        self.identified = true;
        #[cfg(windows)]
        {
            self.interpreter
                .as_mut()
                .unwrap()
                .ensure_owned(&self.job)
                .map_err(|_| anyhow!("omni_interpreter_job_attach_failed"))?;
        }
        self.claimed = true;
        Ok(())
    }

    pub async fn release_gate(&mut self, lifecycle: Arc<OwnerLifecycle>) -> Result<OwnedEndpoint> {
        ensure!(self.claimed, "omni_interpreter_not_owned");
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        self.send(json!({"op":"start","bearer_token":token,"transport":TRANSPORT,"work_observation":WORK_OBSERVATION}))
            .await?;
        let reply = self.event().await?;
        if reply["event"] == "bind_failed" {
            if reply["reason"] == "port_in_use" {
                self.endpoint = "occupied";
                bail!("omni_port_occupied");
            }
            bail!("omni_bind_failed");
        }
        ensure!(
            reply["event"] != "transport_failed",
            "omni_transport_setup_failed"
        );
        ensure!(
            reply["event"] == "bound" && reply["port"] == self.port,
            "omni_listener_proof_failed"
        );
        self.endpoint = "bound_by_interpreter";
        let endpoint = OwnedEndpoint::from_bound(&reply, token, self.port)?;
        let output = self.output.take().ok_or_else(|| anyhow!("omni_owner_pipe_missing"))?;
        if reply["work_observation"] == WORK_OBSERVATION {
            lifecycle.observation("negotiated");
            self.observer = Some(tokio::spawn(observe_work(output, self.instance.clone(), lifecycle)));
        } else {
            lifecycle.observation("unsupported");
        }
        Ok(endpoint)
    }

    fn interpreter_exited(&self) -> Option<bool> {
        if !self.identified {
            return None;
        }
        #[cfg(windows)]
        {
            self.interpreter.as_ref().map(ManagedInterpreter::exited)
        }
        #[cfg(not(windows))]
        {
            Some(self.reaped)
        }
    }

    fn jobs_empty(&self) -> Option<bool> {
        #[cfg(windows)]
        {
            (self.launcher_attached && self.claimed).then(|| {
                self.job.empty()
                    && self
                        .interpreter
                        .as_ref()
                        .is_some_and(ManagedInterpreter::job_empty)
            })
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    pub fn evidence(&self) -> Value {
        fn observed(value: Option<bool>) -> &'static str {
            match value {
                Some(true) => "confirmed",
                Some(false) => "unconfirmed",
                None => "unobserved",
            }
        }
        json!({"schema_version":1,"instance_id":self.instance,
            "direct_child_exit":observed(Some(self.reaped)), "interpreter_exit":observed(self.interpreter_exited()),
            "managed_descendants_exit":observed(self.jobs_empty()), "endpoint":self.endpoint,
            "gpu_memory":"unobserved", "forced":self.forced})
    }

    pub fn stopped(&self) -> bool {
        self.reaped
            && self.interpreter_exited() == Some(true)
            && self.jobs_empty().unwrap_or(!cfg!(windows))
    }

    fn known_handles_drained(&mut self) -> bool {
        if !self.reaped {
            self.reaped = matches!(self.child.try_wait(), Ok(Some(_)));
        }
        if !self.reaped || self.interpreter_exited() == Some(false) {
            return false;
        }
        #[cfg(windows)]
        {
            return (!self.launcher_attached || self.job.empty())
                && self
                    .interpreter
                    .as_ref()
                    .is_none_or(ManagedInterpreter::job_empty);
        }
        #[cfg(not(windows))]
        {
            true
        }
    }

    fn force_owned(&mut self) {
        self.forced = true;
        #[cfg(windows)]
        {
            if let Some(interpreter) = &self.interpreter {
                interpreter.terminate_owned_job();
            }
            if self.launcher_attached {
                self.job.terminate();
            }
        }
        if !self.reaped {
            let _ = self.child.start_kill();
        }
    }

    pub async fn stop(&mut self, mut publish: impl FnMut(Value)) {
        // The pipe and Job/Child handles remain here if an outer stop waiter cancels.
        let _ =
            tokio::time::timeout(Duration::from_millis(250), self.send(json!({"op":"stop"}))).await;
        self.input.take(); // Owner EOF is an independent cooperative stop signal.
        let mut escalate = Instant::now() + GRACE;
        while !self.known_handles_drained() {
            if Instant::now() >= escalate {
                self.force_owned();
                publish(self.evidence());
                escalate = Instant::now() + Duration::from_secs(1);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        if self.endpoint == "bound_by_interpreter" {
            self.endpoint = match tokio::time::timeout(
                Duration::from_millis(400),
                probe_retired_endpoint(self.port),
            )
            .await
            {
                Ok(Err(error)) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
                    "unavailable"
                }
                Ok(Ok(_socket)) => "occupied",
                _ => "unobserved",
            };
        }
        if let Some(mut observer) = self.observer.take() {
            // Do not let an unrelated inherited pipe hold up an already verified stop.
            if tokio::time::timeout(Duration::from_millis(250), &mut observer).await.is_err() {
                observer.abort();
                let _ = observer.await;
            }
        }
        publish(self.evidence());
    }
}

#[cfg(test)]
mod observer_tests {
    use super::*;
    use super::super::lifecycle::{OmniTeachingObservation, TransportCall};

    #[tokio::test]
    async fn private_frames_bind_instance_request_and_event_sequence_without_recording_body() {
        let events=Arc::new(OwnerLifecycle::new());
        let call=OmniTeachingObservation::new();
        let _dispatch=TransportCall::dispatch(&events,"current",&call).unwrap();
        let body="PRIVATE_CHILD_WORDS";
        let frame=|instance:&str, seq:u64, event:&str,id:&str| json!({"schema_version":1,
            "instance_id":instance,"event":"work_observed","work":{"seq":seq,"work_id":17,"event":event,
            "elapsed_ms":0,"operation":"chat","call_id":id,"extra":body}}).to_string()+"\n";
        let unknown=uuid::Uuid::new_v4().simple().to_string();
        let input=frame("current",1,"queued",&unknown)+&frame("current",2,"queued",call.call_id())
            +&frame("current",2,"engine_started",call.call_id())+&frame("current",3,"engine_started","malformed")
            +&frame("current",4,"engine_started",call.call_id())
            +&frame("other",5,"engine_started",call.call_id());
        observe_work(input.as_bytes(),"current".into(),events.clone()).await;
        let snapshot=events.snapshot("current");
        let rows=snapshot["work_events"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["seq"],2);
        assert_eq!(rows[1]["seq"],4);
        assert!(!snapshot.to_string().contains(body));
        assert!(snapshot["milestones_ms"]["observer_invalid_frame"].is_number());
        assert_eq!(snapshot["lease"],"not_acquired");
    }

    #[tokio::test]
    async fn oversized_private_stdout_observation_cannot_create_worker_evidence() {
        let lifecycle=Arc::new(OwnerLifecycle::new());
        let bytes=vec![b'x';FRAME_BYTES as usize+20];
        observe_work(bytes.as_slice(),"owned".into(),lifecycle.clone()).await;
        let result=lifecycle.snapshot("owned");
        assert_eq!(result["work_events"],json!([]));
        assert!(result["milestones_ms"]["observer_invalid_frame"].is_number());
    }
}

#[cfg(all(windows, test))]
mod windows_tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[tokio::test]
    #[ignore = "requires the candidate Windows venv redirector; uses synthetic work without model weights"]
    async fn windows_omni_redirector_precreated_interpreter_and_tree_exit() -> Result<()> {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let python = std::env::var_os("AI_TUTOR_C5_WINDOWS_PYTHON")
            .map(PathBuf::from)
            .unwrap_or_else(|| repo.join("runtime/omni-runtime/Scripts/python.exe"));
        ensure!(python.is_file(), "c5_windows_venv_required");
        for mode in ["wire", "hang", "descendant"] {
            let port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?
                .local_addr()?
                .port();
            let instance = uuid::Uuid::new_v4().simple().to_string();
            let mut cmd = Command::new(&python);
            cmd.args(["-S", "-u"])
                .arg(repo.join("scripts/omni-service/test_managed_owner.py"))
                .args(["--fixture", mode, &instance, &port.to_string()])
                .creation_flags(0x08000000);
            let mut owner = OwnedProcess::spawn(&mut cmd, &instance, port)?;
            // Observe a *complete* pipe record before attaching the launcher and
            // preserve that record for the real claim path. This forces the race.
            let gate = tokio::time::timeout(Duration::from_secs(6), owner.event()).await??;
            let actual = gate["interpreter_pid"]
                .as_u64()
                .ok_or_else(|| anyhow!("c5_fixture_pid_missing"))?;
            ensure!(
                Some(actual as u32) != owner.child.id(),
                "c5_windows_venv_redirector_required"
            );
            owner.attach_launcher()?;
            tokio::time::timeout(Duration::from_secs(6), owner.claim_identified(gate)).await??;
            let endpoint =
                tokio::time::timeout(Duration::from_secs(6), owner.release_gate(Arc::new(OwnerLifecycle::new()))).await??;
            if mode == "wire" {
                let response = endpoint
                    .models()
                    .timeout(Duration::from_secs(3))
                    .send()
                    .await?;
                assert!(response.status().is_success());
                assert_eq!(
                    response.headers()["x-ai-tutor-omni-instance"],
                    instance.as_str()
                );
            }
            tokio::time::timeout(Duration::from_secs(8), owner.stop(|_| {})).await?;
            let receipt = owner.evidence();
            println!(
                "{}",
                json!({"schema_version":1,"layer":"windows_process_fixture","case":mode,"owner":receipt})
            );
            assert_eq!(receipt["direct_child_exit"], "confirmed");
            assert_eq!(receipt["interpreter_exit"], "confirmed");
            assert_eq!(receipt["managed_descendants_exit"], "confirmed");
            assert_eq!(receipt["endpoint"], "unavailable");
            if mode != "descendant" {
                assert_eq!(receipt["forced"], mode == "hang");
            }
            assert_eq!(receipt["gpu_memory"], "unobserved");
        }
        Ok(())
    }
}
