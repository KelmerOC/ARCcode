//! SQLite persistence for dynamically discovered provider catalogs and per-key
//! `PaidOnly` self-healing overrides inside `arccode.db`.

use std::collections::HashMap;

use arccode_core::guard::ModelCapabilities;
use arccode_core::model_discovery::{
    CatalogSource, DiscoveredModel, ModelModality, ModelPricingTier, ProviderCatalogSnapshot,
};
use rusqlite::{OptionalExtension, params};

use crate::StorageError;
use crate::db::StorageDb;

/// Default background refresh TTL: 6 hours (within the 6–12h spec).
pub const DEFAULT_CACHE_TTL_MS: i64 = 6 * 60 * 60 * 1_000;

/// Saves a discovered catalog for `provider_id` atomically into SQLite.
pub fn save_provider_catalog(
    db: &StorageDb,
    provider_id: &str,
    models: &[DiscoveredModel],
    updated_at_ms: i64,
    source: CatalogSource,
) -> Result<(), StorageError> {
    let conn = db.conn();
    conn.execute_batch("BEGIN IMMEDIATE")?;

    let write_res = (|| -> Result<(), StorageError> {
        conn.execute(
            "DELETE FROM provider_models_cache WHERE provider_id = ?1",
            params![provider_id],
        )?;

        let mut stmt = conn.prepare(
            r#"
            INSERT INTO provider_models_cache (
                provider_id, model_id, display_name, pricing, modality, is_auto_alias,
                is_legacy_or_snapshot, max_context_tokens, effective_tpm_cap, max_output_tokens,
                supports_tools, supports_json_schema, supports_vision,
                input_cost_per_m, output_cost_per_m, verified_free, sort_order
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
            "#,
        )?;

        for (idx, model) in models.iter().enumerate() {
            stmt.execute(params![
                provider_id,
                model.model_id,
                model.display_name,
                pricing_to_str(model.pricing),
                modality_to_str(model.modality),
                i64::from(model.is_auto_alias),
                i64::from(model.is_legacy_or_snapshot),
                model.capabilities.max_context_tokens as i64,
                model.capabilities.effective_tpm_cap.map(|v| v as i64),
                model.max_output_tokens.map(|v| v as i64),
                i64::from(model.capabilities.supports_tools),
                i64::from(model.capabilities.supports_json_schema),
                i64::from(model.capabilities.supports_vision),
                model.input_cost_per_m,
                model.output_cost_per_m,
                i64::from(model.verified_free),
                idx as i64,
            ])?;
        }

        conn.execute(
            r#"
            INSERT INTO provider_catalog_meta (provider_id, updated_at_ms, source, last_error)
            VALUES (?1, ?2, ?3, NULL)
            ON CONFLICT(provider_id) DO UPDATE SET
                updated_at_ms = excluded.updated_at_ms,
                source = excluded.source,
                last_error = NULL
            "#,
            params![provider_id, updated_at_ms, source_to_str(source)],
        )?;
        Ok(())
    })();

    match write_res {
        Ok(()) => {
            conn.execute_batch("COMMIT")?;
            Ok(())
        }
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(err)
        }
    }
}

