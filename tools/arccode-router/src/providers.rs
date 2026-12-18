use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Serialize)]
pub struct ProviderSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub tier: &'static str, // "primary" | "secondary"
    pub models_dev_id: &'static str,
    pub default_models_url: &'static str,
    pub default_chat_url: &'static str,
    pub quota_url: Option<&'static str>,
    pub trains_on_free_prompts: bool,
    pub privacy_notice: &'static str,
    pub role_hint: &'static str,
    pub rps_limit: Option<u32>,
    pub tpm_warning: Option<u32>,
    pub requires_key_to_probe: bool,
    pub local: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiscoveredModel {
    pub id: String,
    pub name: String,
}

pub const EXCLUDED_PROVIDERS: &[(&str, &str)] = &[
    (
        "github-models",
        "GitHub Models fue retirado en 2026 y migrado a planes de pago (Copilot / GitHub AI Credits).",
    ),
    (
        "chutes",
        "Chutes.ai exige suscripcion de pago en 2026 y sus rutas gratuitas anteriores sufren 429 frecuentes.",
    ),
    (
        "huggingface",
        "Hugging Face Inference Providers devuelve HTTP 402 en cuentas gratuitas ($0 creditos).",
    ),
];

pub const PROVIDERS: &[ProviderSpec] = &[
    ProviderSpec {
        id: "google",
        display_name: "Google AI Studio",
        tier: "primary",
        models_dev_id: "google",
        default_models_url: "https://generativelanguage.googleapis.com/v1beta/models",
        default_chat_url: "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
        quota_url: None,
        trains_on_free_prompts: true,
        privacy_notice: "Aviso de privacidad: el nivel gratuito de Google AI Studio permite usar tus prompts y respuestas para mejorar sus productos. Usa datos no confidenciales o una cuenta de pago si necesitas confidencialidad.",
        role_hint: "orchestrator_and_workers",
        rps_limit: None,
        tpm_warning: Some(250_000),
        requires_key_to_probe: true,
        local: false,
    },
    ProviderSpec {
        id: "openrouter",
        display_name: "OpenRouter (:free)",
        tier: "primary",
        models_dev_id: "openrouter",
        default_models_url: "https://openrouter.ai/api/v1/models",
        default_chat_url: "https://openrouter.ai/api/v1/chat/completions",
        quota_url: Some("https://openrouter.ai/api/v1/key"),
        trains_on_free_prompts: false,
        privacy_notice: "20 req/min y 50 req/dia por cuenta (<$10 comprados) o 1,000 req/dia ($10+ acumulados). Varias claves de la misma cuenta comparten cuota.",
        role_hint: "orchestrator_or_workers",
        rps_limit: None,
        tpm_warning: None,
        requires_key_to_probe: true,
        local: false,
    },
    ProviderSpec {
        id: "cerebras",
        display_name: "Cerebras (Free Trial)",
        tier: "primary",
        models_dev_id: "cerebras",
        default_models_url: "https://api.cerebras.ai/v1/models",
        default_chat_url: "https://api.cerebras.ai/v1/chat/completions",
        quota_url: None,
        trains_on_free_prompts: false,
        privacy_notice: "Sin tarjeta; altisima velocidad (1,850-3,000+ tok/s) y 1M tokens/dia. Ideal para obreros rapidos.",
        role_hint: "fast_workers",
        rps_limit: None,
        tpm_warning: Some(60_000),
        requires_key_to_probe: true,
        local: false,
    },
    ProviderSpec {
        id: "groq",
        display_name: "Groq (Free Tier)",
        tier: "primary",
        models_dev_id: "groq",
        default_models_url: "https://api.groq.com/openai/v1/models",
        default_chat_url: "https://api.groq.com/openai/v1/chat/completions",
        quota_url: None,
        trains_on_free_prompts: false,
        privacy_notice: "Tope de 8,000 tokens/min en modelos principales: reservado para tareas ligeras para evitar limites 429 en chats largos.",
        role_hint: "light_tasks_only",
        rps_limit: None,
        tpm_warning: Some(8_000),
        requires_key_to_probe: true,
        local: false,
    },
    ProviderSpec {
        id: "nvidia-nim",
        display_name: "NVIDIA NIM",
        tier: "secondary",
        models_dev_id: "nvidia",
        default_models_url: "https://integrate.api.nvidia.com/v1/models",
        default_chat_url: "https://integrate.api.nvidia.com/v1/chat/completions",
        quota_url: None,
        trains_on_free_prompts: false,
        privacy_notice: "Proveedor secundario (~40 RPM dinamico). Sensible a rafagas paralelas.",
        role_hint: "secondary_backup",
        rps_limit: None,
        tpm_warning: None,
        requires_key_to_probe: true,
        local: false,
    },
    ProviderSpec {
        id: "mistral",
        display_name: "Mistral / Codestral",
        tier: "secondary",
        models_dev_id: "mistral",
        default_models_url: "https://api.mistral.ai/v1/models",
        default_chat_url: "https://api.mistral.ai/v1/chat/completions",
        quota_url: None,
        trains_on_free_prompts: true,
        privacy_notice: "Aviso de privacidad: el plan Experiment entrena con prompts/datos y exige 1 peticion por segundo (1 RPS).",
        role_hint: "secondary_backup",
        rps_limit: Some(1),
        tpm_warning: None,
        requires_key_to_probe: true,
        local: false,
    },
    ProviderSpec {
        id: "sambanova",
        display_name: "SambaNova Cloud",
        tier: "secondary",
        models_dev_id: "sambanova",
        default_models_url: "https://api.sambanova.ai/v1/models",
        default_chat_url: "https://api.sambanova.ai/v1/chat/completions",
        quota_url: None,
        trains_on_free_prompts: false,
        privacy_notice: "Proveedor secundario restringido (20 RPM, 20-200 req/dia por modelo).",
        role_hint: "secondary_backup",
        rps_limit: None,
        tpm_warning: None,
        requires_key_to_probe: true,
        local: false,
    },
    ProviderSpec {
        id: "ollama",
        display_name: "Ollama (Local)",
        tier: "secondary",
        models_dev_id: "ollama",
        default_models_url: "http://127.0.0.1:11434/api/tags",
        default_chat_url: "http://127.0.0.1:11434/v1/chat/completions",
        quota_url: None,
        trains_on_free_prompts: false,
        privacy_notice: "100% local en tu equipo (privacidad total). Recomendado >=32B para llamadas a herramientas.",
        role_hint: "offline_local",
        rps_limit: None,
        tpm_warning: None,
        requires_key_to_probe: false,
        local: true,
    },
];

