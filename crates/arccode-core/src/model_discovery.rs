//! Pure dynamic model discovery parsers, smart modality/generation filters,
//! quota-zero detection, and combo self-healing rules (`ADR-012`).
//!
//! Zero filesystem, network, process, or OS calls (`arccode-core` isolation).

use serde::{Deserialize, Serialize};

use crate::guard::ModelCapabilities;
use crate::router::ComboConfig;

/// Official Tier 1 provider identifiers.
pub const PROVIDER_AI_STUDIO: &str = "ai_studio";
pub const PROVIDER_OPENROUTER: &str = "openrouter";
pub const PROVIDER_CEREBRAS: &str = "cerebras";
pub const PROVIDER_OLLAMA: &str = "ollama";

/// Ordered list of all Tier 1 providers.
pub const ALL_TIER1_PROVIDERS: [&str; 4] = [
    PROVIDER_AI_STUDIO,
    PROVIDER_OPENROUTER,
    PROVIDER_CEREBRAS,
    PROVIDER_OLLAMA,
];

/// Default Ollama base URL when no custom endpoint is configured.
pub const DEFAULT_OLLAMA_BASE_URL: &str = "http://127.0.0.1:11434";

/// Pricing classification for a discovered model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelPricingTier {
    /// Confirmed free by upstream metadata (e.g. OpenRouter pricing=0, `:free`, Ollama local).
    FreeConfirmed,
    /// Candidate free model whose upstream endpoint omits billing tier (e.g. AI Studio `/v1beta/models`).
    FreeCandidate,
    /// Requires a paid plan / credits or failed free-tier quota (`limit: 0`, `402`, `403`).
    PaidOnly,
}

/// Primary capability modality used to filter non-chat/non-code models out of chat selectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelModality {
    ChatCode,
    ImageGeneration,
    AudioSpeech,
    Embedding,
    RoboticsOrSpecialized,
}

/// Provenance of a cached or live provider catalog snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogSource {
    Live,
    SqliteCache,
    /// Provider has not returned real models yet (missing key, unreachable Ollama, or 0 models).
    #[serde(alias = "embedded_fallback")]
    Empty,
}

/// Normalized model entry discovered strictly from live provider APIs or SQLite cache.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoveredModel {
    pub provider_id: String,
    pub model_id: String,
    pub display_name: String,
    pub pricing: ModelPricingTier,
    pub modality: ModelModality,
    pub is_auto_alias: bool,
    /// True for frozen date snapshots (`-05-2026`, `-04-17`) or superseded older generations.
    #[serde(default)]
    pub is_legacy_or_snapshot: bool,
    pub capabilities: ModelCapabilities,
    pub max_output_tokens: Option<usize>,
    pub input_cost_per_m: f64,
    pub output_cost_per_m: f64,
    pub verified_free: bool,
    pub paid_override_reason: Option<String>,
    /// Non-empty when a live probe or real chat turn failed (`Timeout 20s`, `429`, `Solo tools`, `Error`).
    /// Moves the model to the bottom of selectors (`✕`) and excludes it from `Combo Auto`.
    #[serde(default)]
    pub probe_failure_reason: Option<String>,
}

impl DiscoveredModel {
    /// Returns the short failure tag (`Timeout 20s`, `429`, `Solo tools`, `Error`) if degraded.
    pub fn probe_short_tag(&self) -> Option<&str> {
        self.probe_failure_reason
            .as_deref()
            .map(|r| r.split(" · ").next().unwrap_or(r).trim())
            .filter(|s| !s.is_empty())
    }

    /// Returns `true` when this model is eligible for inclusion in `Combo Auto (Tier 1)`.
    pub fn is_eligible_for_auto_combo(&self) -> bool {
        self.modality == ModelModality::ChatCode
            && !self.is_legacy_or_snapshot
            && self.pricing != ModelPricingTier::PaidOnly
            && self.probe_failure_reason.is_none()
    }
}

/// Filter options applied to model selectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFilterOptions {
    /// When `true` (default), excludes models marked `PaidOnly`.
    pub free_only: bool,
    /// When `true` (default), keeps only current `ModelModality::ChatCode` models
    /// and hides dated snapshots / legacy generations.
    pub chat_code_only: bool,
}

impl Default for ModelFilterOptions {
    fn default() -> Self {
        Self {
            free_only: true,
            chat_code_only: true,
        }
    }
}

/// Point-in-time catalog snapshot for one provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderCatalogSnapshot {
    pub provider_id: String,
    pub models: Vec<DiscoveredModel>,
    pub updated_at_ms: i64,
    pub source: CatalogSource,
    pub stale: bool,
    pub last_error: Option<String>,
}

/// Actionable warning emitted when a combo points to a retired or paid-only model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComboSubstitutionWarning {
    pub combo_id: String,
    pub provider_id: String,
    pub old_model_id: String,
    pub suggested_model_id: String,
    pub reason: String,
}

/// Builds an empty snapshot with zero phantom models and an optional human status message.
pub fn empty_provider_snapshot(
    provider_id: &str,
    last_error: Option<String>,
) -> ProviderCatalogSnapshot {
    ProviderCatalogSnapshot {
        provider_id: provider_id.to_string(),
        models: Vec::new(),
        updated_at_ms: 0,
        source: CatalogSource::Empty,
        stale: true,
        last_error,
    }
}

/// Human-readable status message when a provider has no API key configured.
pub fn missing_key_message(provider_id: &str, is_es: bool) -> String {
    match (provider_id, is_es) {
        (PROVIDER_OPENROUTER, true) => String::from("Falta API key de OpenRouter"),
        (PROVIDER_OPENROUTER, false) => String::from("Missing OpenRouter API key"),
        (_, true) => {
            String::from("Ingresa tu API key en Ajustes para descubrir tus modelos reales")
        }
        (_, false) => String::from("Enter your API key in Settings to discover your real models"),
    }
}

/// Human-readable status message when local Ollama daemon is unreachable.
pub fn ollama_not_detected_message(is_es: bool) -> String {
    if is_es {
        String::from("Ollama no detectado en este equipo")
    } else {
        String::from("Ollama not detected on this machine")
    }
}

/// Computes a non-reversible FNV-1a 64-bit fingerprint for an optional API key
/// so `PaidOnly` overrides are isolated per key without storing secrets.
pub fn key_fingerprint(api_key: Option<&str>) -> String {
    let trimmed = api_key.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        return String::from("anon");
    }
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in trimmed.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("fnv1a:{hash:016x}")
}

/// Returns `true` strictly for recommended provider-managed auto-updating chat/code aliases.
/// Excludes arbitrary `*-latest` aliases such as `antigravity-preview-latest`.
pub fn is_auto_updating_alias(provider_id: &str, model_id: &str) -> bool {
    let clean = strip_models_prefix(model_id).to_ascii_lowercase();
    match provider_id {
        PROVIDER_OPENROUTER => clean == "openrouter/free",
        PROVIDER_AI_STUDIO => matches!(
            clean.as_str(),
            "gemini-flash-latest" | "gemini-flash-lite-latest" | "gemini-pro-latest"
        ),
        _ => false,
    }
}

