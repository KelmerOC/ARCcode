//! Localhost-only multi-protocol proxy (`axum 0.8.9` on `127.0.0.1`) for external CLIs (`ADR-007`).
//!
//! Exposes `/v1/chat/completions`, `/v1/responses`, and `/v1/messages` with an ephemeral
//! session bearer token so real upstream API keys stay strictly inside the host process.

use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use arccode_core::cir::{CirSession, ContentBlock, Role, SessionProfile};
use arccode_core::commands::WorkMode;
use arccode_core::guard::TurnRequirements;
use arccode_core::router::{ComboConfig, ComboRouter};
use arccode_storage::secrets::SecretStore;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch};

use crate::executor::{ExecutionContext, execute_combo_turn};
use crate::providers::LlmTransport;
use crate::secret_redactor::SecretRedactor;
use crate::tokens::TokenEstimator;

#[derive(Clone)]
struct ProxyState {
    session_token: String,
    transport: Arc<dyn LlmTransport>,
    secrets: Arc<dyn SecretStore>,
    combo: Arc<RwLock<ComboConfig>>,
    redactor: SecretRedactor,
    cancel_rx: watch::Receiver<bool>,
}

/// Running localhost `axum` proxy handle with ephemeral auth token and graceful shutdown.
pub struct LocalProxyServer {
    pub addr: SocketAddr,
    pub base_url: String,
    pub session_token: String,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl LocalProxyServer {
    /// Binds exclusively to `127.0.0.1:0` and serves all 3 multi-protocol LLM endpoints.
    pub async fn start(
        transport: Arc<dyn LlmTransport>,
        secrets: Arc<dyn SecretStore>,
        combo: Arc<RwLock<ComboConfig>>,
        redactor: SecretRedactor,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<Self, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let session_token = format!("arccode-proxy-{}-{nanos:x}", std::process::id());

        let state = ProxyState {
            session_token: session_token.clone(),
            transport,
            secrets,
            combo,
            redactor,
            cancel_rx,
        };

        let app = Router::new()
            .route("/v1/chat/completions", post(handle_chat_completions))
            .route("/v1/responses", post(handle_responses))
            .route("/v1/messages", post(handle_anthropic_messages))
            .with_state(state);

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("Failed to bind localhost proxy: {e}"))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("Failed to read proxy local_addr: {e}"))?;
        let base_url = format!("http://{addr}");

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
        });

        Ok(Self {
            addr,
            base_url,
            session_token,
            shutdown_tx: Some(shutdown_tx),
        })
    }

    /// Gracefully stops the localhost proxy server (e.g. during Emergency Stop).
    pub fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for LocalProxyServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn check_proxy_auth(headers: &HeaderMap, expected_token: &str) -> bool {
    if let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok())
        && let Some(bearer) = auth.strip_prefix("Bearer ")
        && bearer.trim() == expected_token
    {
        return true;
    }
    if let Some(x_api) = headers.get("x-api-key").and_then(|v| v.to_str().ok())
        && x_api.trim() == expected_token
    {
        return true;
    }
    false
}

fn extract_sticky_session_id(headers: &HeaderMap, body: &serde_json::Value) -> String {
    if let Some(hdr) = headers
        .get("x-arccode-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return hdr.to_string();
    }
    if let Some(meta_id) = body
        .get("metadata")
        .and_then(|m| m.get("session_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return meta_id.to_string();
    }
    String::from("proxy-sticky-default")
}

fn extract_prompt_text_openai(body: &serde_json::Value) -> String {
    if let Some(messages) = body.get("messages").and_then(|v| v.as_array()) {
        let mut parts = Vec::new();
        for msg in messages {
            if let Some(txt) = msg.get("content").and_then(|c| c.as_str()) {
                parts.push(txt.to_string());
            }
        }
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    if let Some(input) = body.get("input").and_then(|v| v.as_str()) {
        return input.to_string();
    }
    String::from("hello")
}

fn extract_prompt_text_anthropic(body: &serde_json::Value) -> String {
    if let Some(messages) = body.get("messages").and_then(|v| v.as_array()) {
        let mut parts = Vec::new();
        for msg in messages {
            if let Some(txt) = msg.get("content").and_then(|c| c.as_str()) {
                parts.push(txt.to_string());
            } else if let Some(blocks) = msg.get("content").and_then(|c| c.as_array()) {
                for block in blocks {
                    if let Some(txt) = block.get("text").and_then(|t| t.as_str()) {
                        parts.push(txt.to_string());
                    }
                }
            }
        }
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    String::from("hello")
}

async fn run_proxy_turn(
    state: &ProxyState,
    session_id: String,
    prompt_text: String,
) -> Result<(String, String, usize), (StatusCode, String)> {
    let combo = state
        .combo
        .read()
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                String::from("combo lock poisoned"),
            )
        })?
        .clone();

    let first_cand = combo.candidates.first();
    let profile = SessionProfile {
        provider_id: first_cand
            .map(|c| c.key.provider_id.clone())
            .unwrap_or_else(|| String::from("proxy")),
        model_id: first_cand
            .map(|c| c.key.model_id.clone())
            .unwrap_or_else(|| String::from("auto")),
        account_id: String::from("default"),
        work_mode: WorkMode::Build,
        reasoning_effort: None,
    };

    let mut session = CirSession::new(session_id, profile);
    session.push_message(
        Role::User,
        vec![ContentBlock::Text { text: prompt_text }],
        0,
        false,
    );

    let mut router = ComboRouter::new();
    let mut estimator = TokenEstimator::new();
    let req = TurnRequirements {
        estimated_prompt_tokens: session.total_estimated_tokens(),
        needs_tools: false,
        needs_json_schema: false,
        needs_vision: false,
    };
    let mut cancel_rx = state.cancel_rx.clone();

    let outcome = execute_combo_turn(ExecutionContext {
        transport: &state.transport,
        router: &mut router,
        combo: &combo,
        session: &mut session,
        estimator: &mut estimator,
        secrets: state.secrets.as_ref(),
        paid_records: None,
        degraded_records: None,
        ollama_base_url: None,
        redactor: &state.redactor,
        thread_id: "proxy",
        requirements: &req,
        tools: &[],
        event_tx: None,
        cancel_rx: &mut cancel_rx,
    })
    .await
    .map_err(|err| (StatusCode::BAD_GATEWAY, err.to_user_message()))?;

    Ok((outcome.model_id, outcome.final_text, outcome.total_tokens))
}

