//! Authentication, loopback origin checks and response headers for the desktop HTTP adapter.
use super::{Workstation, http::success};
use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, Request, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::json;
use std::sync::Arc;

pub(super) fn same_origin(headers: &HeaderMap) -> bool {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let valid = host
        .strip_prefix("127.0.0.1:")
        .or_else(|| host.strip_prefix("localhost:"))
        .and_then(|p| p.parse::<u16>().ok())
        .is_some();
    valid
        && headers
            .get(header::ORIGIN)
            .is_none_or(|o| o.to_str().ok() == Some(&format!("http://{host}")))
        && headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) != Some("cross-site")
}
pub(super) fn authenticated(headers: &HeaderMap, token: &str) -> bool {
    let cookie = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    cookie.split(';').any(|c| {
        c.trim()
            .strip_prefix("ai_tutor_local=")
            .is_some_and(|v| constant_equal(v, token))
    })
}
fn constant_equal(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.bytes()
        .zip(b.bytes())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}
pub(super) async fn protect(
    State(app): State<Arc<Workstation>>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if !same_origin(request.headers()) {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(json!({"detail":"仅允许本机工作台访问"})),
        )
            .into_response();
    }
    if request.uri().path() == "/" {
        if let Some(query) = request.uri().query() {
            if let Some(token) = query.strip_prefix("token=") {
                if constant_equal(token, &app.token) {
                    return Response::builder()
                        .status(303)
                        .header(header::LOCATION, "/")
                        .header(
                            header::SET_COOKIE,
                            format!(
                                "ai_tutor_local={}; HttpOnly; SameSite=Strict; Path=/",
                                app.token
                            ),
                        )
                        .header(header::CACHE_CONTROL, "no-store")
                        .header("Referrer-Policy", "no-referrer")
                        .body(Body::empty())
                        .unwrap();
                }
                return (StatusCode::UNAUTHORIZED, "启动凭证无效").into_response();
            }
        }
    }
    if request.uri().path() == "/api/health" {
        return success(
            json!({"status":"ok","application":"ai-tutor-local","implementation":"Rust"}),
        );
    }
    if !authenticated(request.headers(), &app.token) {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({"detail":"请使用 Start AI Tutor 启动器打开工作台"})),
        )
            .into_response();
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (key, value) in [
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("x-frame-options", "DENY"),
        (
            "content-security-policy",
            "default-src 'self'; img-src 'self' data: blob:; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; connect-src 'self'; media-src 'self' blob:; frame-ancestors 'none'",
        ),
    ] {
        headers.insert(
            axum::http::HeaderName::from_static(key),
            axum::http::HeaderValue::from_static(value),
        );
    }
    response
}
