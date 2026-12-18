use crate::providers::{
    DiscoveredModel, ProviderSpec, effective_chat_url, effective_models_url, parse_provider_models,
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
            min_interval: Duration::from_millis(1050),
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

struct ProviderProbeLimiter {
    semaphore: Arc<Semaphore>,
    next_slot: tokio::sync::Mutex<Instant>,
    min_interval: Duration,
}

impl ProviderProbeLimiter {
    fn new(policy: ProbePolicy) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(policy.max_concurrency.max(1))),
            next_slot: tokio::sync::Mutex::new(Instant::now()),
            min_interval: policy.min_interval,
        }
    }

    async fn acquire(&self, enforce_pace: bool) -> OwnedSemaphorePermit {
        let permit = self
            .semaphore
            .clone()
            .acquire_owned()
            .await
            .expect("probe semaphore");
        if enforce_pace && !self.min_interval.is_zero() {
            let mut next = self.next_slot.lock().await;
            let now = Instant::now();
            if *next > now {
                tokio::time::sleep(*next - now).await;
            }
            *next = Instant::now() + self.min_interval;
        }
        permit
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
    if overrides.chat_url.is_some() {
        return false;
    }
    let env_key = format!(
        "ARCCODE_TEST_{}_CHAT_URL",
        spec.id.to_ascii_uppercase().replace('-', "_")
    );
    std::env::var_os(&env_key).is_none()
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

    let limiter = limiter_for_provider(spec);
    let enforce_pace = should_enforce_pace(spec, overrides);

    // Probe the first candidate sequentially to fail fast on 401/403 invalid API keys.
    let first = &discovered[0];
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
    let mut handles = Vec::new();
    for model in discovered.iter().skip(1).cloned() {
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
        error: any_auth_error.then(|| "Clave API rechazada (HTTP 401/403).".to_owned()),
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
        assert_eq!(probe_policy_for(find_provider("mistral").unwrap()).max_concurrency, 1);
        assert_eq!(probe_policy_for(find_provider("nvidia-nim").unwrap()).max_concurrency, 1);
        assert_eq!(probe_policy_for(find_provider("sambanova").unwrap()).max_concurrency, 1);
        assert_eq!(probe_policy_for(find_provider("ollama").unwrap()).max_concurrency, 1);
        assert_eq!(probe_policy_for(find_provider("google").unwrap()).max_concurrency, 2);
        assert_eq!(probe_policy_for(find_provider("cerebras").unwrap()).max_concurrency, 2);
        assert_eq!(probe_policy_for(find_provider("groq").unwrap()).max_concurrency, 2);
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
