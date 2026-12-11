//! Desktop state, preferences, local memory service controls and shutdown.
use super::super::{Workstation, allowed_keys, text};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::sync::Arc;

pub(super) async fn dispatch(
    app: Arc<Workstation>,
    method: &str,
    route: &[&str],
    data: &Value,
) -> Result<Value> {
    match (method, route) {
        ("GET", ["state"]) => {
            // Capture adoption changes the session generation and lease together.
            let _control = app.control.lock().await;
            app.state()
        }
        ("GET", ["parent", "digest"]) => {
            let _control = app.control.lock().await;
            app.parent_digest()
        }
        ("GET", ["ui", "preferences"]) => app.ui_preferences.lock().unwrap().get(),
        ("POST", ["ui", "preferences"]) => {
            allowed_keys(data, &["ui_language"])?;
            let value = app.ui_preferences.lock().unwrap().set_language(text(
                data,
                "ui_language",
                2,
                2,
            )?)?;
            app.notify("ui.settings");
            Ok(value)
        }
        ("POST", ["local-memory", "retry"]) => {
            allowed_keys(data, &[])?;
            app.retry_local_memory().await
        }
        ("POST", ["local-memory", "stop"]) => {
            allowed_keys(data, &[])?;
            app.stop_local_memory().await
        }
        ("POST", ["shutdown"]) => {
            app.begin_shutdown().await;
            app.shutdown.notify_one();
            Ok(json!({"ok":true}))
        }
        _ => bail!("接口不存在"),
    }
}
