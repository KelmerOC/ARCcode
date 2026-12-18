use crate::providers::{
    DiscoveredModel, ProviderSpec, effective_chat_url, effective_models_url, is_non_chat_model,
    parse_provider_models,
};
use crate::redact::SecretRedactor;
use crate::state::{ModelProbeStatus, ProbedModel};
use chrono::Utc;
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbePolicy {
    pub max_concurrency: usize,
    pub min_interval: Duration,
}

pub fn probe_policy_for(spec: &ProviderSpec) -> ProbePolicy {
    if spec.rps_limit == Some(1) {
        return ProbePolicy {
            max_concurrency: 1,
            min_interval: Duration::from_millis(1150),
        };
    }
    match spec.id {
        "google" => ProbePolicy {
            max_concurrency: 2,
            min_interval: Duration::from_millis(350),
        },
        "openrouter" => ProbePolicy {
            max_concurrency: 1,
            min_interval: Duration::from_millis(650),
        },
        "cerebras" => ProbePolicy {
            max_concurrency: 2,
            min_interval: Duration::from_millis(250),
        },
        "groq" => ProbePolicy {
            max_concurrency: 2,
            min_interval: Duration::from_millis(350),
        },
        "nvidia-nim" => ProbePolicy {
            max_concurrency: 1,
            min_interval: Duration::from_millis(450),
        },
        "sambanova" => ProbePolicy {
            max_concurrency: 1,
            min_interval: Duration::from_millis(650),
        },
        "ollama" => ProbePolicy {
            max_concurrency: 1,
            min_interval: Duration::from_millis(50),
        },
        _ => ProbePolicy {
            max_concurrency: 2,
            min_interval: Duration::from_millis(300),
        },
    }
}

pub(crate) struct ProbePermit {
    _semaphore_permit: OwnedSemaphorePermit,
    next_slot: Arc<Mutex<Instant>>,
    min_interval: Duration,
    enforce_pace: bool,
}

impl Drop for ProbePermit {
    fn drop(&mut self) {
        if self.enforce_pace && !self.min_interval.is_zero() {
            let mut next = self.next_slot.lock().unwrap_or_else(|e| e.into_inner());
            let target = Instant::now() + self.min_interval;
            if target > *next {
                *next = target;
            }
        }
    }
}

struct ProviderProbeLimiter {
    semaphore: Arc<Semaphore>,
    next_slot: Arc<Mutex<Instant>>,
    min_interval: Duration,
}

impl ProviderProbeLimiter {
    fn new(policy: ProbePolicy) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(policy.max_concurrency.max(1))),
            next_slot: Arc::new(Mutex::new(Instant::now())),
            min_interval: policy.min_interval,
        }
    }

    async fn acquire(&self, enforce_pace: bool) -> ProbePermit {
        let permit = self
            .semaphore
            .clone()
            .acquire_owned()
            .await
            .expect("probe semaphore");
        if enforce_pace && !self.min_interval.is_zero() {
            let wait = {
                let next = self.next_slot.lock().unwrap_or_else(|e| e.into_inner());
                next.saturating_duration_since(Instant::now())
            };
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            let mut next = self.next_slot.lock().unwrap_or_else(|e| e.into_inner());
            *next = Instant::now() + self.min_interval;
        }
        ProbePermit {
            _semaphore_permit: permit,
            next_slot: self.next_slot.clone(),
            min_interval: self.min_interval,
            enforce_pace,
        }
    }
}

fn limiter_for_provider(spec: &'static ProviderSpec) -> Arc<ProviderProbeLimiter> {
    static LIMITERS: OnceLock<Mutex<BTreeMap<&'static str, Arc<ProviderProbeLimiter>>>> =
        OnceLock::new();
    let registry = LIMITERS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut guard = registry.lock().expect("limiter registry lock");
    guard
        .entry(spec.id)
        .or_insert_with(|| Arc::new(ProviderProbeLimiter::new(probe_policy_for(spec))))
        .clone()
}

pub(crate) async fn acquire_probe_permit(
    spec: &'static ProviderSpec,
    overrides: &EndpointOverrides,
) -> ProbePermit {
    let limiter = limiter_for_provider(spec);
    let enforce_pace = should_enforce_pace(spec, overrides);
    limiter.acquire(enforce_pace).await
}

pub const OFFLINE_MARK: &str = "[offline] ";

pub fn is_offline_error(msg: &str) -> bool {
    msg.starts_with(OFFLINE_MARK)
}