fn recommended_alias_rank(provider_id: &str, model_id: &str) -> u8 {
    let clean = strip_models_prefix(model_id).to_ascii_lowercase();
    match (provider_id, clean.as_str()) {
        (PROVIDER_AI_STUDIO, "gemini-flash-latest") => 0,
        (PROVIDER_AI_STUDIO, "gemini-flash-lite-latest") => 1,
        (PROVIDER_AI_STUDIO, "gemini-pro-latest") => 2,
        (PROVIDER_OPENROUTER, "openrouter/free") => 0,
        _ => 10,
    }
}

/// Detects frozen date snapshots (`-05-2026`, `-09-2026`, `-2026-05-01`, `-04-17`, `-exp-0827`, `-001`).
pub fn is_dated_snapshot(model_id: &str) -> bool {
    let clean = strip_models_prefix(model_id).to_ascii_lowercase();
    let parts: Vec<&str> = clean.split('-').collect();

    if parts.last().is_some_and(|p| *p == "001" || *p == "002") {
        return true;
    }

    for i in 0..parts.len() {
        let cur = parts[i];
        // `-YYYY-MM` or `-YYYY-MM-DD`
        if cur.len() == 4
            && cur.starts_with("20")
            && cur.bytes().all(|b| b.is_ascii_digit())
            && let Some(next) = parts.get(i + 1)
            && is_two_digit_month(next)
        {
            return true;
        }
        // `-MM-YYYY` (e.g. `-05-2026`, `-09-2026`)
        if is_two_digit_month(cur)
            && let Some(next) = parts.get(i + 1)
            && next.len() == 4
            && next.starts_with("20")
            && next.bytes().all(|b| b.is_ascii_digit())
        {
            return true;
        }
        // `-MM-DD` at the end (e.g. `gemini-2.5-flash-preview-04-17` or `-05-20`)
        if i + 1 == parts.len().saturating_sub(1)
            && is_two_digit_month(cur)
            && let Some(day) = parts.get(i + 1)
            && is_two_digit_day(day)
        {
            return true;
        }
        // `-exp-MMDD` or `-preview-MMDD`
        if (cur == "exp" || cur == "preview")
            && let Some(next) = parts.get(i + 1)
            && next.len() == 4
            && next.bytes().all(|b| b.is_ascii_digit())
            && !next.starts_with("20")
        {
            return true;
        }
    }

    false
}

fn is_two_digit_month(s: &str) -> bool {
    s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()) && matches!(s.parse::<u8>(), Ok(1..=12))
}

fn is_two_digit_day(s: &str) -> bool {
    s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()) && matches!(s.parse::<u8>(), Ok(1..=31))
}

/// Extracts `(major, minor)` generation version from identifiers like `gemini-4-carbon`,
/// `gemini-3.8-flash`, `gemini-3.5-flash-lite`, `gemini-2.5-flash`, or `gemma-4-27b-it`.
pub fn parse_generation_version(model_id: &str) -> Option<(u32, u32)> {
    let clean = strip_models_prefix(model_id).to_ascii_lowercase();
    let rest = clean
        .strip_prefix("gemini-")
        .or_else(|| clean.strip_prefix("gemma-"))?;
    let token = rest.split('-').next()?;
    if token.is_empty() {
        return None;
    }
    if let Some((maj_s, min_s)) = token.split_once('.') {
        let maj_digits: String = maj_s.chars().take_while(|c| c.is_ascii_digit()).collect();
        let min_digits: String = min_s.chars().take_while(|c| c.is_ascii_digit()).collect();
        let maj = maj_digits.parse::<u32>().ok()?;
        let min = min_digits.parse::<u32>().ok()?;
        Some((maj, min))
    } else {
        let digits: String = token.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return None;
        }
        let maj = digits.parse::<u32>().ok()?;
        Some((maj, 0))
    }
}

/// Classifies a model into chat/code vs image/audio/embedding/specialized modalities.
pub fn classify_model_modality(
    model_id: &str,
    display_name: &str,
    output_modalities: &[String],
) -> ModelModality {
    let lower_id = strip_models_prefix(model_id).to_ascii_lowercase();
    let lower_name = display_name.to_ascii_lowercase();

    if !output_modalities.is_empty() {
        let has_text = output_modalities
            .iter()
            .any(|m| m.eq_ignore_ascii_case("text"));
        if !has_text {
            if output_modalities
                .iter()
                .any(|m| m.eq_ignore_ascii_case("image"))
            {
                return ModelModality::ImageGeneration;
            }
            if output_modalities
                .iter()
                .any(|m| m.eq_ignore_ascii_case("audio"))
            {
                return ModelModality::AudioSpeech;
            }
        }
    }

    let image_markers = [
        "nano-banana",
        "-image",
        "image-gen",
        "imagen",
        "dall-e",
        "flux",
        "stable-diffusion",
        "midjourney",
        "ideogram",
        "recraft",
        "seedream",
        "veo-",
        "sora",
        "video-",
    ];
    if image_markers
        .iter()
        .any(|m| lower_id.contains(m) || lower_name.contains(m))
    {
        return ModelModality::ImageGeneration;
    }

    let audio_markers = [
        "transcribe",
        "-tts",
        "tts-",
        "whisper",
        "speech",
        "audio",
        "lyria",
        "music",
    ];
    if audio_markers
        .iter()
        .any(|m| lower_id.contains(m) || lower_name.contains(m))
    {
        return ModelModality::AudioSpeech;
    }

    let embed_markers = [
        "embed",
        "rerank",
        "bge-",
        "nomic-embed",
        "mxbai-embed",
        "text-embedding",
    ];
    if embed_markers
        .iter()
        .any(|m| lower_id.contains(m) || lower_name.contains(m))
    {
        return ModelModality::Embedding;
    }

    let specialized_markers = [
        "gemini-omni",
        "robotics-",
        "deep-research-",
        "-customtools",
        "learnlm-",
        "aqa",
        "moderation",
        "shieldgemma",
        "llama-guard",
    ];
    if specialized_markers
        .iter()
        .any(|m| lower_id.contains(m) || lower_name.contains(m))
    {
        return ModelModality::RoboticsOrSpecialized;
    }

    ModelModality::ChatCode
}

