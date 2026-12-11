//! Session selection, confirmed turns, delivery, settings and cancellation.
use super::super::{Workstation, allowed_keys, recording, text, voice_loop};
use crate::store::s;
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::sync::Arc;

pub(super) async fn dispatch(
    app: Arc<Workstation>,
    method: &str,
    route: &[&str],
    data: &Value,
) -> Result<Value> {
    match (method, route) {
        ("POST", []) => {
            allowed_keys(data, &["learner_id", "resume"])?;
            app.select(
                text(data, "learner_id", 1, 80)?,
                data["resume"].as_bool().unwrap_or(true),
            )
            .await
        }
        ("POST", [sid, "turns"]) => {
            if data.get("schema_version").is_some() {
                let intent =
                    serde_json::from_value::<crate::store::TurnSubmissionV2>(data.clone())?;
                ensure!(intent.identity.session_id == *sid, "提交会话与路径不一致");
                return app.submit_turn_v2(&intent).await;
            }
            allowed_keys(
                data,
                &[
                    "text",
                    "auto_speak",
                    "client_submission_id",
                    "expected_generation",
                    "voice_loop",
                    "recording_generation",
                    "input_origin",
                ],
            )?;
            let expected_generation = recording::expected_generation(data)?;
            let auto_speak = match data.get("auto_speak") {
                Some(value) => value.as_bool().ok_or_else(|| anyhow!("自动朗读选项无效"))?,
                None => false,
            };
            let client_submission_id = match data.get("client_submission_id") {
                Some(value) => Some(
                    value
                        .as_str()
                        .filter(|s| {
                            !s.is_empty()
                                && s.len() <= 96
                                && s.bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
                        })
                        .ok_or_else(|| anyhow!("提交关联标识无效"))?,
                ),
                None => None,
            };
            let value = text(data, "text", 1, 4000)?;
            ensure!(!value.trim().is_empty(), "请输入内容");
            let input_origin = data
                .get("input_origin")
                .map(|value| serde_json::from_value::<recording::TurnInputOrigin>(value.clone()))
                .transpose()?;
            let loop_tag = voice_loop::LoopTag::parse(data.get("voice_loop"))?;
            let recording_generation = data
                .get("recording_generation")
                .map(|v| v.as_u64().ok_or_else(|| anyhow!("录音代次无效")))
                .transpose()?;
            ensure!(
                loop_tag.is_some() == recording_generation.is_some(),
                "轮换标识和录音代次必须同时提供"
            );
            app.submit_confirmed_turn(
                sid,
                value,
                auto_speak,
                client_submission_id,
                expected_generation,
                loop_tag.as_ref(),
                recording_generation,
                input_origin.as_ref(),
            )
            .await
        }
        ("POST", [sid, "voice-loop", "enable"]) => app.enable_voice_loop(sid, data).await,
        ("POST", [sid, "voice-loop", id, "heartbeat"]) => {
            app.heartbeat_voice_loop(sid, id, data).await
        }
        ("POST", [sid, "voice-loop", id, "stop"]) => app.stop_voice_loop(sid, id, data).await,
        ("POST", [sid, "delivery"]) => {
            allowed_keys(data, &["turn_id", "status"])?;
            ensure!(s(data, "status") == "shown", "无效投递状态");
            app.deliver(sid, text(data, "turn_id", 1, 80)?).await
        }
        ("GET", [sid, "streams", rid]) => {
            ensure!(
                !sid.is_empty() && sid.len() <= 80 && !rid.is_empty() && rid.len() <= 80,
                "教学流编号无效"
            );
            app.tutor_stream(sid, rid).await
        }
        ("POST", [sid, "streams", rid, "display"]) => {
            allowed_keys(data, &["generation", "sequence"])?;
            let generation = data["generation"]
                .as_i64()
                .filter(|v| *v > 0)
                .ok_or_else(|| anyhow!("教学显示代次无效"))?;
            let sequence = data["sequence"]
                .as_u64()
                .filter(|v| *v < 12)
                .ok_or_else(|| anyhow!("教学显示编号无效"))? as usize;
            app.display_segment(sid, rid, generation, sequence).await
        }
        ("POST", [sid, "streams", rid, "speech", "close"]) => {
            allowed_keys(data, &["generation", "reason"])?;
            ensure!(
                !sid.is_empty() && sid.len() <= 80 && !rid.is_empty() && rid.len() <= 80,
                "教学流编号无效"
            );
            let generation = data["generation"]
                .as_i64()
                .filter(|v| *v > 0)
                .ok_or_else(|| anyhow!("教学停声代次无效"))?;
            app.pause_voice_loop_reply(sid, rid, generation, "speech_closed");
            app.close_segment_speech(sid, rid, generation, text(data, "reason", 1, 32)?)
                .await
        }
        ("POST", [sid, "cancel"]) => {
            let _guard = app.control.lock().await;
            app.active(sid)?;
            app.cancel().await?;
            app.audio.discard_recording();
            Ok(json!({"ok":true}))
        }
        ("POST", [sid, "finish"]) => {
            app.ptz.stop();
            let _camera_guard = app.camera_control.lock().await;
            app.ptz.stop_and_wait().await;
            let _guard = app.control.lock().await;
            let (ns, session) = app.active(sid)?;
            if s(&session, "status") != "finished" {
                app.cancel().await?;
            }
            app.audio.discard_recording();
            let result = app.stores.lock().unwrap()[&ns].consolidate_and_finish(sid)?;
            app.notify("memory.updated");
            Ok(result)
        }
        ("GET", [sid, "context"]) => {
            let (_, session) = app.active(sid)?;
            Ok(
                json!({"fast_memory":session["state"],"recalled_memories":session["recalled_memories"]}),
            )
        }
        ("POST", [sid, "settings"]) => {
            allowed_keys(
                data,
                &["language", "help_style", "reading_level", "speech_speed"],
            )?;
            ensure!(
                data.as_object().is_some_and(|v| !v.is_empty()),
                "请提供需要修改的设置"
            );
            for (field, valid) in [
                ("language", &["zh", "en", "zh-CN", "en-US"][..]),
                ("help_style", &["one_step", "guided", "direct"][..]),
                ("reading_level", &["plain", "standard", "technical"][..]),
                ("speech_speed", &["slow", "normal", "fast"][..]),
            ] {
                if let Some(value) = data.get(field) {
                    ensure!(
                        value.as_str().is_some_and(|s| valid.contains(&s)),
                        "无效设置: {field}"
                    );
                }
            }
            let _guard = app.control.lock().await;
            let (ns, session) = app.writable(sid)?;
            let lid = s(&session, "learner_id");
            let previous = app.stores.lock().unwrap()[&ns].learner(lid)?;
            let reset_session_help = data.get("help_style").is_some()
                && session["state"]["session_preferences"]
                    .as_object()
                    .is_some_and(|v| !v.is_empty());
            let teaching_changed = reset_session_help
                || ["language", "help_style", "reading_level"]
                    .iter()
                    .any(|field| {
                        data.get(*field)
                            .is_some_and(|value| value != &previous[*field])
                    });
            if teaching_changed {
                app.cancel().await?;
                app.audio.discard_recording();
            } else if data
                .get("speech_speed")
                .is_some_and(|value| value != &previous["speech_speed"])
            {
                app.pause_voice_loop(None, "settings_changed");
                app.stop_playback_locked().await?;
            }
            let stores = app.stores.lock().unwrap();
            let store = &stores[&ns];
            let saved = store.tx(|| {
                store.settings(
                    lid,
                    data["language"]
                        .as_str()
                        .unwrap_or(s(&previous, "language")),
                    data["help_style"]
                        .as_str()
                        .unwrap_or(s(&previous, "help_style")),
                )?;
                store.update_learner_preferences(
                    lid,
                    data["reading_level"].as_str(),
                    data["speech_speed"].as_str(),
                )?;
                if reset_session_help {
                    let mut current_state = store.session(sid)?["state"].clone();
                    current_state["session_preferences"] = json!({});
                    store.checkpoint(sid, &current_state)?;
                }
                store.learner(lid)
            })?;
            app.notify("settings.updated");
            Ok(json!({"ok":true,"settings":saved}))
        }
        _ => bail!("接口不存在"),
    }
}
