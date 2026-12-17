use crate::providers::{
    DiscoveredModel, ProviderSpec, effective_chat_url, effective_models_url, parse_provider_models,
};
use crate::redact::SecretRedactor;
use crate::state::{ModelProbeStatus, ProbedModel};
use chrono::Utc;
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_PROBE_CONCURRENCY: usize = 3;

#[derive(Clone, Debug, Default)]
pub struct CatalogModelMeta {
    pub name: Option<String>,
    pub context_limit: Option<u64>,
    pub output_limit: Option<u64>,
    pub tools_supported: Option<bool>,
    pub reasoning_supported: Option<bool>,
}

#[derive(Clone, Debug, Default)]
pub struct EndpointOverrides {
    pub models_url: Option<String>,
    pub chat_url: Option<String>,
}

#[derive(Clone, Debug)]
pub struct KeyProbeOutcome {
    pub key_valid: bool,
    pub error: Option<String>,
    pub models: Vec<ProbedModel>,
}

pub fn extract_hidden_body_error(body: &Value) -> Option<(u16, String)> {
    if let Some(err) = body.get("error") {
        let code = err
            .get("code")
            .and_then(|c| {
                c.as_u64()
                    .map(|n| n as u16)
                    .or_else(|| c.as_str().and_then(|s| s.parse::<u16>().ok()))
            })
            .unwrap_or(500);
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| err.as_str())
            .unwrap_or("Provider returned embedded error")
            .to_owned();
        let lower = msg.to_ascii_lowercase();
        let normalized_code = if code == 429 || lower.contains("rate limit") || lower.contains("quota") {
            429
        } else if code == 401 || code == 403 || lower.contains("unauthorized") || lower.contains("invalid api key") {
            401
        } else if code == 402 || lower.contains("billing required") || lower.contains("limit: 0") {
            402
        } else {
            code
        };
        return Some((normalized_code, msg));
    }
    if body.get("type").and_then(Value::as_str) == Some("error") {
        let msg = body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Upstream returned error payload")
            .to_owned();
        return Some((500, msg));
    }
    None
}

pub async fn fetch_provider_models(
    client: &Client,
    spec: &ProviderSpec,
    api_key: Option<&str>,
    overrides: &EndpointOverrides,
    redactor: &SecretRedactor,
) -> Result<Vec<DiscoveredModel>, String> {
    let url = effective_models_url(spec, overrides.models_url.as_deref());
    let mut req = client.get(&url).timeout(Duration::from_secs(15));
    if let Some(key) = api_key.filter(|k| !k.is_empty()) {
        if spec.id == "google" {
            req = req.header("x-goog-api-key", key);
        } else {
            req = req.bearer_auth(key);
        }
    }
    let resp = req
        .send()
        .await
        .map_err(|e| redactor.redact(&format!("Error consultando modelos de {}: {e}", spec.display_name)))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| redactor.redact(&format!("Error leyendo catalogo de {}: {e}", spec.display_name)))?;
    if !status.is_success() {
        return Err(redactor.redact(&format!(
            "{} devolvio HTTP {} al listar modelos: {}",
            spec.display_name,
            status.as_u16(),
            text.chars().take(200).collect::<String>()
        )));
    }
    let payload: Value = serde_json::from_str(&text)
        .map_err(|e| format!("JSON invalido desde {} /models: {e}", spec.display_name))?;
    Ok(parse_provider_models(spec.id, &payload))
}

