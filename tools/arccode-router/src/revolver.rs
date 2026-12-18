use crate::orchestration::{orchestrator_status, resolve_key_records};
use crate::prober::{EndpointOverrides, extract_hidden_body_error, should_enforce_pace};
use crate::providers::{ProviderSpec, effective_chat_url, find_provider, normalize_provider_id};
use crate::redact::SecretRedactor;
use crate::state::{
    KeyStatus, LOCAL_OLLAMA_KEY_ID, ModelTarget, OrchestratorConfig, RouterState, ThinkingLevel,
    TurnAuditEntry, push_audit,
};
use crate::vault::VaultBackend;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use chrono::Utc;
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub const MAX_COOLDOWN_SECS: i64 = 900;
const BASE_429_COOLDOWN_SECS: i64 = 30;
pub const DEFAULT_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
/// Max time a request waits in the sequential queue of a shared API key.
const QUEUE_WAIT_LIMIT: Duration = Duration::from_secs(300);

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

// ---------------------------------------------------------------------------------------------
// Per-API sequential gates (shared-key queue) and RPS pacing
// ---------------------------------------------------------------------------------------------

pub struct KeyGate {
    pub sem: Arc<Semaphore>,
    next_slot: tokio::sync::Mutex<Instant>,
}

static GATES: OnceLock<Mutex<BTreeMap<String, Arc<KeyGate>>>> = OnceLock::new();

/// Gate for one `<provider>/<key_id>` API. Calls that hold its single permit run sequentially;
/// calls on different keys run in parallel.
pub fn gate_for(gate_id: &str) -> Arc<KeyGate> {
    let registry = GATES.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut guard = registry.lock().expect("gate registry lock");
    guard
        .entry(gate_id.to_owned())
        .or_insert_with(|| {
            Arc::new(KeyGate {
                sem: Arc::new(Semaphore::new(1)),
                next_slot: tokio::sync::Mutex::new(Instant::now()),
            })
        })
        .clone()
}

/// Key ids of `provider` whose gate is currently held (an in-flight queued call uses them).
fn busy_key_ids(provider: &str) -> HashSet<String> {
    let prefix = format!("{provider}/");
    let Some(registry) = GATES.get() else {
        return HashSet::new();
    };
    let guard = registry.lock().expect("gate registry lock");
    guard
        .iter()
        .filter(|(id, gate)| id.starts_with(&prefix) && gate.sem.available_permits() == 0)
        .map(|(id, _)| id[prefix.len()..].to_owned())
        .collect()
}

async fn wait_pace(gate: &KeyGate, interval: Duration) {
    let mut next = gate.next_slot.lock().await;
    let now = Instant::now();
    if *next > now {
        tokio::time::sleep(*next - now).await;
    }
    *next = Instant::now() + interval;
}

fn pace_interval(spec: &ProviderSpec, overrides: &EndpointOverrides) -> Option<Duration> {
    (spec.rps_limit == Some(1) && should_enforce_pace(spec, overrides))
        .then(|| Duration::from_millis(1050))
}

// ---------------------------------------------------------------------------------------------
// Request planning (direct model, combo, orchestrator, orchestrator workers)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ChainPlan {
    pub targets: Vec<ModelTarget>,
    /// direct | combo | orchestrator | worker | worker_solo
    pub role: &'static str,
    pub orch_id: Option<String>,
    /// Keys the orchestrator is using: workers deprioritize them.
    pub avoid_key_ids: HashSet<String>,
    pub thinking: Option<ThinkingLevel>,
    /// Calls sharing an API key are serialized (orchestrator <-> workers).
    pub queue: bool,
}

fn find_orchestrator<'a>(state: &'a RouterState, id: &str) -> Option<&'a OrchestratorConfig> {
    state
        .orchestrators
        .iter()
        .find(|o| o.id == id || o.name.eq_ignore_ascii_case(id))
}

