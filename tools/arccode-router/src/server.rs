use crate::catalog::{
    BackgroundProbeJob, refresh_provider_state_with_options, sync_opencode_config,
};
use crate::grill::{
    CompleteGrillRequest, CreateGrillSessionRequest, GrillError, GrillPromptPackRequest,
    GrillTurnRequest, build_grill_prompt_pack, complete_grill_session, create_grill_session,
    get_grill_session, list_grill_sessions, record_grill_turn,
};
use crate::memory::{
    CreateMemoryRequest, ListMemoryFilter, MemoryContextRequest, MemoryError, UpdateMemoryRequest,
    build_memory_context, create_memory_entry, delete_memory_entry, list_memory,
    list_memory_projects, update_memory_entry,
};
use crate::orchestration::{
    combo_view, key_impact, orchestrator_status, orchestrator_view, resolve_key_records,
    shared_key_conflicts,
};
use crate::packs::{
    apply_pack_to_state, delete_pack, export_pack, import_pack_from_value, list_packs, load_pack,
    sanitize_pack, upsert_pack_from_value, validate_pack_id,
};
use crate::prober::{
    DEFAULT_PROBE_TIMEOUT, DEFAULT_SYNC_PROBE_BUDGET, EndpointOverrides, ProbeKeyOptions,
    acquire_probe_permit, fetch_provider_models, is_auth_error, is_offline_error,
    probe_key_models_with_options, probe_single_model,
};
use crate::providers::{PROVIDERS, find_provider, validate_key_prefix};
use crate::redact::{SecretRedactor, mask_key};
use crate::revolver::{
    DEFAULT_KEEPALIVE_INTERVAL, daily_cooldown_secs_for_scope,
    execute_chat_completion_with_daily_cooldown, timeouts_for_scope,
};
use crate::sandbox::{
    CreateSandboxRequest, ExecSandboxRequest, KillSandboxRequest, PolicyCheckRequest,
    PromoteSandboxRequest, SandboxError, check_policy, create_sandbox, diff_sandbox,
    discard_sandbox, exec_sandbox, kill_sandbox_execs, list_sandboxes, promote_sandbox,
};
use crate::state::{
    AppPaths, ComboConfig, ComboRole, KeyRecord, KeyStatus, LOCAL_OLLAMA_KEY_ID, ModelProbeStatus,
    ModelTarget, OrchestratorConfig, ProviderState, RouterState, RuntimeInfo, ThinkingLevel,
    slugify_combo_id, sort_models,
};
use crate::vault::{VaultBackend, key_target, local_token_target, validate_secret_size};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use bytes::Bytes;
use chrono::Utc;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;
use tokio::net::TcpListener;
use uuid::Uuid;

static SCOPE_SYNC_PROBE_BUDGET: OnceLock<RwLock<BTreeMap<String, Option<Duration>>>> =
    OnceLock::new();
static PROBE_GENERATIONS: OnceLock<Mutex<BTreeMap<(String, String, String), u64>>> =
    OnceLock::new();

fn sync_probe_budget_for_scope(scope: &str) -> Option<Duration> {
    SCOPE_SYNC_PROBE_BUDGET
        .get()
        .and_then(|lock| lock.read().ok())
        .and_then(|map| map.get(scope).copied())
        .unwrap_or(Some(DEFAULT_SYNC_PROBE_BUDGET))
}

fn bump_probe_generation(scope: &str, provider: &str, key_id: &str) -> u64 {
    let lock = PROBE_GENERATIONS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut map = lock.lock().expect("probe generation lock");
    let entry = map
        .entry((scope.to_owned(), provider.to_owned(), key_id.to_owned()))
        .or_insert(0);
    *entry = entry.saturating_add(1);
    *entry
}

fn current_probe_generation(scope: &str, provider: &str, key_id: &str) -> u64 {
    PROBE_GENERATIONS
        .get()
        .and_then(|lock| lock.lock().ok())
        .and_then(|map| {
            map.get(&(scope.to_owned(), provider.to_owned(), key_id.to_owned()))
                .copied()
        })
        .unwrap_or(0)
}

pub struct AppServerState {
    pub paths: AppPaths,
    pub vault: Arc<dyn VaultBackend>,
    pub http_client: Client,
    pub state: Arc<RwLock<RouterState>>,
    pub redactor: Arc<SecretRedactor>,
    pub local_token: String,
    pub endpoint_overrides: BTreeMap<String, EndpointOverrides>,
    pub models_dev_url: Option<String>,
    pub probe_timeout: Duration,
    pub keepalive_interval: Duration,
}

impl AppServerState {
    pub fn persist_and_sync(&self, base_url: Option<&str>) -> Result<(), String> {
        let snapshot = self.state.read().expect("state lock").clone();
        self.paths.save_state(&snapshot)?;
        sync_opencode_config(&self.paths, base_url, &snapshot)?;
        Ok(())
    }

    pub fn revolver_timeouts(&self) -> (Duration, Duration) {
        timeouts_for_scope(&self.paths.scope)
    }

    #[cfg(test)]
    pub fn set_revolver_timeouts(&self, upstream: Duration, stall: Duration) {
        crate::revolver::set_timeouts_for_scope(&self.paths.scope, upstream, stall);
    }

    pub fn sync_probe_budget(&self) -> Option<Duration> {
        sync_probe_budget_for_scope(&self.paths.scope)
    }

    #[cfg(test)]
    pub fn set_sync_probe_budget(&self, budget: Option<Duration>) {
        let lock = SCOPE_SYNC_PROBE_BUDGET.get_or_init(|| RwLock::new(BTreeMap::new()));
        if let Ok(mut map) = lock.write() {
            map.insert(self.paths.scope.clone(), budget);
        }
    }

    pub fn daily_cooldown_secs(&self) -> i64 {
        daily_cooldown_secs_for_scope(&self.paths.scope)
    }

    #[cfg(test)]
    pub fn set_daily_cooldown_secs(&self, secs: i64) {
        crate::revolver::set_daily_cooldown_secs_for_scope(&self.paths.scope, secs);
    }
}

