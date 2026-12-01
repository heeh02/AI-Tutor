use ai_tutor::server::{Workstation, router};
use anyhow::Result;
use axum::body::{Body, to_bytes};
use serde_json::Value;
use std::sync::Arc;
use tower::ServiceExt;

pub async fn post_json(app: &Arc<Workstation>, path: &str, data: &Value) -> Result<Value> {
    let response = router(app.clone())
        .oneshot(
            http::Request::post(path)
                .header("host", "127.0.0.1:48001")
                .header("cookie", format!("ai_tutor_local={}", app.token))
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(data)?))?,
        )
        .await?;
    let code = response.status();
    let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
    assert!(code.is_success(), "{path} {code} {body}");
    Ok(body)
}
