//! A real child and closed OS pipe at the Windows/WSL bridge boundary.
//! The child emits synthetic lifecycle receipts and never starts a model.
use super::{ManagedLifecycle, OwnedManagedTts, event};
use crate::gpu_resource_policy::resources::{self, ModelRole, ResourcePhase};
use anyhow::{Result, ensure};
use std::{future::pending, path::Path, process::Stdio, sync::atomic::AtomicU64, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    sync::mpsc,
    time::{Instant, timeout},
};

const BRIDGE: &str = r#"
import json, os, pathlib, sys, time
release, instance, emit_receipt = sys.argv[1:]
os.close(0)
print("input_closed", flush=True)
deadline = time.monotonic() + 10
while not pathlib.Path(release).exists():
    if time.monotonic() >= deadline:
        sys.exit(2)
    time.sleep(0.01)
if emit_receipt == "yes":
    print(json.dumps(dict(protocol_version=1, instance_id=instance, state="failed",
                          linux_cleanup_confirmed=True, process_started=False,
                          ready=False, warm=False)), flush=True)
sys.exit(1)
"#;

async fn gated_bridge(release: &Path, emit_receipt: bool) -> Result<OwnedManagedTts> {
    // Use the actual interpreter on Windows: a venv redirector may itself hold
    // an extra read end open, defeating the test's deliberate broken pipe.
    let python = std::env::var_os("AI_TUTOR_C5_WINDOWS_PYTHON").unwrap_or_else(|| {
        if cfg!(windows) {
            "python".into()
        } else {
            "python3".into()
        }
    });
    let probe = Command::new(python)
        .args([
            "-I",
            "-S",
            "-X",
            "utf8",
            "-c",
            "import sys; print(sys._base_executable)",
        ])
        .kill_on_drop(true)
        .output()
        .await?;
    ensure!(probe.status.success(), "fixture Python unavailable");
    let instance = uuid::Uuid::new_v4().simple().to_string();
    let mut child = Command::new(std::str::from_utf8(&probe.stdout)?.trim())
        .args(["-I", "-S", "-u", "-c", BRIDGE])
        .arg(release)
        .arg(&instance)
        .arg(if emit_receipt { "yes" } else { "no" })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    assert_eq!(
        timeout(Duration::from_secs(3), lines.next_line())
            .await??
            .as_deref(),
        Some("input_closed")
    );
    let (send, events) = mpsc::channel(1);
    let expected = instance.clone();
    let reader = tokio::spawn(async move {
        if let Ok(Some(line)) = lines.next_line().await {
            let parsed = event(line.as_bytes(), &expected, "qwen").map_err(|e| e.to_string());
            let _ = send.send(parsed).await;
        }
    });
    Ok(OwnedManagedTts {
        input: child.stdin.take(),
        child,
        events,
        readers: vec![reader],
        instance,
        lifecycle: ManagedLifecycle::default(),
        prepared_sent: false,
    })
}

#[tokio::test]
async fn failed_bootstrap_keeps_owned_bridge_and_gpu_until_its_cleanup_receipt() -> Result<()> {
    for emit_receipt in [true, false] {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut lease = resources::acquire(root, ModelRole::QwenTts, deadline, pending()).await?;
        lease.phase(ResourcePhase::Loading);
        let release = root.join("finish-synthetic-bridge");
        let mut slot = Some(gated_bridge(&release, emit_receipt).await?);
        let service = slot.as_mut().unwrap();
        let child_id = service.child.id().unwrap();
        let epoch = AtomicU64::new(1);
        let error = service
            .bootstrap("synthetic-only-bridge-bootstrap-token-0001", &epoch, 1)
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Managed bootstrap failed; owned bridge cleanup required"
        );
        assert_eq!(slot.as_ref().unwrap().child.id(), Some(child_id));
        let service = slot.as_mut().unwrap();
        assert!(service.child.try_wait()?.is_none());

        let next = resources::acquire(root, ModelRole::Omni, deadline, pending());
        tokio::pin!(next);
        tokio::select! { biased;
            _ = &mut next => panic!("another model acquired a live bridge's lease"),
            _ = std::future::ready(()) => {}
        }
        lease.phase(ResourcePhase::Stopping);
        let stopped = {
            let stop = service.stop();
            tokio::pin!(stop);
            tokio::select! { biased;
                _ = &mut stop => panic!("cleanup returned before the fixture could exit"),
                _ = std::future::ready(()) => {}
            }
            assert_eq!(resources::snapshot(root)["active"][0]["phase"], "stopping");
            assert_eq!(resources::snapshot(root)["queued"], 1);
            std::fs::write(release, b"")?;
            timeout(Duration::from_secs(3), stop).await?
        };
        assert!(service.child.try_wait()?.is_some());
        let confirmed = stopped
            .as_ref()
            .is_ok_and(|r| r["linux_cleanup_confirmed"] == true);
        assert_eq!(confirmed, emit_receipt);
        lease.finish(confirmed);
        if emit_receipt {
            let acquired = timeout(Duration::from_secs(1), next).await??;
            assert_eq!(resources::snapshot(root)["active"][0]["role"], "omni");
            acquired.finish(true);
        } else {
            assert!(stopped.is_err());
            assert_eq!(
                resources::snapshot(root)["active"][0]["phase"],
                "cleanup_unknown"
            );
            assert!(timeout(Duration::from_millis(30), next).await.is_err());
            assert_eq!(
                resources::snapshot(root)["active"].as_array().map(Vec::len),
                Some(1)
            );
        }
    }
    Ok(())
}
