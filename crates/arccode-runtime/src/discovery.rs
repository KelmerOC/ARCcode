//! Dynamic model discovery strictly against real provider endpoints (`/models`, `/api/tags`).
//! Zero phantom fallback models: if a provider has no API key or Ollama is unreachable and
//! SQLite has no prior real response, returns 0 models with a clear Spanish status message.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use arccode_core::model_discovery::{
    CatalogSource, DEFAULT_OLLAMA_BASE_URL, DiscoveredModel, ModelProbeStatus, PROVIDER_AI_STUDIO,
    PROVIDER_CEREBRAS, PROVIDER_OLLAMA, PROVIDER_OPENROUTER, ProviderCatalogSnapshot,
    classify_probe_response, empty_provider_snapshot, key_fingerprint, missing_key_message,
    normalize_discovered_models, ollama_not_detected_message, parse_ai_studio_models,
    parse_cerebras_models, parse_ollama_tags, parse_openrouter_models,
};
use arccode_storage::db::StorageDb;
use arccode_storage::model_cache::{
    clear_provider_cache, load_provider_catalog, save_provider_catalog,
};

use crate::providers::with_json_body;

/// Strict per-probe timeout (`20 s`). Models exceeding this are marked `✕ Timeout 20s`.
pub const PROBE_TIMEOUT_SECS: u64 = 20;

pub type DiscoveryBoxFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<DiscoveredModel>, String>> + Send + 'a>>;

pub type ProbeBoxFuture<'a> = Pin<Box<dyn Future<Output = ModelProbeStatus> + Send + 'a>>;

/// Injectable catalog discovery fetcher (`ReqwestDiscoveryFetcher` in prod, mock in tests).
pub trait ModelDiscoveryFetcher: Send + Sync {
    fn fetch_models<'a>(
        &'a self,
        provider_id: &'a str,
        api_key: Option<&'a str>,
        base_url: Option<&'a str>,
    ) -> DiscoveryBoxFuture<'a>;

    /// Executes a lightweight single-token chat probe (`max_tokens: 1` / `maxOutputTokens: 1`, `<= 20 s`)
    /// to verify whether `model_id` responds `200 OK` on the caller's credentials.
    fn probe_model_free_tier<'a>(
        &'a self,
        _provider_id: &'a str,
        _model_id: &'a str,
        _api_key: Option<&'a str>,
        _base_url: Option<&'a str>,
    ) -> ProbeBoxFuture<'a> {
        Box::pin(async move {
            ModelProbeStatus::Inconclusive {
                reason: String::from("Sonda no implementada"),
            }
        })
    }
}

/// Production `reqwest 0.13.5` (`rustls`, 0 OpenSSL) endpoint fetcher.
#[derive(Debug, Clone)]
pub struct ReqwestDiscoveryFetcher {
    cloud_client: reqwest::Client,
    local_client: reqwest::Client,
    probe_client: reqwest::Client,
}

