//! Desktop HTTP and WebSocket transport, static assets and public router construction.
use super::{Workstation, activity_history, auth::protect, routes::dispatch};
use anyhow::anyhow;
use axum::{
    Router,
    body::Bytes,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        ws::{Message, WebSocketUpgrade},
    },
    http::{Method, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{any, get},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::broadcast;

pub(super) fn api_error(error: anyhow::Error) -> Response {
    if let Some(conflict) = Workstation::learning_recovery_conflict(&error) {
        return (StatusCode::CONFLICT, axum::Json(conflict)).into_response();
    }
    (
        StatusCode::BAD_REQUEST,
        axum::Json(json!({"detail":error.to_string()})),
    )
        .into_response()
}
pub(super) fn success(value: Value) -> Response {
    axum::Json(value).into_response()
}

async fn events(State(app): State<Arc<Workstation>>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| async move {
        let (mut send, mut receive) = socket.split();
        let mut events = app.events.subscribe();
        loop {
            tokio::select! {
                event = events.recv() => match event {
                    Ok(value) => {
                        if send.send(Message::Text(value.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => break,
                },
                message = receive.next() => {
                    if message.is_none() {
                        break;
                    }
                }
            }
        }
    })
}
async fn endpoint(
    State(app): State<Arc<Workstation>>,
    method: Method,
    uri: axum::http::Uri,
    body: Bytes,
) -> Response {
    let path = uri.path();
    if method == Method::GET && (path == "/" || path.starts_with("/assets/")) {
        let relative = if path == "/" {
            "index.html"
        } else {
            path.trim_start_matches('/')
        };
        if relative.contains("..") || relative.contains('\\') {
            return StatusCode::NOT_FOUND.into_response();
        }
        let file = app.root.join("frontend/dist").join(relative);
        return match tokio::fs::read(&file).await {
            Ok(bytes) => {
                let mime = match file.extension().and_then(|v| v.to_str()) {
                    Some("html") => "text/html; charset=utf-8",
                    Some("js") => "text/javascript; charset=utf-8",
                    Some("css") => "text/css; charset=utf-8",
                    Some("wasm") => "application/wasm",
                    Some("svg") => "image/svg+xml",
                    Some("png") => "image/png",
                    Some("glb") => "model/gltf-binary",
                    Some("json") | Some("webmanifest") => "application/json; charset=utf-8",
                    _ => "application/octet-stream",
                };
                ([(header::CONTENT_TYPE, mime)], bytes).into_response()
            }
            Err(_) => StatusCode::NOT_FOUND.into_response(),
        };
    }
    let data = if body.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice::<Value>(&body) {
            Ok(v) => v,
            Err(_) => return api_error(anyhow!("JSON格式不正确")),
        }
    };
    match dispatch(app, &method, path, &data).await {
        Ok(v) => success(v),
        Err(e) => api_error(e),
    }
}

#[derive(serde::Deserialize)]
struct HistoryQuery {
    before: Option<i64>,
    limit: Option<usize>,
}

async fn conversation_history(
    State(app): State<Arc<Workstation>>,
    Path((lid, sid)): Path<(String, String)>,
    Query(query): Query<HistoryQuery>,
) -> Response {
    let result = (|| {
        let namespace = app.owner(&lid)?;
        app.stores.lock().unwrap()[&namespace].turn_history_page(
            &lid,
            &sid,
            query.before,
            query.limit.unwrap_or(50),
        )
    })();
    match result {
        Ok(page) => success(page),
        Err(error) => api_error(error),
    }
}

pub fn router(app: Arc<Workstation>) -> Router {
    Router::new()
        .route("/api/events", get(events))
        .route("/api/video/stream", get(crate::video_stream::upgrade))
        .route(
            "/api/learners/{lid}/sessions",
            get(activity_history::catalog),
        )
        .route(
            "/api/learners/{lid}/sessions/{sid}/history",
            get(conversation_history),
        )
        .route(
            "/api/learners/{lid}/sessions/{sid}/comparison-history",
            get(activity_history::comparison_history),
        )
        .route(
            "/api/omni/infer",
            any(endpoint).layer(DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route("/", any(endpoint))
        .route("/{*path}", any(endpoint))
        .layer(DefaultBodyLimit::max(24000))
        .layer(middleware::from_fn_with_state(app.clone(), protect))
        .with_state(app)
}
