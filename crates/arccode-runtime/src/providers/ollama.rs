//! Ollama local/offline OpenAI-compatible adapter (`127.0.0.1:11434`).

use arccode_core::model_discovery::DEFAULT_OLLAMA_BASE_URL;
use arccode_core::traits::ProviderAdapter;

use crate::providers::{LlmRequest, cir_to_openai_messages, with_json_body};

pub struct OllamaAdapter;

impl ProviderAdapter for OllamaAdapter {
    fn id(&self) -> &str {
        "ollama"
    }

    fn display_name(&self) -> &str {
        "Ollama Local"
    }
}

pub fn build_request(client: &reqwest::Client, request: &LlmRequest) -> reqwest::RequestBuilder {
    let mut payload = serde_json::json!({
        "model": request.model_id,
        "stream": true,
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

    let base = request
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_OLLAMA_BASE_URL)
        .trim_end_matches('/');
    let builder = client.post(format!("{base}/v1/chat/completions"));
    with_json_body(builder, &payload)
}