/// Parses `GET https://openrouter.ai/api/v1/models` JSON response.
pub fn parse_openrouter_models(payload: &serde_json::Value) -> Vec<DiscoveredModel> {
    let Some(items) = payload.get("data").and_then(|v| v.as_array()) else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(model_id) = item
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let display_name = item
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(model_id)
            .to_string();

        let prompt_price = item
            .get("pricing")
            .and_then(|p| p.get("prompt"))
            .and_then(parse_price_number)
            .unwrap_or(-1.0);
        let completion_price = item
            .get("pricing")
            .and_then(|p| p.get("completion"))
            .and_then(parse_price_number)
            .unwrap_or(-1.0);

        let zero_price = (prompt_price - 0.0).abs() < f64::EPSILON
            && (completion_price - 0.0).abs() < f64::EPSILON
            && prompt_price >= 0.0
            && completion_price >= 0.0;
        let is_free = model_id == "openrouter/free" || model_id.ends_with(":free") || zero_price;

        let pricing = if is_free {
            ModelPricingTier::FreeConfirmed
        } else {
            ModelPricingTier::PaidOnly
        };

        let input_cost_per_m = if prompt_price >= 0.0 {
            prompt_price * 1_000_000.0
        } else {
            0.0
        };
        let output_cost_per_m = if completion_price >= 0.0 {
            completion_price * 1_000_000.0
        } else {
            0.0
        };

        let max_context_tokens = item
            .get("context_length")
            .and_then(|v| v.as_u64())
            .or_else(|| {
                item.get("top_provider")
                    .and_then(|tp| tp.get("context_length"))
                    .and_then(|v| v.as_u64())
            })
            .map(|n| n as usize)
            .filter(|n| *n > 0)
            .unwrap_or(32_768);

        let max_output_tokens = item
            .get("top_provider")
            .and_then(|tp| tp.get("max_completion_tokens"))
            .and_then(|v| v.as_u64())
            .map(|n| n as usize)
            .filter(|n| *n > 0);

        let supported_params = extract_string_array(item.get("supported_parameters"));
        let supports_tools = if model_id == "openrouter/free" && supported_params.is_empty() {
            true
        } else {
            supported_params
                .iter()
                .any(|p| p == "tools" || p == "tool_choice")
        };
        let supports_json_schema = supported_params
            .iter()
            .any(|p| p == "structured_outputs" || p == "response_format");

        let arch = item.get("architecture");
        let input_modalities = extract_string_array(arch.and_then(|a| a.get("input_modalities")));
        let output_modalities = extract_string_array(arch.and_then(|a| a.get("output_modalities")));
        let supports_vision = input_modalities
            .iter()
            .any(|m| m.eq_ignore_ascii_case("image"));

        let modality = classify_model_modality(model_id, &display_name, &output_modalities);
        let is_auto_alias = is_auto_updating_alias(PROVIDER_OPENROUTER, model_id);
        let is_openrouter_free = model_id == "openrouter/free" || model_id.ends_with(":free");
        let is_legacy_or_snapshot =
            !is_auto_alias && !is_openrouter_free && is_dated_snapshot(model_id);

        out.push(DiscoveredModel {
            provider_id: String::from(PROVIDER_OPENROUTER),
            model_id: model_id.to_string(),
            display_name,
            pricing,
            modality,
            is_auto_alias,
            is_legacy_or_snapshot,
            capabilities: ModelCapabilities {
                max_context_tokens,
                effective_tpm_cap: None,
                supports_tools,
                supports_json_schema,
                supports_vision,
            },
            max_output_tokens,
            input_cost_per_m,
            output_cost_per_m,
            verified_free: is_free,
            paid_override_reason: None,
            probe_failure_reason: None,
        });
    }

    normalize_discovered_models(PROVIDER_OPENROUTER, &mut out);
    out
}

/// Parses `GET https://generativelanguage.googleapis.com/v1beta/models` JSON response.
/// Keeps only models supporting `generateContent`, classifies modalities, marks dated snapshots
/// and superseded older generations (`< 3.5` when modern models exist), and applies smart order.
pub fn parse_ai_studio_models(payload: &serde_json::Value) -> Vec<DiscoveredModel> {
    let Some(items) = payload.get("models").and_then(|v| v.as_array()) else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let methods = extract_string_array(item.get("supportedGenerationMethods"));
        if !methods.iter().any(|m| m == "generateContent") {
            continue;
        }

        let Some(raw_name) = item
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let model_id = strip_models_prefix(raw_name).to_string();
        if model_id.is_empty() {
            continue;
        }

        let display_name = item
            .get("displayName")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&model_id)
            .to_string();

        let max_context_tokens = item
            .get("inputTokenLimit")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize)
            .filter(|n| *n > 0)
            .unwrap_or(128_000);

        let max_output_tokens = item
            .get("outputTokenLimit")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize)
            .filter(|n| *n > 0);

        let modality = classify_model_modality(&model_id, &display_name, &[]);
        let is_auto_alias = is_auto_updating_alias(PROVIDER_AI_STUDIO, &model_id);
        let supports_vision = model_id.contains("gemini") && modality == ModelModality::ChatCode;

        out.push(DiscoveredModel {
            provider_id: String::from(PROVIDER_AI_STUDIO),
            model_id,
            display_name,
            pricing: ModelPricingTier::FreeCandidate,
            modality,
            is_auto_alias,
            is_legacy_or_snapshot: false,
            capabilities: ModelCapabilities {
                max_context_tokens,
                effective_tpm_cap: Some(250_000),
                supports_tools: modality == ModelModality::ChatCode,
                supports_json_schema: modality == ModelModality::ChatCode,
                supports_vision,
            },
            max_output_tokens,
            input_cost_per_m: 0.0,
            output_cost_per_m: 0.0,
            verified_free: false,
            paid_override_reason: None,
            probe_failure_reason: None,
        });
    }

    normalize_discovered_models(PROVIDER_AI_STUDIO, &mut out);
    out
}

/// Parses `GET https://api.cerebras.ai/v1/models` JSON response.
pub fn parse_cerebras_models(payload: &serde_json::Value) -> Vec<DiscoveredModel> {
    let Some(items) = payload.get("data").and_then(|v| v.as_array()) else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(model_id) = item
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let display_name = item
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(model_id)
            .to_string();

        let max_context_tokens = item
            .get("context_length")
            .or_else(|| item.get("max_context_length"))
            .and_then(|v| v.as_u64())
            .map(|n| n as usize)
            .filter(|n| *n > 0)
            .unwrap_or(32_768);

        let modality = classify_model_modality(model_id, &display_name, &[]);

        out.push(DiscoveredModel {
            provider_id: String::from(PROVIDER_CEREBRAS),
            model_id: model_id.to_string(),
            display_name,
            pricing: ModelPricingTier::FreeConfirmed,
            modality,
            is_auto_alias: false,
            is_legacy_or_snapshot: is_dated_snapshot(model_id),
            capabilities: ModelCapabilities {
                max_context_tokens,
                effective_tpm_cap: Some(60_000),
                supports_tools: modality == ModelModality::ChatCode,
                supports_json_schema: modality == ModelModality::ChatCode,
                supports_vision: false,
            },
            max_output_tokens: None,
            input_cost_per_m: 0.0,
            output_cost_per_m: 0.0,
            verified_free: true,
            paid_override_reason: None,
            probe_failure_reason: None,
        });
    }

    normalize_discovered_models(PROVIDER_CEREBRAS, &mut out);
    out
}

