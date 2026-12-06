use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::mcp_stdio::BridgeHub;
use crate::prompt_compiler::compile_web_prompt;
use crate::tunnel::TunnelState;
use crate::ui::DASHBOARD_HTML;

#[derive(Clone)]
pub struct AppState {
    pub hub: Arc<BridgeHub>,
    pub sessions: Arc<RwLock<HashMap<String, Instant>>>,
    pub tunnel: Arc<RwLock<TunnelState>>,
    pub mcp_endpoint: String,
    pub bearer_token: Option<String>,
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/ui", get(dashboard))
        .route("/", get(dashboard))
        .route("/prompt", get(get_prompt))
        .route("/api/status", get(api_status))
        .route("/api/reload", post(api_reload))
        .route(
            "/mcp",
            post(mcp_post)
                .get(mcp_get_sse)
                .delete(mcp_delete)
                .options(mcp_options),
        )
        .with_state(state)
}

fn cors_headers(state: &AppState, req_headers: &HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::new();
    if let Some(origin) = req_headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        if state.hub.config.origin_allowed(origin) {
            if let Ok(val) = HeaderValue::from_str(origin) {
                out.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, val);
                out.insert(header::VARY, HeaderValue::from_static("Origin"));
            }
            out.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET, POST, DELETE, OPTIONS"),
            );
            out.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static(
                    "Content-Type, Accept, Authorization, Mcp-Session-Id, MCP-Protocol-Version",
                ),
            );
            out.insert(
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                HeaderValue::from_static("Mcp-Session-Id, MCP-Protocol-Version"),
            );
        }
    }
    out
}

fn check_auth(state: &AppState, req_headers: &HeaderMap) -> bool {
    let Some(expected) = state.bearer_token.as_deref() else {
        return true;
    };
    if expected.is_empty() {
        return true;
    }
    let Some(auth) = req_headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    auth.strip_prefix("Bearer ")
        .map(|tok| tok.trim() == expected)
        .unwrap_or(false)
}

async fn healthz(State(state): State<AppState>, headers: HeaderMap) -> Response {
    (StatusCode::OK, cors_headers(&state, &headers), "ok").into_response()
}

async fn dashboard() -> Html<&'static str> {
    Html(DASHBOARD_HTML)
}

async fn get_prompt(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let tools = state.hub.list_tools().await;
    let prompt = compile_web_prompt(&tools);
    let mut h = cors_headers(&state, &headers);
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    (StatusCode::OK, h, prompt).into_response()
}

async fn api_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let tools = state.hub.list_tools().await;
    let servers = state.hub.server_statuses().await;
    let metrics = state.hub.recent_metrics().await;
    let tunnel = state.tunnel.read().await.clone();
    let active_sessions = state.sessions.read().await.len();

    let body = json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "mcpEndpoint": state.mcp_endpoint,
        "toolCount": tools.len(),
        "activeSessions": active_sessions,
        "totalCalls": state.hub.total_calls(),
        "servers": servers,
        "recentCalls": metrics,
        "tunnel": {
            "enabled": tunnel.enabled,
            "connected": tunnel.connected,
            "publicMcpUrl": tunnel.public_mcp_url,
            "lastError": tunnel.last_error,
        }
    });
    (StatusCode::OK, cors_headers(&state, &headers), Json(body)).into_response()
}

async fn api_reload(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let res = state.hub.refresh_all_tools().await;
    let body = match res {
        Ok(()) => json!({ "ok": true, "toolCount": state.hub.list_tools().await.len() }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    };
    (StatusCode::OK, cors_headers(&state, &headers), Json(body)).into_response()
}

async fn mcp_options(State(state): State<AppState>, headers: HeaderMap) -> Response {
    (StatusCode::NO_CONTENT, cors_headers(&state, &headers)).into_response()
}

async fn mcp_get_sse(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !check_auth(&state, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            cors_headers(&state, &headers),
            Json(json!({"error": "unauthorized"})),
        )
            .into_response();
    }
    let cors = cors_headers(&state, &headers);
    let stream = stream::pending::<Result<Event, Infallible>>();
    let sse = Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    );
    (cors, sse).into_response()
}

async fn mcp_delete(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !check_auth(&state, &headers) {
        return (StatusCode::UNAUTHORIZED, cors_headers(&state, &headers)).into_response();
    }
    if let Some(sid) = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
    {
        state.sessions.write().await.remove(sid);
    }
    (StatusCode::NO_CONTENT, cors_headers(&state, &headers)).into_response()
}