pub fn generate_local_token() -> String {
    format!("arc_{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

pub fn ensure_local_token(paths: &AppPaths, vault: &dyn VaultBackend) -> Result<String, String> {
    let target = local_token_target(&paths.scope);
    if let Some(existing) = vault.read(&target)?
        && !existing.trim().is_empty()
    {
        return Ok(existing);
    }
    let token = generate_local_token();
    vault.store(&target, "arccode-router", &token)?;
    Ok(token)
}

pub fn next_key_label(keys: &[KeyRecord]) -> String {
    let n = keys.len() + 1;
    match n {
        1 => "1ra API".to_owned(),
        2 => "2da API".to_owned(),
        3 => "3ra API".to_owned(),
        _ => format!("{n}ta API"),
    }
}

pub fn build_providers_view(state: &RouterState) -> Value {
    let list: Vec<Value> = PROVIDERS
        .iter()
        .map(|spec| {
            let pstate = state.providers.get(spec.id);
            let keys: Vec<Value> = pstate
                .map(|p| {
                    p.keys
                        .iter()
                        .enumerate()
                        .map(|(idx, k)| {
                            let green_count =
                                k.models.iter().filter(|m| m.status.is_green()).count();
                            json!({
                                "key_id": k.key_id,
                                "label": k.label,
                                "fingerprint": k.fingerprint,
                                "virtual": k.is_virtual(),
                                "active_slot": idx == p.active_index,
                                "enabled": k.enabled,
                                "status": k.status,
                                "cooldown_until_ms": k.cooldown_until_ms,
                                "last_error": k.last_error,
                                "green_count": green_count,
                                "selected_models": k.selected_models,
                                "models": k.models.iter().map(|m| {
                                    let canonical = format!("{}/{}", spec.id, m.id);
                                    json!({
                                        "id": m.id,
                                        "canonical": canonical,
                                        "name": m.name,
                                        "status": m.status,
                                        "green": m.status.is_green(),
                                        "status_label": m.status_label,
                                        "latency_ms": m.latency_ms,
                                        "favorite": state.favorites.contains(&canonical),
                                        "selected": k.selected_models.contains(&m.id),
                                        "context_limit": m.context_limit,
                                        "output_limit": m.output_limit,
                                        "tools_supported": m.tools_supported,
                                        "reasoning_supported": m.reasoning_supported,
                                    })
                                }).collect::<Vec<_>>(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let configured = pstate.is_some_and(|p| p.keys.iter().any(|k| k.enabled));
            json!({
                "id": spec.id,
                "display_name": spec.display_name,
                "tier": spec.tier,
                "trains_on_free_prompts": spec.trains_on_free_prompts,
                "privacy_notice": spec.privacy_notice,
                "role_hint": spec.role_hint,
                "rps_limit": spec.rps_limit,
                "tpm_warning": spec.tpm_warning,
                "local": spec.local,
                "configured": configured,
                "last_refreshed_at": pstate.and_then(|p| p.last_refreshed_at),
                "catalog_error": pstate.and_then(|p| p.catalog_error.as_ref()),
                "catalog_offline": pstate.is_some_and(|p| p.catalog_offline),
                "keys": keys,
            })
        })
        .collect();
    json!({ "providers": list })
}

fn check_auth(headers: &HeaderMap, expected: &str) -> Result<(), Response> {
    let ok = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .is_some_and(|tok| tok.trim() == expected);
    if ok {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": { "message": "Unauthorized: invalid local router token", "code": 401 } })),
        )
            .into_response())
    }
}

async fn handle_health() -> Json<Value> {
    Json(json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "pid": std::process::id(),
    }))
}

async fn handle_providers(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let state = app.state.read().expect("state lock");
    Json(build_providers_view(&state)).into_response()
}

#[derive(Deserialize)]
struct AddKeyReq {
    api_key: String,
    label: Option<String>,
    skip_probe: Option<bool>,
}

#[derive(Deserialize, Default)]
struct RefreshQuery {
    skip_probe: Option<bool>,
    force: Option<bool>,
}

/// Splits a `[code] message` encoded error into its machine code and human message.
pub fn split_error_code(msg: &str) -> (Option<&str>, &str) {
    if let Some(rest) = msg.strip_prefix('[')
        && let Some(end) = rest.find(']')
    {
        return (Some(&rest[..end]), rest[end + 1..].trim_start());
    }
    (None, msg)
}

fn api_error(app: &AppServerState, status: StatusCode, msg: &str) -> Response {
    let (code, text) = split_error_code(msg);
    let body = match code {
        Some(c) => json!({ "error": { "message": app.redactor.redact(text), "code": c, "status": status.as_u16() } }),
        None => json!({ "error": { "message": app.redactor.redact(msg), "code": status.as_u16() } }),
    };
    (status, Json(body)).into_response()
}

async fn handle_add_key(
    State(app): State<Arc<AppServerState>>,
    Path(raw_provider): Path<String>,
    headers: HeaderMap,
    Json(req): Json<AddKeyReq>,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    match add_key_core(&app, &raw_provider, &req.api_key, req.label, req.skip_probe.unwrap_or(false)).await {
        Ok(val) => Json(val).into_response(),
        Err(msg) => api_error(&app, StatusCode::BAD_REQUEST, &msg),
    }
}

#[derive(Deserialize)]
struct DryRunQuery {
    dry_run: Option<String>,
}

fn is_truthy(v: &Option<String>) -> bool {
    v.as_deref()
        .is_some_and(|s| s == "1" || s.eq_ignore_ascii_case("true"))
}

async fn handle_delete_key(
    State(app): State<Arc<AppServerState>>,
    Path((raw_provider, key_id)): Path<(String, String)>,
    axum::extract::Query(query): axum::extract::Query<DryRunQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    if is_truthy(&query.dry_run) {
        return key_impact_response(&app, &raw_provider, &key_id);
    }
    let impact = match find_provider(&raw_provider) {
        Ok(spec) => {
            let state = app.state.read().expect("state lock");
            Some(key_impact(&state, spec.id, &key_id))
        }
        Err(_) => None,
    };
    match remove_key_core(&app, &raw_provider, &key_id) {
        Ok(removed) => {
            let mut body = json!({ "ok": true, "removed": removed });
            if let (Some(obj), Some(imp)) = (body.as_object_mut(), impact) {
                obj.insert("affected_combos".into(), imp["affected_combos"].clone());
                obj.insert("affected_orchestrators".into(), imp["affected_orchestrators"].clone());
            }
            Json(body).into_response()
        }
        Err(msg) => api_error(&app, StatusCode::BAD_REQUEST, &msg),
    }
}

fn key_impact_response(app: &AppServerState, raw_provider: &str, key_id: &str) -> Response {
    let spec = match find_provider(raw_provider) {
        Ok(s) => s,
        Err(msg) => return api_error(app, StatusCode::BAD_REQUEST, &msg),
    };
    let state = app.state.read().expect("state lock");
    let mut impact = key_impact(&state, spec.id, key_id);
    if let Some(obj) = impact.as_object_mut() {
        obj.insert("ok".into(), json!(true));
        obj.insert("dry_run".into(), json!(true));
    }
    Json(impact).into_response()
}

async fn handle_key_impact(
    State(app): State<Arc<AppServerState>>,
    Path((raw_provider, key_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    key_impact_response(&app, &raw_provider, &key_id)
}

#[derive(Deserialize)]
struct SelectionReq {
    model_id: Option<String>,
    enabled: Option<bool>,
    models: Option<Vec<String>>,
}

async fn handle_key_selection(
    State(app): State<Arc<AppServerState>>,
    Path((raw_provider, key_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(req): Json<SelectionReq>,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    match set_key_selection_core(&app, &raw_provider, &key_id, &req) {
        Ok(selected) => Json(json!({ "ok": true, "key_id": key_id, "selected_models": selected })).into_response(),
        Err(msg) => api_error(&app, StatusCode::BAD_REQUEST, &msg),
    }
}

fn set_key_selection_core(
    app: &AppServerState,
    raw_provider: &str,
    key_id: &str,
    req: &SelectionReq,
) -> Result<Vec<String>, String> {
    let spec = find_provider(raw_provider)?;
    let selected = {
        let mut state = app.state.write().expect("state lock");
        let rec = state
            .providers
            .get_mut(spec.id)
            .and_then(|p| p.keys.iter_mut().find(|k| k.key_id == key_id))
            .ok_or_else(|| format!("[unknown_key] La API '{key_id}' no existe en {}.", spec.id))?;
        let known: std::collections::BTreeSet<&str> =
            rec.models.iter().map(|m| m.id.as_str()).collect();
        if let Some(models) = &req.models {
            let unknown: Vec<&String> = models.iter().filter(|m| !known.contains(m.as_str())).collect();
            if !unknown.is_empty() {
                return Err(format!(
                    "[unknown_model] Modelos desconocidos en esta API: {}",
                    unknown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
                ));
            }
            rec.selected_models = models.iter().cloned().collect();
        } else if let Some(model_id) = req.model_id.as_deref() {
            if !known.contains(model_id) {
                return Err(format!("[unknown_model] El modelo '{model_id}' no existe en esta API."));
            }
            if req.enabled.unwrap_or(true) {
                rec.selected_models.insert(model_id.to_owned());
            } else {
                rec.selected_models.remove(model_id);
            }
        } else {
            return Err("[invalid_request] Indica 'model_id' (+ 'enabled') o 'models'.".to_owned());
        }
        rec.selected_models.iter().cloned().collect::<Vec<_>>()
    };
    app.persist_and_sync(None)?;
    Ok(selected)
}

#[derive(Deserialize)]
struct CopySelectionReq {
    target_key_ids: Vec<String>,
}

async fn handle_copy_selection(
    State(app): State<Arc<AppServerState>>,
    Path((raw_provider, key_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(req): Json<CopySelectionReq>,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    match copy_selection_core(&app, &raw_provider, &key_id, &req.target_key_ids) {
        Ok(report) => Json(json!({ "ok": true, "source_key_id": key_id, "copied": report })).into_response(),
        Err(msg) => api_error(&app, StatusCode::BAD_REQUEST, &msg),
    }
}

fn copy_selection_core(
    app: &AppServerState,
    raw_provider: &str,
    source_key_id: &str,
    target_key_ids: &[String],
) -> Result<Vec<Value>, String> {
    let spec = find_provider(raw_provider)?;
    let mut report = Vec::new();
    {
        let mut state = app.state.write().expect("state lock");
        let prov = state
            .providers
            .get_mut(spec.id)
            .ok_or_else(|| format!("[unknown_key] {} no tiene APIs configuradas.", spec.id))?;
        let source = prov
            .keys
            .iter()
            .find(|k| k.key_id == source_key_id)
            .ok_or_else(|| format!("[unknown_key] La API origen '{source_key_id}' no existe."))?
            .selected_models
            .clone();
        for tid in target_key_ids {
            if tid == source_key_id {
                continue;
            }
            let rec = prov
                .keys
                .iter_mut()
                .find(|k| &k.key_id == tid)
                .ok_or_else(|| format!("[unknown_key] La API destino '{tid}' no existe."))?;
            let available: std::collections::BTreeSet<String> =
                rec.models.iter().map(|m| m.id.clone()).collect();
            let (copy, skipped): (Vec<String>, Vec<String>) =
                source.iter().cloned().partition(|m| available.contains(m));
            rec.selected_models = copy.iter().cloned().collect();
            report.push(json!({ "key_id": tid, "copied": copy.len(), "skipped": skipped }));
        }
    }
    app.persist_and_sync(None)?;
    Ok(report)
}

async fn handle_clear_key_cooldown(
    State(app): State<Arc<AppServerState>>,
    Path((raw_provider, key_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    match clear_key_cooldown_core(&app, &raw_provider, &key_id) {
        Ok(val) => Json(val).into_response(),
        Err(msg) => {
            let status = match split_error_code(&msg).0 {
                Some("unknown_key") => StatusCode::NOT_FOUND,
                _ => StatusCode::BAD_REQUEST,
            };
            api_error(&app, status, &msg)
        }
    }
}

async fn handle_refresh_provider(
    State(app): State<Arc<AppServerState>>,
    Path(raw_provider): Path<String>,
    axum::extract::Query(query): axum::extract::Query<RefreshQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let body_opts: RefreshQuery = if body.iter().all(|b| b.is_ascii_whitespace()) {
        RefreshQuery::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };
    let skip_probe = query
        .skip_probe
        .or(body_opts.skip_probe)
        .unwrap_or(false);
    let force = query.force.or(body_opts.force).unwrap_or(false);
    match refresh_provider_core_with_force(&app, &raw_provider, skip_probe, force).await {
        Ok(summary) => Json(json!({
            "ok": true,
            "summary": summary,
            "removed_ghost_models": summary.removed_ghost_models,
            "affected_combos": summary.affected_combos,
            "affected_orchestrators": summary.affected_orchestrators,
            "probing_in_background": summary.probing_in_background,
            "probing_remaining": summary.probing_remaining,
        }))
        .into_response(),
        Err(msg) => api_error(&app, StatusCode::BAD_REQUEST, &msg),
    }
}

#[derive(Deserialize)]
struct FavoriteReq {
    provider: String,
    model: String,
    enabled: bool,
}

async fn handle_favorite(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
    Json(req): Json<FavoriteReq>,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let spec = match find_provider(&req.provider) {
        Ok(s) => s,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": { "message": msg, "code": 400 } })),
            )
                .into_response();
        }
    };
    {
        let mut state = app.state.write().expect("state lock");
        let canonical = format!("{}/{}", spec.id, req.model.trim());
        if req.enabled {
            state.favorites.insert(canonical);
        } else {
            state.favorites.remove(&canonical);
        }
        let favorites = state.favorites.clone();
        if let Some(p) = state.providers.get_mut(spec.id) {
            for k in &mut p.keys {
                sort_models(spec.id, &mut k.models, &favorites);
            }
        }
    }
    if let Err(e) = app.persist_and_sync(None) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": { "message": app.redactor.redact(&e), "code": 500 } })),
        )
            .into_response();
    }
    Json(json!({ "ok": true })).into_response()
}

async fn handle_list_combos(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let state = app.state.read().expect("state lock");
    let now_ms = Utc::now().timestamp_millis();
    let combos: Vec<Value> = state
        .combos
        .iter()
        .map(|c| combo_view(&state, c, now_ms))
        .collect();
    Json(json!({ "combos": combos })).into_response()
}

#[derive(Deserialize)]
struct SetComboReq {
    id: Option<String>,
    name: String,
    /// Optional: orchestrators have their own entity now; kept for backwards compatibility.
    #[serde(default)]
    role: Option<ComboRole>,
    /// `"provider/model"` strings or `{provider, key_id?, model_id}` objects.
    #[serde(default)]
    models: Vec<ModelTarget>,
    #[serde(default)]
    targets: Vec<ModelTarget>,
    thinking: Option<ThinkingLevel>,
}

async fn handle_set_combo(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let req: SetComboReq = match serde_json::from_value(body) {
        Ok(r) => r,
        Err(e) => return api_error(&app, StatusCode::BAD_REQUEST, &format!("[invalid_request] {e}")),
    };
    let mut targets = req.models;
    targets.extend(req.targets);
    match set_combo_targets_core(
        &app,
        req.id,
        &req.name,
        req.role.unwrap_or_default(),
        targets,
        req.thinking.unwrap_or_default(),
    ) {
        Ok(combo) => {
            let state = app.state.read().expect("state lock");
            let view = combo_view(&state, &combo, Utc::now().timestamp_millis());
            Json(json!({ "ok": true, "combo": view })).into_response()
        }
        Err(msg) => api_error(&app, StatusCode::BAD_REQUEST, &msg),
    }
}

async fn handle_delete_combo(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let removed = {
        let mut state = app.state.write().expect("state lock");
        let before = state.combos.len();
        state.combos.retain(|c| c.id != id);
        before != state.combos.len()
    };
    let _ = app.persist_and_sync(None);
    Json(json!({ "ok": true, "removed": removed })).into_response()
}

// ---------------------------------------------------------------------------------------------
// Orchestrators
// ---------------------------------------------------------------------------------------------

async fn handle_list_orchestrators(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let state = app.state.read().expect("state lock");
    let now_ms = Utc::now().timestamp_millis();
    let list: Vec<Value> = state
        .orchestrators
        .iter()
        .map(|o| orchestrator_view(&state, o, now_ms))
        .collect();
    Json(json!({ "orchestrators": list })).into_response()
}

#[derive(Deserialize)]
struct SetOrchestratorReq {
    id: Option<String>,
    name: String,
    favorite: Option<bool>,
    #[serde(default)]
    orchestrators: Vec<ModelTarget>,
    #[serde(default)]
    workers: Vec<ModelTarget>,
    #[serde(default)]
    allow_shared_key: bool,
    thinking: Option<ThinkingLevel>,
}

pub enum OrchestratorError {
    Invalid(String),
    SharedKeyConflict(Vec<Value>),
}

pub fn set_orchestrator_core(
    app: &AppServerState,
    req_value: Value,
) -> Result<(OrchestratorConfig, Vec<Value>), OrchestratorError> {
    let req: SetOrchestratorReq = serde_json::from_value(req_value)
        .map_err(|e| OrchestratorError::Invalid(format!("[invalid_request] {e}")))?;
    let name = req.name.trim();
    if name.is_empty() {
        return Err(OrchestratorError::Invalid(
            "[invalid_request] El nombre del orquestador no puede estar vacio.".to_owned(),
        ));
    }
    if req.orchestrators.is_empty() {
        return Err(OrchestratorError::Invalid(
            "[invalid_request] Debes elegir al menos un modelo Orquestador.".to_owned(),
        ));
    }
    if req.workers.is_empty() {
        return Err(OrchestratorError::Invalid(
            "[invalid_request] Debes elegir al menos un modelo Obrero.".to_owned(),
        ));
    }
    let dedupe = |targets: Vec<ModelTarget>| {
        let mut out: Vec<ModelTarget> = Vec::new();
        for t in targets {
            if !out.contains(&t) {
                out.push(t);
            }
        }
        out
    };
    let orchestrators = dedupe(req.orchestrators);
    let workers = dedupe(req.workers);

    let (conflicts, id, favorite) = {
        let state = app.state.read().expect("state lock");
        for t in orchestrators.iter().chain(workers.iter()) {
            find_provider(&t.provider).map_err(OrchestratorError::Invalid)?;
            let recs = resolve_key_records(&state, t);
            if t.key_id.is_some() && recs.is_empty() {
                return Err(OrchestratorError::Invalid(format!(
                    "[unknown_key] La API '{}' ya no existe en {} (Falta API).",
                    t.key_id.as_deref().unwrap_or_default(),
                    t.provider
                )));
            }
            if !recs.iter().any(|k| k.models.iter().any(|m| m.id == t.model)) {
                return Err(OrchestratorError::Invalid(format!(
                    "[unknown_model] El modelo '{}/{}' no existe en las APIs configuradas.",
                    t.provider, t.model
                )));
            }
        }
        let conflicts = shared_key_conflicts(&state, &orchestrators, &workers);
        let id = req
            .id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| slugify_combo_id(name));
        let favorite = req.favorite.unwrap_or_else(|| {
            state
                .orchestrators
                .iter()
                .find(|o| o.id == id)
                .is_some_and(|o| o.favorite)
        });
        (conflicts, id, favorite)
    };
    if !conflicts.is_empty() && !req.allow_shared_key {
        return Err(OrchestratorError::SharedKeyConflict(conflicts));
    }
    let orch = OrchestratorConfig {
        id: id.clone(),
        name: name.to_owned(),
        favorite,
        orchestrators,
        workers,
        allow_shared_key: req.allow_shared_key,
        thinking: req.thinking,
        updated_at: Utc::now(),
    };
    {
        let mut state = app.state.write().expect("state lock");
        if let Some(existing) = state.orchestrators.iter_mut().find(|o| o.id == id) {
            *existing = orch.clone();
        } else {
            state.orchestrators.push(orch.clone());
        }
    }
    app.persist_and_sync(None).map_err(OrchestratorError::Invalid)?;
    Ok((orch, conflicts))
}

async fn handle_set_orchestrator(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    match set_orchestrator_core(&app, body) {
        Ok((orch, conflicts)) => {
            let state = app.state.read().expect("state lock");
            let view = orchestrator_view(&state, &orch, Utc::now().timestamp_millis());
            Json(json!({
                "ok": true,
                "orchestrator": view,
                "sequential_queue": !conflicts.is_empty(),
                "shared_key_conflicts": conflicts,
                "warnings": if conflicts.is_empty() { json!([]) } else {
                    json!(["Orquestador y obreros comparten API: las llamadas se encolaran en secuencia."])
                },
            }))
            .into_response()
        }
        Err(OrchestratorError::Invalid(msg)) => api_error(&app, StatusCode::BAD_REQUEST, &msg),
        Err(OrchestratorError::SharedKeyConflict(conflicts)) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": {
                "code": "shared_key_conflict",
                "status": 409,
                "message": "El Orquestador y los Obreros comparten la misma API. Marca 'allow_shared_key' para encolar las llamadas en secuencia o usa APIs distintas.",
                "conflicts": conflicts,
                "hint": "allow_shared_key",
            } })),
        )
            .into_response(),
    }
}

async fn handle_delete_orchestrator(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let removed = {
        let mut state = app.state.write().expect("state lock");
        let before = state.orchestrators.len();
        state.orchestrators.retain(|o| o.id != id);
        before != state.orchestrators.len()
    };
    let _ = app.persist_and_sync(None);
    Json(json!({ "ok": true, "removed": removed })).into_response()
}

#[derive(Deserialize)]
struct FavoriteOrchReq {
    enabled: bool,
}

async fn handle_favorite_orchestrator(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<FavoriteOrchReq>,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let found = {
        let mut state = app.state.write().expect("state lock");
        match state.orchestrators.iter_mut().find(|o| o.id == id) {
            Some(o) => {
                o.favorite = req.enabled;
                true
            }
            None => false,
        }
    };
    if !found {
        return api_error(&app, StatusCode::NOT_FOUND, &format!("Orquestador '{id}' no encontrado."));
    }
    let _ = app.persist_and_sync(None);
    Json(json!({ "ok": true, "favorite": req.enabled })).into_response()
}

async fn handle_orchestrator_status(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let status = {
        let state = app.state.read().expect("state lock");
        state
            .orchestrators
            .iter()
            .find(|o| o.id == id)
            .map(|o| orchestrator_status(&state, o, Utc::now().timestamp_millis()))
    };
    match status {
        Some(v) => Json(v).into_response(),
        None => api_error(&app, StatusCode::NOT_FOUND, &format!("Orquestador '{id}' no encontrado.")),
    }
}

#[derive(Deserialize)]
struct AuditQuery {
    session: Option<String>,
    orch: Option<String>,
    limit: Option<usize>,
}

async fn handle_audit(
    State(app): State<Arc<AppServerState>>,
    axum::extract::Query(query): axum::extract::Query<AuditQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let state = app.state.read().expect("state lock");
    let limit = query.limit.unwrap_or(200).clamp(1, 500);
    let mut matching: Vec<&crate::state::TurnAuditEntry> = state
        .audit
        .iter()
        .filter(|e| {
            query
                .session
                .as_deref()
                .is_none_or(|s| e.session_id.as_deref() == Some(s))
                && query
                    .orch
                    .as_deref()
                    .is_none_or(|o| e.orch_id.as_deref() == Some(o))
        })
        .collect();
    let skip = matching.len().saturating_sub(limit);
    matching.drain(0..skip);
    let prompt: u64 = matching.iter().map(|e| e.prompt_tokens).sum();
    let completion: u64 = matching.iter().map(|e| e.completion_tokens).sum();
    let orchestrator_calls = matching.iter().filter(|e| e.role == "orchestrator").count();
    let worker_calls = matching.iter().filter(|e| e.role == "worker").count();
    let worker_solo_calls = matching.iter().filter(|e| e.role == "worker_solo").count();
    let combo_calls = matching.iter().filter(|e| e.role == "combo").count();
    let direct_calls = matching.iter().filter(|e| e.role == "direct").count();
    Json(json!({
        "entries": matching,
        "totals": {
            "requests": matching.len(),
            "prompt_tokens": prompt,
            "completion_tokens": completion,
            "errors": matching.iter().filter(|e| e.status != "ok").count(),
            "orchestrator_calls": orchestrator_calls,
            "worker_calls": worker_calls,
            "worker_solo_calls": worker_solo_calls,
            "combo_calls": combo_calls,
            "direct_calls": direct_calls,
        }
    }))
    .into_response()
}

async fn handle_usage(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let state = app.state.read().expect("state lock");
    Json(json!({ "usage": state.usage })).into_response()
}

async fn handle_v1_models(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let state = app.state.read().expect("state lock");
    let mut data = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (prov_id, prov_state) in &state.providers {
        for k in &prov_state.keys {
            if !k.enabled || k.status == KeyStatus::InvalidKey {
                continue;
            }
            for m in &k.models {
                if !m.status.is_green() {
                    continue;
                }
                let id = format!("{prov_id}/{}", m.id);
                if seen.insert(id.clone()) {
                    data.push(json!({
                        "id": id,
                        "object": "model",
                        "owned_by": prov_id,
                    }));
                }
            }
        }
    }
    for combo in &state.combos {
        if !combo.models.is_empty() {
            data.push(json!({
                "id": format!("combo/{}", combo.id),
                "object": "model",
                "owned_by": "arccode-revolver",
            }));
        }
    }
    for orch in &state.orchestrators {
        if !orch.orchestrators.is_empty() {
            data.push(json!({
                "id": format!("orch/{}", orch.id),
                "object": "model",
                "owned_by": "arccode-revolver",
            }));
        }
        if !orch.workers.is_empty() {
            data.push(json!({
                "id": format!("orch-worker/{}", orch.id),
                "object": "model",
                "owned_by": "arccode-revolver",
            }));
        }
    }
    Json(json!({ "object": "list", "data": data })).into_response()
}

async fn handle_chat_completions(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let (upstream_timeout, stream_stall_timeout) = app.revolver_timeouts();
    let resp = execute_chat_completion_with_daily_cooldown(
        &app.http_client,
        app.vault.as_ref(),
        &app.state,
        &app.endpoint_overrides,
        &app.redactor,
        &headers,
        payload,
        app.keepalive_interval,
        upstream_timeout,
        stream_stall_timeout,
        app.daily_cooldown_secs(),
    )
    .await;
    // Persist updated active slot, cooldowns, and usage counters safely after execution.
    if let Ok(snapshot) = app.state.read().map(|g| g.clone()) {
        let _ = app.paths.save_state(&snapshot);
    }
    resp
}

// ---------------------------------------------------------------------------------------------
// Packs (Phase 6A)
// ---------------------------------------------------------------------------------------------

fn pack_err_status(msg: &str) -> StatusCode {
    match split_error_code(msg).0 {
        Some("not_found") => StatusCode::NOT_FOUND,
        Some(_) => StatusCode::BAD_REQUEST,
        None => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn default_dry_run_true() -> bool {
    true
}

#[derive(Deserialize)]
struct ApplyPackReq {
    #[serde(default = "default_dry_run_true")]
    dry_run: bool,
}

async fn handle_list_packs(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    match list_packs(&app.paths) {
        Ok(packs) => Json(json!({ "packs": packs })).into_response(),
        Err(msg) => api_error(&app, pack_err_status(&msg), &msg),
    }
}

async fn handle_get_pack(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    if let Err(msg) = validate_pack_id(&id) {
        return api_error(&app, StatusCode::BAD_REQUEST, &msg);
    }
    match load_pack(&app.paths, &id) {
        Ok(Some(mut pack)) => {
            sanitize_pack(&mut pack, &app.redactor);
            Json(json!({ "pack": pack })).into_response()
        }
        Ok(None) => api_error(
            &app,
            StatusCode::NOT_FOUND,
            &format!("[not_found] Pack '{id}' no encontrado."),
        ),
        Err(msg) => api_error(&app, pack_err_status(&msg), &msg),
    }
}

async fn handle_upsert_pack(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let raw: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return api_error(&app, StatusCode::BAD_REQUEST, &format!("[invalid_request] {e}")),
    };
    match upsert_pack_from_value(&app.paths, &raw, &app.redactor) {
        Ok(pack) => Json(json!({ "ok": true, "pack": pack })).into_response(),
        Err(msg) => api_error(&app, pack_err_status(&msg), &msg),
    }
}

async fn handle_delete_pack(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    if let Err(msg) = validate_pack_id(&id) {
        return api_error(&app, StatusCode::BAD_REQUEST, &msg);
    }
    match delete_pack(&app.paths, &id) {
        Ok(removed) => Json(json!({ "ok": true, "removed": removed })).into_response(),
        Err(msg) => api_error(&app, pack_err_status(&msg), &msg),
    }
}

async fn handle_export_pack(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    if let Err(msg) = validate_pack_id(&id) {
        return api_error(&app, StatusCode::BAD_REQUEST, &msg);
    }
    match export_pack(&app.paths, &id, &app.redactor) {
        Ok(Some(pack)) => Json(pack).into_response(),
        Ok(None) => api_error(
            &app,
            StatusCode::NOT_FOUND,
            &format!("[not_found] Pack '{id}' no encontrado."),
        ),
        Err(msg) => api_error(&app, pack_err_status(&msg), &msg),
    }
}

async fn handle_import_pack(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let raw: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return api_error(&app, StatusCode::BAD_REQUEST, &format!("[invalid_request] {e}")),
    };
    let state = app.state.read().expect("state lock");
    match import_pack_from_value(&app.paths, &state, &raw, &app.redactor) {
        Ok(res) => Json(res).into_response(),
        Err(msg) => api_error(&app, pack_err_status(&msg), &msg),
    }
}

async fn handle_apply_pack(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    if let Err(msg) = validate_pack_id(&id) {
        return api_error(&app, StatusCode::BAD_REQUEST, &msg);
    }
    let req: ApplyPackReq = if body.iter().all(|b| b.is_ascii_whitespace()) {
        ApplyPackReq { dry_run: true }
    } else {
        match serde_json::from_slice(&body) {
            Ok(r) => r,
            Err(e) => {
                return api_error(
                    &app,
                    StatusCode::BAD_REQUEST,
                    &format!("[invalid_request] {e}"),
                );
            }
        }
    };
    let pack = match load_pack(&app.paths, &id) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return api_error(
                &app,
                StatusCode::NOT_FOUND,
                &format!("[not_found] Pack '{id}' no encontrado."),
            );
        }
        Err(msg) => return api_error(&app, pack_err_status(&msg), &msg),
    };

    if req.dry_run {
        let mut snapshot = app.state.read().expect("state lock").clone();
        let res = apply_pack_to_state(&mut snapshot, &pack, true);
        return Json(res).into_response();
    }

    let res = {
        let mut state = app.state.write().expect("state lock");
        apply_pack_to_state(&mut state, &pack, false)
    };
    if let Err(msg) = app.persist_and_sync(None) {
        return api_error(&app, StatusCode::INTERNAL_SERVER_ERROR, &msg);
    }
    Json(res).into_response()
}

// ---------------------------------------------------------------------------------------------
// Sandboxes (Phase 6C)
// ---------------------------------------------------------------------------------------------

fn sandbox_error_response(app: &AppServerState, err: SandboxError) -> Response {
    let status = StatusCode::from_u16(err.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut err_obj = json!({
        "message": app.redactor.redact(&err.message),
        "code": err.code,
        "status": status.as_u16(),
    });
    if !err.conflicts.is_empty() {
        if let Some(map) = err_obj.as_object_mut() {
            map.insert("conflicts".into(), json!(err.conflicts));
        }
    }
    (status, Json(json!({ "error": err_obj }))).into_response()
}

#[derive(Deserialize)]
struct ListSandboxesQuery {
    repo_path: Option<String>,
}

#[derive(Deserialize)]
struct DiscardSandboxQuery {
    force: Option<String>,
    delete_branch: Option<String>,
}

async fn handle_create_sandbox(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let req: CreateSandboxRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => {
            return api_error(
                &app,
                StatusCode::BAD_REQUEST,
                &format!("[invalid_request] {e}"),
            );
        }
    };
    let paths = app.paths.clone();
    match tokio::task::spawn_blocking(move || create_sandbox(&paths, req)).await {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => sandbox_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error ejecutando tarea de sandbox: {e}"),
        ),
    }
}