pub async fn probe_single_model(
    client: &Client,
    spec: &ProviderSpec,
    api_key: Option<&str>,
    model: &DiscoveredModel,
    meta: Option<&CatalogModelMeta>,
    timeout: Duration,
    overrides: &EndpointOverrides,
    redactor: &SecretRedactor,
) -> ProbedModel {
    let url = effective_chat_url(spec, overrides.chat_url.as_deref());
    let started = Instant::now();
    let body = json!({
        "model": model.id,
        "messages": [{"role": "user", "content": "ping"}],
        "max_tokens": 1,
        "temperature": 0,
        "stream": false
    });
    let mut req = client.post(&url).timeout(timeout).json(&body);
    if let Some(key) = api_key.filter(|k| !k.is_empty()) {
        req = req.bearer_auth(key);
    }

    let now = Utc::now();
    let display_name = meta
        .and_then(|m| m.name.clone())
        .unwrap_or_else(|| model.name.clone());
    let context_limit = meta.and_then(|m| m.context_limit);
    let output_limit = meta.and_then(|m| m.output_limit);
    let tools_supported = meta.and_then(|m| m.tools_supported).unwrap_or(true);
    let reasoning_supported = meta.and_then(|m| m.reasoning_supported).unwrap_or(false);

    let send_res = req.send().await;
    let elapsed_ms = started.elapsed().as_millis().max(1) as u64;

    match send_res {
        Err(err) => {
            if err.is_timeout() || started.elapsed() >= timeout {
                ProbedModel {
                    id: model.id.clone(),
                    name: display_name,
                    status: ModelProbeStatus::Timeout,
                    status_label: "Sin respuesta (>20s)".to_owned(),
                    latency_ms: None,
                    context_limit,
                    output_limit,
                    tools_supported,
                    reasoning_supported,
                    checked_at: now,
                }
            } else {
                ProbedModel {
                    id: model.id.clone(),
                    name: display_name,
                    status: ModelProbeStatus::Error,
                    status_label: redactor.redact(&format!("Error de red: {err}"))
                        .chars()
                        .take(90)
                        .collect(),
                    latency_ms: None,
                    context_limit,
                    output_limit,
                    tools_supported,
                    reasoning_supported,
                    checked_at: now,
                }
            }
        }
        Ok(resp) => {
            let code = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            if code >= 200 && code < 300 {
                if let Ok(parsed) = serde_json::from_str::<Value>(&text)
                    && let Some((hidden_code, msg)) = extract_hidden_body_error(&parsed)
                {
                    return classify_http_failure(
                        model,
                        display_name,
                        hidden_code,
                        &msg,
                        meta,
                        redactor,
                        now,
                    );
                }
                ProbedModel {
                    id: model.id.clone(),
                    name: display_name,
                    status: ModelProbeStatus::Ok,
                    status_label: format!("{:.1}s", (elapsed_ms as f64) / 1000.0),
                    latency_ms: Some(elapsed_ms),
                    context_limit,
                    output_limit,
                    tools_supported,
                    reasoning_supported,
                    checked_at: now,
                }
            } else {
                classify_http_failure(model, display_name, code, &text, meta, redactor, now)
            }
        }
    }
}

fn classify_http_failure(
    model: &DiscoveredModel,
    display_name: String,
    code: u16,
    body_text: &str,
    meta: Option<&CatalogModelMeta>,
    redactor: &SecretRedactor,
    now: chrono::DateTime<Utc>,
) -> ProbedModel {
    let lower = body_text.to_ascii_lowercase();
    let (status, status_label) = if code == 401 || code == 403 {
        if lower.contains("billing") || lower.contains("limit: 0") {
            (ModelProbeStatus::Unavailable, "No disponible en free tier".to_owned())
        } else {
            (ModelProbeStatus::AuthError, "Clave invalida".to_owned())
        }
    } else if code == 402 || lower.contains("billing required") || lower.contains("limit: 0") {
        (ModelProbeStatus::Unavailable, "No disponible en free tier".to_owned())
    } else if code == 429 {
        (ModelProbeStatus::RateLimited, "Limite 429".to_owned())
    } else {
        (
            ModelProbeStatus::Error,
            redactor.redact(&format!("HTTP {code}")),
        )
    };
    ProbedModel {
        id: model.id.clone(),
        name: display_name,
        status,
        status_label,
        latency_ms: None,
        context_limit: meta.and_then(|m| m.context_limit),
        output_limit: meta.and_then(|m| m.output_limit),
        tools_supported: meta.and_then(|m| m.tools_supported).unwrap_or(true),
        reasoning_supported: meta.and_then(|m| m.reasoning_supported).unwrap_or(false),
        checked_at: now,
    }
}

