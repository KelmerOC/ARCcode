use crate::prober::{
    CatalogModelMeta, DEFAULT_DAILY_QUOTA_COOLDOWN_SECS, EndpointOverrides, ProbeKeyOptions,
    fetch_provider_models, is_offline_error, probe_key_models_with_options,
};
use crate::orchestration::{aggregate_caps, reasoning_capability_json};
use crate::providers::{DiscoveredModel, find_provider, is_non_chat_model, normalize_provider_id};
use crate::redact::SecretRedactor;
use crate::state::{
    AppPaths, KeyRecord, KeyStatus, LOCAL_OLLAMA_KEY_ID, ModelTarget, RouterState, sort_models,
    write_atomic,
};
use crate::vault::VaultBackend;
use chrono::Utc;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::time::Duration;

const DEFAULT_MODELS_DEV_URL: &str = "https://models.dev/api.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ModelsDevMeta {
    etag: Option<String>,
    fetched_at: Option<String>,
}

pub fn models_dev_source_url(override_url: Option<&str>) -> String {
    override_url
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_owned())
        .or_else(|| {
            std::env::var("ARCCODE_TEST_MODELS_DEV_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| DEFAULT_MODELS_DEV_URL.to_owned())
}

pub async fn update_models_dev_cache(
    client: &Client,
    paths: &AppPaths,
    override_url: Option<&str>,
) -> Option<Value> {
    let url = models_dev_source_url(override_url);
    let mut meta: ModelsDevMeta = fs::read_to_string(&paths.models_dev_meta)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let mut req = client.get(&url).timeout(Duration::from_secs(12));
    if override_url.is_none()
        && paths.models_dev_cache.exists()
        && let Some(etag) = meta.etag.as_deref()
    {
        req = req.header("If-None-Match", etag);
    }

    if let Ok(resp) = req.send().await {
        if resp.status().as_u16() == 304 {
            if let Ok(text) = fs::read_to_string(&paths.models_dev_cache)
                && let Ok(val) = serde_json::from_str::<Value>(&text)
            {
                return Some(val);
            }
        } else if resp.status().is_success() {
            let new_etag = resp
                .headers()
                .get("etag")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            if let Ok(text) = resp.text().await
                && let Ok(val) = serde_json::from_str::<Value>(&text)
            {
                let _ = write_atomic(&paths.models_dev_cache, text.as_bytes());
                meta.etag = new_etag;
                meta.fetched_at = Some(Utc::now().to_rfc3339());
                if let Ok(meta_json) = serde_json::to_string_pretty(&meta) {
                    let _ = write_atomic(&paths.models_dev_meta, meta_json.as_bytes());
                }
                return Some(val);
            }
        }
    }

    fs::read_to_string(&paths.models_dev_cache)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

pub fn extract_catalog_meta(
    catalog: Option<&Value>,
    models_dev_provider_id: &str,
) -> (BTreeMap<String, CatalogModelMeta>, Vec<DiscoveredModel>) {
    let mut meta_map = BTreeMap::new();
    let mut fallback_models = Vec::new();
    let Some(root) = catalog else {
        return (meta_map, fallback_models);
    };
    let Some(provider_obj) = root.get(models_dev_provider_id) else {
        return (meta_map, fallback_models);
    };
    let Some(models_obj) = provider_obj.get("models").and_then(Value::as_object) else {
        return (meta_map, fallback_models);
    };

    for (raw_id, entry) in models_obj {
        let model_id = entry
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or(raw_id)
            .to_owned();
        if is_non_chat_model(&model_id) {
            continue;
        }
        if let Some(mtype) = entry.get("type").and_then(Value::as_str)
            && mtype != "chat"
        {
            continue;
        }
        if entry.get("status").and_then(Value::as_str) == Some("deprecated") {
            continue;
        }
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let context_limit = entry
            .pointer("/limit/context")
            .and_then(Value::as_u64);
        let output_limit = entry
            .pointer("/limit/output")
            .and_then(Value::as_u64);
        let tools_supported = entry
            .pointer("/capabilities/tools/supported")
            .and_then(Value::as_bool)
            .or_else(|| entry.get("tool_call").and_then(Value::as_bool));
        let reasoning_supported = entry
            .pointer("/capabilities/reasoning/supported")
            .and_then(Value::as_bool)
            .or_else(|| entry.get("reasoning").and_then(Value::as_bool));

        let is_free_for_openrouter = models_dev_provider_id != "openrouter"
            || model_id == "openrouter/free"
            || model_id.ends_with(":free")
            || entry
                .pointer("/cost/text/input/price")
                .and_then(Value::as_f64)
                .is_some_and(|p| p == 0.0);

        let meta = CatalogModelMeta {
            name: name.clone(),
            context_limit,
            output_limit,
            tools_supported,
            reasoning_supported,
        };
        meta_map.insert(model_id.clone(), meta);
        if is_free_for_openrouter {
            fallback_models.push(DiscoveredModel {
                id: model_id.clone(),
                name: name.unwrap_or(model_id),
            });
        }
    }

    (meta_map, fallback_models)
}

#[derive(Clone, Debug, Serialize)]
pub struct RefreshSummary {
    pub provider: String,
    pub keys_refreshed: usize,
    pub discovered_models: usize,
    pub green_models: usize,
    pub removed_ghost_models: usize,
    pub catalog_error: Option<String>,
    pub offline: bool,
    pub affected_combos: Vec<String>,
    pub affected_orchestrators: Vec<String>,
    pub removed_models: Vec<String>,
    pub probing_in_background: bool,
    pub probing_remaining: usize,
}

#[derive(Clone, Debug)]
pub struct BackgroundProbeJob {
    pub key_id: String,
    pub secret: String,
    pub remaining: Vec<DiscoveredModel>,
    pub catalog_meta: BTreeMap<String, CatalogModelMeta>,
}

#[allow(dead_code, clippy::too_many_arguments)]
pub async fn refresh_provider_state(
    client: &Client,
    paths: &AppPaths,
    vault: &dyn VaultBackend,
    state: &mut RouterState,
    provider_id: &str,
    probe_timeout: Duration,
    endpoints: &EndpointOverrides,
    models_dev_url_override: Option<&str>,
    redactor: &SecretRedactor,
    skip_probe: bool,
) -> Result<RefreshSummary, String> {
    let (summary, _) = refresh_provider_state_with_options(
        client,
        paths,
        vault,
        state,
        provider_id,
        probe_timeout,
        endpoints,
        models_dev_url_override,
        redactor,
        skip_probe,
        false,
        None,
        DEFAULT_DAILY_QUOTA_COOLDOWN_SECS,
    )
    .await?;
    Ok(summary)
}

#[allow(clippy::too_many_arguments)]
pub async fn refresh_provider_state_with_options(
    client: &Client,
    paths: &AppPaths,
    vault: &dyn VaultBackend,
    state: &mut RouterState,
    provider_id: &str,
    probe_timeout: Duration,
    endpoints: &EndpointOverrides,
    models_dev_url_override: Option<&str>,
    redactor: &SecretRedactor,
    skip_probe: bool,
    force: bool,
    sync_budget: Option<Duration>,
    daily_cooldown_secs: i64,
) -> Result<(RefreshSummary, Vec<BackgroundProbeJob>), String> {
    let spec = find_provider(provider_id)?;
    let norm_id = spec.id.to_owned();

    let catalog = update_models_dev_cache(client, paths, models_dev_url_override).await;
    let (catalog_meta, catalog_fallback) = extract_catalog_meta(catalog.as_ref(), spec.models_dev_id);

    let mut base_prioritized: BTreeSet<String> = BTreeSet::new();
    let fav_prefix = format!("{norm_id}/");
    for fav in &state.favorites {
        if let Some(m) = fav.strip_prefix(&fav_prefix) {
            base_prioritized.insert(m.to_owned());
        }
    }
    for combo in &state.combos {
        for t in &combo.models {
            if t.provider == norm_id {
                base_prioritized.insert(t.model.clone());
            }
        }
    }
    for orch in &state.orchestrators {
        for t in orch.orchestrators.iter().chain(orch.workers.iter()) {
            if t.provider == norm_id {
                base_prioritized.insert(t.model.clone());
            }
        }
    }

    let prov_state = state.providers.entry(norm_id.clone()).or_default();
    if spec.local && !prov_state.keys.iter().any(|k| k.key_id == LOCAL_OLLAMA_KEY_ID) {
        prov_state.keys.push(KeyRecord::new_local_virtual());
    }
    let had_models = prov_state.keys.iter().any(|k| !k.models.is_empty());
    let old_model_ids: BTreeSet<String> = prov_state
        .keys
        .iter()
        .flat_map(|k| k.models.iter().map(|m| m.id.clone()))
        .collect();

    // Collect key secrets directly from Windows Credential Manager (never stored on disk).
    let mut key_secrets: Vec<(usize, Option<String>)> = Vec::new();
    for (idx, key_rec) in prov_state.keys.iter().enumerate() {
        if !key_rec.enabled {
            continue;
        }
        if key_rec.is_virtual() {
            // Virtual local key (Ollama): keyless, never touches the vault.
            key_secrets.push((idx, Some(String::new())));
            continue;
        }
        let secret = vault.read(&key_rec.credential_target)?;
        if let Some(ref s) = secret {
            redactor.register(s);
        }
        key_secrets.push((idx, secret));
    }

    // Query live /models using the first available key (or keyless for OpenRouter/Ollama).
    let first_secret = key_secrets
        .iter()
        .find_map(|(_, s)| s.as_deref().filter(|s| !s.is_empty()));
    let mut catalog_error: Option<String> = None;
    let mut offline = false;
    let fallback_for_provider = |fallback: Vec<DiscoveredModel>| {
        if spec.local { Vec::new() } else { fallback }
    };
    let mut discovered = if first_secret.is_some() || !spec.requires_key_to_probe || spec.id == "openrouter" {
        match fetch_provider_models(client, spec, first_secret, endpoints, redactor).await {
            Ok(list) if !list.is_empty() => list,
            Ok(_) => fallback_for_provider(catalog_fallback.clone()),
            Err(err) => {
                offline = is_offline_error(&err);
                catalog_error = Some(err);
                // If an explicit live catalog call fails, try fallback keys before using models.dev cache.
                let mut recovered = None;
                for (_, s) in key_secrets.iter().skip(1) {
                    if let Some(secret) = s.as_deref().filter(|s| !s.is_empty())
                        && let Ok(list) = fetch_provider_models(client, spec, Some(secret), endpoints, redactor).await
                        && !list.is_empty()
                    {
                        recovered = Some(list);
                        catalog_error = None;
                        offline = false;
                        break;
                    }
                }
                recovered.unwrap_or_else(|| fallback_for_provider(catalog_fallback))
            }
        }
    } else {
        Vec::new()
    };
    discovered.retain(|m| !is_non_chat_model(&m.id));

    // Offline resilience: when the endpoint is unreachable keep the last known models untouched
    // (never wipe favorites/combos/selections because the network is down).
    if offline && had_models {
        prov_state.catalog_error = catalog_error.clone();
        prov_state.catalog_offline = true;
        return Ok((
            RefreshSummary {
                provider: norm_id,
                keys_refreshed: 0,
                discovered_models: 0,
                green_models: prov_state
                    .keys
                    .iter()
                    .flat_map(|k| k.models.iter().filter(|m| m.status.is_green()).map(|m| m.id.clone()))
                    .collect::<BTreeSet<_>>()
                    .len(),
                removed_ghost_models: 0,
                catalog_error,
                offline: true,
                affected_combos: Vec::new(),
                affected_orchestrators: Vec::new(),
                removed_models: Vec::new(),
                probing_in_background: false,
                probing_remaining: 0,
            },
            Vec::new(),
        ));
    }

    let current_ids: BTreeSet<String> = discovered.iter().map(|m| m.id.clone()).collect();
    let removed_models: Vec<String> = old_model_ids
        .difference(&current_ids)
        .cloned()
        .collect();
    let removed_ghost_models = if discovered.is_empty() { 0 } else { removed_models.len() };
    let removed_models = if discovered.is_empty() { Vec::new() } else { removed_models };

    // Remove ghost models from favorites, combos & orchestrators for this provider when catalog shrinks.
    let mut affected_combos: Vec<String> = Vec::new();
    let mut affected_orchestrators: Vec<String> = Vec::new();
    if !discovered.is_empty() {
        state.favorites.retain(|fav| {
            let Some((p, m)) = fav.split_once('/') else {
                return true;
            };
            p != norm_id || current_ids.contains(m)
        });
        let is_ghost = |t: &ModelTarget| t.provider == norm_id && !current_ids.contains(&t.model);
        for combo in &mut state.combos {
            if combo.models.iter().any(is_ghost) {
                affected_combos.push(combo.id.clone());
                combo.models.retain(|t| !is_ghost(t));
            }
        }
        for orch in &mut state.orchestrators {
            if orch.orchestrators.iter().any(is_ghost) || orch.workers.iter().any(is_ghost) {
                affected_orchestrators.push(orch.id.clone());
                orch.orchestrators.retain(|t| !is_ghost(t));
                orch.workers.retain(|t| !is_ghost(t));
            }
        }
    }
    let favorites_snapshot = state.favorites.clone();
    let prov_state = state.providers.entry(norm_id.clone()).or_default();

    let mut refreshed_count = 0usize;
    let mut bg_jobs: Vec<BackgroundProbeJob> = Vec::new();
    let mut probing_remaining = 0usize;
    let now = Utc::now();
    for (idx, maybe_secret) in key_secrets {
        let Some(secret) = maybe_secret else {
            if let Some(rec) = prov_state.keys.get_mut(idx) {
                rec.status = KeyStatus::InvalidKey;
                rec.last_error = Some("No se encontro la clave en Windows Credential Manager.".to_owned());
                rec.models.clear();
            }
            continue;
        };
        refreshed_count += 1;

        if force && let Some(rec) = prov_state.keys.get_mut(idx) {
            if rec.status == KeyStatus::Cooldown {
                rec.status = KeyStatus::Active;
            }
            rec.cooldown_until_ms = None;
            rec.consecutive_429s = 0;
            rec.last_error = None;
        }

        // Local models are listed without chat probes: pinging every installed model would load
        // each one into VRAM/RAM.
        if skip_probe || spec.local {
            let label = if spec.local { "Local" } else { "Catalogo" };
            let mut models: Vec<crate::state::ProbedModel> = discovered
                .iter()
                .map(|m| {
                    let meta = catalog_meta.get(&m.id);
                    crate::state::ProbedModel {
                        id: m.id.clone(),
                        name: meta.and_then(|x| x.name.clone()).unwrap_or_else(|| m.name.clone()),
                        status: crate::state::ModelProbeStatus::Ok,
                        status_label: label.to_owned(),
                        latency_ms: Some(1),
                        context_limit: meta.and_then(|x| x.context_limit),
                        output_limit: meta.and_then(|x| x.output_limit),
                        tools_supported: meta.and_then(|x| x.tools_supported).unwrap_or(true),
                        reasoning_supported: meta.and_then(|x| x.reasoning_supported).unwrap_or(false),
                        checked_at: now,
                    }
                })
                .collect();
            sort_models(&norm_id, &mut models, &favorites_snapshot);
            if let Some(rec) = prov_state.keys.get_mut(idx) {
                rec.status = KeyStatus::Active;
                rec.cooldown_until_ms = None;
                rec.consecutive_429s = 0;
                rec.last_error = None;
                rec.models = models;
            }
            continue;
        }

        let (key_id_owned, previous_models, prioritized_ids) =
            if let Some(rec) = prov_state.keys.get(idx) {
                let mut prio = base_prioritized.clone();
                for sel in &rec.selected_models {
                    prio.insert(sel.clone());
                }
                (rec.key_id.clone(), rec.models.clone(), prio)
            } else {
                (String::new(), Vec::new(), base_prioritized.clone())
            };

        let probe_opts = ProbeKeyOptions {
            prioritized_ids,
            previous_models,
            force,
            sync_budget,
        };
        let outcome = probe_key_models_with_options(
            client,
            spec,
            Some(&secret),
            &discovered,
            &catalog_meta,
            &favorites_snapshot,
            probe_timeout,
            endpoints,
            redactor,
            &probe_opts,
        )
        .await;

        if let Some(rec) = prov_state.keys.get_mut(idx) {
            rec.models = outcome.models;
            if !outcome.key_valid {
                rec.status = KeyStatus::InvalidKey;
                rec.cooldown_until_ms = None;
                rec.last_error = outcome.error.map(|e| redactor.redact(&e));
            } else if outcome.daily_quota_exhausted {
                rec.status = KeyStatus::Cooldown;
                rec.cooldown_until_ms =
                    Some(Utc::now().timestamp_millis() + daily_cooldown_secs.max(1) * 1000);
                rec.last_error = outcome.error.map(|e| redactor.redact(&e));
            } else {
                rec.status = KeyStatus::Active;
                rec.cooldown_until_ms = None;
                rec.consecutive_429s = 0;
                rec.last_error = None;
                if !outcome.remaining_models.is_empty() && !key_id_owned.is_empty() {
                    probing_remaining += outcome.remaining_models.len();
                    bg_jobs.push(BackgroundProbeJob {
                        key_id: key_id_owned,
                        secret,
                        remaining: outcome.remaining_models,
                        catalog_meta: catalog_meta.clone(),
                    });
                }
            }
        }
    }

    // Reconcile existing disabled keys against the live discovered model set so zero ghost models survive.
    if !discovered.is_empty() {
        for rec in &mut prov_state.keys {
            rec.models.retain(|m| current_ids.contains(&m.id));
            rec.selected_models.retain(|m| current_ids.contains(m));
            sort_models(&norm_id, &mut rec.models, &favorites_snapshot);
        }
    }

    prov_state.last_refreshed_at = Some(now);
    prov_state.catalog_error = catalog_error.clone();
    prov_state.catalog_offline = offline;

    let green_models: BTreeSet<String> = prov_state
        .keys
        .iter()
        .flat_map(|k| k.models.iter().filter(|m| m.status.is_green()).map(|m| m.id.clone()))
        .collect();

    Ok((
        RefreshSummary {
            provider: norm_id,
            keys_refreshed: refreshed_count,
            discovered_models: discovered.len(),
            green_models: green_models.len(),
            removed_ghost_models,
            catalog_error,
            offline,
            affected_combos,
            affected_orchestrators,
            removed_models,
            probing_in_background: !bg_jobs.is_empty(),
            probing_remaining,
        },
        bg_jobs,
    ))
}

pub fn sync_opencode_config(
    paths: &AppPaths,
    router_base_url: Option<&str>,
    state: &RouterState,
) -> Result<(), String> {
    paths.ensure_dirs()?;

    let mut root = if paths.opencode_config_file.exists() {
        let text = fs::read_to_string(&paths.opencode_config_file)
            .map_err(|e| format!("Error leyendo {}: {e}", paths.opencode_config_file.display()))?;
        if text.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({}))
        }
    } else {
        json!({})
    };

    let Some(root_obj) = root.as_object_mut() else {
        return Err("opencode.json no es un objeto JSON valido.".to_owned());
    };
    if !root_obj.contains_key("$schema") {
        root_obj.insert("$schema".to_owned(), json!("https://opencode.ai/config.json"));
    }

    let base_url = router_base_url
        .map(|s| s.trim_end_matches('/').to_owned())
        .or_else(|| {
            paths
                .read_runtime()
                .ok()
                .flatten()
                .map(|r| r.base_url.trim_end_matches('/').to_owned())
        })
        .unwrap_or_else(|| "http://127.0.0.1:18765".to_owned());
    let v1_url = if base_url.ends_with("/v1") {
        base_url
    } else {
        format!("{base_url}/v1")
    };

    let mut models_map = Map::new();
    for (prov_id, prov_state) in &state.providers {
        let prov_norm = normalize_provider_id(prov_id);
        let spec_name = find_provider(&prov_norm)
            .map(|s| s.display_name)
            .unwrap_or(prov_norm.as_str());
        for key in &prov_state.keys {
            if !key.enabled || key.status == KeyStatus::InvalidKey {
                continue;
            }
            for model in &key.models {
                if !model.status.is_green() {
                    continue;
                }
                let canonical = format!("{prov_norm}/{}", model.id);
                if models_map.contains_key(&canonical) {
                    continue;
                }
                let mut entry = Map::new();
                entry.insert(
                    "name".to_owned(),
                    json!(format!("{spec_name} · {}", model.name)),
                );
                entry.insert("cost".to_owned(), json!([{ "input": 0, "output": 0 }]));
                let mut limit = Map::new();
                limit.insert("context".to_owned(), json!(model.context_limit.unwrap_or(128_000)));
                limit.insert("output".to_owned(), json!(model.output_limit.unwrap_or(16_384)));
                entry.insert("limit".to_owned(), Value::Object(limit));
                let mut caps = Map::new();
                caps.insert("tools".to_owned(), json!(model.tools_supported));
                caps.insert(
                    "reasoning".to_owned(),
                    json!({ "supported": model.reasoning_supported }),
                );
                entry.insert("capabilities".to_owned(), Value::Object(caps));
                models_map.insert(canonical, Value::Object(entry));
            }
        }
    }

    for combo in &state.combos {
        if combo.models.is_empty() {
            continue;
        }
        let combo_key = format!("combo/{}", combo.id);
        let role_label = match combo.role {
            crate::state::ComboRole::Orchestrator => "Orquestador",
            crate::state::ComboRole::Worker => "Obreros",
        };
        let caps = aggregate_caps(state, &combo.models);
        models_map.insert(
            combo_key,
            json!({
                "name": format!("Combo {role_label}: {}", combo.name),
                "cost": [{ "input": 0, "output": 0 }],
                "limit": { "context": caps.context, "output": caps.output },
                "capabilities": { "tools": true, "reasoning": reasoning_capability_json(caps.reasoning) }
            }),
        );
    }

    for orch in &state.orchestrators {
        for (prefix, label, targets) in [
            ("orch", "Orquestador", &orch.orchestrators),
            ("orch-worker", "Obreros", &orch.workers),
        ] {
            if targets.is_empty() {
                continue;
            }
            let caps = aggregate_caps(state, targets);
            models_map.insert(
                format!("{prefix}/{}", orch.id),
                json!({
                    "name": format!("{label}: {}", orch.name),
                    "cost": [{ "input": 0, "output": 0 }],
                    "limit": { "context": caps.context, "output": caps.output },
                    "capabilities": { "tools": true, "reasoning": reasoning_capability_json(caps.reasoning) }
                }),
            );
        }
    }

    let providers_val = root_obj
        .entry("providers")
        .or_insert_with(|| Value::Object(Map::new()));
    if !providers_val.is_object() {
        *providers_val = Value::Object(Map::new());
    }
    let providers_obj = providers_val.as_object_mut().expect("providers object");

    if models_map.is_empty() {
        // Still expose placeholder arccode-revolver provider or remove stale entries cleanly.
        providers_obj.remove("arccode-revolver");
    } else {
        providers_obj.insert(
            "arccode-revolver".to_owned(),
            json!({
                "name": "ArcCode Revolver",
                "package": "@opencode/ai/providers/openai-compatible",
                "env": ["ARCCODE_ROUTER_TOKEN"],
                "settings": {
                    "baseURL": v1_url
                },
                "models": Value::Object(models_map)
            }),
        );
    }

    let pretty = serde_json::to_string_pretty(&root)
        .map_err(|e| format!("Error serializando opencode.json: {e}"))?;
    write_atomic(&paths.opencode_config_file, pretty.as_bytes())
}
