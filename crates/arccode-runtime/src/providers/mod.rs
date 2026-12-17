//! Tier 1 LLM provider adapters and `reqwest 0.13.5` (`rustls`) streaming transport.

pub mod ai_studio;
pub mod cerebras;
pub mod ollama;
pub mod openrouter;

use std::future::Future;
use std::pin::Pin;

use arccode_core::cir::{CirMessage, ContentBlock, Role};
use arccode_core::model_discovery::{
    is_model_retired_or_not_found, is_quota_zero_or_paid_only_error,
};
use arccode_core::router::HttpFailureKind;
use reqwest::header::HeaderMap;
use tokio::sync::mpsc;

use crate::sse_parser::{SseItem, SseParser, inspect_sse_json_error};

/// Supported Tier 1 provider identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    AiStudio,
    OpenRouter,
    Cerebras,
    Ollama,
}

impl ProviderKind {
    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "ai_studio" => Some(Self::AiStudio),
            "openrouter" => Some(Self::OpenRouter),
            "cerebras" => Some(Self::Cerebras),
            "ollama" => Some(Self::Ollama),
            _ => None,
        }
    }
}

/// Outbound provider-agnostic turn request constructed from CIR.
#[derive(Debug, Clone)]
pub struct LlmRequest {
    pub provider_id: String,
    pub model_id: String,
    pub account_id: String,
    pub api_key: Option<String>,
    /// Optional custom endpoint override (e.g. Ollama local/remote URL).
    pub base_url: Option<String>,
    /// Sticky session identifier preserved across failovers (`prompt caching`).
    pub session_id: String,
    pub messages: Vec<CirMessage>,
    pub tools: Vec<serde_json::Value>,
    pub needs_tools: bool,
    pub needs_json_schema: bool,
}

/// Normalized streaming chunk emitted by any provider adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamChunk {
    TextDelta(String),
    ReasoningDelta(String),
    Keepalive,
    ToolCall {
        id: String,
        name: String,
        args_json: String,
    },
    Usage {
        prompt_tokens: usize,
        completion_tokens: usize,
    },
    Done,
}

pub type StreamBoxFuture<'a> = Pin<
    Box<
        dyn Future<
                Output = Result<
                    mpsc::Receiver<Result<StreamChunk, HttpFailureKind>>,
                    HttpFailureKind,
                >,
            > + Send
            + 'a,
    >,
>;

/// Injectable streaming LLM transport (`ReqwestLlmTransport` in prod, mock in tests).
pub trait LlmTransport: Send + Sync {
    fn send_stream<'a>(&'a self, request: &'a LlmRequest) -> StreamBoxFuture<'a>;
}

/// Production `reqwest 0.13.5` (`rustls`, 0 OpenSSL) streaming transport.
#[derive(Debug, Clone)]
pub struct ReqwestLlmTransport {
    client: reqwest::Client,
}

impl Default for ReqwestLlmTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl ReqwestLlmTransport {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { client }
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }
}

