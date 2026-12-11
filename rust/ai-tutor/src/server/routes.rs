//! Dispatch JSON API calls into their owning resource families.
use super::Workstation;
use anyhow::{Result, bail};
use axum::http::Method;
use serde_json::Value;
use std::sync::Arc;

mod companion;
mod devices;
mod learning;
mod omni;
mod profiles;
mod sessions;
mod workstation;

#[cfg(test)]
pub(super) use omni::attach_omni_frame;

pub(super) async fn dispatch(
    app: Arc<Workstation>,
    method: &Method,
    path: &str,
    data: &Value,
) -> Result<Value> {
    let parts: Vec<_> = path.trim_matches('/').split('/').collect();
    let ["api", route @ ..] = parts.as_slice() else {
        bail!("接口不存在");
    };
    let method = method.as_str();
    match route {
        ["activities" | "learning", ..] => learning::dispatch(app, method, route, data).await,
        ["companion", rest @ ..] => companion::dispatch(app, method, rest, data).await,
        ["omni", rest @ ..] => omni::dispatch(app, method, rest, data).await,
        ["sessions", rest @ ..] => sessions::dispatch(app, method, rest, data).await,
        ["learners", rest @ ..] => profiles::dispatch(app, method, rest, data).await,
        [
            "camera" | "video" | "devices" | "tracking" | "audio" | "ptz",
            ..,
        ] => devices::dispatch(app, method, route, data).await,
        ["state" | "parent" | "ui" | "local-memory" | "shutdown", ..] => {
            workstation::dispatch(app, method, route, data).await
        }
        _ => bail!("接口不存在"),
    }
}
