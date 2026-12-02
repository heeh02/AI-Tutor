use serde_json::{Value, json};
use std::path::Path;

pub struct RuntimeCapabilities<'a> {
    pub teaching: &'a Value,
    pub audio: &'a Value,
    pub local_speech: &'a Value,
    pub local_asr: &'a Value,
    pub final_asr: &'a Value,
    pub local_memory: &'a Value,
}

fn selected_teaching(teaching: &Value, provider: &str) -> bool {
    teaching["provider"] == provider
}

fn model(
    id: &str,
    tasks: &[&str],
    locality: &str,
    input: &[&str],
    output: &[&str],
    installed: Option<bool>,
    selected: bool,
    ready: bool,
    readiness_basis: &str,
) -> Value {
    json!({
        "id":id,
        "tasks":tasks,
        "locality":locality,
        "input_modalities":input,
        "output_modalities":output,
        "adapter_registered":true,
        "weights_installed":installed,
        "selected":selected,
        "ready":ready,
        "readiness_basis":readiness_basis,
        "motion_planning":"not_connected",
    })
}

pub fn catalog(root: &Path, runtime: RuntimeCapabilities<'_>) -> Value {
    let RuntimeCapabilities {
        teaching,
        audio,
        local_speech,
        local_asr,
        final_asr,
        local_memory,
    } = runtime;
    let whisper_installed = root.join("models/ggml-base.bin").is_file();
    let omni_installed = root
        .join("models/qwen-omni/download-manifest.json")
        .is_file();
    let qwen_asr_installed = root
        .join("models/speech/Qwen3-ASR-1.7B-7278e1e7/config.json")
        .is_file();
    let qwen_tts_installed = root
        .join("models/speech/Qwen3-TTS-12Hz-0.6B-CustomVoice/config.json")
        .is_file();
    let mut models = vec![
        model(
            "kimi",
            &["tutor_turn", "memory_consolidation"],
            "remote",
            &["text"],
            &["text"],
            None,
            selected_teaching(teaching, "kimi"),
            selected_teaching(teaching, "kimi") && teaching["available"] == true,
            "existing_kimi_profile_verification",
        ),
        model(
            "deepseek_flash",
            &["tutor_turn", "motion_plan"],
            "remote",
            &["text"],
            &["text"],
            None,
            selected_teaching(teaching, "deepseek_flash"),
            selected_teaching(teaching, "deepseek_flash") && teaching["available"] == true,
            "client_and_credential_preflight_not_remote_success",
        ),
        model(
            "qwen_omni",
            &[
                "tutor_turn",
                "motion_plan",
                "vision_description",
                "speech_recognition",
                "speech_synthesis",
            ],
            "local",
            &["text", "image", "audio"],
            &["text", "audio"],
            Some(omni_installed),
            selected_teaching(teaching, "qwen_omni"),
            selected_teaching(teaching, "qwen_omni") && teaching["available"] == true,
            "local_model_health_and_text_speech_warmup",
        ),
        model(
            "whisper_base",
            &["speech_recognition"],
            "local",
            &["audio"],
            &["text"],
            Some(whisper_installed),
            audio["asr_provider"]
                .as_str()
                .is_some_and(|provider| provider.contains("whisper.cpp")),
            whisper_installed,
            "weight_file_presence_until_inference",
        ),
        model(
            "zipformer_streaming",
            &["speech_recognition"],
            "local",
            &["audio"],
            &["text"],
            None,
            local_asr["active"] == true,
            local_asr["ready"] == true,
            "managed_runtime_readiness",
        ),
        model(
            "qwen3_asr_1_7b",
            &["speech_recognition"],
            "local",
            &["audio"],
            &["text"],
            Some(qwen_asr_installed),
            final_asr["active"] == true,
            final_asr["ready"] == true,
            "managed_runtime_readiness",
        ),
        model(
            "windows_sapi",
            &["speech_synthesis"],
            "local",
            &["text"],
            &["audio"],
            None,
            audio["tts_provider"]
                .as_str()
                .is_some_and(|provider| provider.contains("SAPI")),
            audio["sapi_available"] == true,
            "speech_owner_sapi_initialization",
        ),
        model(
            "qwen3_tts_0_6b",
            &["speech_synthesis"],
            "local",
            &["text"],
            &["audio"],
            Some(qwen_tts_installed),
            local_speech["active"] == true,
            local_speech["ready"] == true,
            "managed_runtime_readiness",
        ),
    ];
    for entry in &mut models {
        if matches!(entry["id"].as_str(), Some("qwen_omni" | "deepseek_flash")) {
            entry["motion_planning"] = json!("keyframes");
            entry["motion_planning_basis"] = json!("adapter_contract_only");
        }
    }
    json!({
        "protocol_version":1,
        "models":models,
        "memory":{
            "authority":"rust_store_sqlite",
            "retrieval":if local_memory["mode"] == "bge_cpu" {"bge_m3_plus_lexical"} else {"lexical"},
            "retrieval_ready":local_memory["ready"] == true,
            "shared_across_renderers_and_hosts":true
        },
        "renderers":[
            {"id":"lite","implemented":true,"loads_simulation":false},
            {"id":"kinematic_simulation","implemented":false,"loads_simulation":true}
        ],
        "hosts":[
            {"id":"standalone","implemented":true},
            {"id":"deepseek_harness","implemented":false,"authority":"optional_restricted_adapter"}
        ],
        "presets":[
            {"id":"lite","components":["remote_tutor","cpu_asr","windows_sapi","lite"]},
            {"id":"voice_enhanced","components":["qwen3_asr_1_7b","qwen3_tts_0_6b"]},
            {"id":"local_multimodal","components":["qwen_omni"]},
            {"id":"offline_basic","components":["local_tutor_when_explicitly_configured","cpu_asr","windows_sapi","lite"]}
        ],
        "device_authority":"existing_rust_device_owners",
        "actuator_execution":false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_distinguishes_registration_installation_selection_and_readiness() {
        let root = tempfile::tempdir().unwrap();
        let teaching = json!({"provider":"qwen_omni","available":false});
        let audio = json!({"asr_provider":"whisper.cpp","tts_provider":"Windows SAPI"});
        let idle = json!({"active":false,"ready":false});
        let memory = json!({"mode":"disabled","ready":false});
        let value = catalog(
            root.path(),
            RuntimeCapabilities {
                teaching: &teaching,
                audio: &audio,
                local_speech: &idle,
                local_asr: &idle,
                final_asr: &idle,
                local_memory: &memory,
            },
        );
        let omni = value["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "qwen_omni")
            .unwrap();
        assert_eq!(omni["adapter_registered"], true);
        assert_eq!(omni["weights_installed"], false);
        assert_eq!(omni["selected"], true);
        assert_eq!(omni["ready"], false);
        assert_eq!(omni["motion_planning"], "keyframes");
        assert_eq!(omni["motion_planning_basis"], "adapter_contract_only");
        assert!(
            omni["tasks"]
                .as_array()
                .unwrap()
                .contains(&json!("motion_plan"))
        );
        assert_eq!(value["actuator_execution"], false);
        assert_eq!(value["renderers"][1]["implemented"], false);
    }
}
