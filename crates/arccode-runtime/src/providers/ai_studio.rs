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

    let mut call_names: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    for m in &request.messages {
        for b in &m.blocks {
            if let ContentBlock::ToolCall { id, name, .. } = b {
                call_names.insert(id.clone(), name.clone());
            }
        }
    }

    let system_text: String = request
        .messages
        .iter()
        .filter(|m| m.role == Role::System)
        .flat_map(|m| m.blocks.iter())
        .filter_map(|b| match b {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n");

    let contents: Vec<serde_json::Value> = request
        .messages
        .iter()
        .filter(|m| m.role != Role::System)
        .filter_map(|m| {
            let role = match m.role {
                Role::Assistant => "model",
                _ => "user",
            };
            let mut parts: Vec<serde_json::Value> = Vec::new();
            for b in &m.blocks {
                match b {
                    ContentBlock::Text { text } if !text.is_empty() => {
                        parts.push(serde_json::json!({ "text": text }));
                    }
                    ContentBlock::ToolCall {
                        name, args_json, ..
                    } => {
                        let args_val: serde_json::Value = serde_json::from_str(args_json)
                            .unwrap_or_else(|_| serde_json::json!({}));
                        parts.push(serde_json::json!({
                            "functionCall": {
                                "name": name,
                                "args": args_val,
                            }
                        }));
                    }
                    ContentBlock::ToolResult {
                        call_id,
                        content,
                        evicted: false,
                        ..
                    } => {
                        let fn_name = call_names
                            .get(call_id)
                            .map(String::as_str)
                            .unwrap_or("tool");
                        parts.push(serde_json::json!({
                            "functionResponse": {
                                "name": fn_name,
                                "response": { "output": content }
                            }
                        }));
                    }
                    _ => {}
                }
            }
            if parts.is_empty() {
                None
            } else {
                Some(serde_json::json!({
                    "role": role,
                    "parts": parts,
                }))
            }
        })
        .collect();

    let mut payload = serde_json::json!({ "contents": contents });
    if let Some(obj) = payload.as_object_mut() {
        if !system_text.is_empty() {
            obj.insert(
                String::from("systemInstruction"),
                serde_json::json!({ "parts": [{ "text": system_text }] }),
            );
        }
        if !request.tools.is_empty() {
            let decls: Vec<serde_json::Value> = request
                .tools
                .iter()
                .filter_map(|t| {
                    let func = t.get("function")?;
                    Some(serde_json::json!({
                        "name": func.get("name")?.clone(),
                        "description": func.get("description").cloned().unwrap_or_else(|| serde_json::json!("")),
                        "parameters": func.get("parameters").cloned().unwrap_or_else(|| serde_json::json!({"type": "object", "properties": {}})),
                    }))
                })
                .collect();
            if !decls.is_empty() {
                obj.insert(
                    String::from("tools"),
                    serde_json::json!([{ "functionDeclarations": decls }]),
                );
            }
        }
    }

    let builder = client.post(url).header("x-goog-api-key", api_key);
    Ok(with_json_body(builder, &payload))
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
        for (idx, part) in parts.iter().enumerate() {
            if let Some(text) = part.get("text").and_then(|v| v.as_str())
                && !text.is_empty()
            {
                if part.get("thought").and_then(|v| v.as_bool()) == Some(true) {
                    out.push(Ok(StreamChunk::ReasoningDelta(text.to_string())));
                } else {
                    out.push(Ok(StreamChunk::TextDelta(text.to_string())));
                }
            }
            if let Some(fc) = part.get("functionCall")
                && let Some(name) = fc.get("name").and_then(|v| v.as_str())
                && !name.is_empty()
            {
                let args_json = fc
                    .get("args")
                    .map(|v| serde_json::to_string(v).unwrap_or_else(|_| String::from("{}")))
                    .unwrap_or_else(|| String::from("{}"));
                out.push(Ok(StreamChunk::ToolCall {
                    id: format!("gemini_call_{idx}_{name}"),
                    name: name.to_string(),
                    args_json,
                }));
            }
        }
    }

    out
}