pub fn normalize_provider_id(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "google-ai-studio" | "gemini" | "google" => "google".to_owned(),
        "openrouter-free" | "openrouter" => "openrouter".to_owned(),
        "nvidia" | "nvidia-nim" | "nim" => "nvidia-nim".to_owned(),
        "github" | "github-models" => "github-models".to_owned(),
        "huggingface" | "hf" | "hugging-face" => "huggingface".to_owned(),
        "chutes" | "chutes.ai" => "chutes".to_owned(),
        other => other.to_owned(),
    }
}

pub fn check_excluded(raw: &str) -> Option<&'static str> {
    let norm = normalize_provider_id(raw);
    EXCLUDED_PROVIDERS
        .iter()
        .find(|(id, _)| *id == norm)
        .map(|(_, reason)| *reason)
}

pub fn find_provider(raw: &str) -> Result<&'static ProviderSpec, String> {
    if let Some(reason) = check_excluded(raw) {
        return Err(reason.to_owned());
    }
    let norm = normalize_provider_id(raw);
    PROVIDERS
        .iter()
        .find(|p| p.id == norm)
        .ok_or_else(|| format!("Proveedor desconocido '{raw}'. Soportados: {}", PROVIDERS.iter().map(|p| p.id).collect::<Vec<_>>().join(", ")))
}

/// Prefixes that unambiguously identify one provider. Providers without a guaranteed prefix
/// (Mistral, SambaNova, ...) are never constrained.
pub const KNOWN_KEY_PREFIXES: &[(&str, &str)] = &[
    ("AIza", "google"),
    ("sk-or-", "openrouter"),
    ("gsk_", "groq"),
    ("csk-", "cerebras"),
    ("nvapi-", "nvidia-nim"),
];

/// Rejects keys whose prefix unambiguously belongs to a *different* known provider.
pub fn validate_key_prefix(provider_id: &str, api_key: &str) -> Result<(), String> {
    let key = api_key.trim();
    for (prefix, owner) in KNOWN_KEY_PREFIXES {
        if key.starts_with(prefix) && *owner != provider_id {
            let owner_name = PROVIDERS
                .iter()
                .find(|p| p.id == *owner)
                .map(|p| p.display_name)
                .unwrap_or(owner);
            return Err(format!(
                "[invalid_key_prefix] La clave empieza con '{prefix}', propia de {owner_name}, no de '{provider_id}'. Revisa que la pegaste en el proveedor correcto."
            ));
        }
    }
    Ok(())
}

pub fn effective_models_url(spec: &ProviderSpec, override_url: Option<&str>) -> String {
    if let Some(u) = override_url.filter(|s| !s.trim().is_empty()) {
        return u.trim().to_owned();
    }
    let env_key = format!(
        "ARCCODE_TEST_{}_MODELS_URL",
        spec.id.to_ascii_uppercase().replace('-', "_")
    );
    std::env::var(&env_key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| spec.default_models_url.to_owned())
}

pub fn effective_chat_url(spec: &ProviderSpec, override_url: Option<&str>) -> String {
    if let Some(u) = override_url.filter(|s| !s.trim().is_empty()) {
        return u.trim().to_owned();
    }
    let env_key = format!(
        "ARCCODE_TEST_{}_CHAT_URL",
        spec.id.to_ascii_uppercase().replace('-', "_")
    );
    std::env::var(&env_key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| spec.default_chat_url.to_owned())
}

