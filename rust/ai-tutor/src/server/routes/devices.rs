//! Desktop camera, tracking, audio and PTZ operations.
use super::super::{Workstation, allowed_keys, text};
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;

pub(super) async fn dispatch(
    app: Arc<Workstation>,
    method: &str,
    route: &[&str],
    data: &Value,
) -> Result<Value> {
    match (method, route) {
        ("GET", ["camera", "pose"]) => Ok(app.camera.status()["pose"].clone()),
        ("GET", ["camera", "native-pose"]) => app
            .camera
            .next_native_pose()
            .await
            .map_err(anyhow::Error::msg),
        ("GET", ["devices", "cameras"]) => {
            let camera = app.camera.clone();
            Ok(json!(
                tokio::task::spawn_blocking(move || camera.discover())
                    .await?
                    .map_err(anyhow::Error::msg)?
            ))
        }
        ("POST", ["camera", "open"]) => {
            allowed_keys(data, &["device_id"])?;
            app.ptz.stop();
            let _guard = app.camera_control.lock().await;
            ensure!(!app.shutting_down.load(Ordering::SeqCst), "应用正在关闭");
            app.ptz.stop_and_wait().await;
            let camera = app.camera.clone();
            let id = data["device_id"].as_str().map(str::to_owned);
            tokio::task::spawn_blocking(move || camera.open(id))
                .await?
                .map_err(anyhow::Error::msg)
        }
        ("POST", ["camera", "close"]) => {
            app.ptz.stop();
            let _guard = app.camera_control.lock().await;
            app.ptz.stop_and_wait().await;
            Ok(app.camera.close())
        }
        ("GET", ["video", "frame"]) => Ok(app.camera.frame()),
        ("GET", ["camera", "frame-meta"]) => Ok(app.camera.preview_snapshot().0),
        ("POST", ["tracking", "select"]) => {
            allowed_keys(data, &["track_key"])?;
            let key = text(data, "track_key", 1, 150)?;
            app.ptz.stop();
            let _guard = app.camera_control.lock().await;
            ensure!(!app.shutting_down.load(Ordering::SeqCst), "应用正在关闭");
            app.ptz.stop_and_wait().await;
            app.camera.select(key).map_err(anyhow::Error::msg)
        }
        ("POST", ["tracking", "clear"]) => {
            app.ptz.stop();
            let _guard = app.camera_control.lock().await;
            app.ptz.stop_and_wait().await;
            Ok(app.camera.clear())
        }
        ("GET", ["audio", "devices"]) => {
            let audio = app.audio.clone();
            tokio::task::spawn_blocking(move || audio.devices())
                .await
                .map_err(|_| anyhow!("麦克风设备列表工作线程异常"))?
        }
        ("GET", ["audio", "status"]) => Ok(app.audio.status()),
        ("POST", ["audio", "local-speech", "retry"]) => {
            allowed_keys(data, &[])?;
            app.retry_local_speech().await
        }
        ("POST", ["audio", "local-speech", "stop"]) => {
            allowed_keys(data, &[])?;
            app.pause_voice_loop(None, "speech_service_stopped");
            app.stop_local_speech().await
        }
        ("POST", ["audio", "local-asr", "retry"]) => {
            allowed_keys(data, &[])?;
            app.retry_local_asr().await
        }
        ("POST", ["audio", "final-asr", "retry"]) => {
            allowed_keys(data, &[])?;
            app.retry_final_asr().await
        }
        ("POST", ["audio", "final-asr", "stop"]) => {
            allowed_keys(data, &[])?;
            app.stop_final_asr().await
        }
        ("POST", ["audio", "local-asr", "stop"]) => {
            allowed_keys(data, &[])?;
            app.pause_voice_loop(None, "asr_service_stopped");
            app.stop_local_asr().await
        }
        ("POST", ["audio", "record", "start"]) => app.start_bound_recording(data).await,
        ("POST", ["audio", "record", "discard"]) => app.discard_bound_recording(data).await,
        ("POST", ["audio", "record", "stop"]) => app.stop_bound_recording(data).await,
        ("POST", ["audio", "playback", "stop"]) => {
            app.pause_voice_loop(None, "manual_stop");
            app.stop_playback().await?;
            Ok(json!({"ok":true}))
        }
        ("POST", ["audio", "playback"]) => {
            allowed_keys(data, &["session_id", "turn_id"])?;
            app.playback(
                text(data, "session_id", 1, 80)?,
                text(data, "turn_id", 1, 80)?,
            )
            .await
        }
        ("POST", ["ptz", "stop"]) => {
            app.ptz.stop();
            let _guard = app.camera_control.lock().await;
            Ok(app.ptz.stop_and_wait().await)
        }
        ("POST", ["ptz", "enable"]) => {
            allowed_keys(
                data,
                &[
                    "mode",
                    "camera_session_id",
                    "track_key",
                    "target_generation",
                ],
            )?;
            ensure!(
                data["mode"].as_str().unwrap_or("external_yolo") == "external_yolo",
                "仅支持已标定的外部人脸跟随模式"
            );
            ensure!(!app.shutting_down.load(Ordering::SeqCst), "应用正在关闭");
            let epoch = text(data, "camera_session_id", 1, 80)?;
            let track = text(data, "track_key", 1, 150)?;
            let target_generation = data["target_generation"]
                .as_u64()
                .ok_or_else(|| anyhow!("缺少明确目标代次"))?;
            let intent = app.ptz.intent_generation();
            let _guard = app.camera_control.lock().await;
            ensure!(
                !app.shutting_down.load(Ordering::SeqCst) && intent == app.ptz.intent_generation(),
                "启用请求已经过期，请重新选择并启用"
            );
            let camera = app.camera.status();
            ensure!(
                camera["camera_session_id"] == epoch
                    && camera["selected_track_key"] == track
                    && camera["target_generation"] == target_generation,
                "视觉目标已变化，请重新启用"
            );
            app.ptz
                .enable_external_for_intent(intent)
                .await
                .map_err(anyhow::Error::msg)
        }
        _ => bail!("接口不存在"),
    }
}