/// Parses `GET <base_url>/api/tags` JSON response from a local Ollama daemon.
pub fn parse_ollama_tags(payload: &serde_json::Value) -> Vec<DiscoveredModel> {
    let Some(items) = payload.get("models").and_then(|v| v.as_array()) else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(model_id) = item
            .get("name")
            .or_else(|| item.get("model"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let display_name = model_id.to_string();
        let modality = classify_model_modality(model_id, &display_name, &[]);

        out.push(DiscoveredModel {
            provider_id: String::from(PROVIDER_OLLAMA),
            model_id: model_id.to_string(),
            display_name,
            pricing: ModelPricingTier::FreeConfirmed,
            modality,
            is_auto_alias: false,
            is_legacy_or_snapshot: false,
            capabilities: ModelCapabilities {
                max_context_tokens: 32_768,
                effective_tpm_cap: None,
                supports_tools: modality == ModelModality::ChatCode,
                supports_json_schema: false,
                supports_vision: model_id.contains("vision") || model_id.contains("-vl"),
            },
            max_output_tokens: None,
            input_cost_per_m: 0.0,
            output_cost_per_m: 0.0,
            verified_free: true,
            paid_override_reason: None,
            probe_failure_reason: None,
        });
    }

    normalize_discovered_models(PROVIDER_OLLAMA, &mut out);
    out
}

/// Re-classifies modality, alias status, dated/legacy generations (including `gemma-3*`/`3n`
/// when `gemma-4*` or modern `gemini-*` exist), and applies smart non-alphabetical ordering.
/// Must be run both on fresh API parses and when reading cached catalogs from SQLite/UI.
pub fn normalize_discovered_models(provider_id: &str, models: &mut [DiscoveredModel]) {
    for m in models.iter_mut() {
        if m.modality == ModelModality::ChatCode {
            m.modality = classify_model_modality(&m.model_id, &m.display_name, &[]);
        }
        m.is_auto_alias = is_auto_updating_alias(provider_id, &m.model_id);
        if m.pricing == ModelPricingTier::PaidOnly {
            m.verified_free = false;
        }
        if m.probe_failure_reason.is_some() {
            m.verified_free = false;
        }
    }

    if provider_id == PROVIDER_AI_STUDIO {
        let has_modern_gemini = models.iter().any(|m| {
            m.modality == ModelModality::ChatCode
                && (m.is_auto_alias
                    || (strip_models_prefix(&m.model_id).starts_with("gemini-")
                        && !is_dated_snapshot(&m.model_id)
                        && parse_generation_version(&m.model_id).is_some_and(|v| v >= (3, 5))))
        });
        let has_modern_gemma = models.iter().any(|m| {
            m.modality == ModelModality::ChatCode
                && strip_models_prefix(&m.model_id).starts_with("gemma-")
                && !is_dated_snapshot(&m.model_id)
                && parse_generation_version(&m.model_id).is_some_and(|v| v >= (4, 0))
        });

        for m in models.iter_mut() {
            if m.is_auto_alias {
                m.is_legacy_or_snapshot = false;
                continue;
            }
            let clean = strip_models_prefix(&m.model_id).to_ascii_lowercase();
            let dated = is_dated_snapshot(&m.model_id);
            let legacy_gemini = has_modern_gemini
                && clean.starts_with("gemini-")
                && parse_generation_version(&m.model_id).is_some_and(|v| v < (3, 5));
            let legacy_gemma = (has_modern_gemma || has_modern_gemini)
                && clean.starts_with("gemma-")
                && parse_generation_version(&m.model_id).is_some_and(|v| v < (4, 0));
            m.is_legacy_or_snapshot = dated || legacy_gemini || legacy_gemma;
        }
    } else if provider_id == PROVIDER_OPENROUTER {
        for m in models.iter_mut() {
            let is_openrouter_free =
                m.model_id == "openrouter/free" || m.model_id.ends_with(":free");
            m.is_legacy_or_snapshot =
                !m.is_auto_alias && !is_openrouter_free && is_dated_snapshot(&m.model_id);
        }
    } else {
        for m in models.iter_mut() {
            m.is_legacy_or_snapshot = !m.is_auto_alias && is_dated_snapshot(&m.model_id);
        }
    }

    sort_discovered_models(models);
}

/// Filters discovered models according to [`ModelFilterOptions`].
pub fn filter_models<'a>(
    models: &'a [DiscoveredModel],
    filter: &ModelFilterOptions,
) -> Vec<&'a DiscoveredModel> {
    models
        .iter()
        .filter(|m| {
            !filter.chat_code_only
                || (m.modality == ModelModality::ChatCode && !m.is_legacy_or_snapshot)
        })
        .filter(|m| !filter.free_only || m.pricing != ModelPricingTier::PaidOnly)
        .collect()
}

/// Intelligent non-alphabetical ordering:
/// 1. Current Chat/Code models first (`!is_legacy_or_snapshot && ChatCode`)
/// 2. Recommended auto-updating chat aliases (`gemini-flash-latest`, `gemini-flash-lite-latest`, `gemini-pro-latest`, `openrouter/free`)
/// 3. Free tiers before PaidOnly
/// 4. Family & descending generation (`gemini-4-*` -> `gemini-3.8-*` -> `gemini-3.5-*` -> `gemma-4-*`)
pub fn sort_discovered_models(models: &mut [DiscoveredModel]) {
    models.sort_by(|a, b| {
        let a_non_chat = a.modality != ModelModality::ChatCode;
        let b_non_chat = b.modality != ModelModality::ChatCode;
        let a_legacy = a.is_legacy_or_snapshot;
        let b_legacy = b.is_legacy_or_snapshot;
        let a_paid = a.pricing == ModelPricingTier::PaidOnly;
        let b_paid = b.pricing == ModelPricingTier::PaidOnly;
        let a_degraded = a.probe_failure_reason.is_some();
        let b_degraded = b.probe_failure_reason.is_some();
        let a_unverified = !(a.verified_free && !a_degraded && !a_paid);
        let b_unverified = !(b.verified_free && !b_degraded && !b_paid);
        let a_alias_rank = recommended_alias_rank(&a.provider_id, &a.model_id);
        let b_alias_rank = recommended_alias_rank(&b.provider_id, &b.model_id);

        a_non_chat
            .cmp(&b_non_chat)
            .then_with(|| a_legacy.cmp(&b_legacy))
            .then_with(|| a_paid.cmp(&b_paid))
            .then_with(|| a_degraded.cmp(&b_degraded))
            .then_with(|| a_unverified.cmp(&b_unverified))
            .then_with(|| a_alias_rank.cmp(&b_alias_rank))
            .then_with(|| a.pricing.cmp(&b.pricing))
            .then_with(|| family_rank(&a.model_id).cmp(&family_rank(&b.model_id)))
            .then_with(|| {
                parse_generation_version(&b.model_id).cmp(&parse_generation_version(&a.model_id))
            })
            .then_with(|| stability_rank(&a.model_id).cmp(&stability_rank(&b.model_id)))
            .then_with(|| {
                b.capabilities
                    .max_context_tokens
                    .cmp(&a.capabilities.max_context_tokens)
            })
            .then_with(|| a.model_id.cmp(&b.model_id))
    });
}

fn family_rank(model_id: &str) -> u8 {
    let lower = strip_models_prefix(model_id).to_ascii_lowercase();
    if lower.starts_with("gemini-") {
        0
    } else if lower.starts_with("gemma-") {
        1
    } else if lower.contains("antigravity") {
        3
    } else {
        2
    }
}

fn stability_rank(model_id: &str) -> u8 {
    let lower = model_id.to_ascii_lowercase();
    if lower.contains("preview") || lower.contains("exp") {
        1
    } else {
        0
    }
}

/// Classification outcome of a lightweight per-key free-tier probe (`max_tokens: 1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelProbeStatus {
    /// Confirmed `200 OK` within 20 s without billing/embedded error.
    VerifiedFree,
    /// Requires a paid plan / credits or has `limit: 0` on free tier.
    PaidOnly { reason: String },
    /// Failed probe or runtime (`Timeout 20s`, `429`, `5xx`, `400 Solo tools`, etc.):
    /// moved to the bottom with `✕` and excluded from `Combo Auto` until manual refresh.
    Degraded { short_tag: String, reason: String },
    /// Network/auth config error (`401`, missing key); preserve neutral state without downgrading.
    Inconclusive { reason: String },
}