/// Loads the cached catalog for `provider_id`, applying any `PaidOnly` overrides
/// recorded for `key_fingerprint`.
pub fn load_provider_catalog(
    db: &StorageDb,
    provider_id: &str,
    key_fingerprint: &str,
    now_ms: i64,
    ttl_ms: i64,
) -> Result<Option<ProviderCatalogSnapshot>, StorageError> {
    let meta: Option<(i64, String, Option<String>)> = db
        .conn()
        .query_row(
            "SELECT updated_at_ms, source, last_error FROM provider_catalog_meta WHERE provider_id = ?1",
            params![provider_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;

    let Some((updated_at_ms, _saved_source, last_error)) = meta else {
        return Ok(None);
    };

    let overrides = load_paid_overrides_map(db, provider_id, key_fingerprint)?;

    let mut stmt = db.conn().prepare(
        r#"
        SELECT
            model_id, display_name, pricing, modality, is_auto_alias, is_legacy_or_snapshot,
            max_context_tokens, effective_tpm_cap, max_output_tokens,
            supports_tools, supports_json_schema, supports_vision,
            input_cost_per_m, output_cost_per_m, verified_free
        FROM provider_models_cache
        WHERE provider_id = ?1
        ORDER BY sort_order ASC, model_id ASC
        "#,
    )?;

    let rows = stmt.query_map(params![provider_id], |row| {
        let model_id: String = row.get(0)?;
        let display_name: String = row.get(1)?;
        let pricing_raw: String = row.get(2)?;
        let modality_raw: String = row.get(3)?;
        let is_auto_alias: i64 = row.get(4)?;
        let is_legacy_or_snapshot: i64 = row.get(5)?;
        let max_context_tokens: i64 = row.get(6)?;
        let effective_tpm_cap: Option<i64> = row.get(7)?;
        let max_output_tokens: Option<i64> = row.get(8)?;
        let supports_tools: i64 = row.get(9)?;
        let supports_json_schema: i64 = row.get(10)?;
        let supports_vision: i64 = row.get(11)?;
        let input_cost_per_m: f64 = row.get(12)?;
        let output_cost_per_m: f64 = row.get(13)?;
        let verified_free: i64 = row.get(14)?;

        Ok(DiscoveredModel {
            provider_id: provider_id.to_string(),
            model_id,
            display_name,
            pricing: str_to_pricing(&pricing_raw),
            modality: str_to_modality(&modality_raw),
            is_auto_alias: is_auto_alias != 0,
            is_legacy_or_snapshot: is_legacy_or_snapshot != 0,
            capabilities: ModelCapabilities {
                max_context_tokens: usize::try_from(max_context_tokens).unwrap_or(32_768),
                effective_tpm_cap: effective_tpm_cap.and_then(|v| usize::try_from(v).ok()),
                supports_tools: supports_tools != 0,
                supports_json_schema: supports_json_schema != 0,
                supports_vision: supports_vision != 0,
            },
            max_output_tokens: max_output_tokens.and_then(|v| usize::try_from(v).ok()),
            input_cost_per_m,
            output_cost_per_m,
            verified_free: verified_free != 0,
            paid_override_reason: None,
        })
    })?;

    let mut models = Vec::new();
    for item in rows {
        let mut model = item?;
        if let Some(reason) = overrides.get(&model.model_id) {
            model.pricing = ModelPricingTier::PaidOnly;
            model.verified_free = false;
            model.paid_override_reason = Some(reason.clone());
        }
        models.push(model);
    }

    if models.is_empty() {
        return Ok(None);
    }

    let stale = now_ms.saturating_sub(updated_at_ms) >= ttl_ms;
    Ok(Some(ProviderCatalogSnapshot {
        provider_id: provider_id.to_string(),
        models,
        updated_at_ms,
        source: CatalogSource::SqliteCache,
        stale,
        last_error,
    }))
}

/// Persists a `PaidOnly` override for `(provider_id, model_id, key_fingerprint)`.
pub fn mark_model_paid_only(
    db: &StorageDb,
    provider_id: &str,
    model_id: &str,
    key_fingerprint: &str,
    reason: &str,
    now_ms: i64,
) -> Result<(), StorageError> {
    db.conn().execute(
        r#"
        INSERT INTO model_paid_overrides (
            provider_id, model_id, key_fingerprint, reason, marked_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5)
        ON CONFLICT(provider_id, model_id, key_fingerprint) DO UPDATE SET
            reason = excluded.reason,
            marked_at_ms = excluded.marked_at_ms
        "#,
        params![provider_id, model_id, key_fingerprint, reason, now_ms],
    )?;
    Ok(())
}

/// Removes cached models and metadata for `provider_id` (e.g. when Ollama has 0 models
/// or when rotating keys before fetching the new key's real catalog).
pub fn clear_provider_cache(db: &StorageDb, provider_id: &str) -> Result<(), StorageError> {
    db.conn().execute(
        "DELETE FROM provider_models_cache WHERE provider_id = ?1",
        params![provider_id],
    )?;
    db.conn().execute(
        "DELETE FROM provider_catalog_meta WHERE provider_id = ?1",
        params![provider_id],
    )?;
    Ok(())
}

/// Clears `PaidOnly` overrides for `provider_id` (optionally scoped to one `key_fingerprint`).
pub fn clear_paid_overrides_for_provider(
    db: &StorageDb,
    provider_id: &str,
    key_fingerprint: Option<&str>,
) -> Result<usize, StorageError> {
    let deleted = match key_fingerprint {
        Some(fp) => db.conn().execute(
            "DELETE FROM model_paid_overrides WHERE provider_id = ?1 AND key_fingerprint = ?2",
            params![provider_id, fp],
        )?,
        None => db.conn().execute(
            "DELETE FROM model_paid_overrides WHERE provider_id = ?1",
            params![provider_id],
        )?,
    };
    Ok(deleted)
}

/// Lists all `(model_id, reason)` overrides currently stored for `(provider_id, key_fingerprint)`.
pub fn load_paid_overrides_map(
    db: &StorageDb,
    provider_id: &str,
    key_fingerprint: &str,
) -> Result<HashMap<String, String>, StorageError> {
    let mut stmt = db.conn().prepare(
        "SELECT model_id, reason FROM model_paid_overrides WHERE provider_id = ?1 AND key_fingerprint = ?2",
    )?;
    let rows = stmt.query_map(params![provider_id, key_fingerprint], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut map = HashMap::new();
    for item in rows {
        let (model_id, reason) = item?;
        map.insert(model_id, reason);
    }
    Ok(map)
}

/// Returns `true` when `provider_id` has no cached catalog or its TTL expired.
pub fn is_cache_stale(
    db: &StorageDb,
    provider_id: &str,
    now_ms: i64,
    ttl_ms: i64,
) -> Result<bool, StorageError> {
    let updated_at_ms: Option<i64> = db
        .conn()
        .query_row(
            "SELECT updated_at_ms FROM provider_catalog_meta WHERE provider_id = ?1",
            params![provider_id],
            |row| row.get(0),
        )
        .optional()?;
    match updated_at_ms {
        None => Ok(true),
        Some(ts) => Ok(now_ms.saturating_sub(ts) >= ttl_ms),
    }
}

fn pricing_to_str(pricing: ModelPricingTier) -> &'static str {
    match pricing {
        ModelPricingTier::FreeConfirmed => "free_confirmed",
        ModelPricingTier::FreeCandidate => "free_candidate",
        ModelPricingTier::PaidOnly => "paid_only",
    }
}

fn str_to_pricing(raw: &str) -> ModelPricingTier {
    match raw {
        "free_confirmed" => ModelPricingTier::FreeConfirmed,
        "paid_only" => ModelPricingTier::PaidOnly,
        _ => ModelPricingTier::FreeCandidate,
    }
}

fn modality_to_str(modality: ModelModality) -> &'static str {
    match modality {
        ModelModality::ChatCode => "chat_code",
        ModelModality::ImageGeneration => "image_generation",
        ModelModality::AudioSpeech => "audio_speech",
        ModelModality::Embedding => "embedding",
        ModelModality::RoboticsOrSpecialized => "robotics_or_specialized",
    }
}

fn str_to_modality(raw: &str) -> ModelModality {
    match raw {
        "image_generation" => ModelModality::ImageGeneration,
        "audio_speech" => ModelModality::AudioSpeech,
        "embedding" => ModelModality::Embedding,
        "robotics_or_specialized" => ModelModality::RoboticsOrSpecialized,
        _ => ModelModality::ChatCode,
    }
}

fn source_to_str(source: CatalogSource) -> &'static str {
    match source {
        CatalogSource::Live => "live",
        CatalogSource::SqliteCache => "sqlite_cache",
        CatalogSource::Empty => "empty",
    }
}