pub async fn probe_key_models(
    client: &Client,
    spec: &'static ProviderSpec,
    api_key: Option<&str>,
    discovered: &[DiscoveredModel],
    catalog_meta: &BTreeMap<String, CatalogModelMeta>,
    favorites: &BTreeSet<String>,
    timeout: Duration,
    overrides: &EndpointOverrides,
    redactor: &SecretRedactor,
) -> KeyProbeOutcome {
    if discovered.is_empty() {
        return KeyProbeOutcome {
            key_valid: true,
            error: None,
            models: Vec::new(),
        };
    }

    // Probe the first candidate sequentially to fail fast on 401/403 invalid API keys.
    let first = &discovered[0];
    let first_res = probe_single_model(
        client,
        spec,
        api_key,
        first,
        catalog_meta.get(&first.id),
        timeout,
        overrides,
        redactor,
    )
    .await;

    if first_res.status == ModelProbeStatus::AuthError {
        let mut results = vec![first_res];
        let now = Utc::now();
        for model in &discovered[1..] {
            let meta = catalog_meta.get(&model.id);
            results.push(ProbedModel {
                id: model.id.clone(),
                name: meta.and_then(|m| m.name.clone()).unwrap_or_else(|| model.name.clone()),
                status: ModelProbeStatus::AuthError,
                status_label: "Clave invalida".to_owned(),
                latency_ms: None,
                context_limit: meta.and_then(|m| m.context_limit),
                output_limit: meta.and_then(|m| m.output_limit),
                tools_supported: meta.and_then(|m| m.tools_supported).unwrap_or(true),
                reasoning_supported: meta.and_then(|m| m.reasoning_supported).unwrap_or(false),
                checked_at: now,
            });
        }
        crate::state::sort_models(spec.id, &mut results, favorites);
        return KeyProbeOutcome {
            key_valid: false,
            error: Some("Clave API rechazada (HTTP 401/403).".to_owned()),
            models: results,
        };
    }

    let mut results = vec![first_res];
    let concurrency = if spec.rps_limit == Some(1) {
        1
    } else {
        MAX_PROBE_CONCURRENCY
    };
    let sem = Arc::new(Semaphore::new(concurrency));
    let mut handles = Vec::new();
    for model in discovered.iter().skip(1).cloned() {
        let permit_sem = sem.clone();
        let client = client.clone();
        let meta = catalog_meta.get(&model.id).cloned();
        let overrides = overrides.clone();
        let key_owned = api_key.map(str::to_owned);
        let pace_delay = if spec.rps_limit == Some(1) {
            Some(Duration::from_millis(1050))
        } else {
            None
        };
        let known_secrets: Vec<String> = key_owned.iter().cloned().collect();
        handles.push(tokio::spawn(async move {
            let _permit = permit_sem.acquire_owned().await.expect("semaphore");
            if let Some(d) = pace_delay {
                tokio::time::sleep(d).await;
            }
            let local_redactor = SecretRedactor::new();
            for s in &known_secrets {
                local_redactor.register(s);
            }
            probe_single_model(
                &client,
                spec,
                key_owned.as_deref(),
                &model,
                meta.as_ref(),
                timeout,
                &overrides,
                &local_redactor,
            )
            .await
        }));
    }

    for h in handles {
        if let Ok(item) = h.await {
            results.push(item);
        }
    }

    let any_auth_error = results
        .iter()
        .all(|m| m.status == ModelProbeStatus::AuthError);
    crate::state::sort_models(spec.id, &mut results, favorites);
    KeyProbeOutcome {
        key_valid: !any_auth_error,
        error: any_auth_error.then(|| "Clave API rechazada (HTTP 401/403).".to_owned()),
        models: results,
    }
}