async fn handle_list_sandboxes(
    State(app): State<Arc<AppServerState>>,
    axum::extract::Query(query): axum::extract::Query<ListSandboxesQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let paths = app.paths.clone();
    let repo_filter = query.repo_path;
    match tokio::task::spawn_blocking(move || list_sandboxes(&paths, repo_filter.as_deref())).await {
        Ok(Ok(sandboxes)) => Json(json!({ "sandboxes": sandboxes })).into_response(),
        Ok(Err(err)) => sandbox_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error ejecutando tarea de sandbox: {e}"),
        ),
    }
}

async fn handle_diff_sandbox(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let paths = app.paths.clone();
    match tokio::task::spawn_blocking(move || diff_sandbox(&paths, &id)).await {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => sandbox_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error ejecutando tarea de sandbox: {e}"),
        ),
    }
}

async fn handle_promote_sandbox(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let req: PromoteSandboxRequest = if body.iter().all(|b| b.is_ascii_whitespace()) {
        PromoteSandboxRequest::default()
    } else {
        match serde_json::from_slice(&body) {
            Ok(r) => r,
            Err(e) => {
                return api_error(
                    &app,
                    StatusCode::BAD_REQUEST,
                    &format!("[invalid_request] {e}"),
                );
            }
        }
    };
    let paths = app.paths.clone();
    match tokio::task::spawn_blocking(move || promote_sandbox(&paths, &id, req)).await {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => sandbox_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error ejecutando tarea de sandbox: {e}"),
        ),
    }
}

