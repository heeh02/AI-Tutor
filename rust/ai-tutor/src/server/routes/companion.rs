//! Companion read models, renderer registration, execution and scene requests.
use super::super::Workstation;
use anyhow::{Result, bail};
use serde_json::Value;
use std::sync::Arc;

pub(super) async fn dispatch(
    app: Arc<Workstation>,
    method: &str,
    route: &[&str],
    data: &Value,
) -> Result<Value> {
    match (method, route) {
        ("POST", ["motion", "plan"]) => {
            app.plan_companion_motion_with_execution(&app.motion_execution, data)
                .await
        }
        ("POST", ["renderer", "register"]) => {
            app.register_companion_renderer_with_scene(
                &app.motion_execution,
                &app.motion_scenes,
                data,
            )
            .await
        }
        ("POST", ["renderer", "observe"]) => {
            app.observe_companion_renderer_with_scene(
                &app.motion_execution,
                &app.motion_scenes,
                data,
            )
            .await
        }
        ("POST", ["motion", "claim"]) => {
            app.claim_companion_motion_with_scene(&app.motion_execution, &app.motion_scenes, data)
                .await
        }
        ("POST", ["motion", "receipt"]) => {
            app.receipt_companion_motion_with_scenes_and_sequences(
                &app.motion_execution,
                &app.motion_sequences,
                &app.motion_scenes,
                data,
            )
            .await
        }
        ("POST", ["motion", "execution", "cancel"]) => {
            app.cancel_companion_execution_with_scene(
                &app.motion_execution,
                &app.motion_scenes,
                data,
            )
            .await
        }
        ("POST", ["motion", "execution", "status"]) => {
            app.companion_execution_status_with_scene(
                &app.motion_execution,
                &app.motion_scenes,
                data,
            )
            .await
        }
        ("POST", ["motion", "sequence", "plan"]) => {
            app.plan_companion_sequence(&app.motion_execution, &app.motion_sequences, data)
                .await
        }
        ("POST", ["motion", "sequence", "claim"]) => {
            app.claim_companion_sequence_with_scene(
                &app.motion_execution,
                &app.motion_sequences,
                &app.motion_scenes,
                data,
            )
            .await
        }
        ("POST", ["motion", "sequence", "status"]) => {
            app.status_companion_sequence(&app.motion_execution, &app.motion_sequences, data)
                .await
        }
        ("POST", ["motion", "sequence", "cancel"]) => {
            app.cancel_companion_sequence(&app.motion_execution, &app.motion_sequences, data)
                .await
        }
        ("POST", ["scene", "bind"]) => {
            app.dispatch_companion_scene(&app.motion_execution, &app.motion_scenes, "bind", data)
                .await
        }
        ("POST", ["scene", "observe"]) => {
            app.dispatch_companion_scene(&app.motion_execution, &app.motion_scenes, "observe", data)
                .await
        }
        ("POST", ["scene", "decision"]) => app.decide_teaching_scene(data).await,
        ("POST", ["scene", "create"]) => {
            if data.get("activity_intent").is_some() {
                app.dispatch_companion_activity_scene_create(
                    &app.motion_execution,
                    &app.motion_scenes,
                    data,
                    true,
                )
                .await
            } else {
                app.dispatch_companion_scene(
                    &app.motion_execution,
                    &app.motion_scenes,
                    "create",
                    data,
                )
                .await
            }
        }
        ("POST", ["scene", "claim"]) => {
            app.dispatch_companion_scene(&app.motion_execution, &app.motion_scenes, "claim", data)
                .await
        }
        ("POST", ["scene", "status"]) => {
            app.dispatch_companion_scene(&app.motion_execution, &app.motion_scenes, "status", data)
                .await
        }
        ("POST", ["scene", "cancel"]) => {
            app.dispatch_companion_scene(&app.motion_execution, &app.motion_scenes, "cancel", data)
                .await
        }
        ("POST", ["scene", "finish"]) => {
            app.dispatch_companion_scene(&app.motion_execution, &app.motion_scenes, "finish", data)
                .await
        }
        ("POST", ["scene", "recover"]) => {
            app.dispatch_companion_scene(&app.motion_execution, &app.motion_scenes, "recover", data)
                .await
        }
        ("POST", ["motion", "cancel"]) => app.cancel_companion_motion(data).await,
        ("GET", ["capabilities"]) => {
            let _guard = app.control.lock().await;
            let state = app.state()?;
            Ok(state["companion"]["capabilities"].clone())
        }
        ("GET", ["world"]) => {
            let _guard = app.control.lock().await;
            let state = app.state()?;
            Ok(state["companion"]["world"].clone())
        }
        _ => bail!("接口不存在"),
    }
}
