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

pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_secs(8);
pub const DEFAULT_SYNC_PROBE_BUDGET: Duration = Duration::from_secs(9);
pub const DEFAULT_DAILY_QUOTA_COOLDOWN_SECS: i64 = 6 * 3600;
pub const PERMANENT_FAIL_CACHE_TTL_SECS: i64 = 15 * 60;
pub const OPENROUTER_NORMAL_REFRESH_CAP: usize = 12;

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

#[derive(Clone, Debug, Default)]
pub struct ProbeKeyOptions {
    pub prioritized_ids: BTreeSet<String>,
    pub previous_models: Vec<ProbedModel>,
    pub force: bool,
    pub sync_budget: Option<Duration>,
}

#[derive(Clone, Debug)]
pub struct KeyProbeOutcome {
    pub key_valid: bool,
    pub daily_quota_exhausted: bool,
    pub error: Option<String>,
    pub models: Vec<ProbedModel>,
    pub remaining_models: Vec<DiscoveredModel>,
}

/// Returns `true` when an upstream 429 body indicates a per-model quota of 0 (e.g. Google
/// `limit: 0` / `"quotaValue": "0"`), which only disqualifies that specific model and MUST NOT
/// put the entire API key into cooldown.
pub fn is_model_quota_zero(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("limit: 0")
        || lower.contains("\"quotavalue\":\"0\"")
        || lower.contains("\"quotavalue\": \"0\"")
        || lower.contains("cuota en 0")
}

/// Returns `true` when an upstream 429 body indicates an account/key-level daily or billing
/// quota exhaustion (e.g. OpenRouter `free-models-per-day`, `add 10 credits`, Google
/// `exceeded your current quota` without `limit: 0`). Always returns `false` for `ModelQuotaZero`.
pub fn is_daily_quota_exhausted(body: &str) -> bool {
    if is_model_quota_zero(body) {
        return false;
    }
    let lower = body.to_ascii_lowercase();
    lower.contains("free-models-per-day")
        || lower.contains("add 10 credits")
        || lower.contains("insufficient_quota")
        || lower.contains("daily limit")
        || lower.contains("check your plan and billing details")
        || lower.contains("exceeded your current quota")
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

fn extract_json_error_message(val: &Value) -> Option<(Option<u16>, String)> {
    let target = val
        .as_array()
        .and_then(|arr| arr.first())
        .unwrap_or(val);
    let embedded_code = parse_embedded_code(target.pointer("/error/code"))
        .or_else(|| parse_embedded_code(target.get("code")));
    let msg = target
        .pointer("/error/message")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| target.get("message").and_then(Value::as_str).map(str::to_owned))
        .or_else(|| target.get("error").and_then(Value::as_str).map(str::to_owned))
        .or_else(|| target.get("detail").and_then(Value::as_str).map(str::to_owned))
        .or_else(|| {
            target
                .get("detail")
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
            target
                .pointer("/error/type")
                .and_then(Value::as_str)
                .or_else(|| target.get("type").and_then(Value::as_str))
                .map(str::to_owned)
        })?;
    Some((embedded_code, msg))
}

fn extract_partial_json_message(raw: &str) -> Option<String> {
    let idx = raw.find("\"message\"")?;
    let after_key = &raw[idx + "\"message\"".len()..];
    let colon = after_key.find(':')?;
    let after_colon = after_key[colon + 1..].trim_start();
    let rest = after_colon.strip_prefix('"')?;
    let mut out = String::new();
    let mut escaped = false;
    for ch in rest.chars() {
        if escaped {
            match ch {
                'n' | 'r' | 't' => out.push(' '),
                other => out.push(other),
            }
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            break;
        }
        out.push(ch);
    }
    let clean = out.trim();
    (!clean.is_empty()).then(|| clean.to_owned())
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let suffix = "...";
    let budget = max_bytes.saturating_sub(suffix.len());
    let mut end = 0usize;
    for (idx, ch) in s.char_indices() {
        let next = idx + ch.len_utf8();
        if next > budget {
            break;
        }
        end = next;
    }
    format!("{}{}", s[..end].trim_end(), suffix)
}

