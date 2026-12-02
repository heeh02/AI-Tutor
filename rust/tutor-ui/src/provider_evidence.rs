//! Read-only diagnostics for C's optional capability evidence v1.
use serde_json::Value;

pub struct FrozenEvidenceContract(());

#[derive(Debug, PartialEq)]
pub struct ProviderEvidenceRow {
    pub id: &'static str,
    pub name: &'static str,
    pub adapter: &'static str,
    pub selected: &'static str,
    pub assets: &'static str,
    pub runtime: &'static str,
    pub inference: &'static str,
}

const PROVIDERS: &[(&str, &str)] = &[
    ("kimi", "Kimi"),
    ("deepseek_flash", "DeepSeek Flash"),
    ("qwen_omni", "Qwen Omni"),
    ("whisper_base", "Whisper base"),
    ("zipformer_streaming", "Zipformer"),
    ("qwen3_asr_1_7b", "Qwen3-ASR 1.7B"),
    ("windows_sapi", "Windows SAPI"),
    ("qwen3_tts_0_6b", "Qwen3-TTS 0.6B"),
];

type Label = (&'static str, &'static str);
const UNKNOWN: Label = ("Unknown", "未知");

fn label(value: Option<Label>, en: bool) -> &'static str {
    let (english, chinese) = value.unwrap_or(UNKNOWN);
    if en {
        english
    } else {
        chinese
    }
}

pub(crate) fn verified_teaching_permission(permission: &Value) -> bool {
    permission["version"] == "teaching_fallback_permission_v1"
        && permission["purpose"] == "ordinary_teaching_omni_to_deepseek"
        && permission["configuration_checked"] == true
        && permission["current_session"]["all_future_requests_in_session"].is_boolean()
        && permission["current_session"]["unexpired_request_grants"].is_u64()
}

/// Read the current-session permission. Transport evidence belongs to each request.
pub(crate) fn teaching_fallback_notice(permission: &Value, en: bool) -> String {
    let unknown = (
        "The workstation could not confirm whether this session permits remote teaching fallback to DeepSeek V4 Pro.",
        "工作台暂时无法确认此会话是否允许将教学请求转交远端 DeepSeek V4 Pro。",
    );
    let scope = &permission["current_session"];
    let notice = if verified_teaching_permission(permission) {
        match (
            scope["all_future_requests_in_session"].as_bool(),
            scope["unexpired_request_grants"].as_u64(),
        ) {
            (Some(true), Some(_)) => (
                "This session permits remote fallback to DeepSeek V4 Pro for all ordinary teaching requests.",
                "此会话允许在需要时将所有常规教学请求转交远端 DeepSeek V4 Pro。",
            ),
            (Some(false), Some(0)) => (
                "Remote teaching fallback to DeepSeek V4 Pro is off for this session.",
                "此会话未启用面向 DeepSeek V4 Pro 的远端教学回退。",
            ),
            (Some(false), Some(_)) => (
                "This session permits remote fallback to DeepSeek V4 Pro only for individually authorized teaching requests.",
                "此会话只允许将单独获得授权的教学请求转交远端 DeepSeek V4 Pro。",
            ),
            _ => unknown,
        }
    } else {
        unknown
    };
    label(Some(notice), en).into()
}

fn flag(value: &Value, yes: Label, no: Label, en: bool) -> &'static str {
    label(value.as_bool().map(|v| if v { yes } else { no }), en)
}

impl FrozenEvidenceContract {
    pub fn advertised(value: &Value) -> Option<Self> {
        if value["available"] != true || value["contract_version"] != "model_evidence_v1" {
            return None;
        }
        Self::verify(
            Some("ef88b8ee20a1015640db6923bbe5675971d6c755"),
            value["contract_revision"].as_str()?,
        )
    }
    pub fn verify(pm_pin: Option<&str>, installed_sha: &str) -> Option<Self> {
        let pin = pm_pin?;
        (pin.len() == 40
            && pin
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && pin.bytes().any(|b| b != b'0')
            && pin == installed_sha)
            .then_some(Self(()))
    }