async fn handle_discard_sandbox(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    axum::extract::Query(query): axum::extract::Query<DiscardSandboxQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let force = is_truthy(&query.force);
    let delete_branch = is_truthy(&query.delete_branch);
    let paths = app.paths.clone();
    match tokio::task::spawn_blocking(move || discard_sandbox(&paths, &id, force, delete_branch))
        .await
    {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => sandbox_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error ejecutando tarea de sandbox: {e}"),
        ),
    }
}

async fn handle_policy_check(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let req: PolicyCheckRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => {
            return api_error(
                &app,
                StatusCode::BAD_REQUEST,
                &format!("[invalid_request] {e}"),
            );
        }
    };
    let paths = app.paths.clone();
    match tokio::task::spawn_blocking(move || check_policy(&paths, req)).await {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => sandbox_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error evaluando politica: {e}"),
        ),
    }
}

async fn handle_exec_sandbox(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let req: ExecSandboxRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => {
            return api_error(
                &app,
                StatusCode::BAD_REQUEST,
                &format!("[invalid_request] {e}"),
            );
        }
    };
    let paths = app.paths.clone();
    let redactor = app.redactor.clone();
    match tokio::task::spawn_blocking(move || exec_sandbox(&paths, &id, req, &redactor)).await {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => sandbox_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error ejecutando comando en sandbox: {e}"),
        ),
    }
}

