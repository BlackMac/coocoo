//! HTTP routes: `/ws`, `/api/health`, `/api/picture` (`pictures`), the OpenAI-compatible agent API (`openai`), static UI.

use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::{ConnectInfo, Query, State, WebSocketUpgrade};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use coocoo_proto::ApiError;
use serde::Deserialize;
use serde_json::json;

use crate::app::{App, VERSION};

pub(crate) fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/ws", get(ws))
        .route("/api/health", get(health))
        .route("/api/picture", get(crate::pictures::serve))
        .merge(crate::openai::routes())
        .fallback(crate::ui::serve)
        .layer(axum::middleware::from_fn_with_state(app.clone(), stale_address))
        .with_state(app)
}

/// Keep-alive connections over an address the daemon no longer listens on (network access was
/// switched off) get no more answers; the response closes them.
async fn stale_address(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<crate::network::ConnAddr>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if crate::network::covers(app.listen.current(), addr.local) {
        return next.run(request).await;
    }
    let body = Json(ApiError::unavailable("this daemon no longer accepts connections on this address"));
    (StatusCode::SERVICE_UNAVAILABLE, [(header::CONNECTION, "close")], body).into_response()
}

#[derive(Deserialize)]
struct WsQuery {
    #[serde(default)]
    token: String,
    #[serde(default)]
    scope: Option<String>,
}

async fn ws(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<crate::network::ConnAddr>,
    Query(q): Query<WsQuery>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    if !constant_time_eq(q.token.as_bytes(), app.token.as_bytes()) {
        return (StatusCode::UNAUTHORIZED, Json(ApiError::unauthorized())).into_response();
    }
    if app.is_shutting_down() {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(ApiError::unavailable("daemon is shutting down"))).into_response();
    }
    let upgrade = match upgrade {
        Ok(upgrade) => upgrade,
        Err(rejection) => return rejection.into_response(),
    };
    let scope_local = q.scope.as_deref() == Some("local");
    upgrade.on_upgrade(move |socket| crate::conn::run(app, socket, scope_local, addr))
}

/// Unauthenticated liveness probe; CORS-open so UIs on other origins (desktop webview, dev
/// server) can tell "daemon down" from "bad token". Reveals no secrets.
async fn health(State(app): State<Arc<App>>) -> Response {
    let name = app.config.lock().name.clone();
    let body = Json(json!({ "ok": true, "hostId": app.host_id, "name": name, "version": VERSION }));
    ([(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::CACHE_CONTROL, "no-store")], body).into_response()
}

/// Compare secrets without an early exit on the first differing byte.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_compare() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
