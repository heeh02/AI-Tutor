//! Foreground multimodal requests with an explicitly submitted camera frame.
use super::super::{Workstation, allowed_keys, text};
use crate::store::{s, uid};
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::sync::Arc;

pub(in crate::server) fn attach_omni_frame(
    app: &Workstation,
    request: &mut Value,
) -> Result<Option<Value>> {
    let include = request
        .get("include_current_frame")
        .map(|value| {
            value
                .as_bool()
                .ok_or_else(|| anyhow!("当前画面提交选项无效"))
        })
        .transpose()?
        .unwrap_or(false);
    if !include {
        ensure!(
            request.get("camera_session_id").is_none() && request.get("frame_id").is_none(),
            "未明确提交当前画面时不能附带摄像头标识"
        );
        request
            .as_object_mut()
            .unwrap()
            .remove("include_current_frame");
        return Ok(None);
    }
    let session_id = text(request, "camera_session_id", 1, 128)?.to_owned();
    let frame_id = request["frame_id"]
        .as_u64()
        .ok_or_else(|| anyhow!("摄像头画面编号无效"))?;
    let (url, submitted) = app
        .camera
        .explicit_frame(&session_id, frame_id)
        .map_err(|error| anyhow!(error))?;
    let messages = request["messages"]
        .as_array()
        .ok_or_else(|| anyhow!("多模态请求需要消息"))?;
    ensure!(
        !messages
            .iter()
            .flat_map(|message| message["content"].as_array().into_iter().flatten())
            .any(|part| part["type"] == "image_url"),
        "每次请求只能提交一张明确选择的图片"
    );
    let content = request["messages"]
        .as_array_mut()
        .and_then(|messages| messages.last_mut())
        .filter(|message| message["role"] == "user")
        .and_then(|message| message.get_mut("content"))
        .ok_or_else(|| anyhow!("当前画面只能随最后一条孩子消息提交"))?;
    if let Some(text) = content.as_str() {
        *content = json!([{"type":"text","text":text}]);
    }
    let parts = content
        .as_array_mut()
        .ok_or_else(|| anyhow!("孩子消息格式无效"))?;
    ensure!(parts.len() < 16, "孩子消息内容过多");
    parts.push(json!({"type":"image_url","image_url":{"url":url}}));
    let object = request.as_object_mut().unwrap();
    object.remove("include_current_frame");
    object.remove("camera_session_id");
    object.remove("frame_id");
    Ok(Some(submitted))
}

pub(super) async fn dispatch(
    app: Arc<Workstation>,
    method: &str,
    route: &[&str],
    data: &Value,
) -> Result<Value> {
    match (method, route) {
        ("POST", ["infer"]) => {
            allowed_keys(
                data,
                &[
                    "request_id",
                    "learner_id",
                    "messages",
                    "modalities",
                    "max_tokens",
                    "audio",
                    "include_current_frame",
                    "camera_session_id",
                    "frame_id",
                ],
            )?;
            let mut request = data.clone();
            if s(&request, "request_id").is_empty() {
                request["request_id"] = json!(uid("omni"));
            }
            ensure!(s(&request, "request_id").len() <= 128, "请求编号过长");
            let learner_id = s(&request, "learner_id");
            ensure!(
                !learner_id.is_empty() && learner_id.len() <= 128,
                "多模态请求需要明确的学习者档案"
            );
            {
                let current = app
                    .current
                    .lock()
                    .unwrap()
                    .clone()
                    .ok_or_else(|| anyhow!("请先选择当前学习活动"))?;
                let stores = app.stores.lock().unwrap();
                let session = stores[&current.0].session(&current.1)?;
                ensure!(
                    s(&session, "learner_id") == learner_id,
                    "多模态请求只能使用当前学习者档案"
                );
            }
            let submitted_frame = attach_omni_frame(&app, &mut request)?;
            let id = s(&request, "request_id").to_owned();
            let mut response = app.provider.infer_omni(request).await?;
            response["request_id"] = json!(id);
            if let Some(frame) = submitted_frame {
                response["submitted_frame"] = json!(frame);
            }
            Ok(response)
        }
        ("POST", ["cancel"]) => {
            allowed_keys(data, &["request_id"])?;
            let id = text(data, "request_id", 1, 96)?;
            let cancelled = app.provider.cancel_omni(id);
            Ok(json!({"cancelled":cancelled,"request_id":id}))
        }
        _ => bail!("接口不存在"),
    }
}
