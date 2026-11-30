use super::*;

#[test]
fn whisper_capability_evidence_rejects_file_presence_and_other_asr_history() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::create_dir_all(root.path().join("models"))?;
    std::fs::write(
        root.path().join("models/ggml-base.bin"),
        b"synthetic-non-model",
    )?;
    let (mut audio, _queue) = AudioService::configuration_test_channel(1);
    audio.root = root.path().to_owned();
    *audio.info.lock().unwrap() = json!({
        "asr_ready":true, "asr_provider":"another engine", "asr_ms":42
    });
    let status = audio.status();
    // Existing lazy-load admission is compatible, but capability readiness has
    // separate owner evidence and must not inherit either of these shortcuts.
    assert_eq!(status["asr_ready"], true);
    assert_eq!(status["whisper_runtime"]["model_loaded"], false);
    assert_eq!(status["whisper_runtime"]["ready"], false);
    assert_eq!(status["whisper_runtime"]["inference"], "not_observed");
    assert!(audio.model.lock().unwrap().is_none());
    Ok(())
}

#[test]
fn whisper_capability_snapshot_reads_cached_owner_evidence_and_honors_close() {
    let (audio, _queue) = AudioService::configuration_test_channel(1);
    // Synthetic owner evidence. This test does not claim to load or infer with a model.
    *audio.info.lock().unwrap() = json!({"whisper_runtime":{
        "model_loaded":true, "inference":"last_request_succeeded"
    }});
    let _inference_holds_model = audio.model.lock().unwrap();
    let before = audio.status();
    assert_eq!(before["whisper_runtime"]["ready"], true);
    assert_eq!(
        before["whisper_runtime"]["inference"],
        "last_request_succeeded"
    );
    audio.closing.store(true, Ordering::SeqCst);
    let after = audio.status();
    assert_eq!(after["whisper_runtime"]["model_loaded"], true);
    assert_eq!(after["whisper_runtime"]["ready"], false);
    assert_eq!(
        after["whisper_runtime"]["inference"],
        "last_request_succeeded"
    );
}
