use crate::prober::{EndpointOverrides, extract_hidden_body_error};
use crate::providers::{effective_chat_url, find_provider, normalize_provider_id};
use crate::redact::SecretRedactor;
use crate::state::{KeyStatus, ModelTarget, RouterState};
use crate::vault::VaultBackend;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use chrono::Utc;
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

pub const MAX_COOLDOWN_SECS: i64 = 900;
const BASE_429_COOLDOWN_SECS: i64 = 30;
pub const DEFAULT_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct RouteExecution {
    pub provider: String,
    pub model: String,
    pub key_id: String,
    pub key_label: String,
    pub rotations: u64,
    pub model_fallbacks: u64,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct RevolverOutcome {
    pub status: StatusCode,
    pub content_type: String,
    pub body: Bytes,
    pub route: Option<RouteExecution>,
}

enum AttemptOutcome {
    SuccessJson {
        status: StatusCode,
        body: Bytes,
        prompt_tokens: u64,
        completion_tokens: u64,
    },
    SuccessStream {
        status: StatusCode,
        first_chunk: Bytes,
        upstream: reqwest::Response,
    },
    RotateKey {
        reason: String,
        kind: FailureKind,
        retry_after_secs: Option<i64>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FailureKind {
    InvalidKey,
    RateLimited,
    Transient,
}

fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<i64> {
    let raw = headers.get("retry-after")?.to_str().ok()?.trim();
    raw.parse::<i64>().ok().filter(|&v| v > 0)
}

pub fn resolve_candidate_chain(
    state: &RouterState,
    requested_model: &str,
    allow_fallback_models: bool,
) -> Result<Vec<ModelTarget>, String> {
    let trimmed = requested_model.trim();
    if let Some(combo_id) = trimmed.strip_prefix("combo/") {
        let combo = state
            .combos
            .iter()
            .find(|c| c.id == combo_id || c.name.eq_ignore_ascii_case(combo_id))
            .ok_or_else(|| format!("Combo '{combo_id}' no encontrado."))?;
        if combo.models.is_empty() {
            return Err(format!("El combo '{}' no tiene modelos configurados.", combo.name));
        }
        return Ok(combo.models.clone());
    }

    let primary = ModelTarget::parse(trimmed)?;
    let mut chain = vec![primary.clone()];
    if allow_fallback_models {
        for fav in &state.favorites {
            if let Ok(target) = ModelTarget::parse(fav)
                && target != primary
                && !chain.contains(&target)
            {
                chain.push(target);
            }
        }
        if let Some(prov_state) = state.providers.get(&primary.provider) {
            for key in &prov_state.keys {
                for m in &key.models {
                    if m.status.is_green() {
                        let target = ModelTarget {
                            provider: primary.provider.clone(),
                            model: m.id.clone(),
                        };
                        if !chain.contains(&target) {
                            chain.push(target);
                        }
                    }
                }
            }
        }
    }
    Ok(chain)
}

fn select_key_order(
    state: &RouterState,
    provider_id: &str,
    preferred_key_id: Option<&str>,
    attempted_keys: &HashSet<String>,
    now_ms: i64,
) -> Vec<(usize, String, String, String, bool)> {
    let Some(prov) = state.providers.get(provider_id) else {
        return Vec::new();
    };
    let len = prov.keys.len();
    if len == 0 {
        return Vec::new();
    }

    let mut ready = Vec::new();
    let mut cooling = Vec::new();

    for offset in 0..len {
        let idx = (prov.active_index + offset) % len;
        let rec = &prov.keys[idx];
        if !rec.enabled || rec.status == KeyStatus::InvalidKey {
            continue;
        }
        if attempted_keys.contains(&rec.key_id) {
            continue;
        }
        let cooldown_until = rec.cooldown_until_ms.unwrap_or(0);
        let entry = (
            idx,
            rec.key_id.clone(),
            rec.label.clone(),
            rec.credential_target.clone(),
            cooldown_until > now_ms && rec.status == KeyStatus::Cooldown,
            cooldown_until,
        );
        if entry.4 {
            cooling.push(entry);
        } else {
            ready.push(entry);
        }
    }

    if let Some(pref) = preferred_key_id
        && let Some(pos) = ready.iter().position(|e| e.1 == pref)
    {
        let item = ready.remove(pos);
        ready.insert(0, item);
    }

    // Half-Open safety valve: if all remaining keys are in cooldown, try the earliest-expiring one once.
    cooling.sort_by_key(|e| e.5);
    if ready.is_empty() && !cooling.is_empty() {
        let first_cool = cooling.remove(0);
        ready.push(first_cool);
    }

    ready
        .into_iter()
        .map(|(idx, id, label, target, half_open, _)| (idx, id, label, target, half_open))
        .collect()
}

pub fn apply_bounded_cooldown(
    consecutive_429s: u32,
    retry_after_secs: Option<i64>,
    now_ms: i64,
) -> (u32, i64) {
    let next_count = consecutive_429s.saturating_add(1);
    let exp = BASE_429_COOLDOWN_SECS.saturating_mul(1i64 << next_count.saturating_sub(1).min(5));
    let secs = retry_after_secs
        .map(|r| r.max(1))
        .unwrap_or(exp)
        .min(MAX_COOLDOWN_SECS);
    (next_count, now_ms + secs * 1000)
}

fn update_key_failure_in_state(
    state: &mut RouterState,
    provider_id: &str,
    key_id: &str,
    kind: FailureKind,
    retry_after_secs: Option<i64>,
    reason: &str,
    redactor: &SecretRedactor,
    now_ms: i64,
) {
    let Some(prov) = state.providers.get_mut(provider_id) else {
        return;
    };
    let len = prov.keys.len();
    let Some(pos) = prov.keys.iter().position(|k| k.key_id == key_id) else {
        return;
    };
    let rec = &mut prov.keys[pos];
    rec.last_error = Some(redactor.redact(reason));
    match kind {
        FailureKind::InvalidKey => {
            rec.status = KeyStatus::InvalidKey;
            rec.cooldown_until_ms = None;
        }
        FailureKind::RateLimited => {
            let (next_count, until_ms) =
                apply_bounded_cooldown(rec.consecutive_429s, retry_after_secs, now_ms);
            rec.consecutive_429s = next_count;
            rec.status = KeyStatus::Cooldown;
            rec.cooldown_until_ms = Some(until_ms);
        }
        FailureKind::Transient => {
            rec.status = KeyStatus::Cooldown;
            rec.cooldown_until_ms = Some(now_ms + 15_000);
        }
    }
    if len > 1 {
        prov.active_index = (pos + 1) % len;
    }
}

fn update_key_success_in_state(
    state: &mut RouterState,
    provider_id: &str,
    key_id: &str,
    key_label: &str,
    model_id: &str,
    prompt_tokens: u64,
    completion_tokens: u64,
    rotations: u64,
    model_fallbacks: u64,
) {
    if let Some(prov) = state.providers.get_mut(provider_id)
        && let Some((pos, rec)) = prov
            .keys
            .iter_mut()
            .enumerate()
            .find(|(_, k)| k.key_id == key_id)
    {
        rec.status = KeyStatus::Active;
        rec.cooldown_until_ms = None;
        rec.consecutive_429s = 0;
        rec.last_error = None;
        prov.active_index = pos;
    }

    state.usage.total_requests = state.usage.total_requests.saturating_add(1);
    state.usage.total_prompt_tokens = state
        .usage
        .total_prompt_tokens
        .saturating_add(prompt_tokens);
    state.usage.total_completion_tokens = state
        .usage
        .total_completion_tokens
        .saturating_add(completion_tokens);
    state.usage.total_rotations = state.usage.total_rotations.saturating_add(rotations);
    state.usage.total_model_fallbacks = state
        .usage
        .total_model_fallbacks
        .saturating_add(model_fallbacks);
    state.usage.last_provider = Some(provider_id.to_owned());
    state.usage.last_model = Some(model_id.to_owned());
    state.usage.last_key_slot = Some(key_label.to_owned());

    let p_usage = state
        .usage
        .by_provider
        .entry(provider_id.to_owned())
        .or_default();
    p_usage.requests = p_usage.requests.saturating_add(1);
    p_usage.prompt_tokens = p_usage.prompt_tokens.saturating_add(prompt_tokens);
    p_usage.completion_tokens = p_usage.completion_tokens.saturating_add(completion_tokens);
    p_usage.rotations = p_usage.rotations.saturating_add(rotations);
}

fn prepare_upstream_payload(
    base_payload: &Value,
    target: &ModelTarget,
    session_hint: Option<&str>,
    preserve_cache_key: bool,
) -> Value {
    let mut payload = base_payload.clone();
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("model".to_owned(), json!(target.model));
        if preserve_cache_key
            && let Some(sess) = session_hint.filter(|s| !s.is_empty())
            && !obj.contains_key("prompt_cache_key")
            && target.provider != "google"
        {
            obj.insert("prompt_cache_key".to_owned(), json!(sess));
        }
    }
    payload
}

async fn try_upstream_once(
    client: &Client,
    url: &str,
    api_key: &str,
    payload: &Value,
    want_stream: bool,
    session_hint: Option<&str>,
    redactor: &SecretRedactor,
) -> AttemptOutcome {
    let mut req = client.post(url).timeout(Duration::from_secs(120)).json(payload);
    if !api_key.is_empty() {
        req = req.bearer_auth(api_key);
    }
    if let Some(sess) = session_hint.filter(|s| !s.is_empty()) {
        req = req.header("x-session-id", sess);
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            return AttemptOutcome::RotateKey {
                reason: redactor.redact(&format!("Error de red upstream: {e}")),
                kind: FailureKind::Transient,
                retry_after_secs: None,
            };
        }
    };

    let status = resp.status();
    let retry_after = parse_retry_after(resp.headers());

    if !status.is_success() {
        let code = status.as_u16();
        let err_body = resp.text().await.unwrap_or_default();
        let kind = if code == 401 || code == 403 {
            FailureKind::InvalidKey
        } else if code == 429 {
            FailureKind::RateLimited
        } else {
            FailureKind::Transient
        };
        return AttemptOutcome::RotateKey {
            reason: redactor.redact(&format!(
                "HTTP {code}: {}",
                err_body.chars().take(180).collect::<String>()
            )),
            kind,
            retry_after_secs: retry_after,
        };
    }

    if want_stream {
        // Peek the first chunk BEFORE returning HTTP 200 to the client so hidden errors
        // inside a 200 OK payload trigger seamless key/model rotation.
        let mut resp = resp;
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    let text = String::from_utf8_lossy(&chunk);
                    for line in text.lines() {
                        let data_line = line.trim().strip_prefix("data:").map(str::trim);
                        let candidate = data_line.unwrap_or(line.trim());
                        if candidate.starts_with('{')
                            && let Ok(val) = serde_json::from_str::<Value>(candidate)
                            && let Some((code, msg)) = extract_hidden_body_error(&val)
                        {
                            let kind = if code == 401 || code == 403 {
                                FailureKind::InvalidKey
                            } else if code == 429 {
                                FailureKind::RateLimited
                            } else {
                                FailureKind::Transient
                            };
                            return AttemptOutcome::RotateKey {
                                reason: redactor.redact(&msg),
                                kind,
                                retry_after_secs: retry_after,
                            };
                        }
                    }
                    return AttemptOutcome::SuccessStream {
                        status,
                        first_chunk: chunk,
                        upstream: resp,
                    };
                }
                Ok(None) => {
                    return AttemptOutcome::RotateKey {
                        reason: "Stream vacio cerrado por el proveedor.".to_owned(),
                        kind: FailureKind::Transient,
                        retry_after_secs: None,
                    };
                }
                Err(e) => {
                    return AttemptOutcome::RotateKey {
                        reason: redactor.redact(&format!("Error leyendo stream: {e}")),
                        kind: FailureKind::Transient,
                        retry_after_secs: None,
                    };
                }
            }
        }
    } else {
        let bytes = match resp.bytes().await {
            Ok(b) => b,
            Err(e) => {
                return AttemptOutcome::RotateKey {
                    reason: redactor.redact(&format!("Error leyendo respuesta JSON: {e}")),
                    kind: FailureKind::Transient,
                    retry_after_secs: None,
                };
            }
        };
        if let Ok(parsed) = serde_json::from_slice::<Value>(&bytes) {
            if let Some((code, msg)) = extract_hidden_body_error(&parsed) {
                let kind = if code == 401 || code == 403 {
                    FailureKind::InvalidKey
                } else if code == 429 {
                    FailureKind::RateLimited
                } else {
                    FailureKind::Transient
                };
                return AttemptOutcome::RotateKey {
                    reason: redactor.redact(&msg),
                    kind,
                    retry_after_secs: retry_after,
                };
            }
            let prompt_tokens = parsed
                .pointer("/usage/prompt_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let completion_tokens = parsed
                .pointer("/usage/completion_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            return AttemptOutcome::SuccessJson {
                status,
                body: bytes,
                prompt_tokens,
                completion_tokens,
            };
        }
        AttemptOutcome::SuccessJson {
            status,
            body: bytes,
            prompt_tokens: 0,
            completion_tokens: 0,
        }
    }
}

