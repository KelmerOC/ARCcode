//! Real catalog container built strictly from discovered provider models (`ADR-012`).
//! Zero phantom models: starts empty until real APIs or local Ollama respond.

use std::fs;

use arccode_core::guard::{ModelCapabilities, ModelCatalogEntry};
use arccode_core::model_discovery::{
    DiscoveredModel, ModelFilterOptions, ModelPricingTier, PROVIDER_AI_STUDIO, PROVIDER_CEREBRAS,
    PROVIDER_OLLAMA, PROVIDER_OPENROUTER, ProviderCatalogSnapshot, filter_models,
};
use arccode_core::router::{
    CandidateKey, ComboCandidate, ComboConfig, OnAllFailed, OnCapabilityMismatch, TimeoutConfig,
};
use arccode_core::schema::SCHEMA_VERSION_V1;
use arccode_storage::AppPaths;
use serde::{Deserialize, Serialize};

/// Versioned model & combo catalog loadable from `config_dir/models-catalog.json` or synced live.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogDocument {
    pub schema_version: u32,
    pub models: Vec<ModelCatalogEntry>,
    pub default_combos: Vec<ComboConfig>,
}

/// Converts a [`DiscoveredModel`] into a [`ModelCatalogEntry`].
pub fn discovered_to_catalog_entry(model: &DiscoveredModel, tier: u8) -> ModelCatalogEntry {
    ModelCatalogEntry {
        provider_id: model.provider_id.clone(),
        model_id: model.model_id.clone(),
        display_name: model.display_name.clone(),
        tier,
        is_free: model.pricing != ModelPricingTier::PaidOnly,
        capabilities: model.capabilities.clone(),
        input_cost_per_m: model.input_cost_per_m,
        output_cost_per_m: model.output_cost_per_m,
    }
}

/// Builds a direct single-model combo for explicit provider + model selection in UI.
pub fn build_single_model_combo(
    provider_id: &str,
    model_id: &str,
    capabilities: ModelCapabilities,
) -> ComboConfig {
    let account_id = if provider_id == PROVIDER_OLLAMA {
        String::from("local")
    } else {
        String::from("default")
    };

    ComboConfig {
        id: format!("{provider_id}/{model_id}"),
        name: format!("{provider_id} · {model_id}"),
        candidates: vec![ComboCandidate {
            key: CandidateKey {
                provider_id: provider_id.to_string(),
                model_id: model_id.to_string(),
                account_id,
            },
            tier: 1,
            weight: 100,
            capabilities,
        }],
        on_capability_mismatch: OnCapabilityMismatch::DowngradeCompatible,
        on_all_failed: OnAllFailed::PauseAndNotify,
        allowed_fails: 2,
        base_cooldown_secs: 20,
        max_trusted_cooldown_secs: 300,
        timeouts: TimeoutConfig::default(),
    }
}

/// Empty initial catalog guaranteeing zero phantom models before real provider discovery.
pub fn embedded_default_catalog() -> CatalogDocument {
    CatalogDocument {
        schema_version: SCHEMA_VERSION_V1,
        models: Vec::new(),
        default_combos: vec![ComboConfig {
            id: String::from("tier1-free"),
            name: String::from("Combo Auto (Tier 1)"),
            candidates: Vec::new(),
            on_capability_mismatch: OnCapabilityMismatch::DowngradeCompatible,
            on_all_failed: OnAllFailed::PauseAndNotify,
            allowed_fails: 2,
            base_cooldown_secs: 20,
            max_trusted_cooldown_secs: 300,
            timeouts: TimeoutConfig::default(),
        }],
    }
}

/// Rebuilds `tier1-free` exclusively from real discovered models of actually configured providers
/// (or locally detected Ollama models). Never inserts unconfigured or phantom models.
pub fn rebuild_auto_combo_from_snapshots(
    snapshots: &[ProviderCatalogSnapshot],
    configured_providers: &[String],
) -> ComboConfig {
    let filter = ModelFilterOptions::default();
    let mut candidates = Vec::new();

    let order = [
        (PROVIDER_AI_STUDIO, 1_u8, 100_u32, "default"),
        (PROVIDER_CEREBRAS, 1_u8, 90_u32, "default"),
        (PROVIDER_OPENROUTER, 2_u8, 80_u32, "default"),
        (PROVIDER_OLLAMA, 3_u8, 50_u32, "local"),
    ];

    for (provider_id, tier, base_weight, account_id) in order {
        let Some(snap) = snapshots.iter().find(|s| s.provider_id == provider_id) else {
            continue;
        };
        if snap.models.is_empty() {
            continue;
        }
        let is_ready = if provider_id == PROVIDER_OLLAMA {
            true
        } else {
            configured_providers.iter().any(|p| p == provider_id)
        };
        if !is_ready {
            continue;
        }

        let filtered: Vec<_> = filter_models(&snap.models, &filter)
            .into_iter()
            .filter(|m| m.is_eligible_for_auto_combo())
            .collect();
        for (idx, model) in filtered.into_iter().take(2).enumerate() {
            candidates.push(ComboCandidate {
                key: CandidateKey {
                    provider_id: provider_id.to_string(),
                    model_id: model.model_id.clone(),
                    account_id: account_id.to_string(),
                },
                tier,
                weight: base_weight.saturating_sub((idx as u32) * 5),
                capabilities: model.capabilities.clone(),
            });
        }
    }

    let has_ollama = candidates
        .iter()
        .any(|c| c.key.provider_id == PROVIDER_OLLAMA);

    ComboConfig {
        id: String::from("tier1-free"),
        name: String::from("Combo Auto (Tier 1)"),
        candidates,
        on_capability_mismatch: OnCapabilityMismatch::DowngradeCompatible,
        on_all_failed: if has_ollama {
            OnAllFailed::FallbackLocalOllama
        } else {
            OnAllFailed::PauseAndNotify
        },
        allowed_fails: 2,
        base_cooldown_secs: 20,
        max_trusted_cooldown_secs: 300,
        timeouts: TimeoutConfig::default(),
    }
}

/// Syncs `CatalogDocument.models` and `tier1-free` with live/cached [`ProviderCatalogSnapshot`]s
/// for configured providers.
pub fn sync_catalog_with_snapshots(
    doc: &mut CatalogDocument,
    snapshots: &[ProviderCatalogSnapshot],
    configured_providers: &[String],
) {
    let mut synced_models = Vec::new();
    let filter = ModelFilterOptions::default();

    for snap in snapshots {
        let tier = if snap.provider_id == PROVIDER_OLLAMA {
            3
        } else if snap.provider_id == PROVIDER_OPENROUTER {
            2
        } else {
            1
        };
        for m in filter_models(&snap.models, &filter) {
            synced_models.push(discovered_to_catalog_entry(m, tier));
        }
    }

    doc.models = synced_models;
    let rebuilt_auto = rebuild_auto_combo_from_snapshots(snapshots, configured_providers);
    if let Some(existing) = doc.default_combos.iter_mut().find(|c| c.id == "tier1-free") {
        *existing = rebuilt_auto;
    } else {
        doc.default_combos.insert(0, rebuilt_auto);
    }
}

/// Loads `config_dir/models-catalog.json` if valid, otherwise returns the empty real-discovery catalog.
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