fn orchestrator_active_keys(state: &RouterState, orch: &OrchestratorConfig) -> HashSet<String> {
    let mut out = HashSet::new();
    for t in &orch.orchestrators {
        match &t.key_id {
            Some(k) => {
                out.insert(k.clone());
            }
            None => {
                if let Some(prov) = state.providers.get(&t.provider)
                    && let Some(rec) = prov.keys.get(prov.active_index)
                {
                    out.insert(rec.key_id.clone());
                }
            }
        }
    }
    out
}

pub fn resolve_plan(
    state: &RouterState,
    requested_model: &str,
    allow_fallback_models: bool,
    solo: bool,
) -> Result<ChainPlan, String> {
    let trimmed = requested_model.trim();
    if let Some(oid) = trimmed.strip_prefix("orch-worker/") {
        let orch = find_orchestrator(state, oid)
            .ok_or_else(|| format!("Orquestador '{oid}' no encontrado."))?;
        if solo {
            if orch.orchestrators.is_empty() {
                return Err(format!("El orquestador '{}' no tiene modelos orquestadores.", orch.name));
            }
            return Ok(ChainPlan {
                targets: orch.orchestrators.clone(),
                role: "worker_solo",
                orch_id: Some(orch.id.clone()),
                avoid_key_ids: HashSet::new(),
                thinking: orch.thinking.clone(),
                queue: true,
            });
        }
        if orch.workers.is_empty() {
            return Err(format!("El orquestador '{}' no tiene obreros configurados.", orch.name));
        }
        return Ok(ChainPlan {
            targets: orch.workers.clone(),
            role: "worker",
            orch_id: Some(orch.id.clone()),
            avoid_key_ids: orchestrator_active_keys(state, orch),
            thinking: orch.thinking.clone(),
            queue: true,
        });
    }
    if let Some(oid) = trimmed.strip_prefix("orch/") {
        let orch = find_orchestrator(state, oid)
            .ok_or_else(|| format!("Orquestador '{oid}' no encontrado."))?;
        if orch.orchestrators.is_empty() {
            return Err(format!("El orquestador '{}' no tiene modelos orquestadores.", orch.name));
        }
        return Ok(ChainPlan {
            targets: orch.orchestrators.clone(),
            role: "orchestrator",
            orch_id: Some(orch.id.clone()),
            avoid_key_ids: HashSet::new(),
            thinking: orch.thinking.clone(),
            queue: true,
        });
    }
    let targets = resolve_candidate_chain(state, trimmed, allow_fallback_models)?;
    Ok(ChainPlan {
        targets,
        role: if trimmed.starts_with("combo/") { "combo" } else { "direct" },
        orch_id: None,
        avoid_key_ids: HashSet::new(),
        thinking: None,
        queue: false,
    })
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
                        let target = ModelTarget::new(&primary.provider, &m.id, None);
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

// ---------------------------------------------------------------------------------------------
// Key selection
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct KeyCand {
    key_id: String,
    label: String,
    credential_target: String,
    fingerprint: String,
}

struct KeyOrderOpts<'a> {
    preferred: Option<&'a str>,
    pinned: Option<&'a str>,
    avoid: &'a HashSet<String>,
    busy: &'a HashSet<String>,
}

