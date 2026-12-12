#[path = "capabilities_assets.rs"]
mod assets;

use assets::Assets;
use serde::Serialize;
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

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum RuntimeState {
    Unobserved,
    NotReady,
    Ready,
    LocalPreflightPassed,
    LocalPreflightFailed,
}

impl RuntimeState {
    fn observed(ready: bool) -> Self {
        if ready { Self::Ready } else { Self::NotReady }
    }
}

struct Status {
    assets: Assets,
    selected: bool,
    runtime: RuntimeState,
    inference: &'static str,
    basis: &'static str,
}

fn model(
    id: &str,
    tasks: &[&str],
    locality: &str,
    input: &[&str],
    output: &[&str],
    status: Status,
) -> Value {
    json!({
        "id":id,
        "tasks":tasks,
        "locality":locality,
        "input_modalities":input,
        "output_modalities":output,
        "adapter_registered":true,
        "weights_installed":status.assets.installed(),
        "selected":status.selected,
        "ready":status.runtime == RuntimeState::Ready,
        "readiness_basis":status.basis,
        "evidence":{
            "version":1,
            "assets":status.assets,
            "runtime":status.runtime,
            "inference":status.inference,
        },
        "motion_planning":"not_connected",
    })
}

fn kimi_status(teaching: &Value) -> Status {
    let selected = selected_teaching(teaching, "kimi");
    let verified = selected && teaching["verified"] == true;
    Status {
        assets: Assets::not_applicable(),
        selected,
        runtime: if selected {
            RuntimeState::observed(verified && teaching["available"] == true)
        } else {
            RuntimeState::Unobserved
        },
        inference: if verified {
            "verified_profile_canary"
        } else {
            "not_observed"
        },
        basis: "existing_kimi_profile_verification",
    }
}

fn deepseek_status(teaching: &Value) -> Status {
    let selected = selected_teaching(teaching, "deepseek_flash");
    let last = &teaching["last_request"];
    let success = selected
        && last["succeeded"] == true
        && last["metrics"]["transport"] == "deepseek_http"
        && last["metrics"]["reported_model"] == "deepseek-flash";
    Status {
        assets: Assets::not_applicable(),
        selected,
        runtime: if !selected {
            RuntimeState::Unobserved
        } else {
            match teaching["available"].as_bool() {
                Some(true) => RuntimeState::LocalPreflightPassed,
                Some(false) => RuntimeState::LocalPreflightFailed,
                None => RuntimeState::Unobserved,
            }
        },
        inference: if success {
            "last_request_succeeded"
        } else {
            "not_observed"
        },
        basis: "client_and_credential_preflight_not_remote_success",
    }
}

fn omni_model(assets: Assets, teaching: &Value) -> Value {
    let selected = selected_teaching(teaching, "qwen_omni");
    let service = &teaching["service"];
    // These fields are captured by the owner after health reports successful
    // text AND speech warmup. Polling this catalog never contacts the sidecar.
    let ready = selected
        && teaching["available"] == true
        && service["ready"] == true
        && service["phase"] == "ready"
        && service["model"] == crate::kimi::OMNI_MODEL
        && service["local"] == true;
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
        Status {
            assets,
            selected,
            runtime: if selected {
                RuntimeState::observed(ready)
            } else {
                RuntimeState::Unobserved
            },
            inference: if ready {
                "startup_text_and_speech_warmup"
            } else {
                "not_observed"
            },
            basis: "local_model_health_and_text_speech_warmup",
        },
    )
}

