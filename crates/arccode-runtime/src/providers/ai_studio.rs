//! Google AI Studio (Gemini API) streaming adapter.

use arccode_core::cir::{ContentBlock, Role};
use arccode_core::router::HttpFailureKind;
use arccode_core::traits::ProviderAdapter;

use crate::providers::{LlmRequest, StreamChunk, with_json_body};

pub struct AiStudioAdapter;

impl ProviderAdapter for AiStudioAdapter {
    fn id(&self) -> &str {
        "ai_studio"
    }

    fn display_name(&self) -> &str {
        "Google AI Studio"
    }
}

pub fn build_request(
    client: &reqwest::Client,
    request: &LlmRequest,
) -> Result<reqwest::RequestBuilder, HttpFailureKind> {
    let api_key = request
        .api_key
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| HttpFailureKind::AuthOrBilling {
            status: 401,
            reason: String::from("Missing Google AI Studio API key in OS keyring"),
        })?;

    let clean_model = request
        .model_id
        .strip_prefix("models/")
        .unwrap_or(&request.model_id);
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{clean_model}:streamGenerateContent?alt=sse"
    );

    let contents: Vec<serde_json::Value> = request
        .messages
        .iter()
        .filter(|m| m.role != Role::System)
        .map(|m| {
            let role = match m.role {
                Role::Assistant => "model",
                _ => "user",
            };
            let text: String = m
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
            serde_json::json!({
                "role": role,
                "parts": [{ "text": text }]
            })
        })
        .collect();

    let builder = client.post(url).header("x-goog-api-key", api_key);
    Ok(with_json_body(
        builder,
        &serde_json::json!({ "contents": contents }),
    ))
}

pub fn parse_sse_data(data: &str) -> Vec<Result<StreamChunk, HttpFailureKind>> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(data) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    if let Some(usage) = val.get("usageMetadata")
        && let (Some(pt), Some(ct)) = (
            usage.get("promptTokenCount").and_then(|v| v.as_u64()),
            usage.get("candidatesTokenCount").and_then(|v| v.as_u64()),
        )
    {
        out.push(Ok(StreamChunk::Usage {
            prompt_tokens: pt as usize,
            completion_tokens: ct as usize,
        }));
    }

    if let Some(cands) = val.get("candidates").and_then(|v| v.as_array())
        && let Some(first) = cands.first()
        && let Some(parts) = first
            .get("content")
            .and_then(|c| c.get("parts"))
            .and_then(|p| p.as_array())
    {
        for part in parts {
            if let Some(text) = part.get("text").and_then(|v| v.as_str())
                && !text.is_empty()
            {
                if part.get("thought").and_then(|v| v.as_bool()) == Some(true) {
                    out.push(Ok(StreamChunk::ReasoningDelta(text.to_string())));
                } else {
                    out.push(Ok(StreamChunk::TextDelta(text.to_string())));
                }
            }
        }
    }

    out
}