fn select_key_order(
    state: &RouterState,
    provider_id: &str,
    attempted_keys: &HashSet<String>,
    now_ms: i64,
    opts: &KeyOrderOpts<'_>,
) -> Vec<KeyCand> {
    let Some(prov) = state.providers.get(provider_id) else {
        return Vec::new();
    };
    let len = prov.keys.len();
    if len == 0 {
        return Vec::new();
    }

    let mut ready: Vec<(KeyCand, bool, bool)> = Vec::new();
    let mut cooling: Vec<(KeyCand, i64)> = Vec::new();

    for offset in 0..len {
        let idx = (prov.active_index + offset) % len;
        let rec = &prov.keys[idx];
        if !rec.enabled || rec.status == KeyStatus::InvalidKey {
            continue;
        }
        if attempted_keys.contains(&rec.key_id) {
            continue;
        }
        if opts.pinned.is_some_and(|p| p != rec.key_id) {
            continue;
        }
        let cooldown_until = rec.cooldown_until_ms.unwrap_or(0);
        let cand = KeyCand {
            key_id: rec.key_id.clone(),
            label: rec.label.clone(),
            credential_target: rec.credential_target.clone(),
            fingerprint: rec.fingerprint.clone(),
        };
        if cooldown_until > now_ms && rec.status == KeyStatus::Cooldown {
            cooling.push((cand, cooldown_until));
        } else {
            let avoid = opts.avoid.contains(&rec.key_id);
            let busy = opts.busy.contains(&rec.key_id);
            ready.push((cand, avoid, busy));
        }
    }

    // Workers: idle keys before busy ones (so parallel workers spread across APIs), and among
    // equally idle keys the ones the orchestrator is not using first.
    ready.sort_by_key(|(_, avoid, busy)| (*busy, *avoid));

    let mut ready: Vec<KeyCand> = ready.into_iter().map(|(c, _, _)| c).collect();
    if let Some(pref) = opts.preferred
        && let Some(pos) = ready.iter().position(|e| e.key_id == pref)
    {
        let item = ready.remove(pos);
        ready.insert(0, item);
    }

    // Half-Open safety valve: if all remaining keys are in cooldown, try the earliest-expiring one once.
    cooling.sort_by_key(|e| e.1);
    if ready.is_empty() && !cooling.is_empty() {
        ready.push(cooling.remove(0).0);
    }
    ready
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

// ---------------------------------------------------------------------------------------------
// Payload shaping: reasoning stripping, thinking defaults, context estimation
// ---------------------------------------------------------------------------------------------

/// Removes every reasoning/thinking knob so a non-reasoning model never receives them
/// (mixed thinking -> standard fallback).
pub fn strip_reasoning_params(payload: &mut Value) {
    let Some(obj) = payload.as_object_mut() else {
        return;
    };
    obj.remove("reasoning_effort");
    obj.remove("reasoning");
    obj.remove("thinking");
    let mut drop_extra = false;
    if let Some(extra) = obj.get_mut("extra_body").and_then(Value::as_object_mut) {
        extra.remove("thinking");
        drop_extra = extra.is_empty();
    }
    if drop_extra {
        obj.remove("extra_body");
    }
}

fn thinking_label(level: &ThinkingLevel) -> &'static str {
    match level {
        ThinkingLevel::Low => "low",
        ThinkingLevel::Medium => "medium",
        ThinkingLevel::High => "high",
    }
}

fn apply_thinking_default(payload: &mut Value, level: &ThinkingLevel) {
    if let Some(obj) = payload.as_object_mut()
        && !obj.contains_key("reasoning_effort")
        && !obj.contains_key("reasoning")
        && !obj.contains_key("thinking")
    {
        obj.insert("reasoning_effort".to_owned(), json!(thinking_label(level)));
    }
}

fn count_value_chars(v: &Value, images: &mut u64) -> u64 {
    match v {
        Value::String(s) => {
            if s.starts_with("data:") {
                *images += 1;
                0
            } else {
                s.chars().count() as u64
            }
        }
        Value::Array(items) => items.iter().map(|i| count_value_chars(i, images)).sum(),
        Value::Object(map) => map
            .iter()
            .map(|(k, val)| k.chars().count() as u64 + count_value_chars(val, images))
            .sum(),
        _ => 0,
    }
}

/// Rough prompt token estimate (~4 chars/token) over `messages` + `tools`; images count ~1,000.
pub fn estimate_prompt_tokens(payload: &Value) -> u64 {
    let mut images = 0u64;
    let mut chars = 0u64;
    for field in ["messages", "tools", "functions", "system"] {
        if let Some(v) = payload.get(field) {
            chars += count_value_chars(v, &mut images);
        }
    }
    chars.div_ceil(4) + images * 1000
}

struct CandidateMeta {
    reasoning_supported: Option<bool>,
    context_limit: Option<u64>,
}