fn whisper_status(assets: Assets, audio: &Value) -> Status {
    // The generic asr_ready/asr_ms fields can describe a different engine.
    let owner = &audio["whisper_runtime"];
    let loaded = owner["model_loaded"].as_bool();
    let runtime = match (loaded, owner["ready"].as_bool()) {
        (Some(loaded), Some(ready)) => RuntimeState::observed(loaded && ready),
        _ => RuntimeState::Unobserved,
    };
    Status {
        assets,
        selected: audio["asr_provider"]
            .as_str()
            .is_some_and(|p| p.contains("whisper.cpp")),
        runtime,
        inference: if loaded == Some(true) && owner["inference"] == "last_request_succeeded" {
            "last_request_succeeded"
        } else {
            "not_observed"
        },
        basis: "whisper_context_owner",
    }
}

fn managed_status(
    assets: Assets,
    snapshot: &Value,
    policy_matches: bool,
    runtime_matches: bool,
) -> Status {
    let selected = policy_matches
        && snapshot["phase"] != "configuration_error"
        && (snapshot["active"] == true
            || matches!(snapshot["mode"].as_str(), Some("managed" | "external")));
    let warmed = runtime_matches && snapshot["warmup_completed"] == true;
    let ready = warmed
        && snapshot["active"] == true
        && snapshot["ready"] == true
        && snapshot["phase"] == "active"
        && snapshot["shutting_down"] != true;
    Status {
        assets,
        selected,
        runtime: if (runtime_matches || selected) && snapshot["ready"].is_boolean() {
            RuntimeState::observed(ready)
        } else {
            RuntimeState::Unobserved
        },
        inference: if warmed {
            "synthetic_warmup"
        } else {
            "not_observed"
        },
        basis: "managed_runtime_readiness",
    }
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
    // A managed policy identifies the selection before a GPU slot or health
    // check. External descriptors identify an engine only after validation.
    let configured_engine = if local_speech["mode"] == "managed" {
        local_speech["configured_engine"].as_str()
    } else {
        None
    };
    let qwen_voice = local_speech["engine_kind"] == "qwen_pcm"
        && local_speech["model"] == "tutor-qwen-tts"
        && configured_engine.is_none_or(|engine| engine == "qwen");
    let qwen_selected = configured_engine.map_or(qwen_voice, |engine| engine == "qwen");
    let mut models = vec![
        model(
            "kimi",
            &["tutor_turn", "memory_consolidation"],
            "remote",
            &["text"],
            &["text"],
            kimi_status(teaching),
        ),
        model(
            "deepseek_flash",
            &["tutor_turn", "motion_plan"],
            "remote",
            &["text"],
            &["text"],
            deepseek_status(teaching),
        ),
        omni_model(
            assets::omni_assets(&root.join(assets::OMNI_DIR), &assets::OMNI_FILES),
            teaching,
        ),
        model(
            "whisper_base",
            &["speech_recognition"],
            "local",
            &["audio"],
            &["text"],
            whisper_status(assets::whisper(root), audio),
        ),
        model(
            "zipformer_streaming",
            &["speech_recognition"],
            "local",
            &["audio"],
            &["text"],
            managed_status(assets::zipformer(root), local_asr, true, true),
        ),
        model(
            "qwen3_asr_1_7b",
            &["speech_recognition"],
            "local",
            &["audio"],
            &["text"],
            managed_status(assets::qwen_asr(root), final_asr, true, true),
        ),
        model(
            "windows_sapi",
            &["speech_synthesis"],
            "local",
            &["text"],
            &["audio"],
            Status {
                assets: Assets::not_applicable(),
                selected: audio["tts_provider"]
                    .as_str()
                    .is_some_and(|p| p.contains("SAPI")),
                runtime: audio["sapi_available"]
                    .as_bool()
                    .map_or(RuntimeState::Unobserved, RuntimeState::observed),
                inference: "not_observed",
                basis: "speech_owner_sapi_initialization",
            },
        ),
        model(
            "qwen3_tts_0_6b",
            &["speech_synthesis"],
            "local",
            &["text"],
            &["audio"],
            managed_status(
                assets::qwen_tts(root),
                local_speech,
                qwen_selected,
                qwen_voice,
            ),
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

    include!("capabilities_tests.rs");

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