impl LlmTransport for ReqwestLlmTransport {
    fn send_stream<'a>(&'a self, request: &'a LlmRequest) -> StreamBoxFuture<'a> {
        Box::pin(async move {
            let kind = ProviderKind::parse(&request.provider_id).ok_or_else(|| {
                HttpFailureKind::BadRequest400 {
                    context_overflow: false,
                    message: format!("Unknown provider_id: {}", request.provider_id),
                }
            })?;

            let req_builder = match kind {
                ProviderKind::AiStudio => ai_studio::build_request(&self.client, request)?,
                ProviderKind::OpenRouter => openrouter::build_request(&self.client, request)?,
                ProviderKind::Cerebras => cerebras::build_request(&self.client, request)?,
                ProviderKind::Ollama => ollama::build_request(&self.client, request),
            };

            let mut resp = req_builder.send().await.map_err(|err| {
                if err.is_timeout() {
                    HttpFailureKind::TtftTimeout
                } else {
                    HttpFailureKind::TransientUpstream { status: 503 }
                }
            })?;

            let status = resp.status().as_u16();
            if status != 200 {
                let retry_after = parse_retry_after_secs(resp.headers());
                let body = resp.text().await.unwrap_or_default();
                return Err(classify_http_status(status, retry_after, &body));
            }

            let (tx, rx) = mpsc::channel(64);
            tokio::spawn(async move {
                let mut parser = SseParser::new();
                let mut tool_acc = OpenAiToolAccumulator::default();
                loop {
                    match resp.chunk().await {
                        Ok(Some(bytes)) => {
                            for item in parser.push_bytes(&bytes) {
                                if !dispatch_sse_item(kind, item, &mut tool_acc, &tx).await {
                                    return;
                                }
                            }
                        }
                        Ok(None) => {
                            for item in parser.finish() {
                                if !dispatch_sse_item(kind, item, &mut tool_acc, &tx).await {
                                    return;
                                }
                            }
                            if !tool_acc.flush(&tx).await {
                                return;
                            }
                            let _ = tx.send(Ok(StreamChunk::Done)).await;
                            return;
                        }
                        Err(_) => {
                            let _ = tx
                                .send(Err(HttpFailureKind::TransientUpstream { status: 502 }))
                                .await;
                            return;
                        }
                    }
                }
            });

            Ok(rx)
        })
    }
}

#[derive(Default)]
struct OpenAiToolAccumulator {
    pending: std::collections::BTreeMap<usize, (String, String, String)>,
}

impl OpenAiToolAccumulator {
    fn feed(&mut self, data: &str) {
        let Ok(val) = serde_json::from_str::<serde_json::Value>(data) else {
            return;
        };
        let Some(tool_calls) = val
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .and_then(|f| f.get("delta"))
            .and_then(|d| d.get("tool_calls"))
            .and_then(|t| t.as_array())
        else {
            return;
        };
        for (pos, tc) in tool_calls.iter().enumerate() {
            let idx = tc
                .get("index")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
                .unwrap_or(pos);
            let entry = self
                .pending
                .entry(idx)
                .or_insert_with(|| (format!("call_{idx}"), String::new(), String::new()));
            if let Some(id) = tc.get("id").and_then(|v| v.as_str())
                && !id.is_empty()
            {
                entry.0 = id.to_string();
            }
            if let Some(func) = tc.get("function") {
                if let Some(name) = func.get("name").and_then(|v| v.as_str())
                    && !name.is_empty()
                {
                    entry.1.push_str(name);
                }
                if let Some(args) = func.get("arguments").and_then(|v| v.as_str()) {
                    entry.2.push_str(args);
                }
            }
        }
    }

    async fn flush(&mut self, tx: &mpsc::Sender<Result<StreamChunk, HttpFailureKind>>) -> bool {
        let entries = std::mem::take(&mut self.pending);
        for (_, (id, name, args_json)) in entries {
            if name.is_empty() {
                continue;
            }
            let normalized_args = if args_json.trim().is_empty() {
                String::from("{}")
            } else {
                args_json
            };
            if tx
                .send(Ok(StreamChunk::ToolCall {
                    id,
                    name,
                    args_json: normalized_args,
                }))
                .await
                .is_err()
            {
                return false;
            }
        }
        true
    }
}