/// Returns `true` for non-chat models (embeddings, OCR, voice/audio/TTS/transcription,
/// moderation, guardrails) that must not be listed as chat candidates or probed against
/// `/chat/completions`.
pub fn is_non_chat_model(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    const NON_CHAT_PATTERNS: &[&str] = &[
        "embed",
        "ocr",
        "voxtral",
        "transcribe",
        "moderation",
        "audio",
        "tts",
        "whisper",
        "guard",
        "lyria",
        "computer-use",
        "antigravity",
        "gliner",
        "starcoder2",
        "ising-calibration",
    ];
    NON_CHAT_PATTERNS.iter().any(|pat| lower.contains(pat))
}

pub fn filter_google_chat_model(item: &Value) -> Option<DiscoveredModel> {
    let raw_name = item.get("name").and_then(Value::as_str)?;
    let id = raw_name.strip_prefix("models/").unwrap_or(raw_name).trim();
    if id.is_empty() || is_non_chat_model(id) {
        return None;
    }
    let lower = id.to_ascii_lowercase();
    let blocked = [
        "nano-banana",
        "-image",
        "imagen-",
        "veo-",
        "lyria-",
        "robotics-",
        "deep-research-",
        "-customtools",
        "gemini-omni-",
        "aqa",
    ];
    if blocked.iter().any(|pat| lower.contains(pat)) {
        return None;
    }
    let methods = item.get("supportedGenerationMethods").and_then(Value::as_array);
    if let Some(arr) = methods {
        let supports_chat = arr
            .iter()
            .filter_map(Value::as_str)
            .any(|m| m == "generateContent" || m == "streamGenerateContent");
        if !supports_chat {
            return None;
        }
    }
    let display = item
        .get("displayName")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(id);
    Some(DiscoveredModel {
        id: id.to_owned(),
        name: display.to_owned(),
    })
}

pub fn is_zero_price(v: Option<&Value>) -> bool {
    match v {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            trimmed == "0" || trimmed.parse::<f64>().is_ok_and(|n| n == 0.0)
        }
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x == 0.0),
        _ => false,
    }
}

pub fn parse_provider_models(provider_id: &str, payload: &Value) -> Vec<DiscoveredModel> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();

    match provider_id {
        "google" => {
            let items = payload
                .get("models")
                .or_else(|| payload.get("data"))
                .and_then(Value::as_array);
            for item in items.into_iter().flatten() {
                if let Some(model) = filter_google_chat_model(item)
                    && seen.insert(model.id.clone())
                {
                    out.push(model);
                }
            }
        }
        "openrouter" => {
            let items = payload.get("data").and_then(Value::as_array);
            for item in items.into_iter().flatten() {
                let Some(id) = item.get("id").and_then(Value::as_str) else {
                    continue;
                };
                if is_non_chat_model(id) {
                    continue;
                }
                let is_free_id = id == "openrouter/free" || id.ends_with(":free");
                let zero_cost = item.get("pricing").is_some_and(|p| {
                    is_zero_price(p.get("prompt")) && is_zero_price(p.get("completion"))
                });
                if !(is_free_id || zero_cost) {
                    continue;
                }
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(id);
                if seen.insert(id.to_owned()) {
                    out.push(DiscoveredModel {
                        id: id.to_owned(),
                        name: name.to_owned(),
                    });
                }
            }
        }
        "ollama" => {
            let items = payload
                .get("models")
                .or_else(|| payload.get("data"))
                .and_then(Value::as_array);
            for item in items.into_iter().flatten() {
                let Some(id) = item
                    .get("name")
                    .or_else(|| item.get("id"))
                    .and_then(Value::as_str)
                else {
                    continue;
                };
                if is_non_chat_model(id) {
                    continue;
                }
                if seen.insert(id.to_owned()) {
                    out.push(DiscoveredModel {
                        id: id.to_owned(),
                        name: id.to_owned(),
                    });
                }
            }
        }
        _ => {
            let items = payload
                .get("data")
                .or_else(|| payload.get("models"))
                .and_then(Value::as_array);
            for item in items.into_iter().flatten() {
                let Some(id) = item.get("id").and_then(Value::as_str) else {
                    continue;
                };
                if is_non_chat_model(id) {
                    continue;
                }
                // Mistral /v1/models explicitly marks non-chat models with capabilities.completion_chat: false.
                if item
                    .pointer("/capabilities/completion_chat")
                    .and_then(Value::as_bool)
                    == Some(false)
                {
                    continue;
                }
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(id);
                if seen.insert(id.to_owned()) {
                    out.push(DiscoveredModel {
                        id: id.to_owned(),
                        name: name.to_owned(),
                    });
                }
            }
        }
    }

    out
}
