use std::fs;
use tempfile::TempDir;

const OMNI_INDEX: &[u8] =
    include_bytes!("../../../../models/qwen-omni/model.safetensors.index.json");

struct OmniFixture {
    directory: TempDir,
    files: Vec<assets::RequiredFile>,
    manifest: Value,
}

impl OmniFixture {
    fn new() -> Self {
        // Keep the full release index and its shard names but shrink each
        // weight to a few bytes on every OS. Leave the release digests intact.
        let mut manifest: Value = serde_json::from_str(assets::OMNI_MANIFEST).unwrap();
        let files: Vec<_> = assets::OMNI_FILES
            .iter()
            .copied()
            .enumerate()
            .map(|(i, mut file)| {
                if file.name == "model.safetensors.index.json" {
                    file.bytes = Some(OMNI_INDEX.len() as u64);
                } else if file.bytes.is_some() {
                    file.bytes = Some(8 + i as u64);
                }
                file
            })
            .collect();
        let rows = manifest["files"].as_array_mut().unwrap();
        rows.retain(|row| files.iter().any(|file| row["path"] == file.name));
        for row in rows {
            let file = files.iter().find(|file| row["path"] == file.name).unwrap();
            row["bytes"] = json!(file.bytes.unwrap());
        }
        Self {
            directory: tempfile::tempdir().unwrap(),
            files,
            manifest,
        }
    }

    fn write_manifest(&self, record: &Value) {
        fs::write(
            self.directory.path().join("download-manifest.json"),
            record.to_string(),
        )
        .unwrap();
    }

    fn fill(&self) {
        for file in &self.files {
            if file.name == "model.safetensors.index.json" {
                fs::write(self.directory.path().join(file.name), OMNI_INDEX).unwrap();
            } else if let Some(bytes) = file.bytes {
                self.overwrite(file.name, bytes);
            }
        }
        self.write_manifest(&self.manifest);
    }

    fn overwrite(&self, name: &str, bytes: u64) {
        fs::write(self.directory.path().join(name), vec![b'x'; bytes as usize]).unwrap();
    }

    fn model(&self) -> Value {
        omni_model(
            assets::omni_assets(self.directory.path(), &self.files),
            &json!({"provider":"qwen_omni","available":false}),
        )
    }
}

fn catalog_with(
    root: &Path,
    teaching: &Value,
    audio: &Value,
    speech: &Value,
    asr: &Value,
) -> Value {
    catalog(
        root,
        RuntimeCapabilities {
            teaching,
            audio,
            local_speech: speech,
            local_asr: asr,
            final_asr: asr,
            local_memory: &Value::Null,
        },
    )
}

fn entry<'a>(catalog: &'a Value, id: &str) -> &'a Value {
    catalog["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .unwrap()
}

#[test]
fn omni_empty_or_metadata_only_exposes_all_four_missing_shards() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join(assets::OMNI_DIR);
    fs::create_dir_all(&directory).unwrap();
    let read = || {
        catalog_with(
            root.path(),
            &Value::Null,
            &Value::Null,
            &Value::Null,
            &Value::Null,
        )
    };
    assert_eq!(
        entry(&read(), "qwen_omni")["evidence"]["assets"]["state"],
        "missing"
    );
    fs::write(
        directory.join("download-manifest.json"),
        assets::OMNI_MANIFEST,
    )
    .unwrap();
    for with_index in [false, true] {
        if with_index {
            fs::write(directory.join("model.safetensors.index.json"), OMNI_INDEX).unwrap();
        }
        let catalog = read();
        let model = entry(&catalog, "qwen_omni");
        assert_eq!(model["weights_installed"], false);
        assert_eq!(model["evidence"]["version"], 1);
        let assets = &model["evidence"]["assets"];
        assert_eq!(assets["state"], "metadata_only");
        for index in 1..=4 {
            let name = format!("model-{index:05}-of-00004.safetensors");
            assert!(
                assets["missing_files"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(name))
            );
        }
        assert_eq!(assets["size_mismatch_files"], json!([]));
    }
}