pub async fn execute_chat_completion(
    client: &Client,
    vault: &dyn VaultBackend,
    state_lock: &Arc<RwLock<RouterState>>,
    overrides_by_provider: &BTreeMap<String, EndpointOverrides>,
    redactor: &SecretRedactor,
    headers: &HeaderMap,
    payload: Value,
    keepalive_interval: Duration,
) -> Response {
    let requested_model = payload
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let want_stream = payload
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let preferred_key_id = headers
        .get("x-arccode-key-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let session_hint = headers
        .get("x-arccode-session")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or_else(|| {
            payload
                .get("prompt_cache_key")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    let allow_fallback_models = headers
        .get("x-arccode-fallback")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));

    let chain = {
        let guard = state_lock.read().expect("state lock");
        match resolve_candidate_chain(&guard, &requested_model, allow_fallback_models) {
            Ok(c) => c,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    [(axum::http::header::CONTENT_TYPE, "application/json")],
                    serde_json::to_vec(&json!({ "error": { "message": err, "code": 400 } })).unwrap(),
                )
                    .into_response();
            }
        }
    };

    let mut rotations = 0u64;
    let mut model_fallbacks = 0u64;
    let mut last_error = "No hay claves activas disponibles para el proveedor.".to_owned();

    for (model_idx, target) in chain.iter().enumerate() {
        if model_idx > 0 {
            model_fallbacks += 1;
        }
        let prov_id = normalize_provider_id(&target.provider);
        let Ok(spec) = find_provider(&prov_id) else {
            continue;
        };
        let overrides = overrides_by_provider
            .get(&prov_id)
            .cloned()
            .unwrap_or_default();
        let url = effective_chat_url(spec, overrides.chat_url.as_deref());
        let upstream_payload = prepare_upstream_payload(
            &payload,
            target,
            session_hint.as_deref(),
            session_hint.is_some(),
        );

        let mut attempted_keys: HashSet<String> = HashSet::new();

        loop {
            let now_ms = Utc::now().timestamp_millis();
            let candidates = {
                let guard = state_lock.read().expect("state lock");
                select_key_order(
                    &guard,
                    &prov_id,
                    preferred_key_id.as_deref(),
                    &attempted_keys,
                    now_ms,
                )
            };

            let Some((_, key_id, key_label, cred_target, _half_open)) = candidates.into_iter().next()
            else {
                if spec.local {
                    // Local Ollama works keyless.
                    attempted_keys.insert("__local__".to_owned());
                    if attempted_keys.len() > 1 {
                        break;
                    }
                    let outcome = try_upstream_once(
                        client,
                        &url,
                        "",
                        &upstream_payload,
                        want_stream,
                        session_hint.as_deref(),
                        redactor,
                    )
                    .await;
                    if let AttemptOutcome::SuccessJson { status, body, .. } = outcome {
                        return (
                            status,
                            [(axum::http::header::CONTENT_TYPE, "application/json")],
                            body,
                        )
                            .into_response();
                    }
                }
                break;
            };

            attempted_keys.insert(key_id.clone());

            let api_key = match vault.read(&cred_target) {
                Ok(Some(secret)) => {
                    redactor.register(&secret);
                    secret
                }
                Ok(None) => {
                    let mut guard = state_lock.write().expect("state lock");
                    update_key_failure_in_state(
                        &mut guard,
                        &prov_id,
                        &key_id,
                        FailureKind::InvalidKey,
                        None,
                        "Clave ausente en Windows Credential Manager.",
                        redactor,
                        now_ms,
                    );
                    last_error = "Clave ausente en Windows Credential Manager.".to_owned();
                    rotations += 1;
                    continue;
                }
                Err(e) => {
                    last_error = redactor.redact(&e);
                    rotations += 1;
                    continue;
                }
            };

            match try_upstream_once(
                client,
                &url,
                &api_key,
                &upstream_payload,
                want_stream,
                session_hint.as_deref(),
                redactor,
            )
            .await
            {
                AttemptOutcome::RotateKey {
                    reason,
                    kind,
                    retry_after_secs,
                } => {
                    last_error = reason.clone();
                    let mut guard = state_lock.write().expect("state lock");
                    update_key_failure_in_state(
                        &mut guard,
                        &prov_id,
                        &key_id,
                        kind,
                        retry_after_secs,
                        &reason,
                        redactor,
                        Utc::now().timestamp_millis(),
                    );
                    rotations += 1;
                }
                AttemptOutcome::SuccessJson {
                    status,
                    body,
                    prompt_tokens,
                    completion_tokens,
                } => {
                    {
                        let mut guard = state_lock.write().expect("state lock");
                        update_key_success_in_state(
                            &mut guard,
                            &prov_id,
                            &key_id,
                            &key_label,
                            &target.model,
                            prompt_tokens,
                            completion_tokens,
                            rotations,
                            model_fallbacks,
                        );
                    }
                    let mut resp = Response::builder()
                        .status(status)
                        .header(axum::http::header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body))
                        .expect("response");
                    attach_route_headers(
                        resp.headers_mut(),
                        &prov_id,
                        &target.model,
                        &key_label,
                        rotations,
                        model_fallbacks,
                    );
                    return resp;
                }
                AttemptOutcome::SuccessStream {
                    status,
                    first_chunk,
                    mut upstream,
                } => {
                    {
                        let mut guard = state_lock.write().expect("state lock");
                        update_key_success_in_state(
                            &mut guard,
                            &prov_id,
                            &key_id,
                            &key_label,
                            &target.model,
                            0,
                            0,
                            rotations,
                            model_fallbacks,
                        );
                    }
                    let stream = async_stream_with_keepalive(first_chunk, async move |tx| {
                        let mut last_activity = Instant::now();
                        loop {
                            let sleep = tokio::time::sleep_until(
                                (last_activity + keepalive_interval).into(),
                            );
                            tokio::select! {
                                _ = sleep => {
                                    if tx.send(Ok(Bytes::from_static(b": arccode-keepalive\n\n"))).await.is_err() {
                                        break;
                                    }
                                    last_activity = Instant::now();
                                }
                                next = upstream.chunk() => {
                                    match next {
                                        Ok(Some(chunk)) => {
                                            last_activity = Instant::now();
                                            if tx.send(Ok(chunk)).await.is_err() {
                                                break;
                                            }
                                        }
                                        Ok(None) => break,
                                        Err(_) => break,
                                    }
                                }
                            }
                        }
                    });
                    let mut resp = Response::builder()
                        .status(status)
                        .header(axum::http::header::CONTENT_TYPE, "text/event-stream")
                        .header(axum::http::header::CACHE_CONTROL, "no-cache")
                        .body(Body::from_stream(stream))
                        .expect("stream response");
                    attach_route_headers(
                        resp.headers_mut(),
                        &prov_id,
                        &target.model,
                        &key_label,
                        rotations,
                        model_fallbacks,
                    );
                    return resp;
                }
            }
        }
    }

    let safe_err = redactor.redact(&last_error);
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        serde_json::to_vec(&json!({
            "error": {
                "message": format!("Todas las claves y modelos disponibles fallaron: {safe_err}"),
                "code": 503
            }
        }))
        .unwrap(),
    )
        .into_response()
}