/// True when a catalog error means the key itself was rejected (401/403, or Google's 400 invalid key).
pub fn is_auth_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("http 401")
        || lower.contains("http 403")
        || lower.contains("api key not valid")
        || lower.contains("api_key_invalid")
}

pub(crate) fn should_enforce_pace(spec: &ProviderSpec, overrides: &EndpointOverrides) -> bool {
    if std::env::var("ARCCODE_TEST_ENFORCE_PACE").as_deref() == Ok("1") {
        return true;
    }
    if overrides.chat_url.is_some() || overrides.models_url.is_some() {
        return false;
    }
    let chat_env = format!(
        "ARCCODE_TEST_{}_CHAT_URL",
        spec.id.to_ascii_uppercase().replace('-', "_")
    );
    let models_env = format!(
        "ARCCODE_TEST_{}_MODELS_URL",
        spec.id.to_ascii_uppercase().replace('-', "_")
    );
    std::env::var_os(&chat_env).is_none() && std::env::var_os(&models_env).is_none()
}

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

fn parse_embedded_code(val: Option<&Value>) -> Option<u16> {
    val.and_then(|c| {
        c.as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|&n| (400..=599).contains(&n))
            .or_else(|| {
                c.as_str()
                    .and_then(|s| s.parse::<u16>().ok())
                    .filter(|&n| (400..=599).contains(&n))
            })
    })
}

pub fn extract_hidden_body_error(body: &Value) -> Option<(u16, String)> {
    if let Some(err) = body.get("error") {
        let code = parse_embedded_code(err.get("code")).unwrap_or(500);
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
    if body.get("object").and_then(Value::as_str) == Some("error")
        || body.get("type").and_then(Value::as_str) == Some("error")
    {
        let code = parse_embedded_code(body.get("code")).unwrap_or(500);
        let msg = body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Upstream returned error payload")
            .to_owned();
        let lower = msg.to_ascii_lowercase();
        let normalized_code = if code == 429 || lower.contains("rate limit") || lower.contains("capacity") {
            429
        } else if code == 401 || lower.contains("unauthorized") || lower.contains("invalid api key") {
            401
        } else if code == 402 || lower.contains("payment") || lower.contains("billing") {
            402
        } else {
            code
        };
        return Some((normalized_code, msg));
    }
    None
}

fn extract_error_reason(body_text: &str, redactor: &SecretRedactor) -> Option<String> {
    let trimmed = body_text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let raw_msg: Option<String> = if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        val.pointer("/error/message")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| val.get("message").and_then(Value::as_str).map(str::to_owned))
            .or_else(|| val.get("error").and_then(Value::as_str).map(str::to_owned))
            .or_else(|| val.get("detail").and_then(Value::as_str).map(str::to_owned))
            .or_else(|| {
                val.get("detail")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|first| {
                        first
                            .get("msg")
                            .and_then(Value::as_str)
                            .or_else(|| first.as_str())
                    })
                    .map(str::to_owned)
            })
            .or_else(|| {
                val.pointer("/error/type")
                    .and_then(Value::as_str)
                    .or_else(|| val.get("type").and_then(Value::as_str))
                    .map(str::to_owned)
            })
    } else {
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("<!doctype") || lower.starts_with("<html") {
            None
        } else {
            trimmed
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map(str::to_owned)
        }
    };

    let msg = raw_msg?;
    let collapsed = msg.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = redactor.redact(&collapsed);
    let clean = clean.trim();
    if clean.is_empty() {
        return None;
    }
    let char_count = clean.chars().count();
    if char_count > 64 {
        let truncated: String = clean.chars().take(63).collect();
        Some(format!("{truncated}…"))
    } else {
        Some(clean.to_owned())
    }
}

fn format_http_label(code: u16, detail: Option<&str>, fallback: Option<&str>) -> String {
    if let Some(reason) = detail.filter(|s| !s.trim().is_empty()) {
        format!("HTTP {code}: {reason}")
    } else if let Some(fb) = fallback.filter(|s| !s.trim().is_empty()) {
        format!("HTTP {code}: {fb}")
    } else {
        format!("HTTP {code}")
    }
}