impl Default for ReqwestDiscoveryFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl ReqwestDiscoveryFetcher {
    pub fn new() -> Self {
        let cloud_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let local_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let probe_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(PROBE_TIMEOUT_SECS))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            cloud_client,
            local_client,
            probe_client,
        }
    }

    async fn fetch_openrouter(
        &self,
        api_key: Option<&str>,
    ) -> Result<Vec<DiscoveredModel>, String> {
        let mut req = self
            .cloud_client
            .get("https://openrouter.ai/api/v1/models")
            .header("HTTP-Referer", "https://arccode.local")
            .header("X-Title", "ARCcode");
        if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
            req = req.bearer_auth(key);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("OpenRouter /models sin conexión: {e}"))?;
        let status = resp.status().as_u16();
        let body = resp.text().await.map_err(|e| e.to_string())?;
        if status != 200 {
            return Err(format!(
                "OpenRouter /models respondió HTTP {status}: {}",
                short_body(&body)
            ));
        }
        let payload: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| format!("JSON OpenRouter inválido: {e}"))?;
        Ok(parse_openrouter_models(&payload))
    }

    async fn fetch_ai_studio(&self, api_key: Option<&str>) -> Result<Vec<DiscoveredModel>, String> {
        let key = api_key
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .ok_or_else(|| missing_key_message(PROVIDER_AI_STUDIO, true))?;

        let mut all = Vec::new();
        let mut page_token: Option<String> = None;

        for _ in 0..5 {
            let url = match &page_token {
                Some(tok) => format!(
                    "https://generativelanguage.googleapis.com/v1beta/models?pageSize=200&pageToken={tok}"
                ),
                None => String::from(
                    "https://generativelanguage.googleapis.com/v1beta/models?pageSize=200",
                ),
            };
            let resp = self
                .cloud_client
                .get(url)
                .header("x-goog-api-key", key)
                .send()
                .await
                .map_err(|e| format!("Error de red al consultar Google AI Studio: {e}"))?;
            let status = resp.status().as_u16();
            let body = resp.text().await.map_err(|e| e.to_string())?;
            if status != 200 {
                return Err(format!(
                    "Google AI Studio respondió HTTP {status}: {}",
                    short_body(&body)
                ));
            }
            let payload: serde_json::Value =
                serde_json::from_str(&body).map_err(|e| format!("JSON AI Studio inválido: {e}"))?;
            all.extend(parse_ai_studio_models(&payload));
            page_token = payload
                .get("nextPageToken")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if page_token.is_none() {
                break;
            }
        }

        normalize_discovered_models(PROVIDER_AI_STUDIO, &mut all);
        Ok(all)
    }

    async fn fetch_cerebras(&self, api_key: Option<&str>) -> Result<Vec<DiscoveredModel>, String> {
        let key = api_key
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .ok_or_else(|| missing_key_message(PROVIDER_CEREBRAS, true))?;

        let resp = self
            .cloud_client
            .get("https://api.cerebras.ai/v1/models")
            .bearer_auth(key)
            .send()
            .await
            .map_err(|e| format!("Error de red al consultar Cerebras: {e}"))?;
        let status = resp.status().as_u16();
        let body = resp.text().await.map_err(|e| e.to_string())?;
        if status != 200 {
            return Err(format!(
                "Cerebras respondió HTTP {status}: {}",
                short_body(&body)
            ));
        }
        let payload: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| format!("JSON Cerebras inválido: {e}"))?;
        Ok(parse_cerebras_models(&payload))
    }

    async fn fetch_ollama(&self, base_url: Option<&str>) -> Result<Vec<DiscoveredModel>, String> {
        let base = base_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_OLLAMA_BASE_URL)
            .trim_end_matches('/');
        let url = format!("{base}/api/tags");

        let resp = self
            .local_client
            .get(&url)
            .send()
            .await
            .map_err(|_| ollama_not_detected_message(true))?;
        let status = resp.status().as_u16();
        let body = resp.text().await.map_err(|e| e.to_string())?;
        if status != 200 {
            return Err(format!(
                "Ollama respondió HTTP {status}: {}",
                short_body(&body)
            ));
        }
        let payload: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| format!("JSON Ollama inválido: {e}"))?;
        Ok(parse_ollama_tags(&payload))
    }
}

impl ReqwestDiscoveryFetcher {
    async fn execute_probe_request(&self, req: reqwest::RequestBuilder) -> ModelProbeStatus {
        match req.send().await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let body = resp.text().await.unwrap_or_default();
                classify_probe_response(status, &body)
            }
            Err(err) => {
                if err.is_timeout() {
                    ModelProbeStatus::Degraded {
                        short_tag: String::from("Timeout 20s"),
                        reason: String::from("La sonda excedió 20 segundos sin respuesta."),
                    }
                } else {
                    ModelProbeStatus::Inconclusive {
                        reason: format!("Error de red al sondear: {err}"),
                    }
                }
            }
        }
    }

    async fn probe_ai_studio_model(
        &self,
        model_id: &str,
        api_key: Option<&str>,
    ) -> ModelProbeStatus {
        let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) else {
            return ModelProbeStatus::Inconclusive {
                reason: missing_key_message(PROVIDER_AI_STUDIO, true),
            };
        };
        let clean_model = model_id.strip_prefix("models/").unwrap_or(model_id);
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{clean_model}:generateContent"
        );
        let payload = serde_json::json!({
            "contents": [{ "role": "user", "parts": [{ "text": "hi" }] }],
            "generationConfig": { "maxOutputTokens": 1 }
        });
        let req = with_json_body(
            self.probe_client.post(url).header("x-goog-api-key", key),
            &payload,
        );
        self.execute_probe_request(req).await
    }

    async fn probe_openai_compat_model(
        &self,
        provider_id: &str,
        url: String,
        model_id: &str,
        api_key: Option<&str>,
        requires_key: bool,
    ) -> ModelProbeStatus {
        let clean_key = api_key.map(str::trim).filter(|k| !k.is_empty());
        if requires_key && clean_key.is_none() {
            return ModelProbeStatus::Inconclusive {
                reason: missing_key_message(provider_id, true),
            };
        }

        let payload = serde_json::json!({
            "model": model_id,
            "max_tokens": 1,
            "stream": false,
            "messages": [{ "role": "user", "content": "hi" }]
        });
        let mut req = self.probe_client.post(url);
        if let Some(key) = clean_key {
            req = req.bearer_auth(key);
        }
        if provider_id == PROVIDER_OPENROUTER {
            req = req
                .header("HTTP-Referer", "https://arccode.local")
                .header("X-Title", "ARCcode");
        }
        self.execute_probe_request(with_json_body(req, &payload))
            .await
    }
}