async fn handle_kill_sandbox(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let req: KillSandboxRequest = if body.iter().all(|b| b.is_ascii_whitespace()) {
        KillSandboxRequest::default()
    } else {
        match serde_json::from_slice(&body) {
            Ok(r) => r,
            Err(e) => {
                return api_error(
                    &app,
                    StatusCode::BAD_REQUEST,
                    &format!("[invalid_request] {e}"),
                );
            }
        }
    };
    let paths = app.paths.clone();
    match tokio::task::spawn_blocking(move || kill_sandbox_execs(&paths, &id, req)).await {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => sandbox_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error enviando senal de parada al sandbox: {e}"),
        ),
    }
}

// ---------------------------------------------------------------------------------------------
// Persistent Project Memory (Stage 7A)
// ---------------------------------------------------------------------------------------------

fn memory_error_response(app: &AppServerState, err: MemoryError) -> Response {
    let status = StatusCode::from_u16(err.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let err_obj = json!({
        "message": app.redactor.redact(&err.message),
        "code": err.code,
        "status": status.as_u16(),
    });
    (status, Json(json!({ "error": err_obj }))).into_response()
}

fn parse_optional_bool(raw: &Option<String>, field: &str) -> Result<Option<bool>, String> {
    let Some(v) = raw.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if v == "1" || v.eq_ignore_ascii_case("true") {
        Ok(Some(true))
    } else if v == "0" || v.eq_ignore_ascii_case("false") {
        Ok(Some(false))
    } else {
        Err(format!(
            "[invalid_request] Parametro '{field}' invalido: '{v}'. Usa true o false."
        ))
    }
}

#[derive(Deserialize)]
struct ListMemoryQuery {
    repo_path: Option<String>,
    project_hash: Option<String>,
    kind: Option<String>,
    tag: Option<String>,
    q: Option<String>,
    pinned: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct DeleteMemoryQuery {
    repo_path: Option<String>,
    project_hash: Option<String>,
}

async fn handle_list_memory_projects(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let paths = app.paths.clone();
    match tokio::task::spawn_blocking(move || list_memory_projects(&paths)).await {
        Ok(Ok(projects)) => Json(json!({ "ok": true, "projects": projects })).into_response(),
        Ok(Err(err)) => memory_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error listando proyectos de memoria: {e}"),
        ),
    }
}

async fn handle_list_memory(
    State(app): State<Arc<AppServerState>>,
    axum::extract::Query(query): axum::extract::Query<ListMemoryQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let pinned = match parse_optional_bool(&query.pinned, "pinned") {
        Ok(v) => v,
        Err(msg) => return api_error(&app, StatusCode::BAD_REQUEST, &msg),
    };
    let filter = ListMemoryFilter {
        repo_path: query.repo_path,
        project_hash: query.project_hash,
        kind: query.kind,
        tag: query.tag,
        q: query.q,
        pinned,
        limit: query.limit,
    };
    let paths = app.paths.clone();
    match tokio::task::spawn_blocking(move || list_memory(&paths, filter)).await {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => memory_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error consultando memoria del proyecto: {e}"),
        ),
    }
}

async fn handle_create_memory(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let req: CreateMemoryRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => {
            return api_error(
                &app,
                StatusCode::BAD_REQUEST,
                &format!("[invalid_request] {e}"),
            );
        }
    };
    let paths = app.paths.clone();
    let redactor = app.redactor.clone();
    match tokio::task::spawn_blocking(move || create_memory_entry(&paths, req, &redactor)).await {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => memory_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error guardando entrada de memoria: {e}"),
        ),
    }
}

async fn handle_update_memory(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let req: UpdateMemoryRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => {
            return api_error(
                &app,
                StatusCode::BAD_REQUEST,
                &format!("[invalid_request] {e}"),
            );
        }
    };
    let paths = app.paths.clone();
    let redactor = app.redactor.clone();
    match tokio::task::spawn_blocking(move || update_memory_entry(&paths, &id, req, &redactor))
        .await
    {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => memory_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error actualizando entrada de memoria: {e}"),
        ),
    }
}

async fn handle_delete_memory(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    axum::extract::Query(query): axum::extract::Query<DeleteMemoryQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let paths = app.paths.clone();
    match tokio::task::spawn_blocking(move || {
        delete_memory_entry(
            &paths,
            &id,
            query.repo_path.as_deref(),
            query.project_hash.as_deref(),
        )
    })
    .await
    {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => memory_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error eliminando entrada de memoria: {e}"),
        ),
    }
}