pub async fn fetch_provider_models(
    client: &Client,
    spec: &'static ProviderSpec,
    api_key: Option<&str>,
    overrides: &EndpointOverrides,
    redactor: &SecretRedactor,
) -> Result<Vec<DiscoveredModel>, String> {
    let _permit = if spec.rps_limit == Some(1) {
        Some(acquire_probe_permit(spec, overrides).await)
    } else {
        None
    };
    let url = effective_models_url(spec, overrides.models_url.as_deref());
    let mut req = client
        .get(&url)
        .header("accept", "application/json")
        .timeout(Duration::from_secs(15));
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
        .map_err(|e| {
            redactor.redact(&format!(
                "{OFFLINE_MARK}Sin conexion con {} al listar modelos: {e}",
                spec.display_name
            ))
        })?;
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

fn parse_retry_after_ms(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let raw = headers.get("retry-after")?.to_str().ok()?.trim();
    let secs = raw.parse::<f64>().ok()?;
    if !secs.is_finite() || secs <= 0.0 {
        return None;
    }
    Some(((secs * 1000.0).ceil() as u64).clamp(1200, 3000))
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
    let body = json!({
        "model": model.id,
        "messages": [{"role": "user", "content": "ping"}],
        "max_tokens": 1,
        "stream": false
    });

    let now = Utc::now();
    let display_name = meta
        .and_then(|m| m.name.clone())
        .unwrap_or_else(|| model.name.clone());
    let context_limit = meta.and_then(|m| m.context_limit);
    let output_limit = meta.and_then(|m| m.output_limit);
    let tools_supported = meta.and_then(|m| m.tools_supported).unwrap_or(true);
    let reasoning_supported = meta.and_then(|m| m.reasoning_supported).unwrap_or(false);

    let max_attempts: usize = if spec.rps_limit == Some(1) && should_enforce_pace(spec, overrides) {
        2
    } else {
        1
    };

    for attempt in 0..max_attempts {
        let started = Instant::now();
        let mut req = client
            .post(&url)
            .header("accept", "application/json")
            .timeout(timeout)
            .json(&body);
        if let Some(key) = api_key.filter(|k| !k.is_empty()) {
            req = req.bearer_auth(key);
        }

        let send_res = req.send().await;
        let elapsed_ms = started.elapsed().as_millis().max(1) as u64;

        match send_res {
            Err(err) => {
                if err.is_timeout() || started.elapsed() >= timeout {
                    return ProbedModel {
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
                    };
                }
                return ProbedModel {
                    id: model.id.clone(),
                    name: display_name,
                    status: ModelProbeStatus::Error,
                    status_label: redactor
                        .redact(&format!("Error de red: {err}"))
                        .chars()
                        .take(90)
                        .collect(),
                    latency_ms: None,
                    context_limit,
                    output_limit,
                    tools_supported,
                    reasoning_supported,
                    checked_at: now,
                };
            }
            Ok(resp) => {
                let code = resp.status().as_u16();
                let retry_ms = if code == 429 {
                    parse_retry_after_ms(resp.headers())
                } else {
                    None
                };
                let text = resp.text().await.unwrap_or_default();
                if code == 429 && attempt + 1 < max_attempts {
                    let wait_ms = retry_ms.unwrap_or(1500);
                    tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                    continue;
                }
                if (200..300).contains(&code) {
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
                    return ProbedModel {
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
                    };
                }
                return classify_http_failure(model, display_name, code, &text, meta, redactor, now);
            }
        }
    }

    classify_http_failure(model, display_name, 429, "", meta, redactor, now)
}

pub(crate) fn classify_http_failure(
    model: &DiscoveredModel,
    display_name: String,
    code: u16,
    body_text: &str,
    meta: Option<&CatalogModelMeta>,
    redactor: &SecretRedactor,
    now: chrono::DateTime<Utc>,
) -> ProbedModel {
    let detail = extract_error_reason(body_text, redactor);
    let lower = body_text.to_ascii_lowercase();
    let (status, status_label) = match code {
        401 => (
            ModelProbeStatus::AuthError,
            format_http_label(401, detail.as_deref(), Some("Clave invalida")),
        ),
        402 => (
            ModelProbeStatus::Unavailable,
            format_http_label(402, detail.as_deref(), Some("Requiere saldo o plan")),
        ),
        403 => {
            let is_model_or_plan_restriction = lower.contains("billing")
                || lower.contains("limit: 0")
                || lower.contains("credit")
                || lower.contains("subscription")
                || lower.contains("tier")
                || lower.contains("plan")
                || lower.contains("model")
                || lower.contains("not allowed");
            if is_model_or_plan_restriction {
                (
                    ModelProbeStatus::Unavailable,
                    format_http_label(403, detail.as_deref(), Some("Sin acceso al modelo")),
                )
            } else {
                (
                    ModelProbeStatus::AuthError,
                    format_http_label(403, detail.as_deref(), Some("Acceso denegado")),
                )
            }
        }
        429 => {
            if lower.contains("limit: 0") || lower.contains("billing required") {
                (
                    ModelProbeStatus::Unavailable,
                    format_http_label(429, detail.as_deref(), Some("Cuota en 0")),
                )
            } else {
                (
                    ModelProbeStatus::RateLimited,
                    format_http_label(429, detail.as_deref(), Some("Limite 429")),
                )
            }
        }
        _ => (
            ModelProbeStatus::Error,
            format_http_label(code, detail.as_deref(), None),
        ),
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
    let chat_candidates: Vec<DiscoveredModel> = discovered
        .iter()
        .filter(|m| !is_non_chat_model(&m.id))
        .cloned()
        .collect();
    if chat_candidates.is_empty() {
        return KeyProbeOutcome {
            key_valid: true,
            error: None,
            models: Vec::new(),
        };
    }

    let limiter = limiter_for_provider(spec);
    let enforce_pace = should_enforce_pace(spec, overrides);

    // Probe the first candidate sequentially to fail fast on 401/403 invalid API keys.
    let first = &chat_candidates[0];
    let first_res = {
        let _permit = limiter.acquire(enforce_pace).await;
        probe_single_model(
            client,
            spec,
            api_key,
            first,
            catalog_meta.get(&first.id),
            timeout,
            overrides,
            redactor,
        )
        .await
    };

    if first_res.status == ModelProbeStatus::AuthError {
        let auth_label = first_res.status_label.clone();
        let mut results = vec![first_res];
        let now = Utc::now();
        for model in &chat_candidates[1..] {
            let meta = catalog_meta.get(&model.id);
            results.push(ProbedModel {
                id: model.id.clone(),
                name: meta.and_then(|m| m.name.clone()).unwrap_or_else(|| model.name.clone()),
                status: ModelProbeStatus::AuthError,
                status_label: auth_label.clone(),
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
            error: Some(format!("Clave API rechazada ({auth_label}).")),
            models: results,
        };
    }

    let mut results = vec![first_res];
    let mut handles = Vec::new();
    for model in chat_candidates.into_iter().skip(1) {
        let limiter = limiter.clone();
        let client = client.clone();
        let meta = catalog_meta.get(&model.id).cloned();
        let overrides = overrides.clone();
        let key_owned = api_key.map(str::to_owned);
        let known_secrets: Vec<String> = key_owned.iter().cloned().collect();
        handles.push(tokio::spawn(async move {
            let _permit = limiter.acquire(enforce_pace).await;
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
        error: any_auth_error.then(|| {
            let reason = results
                .first()
                .map(|m| m.status_label.as_str())
                .unwrap_or("HTTP 401/403");
            format!("Clave API rechazada ({reason}).")
        }),
        models: results,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::find_provider;
    use axum::{Router, extract::State, routing::post};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;

    #[test]
    fn provider_probe_policies_bound_free_tier_concurrency() {
        assert_eq!(probe_policy_for(find_provider("openrouter").unwrap()).max_concurrency, 1);
        let mistral_policy = probe_policy_for(find_provider("mistral").unwrap());
        assert_eq!(mistral_policy.max_concurrency, 1);
        assert!(mistral_policy.min_interval >= Duration::from_millis(1100));
        assert_eq!(probe_policy_for(find_provider("nvidia-nim").unwrap()).max_concurrency, 1);
        assert_eq!(probe_policy_for(find_provider("sambanova").unwrap()).max_concurrency, 1);
        assert_eq!(probe_policy_for(find_provider("ollama").unwrap()).max_concurrency, 1);
        assert_eq!(probe_policy_for(find_provider("google").unwrap()).max_concurrency, 2);
        assert_eq!(probe_policy_for(find_provider("cerebras").unwrap()).max_concurrency, 2);
        assert_eq!(probe_policy_for(find_provider("groq").unwrap()).max_concurrency, 2);
    }

    #[test]
    fn classify_http_failure_preserves_real_http_code_and_reason() {
        let model = DiscoveredModel {
            id: "mistral-small-latest".to_owned(),
            name: "Mistral Small".to_owned(),
        };
        let redactor = SecretRedactor::new();
        redactor.register("mistral-secret-key-987654321");
        let now = Utc::now();

        let p402 = classify_http_failure(
            &model,
            model.name.clone(),
            402,
            r#"{"object":"error","message":"Payment required for this workspace","type":"payment_required","code":"1300"}"#,
            None,
            &redactor,
            now,
        );
        assert_eq!(p402.status, ModelProbeStatus::Unavailable);
        assert_eq!(p402.status_label, "HTTP 402: Payment required for this workspace");
        assert!(!p402.status_label.contains("No disponible en free tier"));

        let p429 = classify_http_failure(
            &model,
            model.name.clone(),
            429,
            r#"{"object":"error","message":"Requests rate limit exceeded"}"#,
            None,
            &redactor,
            now,
        );
        assert_eq!(p429.status, ModelProbeStatus::RateLimited);
        assert_eq!(p429.status_label, "HTTP 429: Requests rate limit exceeded");

        let p403_model = classify_http_failure(
            &model,
            model.name.clone(),
            403,
            r#"{"object":"error","message":"Model codestral-latest not allowed on current tier"}"#,
            None,
            &redactor,
            now,
        );
        assert_eq!(p403_model.status, ModelProbeStatus::Unavailable);
        assert!(p403_model.status_label.starts_with("HTTP 403: Model codestral-latest"));

        let p400 = classify_http_failure(
            &model,
            model.name.clone(),
            400,
            r#"{"detail":"Invalid model parameters"}"#,
            None,
            &redactor,
            now,
        );
        assert_eq!(p400.status, ModelProbeStatus::Error);
        assert_eq!(p400.status_label, "HTTP 400: Invalid model parameters");

        let p401 = classify_http_failure(
            &model,
            model.name.clone(),
            401,
            r#"{"message":"Unauthorized key mistral-secret-key-987654321"}"#,
            None,
            &redactor,
            now,
        );
        assert_eq!(p401.status, ModelProbeStatus::AuthError);
        assert!(p401.status_label.starts_with("HTTP 401:"));
        assert!(!p401.status_label.contains("mistral-secret-key-987654321"));
        assert!(p401.status_label.contains("[REDACTED]"));
    }

    #[test]
    fn extract_hidden_body_error_recognizes_mistral_object_error() {
        let payload = json!({
            "object": "error",
            "message": "Service tier capacity exceeded for this model.",
            "type": "service_tier_capacity_exceeded",
            "code": "429"
        });
        let extracted = extract_hidden_body_error(&payload).expect("mistral error");
        assert_eq!(extracted.0, 429);
        assert!(extracted.1.contains("Service tier capacity exceeded"));
    }

    #[derive(Clone, Default)]
    struct MockCounter {
        in_flight: Arc<AtomicUsize>,
        max_in_flight: Arc<AtomicUsize>,
    }

    async fn spawn_concurrency_mock() -> (String, MockCounter) {
        let counter = MockCounter::default();
        let app = Router::new()
            .route(
                "/chat",
                post(|State(st): State<MockCounter>| async move {
                    let cur = st.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    st.max_in_flight.fetch_max(cur, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(35)).await;
                    st.in_flight.fetch_sub(1, Ordering::SeqCst);
                    axum::Json(json!({
                        "id": "ok",
                        "choices": [{ "message": { "role": "assistant", "content": "pong" } }]
                    }))
                }),
            )
            .with_state(counter.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://127.0.0.1:{}/chat", addr.port()), counter)
    }

    #[tokio::test]
    async fn concurrent_key_probes_respect_provider_concurrency_cap() {
        for prov_id in ["openrouter", "google"] {
            let spec = find_provider(prov_id).unwrap();
            let policy = probe_policy_for(spec);
            let (chat_url, counter) = spawn_concurrency_mock().await;
            let client = Client::new();
            let discovered: Vec<DiscoveredModel> = (0..6)
                .map(|i| DiscoveredModel {
                    id: format!("m-{i}"),
                    name: format!("Model {i}"),
                })
                .collect();
            let overrides = EndpointOverrides {
                models_url: None,
                chat_url: Some(chat_url),
            };
            let meta = BTreeMap::new();
            let favs = BTreeSet::new();
            let redactor = SecretRedactor::new();

            let (out1, out2) = tokio::join!(
                probe_key_models(
                    &client,
                    spec,
                    Some("k1"),
                    &discovered,
                    &meta,
                    &favs,
                    Duration::from_secs(5),
                    &overrides,
                    &redactor,
                ),
                probe_key_models(
                    &client,
                    spec,
                    Some("k2"),
                    &discovered,
                    &meta,
                    &favs,
                    Duration::from_secs(5),
                    &overrides,
                    &redactor,
                )
            );
            assert!(out1.key_valid && out1.models.iter().all(|m| m.status.is_green()));
            assert!(out2.key_valid && out2.models.iter().all(|m| m.status.is_green()));
            let observed = counter.max_in_flight.load(Ordering::SeqCst);
            assert!(
                observed <= policy.max_concurrency,
                "provider {prov_id} exceeded max_concurrency {}: observed {observed}",
                policy.max_concurrency
            );
        }
    }
}
