//! OpenRouter (`:free`) adapter with sticky `session_id` and `/api/v1/key` / `/api/v1/generation`.

use std::time::Duration;

use arccode_core::router::HttpFailureKind;
use arccode_core::traits::ProviderAdapter;

use crate::providers::{LlmRequest, cir_to_openai_messages, with_json_body};

pub struct OpenRouterAdapter;

impl ProviderAdapter for OpenRouterAdapter {
    fn id(&self) -> &str {
        "openrouter"
    }

    fn display_name(&self) -> &str {
        "OpenRouter"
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
            reason: String::from("Missing OpenRouter API key in OS keyring"),
        })?;

    let mut payload = serde_json::json!({
        "model": request.model_id,
        "stream": true,
        "user": request.session_id,
        "messages": cir_to_openai_messages(&request.messages),
    });
    if !request.tools.is_empty()
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert(
            String::from("tools"),
            serde_json::Value::Array(request.tools.clone()),
        );
    }

    let builder = client
        .post("https://openrouter.ai/api/v1/chat/completions")
        .bearer_auth(api_key)
        .header("X-Title", "ARCcode");
    Ok(with_json_body(builder, &payload))
}

/// Fetches OpenRouter key quota metadata (`/api/v1/key`).
pub async fn fetch_key_quota(
    client: &reqwest::Client,
    api_key: &str,
) -> Result<serde_json::Value, String> {
    let text = client
        .get("https://openrouter.ai/api/v1/key")
        .bearer_auth(api_key)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// Consolidates exact generation token accounting (`/api/v1/generation?id=...`)
/// after OpenRouter's 500–1500 ms post-stream settlement delay.
pub async fn fetch_generation_usage(
    client: &reqwest::Client,
    api_key: &str,
    generation_id: &str,
) -> Result<serde_json::Value, String> {
    tokio::time::sleep(Duration::from_millis(750)).await;
    let text = client
        .get(format!(
            "https://openrouter.ai/api/v1/generation?id={generation_id}"
        ))
        .bearer_auth(api_key)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}