async fn handle_memory_context(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let req: MemoryContextRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => {
            return api_error(
                &app,
                StatusCode::BAD_REQUEST,
                &format!("[invalid_request] {e}"),
            );
        }
    };
    let paths = app.paths.clone();
    match tokio::task::spawn_blocking(move || build_memory_context(&paths, req)).await {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => memory_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error generando paquete de contexto: {e}"),
        ),
    }
}

// ---------------------------------------------------------------------------------------------
// /grill-me Interview Engine & Frozen Session Profile (Stage 7B)
// ---------------------------------------------------------------------------------------------

fn grill_error_response(app: &AppServerState, err: GrillError) -> Response {
    let status = StatusCode::from_u16(err.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let err_obj = json!({
        "message": app.redactor.redact(&err.message),
        "code": err.code,
        "status": status.as_u16(),
    });
    (status, Json(json!({ "error": err_obj }))).into_response()
}

#[derive(Deserialize)]
struct ListGrillSessionsQuery {
    repo_path: Option<String>,
    project_hash: Option<String>,
    status: Option<String>,
}

#[derive(Deserialize)]
struct GetGrillSessionQuery {
    repo_path: Option<String>,
    project_hash: Option<String>,
}

async fn handle_create_grill_session(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let req: CreateGrillSessionRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => {
            return api_error(
                &app,
                StatusCode::BAD_REQUEST,
                &format!("[invalid_request] {e}"),
            );
        }
    };
    let paths = app.paths.clone();
    let redactor = app.redactor.clone();
    match tokio::task::spawn_blocking(move || create_grill_session(&paths, req, &redactor)).await {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => grill_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error creando sesion /grill-me: {e}"),
        ),
    }
}

async fn handle_list_grill_sessions(
    State(app): State<Arc<AppServerState>>,
    axum::extract::Query(query): axum::extract::Query<ListGrillSessionsQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let paths = app.paths.clone();
    match tokio::task::spawn_blocking(move || {
        list_grill_sessions(
            &paths,
            query.repo_path.as_deref(),
            query.project_hash.as_deref(),
            query.status.as_deref(),
        )
    })
    .await
    {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => grill_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error listando sesiones /grill-me: {e}"),
        ),
    }
}

async fn handle_get_grill_session(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    axum::extract::Query(query): axum::extract::Query<GetGrillSessionQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let paths = app.paths.clone();
    match tokio::task::spawn_blocking(move || {
        get_grill_session(
            &paths,
            &id,
            query.repo_path.as_deref(),
            query.project_hash.as_deref(),
        )
    })
    .await
    {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => grill_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error consultando sesion /grill-me: {e}"),
        ),
    }
}

async fn handle_grill_turn(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let req: GrillTurnRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => {
            return api_error(
                &app,
                StatusCode::BAD_REQUEST,
                &format!("[invalid_request] {e}"),
            );
        }
    };
    let paths = app.paths.clone();
    let redactor = app.redactor.clone();
    match tokio::task::spawn_blocking(move || record_grill_turn(&paths, &id, req, &redactor)).await
    {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => grill_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error registrando turno /grill-me: {e}"),
        ),
    }
}

async fn handle_complete_grill_session(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let req: CompleteGrillRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => {
            return api_error(
                &app,
                StatusCode::BAD_REQUEST,
                &format!("[invalid_request] {e}"),
            );
        }
    };
    let paths = app.paths.clone();
    let redactor = app.redactor.clone();
    match tokio::task::spawn_blocking(move || complete_grill_session(&paths, &id, req, &redactor))
        .await
    {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => grill_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error completando sesion /grill-me: {e}"),
        ),
    }
}

async fn handle_grill_prompt_pack(
    State(app): State<Arc<AppServerState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    let req: GrillPromptPackRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => {
            return api_error(
                &app,
                StatusCode::BAD_REQUEST,
                &format!("[invalid_request] {e}"),
            );
        }
    };
    let paths = app.paths.clone();
    match tokio::task::spawn_blocking(move || build_grill_prompt_pack(&paths, &id, req)).await {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(err)) => grill_error_response(&app, err),
        Err(e) => api_error(
            &app,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error generando prompt-pack /grill-me: {e}"),
        ),
    }
}

pub fn build_router(app: Arc<AppServerState>) -> Router {
    Router::new()
        .route("/api/v1/health", get(handle_health))
        .route("/api/v1/providers", get(handle_providers))
        .route("/api/v1/providers/{id}/keys", post(handle_add_key))
        .route("/api/v1/providers/{id}/keys/{key_id}", delete(handle_delete_key))
        .route("/api/v1/providers/{id}/keys/{key_id}/impact", get(handle_key_impact))
        .route(
            "/api/v1/providers/{id}/keys/{key_id}/selection",
            post(handle_key_selection),
        )
        .route(
            "/api/v1/providers/{id}/keys/{key_id}/copy-selection",
            post(handle_copy_selection),
        )
        .route(
            "/api/v1/providers/{id}/keys/{key_id}/clear-cooldown",
            post(handle_clear_key_cooldown),
        )
        .route("/api/v1/providers/{id}/refresh", post(handle_refresh_provider))
        .route("/api/v1/favorites", post(handle_favorite))
        .route("/api/v1/combos", get(handle_list_combos).post(handle_set_combo))
        .route("/api/v1/combos/{id}", delete(handle_delete_combo))
        .route(
            "/api/v1/orchestrators",
            get(handle_list_orchestrators).post(handle_set_orchestrator),
        )
        .route("/api/v1/orchestrators/{id}", delete(handle_delete_orchestrator))
        .route(
            "/api/v1/orchestrators/{id}/favorite",
            post(handle_favorite_orchestrator),
        )
        .route(
            "/api/v1/orchestrators/{id}/status",
            get(handle_orchestrator_status),
        )
        .route("/api/v1/packs", get(handle_list_packs).post(handle_upsert_pack))
        .route("/api/v1/packs/import", post(handle_import_pack))
        .route(
            "/api/v1/packs/{id}",
            get(handle_get_pack).delete(handle_delete_pack),
        )
        .route("/api/v1/packs/{id}/export", get(handle_export_pack))
        .route("/api/v1/packs/{id}/apply", post(handle_apply_pack))
        .route("/api/v1/policy/check", post(handle_policy_check))
        .route(
            "/api/v1/sandboxes",
            get(handle_list_sandboxes).post(handle_create_sandbox),
        )
        .route("/api/v1/sandboxes/{id}", delete(handle_discard_sandbox))
        .route("/api/v1/sandboxes/{id}/diff", get(handle_diff_sandbox))
        .route("/api/v1/sandboxes/{id}/promote", post(handle_promote_sandbox))
        .route("/api/v1/sandboxes/{id}/exec", post(handle_exec_sandbox))
        .route("/api/v1/sandboxes/{id}/kill", post(handle_kill_sandbox))
        .route("/api/v1/memory/projects", get(handle_list_memory_projects))
        .route("/api/v1/memory/context", post(handle_memory_context))
        .route(
            "/api/v1/memory",
            get(handle_list_memory).post(handle_create_memory),
        )
        .route(
            "/api/v1/memory/{id}",
            patch(handle_update_memory).delete(handle_delete_memory),
        )
        .route(
            "/api/v1/grill/sessions",
            get(handle_list_grill_sessions).post(handle_create_grill_session),
        )
        .route("/api/v1/grill/sessions/{id}", get(handle_get_grill_session))
        .route("/api/v1/grill/sessions/{id}/turn", post(handle_grill_turn))
        .route(
            "/api/v1/grill/sessions/{id}/complete",
            post(handle_complete_grill_session),
        )
        .route(
            "/api/v1/grill/sessions/{id}/prompt-pack",
            post(handle_grill_prompt_pack),
        )
        .route("/api/v1/audit", get(handle_audit))
        .route("/api/v1/usage", get(handle_usage))
        .route("/v1/models", get(handle_v1_models))
        .route("/v1/chat/completions", post(handle_chat_completions))
        .with_state(app)
}

/// Pre-validates a key against the live provider WITHOUT storing it anywhere.
/// Returns `Ok(true)` when verified, `Ok(false)` when it could not be verified (offline/unknown)
/// and `Err([invalid_api_key] ...)` when the provider rejected it with 401/403.
async fn prevalidate_key(
    app: &AppServerState,
    spec: &'static crate::providers::ProviderSpec,
    key: &str,
) -> Result<bool, String> {
    let endpoints = app
        .endpoint_overrides
        .get(spec.id)
        .cloned()
        .unwrap_or_default();
    let rejected = || {
        format!(
            "[invalid_api_key] {} rechazo la clave (HTTP 401/403). Revisa que este completa y activa; no se guardo.",
            spec.display_name
        )
    };
    let discovered =
        match fetch_provider_models(&app.http_client, spec, Some(key), &endpoints, &app.redactor).await {
            Ok(list) => list,
            Err(e) if is_auth_error(&e) => return Err(rejected()),
            Err(e) if is_offline_error(&e) => return Ok(false),
            Err(_) => return Ok(false),
        };
    let Some(first) = discovered.first() else {
        return Ok(false);
    };
    let pre_timeout = app
        .sync_probe_budget()
        .map_or(app.probe_timeout, |b| app.probe_timeout.min(b));
    let probed = {
        let _permit = acquire_probe_permit(spec, &endpoints).await;
        probe_single_model(
            &app.http_client,
            spec,
            Some(key),
            first,
            None,
            pre_timeout,
            &endpoints,
            &app.redactor,
        )
        .await
    };
    if probed.status == ModelProbeStatus::AuthError {
        return Err(rejected());
    }
    Ok(true)
}