async fn mcp_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    method_http: Method,
    body: String,
) -> Response {
    let _ = method_http;
    let mut out_headers = cors_headers(&state, &headers);

    if !check_auth(&state, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            out_headers,
            Json(json!({
                "jsonrpc": "2.0",
                "error": { "code": -32001, "message": "Unauthorized: missing or invalid Bearer token" },
                "id": null
            })),
        )
            .into_response();
    }

    let req: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                out_headers,
                Json(json!({
                    "jsonrpc": "2.0",
                    "error": { "code": -32700, "message": format!("Parse error: {e}") },
                    "id": null
                })),
            )
                .into_response();
        }
    };

    // Prune stale sessions (> 2h idle) occasionally
    {
        let mut sess = state.sessions.write().await;
        if sess.len() > 64 {
            let cutoff = Instant::now() - Duration::from_secs(7200);
            sess.retain(|_, ts| *ts > cutoff);
        }
    }

    let req_method = req["method"].as_str().unwrap_or("");
    let id = req.get("id").cloned();

    // Notifications (no id) return 202 Accepted cleanly
    if id.is_none() || req_method.starts_with("notifications/") {
        if let Some(sid) = headers.get("mcp-session-id").and_then(|v| v.to_str().ok()) {
            state
                .sessions
                .write()
                .await
                .insert(sid.to_string(), Instant::now());
        }
        return (StatusCode::ACCEPTED, out_headers).into_response();
    }

    let id_val = id.unwrap_or(Value::Null);

    let response_json = match req_method {
        "initialize" => {
            let sid = headers
                .get("mcp-session-id")
                .and_then(|v| v.to_str().ok())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            state
                .sessions
                .write()
                .await
                .insert(sid.clone(), Instant::now());
            if let Ok(hv) = HeaderValue::from_str(&sid) {
                out_headers.insert("mcp-session-id", hv);
            }
            let client_ver = req["params"]["protocolVersion"]
                .as_str()
                .unwrap_or("2025-03-26");
            json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "result": {
                    "protocolVersion": client_ver,
                    "capabilities": {
                        "tools": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "mcp-web-bridge",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            })
        }
        "ping" => json!({
            "jsonrpc": "2.0",
            "id": id_val,
            "result": {}
        }),
        "tools/list" => {
            touch_session(&state, &headers, &mut out_headers).await;
            let tools = state.hub.list_tools().await;
            json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "result": { "tools": tools }
            })
        }
        "tools/call" => {
            touch_session(&state, &headers, &mut out_headers).await;
            let tool_name = req["params"]["name"].as_str().unwrap_or("");
            let args = req["params"]
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if tool_name.is_empty() {
                json!({
                    "jsonrpc": "2.0",
                    "id": id_val,
                    "error": { "code": -32602, "message": "tools/call requires params.name" }
                })
            } else {
                match state.hub.call_tool(tool_name, args).await {
                    Ok(mut child_resp) => {
                        child_resp["id"] = id_val;
                        child_resp
                    }
                    Err(e) => json!({
                        "jsonrpc": "2.0",
                        "id": id_val,
                        "result": {
                            "content": [{ "type": "text", "text": format!("Bridge error: {e}") }],
                            "isError": true
                        }
                    }),
                }
            }
        }
        "resources/list" => {
            touch_session(&state, &headers, &mut out_headers).await;
            json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "result": { "resources": [] }
            })
        }
        "prompts/list" => {
            touch_session(&state, &headers, &mut out_headers).await;
            json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "result": { "prompts": [] }
            })
        }
        other => json!({
            "jsonrpc": "2.0",
            "id": id_val,
            "error": { "code": -32601, "message": format!("Method not found: {other}") }
        }),
    };

    (StatusCode::OK, out_headers, Json(response_json)).into_response()
}

async fn touch_session(state: &AppState, req_headers: &HeaderMap, out_headers: &mut HeaderMap) {
    let sid = req_headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(sid) = sid {
        state
            .sessions
            .write()
            .await
            .insert(sid.clone(), Instant::now());
        if let Ok(hv) = HeaderValue::from_str(&sid) {
            out_headers.insert("mcp-session-id", hv);
        }
    }
}
