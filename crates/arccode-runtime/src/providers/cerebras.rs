//! Cerebras high-speed adapter with strict JSON schema validation.

use arccode_core::router::HttpFailureKind;
use arccode_core::traits::ProviderAdapter;

use crate::providers::{LlmRequest, cir_to_openai_messages, with_json_body};

pub struct CerebrasAdapter;

impl ProviderAdapter for CerebrasAdapter {
    fn id(&self) -> &str {
        "cerebras"
    }

    fn display_name(&self) -> &str {
        "Cerebras"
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
            reason: String::from("Missing Cerebras API key in OS keyring"),
        })?;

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

    let builder = client
        .post("https://api.cerebras.ai/v1/chat/completions")
        .bearer_auth(api_key);
    Ok(with_json_body(builder, &payload))
}
