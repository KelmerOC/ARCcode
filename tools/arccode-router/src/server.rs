use crate::catalog::{refresh_provider_state, sync_opencode_config};
use crate::prober::{DEFAULT_PROBE_TIMEOUT, EndpointOverrides};
use crate::providers::{PROVIDERS, find_provider};
use crate::redact::{SecretRedactor, mask_key};
use crate::revolver::{DEFAULT_KEEPALIVE_INTERVAL, execute_chat_completion};
use crate::state::{
    AppPaths, ComboConfig, ComboRole, KeyRecord, KeyStatus, ModelTarget, ProviderState,
    RouterState, RuntimeInfo, ThinkingLevel, slugify_combo_id, sort_models,
};
use crate::vault::{VaultBackend, key_target, local_token_target};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::Utc;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::net::TcpListener;
use uuid::Uuid;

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
                                "active_slot": idx == p.active_index,
                                "enabled": k.enabled,
                                "status": k.status,
                                "cooldown_until_ms": k.cooldown_until_ms,
                                "last_error": k.last_error,
                                "green_count": green_count,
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
                "last_refreshed_at": pstate.and_then(|p| p.last_refreshed_at),
                "catalog_error": pstate.and_then(|p| p.catalog_error.as_ref()),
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

#[derive(Deserialize)]
struct RefreshQuery {
    skip_probe: Option<bool>,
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
        Err(msg) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": { "message": app.redactor.redact(&msg), "code": 400 } })),
        )
            .into_response(),
    }
}

async fn handle_delete_key(
    State(app): State<Arc<AppServerState>>,
    Path((raw_provider, key_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    match remove_key_core(&app, &raw_provider, &key_id) {
        Ok(removed) => Json(json!({ "ok": true, "removed": removed })).into_response(),
        Err(msg) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": { "message": app.redactor.redact(&msg), "code": 400 } })),
        )
            .into_response(),
    }
}

async fn handle_refresh_provider(
    State(app): State<Arc<AppServerState>>,
    Path(raw_provider): Path<String>,
    axum::extract::Query(query): axum::extract::Query<RefreshQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    match refresh_provider_core(&app, &raw_provider, query.skip_probe.unwrap_or(false)).await {
        Ok(summary) => Json(json!({ "ok": true, "summary": summary })).into_response(),
        Err(msg) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": { "message": app.redactor.redact(&msg), "code": 400 } })),
        )
            .into_response(),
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
    Json(json!({ "combos": state.combos })).into_response()
}

#[derive(Deserialize)]
struct SetComboReq {
    id: Option<String>,
    name: String,
    role: ComboRole,
    models: Vec<String>,
    thinking: Option<ThinkingLevel>,
}

async fn handle_set_combo(
    State(app): State<Arc<AppServerState>>,
    headers: HeaderMap,
    Json(req): Json<SetComboReq>,
) -> Response {
    if let Err(r) = check_auth(&headers, &app.local_token) {
        return r;
    }
    match set_combo_core(
        &app,
        req.id,
        &req.name,
        req.role,
        &req.models,
        req.thinking.unwrap_or_default(),
    ) {
        Ok(combo) => Json(json!({ "ok": true, "combo": combo })).into_response(),
        Err(msg) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": { "message": app.redactor.redact(&msg), "code": 400 } })),
        )
            .into_response(),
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
    let resp = execute_chat_completion(
        &app.http_client,
        app.vault.as_ref(),
        &app.state,
        &app.endpoint_overrides,
        &app.redactor,
        &headers,
        payload,
        app.keepalive_interval,
    )
    .await;
    // Persist updated active slot, cooldowns, and usage counters safely after execution.
    if let Ok(snapshot) = app.state.read().map(|g| g.clone()) {
        let _ = app.paths.save_state(&snapshot);
    }
    resp
}

pub fn build_router(app: Arc<AppServerState>) -> Router {
    Router::new()
        .route("/api/v1/health", get(handle_health))
        .route("/api/v1/providers", get(handle_providers))
        .route("/api/v1/providers/{id}/keys", post(handle_add_key))
        .route("/api/v1/providers/{id}/keys/{key_id}", delete(handle_delete_key))
        .route("/api/v1/providers/{id}/refresh", post(handle_refresh_provider))
        .route("/api/v1/favorites", post(handle_favorite))
        .route("/api/v1/combos", get(handle_list_combos).post(handle_set_combo))
        .route("/api/v1/combos/{id}", delete(handle_delete_combo))
        .route("/api/v1/usage", get(handle_usage))
        .route("/v1/models", get(handle_v1_models))
        .route("/v1/chat/completions", post(handle_chat_completions))
        .with_state(app)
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
    app.redactor.register(trimmed);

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
            created_at: Utc::now(),
        });
    }

    let summary = refresh_provider_core(app, spec.id, skip_probe).await?;
    Ok(json!({
        "ok": true,
        "provider": spec.id,
        "key_id": key_id,
        "fingerprint": fingerprint,
        "privacy_notice": spec.privacy_notice,
        "trains_on_free_prompts": spec.trains_on_free_prompts,
        "summary": summary,
    }))
}

pub fn remove_key_core(
    app: &AppServerState,
    raw_provider: &str,
    key_id: &str,
) -> Result<bool, String> {
    let spec = find_provider(raw_provider)?;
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
        removed.credential_target
    };
    let _ = app.vault.delete(&target_to_delete)?;
    app.persist_and_sync(None)?;
    Ok(true)
}

pub async fn refresh_provider_core(
    app: &AppServerState,
    raw_provider: &str,
    skip_probe: bool,
) -> Result<crate::catalog::RefreshSummary, String> {
    let spec = find_provider(raw_provider)?;
    let endpoints = app
        .endpoint_overrides
        .get(spec.id)
        .cloned()
        .unwrap_or_default();
    let mut working_state = app.state.read().expect("state lock").clone();
    let summary = refresh_provider_state(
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
    )
    .await?;

    {
        let mut guard = app.state.write().expect("state lock");
        *guard = working_state;
    }
    app.persist_and_sync(None)?;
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
    let clean_name = name.trim();
    if clean_name.is_empty() {
        return Err("El nombre del combo no puede estar vacio.".to_owned());
    }
    let mut models = Vec::new();
    for raw in raw_models {
        let target = ModelTarget::parse(raw)?;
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

    let router = build_router(app_state);
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|e| format!("Error en servidor arccode-router: {e}"))?;
    Ok(())
}