/// Detects HTTP 400 / embedded errors indicating a model requires non-empty `tools` and cannot handle plain chat.
pub fn is_tools_only_chat_error(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    (lower.contains("tool") || lower.contains("function_call"))
        && (lower.contains("non-empty")
            || lower.contains("must provide")
            || lower.contains("required")
            || lower.contains("empty")
            || lower.contains("toolcall")
            || lower.contains("not support plain chat")
            || lower.contains("only supports tool"))
}

/// Extracts clean `error.message` (or nested `metadata.raw` message) from upstream JSON error payloads,
/// stripping raw JSON braces and sensitive/noisy metadata like `user_id`.
pub fn sanitize_provider_error_text(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::from(fallback);
    }

    let json_slice = trimmed
        .find('{')
        .and_then(|start| trimmed.rfind('}').map(|end| (start, end)))
        .filter(|(s, e)| e >= s)
        .map(|(s, e)| &trimmed[s..=e]);

    let extracted = json_slice
        .and_then(|js| serde_json::from_str::<serde_json::Value>(js).ok())
        .and_then(|val| extract_clean_json_error_message(&val))
        .unwrap_or_else(|| trimmed.to_string());

    let stripped = strip_user_id_fragments(&extracted);
    let clean = stripped.trim();
    if clean.is_empty() {
        String::from(fallback)
    } else {
        clean.chars().take(180).collect()
    }
}