fn attach_route_headers(
    headers: &mut HeaderMap,
    provider: &str,
    model: &str,
    key_slot: &str,
    rotations: u64,
    model_fallbacks: u64,
) {
    if let Ok(v) = HeaderValue::from_str(provider) {
        headers.insert("x-arccode-provider", v);
    }
    if let Ok(v) = HeaderValue::from_str(model) {
        headers.insert("x-arccode-model", v);
    }
    if let Ok(v) = HeaderValue::from_str(key_slot) {
        headers.insert("x-arccode-key-slot", v);
    }
    if let Ok(v) = HeaderValue::from_str(&rotations.to_string()) {
        headers.insert("x-arccode-rotated-count", v);
    }
    if let Ok(v) = HeaderValue::from_str(&model_fallbacks.to_string()) {
        headers.insert("x-arccode-model-fallbacks", v);
    }
}

fn async_stream_with_keepalive<F, Fut>(
    first_chunk: Bytes,
    producer: F,
) -> tokio_stream::wrappers::ReceiverStream<Result<Bytes, std::io::Error>>
where
    F: FnOnce(tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let (tx, rx) = tokio::sync::mpsc::channel(32);
    tokio::spawn(async move {
        if tx.send(Ok(first_chunk)).await.is_ok() {
            producer(tx).await;
        }
    });
    tokio_stream::wrappers::ReceiverStream::new(rx)
}