    /// An empty result preserves the legacy diagnostics. Do not carry evidence between polls.
    pub fn rows(&self, catalog: &Value, en: bool) -> Vec<ProviderEvidenceRow> {
        if catalog["protocol_version"].as_u64() != Some(1) {
            return Vec::new();
        }
        let Some(models) = catalog["models"].as_array() else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        let mut has_version_one = false;
        for &(id, name) in PROVIDERS {
            let mut matches = models
                .iter()
                .filter(|model| model["id"].as_str() == Some(id));
            let Some(model) = matches.next() else {
                continue;
            };
            if matches.next().is_some() {
                continue;
            }
            let evidence = &model["evidence"];
            let version_one = evidence["version"].as_u64() == Some(1);
            has_version_one |= version_one;
            rows.push(ProviderEvidenceRow {
                id,
                name,
                adapter: flag(
                    &model["adapter_registered"],
                    ("Registered", "已登记"),
                    ("Unregistered", "未登记"),
                    en,
                ),
                selected: flag(
                    &model["selected"],
                    ("Selected", "已选择"),
                    ("Not selected", "未选择"),
                    en,
                ),
                assets: label(version_one.then(|| asset_fact(id, model)).flatten(), en),
                runtime: label(version_one.then(|| runtime_fact(id, model)).flatten(), en),
                inference: label(version_one.then(|| inference_fact(id, model)).flatten(), en),
            });
        }
        if has_version_one {
            rows
        } else {
            Vec::new()
        }
    }
}

// C emits these file lists as fixed relative names. The panel only needs their counts,
// and never renders filenames or arbitrary text from the service.
fn file_count(list: &Value) -> Option<usize> {
    let files = list.as_array()?;
    files
        .iter()
        .all(|f| f.as_str().is_some_and(|s| !s.is_empty()))
        .then_some(files.len())
}

fn asset_fact(id: &str, model: &Value) -> Option<Label> {
    let assets = &model["evidence"]["assets"];
    let state = assets["state"].as_str()?;
    let basis = match id {
        "kimi" | "deepseek_flash" | "windows_sapi" => "not_applicable",
        "zipformer_streaming" | "qwen3_tts_0_6b" => "pinned_weight_sizes_and_required_files",
        "whisper_base" | "qwen_omni" | "qwen3_asr_1_7b" => "pinned_file_sizes",
        _ => return None,
    };
    if assets["basis"] != basis || (state == "not_applicable") != (basis == "not_applicable") {
        return None;
    }
    let missing = file_count(&assets["missing_files"])?;
    let mismatches = file_count(&assets["size_mismatch_files"])?;
    if let Some(installed) = model.get("weights_installed") {
        let agrees = if state == "not_applicable" {
            installed.is_null()
        } else {
            installed.as_bool() == Some(state == "present")
        };
        if !agrees {
            return None;
        }
    }
    Some(match state {
        "not_applicable" if missing == 0 && mismatches == 0 => ("Not applicable", "不适用"),
        "present" if missing == 0 && mismatches == 0 => ("File checks passed", "文件检查通过"),
        "missing" if missing > 0 => ("Files missing", "缺少文件"),
        "metadata_only" if missing > 0 => ("Only metadata found", "仅有元数据"),
        "incomplete" if missing > 0 && mismatches == 0 => {
            ("Required files missing", "缺少必要文件")
        }
        "size_mismatch" if mismatches > 0 => ("File size mismatch", "文件大小不符"),
        "invalid_manifest" if id == "qwen_omni" && missing == 0 && mismatches == 0 => {
            ("Invalid installation manifest", "安装清单无效")
        }
        "unreadable" => ("Could not read files", "文件无法读取"),
        _ => return None,
    })
}

fn runtime_fact(id: &str, model: &Value) -> Option<Label> {
    let runtime = model["evidence"]["runtime"].as_str()?;
    if model
        .get("ready")
        .is_some_and(|value| value.as_bool() != Some(runtime == "ready"))
    {
        return None;
    }
    Some(match (id, runtime) {
        (_, "unobserved") => ("Not observed", "尚无观测"),
        ("deepseek_flash", "local_preflight_passed") if model["selected"] == true => {
            ("Local preflight passed", "本地预检通过")
        }
        ("deepseek_flash", "local_preflight_failed") if model["selected"] == true => {
            ("Local preflight failed", "本地预检失败")
        }
        ("deepseek_flash", _) => return None,
        ("qwen_omni" | "kimi", _) if model["selected"] != true => return None,
        (_, "not_ready") => ("Not ready", "未就绪"),
        (_, "ready") => ("Ready", "已就绪"),
        _ => return None,
    })
}

