//! Ollama local/offline OpenAI-compatible adapter (`127.0.0.1:11434`).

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
    let payload = serde_json::json!({
        "model": request.model_id,
        "stream": true,
        "messages": cir_to_openai_messages(&request.messages),
    });

    let builder = client.post("http://127.0.0.1:11434/v1/chat/completions");
    with_json_body(builder, &payload)
}