pub async fn add_key_core(
    app: &AppServerState,
    raw_provider: &str,
    api_key: &str,
    label: Option<String>,
    skip_probe: bool,
) -> Result<Value, String> {
    let spec = find_provider(raw_provider)?;
    let trimmed = api_key.trim();
    if spec.local {
        return Err(format!(
            "[local_provider] {} es local y no necesita clave API.",
            spec.display_name
        ));
    }
    if trimmed.is_empty() {
        return Err("[invalid_api_key] La clave API no puede estar vacia.".to_owned());
    }
    validate_key_prefix(spec.id, trimmed)?;
    validate_secret_size(trimmed)?;
    app.redactor.register(trimmed);

    // Duplicate detection (same secret already configured for this provider).
    {
        let targets: Vec<String> = app
            .state
            .read()
            .expect("state lock")
            .providers
            .get(spec.id)
            .map(|p| p.keys.iter().map(|k| k.credential_target.clone()).collect())
            .unwrap_or_default();
        for t in targets.iter().filter(|t| !t.is_empty()) {
            if app.vault.read(t)?.is_some_and(|existing| existing == trimmed) {
                return Err(format!(
                    "[duplicate_key] Esa clave ya esta configurada en {}.",
                    spec.display_name
                ));
            }
        }
    }

    // Authenticate BEFORE touching Credential Manager / state.json.
    let validation = if skip_probe {
        "skipped"
    } else if prevalidate_key(app, spec, trimmed).await? {
        "verified"
    } else {
        "unverified"
    };

    let key_id = format!("k-{}", &Uuid::new_v4().simple().to_string()[..8]);
    let target = key_target(&app.paths.scope, spec.id, &key_id);
    app.vault.store(&target, spec.id, trimmed)?;

    let fingerprint = mask_key(trimmed);
    {
        let mut state = app.state.write().expect("state lock");
        let prov = state
            .providers
            .entry(spec.id.to_owned())
            .or_insert_with(ProviderState::default);
        let final_label = label
            .filter(|l| !l.trim().is_empty())
            .unwrap_or_else(|| next_key_label(&prov.keys));
        prov.keys.push(KeyRecord {
            key_id: key_id.clone(),
            label: final_label,
            fingerprint: fingerprint.clone(),
            credential_target: target,
            enabled: true,
            status: KeyStatus::Active,
            cooldown_until_ms: None,
            consecutive_429s: 0,
            last_error: None,
            models: Vec::new(),
            selected_models: Default::default(),
            created_at: Utc::now(),
        });
    }

    let summary = refresh_provider_core_with_force(app, spec.id, skip_probe, false).await?;

    // Safety net: the full probe may still reveal that every model rejected the key.
    let rejected_after_probe = !skip_probe
        && app
            .state
            .read()
            .expect("state lock")
            .providers
            .get(spec.id)
            .and_then(|p| p.keys.iter().find(|k| k.key_id == key_id))
            .is_some_and(|k| k.status == KeyStatus::InvalidKey);
    if rejected_after_probe {
        let _ = remove_key_core(app, spec.id, &key_id);
        return Err(format!(
            "[invalid_api_key] {} rechazo la clave (HTTP 401/403). No se guardo.",
            spec.display_name
        ));
    }
    Ok(json!({
        "ok": true,
        "provider": spec.id,
        "key_id": key_id,
        "fingerprint": fingerprint,
        "validation": validation,
        "privacy_notice": spec.privacy_notice,
        "trains_on_free_prompts": spec.trains_on_free_prompts,
        "probing_in_background": summary.probing_in_background,
        "probing_remaining": summary.probing_remaining,
        "summary": summary,
    }))
}

pub fn clear_key_cooldown_core(
    app: &AppServerState,
    raw_provider: &str,
    key_id: &str,
) -> Result<Value, String> {
    let spec = find_provider(raw_provider)?;
    let cleared_candidates = {
        let mut state = app.state.write().expect("state lock");
        let Some(prov) = state.providers.get_mut(spec.id) else {
            return Err(format!(
                "[unknown_key] La clave '{key_id}' no existe en {}.",
                spec.display_name
            ));
        };
        let Some(rec) = prov.keys.iter_mut().find(|k| k.key_id == key_id) else {
            return Err(format!(
                "[unknown_key] La clave '{key_id}' no existe en {}.",
                spec.display_name
            ));
        };
        if rec.status == KeyStatus::Cooldown {
            rec.status = KeyStatus::Active;
        }
        rec.cooldown_until_ms = None;
        rec.consecutive_429s = 0;
        rec.last_error = None;

        let prefix = format!("{}/{key_id}/", spec.id);
        let before = state.candidate_cooldowns.len();
        state
            .candidate_cooldowns
            .retain(|k, _| !k.starts_with(&prefix));
        before.saturating_sub(state.candidate_cooldowns.len())
    };
    bump_probe_generation(&app.paths.scope, spec.id, key_id);
    app.persist_and_sync(None)?;
    Ok(json!({
        "ok": true,
        "provider": spec.id,
        "key_id": key_id,
        "status": "active",
        "cleared_candidate_cooldowns": cleared_candidates,
    }))
}

pub fn remove_key_core(
    app: &AppServerState,
    raw_provider: &str,
    key_id: &str,
) -> Result<bool, String> {
    let spec = find_provider(raw_provider)?;
    if key_id == LOCAL_OLLAMA_KEY_ID {
        return Err("[local_key] La conexion local de Ollama no se puede eliminar.".to_owned());
    }
    // Invalidate any in-flight background probes for this key immediately.
    bump_probe_generation(&app.paths.scope, spec.id, key_id);
    // Combos/orchestrators referencing this key are intentionally left intact: they report
    // `missing_api` ("Falta API") instead of being rewritten or crashing.
    let target_to_delete = {
        let mut state = app.state.write().expect("state lock");
        let Some(prov) = state.providers.get_mut(spec.id) else {
            return Ok(false);
        };
        let Some(pos) = prov.keys.iter().position(|k| k.key_id == key_id) else {
            return Ok(false);
        };
        let removed = prov.keys.remove(pos);
        if prov.active_index >= prov.keys.len() {
            prov.active_index = 0;
        }
        let prefix = format!("{}/{key_id}/", spec.id);
        state
            .candidate_cooldowns
            .retain(|k, _| !k.starts_with(&prefix));
        removed.credential_target
    };
    if !target_to_delete.is_empty() {
        let _ = app.vault.delete(&target_to_delete)?;
    }
    app.persist_and_sync(None)?;
    Ok(true)
}

fn spawn_background_probe_jobs(
    app: &AppServerState,
    spec: &'static crate::providers::ProviderSpec,
    endpoints: EndpointOverrides,
    jobs: Vec<(BackgroundProbeJob, u64)>,
) {
    let state_lock = app.state.clone();
    let paths = app.paths.clone();
    let http_client = app.http_client.clone();
    let redactor = app.redactor.clone();
    let probe_timeout = app.probe_timeout;
    let daily_cooldown_secs = app.daily_cooldown_secs();

    for (job, launched_gen) in jobs {
        let state_lock = state_lock.clone();
        let paths = paths.clone();
        let http_client = http_client.clone();
        let redactor = redactor.clone();
        let endpoints = endpoints.clone();
        tokio::spawn(async move {
            let favorites = state_lock
                .read()
                .map(|g| g.favorites.clone())
                .unwrap_or_default();
            let opts = ProbeKeyOptions {
                prioritized_ids: BTreeSet::new(),
                previous_models: Vec::new(),
                force: true,
                sync_budget: None,
            };
            let outcome = probe_key_models_with_options(
                &http_client,
                spec,
                Some(&job.secret),
                &job.remaining,
                &job.catalog_meta,
                &favorites,
                probe_timeout,
                &endpoints,
                &redactor,
                &opts,
            )
            .await;

            // Safely merge ONLY if the key still exists and no newer refresh/delete superseded it.
            let (snapshot_opt, sync_opencode) = {
                let Ok(mut guard) = state_lock.write() else {
                    return;
                };
                if current_probe_generation(&paths.scope, spec.id, &job.key_id) != launched_gen {
                    return;
                }
                let favs = guard.favorites.clone();
                let Some(prov) = guard.providers.get_mut(spec.id) else {
                    return;
                };
                let Some(rec) = prov.keys.iter_mut().find(|k| k.key_id == job.key_id) else {
                    return;
                };
                let prev_green = rec.models.iter().filter(|m| m.status.is_green()).count();
                for probed in outcome.models {
                    if let Some(existing) = rec.models.iter_mut().find(|m| m.id == probed.id) {
                        *existing = probed;
                    } else {
                        rec.models.push(probed);
                    }
                }
                sort_models(spec.id, &mut rec.models, &favs);
                if !outcome.key_valid {
                    rec.status = KeyStatus::InvalidKey;
                    rec.cooldown_until_ms = None;
                    rec.last_error = outcome.error.map(|e| redactor.redact(&e));
                } else if outcome.daily_quota_exhausted {
                    rec.status = KeyStatus::Cooldown;
                    rec.cooldown_until_ms =
                        Some(Utc::now().timestamp_millis() + daily_cooldown_secs.max(1) * 1000);
                    rec.last_error = outcome.error.map(|e| redactor.redact(&e));
                }
                let new_green = rec.models.iter().filter(|m| m.status.is_green()).count();
                (Some(guard.clone()), new_green > prev_green)
            };

            if let Some(snapshot) = snapshot_opt {
                let _ = paths.save_state(&snapshot);
                if sync_opencode {
                    let _ = sync_opencode_config(&paths, None, &snapshot);
                }
            }
        });
    }
}

