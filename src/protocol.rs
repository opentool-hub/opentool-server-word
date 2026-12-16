use crate::WordTool;
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use opentool_rust::{Tool, ToolError};
use serde_json::{Value, json};
use std::sync::Arc;

struct ServerState {
    tool: WordTool,
    api_keys: Vec<String>,
    version: String,
}
pub fn router(tool: WordTool) -> Router {
    let api_keys = ["OPENTOOL_API_KEYS", "OPENTOOL_API_KEY"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .flat_map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|key| !key.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect();
    router_with_config(tool, env!("CARGO_PKG_VERSION").to_owned(), api_keys)
}

pub fn router_with_config(tool: WordTool, tag: impl Into<String>, api_keys: Vec<String>) -> Router {
    Router::new()
        .route("/opentool/version", get(version))
        .route("/opentool/load", get(load))
        .route("/opentool/call", post(call))
        .with_state(Arc::new(ServerState {
            tool,
            api_keys,
            version: tag.into(),
        }))
}
async fn version(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    if let Some(response) = auth_failure(&headers, &state.api_keys) {
        return response;
    }
    Json(json!({"version":state.version})).into_response()
}
async fn load(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    if let Some(response) = auth_failure(&headers, &state.api_keys) {
        return response;
    }
    Json(opentool_rust::Tool::load(&state.tool).unwrap_or_else(|_| state.tool.description()))
        .into_response()
}
async fn call(State(state): State<Arc<ServerState>>, request: Request) -> impl IntoResponse {
    if let Some(response) = auth_failure(request.headers(), &state.api_keys) {
        return response;
    }
    if !request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|s| s.starts_with("application/json"))
    {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(json!({"error":"Content-Type must be application/json"})),
        )
            .into_response();
    }
    let body = match axum::body::to_bytes(request.into_body(), 1024 * 1024).await {
        Ok(x) => x,
        Err(e) => {
            return rpc_error(
                Value::Null,
                -32700,
                format!("request body error: {e}"),
                StatusCode::BAD_REQUEST,
            );
        }
    };
    let req: Value = match serde_json::from_slice(&body) {
        Ok(x) => x,
        Err(e) => {
            return rpc_error(
                Value::Null,
                -32700,
                format!("invalid JSON: {e}"),
                StatusCode::OK,
            );
        }
    };
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    if req.get("jsonrpc").and_then(Value::as_str) != Some("2.0") || !id.is_string() {
        return rpc_error(
            id,
            -32600,
            "jsonrpc must be 2.0 and id must be a string".into(),
            StatusCode::OK,
        );
    }
    let Some(method) = req.get("method").and_then(Value::as_str) else {
        return rpc_error(id, -32600, "method must be a string".into(), StatusCode::OK);
    };
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
    if !params.is_object() {
        return rpc_error(
            id,
            -32602,
            "params must be an object".into(),
            StatusCode::OK,
        );
    }
    match Tool::call(&state.tool, method, params).await {
        Ok(result) if result.is_object() => {
            Json(json!({"jsonrpc":"2.0","result":result,"error":null,"id":id})).into_response()
        }
        Ok(_) => rpc_error(
            id,
            -32603,
            "internal error: tool result must be an object".into(),
            StatusCode::OK,
        ),
        Err(e) => {
            let (code, message) = adapt_sdk_error(&e);
            rpc_error(id, code, message, StatusCode::OK)
        }
    }
}

fn auth_failure(headers: &HeaderMap, api_keys: &[String]) -> Option<Response> {
    if api_keys.is_empty() {
        return None;
    }
    let authorization = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    let valid = authorization
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|token| !token.is_empty() && api_keys.iter().any(|key| key == token));
    (!valid).then(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"valid Bearer API key required"})),
        )
            .into_response()
    })
}

fn rpc_error(
    id: Value,
    code: i32,
    message: String,
    status: StatusCode,
) -> axum::response::Response {
    (
        status,
        Json(json!({"jsonrpc":"2.0","result":{},"error":{"code":code,"message":message},"id":id})),
    )
        .into_response()
}
fn adapt_sdk_error(error: &ToolError) -> (i32, String) {
    let message = error.to_string();
    if let Some(rest) = message.strip_prefix("tool execution failed: WORDERR|") {
        let mut parts = rest.splitn(3, '|');
        if let (Some(code), Some(name), Some(detail)) = (parts.next(), parts.next(), parts.next())
            && let Ok(code) = code.parse()
        {
            return (code, format!("{name}: {detail}"));
        }
    }
    (error.code().as_i32(), message)
}
