//! Decoupled `models.dev`-style catalog with 100% offline embedded snapshot (`schema_version: 1`).

use std::fs;

use arccode_core::guard::{ModelCapabilities, ModelCatalogEntry};
use arccode_core::router::{
    CandidateKey, ComboCandidate, ComboConfig, OnAllFailed, OnCapabilityMismatch, TimeoutConfig,
};
use arccode_core::schema::SCHEMA_VERSION_V1;
use arccode_storage::AppPaths;
use serde::{Deserialize, Serialize};

/// Versioned model & combo catalog loadable offline or overridden via `config_dir/models-catalog.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogDocument {
    pub schema_version: u32,
    pub models: Vec<ModelCatalogEntry>,
    pub default_combos: Vec<ComboConfig>,
}

/// Embedded offline snapshot guaranteeing ARCcode boots and routes without network access.
pub fn embedded_default_catalog() -> CatalogDocument {
    let gemini_flash = ModelCatalogEntry {
        provider_id: String::from("ai_studio"),
        model_id: String::from("gemini-2.5-flash"),
        display_name: String::from("Google AI Studio · Gemini 2.5 Flash"),
        tier: 1,
        is_free: true,
        capabilities: ModelCapabilities {
            max_context_tokens: 1_000_000,
            effective_tpm_cap: Some(250_000),
            supports_tools: true,
            supports_json_schema: true,
            supports_vision: true,
        },
        input_cost_per_m: 0.0,
        output_cost_per_m: 0.0,
    };

    let openrouter_free = ModelCatalogEntry {
        provider_id: String::from("openrouter"),
        model_id: String::from("openrouter/free"),
        display_name: String::from("OpenRouter · Free Auto-Router"),
        tier: 1,
        is_free: true,
        capabilities: ModelCapabilities {
            max_context_tokens: 128_000,
            effective_tpm_cap: None,
            supports_tools: true,
            supports_json_schema: true,
            supports_vision: false,
        },
        input_cost_per_m: 0.0,
        output_cost_per_m: 0.0,
    };

    let cerebras_qwen = ModelCatalogEntry {
        provider_id: String::from("cerebras"),
        model_id: String::from("qwen-3-32b"),
        display_name: String::from("Cerebras · Qwen 3 32B (Fast)"),
        tier: 1,
        is_free: true,
        capabilities: ModelCapabilities {
            max_context_tokens: 32_768,
            effective_tpm_cap: Some(60_000),
            supports_tools: true,
            supports_json_schema: true,
            supports_vision: false,
        },
        input_cost_per_m: 0.0,
        output_cost_per_m: 0.0,
    };

    let ollama_local = ModelCatalogEntry {
        provider_id: String::from("ollama"),
        model_id: String::from("qwen2.5-coder:7b"),
        display_name: String::from("Ollama Local · Offline Fallback"),
        tier: 2,
        is_free: true,
        capabilities: ModelCapabilities {
            max_context_tokens: 32_768,
            effective_tpm_cap: None,
            supports_tools: true,
            supports_json_schema: false,
            supports_vision: false,
        },
        input_cost_per_m: 0.0,
        output_cost_per_m: 0.0,
    };

    let models = vec![
        gemini_flash.clone(),
        openrouter_free.clone(),
        cerebras_qwen.clone(),
        ollama_local.clone(),
    ];

    let tier1_combo = ComboConfig {
        id: String::from("tier1-free"),
        name: String::from("Tier 1 Gratis (AI Studio -> Cerebras -> OpenRouter -> Ollama)"),
        candidates: vec![
            ComboCandidate {
                key: CandidateKey {
                    provider_id: gemini_flash.provider_id.clone(),
                    model_id: gemini_flash.model_id.clone(),
                    account_id: String::from("default"),
                },
                tier: 1,
                weight: 100,
                capabilities: gemini_flash.capabilities.clone(),
            },
            ComboCandidate {
                key: CandidateKey {
                    provider_id: cerebras_qwen.provider_id.clone(),
                    model_id: cerebras_qwen.model_id.clone(),
                    account_id: String::from("default"),
                },
                tier: 1,
                weight: 90,
                capabilities: cerebras_qwen.capabilities.clone(),
            },
            ComboCandidate {
                key: CandidateKey {
                    provider_id: openrouter_free.provider_id.clone(),
                    model_id: openrouter_free.model_id.clone(),
                    account_id: String::from("default"),
                },
                tier: 2,
                weight: 80,
                capabilities: openrouter_free.capabilities.clone(),
            },
            ComboCandidate {
                key: CandidateKey {
                    provider_id: ollama_local.provider_id.clone(),
                    model_id: ollama_local.model_id.clone(),
                    account_id: String::from("local"),
                },
                tier: 3,
                weight: 50,
                capabilities: ollama_local.capabilities.clone(),
            },
        ],
        on_capability_mismatch: OnCapabilityMismatch::DowngradeCompatible,
        on_all_failed: OnAllFailed::FallbackLocalOllama,
        allowed_fails: 2,
        base_cooldown_secs: 20,
        max_trusted_cooldown_secs: 300,
        timeouts: TimeoutConfig::default(),
    };

    CatalogDocument {
        schema_version: SCHEMA_VERSION_V1,
        models,
        default_combos: vec![tier1_combo],
    }
}

/// Loads `config_dir/models-catalog.json` if valid, otherwise returns the embedded offline catalog.
pub fn load_catalog(paths: &AppPaths) -> CatalogDocument {
    let custom_path = paths.config_file("models-catalog.json");
    if let Ok(raw) = fs::read_to_string(custom_path)
        && let Ok(doc) = serde_json::from_str::<CatalogDocument>(&raw)
        && doc.schema_version >= SCHEMA_VERSION_V1
        && !doc.models.is_empty()
    {
        return doc;
    }
    embedded_default_catalog()
}