async fn dispatch_sse_item(
    kind: ProviderKind,
    item: SseItem,
    tool_acc: &mut OpenAiToolAccumulator,
    tx: &mpsc::Sender<Result<StreamChunk, HttpFailureKind>>,
) -> bool {
    match item {
        SseItem::Keepalive => tx.send(Ok(StreamChunk::Keepalive)).await.is_ok(),
        SseItem::Event { data, .. } => {
            let trimmed = data.trim();
            if trimmed == "[DONE]" {
                if !tool_acc.flush(tx).await {
                    return false;
                }
                return tx.send(Ok(StreamChunk::Done)).await.is_ok();
            }
            if let Some((code, message)) = inspect_sse_json_error(trimmed) {
                let failure = if is_quota_zero_or_paid_only_error(200, &message).is_some() {
                    HttpFailureKind::ModelPaidOnlyOrQuotaZero {
                        status: 200,
                        reason: message,
                    }
                } else {
                    HttpFailureKind::EmbeddedErrorIn200 { code, message }
                };
                let _ = tx.send(Err(failure)).await;
                return false;
            }
            if matches!(
                kind,
                ProviderKind::OpenRouter | ProviderKind::Cerebras | ProviderKind::Ollama
            ) {
                tool_acc.feed(trimmed);
            }
            let chunks = match kind {
                ProviderKind::AiStudio => ai_studio::parse_sse_data(trimmed),
                ProviderKind::OpenRouter | ProviderKind::Cerebras | ProviderKind::Ollama => {
                    parse_openai_sse_data_streaming(trimmed)
                }
            };
            for chunk in chunks {
                if tx.send(chunk).await.is_err() {
                    return false;
                }
            }
            true
        }
    }
}

fn parse_openai_sse_data_streaming(data: &str) -> Vec<Result<StreamChunk, HttpFailureKind>> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(data) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(usage) = val.get("usage")
        && let (Some(pt), Some(ct)) = (
            usage.get("prompt_tokens").and_then(|v| v.as_u64()),
            usage.get("completion_tokens").and_then(|v| v.as_u64()),
        )
    {
        out.push(Ok(StreamChunk::Usage {
            prompt_tokens: pt as usize,
            completion_tokens: ct as usize,
        }));
    }
    if let Some(choices) = val.get("choices").and_then(|v| v.as_array())
        && let Some(first) = choices.first()
        && let Some(delta) = first.get("delta")
    {
        if let Some(reasoning) = delta
            .get("reasoning_content")
            .or_else(|| delta.get("reasoning"))
            .and_then(|v| v.as_str())
            && !reasoning.is_empty()
        {
            out.push(Ok(StreamChunk::ReasoningDelta(reasoning.to_string())));
        }
        if let Some(content) = delta.get("content").and_then(|v| v.as_str())
            && !content.is_empty()
        {
            out.push(Ok(StreamChunk::TextDelta(content.to_string())));
        }
    }
    out
}

/// Attaches a JSON body serialized via `serde_json` without requiring `reqwest/json`.
pub fn with_json_body(
    builder: reqwest::RequestBuilder,
    payload: &serde_json::Value,
) -> reqwest::RequestBuilder {
    let body = serde_json::to_string(payload).unwrap_or_else(|_| String::from("{}"));
    builder
        .header("Content-Type", "application/json")
        .body(body)
}

/// Converts CIR messages into OpenAI-compatible JSON message array (preserving tool calls/results).
pub fn cir_to_openai_messages(messages: &[CirMessage]) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    for msg in messages {
        if msg.role == Role::Tool {
            let mut emitted_tool_result = false;
            for b in &msg.blocks {
                if let ContentBlock::ToolResult {
                    call_id,
                    content,
                    evicted,
                    ..
                } = b
                {
                    emitted_tool_result = true;
                    let text = if *evicted {
                        "[resultado anterior compactado]".to_string()
                    } else {
                        content.clone()
                    };
                    out.push(serde_json::json!({
                        "role": "tool",
                        "tool_call_id": call_id,
                        "content": text,
                    }));
                }
            }
            if emitted_tool_result {
                continue;
            }
        }

        let role = match msg.role {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        };
        let text_joined: String = msg
            .blocks
            .iter()
            .filter_map(|b| match b {
                ContentBlock::Text { text } => Some(text.as_str()),
                ContentBlock::ToolResult {
                    content,
                    evicted: false,
                    ..
                } => Some(content.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");

        let tool_calls: Vec<serde_json::Value> = msg
            .blocks
            .iter()
            .filter_map(|b| match b {
                ContentBlock::ToolCall {
                    id,
                    name,
                    args_json,
                } => Some(serde_json::json!({
                    "id": id,
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": args_json,
                    }
                })),
                _ => None,
            })
            .collect();

        if msg.role == Role::Assistant && !tool_calls.is_empty() {
            let content_val = if text_joined.is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::Value::String(text_joined)
            };
            out.push(serde_json::json!({
                "role": "assistant",
                "content": content_val,
                "tool_calls": tool_calls,
            }));
        } else {
            out.push(serde_json::json!({
                "role": role,
                "content": text_joined,
            }));
        }
    }
    out
}