pub async fn refresh_provider_core(
    app: &AppServerState,
    raw_provider: &str,
    skip_probe: bool,
) -> Result<crate::catalog::RefreshSummary, String> {
    refresh_provider_core_with_force(app, raw_provider, skip_probe, false).await
}

pub async fn refresh_provider_core_with_force(
    app: &AppServerState,
    raw_provider: &str,
    skip_probe: bool,
    force: bool,
) -> Result<crate::catalog::RefreshSummary, String> {
    let spec = find_provider(raw_provider)?;
    let endpoints = app
        .endpoint_overrides
        .get(spec.id)
        .cloned()
        .unwrap_or_default();
    let mut working_state = app.state.read().expect("state lock").clone();
    let (summary, bg_jobs) = refresh_provider_state_with_options(
        &app.http_client,
        &app.paths,
        app.vault.as_ref(),
        &mut working_state,
        spec.id,
        app.probe_timeout,
        &endpoints,
        app.models_dev_url.as_deref(),
        &app.redactor,
        skip_probe,
        force,
        app.sync_probe_budget(),
        app.daily_cooldown_secs(),
    )
    .await?;

    let mut launched_jobs: Vec<(BackgroundProbeJob, u64)> = Vec::new();
    {
        // BUG-05 fix: surgically merge ONLY the refreshed provider and its ghost-model pruning
        // so concurrent Revolver turns (usage, last_provider/model/context_window, audit,
        // other providers and per-candidate cooldowns) are NEVER clobbered by a stale snapshot.
        let mut guard = app.state.write().expect("state lock");
        let refreshed_prov_opt = working_state.providers.remove(spec.id);
        let mut live_model_ids: BTreeSet<String> = refreshed_prov_opt
            .as_ref()
            .map(|p| {
                p.keys
                    .iter()
                    .flat_map(|k| k.models.iter().map(|m| m.id.clone()))
                    .collect()
            })
            .unwrap_or_default();
        for job in &bg_jobs {
            for m in &job.remaining {
                live_model_ids.insert(m.id.clone());
            }
        }
        if let Some(mut refreshed_prov) = refreshed_prov_opt {
            if let Some(existing_prov) = guard.providers.get(spec.id) {
                for existing_key in &existing_prov.keys {
                    if !refreshed_prov
                        .keys
                        .iter()
                        .any(|k| k.key_id == existing_key.key_id)
                    {
                        refreshed_prov.keys.push(existing_key.clone());
                    }
                }
            }
            // Bump generation for every key in this provider to supersede older background probes.
            let mut key_gens: BTreeMap<String, u64> = BTreeMap::new();
            for k in &refreshed_prov.keys {
                let g = bump_probe_generation(&app.paths.scope, spec.id, &k.key_id);
                key_gens.insert(k.key_id.clone(), g);
            }
            for job in bg_jobs {
                if let Some(&generation) = key_gens.get(&job.key_id) {
                    launched_jobs.push((job, generation));
                }
            }
            guard.providers.insert(spec.id.to_owned(), refreshed_prov);
        }

        if force {
            let prov_prefix = format!("{}/", spec.id);
            guard
                .candidate_cooldowns
                .retain(|k, _| !k.starts_with(&prov_prefix));
        }

        if !summary.offline && (summary.discovered_models > 0 || !summary.removed_models.is_empty())
        {
            let removed_set: BTreeSet<&str> =
                summary.removed_models.iter().map(String::as_str).collect();
            let is_ghost_model = |model_id: &str| {
                removed_set.contains(model_id)
                    || (!live_model_ids.is_empty() && !live_model_ids.contains(model_id))
            };
            guard.favorites.retain(|fav| {
                let Some((p, m)) = fav.split_once('/') else {
                    return true;
                };
                p != spec.id || !is_ghost_model(m)
            });
            for combo in &mut guard.combos {
                combo
                    .models
                    .retain(|t| t.provider != spec.id || !is_ghost_model(&t.model));
            }
            for orch in &mut guard.orchestrators {
                orch.orchestrators
                    .retain(|t| t.provider != spec.id || !is_ghost_model(&t.model));
                orch.workers
                    .retain(|t| t.provider != spec.id || !is_ghost_model(&t.model));
            }
            guard.candidate_cooldowns.retain(|key, _cd| {
                let mut parts = key.splitn(3, '/');
                let Some(prov) = parts.next() else {
                    return true;
                };
                let Some(_key_id) = parts.next() else {
                    return true;
                };
                let Some(model) = parts.next() else {
                    return true;
                };
                prov != spec.id || !is_ghost_model(model)
            });
        }
    }
    app.persist_and_sync(None)?;
    if !launched_jobs.is_empty() {
        spawn_background_probe_jobs(app, spec, endpoints, launched_jobs);
    }
    Ok(summary)
}

pub fn set_combo_core(
    app: &AppServerState,
    id: Option<String>,
    name: &str,
    role: ComboRole,
    raw_models: &[String],
    thinking: ThinkingLevel,
) -> Result<ComboConfig, String> {
    let mut targets = Vec::new();
    for raw in raw_models {
        targets.push(ModelTarget::parse(raw)?);
    }
    set_combo_targets_core(app, id, name, role, targets, thinking)
}

pub fn set_combo_targets_core(
    app: &AppServerState,
    id: Option<String>,
    name: &str,
    role: ComboRole,
    raw_targets: Vec<ModelTarget>,
    thinking: ThinkingLevel,
) -> Result<ComboConfig, String> {
    let clean_name = name.trim();
    if clean_name.is_empty() {
        return Err("El nombre del combo no puede estar vacio.".to_owned());
    }
    let mut models: Vec<ModelTarget> = Vec::new();
    for target in raw_targets {
        find_provider(&target.provider)?;
        if !models.contains(&target) {
            models.push(target);
        }
    }
    if models.is_empty() {
        return Err("Debes incluir al menos un modelo valido en el combo.".to_owned());
    }
    let combo_id = id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| slugify_combo_id(clean_name));
    let combo = ComboConfig {
        id: combo_id.clone(),
        name: clean_name.to_owned(),
        role,
        models,
        thinking,
        updated_at: Utc::now(),
    };
    {
        let mut state = app.state.write().expect("state lock");
        if let Some(existing) = state.combos.iter_mut().find(|c| c.id == combo_id) {
            *existing = combo.clone();
        } else {
            state.combos.push(combo.clone());
        }
    }
    app.persist_and_sync(None)?;
    Ok(combo)
}

pub async fn serve_daemon(
    paths: AppPaths,
    vault: Arc<dyn VaultBackend>,
    preferred_port: u16,
) -> Result<(), String> {
    paths.ensure_dirs()?;
    let local_token = ensure_local_token(&paths, vault.as_ref())?;
    let initial_state = paths.load_state()?;
    let redactor = Arc::new(SecretRedactor::new());
    redactor.register(&local_token);

    // Register existing secrets for defensive redaction without writing them anywhere.
    for prov in initial_state.providers.values() {
        for key in &prov.keys {
            if let Ok(Some(secret)) = vault.read(&key.credential_target) {
                redactor.register(&secret);
            }
        }
    }

    let addr: SocketAddr = ([127, 0, 0, 1], preferred_port).into();
    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(_) => TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .map_err(|e| format!("No se pudo abrir puerto local para arccode-router: {e}"))?,
    };
    let bound_addr = listener
        .local_addr()
        .map_err(|e| format!("Error leyendo puerto local: {e}"))?;
    let base_url = format!("http://127.0.0.1:{}", bound_addr.port());

    let app_state = Arc::new(AppServerState {
        paths: paths.clone(),
        vault,
        http_client: Client::builder()
            .user_agent("ARCapp-ArcCode-Router/0.1")
            .build()
            .map_err(|e| format!("Error inicializando cliente HTTP: {e}"))?,
        state: Arc::new(RwLock::new(initial_state)),
        redactor,
        local_token,
        endpoint_overrides: BTreeMap::new(),
        models_dev_url: None,
        probe_timeout: DEFAULT_PROBE_TIMEOUT,
        keepalive_interval: DEFAULT_KEEPALIVE_INTERVAL,
    });

    app_state.paths.write_runtime(&RuntimeInfo {
        port: bound_addr.port(),
        pid: std::process::id(),
        base_url: base_url.clone(),
        started_at: Utc::now(),
    })?;
    let _ = app_state.persist_and_sync(Some(&base_url));

    let router = build_router(app_state.clone());

    // Detect local Ollama in the background so it appears (or reports offline) without any cloud key.
    {
        let app = app_state.clone();
        tokio::spawn(async move {
            let _ = refresh_provider_core(&app, "ollama", false).await;
        });
    }
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|e| format!("Error en servidor arccode-router: {e}"))?;
    Ok(())
}