fn lookup_candidate_meta(
    state: &RouterState,
    provider: &str,
    key_id: &str,
    model: &str,
) -> CandidateMeta {
    let mut meta = CandidateMeta {
        reasoning_supported: None,
        context_limit: None,
    };
    let Some(prov) = state.providers.get(provider) else {
        return meta;
    };
    let from_key = |rec: &crate::state::KeyRecord, meta: &mut CandidateMeta| {
        if let Some(m) = rec.models.iter().find(|m| m.id == model) {
            meta.reasoning_supported = Some(m.reasoning_supported);
            meta.context_limit = m.context_limit;
            true
        } else {
            false
        }
    };
    if let Some(rec) = prov.keys.iter().find(|k| k.key_id == key_id)
        && from_key(rec, &mut meta)
    {
        return meta;
    }
    for rec in &prov.keys {
        if from_key(rec, &mut meta) {
            break;
        }
    }
    meta
}

/// Largest known context window of a target (None when unknown).
fn target_context_limit(state: &RouterState, target: &ModelTarget) -> Option<u64> {
    resolve_key_records(state, target)
        .iter()
        .flat_map(|k| k.models.iter())
        .filter(|m| m.id == target.model)
        .filter_map(|m| m.context_limit)
        .max()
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

// ---------------------------------------------------------------------------------------------
// Upstream call
// ---------------------------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------------------------
// SSE usage scanning
// ---------------------------------------------------------------------------------------------

/// Incrementally scans an SSE byte stream for the final `usage` chunk.
#[derive(Default)]
pub struct StreamUsageScanner {
    buf: String,
    pub prompt: u64,
    pub completion: u64,
    pub seen: bool,
}

impl StreamUsageScanner {
    pub fn feed(&mut self, bytes: &[u8]) {
        self.buf.push_str(&String::from_utf8_lossy(bytes));
        while let Some(pos) = self.buf.find('\n') {
            let line: String = self.buf.drain(..=pos).collect();
            self.scan_line(line.trim());
        }
        if self.buf.len() > 262_144 {
            self.buf.clear();
        }
    }

    pub fn finish(&mut self) {
        let rest = std::mem::take(&mut self.buf);
        self.scan_line(rest.trim());
    }

    fn scan_line(&mut self, line: &str) {
        let Some(data) = line.strip_prefix("data:") else {
            return;
        };
        let data = data.trim();
        if !data.contains("usage") {
            return;
        }
        let Ok(val) = serde_json::from_str::<Value>(data) else {
            return;
        };
        let Some(usage) = val.get("usage").filter(|u| u.is_object()) else {
            return;
        };
        let prompt = usage.get("prompt_tokens").and_then(Value::as_u64);
        let completion = usage.get("completion_tokens").and_then(Value::as_u64);
        if prompt.is_some() || completion.is_some() {
            self.prompt = prompt.unwrap_or(self.prompt);
            self.completion = completion.unwrap_or(self.completion);
            self.seen = true;
        }
    }
}

fn finalize_stream_usage(
    state_lock: &Arc<RwLock<RouterState>>,
    audit_id: &str,
    provider: &str,
    scanner: &StreamUsageScanner,
    latency_ms: u64,
) {
    let Ok(mut st) = state_lock.write() else {
        return;
    };
    if scanner.seen {
        st.usage.total_prompt_tokens = st.usage.total_prompt_tokens.saturating_add(scanner.prompt);
        st.usage.total_completion_tokens = st
            .usage
            .total_completion_tokens
            .saturating_add(scanner.completion);
        let p = st.usage.by_provider.entry(provider.to_owned()).or_default();
        p.prompt_tokens = p.prompt_tokens.saturating_add(scanner.prompt);
        p.completion_tokens = p.completion_tokens.saturating_add(scanner.completion);
    }
    if let Some(entry) = st.audit.iter_mut().rev().find(|e| e.id == audit_id) {
        entry.latency_ms = latency_ms;
        if scanner.seen {
            entry.prompt_tokens = scanner.prompt;
            entry.completion_tokens = scanner.completion;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------------------------

fn error_response(status: StatusCode, code: &str, message: &str, extra: Value) -> Response {
    let mut err = json!({ "code": code, "message": message, "status": status.as_u16() });
    if let (Some(obj), Some(extra_obj)) = (err.as_object_mut(), extra.as_object()) {
        for (k, v) in extra_obj {
            obj.insert(k.clone(), v.clone());
        }
    }
    (
        status,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        serde_json::to_vec(&json!({ "error": err })).unwrap(),
    )
        .into_response()
}

struct AuditCtx {
    session_id: Option<String>,
    subtask: Option<String>,
    orch_id: Option<String>,
    role: String,
    started: Instant,
}

impl AuditCtx {
    fn entry(&self, status: &str, http_status: u16) -> TurnAuditEntry {
        TurnAuditEntry {
            id: uuid::Uuid::new_v4().simple().to_string()[..12].to_owned(),
            session_id: self.session_id.clone(),
            subtask: self.subtask.clone(),
            orch_id: self.orch_id.clone(),
            role: self.role.clone(),
            status: status.to_owned(),
            http_status,
            latency_ms: self.started.elapsed().as_millis() as u64,
            timestamp_ms: Utc::now().timestamp_millis(),
            masked_api: String::new(),
            ..Default::default()
        }
    }
}

fn record_failure_audit(
    state_lock: &Arc<RwLock<RouterState>>,
    ctx: &AuditCtx,
    status: &str,
    http_status: u16,
    provider: &str,
    model: &str,
    rotations: u64,
    model_fallbacks: u64,
) {
    let mut entry = ctx.entry(status, http_status);
    entry.provider = provider.to_owned();
    entry.model = model.to_owned();
    entry.rotations = rotations;
    entry.model_fallbacks = model_fallbacks;
    if let Ok(mut st) = state_lock.write() {
        push_audit(&mut st, entry);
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
    let started = Instant::now();
    let header_str = |name: &str| -> Option<String> {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let requested_model = payload
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let want_stream = payload
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let preferred_key_id = header_str("x-arccode-key-id");
    let session_hint = header_str("x-arccode-session").or_else(|| {
        payload
            .get("prompt_cache_key")
            .and_then(Value::as_str)
            .map(str::to_owned)
    });
    let allow_fallback_models = header_str("x-arccode-fallback")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let orch_solo = header_str("x-arccode-orch-solo")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let subtask = header_str("x-arccode-subtask");
    let header_orch_id = header_str("x-arccode-orch-id");

    let plan = {
        let guard = state_lock.read().expect("state lock");
        match resolve_plan(&guard, &requested_model, allow_fallback_models, orch_solo) {
            Ok(p) => p,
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
    let queue = plan.queue || header_orch_id.is_some();
    let audit_ctx = AuditCtx {
        session_id: session_hint.clone(),
        subtask: subtask.clone(),
        orch_id: plan.orch_id.clone().or(header_orch_id.clone()),
        role: plan.role.to_owned(),
        started,
    };

    // Context-window validation: skip candidates whose window cannot hold the prompt.
    let required_tokens = header_str("x-arccode-prompt-tokens")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or_else(|| estimate_prompt_tokens(&payload));
    let mut chain: Vec<ModelTarget> = Vec::new();
    let mut context_skipped = 0u64;
    let mut missing_skipped = 0u64;
    let mut max_context_seen = 0u64;
    {
        let guard = state_lock.read().expect("state lock");
        for t in &plan.targets {
            if let Some(kid) = &t.key_id
                && resolve_key_records(&guard, t).iter().all(|k| &k.key_id != kid)
            {
                missing_skipped += 1;
                continue;
            }
            match target_context_limit(&guard, t) {
                Some(limit) if limit < required_tokens => {
                    context_skipped += 1;
                    max_context_seen = max_context_seen.max(limit);
                }
                Some(limit) => {
                    max_context_seen = max_context_seen.max(limit);
                    chain.push(t.clone());
                }
                None => chain.push(t.clone()),
            }
        }
    }
    if chain.is_empty() {
        let first = plan.targets.first();
        let (provider, model) = first
            .map(|t| (t.provider.as_str(), t.model.as_str()))
            .unwrap_or(("", ""));
        if context_skipped > 0 {
            record_failure_audit(
                state_lock,
                &audit_ctx,
                "context_window_too_small",
                409,
                provider,
                model,
                0,
                0,
            );
            return error_response(
                StatusCode::CONFLICT,
                "context_window_too_small",
                &format!(
                    "El prompt necesita ~{required_tokens} tokens pero la mayor ventana disponible es de {max_context_seen}. Elige un modelo con mas contexto o reduce la conversacion (/compact)."
                ),
                json!({ "required_tokens": required_tokens, "max_context": max_context_seen }),
            );
        }
        record_failure_audit(state_lock, &audit_ctx, "missing_api", 409, provider, model, 0, 0);
        return error_response(
            StatusCode::CONFLICT,
            "missing_api",
            "Falta API: las claves asociadas a este modelo/combo/orquestador ya no existen.",
            json!({ "missing_targets": missing_skipped }),
        );
    }

    let mut rotations = 0u64;
    let mut model_fallbacks = 0u64;
    let mut last_error = "No hay claves activas disponibles para el proveedor.".to_owned();
    let mut saw_failure = false;
    let mut all_rate_limited = true;
    let mut last_provider = String::new();
    let mut last_model = String::new();
    let mut local_offline = false;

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
        last_provider = prov_id.clone();
        last_model = target.model.clone();

        let mut attempted_keys: HashSet<String> = HashSet::new();

        loop {
            let now_ms = Utc::now().timestamp_millis();
            let busy = if queue { busy_key_ids(&prov_id) } else { HashSet::new() };
            let mut candidates = {
                let guard = state_lock.read().expect("state lock");
                select_key_order(
                    &guard,
                    &prov_id,
                    &attempted_keys,
                    now_ms,
                    &KeyOrderOpts {
                        preferred: preferred_key_id.as_deref(),
                        pinned: target.key_id.as_deref(),
                        avoid: &plan.avoid_key_ids,
                        busy: &busy,
                    },
                )
            };
            if candidates.is_empty()
                && spec.local
                && !attempted_keys.contains(LOCAL_OLLAMA_KEY_ID)
                && target
                    .key_id
                    .as_deref()
                    .is_none_or(|k| k == LOCAL_OLLAMA_KEY_ID)
            {
                // Keyless local provider that was never refreshed: synthesize the virtual key.
                candidates.push(KeyCand {
                    key_id: LOCAL_OLLAMA_KEY_ID.to_owned(),
                    label: "Local (Ollama)".to_owned(),
                    credential_target: String::new(),
                    fingerprint: "local".to_owned(),
                });
            }
            let Some(cand) = candidates.into_iter().next() else {
                break;
            };
            let key_id = cand.key_id.clone();
            attempted_keys.insert(key_id.clone());

            let api_key = if spec.local || cand.credential_target.is_empty() {
                String::new()
            } else {
                match vault.read(&cand.credential_target) {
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
                        saw_failure = true;
                        all_rate_limited = false;
                        continue;
                    }
                    Err(e) => {
                        last_error = redactor.redact(&e);
                        rotations += 1;
                        saw_failure = true;
                        all_rate_limited = false;
                        continue;
                    }
                }
            };

            // Shared-key sequential queue + RPS pacing (calls on distinct keys stay parallel).
            let gate_id = format!("{prov_id}/{key_id}");
            let mut queued_ms = 0u64;
            let mut permit: Option<OwnedSemaphorePermit> = None;
            if queue {
                let gate = gate_for(&gate_id);
                let wait_started = Instant::now();
                match tokio::time::timeout(QUEUE_WAIT_LIMIT, gate.sem.clone().acquire_owned()).await
                {
                    Ok(Ok(p)) => permit = Some(p),
                    _ => {
                        last_error = "La cola de la API compartida tardo demasiado.".to_owned();
                        rotations += 1;
                        saw_failure = true;
                        all_rate_limited = false;
                        continue;
                    }
                }
                queued_ms = wait_started.elapsed().as_millis() as u64;
            }
            if let Some(interval) = pace_interval(spec, &overrides) {
                wait_pace(&gate_for(&gate_id), interval).await;
            }

            // Per-candidate payload shaping.
            let meta = {
                let guard = state_lock.read().expect("state lock");
                lookup_candidate_meta(&guard, &prov_id, &key_id, &target.model)
            };
            let mut upstream_payload = prepare_upstream_payload(
                &payload,
                target,
                session_hint.as_deref(),
                session_hint.is_some(),
            );
            match meta.reasoning_supported {
                Some(false) => strip_reasoning_params(&mut upstream_payload),
                Some(true) => {
                    if let Some(level) = &plan.thinking {
                        apply_thinking_default(&mut upstream_payload, level);
                    }
                }
                None => {}
            }
            let _ = meta.context_limit;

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
                    drop(permit);
                    saw_failure = true;
                    if kind != FailureKind::RateLimited {
                        all_rate_limited = false;
                    }
                    // Local providers have no credentials to invalidate.
                    let kind = if spec.local && kind == FailureKind::InvalidKey {
                        FailureKind::Transient
                    } else {
                        kind
                    };
                    if spec.local && reason.contains("Error de red") {
                        local_offline = true;
                        last_error = "Ollama (Local) no responde: inicia Ollama o elige otro modelo.".to_owned();
                    } else {
                        last_error = reason.clone();
                    }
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
                    drop(permit);
                    let mut entry = audit_ctx.entry("ok", status.as_u16());
                    entry.provider = prov_id.clone();
                    entry.model = target.model.clone();
                    entry.key_id = Some(key_id.clone());
                    entry.masked_api = cand.fingerprint.clone();
                    entry.queued_ms = queued_ms;
                    entry.rotations = rotations;
                    entry.model_fallbacks = model_fallbacks;
                    entry.prompt_tokens = prompt_tokens;
                    entry.completion_tokens = completion_tokens;
                    let audit_id = entry.id.clone();
                    {
                        let mut guard = state_lock.write().expect("state lock");
                        update_key_success_in_state(
                            &mut guard,
                            &prov_id,
                            &key_id,
                            &cand.label,
                            &target.model,
                            prompt_tokens,
                            completion_tokens,
                            rotations,
                            model_fallbacks,
                        );
                        push_audit(&mut guard, entry);
                    }
                    let mut resp = Response::builder()
                        .status(status)
                        .header(axum::http::header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body))
                        .expect("response");
                    attach_route_headers(
                        resp.headers_mut(),
                        &RouteHeaders {
                            provider: &prov_id,
                            model: &target.model,
                            key_slot: &cand.label,
                            masked_api: &cand.fingerprint,
                            rotations,
                            model_fallbacks,
                            queued_ms,
                            context_skipped,
                            audit_id: &audit_id,
                        },
                    );
                    return resp;
                }
                AttemptOutcome::SuccessStream {
                    status,
                    first_chunk,
                    mut upstream,
                } => {
                    let mut entry = audit_ctx.entry("ok", status.as_u16());
                    entry.provider = prov_id.clone();
                    entry.model = target.model.clone();
                    entry.key_id = Some(key_id.clone());
                    entry.masked_api = cand.fingerprint.clone();
                    entry.queued_ms = queued_ms;
                    entry.rotations = rotations;
                    entry.model_fallbacks = model_fallbacks;
                    let audit_id = entry.id.clone();
                    {
                        let mut guard = state_lock.write().expect("state lock");
                        update_key_success_in_state(
                            &mut guard,
                            &prov_id,
                            &key_id,
                            &cand.label,
                            &target.model,
                            0,
                            0,
                            rotations,
                            model_fallbacks,
                        );
                        push_audit(&mut guard, entry);
                    }
                    let stream_state = state_lock.clone();
                    let stream_audit_id = audit_id.clone();
                    let stream_provider = prov_id.clone();
                    let stream_first = first_chunk.clone();
                    let stream = async_stream_with_keepalive(first_chunk, async move |tx| {
                        let _permit = permit; // keep the shared-key queue slot until the stream ends
                        let mut scanner = StreamUsageScanner::default();
                        scanner.feed(&stream_first);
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
                                            scanner.feed(&chunk);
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
                        scanner.finish();
                        finalize_stream_usage(
                            &stream_state,
                            &stream_audit_id,
                            &stream_provider,
                            &scanner,
                            started.elapsed().as_millis() as u64,
                        );
                    });
                    let mut resp = Response::builder()
                        .status(status)
                        .header(axum::http::header::CONTENT_TYPE, "text/event-stream")
                        .header(axum::http::header::CACHE_CONTROL, "no-cache")
                        .body(Body::from_stream(stream))
                        .expect("stream response");
                    attach_route_headers(
                        resp.headers_mut(),
                        &RouteHeaders {
                            provider: &prov_id,
                            model: &target.model,
                            key_slot: &cand.label,
                            masked_api: &cand.fingerprint,
                            rotations,
                            model_fallbacks,
                            queued_ms,
                            context_skipped,
                            audit_id: &audit_id,
                        },
                    );
                    return resp;
                }
            }
        }
    }

    let safe_err = redactor.redact(&last_error);

    // Orchestrator workers: all keys cooling on 429 -> surface the user choice (wait / solo / switch).
    if plan.role == "worker" && saw_failure && all_rate_limited {
        let (status_json, retry_after) = {
            let guard = state_lock.read().expect("state lock");
            let now_ms = Utc::now().timestamp_millis();
            let status = plan
                .orch_id
                .as_deref()
                .and_then(|id| find_orchestrator(&guard, id))
                .map(|o| orchestrator_status(&guard, o, now_ms))
                .unwrap_or(Value::Null);
            let retry = status
                .get("max_cooldown_secs")
                .and_then(Value::as_i64)
                .filter(|s| *s > 0)
                .unwrap_or(BASE_429_COOLDOWN_SECS);
            (status, retry)
        };
        record_failure_audit(
            state_lock,
            &audit_ctx,
            "rate_limited",
            429,
            &last_provider,
            &last_model,
            rotations,
            model_fallbacks,
        );
        let mut resp = error_response(
            StatusCode::TOO_MANY_REQUESTS,
            "workers_cooling_down",
            "Todos los obreros del orquestador estan en enfriamiento (429). Elige: esperar, continuar solo con el Orquestador o cambiar de modelo.",
            json!({
                "type": "rate_limited",
                "retry_after_secs": retry_after,
                "options": ["wait", "continue_solo", "switch_model"],
                "orchestrator_has_quota": status_json
                    .get("orchestrator_has_quota")
                    .cloned()
                    .unwrap_or(json!(false)),
                "orchestrator_status": status_json,
            }),
        );
        if let Ok(v) = HeaderValue::from_str(&retry_after.to_string()) {
            resp.headers_mut().insert("retry-after", v);
        }
        return resp;
    }

    record_failure_audit(
        state_lock,
        &audit_ctx,
        if saw_failure && all_rate_limited { "rate_limited" } else { "error" },
        503,
        &last_provider,
        &last_model,
        rotations,
        model_fallbacks,
    );
    let message = format!("Todas las claves y modelos disponibles fallaron: {safe_err}");
    let mut body = json!({ "error": { "message": message, "code": 503 } });
    if local_offline && let Some(err) = body.get_mut("error").and_then(Value::as_object_mut) {
        err.insert("type".to_owned(), json!("local_provider_offline"));
        err.insert("offline_local".to_owned(), json!(true));
    }
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        serde_json::to_vec(&body).unwrap(),
    )
        .into_response()
}

struct RouteHeaders<'a> {
    provider: &'a str,
    model: &'a str,
    key_slot: &'a str,
    masked_api: &'a str,
    rotations: u64,
    model_fallbacks: u64,
    queued_ms: u64,
    context_skipped: u64,
    audit_id: &'a str,
}

fn attach_route_headers(headers: &mut HeaderMap, h: &RouteHeaders<'_>) {
    let mut put = |name: &'static str, value: &str| {
        if let Ok(v) = HeaderValue::from_str(value) {
            headers.insert(name, v);
        }
    };
    put("x-arccode-provider", h.provider);
    put("x-arccode-model", h.model);
    put("x-arccode-key-slot", h.key_slot);
    put("x-arccode-masked-api", h.masked_api);
    put("x-arccode-rotated-count", &h.rotations.to_string());
    put("x-arccode-model-fallbacks", &h.model_fallbacks.to_string());
    put("x-arccode-queued-ms", &h.queued_ms.to_string());
    put("x-arccode-context-skipped", &h.context_skipped.to_string());
    put("x-arccode-audit-id", h.audit_id);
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