#[test]
fn missing_each_omni_shard_and_wrong_size_are_reported_by_fixed_name() {
    let fixture = OmniFixture::new();
    fixture.fill();
    for index in 1..=4 {
        let shard = format!("model-{index:05}-of-00004.safetensors");
        let bytes = fixture
            .files
            .iter()
            .find(|file| file.name == shard)
            .unwrap()
            .bytes
            .unwrap();
        fs::remove_file(fixture.directory.path().join(&shard)).unwrap();
        let missing = fixture.model();
        assert_eq!(missing["weights_installed"], false);
        assert_eq!(missing["evidence"]["assets"]["state"], "incomplete");
        assert_eq!(
            missing["evidence"]["assets"]["missing_files"],
            json!([shard])
        );
        fixture.overwrite(&shard, bytes - 1);
        let truncated = fixture.model();
        assert_eq!(truncated["weights_installed"], false);
        assert_eq!(truncated["evidence"]["assets"]["state"], "size_mismatch");
        assert_eq!(
            truncated["evidence"]["assets"]["size_mismatch_files"],
            json!([shard])
        );
        fixture.overwrite(&shard, bytes);
    }
}

#[test]
fn complete_selected_omni_is_not_loaded_and_polls_do_not_hash_weights() {
    let fixture = OmniFixture::new();
    fixture.fill();
    for fill_byte in [b'a', b'b'] {
        let weight = fixture
            .files
            .iter()
            .find(|file| file.name.ends_with(".safetensors"))
            .unwrap();
        // Both contents have the pinned fixture length. Neither matches the
        // manifest's actual SHA-256, which is the loader's stronger check.
        fs::write(
            fixture.directory.path().join(weight.name),
            vec![fill_byte; weight.bytes.unwrap() as usize],
        )
        .unwrap();
        let model = fixture.model();
        assert_eq!(model["weights_installed"], true);
        assert_eq!(model["selected"], true);
        assert_eq!(model["ready"], false);
        assert_eq!(
            model["evidence"],
            json!({
                "version":1, "assets":{"state":"present","basis":"pinned_file_sizes","missing_files":[],"size_mismatch_files":[]},
                "runtime":"not_ready","inference":"not_observed"
            })
        );
    }
}

#[test]
fn incomplete_or_unrecognized_installed_manifest_cannot_declare_own_shard_sizes() {
    let fixture = OmniFixture::new();
    fixture.fill();
    let mut records = Vec::new();
    let mut short = fixture.manifest.clone();
    short["files"]
        .as_array_mut()
        .unwrap()
        .retain(|row| row["path"] != "model-00004-of-00004.safetensors");
    records.push(short);
    let mut relabelled = fixture.manifest.clone();
    relabelled["revision"] = json!("synthetic-private-marker");
    records.push(relabelled);
    let mut metadata = fixture.manifest.clone();
    metadata["metadata_only"] = json!(true);
    records.push(metadata);
    let mut resized = fixture.manifest.clone();
    resized["files"][0]["bytes"] = json!(1);
    records.push(resized);
    let mut duplicate = fixture.manifest.clone();
    let twice = duplicate["files"][0].clone();
    duplicate["files"].as_array_mut().unwrap().push(twice);
    records.push(duplicate);
    for record in records {
        fixture.write_manifest(&record);
        let model = fixture.model();
        assert_eq!(model["weights_installed"], false);
        assert_eq!(model["evidence"]["assets"]["state"], "invalid_manifest");
        assert!(!model.to_string().contains("synthetic-private-marker"));
    }
    let path = fixture.directory.path().join("download-manifest.json");
    for bytes in [b"broken-json".to_vec(), vec![b' '; 64 * 1024 + 1]] {
        fs::write(&path, bytes).unwrap();
        assert_eq!(
            fixture.model()["evidence"]["assets"]["state"],
            "invalid_manifest"
        );
    }
}

#[test]
fn qwen_speech_assets_require_both_asr_shards_index_and_tts_tokenizer_weights() {
    let root = tempfile::tempdir().unwrap();
    let asr = root.path().join(assets::ASR_DIR);
    let tts = root.path().join(assets::TTS_DIR);
    for directory in [&asr, &tts] {
        fs::create_dir_all(directory).unwrap();
        fs::write(directory.join("config.json"), b"{}").unwrap();
    }
    let read = || {
        catalog_with(
            root.path(),
            &Value::Null,
            &Value::Null,
            &Value::Null,
            &Value::Null,
        )
    };
    let only_config = read();
    for (id, required) in [
        (
            "qwen3_asr_1_7b",
            &[
                "model-00001-of-00002.safetensors",
                "model-00002-of-00002.safetensors",
                "model.safetensors.index.json",
            ][..],
        ),
        (
            "qwen3_tts_0_6b",
            &["model.safetensors", "speech_tokenizer/model.safetensors"][..],
        ),
    ] {
        let row = entry(&only_config, id);
        assert_eq!(row["weights_installed"], false);
        let evidence = &row["evidence"]["assets"];
        assert_eq!(evidence["state"], "metadata_only");
        for name in required {
            assert!(
                evidence["missing_files"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(name))
            );
        }
    }
    fs::write(asr.join("model-00001-of-00002.safetensors"), b"LFS pointer").unwrap();
    fs::write(tts.join("model.safetensors"), b"LFS pointer").unwrap();
    fs::create_dir_all(tts.join("speech_tokenizer/model.safetensors")).unwrap();
    let partial = read();
    let asr_assets = &entry(&partial, "qwen3_asr_1_7b")["evidence"]["assets"];
    assert!(
        asr_assets["size_mismatch_files"]
            .as_array()
            .unwrap()
            .contains(&json!("model-00001-of-00002.safetensors"))
    );
    let tts_assets = &entry(&partial, "qwen3_tts_0_6b")["evidence"]["assets"];
    assert_eq!(tts_assets["state"], "size_mismatch");
    assert_eq!(
        tts_assets["size_mismatch_files"],
        json!(["model.safetensors"])
    );
    assert!(
        tts_assets["missing_files"]
            .as_array()
            .unwrap()
            .contains(&json!("speech_tokenizer/model.safetensors"))
    );
}