fn sse_response_with_keepalive(payload_lines: Vec<String>) -> Response {
    let mut body = String::from(": keepalive\n\n");
    for line in payload_lines {
        body.push_str(&line);
        body.push('\n');
    }
    (
        StatusCode::OK,
        [("content-type", "text/event-stream; charset=utf-8")],
        body,
    )
        .into_response()
}

async fn handle_chat_completions(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Response {
    if !check_proxy_auth(&headers, &state.session_token) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": { "message": "Invalid proxy session token" } })),
        )
            .into_response();
    }

    let session_id = extract_sticky_session_id(&headers, &body);
    let prompt = extract_prompt_text_openai(&body);
    let stream = body
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    match run_proxy_turn(&state, session_id, prompt).await {
        Ok((model_id, text, total_tokens)) => {
            if stream {
                let chunk = serde_json::json!({
                    "id": "chatcmpl-arccode",
                    "object": "chat.completion.chunk",
                    "model": model_id,
                    "choices": [{ "index": 0, "delta": { "content": text }, "finish_reason": "stop" }]
                });
                sse_response_with_keepalive(vec![
                    format!("data: {chunk}\n"),
                    String::from("data: [DONE]\n"),
                ])
            } else {
                (
                    StatusCode::OK,
                    Json(serde_json::json!({
                        "id": "chatcmpl-arccode",
                        "object": "chat.completion",
                        "model": model_id,
                        "choices": [{
                            "index": 0,
                            "message": { "role": "assistant", "content": text },
                            "finish_reason": "stop"
                        }],
                        "usage": { "total_tokens": total_tokens }
                    })),
                )
                    .into_response()
            }
        }
        Err((status, msg)) => (
            status,
            Json(serde_json::json!({ "error": { "message": msg } })),
        )
            .into_response(),
    }
}

async fn handle_responses(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Response {
    if !check_proxy_auth(&headers, &state.session_token) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": { "message": "Invalid proxy session token" } })),
        )
            .into_response();
    }

    let session_id = extract_sticky_session_id(&headers, &body);
    let prompt = extract_prompt_text_openai(&body);
    let stream = body
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    match run_proxy_turn(&state, session_id, prompt).await {
        Ok((model_id, text, total_tokens)) => {
            if stream {
                let ev = serde_json::json!({
                    "type": "response.output_text.delta",
                    "delta": text
                });
                sse_response_with_keepalive(vec![
                    format!("event: response.output_text.delta\ndata: {ev}\n"),
                    String::from("event: response.completed\ndata: {}\n"),
                ])
            } else {
                (
                    StatusCode::OK,
                    Json(serde_json::json!({
                        "id": "resp-arccode",
                        "object": "response",
                        "model": model_id,
                        "output": [{
                            "type": "message",
                            "role": "assistant",
                            "content": [{ "type": "output_text", "text": text }]
                        }],
                        "usage": { "total_tokens": total_tokens }
                    })),
                )
                    .into_response()
            }
        }
        Err((status, msg)) => (
            status,
            Json(serde_json::json!({ "error": { "message": msg } })),
        )
            .into_response(),
    }
}

async fn handle_anthropic_messages(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Response {
    if !check_proxy_auth(&headers, &state.session_token) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "type": "error", "error": { "type": "authentication_error", "message": "Invalid proxy session token" } })),
        )
            .into_response();
    }

    let session_id = extract_sticky_session_id(&headers, &body);
    let prompt = extract_prompt_text_anthropic(&body);
    let stream = body
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    match run_proxy_turn(&state, session_id, prompt).await {
        Ok((model_id, text, total_tokens)) => {
            if stream {
                let delta = serde_json::json!({
                    "type": "content_block_delta",
                    "index": 0,
                    "delta": { "type": "text_delta", "text": text }
                });
                sse_response_with_keepalive(vec![
                    format!("event: content_block_delta\ndata: {delta}\n"),
                    String::from("event: message_stop\ndata: {\"type\":\"message_stop\"}\n"),
                ])
            } else {
                (
                    StatusCode::OK,
                    Json(serde_json::json!({
                        "id": "msg-arccode",
                        "type": "message",
                        "role": "assistant",
                        "model": model_id,
                        "content": [{ "type": "text", "text": text }],
                        "usage": { "input_tokens": 0, "output_tokens": total_tokens }
                    })),
                )
                    .into_response()
            }
        }
        Err((status, msg)) => (
            status,
            Json(serde_json::json!({ "type": "error", "error": { "type": "api_error", "message": msg } })),
        )
            .into_response(),
    }
}