fn extract_clean_json_error_message(val: &serde_json::Value) -> Option<String> {
    if let Some(err) = val.get("error") {
        if let Some(msg) = err.as_str() {
            return Some(msg.to_string());
        }
        let top_msg = err
            .get("message")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if let Some(raw_meta) = err
            .get("metadata")
            .and_then(|m| m.get("raw"))
            .and_then(|r| r.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Ok(inner_json) = serde_json::from_str::<serde_json::Value>(raw_meta)
                && let Some(inner_msg) = extract_clean_json_error_message(&inner_json)
            {
                return Some(inner_msg);
            }
            if top_msg.is_none_or(|m| m.eq_ignore_ascii_case("Provider returned error")) {
                return Some(raw_meta.to_string());
            }
        }

        if let Some(msg) = top_msg {
            return Some(msg.to_string());
        }
    }

    val.get("message")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn strip_user_id_fragments(input: &str) -> String {
    let mut out = input.replace(['\r', '\n'], " ");
    for marker in ["\"user_id\"", "user_id"] {
        while let Some(idx) = out.to_ascii_lowercase().find(marker) {
            let before = out[..idx].trim_end_matches([' ', ',', ';', '|', '"']);
            let after_marker = &out[idx + marker.len()..];
            let rest = after_marker
                .trim_start_matches([':', '=', ' ', '"'])
                .split_once([',', '}', ']', ';'])
                .map(|(_, tail)| tail.trim_start())
                .unwrap_or("");
            out = if before.is_empty() {
                rest.to_string()
            } else if rest.is_empty() {
                before.to_string()
            } else {
                format!("{before} {rest}")
            };
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Classifies a lightweight verification probe (`max_tokens: 1` / `maxOutputTokens: 1`, <= 20 s).
pub fn classify_probe_response(status: u16, body: &str) -> ModelProbeStatus {
    let clean = sanitize_provider_error_text(body, &format!("HTTP {status}"));

    if status == 200 {
        if let Some(reason) = is_quota_zero_or_paid_only_error(200, body) {
            return ModelProbeStatus::PaidOnly { reason };
        }
        if let Some((_code, err_msg)) = crate::router::detect_embedded_200_error(
            &serde_json::from_str(body).unwrap_or(serde_json::Value::Null),
        ) {
            let sanitized = sanitize_provider_error_text(&err_msg, &err_msg);
            let short_tag = if is_tools_only_chat_error(&sanitized) {
                String::from("Solo tools")
            } else {
                String::from("Error")
            };
            return ModelProbeStatus::Degraded {
                short_tag,
                reason: sanitized,
            };
        }
        return ModelProbeStatus::VerifiedFree;
    }

    if let Some(reason) = is_quota_zero_or_paid_only_error(status, body) {
        return ModelProbeStatus::PaidOnly { reason };
    }

    if status == 429 {
        return ModelProbeStatus::Degraded {
            short_tag: String::from("429"),
            reason: sanitize_provider_error_text(body, "Límite temporal HTTP 429"),
        };
    }

    if status == 408 {
        return ModelProbeStatus::Degraded {
            short_tag: String::from("Timeout 20s"),
            reason: clean,
        };
    }

    if status == 400 || status == 422 {
        let short_tag = if status == 400 && is_tools_only_chat_error(body) {
            String::from("Solo tools")
        } else {
            String::from("Error")
        };
        return ModelProbeStatus::Degraded {
            short_tag,
            reason: clean,
        };
    }

    if status == 404 || is_model_retired_or_not_found(status, body) {
        return ModelProbeStatus::Degraded {
            short_tag: String::from("Error"),
            reason: clean,
        };
    }

    let lower = body.to_ascii_lowercase();
    if status == 403 {
        if lower.contains("api key not valid") || lower.contains("api_key_invalid") {
            return ModelProbeStatus::Inconclusive {
                reason: truncate_reason(&clean, "HTTP 403: API key inválida"),
            };
        }
        return ModelProbeStatus::PaidOnly {
            reason: truncate_reason(
                &clean,
                "HTTP 403: modelo restringido o requiere plan de pago",
            ),
        };
    }

    if status >= 500 {
        return ModelProbeStatus::Degraded {
            short_tag: String::from("Error"),
            reason: clean,
        };
    }

    ModelProbeStatus::Inconclusive {
        reason: truncate_reason(&clean, &format!("HTTP {status}")),
    }
}

/// Detects billing-required / zero free-tier quota responses (`limit: 0`, `402`, `403 billing`, etc.).
///
/// Avoids false positives on regular `429` rate limits (`limit: 15`) or `401 invalid_api_key`.
pub fn is_quota_zero_or_paid_only_error(status: u16, body: &str) -> Option<String> {
    let lower = body.to_ascii_lowercase();

    if status == 402 {
        return Some(truncate_reason(
            body,
            "HTTP 402: el modelo requiere créditos o plan de pago",
        ));
    }

    let has_limit_zero = lower.contains("limit: 0") || lower.contains("limit:0");
    let has_billing_phrase = lower.contains("billing required")
        || lower.contains("enable billing")
        || lower.contains("billing must be enabled")
        || lower.contains("payment required")
        || lower.contains("insufficient credits")
        || lower.contains("credit balance is too low")
        || lower.contains("paid tier")
        || lower.contains("only available on paid")
        || lower.contains("requires a paid")
        || lower.contains("upgrade your plan");
    let has_free_tier_disabled = lower.contains("free tier")
        && (lower.contains("not available")
            || lower.contains("not supported")
            || lower.contains("disabled")
            || lower.contains("quota is 0"));

    if has_limit_zero || has_billing_phrase || has_free_tier_disabled {
        return Some(truncate_reason(
            body,
            "Cuota gratuita 0 o modelo exclusivo de pago",
        ));
    }

    if status == 403
        && (lower.contains("billing")
            || lower.contains("paid")
            || lower.contains("quota")
            || lower.contains("tier")
            || lower.contains("plan"))
    {
        return Some(truncate_reason(
            body,
            "HTTP 403: acceso restringido a plan de pago",
        ));
    }

    None
}

/// Detects HTTP 404 or upstream model retirement/not-found errors.
pub fn is_model_retired_or_not_found(status: u16, body: &str) -> bool {
    if status == 404 {
        return true;
    }
    let lower = body.to_ascii_lowercase();
    lower.contains("model_not_found")
        || lower.contains("is not found for api version")
        || lower.contains("has been deprecated")
        || lower.contains("no longer available")
        || (lower.contains("model") && lower.contains("retired"))
        || (lower.contains("model") && lower.contains("does not exist"))
}

/// Audits a combo against discovered provider snapshots and suggests active free replacements
/// whenever a candidate model was retired or moved to `PaidOnly`.
pub fn check_combo_health(
    combo: &ComboConfig,
    snapshots: &[ProviderCatalogSnapshot],
) -> Vec<ComboSubstitutionWarning> {
    let mut warnings = Vec::new();
    let free_filter = ModelFilterOptions::default();

    for cand in &combo.candidates {
        let Some(snap) = snapshots
            .iter()
            .find(|s| s.provider_id == cand.key.provider_id)
        else {
            continue;
        };

        if snap.source == CatalogSource::Empty || snap.models.is_empty() {
            continue;
        }

        let found = snap.models.iter().find(|m| m.model_id == cand.key.model_id);

        let issue = match found {
            None => Some(format!(
                "El modelo '{}' ya no está activo en {}",
                cand.key.model_id, cand.key.provider_id
            )),
            Some(m) if m.pricing == ModelPricingTier::PaidOnly => Some(format!(
                "El modelo '{}' ahora requiere plan de pago en {}",
                cand.key.model_id, cand.key.provider_id
            )),
            Some(_) => None,
        };

        let Some(reason) = issue else {
            continue;
        };

        let candidates = filter_models(&snap.models, &free_filter);
        let replacement = candidates
            .iter()
            .copied()
            .find(|m| m.is_auto_alias && m.capabilities.supports_tools)
            .or_else(|| {
                candidates
                    .iter()
                    .copied()
                    .find(|m| m.capabilities.supports_tools)
            })
            .or_else(|| candidates.first().copied());

        if let Some(best) = replacement {
            warnings.push(ComboSubstitutionWarning {
                combo_id: combo.id.clone(),
                provider_id: cand.key.provider_id.clone(),
                old_model_id: cand.key.model_id.clone(),
                suggested_model_id: best.model_id.clone(),
                reason,
            });
        }
    }

    warnings
}

/// Applies suggested substitutions to `combo` and updates capabilities from `snapshots`.
pub fn apply_combo_substitutions(
    combo: &mut ComboConfig,
    warnings: &[ComboSubstitutionWarning],
    snapshots: &[ProviderCatalogSnapshot],
) -> usize {
    let mut applied = 0usize;
    for warning in warnings {
        if warning.combo_id != combo.id {
            continue;
        }
        let replacement_caps = snapshots
            .iter()
            .find(|s| s.provider_id == warning.provider_id)
            .and_then(|s| {
                s.models
                    .iter()
                    .find(|m| m.model_id == warning.suggested_model_id)
            })
            .map(|m| m.capabilities.clone());

        for cand in &mut combo.candidates {
            if cand.key.provider_id == warning.provider_id
                && cand.key.model_id == warning.old_model_id
            {
                cand.key.model_id = warning.suggested_model_id.clone();
                if let Some(ref caps) = replacement_caps {
                    cand.capabilities = caps.clone();
                }
                applied += 1;
            }
        }
    }
    applied
}

/// Formats a compact human-readable relative age label (`hace 5 min` / `5m ago`).
pub fn format_relative_age(updated_at_ms: i64, now_ms: i64, is_es: bool) -> String {
    if updated_at_ms <= 0 {
        return String::from(if is_es {
            "sin sincronizar"
        } else {
            "not synced"
        });
    }
    let elapsed_secs = now_ms.saturating_sub(updated_at_ms) / 1_000;
    if elapsed_secs < 60 {
        String::from(if is_es { "hace < 1 min" } else { "< 1m ago" })
    } else if elapsed_secs < 3_600 {
        let mins = elapsed_secs / 60;
        if is_es {
            format!("hace {mins} min")
        } else {
            format!("{mins}m ago")
        }
    } else if elapsed_secs < 86_400 {
        let hours = elapsed_secs / 3_600;
        if is_es {
            format!("hace {hours} h")
        } else {
            format!("{hours}h ago")
        }
    } else {
        let days = elapsed_secs / 86_400;
        if is_es {
            format!("hace {days} d")
        } else {
            format!("{days}d ago")
        }
    }
}

fn strip_models_prefix(raw: &str) -> &str {
    raw.strip_prefix("models/").unwrap_or(raw)
}

fn parse_price_number(val: &serde_json::Value) -> Option<f64> {
    if let Some(n) = val.as_f64() {
        return Some(n);
    }
    if let Some(s) = val.as_str() {
        return s.trim().parse::<f64>().ok();
    }
    None
}

fn extract_string_array(val: Option<&serde_json::Value>) -> Vec<String> {
    val.and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn truncate_reason(raw: &str, fallback: &str) -> String {
    let clean = raw.trim();
    if clean.is_empty() {
        String::from(fallback)
    } else {
        clean.chars().take(180).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::{CandidateKey, ComboCandidate};
    use serde_json::json;

    #[test]
    fn openrouter_parser_detects_pricing_zero_and_filters_paid_by_default() {
        let payload = json!({
            "data": [
                {
                    "id": "openrouter/free",
                    "name": "Free Models Router",
                    "context_length": 200000,
                    "pricing": { "prompt": "0", "completion": "0" },
                    "supported_parameters": ["tools", "structured_outputs"],
                    "architecture": { "input_modalities": ["text"], "output_modalities": ["text"] }
                },
                {
                    "id": "qwen/qwen3-coder:free",
                    "name": "Qwen 3 Coder (free)",
                    "context_length": 262144,
                    "pricing": { "prompt": "0.000000", "completion": "0.0" },
                    "supported_parameters": ["tools"],
                    "architecture": { "input_modalities": ["text"], "output_modalities": ["text"] }
                },
                {
                    "id": "anthropic/claude-opus-4",
                    "name": "Claude Opus 4",
                    "context_length": 200000,
                    "pricing": { "prompt": "0.000015", "completion": "0.000075" },
                    "supported_parameters": ["tools"],
                    "architecture": { "input_modalities": ["text", "image"], "output_modalities": ["text"] }
                },
                {
                    "id": "black-forest-labs/flux-pro",
                    "name": "FLUX Pro",
                    "context_length": 4096,
                    "pricing": { "prompt": "0", "completion": "0" },
                    "architecture": { "input_modalities": ["text"], "output_modalities": ["image"] }
                }
            ]
        });

        let parsed = parse_openrouter_models(&payload);
        assert_eq!(parsed.len(), 4);

        let default_filtered = filter_models(&parsed, &ModelFilterOptions::default());
        let ids: Vec<&str> = default_filtered
            .iter()
            .map(|m| m.model_id.as_str())
            .collect();
        assert_eq!(ids, vec!["openrouter/free", "qwen/qwen3-coder:free"]);
        assert!(default_filtered[0].is_auto_alias);
        assert!(default_filtered[1].capabilities.supports_tools);
        assert_eq!(default_filtered[1].capabilities.max_context_tokens, 262_144);

        let all_chat_including_paid = filter_models(
            &parsed,
            &ModelFilterOptions {
                free_only: false,
                chat_code_only: true,
            },
        );
        assert_eq!(all_chat_including_paid.len(), 3);
        assert!(
            all_chat_including_paid
                .iter()
                .any(|m| m.model_id == "anthropic/claude-opus-4"
                    && m.pricing == ModelPricingTier::PaidOnly)
        );
    }

    #[test]
    fn ai_studio_parser_hides_legacy_dated_specialized_and_orders_smartly() {
        let payload = json!({
            "models": [
                {
                    "name": "models/antigravity-preview-latest",
                    "displayName": "Antigravity Preview Latest",
                    "inputTokenLimit": 1048576,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-2.5-flash",
                    "displayName": "Gemini 2.5 Flash",
                    "inputTokenLimit": 1048576,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-3-flash-preview",
                    "displayName": "Gemini 3 Flash Preview",
                    "inputTokenLimit": 1048576,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-3.1-pro-preview",
                    "displayName": "Gemini 3.1 Pro Preview",
                    "inputTokenLimit": 1048576,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-3.8-flash-05-2026",
                    "displayName": "Gemini 3.8 Flash 05-2026",
                    "inputTokenLimit": 1048576,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-3.5-flash-lite",
                    "displayName": "Gemini 3.5 Flash-Lite",
                    "inputTokenLimit": 1048576,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-3.8-flash",
                    "displayName": "Gemini 3.8 Flash",
                    "inputTokenLimit": 1048576,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-4-carbon",
                    "displayName": "Gemini 4 Carbon",
                    "inputTokenLimit": 2000000,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemma-4-27b-it",
                    "displayName": "Gemma 4 27B IT",
                    "inputTokenLimit": 131072,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-pro-latest",
                    "displayName": "Gemini Pro Latest",
                    "inputTokenLimit": 1048576,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-flash-lite-latest",
                    "displayName": "Gemini Flash-Lite Latest",
                    "inputTokenLimit": 1048576,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-flash-latest",
                    "displayName": "Gemini Flash Latest",
                    "inputTokenLimit": 1048576,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/deep-research-pro-preview-12-2025",
                    "displayName": "Deep Research Pro",
                    "inputTokenLimit": 131072,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-3.1-pro-preview-customtools",
                    "displayName": "Gemini 3.1 CustomTools",
                    "inputTokenLimit": 131072,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/nano-banana-pro-preview",
                    "displayName": "Nano Banana Pro",
                    "inputTokenLimit": 32768,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-3-transcribe",
                    "displayName": "Gemini Transcribe",
                    "inputTokenLimit": 32768,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/robotics-er-1.5-preview",
                    "displayName": "Robotics ER 1.5",
                    "inputTokenLimit": 32768,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-embedding-001",
                    "displayName": "Gemini Embedding",
                    "inputTokenLimit": 2048,
                    "supportedGenerationMethods": ["embedContent"]
                }
            ]
        });

        let parsed = parse_ai_studio_models(&payload);
        // `gemini-embedding-001` does not support `generateContent` so it is excluded immediately.
        assert_eq!(parsed.len(), 17);

        let chat_only = filter_models(&parsed, &ModelFilterOptions::default());
        let ids: Vec<&str> = chat_only.iter().map(|m| m.model_id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "gemini-flash-latest",
                "gemini-flash-lite-latest",
                "gemini-pro-latest",
                "gemini-4-carbon",
                "gemini-3.8-flash",
                "gemini-3.5-flash-lite",
                "gemma-4-27b-it",
                "antigravity-preview-latest",
            ]
        );
        assert!(chat_only[0].is_auto_alias);
        assert!(!chat_only.last().expect("antigravity").is_auto_alias);
        assert!(!ids.contains(&"gemini-2.5-flash"));
        assert!(!ids.contains(&"gemini-3-flash-preview"));
        assert!(!ids.contains(&"gemini-3.1-pro-preview"));
        assert!(!ids.contains(&"gemini-3.8-flash-05-2026"));
        assert!(!ids.contains(&"deep-research-pro-preview-12-2025"));
        assert!(!ids.contains(&"gemini-3.1-pro-preview-customtools"));
        assert!(!ids.contains(&"nano-banana-pro-preview"));
        assert!(!ids.contains(&"gemini-3-transcribe"));
        assert!(!ids.contains(&"robotics-er-1.5-preview"));

        // Advanced filter reveals legacy, dated snapshots, and non-chat models when requested.
        let show_all = filter_models(
            &parsed,
            &ModelFilterOptions {
                free_only: true,
                chat_code_only: false,
            },
        );
        assert_eq!(show_all.len(), 17);
    }

    #[test]
    fn quota_zero_detector_identifies_paid_only_without_false_positives() {
        let ai_studio_paid_429 = r#"{"error":{"code":429,"message":"Quota exceeded for metric: generativelanguage.googleapis.com/generate_content_free_tier_requests, limit: 0, model: gemini-4-carbon"}}"#;
        assert!(is_quota_zero_or_paid_only_error(429, ai_studio_paid_429).is_some());
        assert!(is_quota_zero_or_paid_only_error(402, "Payment Required").is_some());
        assert!(
            is_quota_zero_or_paid_only_error(403, "Enable billing to use this model").is_some()
        );

        let normal_429 = r#"{"error":{"code":429,"message":"Rate limit exceeded, limit: 15 requests per minute"}}"#;
        assert!(is_quota_zero_or_paid_only_error(429, normal_429).is_none());
        assert!(is_quota_zero_or_paid_only_error(403, "API key not valid").is_none());
    }

    #[test]
    fn combo_health_flags_retired_or_paid_models_and_substitutes_active_free_alias() {
        let mut combo = ComboConfig {
            candidates: vec![ComboCandidate {
                key: CandidateKey {
                    provider_id: String::from(PROVIDER_AI_STUDIO),
                    model_id: String::from("gemini-2.5-flash"),
                    account_id: String::from("default"),
                },
                tier: 1,
                weight: 100,
                capabilities: ModelCapabilities {
                    max_context_tokens: 128_000,
                    effective_tpm_cap: None,
                    supports_tools: true,
                    supports_json_schema: true,
                    supports_vision: false,
                },
            }],
            ..Default::default()
        };

        let snapshot = ProviderCatalogSnapshot {
            provider_id: String::from(PROVIDER_AI_STUDIO),
            models: parse_ai_studio_models(&json!({
                "models": [
                    {
                        "name": "models/gemini-flash-latest",
                        "displayName": "Gemini Flash Latest",
                        "inputTokenLimit": 1048576,
                        "outputTokenLimit": 65536,
                        "supportedGenerationMethods": ["generateContent"]
                    },
                    {
                        "name": "models/gemini-3.8-flash",
                        "displayName": "Gemini 3.8 Flash",
                        "inputTokenLimit": 1048576,
                        "outputTokenLimit": 65536,
                        "supportedGenerationMethods": ["generateContent"]
                    }
                ]
            })),
            updated_at_ms: 1_000,
            source: CatalogSource::Live,
            stale: false,
            last_error: None,
        };

        let warnings = check_combo_health(&combo, std::slice::from_ref(&snapshot));
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].old_model_id, "gemini-2.5-flash");
        assert_eq!(warnings[0].suggested_model_id, "gemini-flash-latest");

        let changed = apply_combo_substitutions(&mut combo, &warnings, &[snapshot]);
        assert_eq!(changed, 1);
        assert_eq!(combo.candidates[0].key.model_id, "gemini-flash-latest");
        assert_eq!(
            combo.candidates[0].capabilities.max_context_tokens,
            1_048_576
        );
    }

    #[test]
    fn cerebras_and_ollama_parsers_exclude_embeddings_by_default() {
        let cerebras_payload = json!({
            "data": [
                { "id": "qwen-3-32b", "context_length": 65536 },
                { "id": "llama-3.3-70b", "context_length": 131072 }
            ]
        });
        let cerebras_models = parse_cerebras_models(&cerebras_payload);
        assert_eq!(cerebras_models.len(), 2);
        assert_eq!(cerebras_models[0].model_id, "llama-3.3-70b");
        assert_eq!(
            cerebras_models[0].capabilities.effective_tpm_cap,
            Some(60_000)
        );

        let ollama_payload = json!({
            "models": [
                { "name": "qwen2.5-coder:7b" },
                { "name": "nomic-embed-text:latest" }
            ]
        });
        let ollama_models = parse_ollama_tags(&ollama_payload);
        assert_eq!(ollama_models.len(), 2);
        let filtered = filter_models(&ollama_models, &ModelFilterOptions::default());
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].model_id, "qwen2.5-coder:7b");
    }

    #[test]
    fn normalize_reclassifies_legacy_cached_alphabetical_list_and_sorts_smartly() {
        let mk_old_row = |model_id: &str| DiscoveredModel {
            provider_id: String::from(PROVIDER_AI_STUDIO),
            model_id: model_id.to_string(),
            display_name: model_id.to_string(),
            pricing: ModelPricingTier::FreeCandidate,
            modality: ModelModality::ChatCode,
            is_auto_alias: model_id == "antigravity-preview-latest",
            is_legacy_or_snapshot: false,
            capabilities: ModelCapabilities {
                max_context_tokens: 1_000_000,
                effective_tpm_cap: None,
                supports_tools: true,
                supports_json_schema: true,
                supports_vision: true,
            },
            max_output_tokens: None,
            input_cost_per_m: 0.0,
            output_cost_per_m: 0.0,
            verified_free: false,
            paid_override_reason: None,
            probe_failure_reason: None,
        };

        let mut stale_alphabetical = vec![
            mk_old_row("antigravity-preview-latest"),
            mk_old_row("deep-research-pro-preview-12-2025"),
            mk_old_row("gemini-2.5-flash"),
            mk_old_row("gemini-3.1-pro-preview-customtools"),
            mk_old_row("gemini-3.8-flash"),
            mk_old_row("gemini-flash-latest"),
            mk_old_row("gemma-3n-e4b-it"),
            mk_old_row("gemma-4-27b-it"),
        ];

        normalize_discovered_models(PROVIDER_AI_STUDIO, &mut stale_alphabetical);
        let visible: Vec<&str> = filter_models(&stale_alphabetical, &ModelFilterOptions::default())
            .into_iter()
            .map(|m| m.model_id.as_str())
            .collect();
        assert_eq!(
            visible,
            vec![
                "gemini-flash-latest",
                "gemini-3.8-flash",
                "gemma-4-27b-it",
                "antigravity-preview-latest",
            ]
        );
        assert!(!visible.contains(&"gemini-2.5-flash"));
        assert!(!visible.contains(&"gemma-3n-e4b-it"));
        assert!(!visible.contains(&"deep-research-pro-preview-12-2025"));
        assert!(!visible.contains(&"gemini-3.1-pro-preview-customtools"));
    }

    #[test]
    fn classify_probe_response_distinguishes_verified_paid_degraded_and_sanitizes_json() {
        assert_eq!(
            classify_probe_response(200, r#"{"candidates":[]}"#),
            ModelProbeStatus::VerifiedFree
        );
        // 429 with rate limit > 0 now degrades the model to the bottom (`✕ 429`).
        assert!(matches!(
            classify_probe_response(
                429,
                r#"{"error":{"code":429,"message":"Rate limit exceeded, limit: 15"}}"#
            ),
            ModelProbeStatus::Degraded { ref short_tag, .. } if short_tag == "429"
        ));
        // 400 incompatible with plain chat (e.g. scaledown/toolcall requiring non-empty tools) -> Solo tools.
        assert!(matches!(
            classify_probe_response(
                400,
                r#"{"error":{"message":"scaledown/toolcall requires non-empty tools","user_id":"usr_secret_123"}}"#
            ),
            ModelProbeStatus::Degraded { ref short_tag, ref reason }
                if short_tag == "Solo tools" && !reason.contains("user_id") && !reason.contains('{')
        ));
        // 429 with limit: 0 is paid-only.
        assert!(matches!(
            classify_probe_response(
                429,
                r#"{"error":{"code":429,"message":"free_tier_requests, limit: 0"}}"#
            ),
            ModelProbeStatus::PaidOnly { .. }
        ));
        assert!(matches!(
            classify_probe_response(402, "Payment required"),
            ModelProbeStatus::PaidOnly { .. }
        ));
        assert!(matches!(
            classify_probe_response(403, "Enable billing for this model"),
            ModelProbeStatus::PaidOnly { .. }
        ));
        // Invalid API key / 401 must be Inconclusive, never wrongly marked PaidOnly.
        assert!(matches!(
            classify_probe_response(403, r#"{"error":{"message":"API key not valid"}}"#),
            ModelProbeStatus::Inconclusive { .. }
        ));
        assert!(matches!(
            classify_probe_response(401, "Missing API key"),
            ModelProbeStatus::Inconclusive { .. }
        ));
        assert!(matches!(
            classify_probe_response(503, "Service unavailable"),
            ModelProbeStatus::Degraded { ref short_tag, .. } if short_tag == "Error"
        ));

        let sanitized = sanitize_provider_error_text(
            r#"{"error":{"message":"Upstream rate limit reached","metadata":{"user_id":"user_xyz","provider_name":"OpenRouter"}}}"#,
            "fallback",
        );
        assert_eq!(sanitized, "Upstream rate limit reached");
        assert!(!sanitized.contains("user_id"));
        assert!(!sanitized.contains('{'));
    }

    #[test]
    fn gemini_omni_models_are_classified_as_specialized_and_filtered_out_of_chat_by_default() {
        let payload = json!({
            "models": [
                {
                    "name": "models/gemini-flash-latest",
                    "displayName": "Gemini Flash Latest",
                    "inputTokenLimit": 1048576,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-omni-1.2-flash",
                    "displayName": "Gemini Omni 1.2 Flash",
                    "inputTokenLimit": 1048576,
                    "supportedGenerationMethods": ["generateContent"]
                }
            ]
        });
        let parsed = parse_ai_studio_models(&payload);
        assert_eq!(parsed.len(), 2);
        let omni = parsed
            .iter()
            .find(|m| m.model_id == "gemini-omni-1.2-flash")
            .expect("omni model parsed");
        assert_eq!(omni.modality, ModelModality::RoboticsOrSpecialized);

        let default_visible = filter_models(&parsed, &ModelFilterOptions::default());
        assert_eq!(default_visible.len(), 1);
        assert_eq!(default_visible[0].model_id, "gemini-flash-latest");

        let with_non_chat = filter_models(
            &parsed,
            &ModelFilterOptions {
                free_only: true,
                chat_code_only: false,
            },
        );
        assert_eq!(with_non_chat.len(), 2);
    }
}