/// Formats any upstream provider error (including multiline JSON objects or Google AI Studio
/// JSON arrays `[{"error":{"code":429,"message":"..."}}]`) into a clean single-line summary
/// of at most 140 UTF-8 bytes without raw JSON braces, brackets, or line breaks.
pub fn format_concise_provider_error(status: Option<u16>, raw_body: &str) -> String {
    let trimmed = raw_body.trim();
    let mut embedded_code: Option<u16> = None;
    let extracted_msg: Option<String> = if trimmed.is_empty() {
        None
    } else if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if let Some((code, msg)) = extract_json_error_message(&val) {
            embedded_code = code;
            Some(msg)
        } else {
            None
        }
    } else {
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("<!doctype") || lower.starts_with("<html") {
            None
        } else if trimmed.starts_with('{') || trimmed.starts_with('[') {
            extract_partial_json_message(trimmed)
        } else {
            Some(trimmed.to_owned())
        }
    };

    let effective_code = status.or(embedded_code);
    let cleaned = extracted_msg
        .map(|m| {
            m.replace(['{', '}', '[', ']'], " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|s| !s.is_empty());

    let fallback = match effective_code {
        Some(401) => "Clave invalida",
        Some(402) => "Requiere saldo o plan",
        Some(403) => "Acceso denegado",
        Some(404) => "Modelo no encontrado",
        Some(422) => "Entrada rechazada por filtro de seguridad",
        Some(429) => {
            if is_model_quota_zero(trimmed) {
                "Cuota del modelo en 0"
            } else if is_daily_quota_exhausted(trimmed) {
                "Cuota diaria agotada"
            } else {
                "Limite de tasa excedido"
            }
        }
        _ => "Error del proveedor",
    };

    let reason = cleaned.as_deref().unwrap_or(fallback);
    let combined = match effective_code {
        Some(code) => {
            let prefix = format!("HTTP {code}:");
            if reason.starts_with(&prefix) {
                reason.to_owned()
            } else {
                format!("HTTP {code}: {reason}")
            }
        }
        None => reason.to_owned(),
    };
    truncate_utf8_bytes(&combined, 140)
}

pub fn extract_hidden_body_error(body: &Value) -> Option<(u16, String)> {
    let target = body.as_array().and_then(|a| a.first()).unwrap_or(body);
    if let Some(err) = target.get("error") {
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
    if target.get("object").and_then(Value::as_str) == Some("error")
        || target.get("type").and_then(Value::as_str) == Some("error")
    {
        let code = parse_embedded_code(target.get("code")).unwrap_or(500);
        let msg = target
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
        extract_json_error_message(&val).map(|(_, m)| m)
    } else {
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("<!doctype") || lower.starts_with("<html") {
            None
        } else if trimmed.starts_with('{') || trimmed.starts_with('[') {
            extract_partial_json_message(trimmed)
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
        let concise = format_concise_provider_error(Some(status.as_u16()), &text);
        return Err(redactor.redact(&format!(
            "{} devolvio {} al listar modelos",
            spec.display_name, concise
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

#[derive(Clone, Debug)]
enum ProbeAbortReason {
    AuthError(String),
    DailyQuotaExhausted(String),
}

fn looks_like_reasoning_model(model_id: &str, reasoning_supported: bool) -> bool {
    if reasoning_supported {
        return true;
    }
    let lower = model_id.to_ascii_lowercase();
    lower.contains("thinking")
        || lower.contains("reason")
        || lower.contains("-r1")
        || lower.contains("/r1")
        || lower.contains("qwq")
        || lower.contains("gemini-2.5")
        || lower.contains("gemini-3")
}

fn build_probe_payload(
    spec: &ProviderSpec,
    model_id: &str,
    reasoning_supported: bool,
    minimize_reasoning: bool,
) -> (Value, bool) {
    let mut body = json!({
        "model": model_id,
        "messages": [{"role": "user", "content": "ping"}],
        "max_tokens": 1,
        "stream": false
    });
    if !minimize_reasoning || !looks_like_reasoning_model(model_id, reasoning_supported) {
        return (body, false);
    }
    if let Some(obj) = body.as_object_mut() {
        match spec.id {
            "google" => {
                obj.insert(
                    "extra_body".to_owned(),
                    json!({ "google": { "thinking_config": { "thinking_budget": 0 } } }),
                );
                return (body, true);
            }
            "openrouter" => {
                obj.insert(
                    "reasoning".to_owned(),
                    json!({ "effort": "low", "exclude": true }),
                );
                return (body, true);
            }
            _ => {
                obj.insert("reasoning_effort".to_owned(), json!("low"));
                return (body, true);
            }
        }
    }
    (body, false)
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
    probe_single_model_detailed(
        client,
        spec,
        api_key,
        model,
        meta,
        timeout,
        overrides,
        redactor,
    )
    .await
    .0
}

async fn probe_single_model_detailed(
    client: &Client,
    spec: &ProviderSpec,
    api_key: Option<&str>,
    model: &DiscoveredModel,
    meta: Option<&CatalogModelMeta>,
    timeout: Duration,
    overrides: &EndpointOverrides,
    redactor: &SecretRedactor,
) -> (ProbedModel, Option<ProbeAbortReason>) {
    let url = effective_chat_url(spec, overrides.chat_url.as_deref());
    let now = Utc::now();
    let display_name = meta
        .and_then(|m| m.name.clone())
        .unwrap_or_else(|| model.name.clone());
    let context_limit = meta.and_then(|m| m.context_limit);
    let output_limit = meta.and_then(|m| m.output_limit);
    let tools_supported = meta.and_then(|m| m.tools_supported).unwrap_or(true);
    let reasoning_supported = meta.and_then(|m| m.reasoning_supported).unwrap_or(false);

    let (mut body, mut used_reasoning_knob) =
        build_probe_payload(spec, &model.id, reasoning_supported, true);

    let max_attempts: usize = if spec.rps_limit == Some(1) && should_enforce_pace(spec, overrides) {
        2
    } else {
        1
    };

    let mut attempt = 0usize;
    while attempt < max_attempts {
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
                    return (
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
                        },
                        None,
                    );
                }
                return (
                    ProbedModel {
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
                    },
                    None,
                );
            }
            Ok(resp) => {
                let code = resp.status().as_u16();
                let retry_ms = if code == 429 {
                    parse_retry_after_ms(resp.headers())
                } else {
                    None
                };
                let text = resp.text().await.unwrap_or_default();

                // If the minimal reasoning-budget parameter caused HTTP 400, retry once cleanly
                // without that extra parameter so strict providers still probe accurately.
                if code == 400 && used_reasoning_knob {
                    let (plain, _) =
                        build_probe_payload(spec, &model.id, reasoning_supported, false);
                    body = plain;
                    used_reasoning_knob = false;
                    continue;
                }

                if code == 429 && is_daily_quota_exhausted(&text) {
                    let probed = classify_http_failure(
                        model,
                        display_name,
                        code,
                        &text,
                        meta,
                        redactor,
                        now,
                    );
                    let concise = redactor.redact(&format_concise_provider_error(Some(429), &text));
                    return (probed, Some(ProbeAbortReason::DailyQuotaExhausted(concise)));
                }

                if code == 429 && attempt + 1 < max_attempts {
                    let wait_ms = retry_ms.unwrap_or(1500);
                    tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                    attempt += 1;
                    continue;
                }
                if (200..300).contains(&code) {
                    if let Ok(parsed) = serde_json::from_str::<Value>(&text)
                        && let Some((hidden_code, msg)) = extract_hidden_body_error(&parsed)
                    {
                        let probed = classify_http_failure(
                            model,
                            display_name,
                            hidden_code,
                            &msg,
                            meta,
                            redactor,
                            now,
                        );
                        let abort = if probed.status == ModelProbeStatus::AuthError {
                            Some(ProbeAbortReason::AuthError(probed.status_label.clone()))
                        } else if hidden_code == 429 && is_daily_quota_exhausted(&msg) {
                            let concise =
                                redactor.redact(&format_concise_provider_error(Some(429), &msg));
                            Some(ProbeAbortReason::DailyQuotaExhausted(concise))
                        } else {
                            None
                        };
                        return (probed, abort);
                    }
                    return (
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
                        },
                        None,
                    );
                }
                let probed =
                    classify_http_failure(model, display_name, code, &text, meta, redactor, now);
                let abort = if probed.status == ModelProbeStatus::AuthError {
                    Some(ProbeAbortReason::AuthError(probed.status_label.clone()))
                } else {
                    None
                };
                return (probed, abort);
            }
        }
    }

    let probed = classify_http_failure(model, display_name, 429, "", meta, redactor, now);
    (probed, None)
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
            if is_model_quota_zero(body_text) || lower.contains("billing required") {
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

fn is_cached_permanent_failure(prev: &ProbedModel, now: chrono::DateTime<Utc>) -> bool {
    if prev.status != ModelProbeStatus::Error && prev.status != ModelProbeStatus::Unavailable {
        return false;
    }
    let is_404_or_400 =
        prev.status_label.starts_with("HTTP 404") || prev.status_label.starts_with("HTTP 400");
    if !is_404_or_400 {
        return false;
    }
    let age_secs = (now - prev.checked_at).num_seconds();
    (0..PERMANENT_FAIL_CACHE_TTL_SECS).contains(&age_secs)
}

#[allow(dead_code, clippy::too_many_arguments)]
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
    let opts = ProbeKeyOptions {
        prioritized_ids: BTreeSet::new(),
        previous_models: Vec::new(),
        force: true,
        sync_budget: None,
    };
    probe_key_models_with_options(
        client,
        spec,
        api_key,
        discovered,
        catalog_meta,
        favorites,
        timeout,
        overrides,
        redactor,
        &opts,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn probe_key_models_with_options(
    client: &Client,
    spec: &'static ProviderSpec,
    api_key: Option<&str>,
    discovered: &[DiscoveredModel],
    catalog_meta: &BTreeMap<String, CatalogModelMeta>,
    favorites: &BTreeSet<String>,
    timeout: Duration,
    overrides: &EndpointOverrides,
    redactor: &SecretRedactor,
    opts: &ProbeKeyOptions,
) -> KeyProbeOutcome {
    let chat_candidates: Vec<DiscoveredModel> = discovered
        .iter()
        .filter(|m| !is_non_chat_model(&m.id))
        .cloned()
        .collect();
    if chat_candidates.is_empty() {
        return KeyProbeOutcome {
            key_valid: true,
            daily_quota_exhausted: false,
            error: None,
            models: Vec::new(),
            remaining_models: Vec::new(),
        };
    }

    let now = Utc::now();
    let prev_map: BTreeMap<&str, &ProbedModel> = opts
        .previous_models
        .iter()
        .map(|m| (m.id.as_str(), m))
        .collect();

    let mut cached_results: Vec<ProbedModel> = Vec::new();
    let mut to_probe_ranked: Vec<(u8, u64, usize, DiscoveredModel)> = Vec::new();

    for (orig_idx, model) in chat_candidates.into_iter().enumerate() {
        if !opts.force
            && let Some(prev) = prev_map.get(model.id.as_str())
            && is_cached_permanent_failure(prev, now)
        {
            cached_results.push((*prev).clone());
            continue;
        }
        let canonical = format!("{}/{}", spec.id, model.id);
        let is_prioritized =
            opts.prioritized_ids.contains(&model.id) || favorites.contains(&canonical);
        let prev = prev_map.get(model.id.as_str()).copied();
        let reasoning = catalog_meta
            .get(&model.id)
            .and_then(|m| m.reasoning_supported)
            .unwrap_or(false);
        let (bucket, tie_latency) = if is_prioritized {
            (0u8, prev.and_then(|p| p.latency_ms).unwrap_or(0))
        } else if let Some(p) = prev {
            if p.status.is_green() {
                (1u8, p.latency_ms.unwrap_or(u64::MAX))
            } else {
                (3u8, u64::MAX)
            }
        } else if looks_like_reasoning_model(&model.id, reasoning) {
            (2u8, 1)
        } else {
            (2u8, 0)
        };
        to_probe_ranked.push((bucket, tie_latency, orig_idx, model));
    }

    to_probe_ranked.sort_by_key(|(bucket, lat, orig_idx, _)| (*bucket, *lat, *orig_idx));

    // For OpenRouter normal refresh (`force == false`), cap probing to at most
    // `OPENROUTER_NORMAL_REFRESH_CAP` prioritized models so daily free quota is preserved.
    let mut to_probe: Vec<DiscoveredModel> = Vec::with_capacity(to_probe_ranked.len());
    if spec.id == "openrouter" && !opts.force {
        for (bucket, _, _, model) in to_probe_ranked {
            if bucket == 0 || to_probe.len() < OPENROUTER_NORMAL_REFRESH_CAP {
                to_probe.push(model);
            } else if let Some(prev) = prev_map.get(model.id.as_str()) {
                cached_results.push((*prev).clone());
            }
        }
    } else {
        to_probe.extend(to_probe_ranked.into_iter().map(|(_, _, _, m)| m));
    }

    if to_probe.is_empty() {
        crate::state::sort_models(spec.id, &mut cached_results, favorites);
        return KeyProbeOutcome {
            key_valid: true,
            daily_quota_exhausted: false,
            error: None,
            models: cached_results,
            remaining_models: Vec::new(),
        };
    }

    let limiter = limiter_for_provider(spec);
    let enforce_pace = should_enforce_pace(spec, overrides);
    let budget_deadline = opts.sync_budget.map(|d| Instant::now() + d);

    let mut results = cached_results;
    let mut completed = vec![false; to_probe.len()];

    // Probe the first candidate sequentially to fail fast on 401/403 or daily quota exhaustion,
    // bounded by `sync_budget` when configured so refresh/add_key never blocks past its budget.
    let first_fut = async {
        let _permit = limiter.acquire(enforce_pace).await;
        probe_single_model_detailed(
            client,
            spec,
            api_key,
            &to_probe[0],
            catalog_meta.get(&to_probe[0].id),
            timeout,
            overrides,
            redactor,
        )
        .await
    };

    let first_outcome = match budget_deadline {
        Some(deadline) => {
            let rem = deadline.saturating_duration_since(Instant::now());
            tokio::time::timeout(rem, first_fut).await.ok()
        }
        None => Some(first_fut.await),
    };

    let Some((first_res, first_abort)) = first_outcome else {
        // Even the first model exceeded the synchronous budget: defer all models to background.
        for model in &to_probe {
            if let Some(prev) = prev_map.get(model.id.as_str()) {
                results.push((*prev).clone());
            }
        }
        crate::state::sort_models(spec.id, &mut results, favorites);
        return KeyProbeOutcome {
            key_valid: true,
            daily_quota_exhausted: false,
            error: None,
            models: results,
            remaining_models: to_probe,
        };
    };

    completed[0] = true;
    match first_abort {
        Some(ProbeAbortReason::AuthError(auth_label)) => {
            results.push(first_res);
            let now = Utc::now();
            for model in &to_probe[1..] {
                let meta = catalog_meta.get(&model.id);
                results.push(ProbedModel {
                    id: model.id.clone(),
                    name: meta
                        .and_then(|m| m.name.clone())
                        .unwrap_or_else(|| model.name.clone()),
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
                daily_quota_exhausted: false,
                error: Some(redactor.redact(&format!("Clave API rechazada ({auth_label})."))),
                models: results,
                remaining_models: Vec::new(),
            };
        }
        Some(ProbeAbortReason::DailyQuotaExhausted(concise_err)) => {
            results.push(first_res);
            for model in &to_probe[1..] {
                if let Some(prev) = prev_map.get(model.id.as_str()) {
                    results.push((*prev).clone());
                }
            }
            crate::state::sort_models(spec.id, &mut results, favorites);
            return KeyProbeOutcome {
                key_valid: true,
                daily_quota_exhausted: true,
                error: Some(redactor.redact(&concise_err)),
                models: results,
                remaining_models: Vec::new(),
            };
        }
        None => {
            results.push(first_res);
        }
    }

    let max_in_flight = probe_policy_for(spec).max_concurrency.max(1);
    let mut next_idx = 1usize;
    let mut join_set: tokio::task::JoinSet<(usize, ProbedModel, Option<ProbeAbortReason>)> =
        tokio::task::JoinSet::new();

    let spawn_one = |idx: usize,
                     model: DiscoveredModel,
                     join_set: &mut tokio::task::JoinSet<(
        usize,
        ProbedModel,
        Option<ProbeAbortReason>,
    )>| {
        let limiter = limiter.clone();
        let client = client.clone();
        let meta = catalog_meta.get(&model.id).cloned();
        let overrides = overrides.clone();
        let key_owned = api_key.map(str::to_owned);
        let known_secrets: Vec<String> = key_owned.iter().cloned().collect();
        join_set.spawn(async move {
            let _permit = limiter.acquire(enforce_pace).await;
            let local_redactor = SecretRedactor::new();
            for s in &known_secrets {
                local_redactor.register(s);
            }
            let (probed, abort) = probe_single_model_detailed(
                &client,
                spec,
                key_owned.as_deref(),
                &model,
                meta.as_ref(),
                timeout,
                &overrides,
                &local_redactor,
            )
            .await;
            (idx, probed, abort)
        });
    };

    while next_idx < to_probe.len() && join_set.len() < max_in_flight {
        if budget_deadline.is_some_and(|d| Instant::now() >= d) {
            break;
        }
        spawn_one(next_idx, to_probe[next_idx].clone(), &mut join_set);
        next_idx += 1;
    }

    let mut aborted_auth: Option<String> = None;
    let mut aborted_daily: Option<String> = None;

    while !join_set.is_empty() {
        let next_item = match budget_deadline {
            Some(deadline) => {
                let rem = deadline.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    join_set.abort_all();
                    break;
                }
                match tokio::time::timeout(rem, join_set.join_next()).await {
                    Ok(opt) => opt,
                    Err(_) => {
                        join_set.abort_all();
                        break;
                    }
                }
            }
            None => join_set.join_next().await,
        };

        let Some(joined) = next_item else {
            break;
        };
        let Ok((idx, probed, abort)) = joined else {
            continue;
        };
        completed[idx] = true;
        results.push(probed);

        if let Some(reason) = abort {
            join_set.abort_all();
            match reason {
                ProbeAbortReason::AuthError(msg) => aborted_auth = Some(msg),
                ProbeAbortReason::DailyQuotaExhausted(msg) => aborted_daily = Some(msg),
            }
            break;
        }

        if next_idx < to_probe.len() && budget_deadline.is_none_or(|d| Instant::now() < d) {
            spawn_one(next_idx, to_probe[next_idx].clone(), &mut join_set);
            next_idx += 1;
        }
    }

    if let Some(auth_label) = aborted_auth {
        crate::state::sort_models(spec.id, &mut results, favorites);
        return KeyProbeOutcome {
            key_valid: false,
            daily_quota_exhausted: false,
            error: Some(redactor.redact(&format!("Clave API rechazada ({auth_label})."))),
            models: results,
            remaining_models: Vec::new(),
        };
    }

    if let Some(concise_err) = aborted_daily {
        for (idx, model) in to_probe.iter().enumerate() {
            if !completed[idx]
                && let Some(prev) = prev_map.get(model.id.as_str())
            {
                results.push((*prev).clone());
            }
        }
        crate::state::sort_models(spec.id, &mut results, favorites);
        return KeyProbeOutcome {
            key_valid: true,
            daily_quota_exhausted: true,
            error: Some(redactor.redact(&concise_err)),
            models: results,
            remaining_models: Vec::new(),
        };
    }

    let mut remaining_models: Vec<DiscoveredModel> = Vec::new();
    for (idx, model) in to_probe.into_iter().enumerate() {
        if !completed[idx] {
            if let Some(prev) = prev_map.get(model.id.as_str()) {
                results.push((*prev).clone());
            }
            remaining_models.push(model);
        }
    }

    let all_auth_error = !results.is_empty()
        && remaining_models.is_empty()
        && results
            .iter()
            .all(|m| m.status == ModelProbeStatus::AuthError);
    crate::state::sort_models(spec.id, &mut results, favorites);
    KeyProbeOutcome {
        key_valid: !all_auth_error,
        daily_quota_exhausted: false,
        error: all_auth_error.then(|| {
            let reason = results
                .first()
                .map(|m| m.status_label.as_str())
                .unwrap_or("HTTP 401/403");
            redactor.redact(&format!("Clave API rechazada ({reason})."))
        }),
        models: results,
        remaining_models,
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