impl ModelDiscoveryFetcher for ReqwestDiscoveryFetcher {
    fn fetch_models<'a>(
        &'a self,
        provider_id: &'a str,
        api_key: Option<&'a str>,
        base_url: Option<&'a str>,
    ) -> DiscoveryBoxFuture<'a> {
        Box::pin(async move {
            match provider_id {
                PROVIDER_OPENROUTER => self.fetch_openrouter(api_key).await,
                PROVIDER_AI_STUDIO => self.fetch_ai_studio(api_key).await,
                PROVIDER_CEREBRAS => self.fetch_cerebras(api_key).await,
                PROVIDER_OLLAMA => self.fetch_ollama(base_url).await,
                other => Err(format!("Proveedor desconocido: {other}")),
            }
        })
    }

    fn probe_model_free_tier<'a>(
        &'a self,
        provider_id: &'a str,
        model_id: &'a str,
        api_key: Option<&'a str>,
        base_url: Option<&'a str>,
    ) -> ProbeBoxFuture<'a> {
        Box::pin(async move {
            match provider_id {
                PROVIDER_AI_STUDIO => self.probe_ai_studio_model(model_id, api_key).await,
                PROVIDER_OPENROUTER => {
                    self.probe_openai_compat_model(
                        provider_id,
                        String::from("https://openrouter.ai/api/v1/chat/completions"),
                        model_id,
                        api_key,
                        true,
                    )
                    .await
                }
                PROVIDER_CEREBRAS => {
                    self.probe_openai_compat_model(
                        provider_id,
                        String::from("https://api.cerebras.ai/v1/chat/completions"),
                        model_id,
                        api_key,
                        true,
                    )
                    .await
                }
                PROVIDER_OLLAMA => {
                    let base = base_url
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(DEFAULT_OLLAMA_BASE_URL)
                        .trim_end_matches('/');
                    self.probe_openai_compat_model(
                        provider_id,
                        format!("{base}/v1/chat/completions"),
                        model_id,
                        None,
                        false,
                    )
                    .await
                }
                _ => {
                    if let Some(base) = base_url.map(str::trim).filter(|s| !s.is_empty()) {
                        let base = base.trim_end_matches('/');
                        let endpoint = if base.ends_with("/v1") {
                            format!("{base}/chat/completions")
                        } else {
                            format!("{base}/v1/chat/completions")
                        };
                        self.probe_openai_compat_model(
                            provider_id,
                            endpoint,
                            model_id,
                            api_key,
                            api_key.is_some_and(|k| !k.trim().is_empty()),
                        )
                        .await
                    } else {
                        ModelProbeStatus::Inconclusive {
                            reason: format!(
                                "Sin endpoint de chat configurado para sondear {provider_id}"
                            ),
                        }
                    }
                }
            }
        })
    }
}

/// Returns `true` when `provider_id` strictly requires an API key even to list models.
pub fn provider_requires_key_for_discovery(provider_id: &str) -> bool {
    matches!(provider_id, PROVIDER_AI_STUDIO | PROVIDER_CEREBRAS)
}

/// Synchronous pre-check before network fetch:
/// - If `provider_id` requires an API key (`ai_studio`, `cerebras`) and none is set -> returns `Ok(empty_snapshot)`.
/// - If `force_refresh` -> clears `PaidOnly` overrides and requests live fetch (`Err(None)`).
/// - If fresh SQLite cache exists -> returns `Ok(cached)`.
pub fn lookup_fresh_or_stale_cache(
    db: &StorageDb,
    provider_id: &str,
    api_key: Option<&str>,
    now_ms: i64,
    ttl_ms: i64,
    force_refresh: bool,
) -> Result<ProviderCatalogSnapshot, Option<ProviderCatalogSnapshot>> {
    let has_key = api_key.is_some_and(|k| !k.trim().is_empty());
    if provider_requires_key_for_discovery(provider_id) && !has_key {
        return Ok(empty_provider_snapshot(
            provider_id,
            Some(missing_key_message(provider_id, true)),
        ));
    }

    let fp = key_fingerprint(api_key);
    if force_refresh {
        return Err(None);
    }
    match load_provider_catalog(db, provider_id, &fp, now_ms, ttl_ms) {
        Ok(Some(mut cached)) if !cached.stale => {
            if provider_id == PROVIDER_OPENROUTER && !has_key {
                cached.last_error = Some(missing_key_message(PROVIDER_OPENROUTER, true));
            }
            Ok(cached)
        }
        Ok(Some(stale)) => Err(Some(stale)),
        _ => Err(None),
    }
}