#[test]
fn runtime_readiness_uses_each_owner_and_requires_matching_model() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("models")).unwrap();
    fs::write(root.path().join("models/ggml-base.bin"), b"present").unwrap();
    let audio = json!({"asr_provider":"whisper.cpp", "asr_ready":true, "asr_ms":12,
        "tts_provider":"Windows SAPI", "sapi_available":false, "error":"synthetic-private-marker"});
    let teaching = json!({"provider":"qwen_omni","available":true});
    let warming = json!({"mode":"managed","phase":"warming","ready":true,"warmup_completed":false,"active":false});
    let cold = catalog_with(root.path(), &teaching, &audio, &Value::Null, &warming);
    for id in [
        "whisper_base",
        "windows_sapi",
        "qwen_omni",
        "zipformer_streaming",
        "qwen3_asr_1_7b",
    ] {
        assert_eq!(entry(&cold, id)["selected"], true, "{id}");
        assert_eq!(entry(&cold, id)["ready"], false, "{id}");
    }
    assert_eq!(
        entry(&cold, "whisper_base")["evidence"]["runtime"],
        "unobserved"
    );
    assert_eq!(
        entry(&cold, "whisper_base")["evidence"]["inference"],
        "not_observed"
    );
    assert!(!cold.to_string().contains("synthetic-private-marker"));

    let audio = json!({"tts_provider":"Qwen3-TTS local PCM","sapi_available":true});
    let teaching = json!({"provider":"qwen_omni","available":true,
        "service":{"ready":true,"local":true,"phase":"ready","model":crate::kimi::OMNI_MODEL}});
    let active = json!({"mode":"managed","phase":"active","active":true,"ready":true,"warmup_completed":true});
    let mut speech = active.clone();
    speech["engine_kind"] = json!("cosy_pcm");
    speech["model"] = json!("tutor-cosy-tts");
    let warm = catalog_with(root.path(), &teaching, &audio, &speech, &active);
    for id in [
        "windows_sapi",
        "qwen_omni",
        "zipformer_streaming",
        "qwen3_asr_1_7b",
    ] {
        assert_eq!(entry(&warm, id)["ready"], true, "{id}");
    }
    assert_eq!(entry(&warm, "windows_sapi")["selected"], false);
    assert_eq!(
        entry(&warm, "windows_sapi")["evidence"]["inference"],
        "not_observed"
    );
    assert_eq!(
        entry(&warm, "qwen_omni")["evidence"]["inference"],
        "startup_text_and_speech_warmup"
    );
    assert_eq!(entry(&warm, "qwen3_tts_0_6b")["selected"], false);
    assert_eq!(entry(&warm, "qwen3_tts_0_6b")["ready"], false);
    speech["engine_kind"] = json!("qwen_pcm");
    speech["model"] = json!("tutor-qwen-tts");
    let qwen = catalog_with(root.path(), &teaching, &audio, &speech, &active);
    assert_eq!(entry(&qwen, "qwen3_tts_0_6b")["ready"], true);
    assert_eq!(
        entry(&qwen, "qwen3_tts_0_6b")["evidence"]["inference"],
        "synthetic_warmup"
    );
    speech["phase"] = json!("stopping");
    let stopping = catalog_with(root.path(), &teaching, &audio, &speech, &active);
    assert_eq!(entry(&stopping, "qwen3_tts_0_6b")["ready"], false);
}