fn inference_fact(id: &str, model: &Value) -> Option<Label> {
    let evidence = &model["evidence"];
    let inference = evidence["inference"].as_str()?;
    let selected = model["selected"].as_bool() == Some(true);
    Some(match (id, inference) {
        (_, "not_observed") => ("Not observed", "尚无观测"),
        ("kimi", "verified_profile_canary") if selected => {
            ("Profile verification probe succeeded", "档案验证探针成功")
        }
        ("deepseek_flash", "last_request_succeeded") if selected => {
            ("Last request succeeded", "上一次请求成功")
        }
        ("whisper_base", "last_request_succeeded") => ("Last request succeeded", "上一次请求成功"),
        ("qwen_omni", "startup_text_and_speech_warmup")
            if selected && evidence["runtime"] == "ready" && runtime_fact(id, model).is_some() =>
        {
            (
                "Text and speech startup warmup completed",
                "文本与语音启动预热完成",
            )
        }
        ("zipformer_streaming" | "qwen3_asr_1_7b" | "qwen3_tts_0_6b", "synthetic_warmup") => {
            ("Synthetic warmup completed", "合成输入预热完成")
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PIN: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn teaching_fallback_notice_uses_only_verified_current_session_grants() {
        let document = json!({
            "version":"teaching_fallback_permission_v1","purpose":"ordinary_teaching_omni_to_deepseek",
            "configuration_checked":true,"current_session":{"all_future_requests_in_session":false,"unexpired_request_grants":0},
            "enabled":true,"active_grants":3,"last_request":{"fallback_transport":"response_headers_received"}
        });
        let text = |value: &Value| teaching_fallback_notice(value, true);
        assert!(text(&document).contains("off for this session"));
        let mut individual = document.clone();
        individual["current_session"]["unexpired_request_grants"] = json!(2);
        assert!(text(&individual).contains("individually authorized"));
        let mut all = individual;
        all["current_session"]["all_future_requests_in_session"] = json!(true);
        assert!(text(&all).contains("all ordinary teaching requests"));
        assert!(teaching_fallback_notice(&all, false).contains("所有常规教学请求"));

        let unknown = text(&Value::Null);
        for (field, bad) in [
            ("version", json!("future_version")),
            ("purpose", json!("motion")),
            ("configuration_checked", json!(false)),
            ("current_session", Value::Null),
            (
                "current_session",
                json!({"all_future_requests_in_session":true}),
            ),
            (
                "current_session",
                json!({"all_future_requests_in_session":false,"unexpired_request_grants":-1}),
            ),
            (
                "current_session",
                json!({"all_future_requests_in_session":"false","unexpired_request_grants":0}),
            ),
        ] {
            let mut malformed = all.clone();
            malformed[field] = bad;
            assert_eq!(text(&malformed), unknown, "{field}");
        }
        assert!(teaching_fallback_notice(&Value::Null, false).contains("暂时无法确认"));
    }

    fn rows(models: &[Value]) -> Vec<ProviderEvidenceRow> {
        FrozenEvidenceContract::verify(Some(PIN), PIN)
            .unwrap()
            .rows(&json!({"protocol_version":1,"models":models}), true)
    }

    fn omni() -> Value {
        json!({
            "id":"qwen_omni", "adapter_registered":true, "selected":true,
            "weights_installed":true, "ready":false,
            "evidence": {"version":1, "runtime":"not_ready", "inference":"not_observed",
                "assets":{"state":"present", "basis":"pinned_file_sizes", "missing_files":[], "size_mismatch_files":[]}}
        })
    }

    #[test]
    fn requires_matching_full_pm_pin_numeric_versions_and_a_recognized_unique_row() {
        let zero = "0".repeat(40);
        let uppercase = PIN.to_ascii_uppercase();
        for pin in [
            None,
            Some(&PIN[..39]),
            Some(zero.as_str()),
            Some(uppercase.as_str()),
        ] {
            assert!(FrozenEvidenceContract::verify(pin, pin.unwrap_or_default()).is_none());
        }
        assert!(FrozenEvidenceContract::verify(
            Some(PIN),
            "abcdefabcdefabcdefabcdefabcdefabcdefabcd"
        )
        .is_none());
        let contract = FrozenEvidenceContract::verify(Some(PIN), PIN).unwrap();
        for version in [json!("1"), json!(1.0), json!(2), Value::Null] {
            assert!(contract
                .rows(&json!({"protocol_version":version,"models":[omni()]}), true)
                .is_empty());
            let mut row = omni();
            row["evidence"]["version"] = version;
            assert!(rows(&[row]).is_empty());
        }
        assert!(rows(&[json!({"id":"kimi","ready":true,"weights_installed":true})]).is_empty());
        let mut unknown = omni();
        unknown["id"] = json!("future_provider");
        assert!(rows(&[unknown, omni(), omni()]).is_empty());
    }

    #[test]
    fn installed_and_selected_omni_with_unloaded_runtime_has_no_inference_proof() {
        let mut row = omni();
        row["tasks"] = json!(["tutor_turn", "motion_plan", "vision_description"]);
        row["motion_planning"] = json!("keyframes");
        row["task_results"] = json!({"motion_plan":"verified","vision_description":"verified"});
        let result = rows(&[row.clone()]);
        assert_eq!(
            result,
            vec![ProviderEvidenceRow {
                id: "qwen_omni",
                name: "Qwen Omni",
                adapter: "Registered",
                selected: "Selected",
                assets: "File checks passed",
                runtime: "Not ready",
                inference: "Not observed",
            }]
        );
        row["evidence"]["runtime"] = json!("ready");
        row["ready"] = json!(true);
        row["evidence"]["inference"] = json!("startup_text_and_speech_warmup");
        assert_eq!(
            rows(&[row.clone()])[0].inference,
            "Text and speech startup warmup completed"
        );
        row["evidence"]["inference"] = json!({"task":"motion_plan", "verified":true});
        assert_eq!(rows(&[row])[0].inference, "Unknown");
    }

    #[test]
    fn a_later_legacy_or_malformed_row_cannot_borrow_another_snapshots_proof() {
        let mut kimi = json!({"id":"kimi","adapter_registered":true,"selected":true,"ready":true,
            "evidence":{"version":1,"runtime":"ready","inference":"verified_profile_canary"}});
        assert_eq!(
            rows(&[kimi.clone()])[0].inference,
            "Profile verification probe succeeded"
        );
        kimi["evidence"] =
            json!({"version":2,"runtime":"ready","inference":"verified_profile_canary"});
        let mixed = rows(&[omni(), kimi.clone()]);
        let later = mixed.iter().find(|m| m.id == "kimi").unwrap();
        assert_eq!(
            (later.selected, later.runtime, later.inference),
            ("Selected", "Unknown", "Unknown")
        );
        kimi["evidence"] =
            json!({"version":1,"runtime":true,"inference":"verified_profile_canary"});
        kimi["selected"] = json!(false);
        assert_eq!(rows(&[kimi])[0].inference, "Unknown");
        let partial =
            json!({"id":"whisper_base","selected":"true","ready":true,"evidence":{"version":1}});
        let row = rows(&[partial]).pop().unwrap();
        assert_eq!(
            (
                row.adapter,
                row.selected,
                row.assets,
                row.runtime,
                row.inference
            ),
            ("Unknown", "Unknown", "Unknown", "Unknown", "Unknown")
        );
    }

    #[test]
    fn preflight_warmup_last_request_and_initialization_remain_distinct() {
        let mut deepseek = json!({"id":"deepseek_flash","selected":true,"ready":false,
            "weights_installed":null,"evidence":{"version":1,"runtime":"local_preflight_passed","inference":"not_observed",
            "assets":{"state":"not_applicable","basis":"not_applicable","missing_files":[],"size_mismatch_files":[]}}});
        let row = rows(&[deepseek.clone()]).pop().unwrap();
        assert_eq!(
            (row.assets, row.runtime, row.inference),
            ("Not applicable", "Local preflight passed", "Not observed")
        );
        deepseek["evidence"]["inference"] = json!("last_request_succeeded");
        assert_eq!(rows(&[deepseek])[0].inference, "Last request succeeded");
        let whisper = json!({"id":"whisper_base","ready":false,"evidence":{"version":1,"runtime":"not_ready","inference":"last_request_succeeded"}});
        let row = rows(&[whisper]).pop().unwrap();
        assert_eq!(
            (row.runtime, row.inference),
            ("Not ready", "Last request succeeded")
        );
        let mut sapi = json!({"id":"windows_sapi","ready":true,"evidence":{"version":1,"runtime":"ready","inference":"not_observed"}});
        assert_eq!(rows(&[sapi.clone()])[0].inference, "Not observed");
        sapi["evidence"]["inference"] = json!("startup_text_and_speech_warmup");
        assert_eq!(rows(&[sapi])[0].inference, "Unknown");
        for id in ["zipformer_streaming", "qwen3_asr_1_7b", "qwen3_tts_0_6b"] {
            let row = json!({"id":id,"ready":false,"evidence":{"version":1,"runtime":"not_ready","inference":"synthetic_warmup"}});
            assert_eq!(rows(&[row])[0].inference, "Synthetic warmup completed");
        }
    }

    #[test]
    fn incompatible_asset_or_runtime_claim_only_removes_the_affected_fact() {
        let mut row = omni();
        row["evidence"]["assets"]["missing_files"] = json!(["model-00001-of-00004.safetensors"]);
        assert_eq!(rows(&[row.clone()])[0].assets, "Unknown");
        row["evidence"]["assets"]["state"] = json!("incomplete");
        row["weights_installed"] = json!(false);
        row["evidence"]["runtime"] = json!("ready");
        row["evidence"]["inference"] = json!("startup_text_and_speech_warmup");
        let partial = rows(&[row.clone()]).pop().unwrap();
        assert_eq!(
            (partial.assets, partial.runtime, partial.inference),
            ("Required files missing", "Unknown", "Unknown")
        );
        row["evidence"]["assets"]["basis"] = json!("title_says_installed");
        assert_eq!(rows(&[row.clone()])[0].assets, "Unknown");
        row["evidence"]["assets"] = json!({"state":"present","basis":"pinned_file_sizes","missing_files":"[]", "size_mismatch_files":[]});
        assert_eq!(rows(&[row])[0].assets, "Unknown");
    }
}
