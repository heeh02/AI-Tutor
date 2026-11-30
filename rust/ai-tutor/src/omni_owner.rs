//! A private bootstrap pipe binds the listener and model to the interpreter we own.
#[cfg(windows)]
use crate::local_asr::{ManagedInterpreter, ManagedProcessJob};
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    process::{Child, ChildStdin, ChildStdout, Command},
    time::Instant,
};

const FRAME_BYTES: u64 = 1024;
const GRACE: Duration = Duration::from_secs(3);

async fn read_frame(reader: &mut (impl AsyncBufRead + Unpin)) -> Result<Value> {
    let mut data = Vec::new();
    let size = reader
        .take(FRAME_BYTES + 1)
        .read_until(b'\n', &mut data)
        .await?;
    ensure!(
        size > 0 && size as u64 <= FRAME_BYTES && data.last() == Some(&b'\n'),
        "omni_owner_frame_invalid"
    );
    serde_json::from_slice(&data).map_err(|_| anyhow!("omni_owner_frame_invalid"))
}

pub(super) struct OwnedProcess {
    pub child: Child,
    instance: String,
    port: u16,
    input: Option<ChildStdin>,
    output: Option<BufReader<ChildStdout>>,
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

    async fn send(&mut self, op: &str, detail: Option<(&str, &str)>) -> Result<()> {
        let mut frame = json!({"schema_version":1, "instance_id":self.instance, "op":op});
        if let Some((key, value)) = detail {
            frame[key] = json!(value);
        }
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
        self.send("identify", Some(("challenge", &nonce))).await?;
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

    pub async fn release_gate(&mut self, token: &str) -> Result<()> {
        ensure!(self.claimed, "omni_interpreter_not_owned");
        self.send("start", Some(("bearer_token", token))).await?;
        let reply = self.event().await?;
        if reply["event"] == "bind_failed" {
            if reply["reason"] == "port_in_use" {
                self.endpoint = "occupied";
                bail!("omni_port_occupied");
            }
            bail!("omni_bind_failed");
        }
        ensure!(
            reply["event"] == "bound" && reply["port"] == self.port,
            "omni_listener_proof_failed"
        );
        self.endpoint = "bound_by_interpreter";
        self.output.take();
        Ok(())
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
        let _ = tokio::time::timeout(Duration::from_millis(250), self.send("stop", None)).await;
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
                TcpStream::connect(("127.0.0.1", self.port)),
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
        publish(self.evidence());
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
            let token = uuid::Uuid::new_v4().simple().to_string();
            tokio::time::timeout(Duration::from_secs(6), owner.release_gate(&token)).await??;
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