/// Synchronous post-fetch commit:
/// Saves ONLY real API responses into SQLite; never injects phantom fallback models.
pub fn commit_discovered_catalog(
    db: &StorageDb,
    provider_id: &str,
    api_key: Option<&str>,
    now_ms: i64,
    ttl_ms: i64,
    fetch_res: Result<Vec<DiscoveredModel>, String>,
    stale_fallback: Option<ProviderCatalogSnapshot>,
) -> ProviderCatalogSnapshot {
    let has_key = api_key.is_some_and(|k| !k.trim().is_empty());
    let fp = key_fingerprint(api_key);

    match fetch_res {
        Ok(models) => {
            if models.is_empty() {
                let _ = clear_provider_cache(db, provider_id);
                let empty_msg = if provider_id == PROVIDER_OLLAMA {
                    Some(String::from(
                        "Ollama detectado, pero no tiene modelos descargados",
                    ))
                } else {
                    Some(String::from("La API no devolvió modelos disponibles"))
                };
                return ProviderCatalogSnapshot {
                    provider_id: provider_id.to_string(),
                    models: Vec::new(),
                    updated_at_ms: now_ms,
                    source: CatalogSource::Live,
                    stale: false,
                    last_error: empty_msg,
                };
            }

            let _ = save_provider_catalog(db, provider_id, &models, now_ms, CatalogSource::Live);
            let mut snap = load_provider_catalog(db, provider_id, &fp, now_ms, ttl_ms)
                .ok()
                .flatten()
                .unwrap_or(ProviderCatalogSnapshot {
                    provider_id: provider_id.to_string(),
                    models,
                    updated_at_ms: now_ms,
                    source: CatalogSource::Live,
                    stale: false,
                    last_error: None,
                });
            snap.source = CatalogSource::Live;
            snap.stale = false;
            snap.last_error = (provider_id == PROVIDER_OPENROUTER && !has_key)
                .then(|| missing_key_message(PROVIDER_OPENROUTER, true));
            snap
        }
        Err(err) => {
            if provider_id == PROVIDER_OLLAMA {
                let _ = clear_provider_cache(db, provider_id);
                return empty_provider_snapshot(provider_id, Some(err));
            }
            if let Some(mut cached) = stale_fallback.or_else(|| {
                load_provider_catalog(db, provider_id, &fp, now_ms, ttl_ms)
                    .ok()
                    .flatten()
            }) {
                cached.last_error = Some(err);
                return cached;
            }
            empty_provider_snapshot(provider_id, Some(err))
        }
    }
}

/// Resolves a provider catalog obeying:
/// Live real API -> SQLite cache of previous real API response -> Empty (0 phantom models).
#[allow(clippy::too_many_arguments)]
pub async fn resolve_provider_catalog(
    db: &StorageDb,
    fetcher: &dyn ModelDiscoveryFetcher,
    provider_id: &str,
    api_key: Option<&str>,
    base_url: Option<&str>,
    now_ms: i64,
    ttl_ms: i64,
    force_refresh: bool,
) -> ProviderCatalogSnapshot {
    let stale_fallback = match lookup_fresh_or_stale_cache(
        db,
        provider_id,
        api_key,
        now_ms,
        ttl_ms,
        force_refresh,
    ) {
        Ok(fresh) => return fresh,
        Err(stale) => stale,
    };

    let fetch_res = fetcher.fetch_models(provider_id, api_key, base_url).await;
    commit_discovered_catalog(
        db,
        provider_id,
        api_key,
        now_ms,
        ttl_ms,
        fetch_res,
        stale_fallback,
    )
}

/// Loads initial provider catalog offline without touching network (`SqliteCache` -> `Empty`).
pub fn load_initial_provider_snapshot(
    db: &StorageDb,
    provider_id: &str,
    api_key: Option<&str>,
    now_ms: i64,
    ttl_ms: i64,
) -> ProviderCatalogSnapshot {
    let has_key = api_key.is_some_and(|k| !k.trim().is_empty());
    if provider_requires_key_for_discovery(provider_id) && !has_key {
        return empty_provider_snapshot(provider_id, Some(missing_key_message(provider_id, true)));
    }

    if provider_id == PROVIDER_OLLAMA {
        // Local daemon presence is always checked live rather than assuming previous session state.
        return empty_provider_snapshot(provider_id, Some(ollama_not_detected_message(true)));
    }

    let fp = key_fingerprint(api_key);
    if let Ok(Some(mut cached)) = load_provider_catalog(db, provider_id, &fp, now_ms, ttl_ms) {
        if provider_id == PROVIDER_OPENROUTER && !has_key {
            cached.last_error = Some(missing_key_message(PROVIDER_OPENROUTER, true));
        }
        return cached;
    }

    let msg = if provider_id == PROVIDER_OPENROUTER && !has_key {
        Some(missing_key_message(PROVIDER_OPENROUTER, true))
    } else {
        None
    };
    empty_provider_snapshot(provider_id, msg)
}

fn short_body(body: &str) -> String {
    body.trim().chars().take(160).collect()
}