#[test]
fn deepseek_local_preflight_and_validated_last_request_have_distinct_evidence() {
    let root = tempfile::tempdir().unwrap();
    let mut teaching = json!({"provider":"deepseek_flash","available":true,
        "last_request":{"succeeded":true,"metrics":{"transport":"deepseek_http",
        "reported_model":"another-model","private":"synthetic-private-marker"}}});
    for expected in ["not_observed", "last_request_succeeded"] {
        let catalog = catalog_with(
            root.path(),
            &teaching,
            &Value::Null,
            &Value::Null,
            &Value::Null,
        );
        let deepseek = entry(&catalog, "deepseek_flash");
        assert_eq!(deepseek["weights_installed"], Value::Null);
        assert_eq!(deepseek["selected"], true);
        assert_eq!(deepseek["ready"], false);
        assert_eq!(deepseek["evidence"]["runtime"], "local_preflight_passed");
        assert_eq!(deepseek["evidence"]["inference"], expected);
        assert!(!catalog.to_string().contains("synthetic-private-marker"));
        teaching["last_request"]["metrics"]["reported_model"] = json!("deepseek-flash");
    }
}

#[test]
fn whisper_requires_its_owner_to_report_a_loaded_context_and_successful_inference() {
    let root = tempfile::tempdir().unwrap();
    let file = assets::RequiredFile {
        name: "ggml-base.bin",
        bytes: Some(4),
    };
    fs::write(root.path().join(file.name), b"GGML").unwrap();
    let mut audio = json!({"asr_provider":"whisper.cpp","asr_ready":true,"asr_ms":8});
    for (owner, expected_ready, expected_runtime, expected_inference) in [
        (Value::Null, false, "unobserved", "not_observed"),
        (
            json!({"model_loaded":false,"ready":false,"inference":"not_observed"}),
            false,
            "not_ready",
            "not_observed",
        ),
        (
            json!({"model_loaded":false,"ready":true,"inference":"last_request_succeeded"}),
            false,
            "not_ready",
            "not_observed",
        ),
        (
            json!({"model_loaded":true,"ready":true,"inference":"not_observed"}),
            true,
            "ready",
            "not_observed",
        ),
        (
            json!({"model_loaded":true,"ready":true,"inference":"last_request_succeeded"}),
            true,
            "ready",
            "last_request_succeeded",
        ),
        (
            json!({"model_loaded":true,"ready":false,"inference":"last_request_succeeded"}),
            false,
            "not_ready",
            "last_request_succeeded",
        ),
    ] {
        audio["whisper_runtime"] = owner;
        let assets = assets::inspect(root.path(), &[file], None, "pinned_file_sizes");
        let row = model(
            "whisper_base",
            &["speech_recognition"],
            "local",
            &["audio"],
            &["text"],
            whisper_status(assets, &audio),
        );
        assert_eq!(row["selected"], true);
        assert_eq!(row["weights_installed"], true);
        assert_eq!(row["ready"], expected_ready);
        assert_eq!(row["evidence"]["runtime"], expected_runtime);
        assert_eq!(row["evidence"]["inference"], expected_inference);
    }
}

#[test]
fn managed_voice_policy_selection_precedes_load_and_cannot_override_another_engine() {
    let root = tempfile::tempdir().unwrap();
    let mut speech = json!({"mode":"managed","configured_engine":"qwen","phase":"waiting_gpu",
        "active":false, "ready":false, "warmup_completed":false});
    let read = |speech: &Value| {
        let catalog = catalog_with(
            root.path(),
            &Value::Null,
            &Value::Null,
            speech,
            &Value::Null,
        );
        entry(&catalog, "qwen3_tts_0_6b").clone()
    };
    let waiting = read(&speech);
    assert_eq!(waiting["selected"], true);
    assert_eq!(waiting["ready"], false);
    assert_eq!(waiting["evidence"]["runtime"], "not_ready");

    speech["configured_engine"] = json!("cosy");
    let cosy = read(&speech);
    assert_eq!(cosy["selected"], false);
    assert_eq!(cosy["evidence"]["runtime"], "unobserved");

    let conflict = json!({"mode":"managed","configured_engine":"cosy","phase":"active",
        "active":true,"ready":true,"warmup_completed":true,"model":"tutor-qwen-tts","engine_kind":"qwen_pcm"});
    let stale = read(&conflict);
    assert_eq!(stale["ready"], false);
    assert_eq!(stale["evidence"]["inference"], "not_observed");

    let external = json!({"mode":"external","phase":"checking","ready":false});
    assert_eq!(read(&external)["selected"], false);
}