/// Parses OpenAI/OpenRouter/Cerebras/Ollama SSE JSON payloads into [`StreamChunk`]s.
pub fn parse_openai_sse_data(
    data: &str,
    strict_tool_json: bool,
) -> Vec<Result<StreamChunk, HttpFailureKind>> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(data) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    if let Some(usage) = val.get("usage")
        && let (Some(pt), Some(ct)) = (
            usage.get("prompt_tokens").and_then(|v| v.as_u64()),
            usage.get("completion_tokens").and_then(|v| v.as_u64()),
        )
    {
        out.push(Ok(StreamChunk::Usage {
            prompt_tokens: pt as usize,
            completion_tokens: ct as usize,
        }));
    }

    if let Some(choices) = val.get("choices").and_then(|v| v.as_array())
        && let Some(first) = choices.first()
        && let Some(delta) = first.get("delta")
    {
        if let Some(reasoning) = delta
            .get("reasoning_content")
            .or_else(|| delta.get("reasoning"))
            .and_then(|v| v.as_str())
            && !reasoning.is_empty()
        {
            out.push(Ok(StreamChunk::ReasoningDelta(reasoning.to_string())));
        }
        if let Some(content) = delta.get("content").and_then(|v| v.as_str())
            && !content.is_empty()
        {
            out.push(Ok(StreamChunk::TextDelta(content.to_string())));
        }
        if let Some(tool_calls) = delta.get("tool_calls").and_then(|v| v.as_array()) {
            for tc in tool_calls {
                let id = tc
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("call_0")
                    .to_string();
                if let Some(func) = tc.get("function") {
                    let name = func
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let args_json = func
                        .get("arguments")
                        .and_then(|v| v.as_str())
                        .unwrap_or("{}")
                        .to_string();
                    if strict_tool_json
                        && !args_json.is_empty()
                        && serde_json::from_str::<serde_json::Value>(&args_json).is_err()
                    {
                        out.push(Err(HttpFailureKind::BadRequest400 {
                            context_overflow: false,
                            message: String::from(
                                "Cerebras strict JSON tool-call validation failed",
                            ),
                        }));
                        continue;
                    }
                    if !name.is_empty() {
                        out.push(Ok(StreamChunk::ToolCall {
                            id,
                            name,
                            args_json,
                        }));
                    }
                }
            }
        }
    }

    out
}

pub fn parse_retry_after_secs(headers: &HeaderMap) -> Option<u64> {
    headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

pub fn classify_http_status(
    status: u16,
    retry_after_secs: Option<u64>,
    body: &str,
) -> HttpFailureKind {
    if let Some(reason) = is_quota_zero_or_paid_only_error(status, body) {
        return HttpFailureKind::ModelPaidOnlyOrQuotaZero { status, reason };
    }
    if is_model_retired_or_not_found(status, body) {
        return HttpFailureKind::ModelRetiredOrNotFound {
            status,
            reason: body.chars().take(200).collect(),
        };
    }

    match status {
        499 => HttpFailureKind::ClientAborted499,
        429 => HttpFailureKind::RateLimited429 { retry_after_secs },
        401..=403 => HttpFailureKind::AuthOrBilling {
            status,
            reason: body.chars().take(200).collect(),
        },
        400 => {
            let lower = body.to_ascii_lowercase();
            let context_overflow = lower.contains("context")
                || lower.contains("maximum")
                || lower.contains("too many tokens");
            HttpFailureKind::BadRequest400 {
                context_overflow,
                message: body.chars().take(200).collect(),
            }
        }
        502 | 503 | 529 => HttpFailureKind::TransientUpstream { status },
        _ => HttpFailureKind::TransientUpstream { status },
    }
}
