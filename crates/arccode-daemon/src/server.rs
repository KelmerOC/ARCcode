//! Authenticated `127.0.0.1:0` local HTTP daemon API for ARCcode (`ADR-007`, `ADR-011`).
//!
//! Security boundary:
//! - Binds strictly to `127.0.0.1:0` (ephemeral loopback port).
//! - Rejects any `/api/*` request missing `Authorization: Bearer <session_token>` with `401`.
//! - Stores provider keys exclusively in [`SecretStore`] (`OsKeyringStore` in production) and
//!   never serializes raw keys into API responses, logs, or Herdr session files.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arccode_core::UiEvent;
use arccode_core::agent_loop::{
    AgentStepEvent, AgentStepKind, OrchestratedAgentKind, OrchestratedAgentRecord,
};
use arccode_core::cir::{CirMessage, CirSession, ContentBlock, Role, SessionProfile};
use arccode_core::commands::{ExecutionMode, UiExperienceMode, WorkMode};
use arccode_core::guard::ModelCapabilities;
use arccode_core::model_discovery::{
    ALL_TIER1_PROVIDERS, CatalogSource, DEFAULT_OLLAMA_BASE_URL, DiscoveredModel, ModelModality,
    ModelPricingTier, ModelProbeStatus, PROVIDER_OLLAMA, PROVIDER_OPENROUTER,
    ProviderCatalogSnapshot, key_fingerprint, normalize_discovered_models,
};
use arccode_core::router::{CandidateKey, ComboCandidate, ComboConfig, ComboRouter};
use arccode_core::sandbox::{CliAdapterInfo, DiffHunk, DiffNumstatEntry, UndoRedoStack};
use arccode_runtime::approval::{ApprovalCoordinator, ApprovalDecision};
use arccode_runtime::cli_adapters::discover_all_cli_adapters;
use arccode_runtime::discovery::{
    ModelDiscoveryFetcher, PROBE_TIMEOUT_SECS, ReqwestDiscoveryFetcher, commit_discovered_catalog,
    load_initial_provider_snapshot, lookup_fresh_or_stale_cache,
    provider_requires_key_for_discovery,
};
use arccode_runtime::executor::{DegradedModelRecord, PaidModelRecord};
use arccode_runtime::herdr_bridge::{
    HerdrBridge, HerdrBridgeConfig, SpawnAgentRequest, SupervisedAgentHandle,
};
use arccode_runtime::mediator::ResourceMediator;
use arccode_runtime::native_agent::{NativeAgentContext, run_native_agent_turn};
use arccode_runtime::platform;
use arccode_runtime::providers::{LlmTransport, ReqwestLlmTransport};
use arccode_runtime::proxy_axum::LocalProxyServer;
use arccode_runtime::secret_redactor::SecretRedactor;
use arccode_runtime::tokens::TokenEstimator;
use arccode_storage::AppPaths;
use arccode_storage::db::StorageDb;
use arccode_storage::model_cache::{
    DEFAULT_CACHE_TTL_MS, clear_key_verifications_for_provider, clear_paid_overrides_for_provider,
    load_key_verifications_map, load_provider_catalog, save_model_probe_outcome,
};
use arccode_storage::secrets::{OsKeyringStore, SecretStore};
use arccode_storage::shadow_git::ShadowGitRepo;
use axum::Json;
use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use serde::{Deserialize, Serialize};
use tokio::sync::{RwLock, mpsc, oneshot, watch};
use tokio::task::JoinSet;

/// Startup configuration for [`DaemonServer`].
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub project_dir: PathBuf,
    pub paths: AppPaths,
    pub session_id: String,
    pub session_token: String,
    pub hc_binary: Option<PathBuf>,
    pub hc_session: Option<String>,
    pub ollama_base_url: String,
}

impl DaemonConfig {
    /// Builds production daemon config resolving OS paths and local `hc.exe` if present.
    pub fn for_production(
        project_dir: PathBuf,
        paths: AppPaths,
        session_id: String,
        session_token: String,
    ) -> Self {
        let herdr_cfg = HerdrBridgeConfig::discover(Some(&project_dir), &session_id);
        Self {
            project_dir,
            paths,
            session_id,
            session_token,
            hc_binary: herdr_cfg.map(|c| c.hc_binary),
            hc_session: None,
            ollama_base_url: String::from(DEFAULT_OLLAMA_BASE_URL),
        }
    }
}

/// Sanitized provider summary sent to the UI (contains ZERO API keys).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderSummaryDto {
    pub provider_id: String,
    pub display_name: String,
    pub has_key: bool,
    pub source: CatalogSource,
    pub stale: bool,
    pub last_error: Option<String>,
    pub verified_free_count: usize,
    pub degraded_count: usize,
    pub paid_count: usize,
    pub models: Vec<DiscoveredModel>,
    pub verification: VerificationProgressDto,
}

/// Live 20-second model verification status per provider.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VerificationProgressDto {
    pub in_progress: bool,
    pub checked: usize,
    pub total: usize,
    pub verified_free: usize,
    pub marked_paid: usize,
}

/// Safe Mode approval card shown inline in the AGY chat panel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingApprovalDto {
    pub request_id: String,
    pub thread_id: String,
    pub command_preview: String,
    pub is_write_action: bool,
}

/// Conversation thread summary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadSummaryDto {
    pub id: String,
    pub title: String,
    pub work_mode: WorkMode,
}

/// Chat message view model rendered in `arccode-chat`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessageDto {
    pub role: String,
    pub text: String,
    pub reasoning: Option<String>,
    pub tool_summary: Option<String>,
}

/// Supervised multi-agent item rendered in `arccode-inspector`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupervisedAgentDto {
    pub record: OrchestratedAgentRecord,
    pub screen_tail: String,
}

/// Complete sanitized state snapshot returned by `GET /api/state`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStateSnapshot {
    pub session_id: String,
    pub project_dir: String,
    pub project_name: String,
    pub git_branch: String,
    pub active_thread_id: String,
    pub experience_mode: UiExperienceMode,
    pub work_mode: WorkMode,
    pub execution_mode: ExecutionMode,
    pub active_provider: String,
    pub active_model: Option<String>,
    pub busy: bool,
    pub emergency_stopped: bool,
    pub context_tokens_est: usize,
    pub context_tokens_max: usize,
    pub streaming_text: String,
    pub streaming_reasoning: String,
    pub notice: Option<String>,
    pub providers: Vec<ProviderSummaryDto>,
    pub threads: Vec<ThreadSummaryDto>,
    pub messages: Vec<ChatMessageDto>,
    pub steps: Vec<AgentStepEvent>,
    pub pending_approvals: Vec<PendingApprovalDto>,
    pub diffs: Vec<DiffNumstatEntry>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub agents: Vec<SupervisedAgentDto>,
    pub installed_clis: Vec<CliAdapterInfo>,
    pub herdr_core_available: bool,
    pub telemetry_enabled: bool,
    pub redactor_active: bool,
}

struct MutableDaemonState {
    project_dir: PathBuf,
    git_branch: String,
    active_thread_id: String,
    threads: Vec<ThreadSummaryDto>,
    sessions: HashMap<String, CirSession>,
    experience_mode: UiExperienceMode,
    work_mode: WorkMode,
    execution_mode: ExecutionMode,
    active_provider: String,
    active_model: Option<String>,
    busy: bool,
    emergency_stopped: bool,
    streaming_text: String,
    streaming_reasoning: String,
    notice: Option<String>,
    steps: Vec<AgentStepEvent>,
    pending_approvals: HashMap<String, PendingApprovalDto>,
    undo_stacks: HashMap<String, UndoRedoStack>,
    diffs: Vec<DiffNumstatEntry>,
    agents: Vec<ManagedAgent>,
    screen_cache: HashMap<String, String>,
    active_cancel_tx: Option<watch::Sender<bool>>,
    proxy_server: Option<LocalProxyServer>,
}

struct ManagedAgent {
    handle: SupervisedAgentHandle,
}

/// Shared daemon state handling HTTP API, native agent execution, 20 s probes, and Herdr orchestration.
pub struct DaemonState {
    pub config: DaemonConfig,
    pub db: Arc<StdMutex<StorageDb>>,
    pub secrets: Arc<dyn SecretStore>,
    pub redactor: SecretRedactor,
    pub fetcher: Arc<dyn ModelDiscoveryFetcher>,
    pub transport: Arc<dyn LlmTransport>,
    pub approvals: Arc<StdMutex<ApprovalCoordinator>>,
    pub mediator: Arc<ResourceMediator>,
    pub herdr: Option<HerdrBridge>,
    snapshots: RwLock<HashMap<String, ProviderCatalogSnapshot>>,
    verifications: StdMutex<HashMap<String, VerificationProgressDto>>,
    router: tokio::sync::Mutex<ComboRouter>,
    inner: StdMutex<MutableDaemonState>,
}

/// Running handle for [`DaemonServer`] bound strictly to `127.0.0.1:0`.
pub struct DaemonServer {
    pub addr: SocketAddr,
    pub base_url: String,
    pub state: Arc<DaemonState>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl DaemonServer {
    /// Starts the local authenticated daemon with production keyring, SQLite WAL, and Reqwest clients.
    pub async fn start_production(config: DaemonConfig) -> Result<Self, String> {
        let db = StorageDb::open_external(&config.paths).map_err(|e| e.to_string())?;
        let secrets: Arc<dyn SecretStore> = Arc::new(OsKeyringStore);
        let fetcher: Arc<dyn ModelDiscoveryFetcher> = Arc::new(ReqwestDiscoveryFetcher::new());
        let transport: Arc<dyn LlmTransport> = Arc::new(ReqwestLlmTransport::new());
        Self::start_with_deps(config, db, secrets, fetcher, transport).await
    }

    /// Starts the daemon with injectable dependencies (used both in production and isolated unit tests).
    pub async fn start_with_deps(
        config: DaemonConfig,
        db: StorageDb,
        secrets: Arc<dyn SecretStore>,
        fetcher: Arc<dyn ModelDiscoveryFetcher>,
        transport: Arc<dyn LlmTransport>,
    ) -> Result<Self, String> {
        let db_arc = Arc::new(StdMutex::new(db));
        let redactor = SecretRedactor::new();

        // Register all stored provider keys into the SecretRedactor immediately at boot.
        for pid in ALL_TIER1_PROVIDERS {
            if let Ok(Some(k)) = secrets.get_secret(&format!("provider.{pid}")) {
                redactor.register_secret(&k);
            }
        }
        redactor.register_secret(&config.session_token);

        let now_ms = unix_now_ms_i64();
        let mut initial_snaps = HashMap::new();
        {
            let db_guard = db_arc.lock().expect("db lock poisoned");
            for pid in ALL_TIER1_PROVIDERS {
                let api_key = secrets
                    .get_secret(&format!("provider.{pid}"))
                    .ok()
                    .flatten();
                let snap = load_initial_provider_snapshot(
                    &db_guard,
                    pid,
                    api_key.as_deref(),
                    now_ms,
                    DEFAULT_CACHE_TTL_MS,
                );
                initial_snaps.insert(pid.to_string(), snap);
            }
        }

        // Load or create default conversation thread.
        let mut threads = Vec::new();
        let mut sessions = HashMap::new();
        {
            let db_guard = db_arc.lock().expect("db lock poisoned");
            if let Ok(rows) = db_guard.list_threads() {
                for (id, title, wm) in rows {
                    let work_mode = if wm == "plan" {
                        WorkMode::Plan
                    } else {
                        WorkMode::Build
                    };
                    threads.push(ThreadSummaryDto {
                        id: id.clone(),
                        title,
                        work_mode,
                    });
                }
            }
            if threads.is_empty() {
                let project_key = config.project_dir.to_string_lossy().to_string();
                let _ = db_guard.upsert_thread(
                    "default",
                    &project_key,
                    "Conversación principal",
                    "build",
                    now_ms,
                );
                threads.push(ThreadSummaryDto {
                    id: String::from("default"),
                    title: String::from("Conversación principal"),
                    work_mode: WorkMode::Build,
                });
            }
            for t in &threads {
                let mut sess = CirSession::new(&t.id, default_profile(t.work_mode));
                if let Ok(msgs) = db_guard.load_cir_messages(&t.id) {
                    sess.messages = msgs;
                }
                sessions.insert(t.id.clone(), sess);
            }
        }

        let active_thread_id = threads
            .first()
            .map(|t| t.id.clone())
            .unwrap_or_else(|| String::from("default"));

        let herdr = config.hc_binary.as_ref().map(|bin| {
            HerdrBridge::new(HerdrBridgeConfig {
                hc_binary: bin.clone(),
                hc_session: config.hc_session.clone(),
                arccode_session_id: config.session_id.clone(),
            })
        });

        let git_branch = detect_git_branch(&config.project_dir);
        let diffs = compute_diffs_for(&config.project_dir, &config.paths);
        let mediator = Arc::new(ResourceMediator::new(
            config.paths.clone(),
            Arc::clone(&db_arc),
            4,
        ));

        let active_provider = pick_default_provider(&initial_snaps, secrets.as_ref());
        let active_model = pick_default_model_for(&initial_snaps, &active_provider);

        let state = Arc::new(DaemonState {
            config: config.clone(),
            db: db_arc,
            secrets,
            redactor,
            fetcher,
            transport,
            approvals: Arc::new(StdMutex::new(ApprovalCoordinator::new())),
            mediator,
            herdr,
            snapshots: RwLock::new(initial_snaps),
            verifications: StdMutex::new(HashMap::new()),
            router: tokio::sync::Mutex::new(ComboRouter::new()),
            inner: StdMutex::new(MutableDaemonState {
                project_dir: config.project_dir.clone(),
                git_branch,
                active_thread_id,
                threads,
                sessions,
                experience_mode: UiExperienceMode::Simplified,
                work_mode: WorkMode::Build,
                execution_mode: ExecutionMode::Safe,
                active_provider,
                active_model,
                busy: false,
                emergency_stopped: false,
                streaming_text: String::new(),
                streaming_reasoning: String::new(),
                notice: None,
                steps: Vec::new(),
                pending_approvals: HashMap::new(),
                undo_stacks: HashMap::new(),
                diffs,
                agents: Vec::new(),
                screen_cache: HashMap::new(),
                active_cancel_tx: None,
                proxy_server: None,
            }),
        });

        let api_routes = axum::Router::new()
            .route("/state", get(handle_get_state))
            .route("/project", post(handle_set_project))
            .route("/threads", post(handle_create_thread))
            .route("/threads/{id}/select", post(handle_select_thread))
            .route("/preferences", post(handle_set_preferences))
            .route("/providers/{id}/key", post(handle_save_provider_key))
            .route("/providers/{id}/key", delete(handle_delete_provider_key))
            .route("/providers/{id}/refresh", post(handle_refresh_provider))
            .route("/providers/{id}/verify", post(handle_verify_provider))
            .route("/chat/send", post(handle_chat_send))
            .route("/approvals/{id}", post(handle_resolve_approval))
            .route("/undo", post(handle_undo))
            .route("/redo", post(handle_redo))
            .route("/diffs", get(handle_get_diffs))
            .route("/diffs/hunks", get(handle_get_diff_hunks))
            .route("/agents/spawn", post(handle_spawn_agent))
            .route("/agents/{id}/send", post(handle_agent_send))
            .route("/agents/{id}/pause", post(handle_agent_pause))
            .route("/agents/{id}/cancel", post(handle_agent_cancel))
            .route("/agents/{id}/screen", get(handle_agent_screen))
            .route("/emergency-stop", post(handle_emergency_stop))
            .layer(middleware::from_fn_with_state(
                Arc::clone(&state),
                require_session_token,
            ));

        let app = axum::Router::new()
            .route("/health", get(handle_health))
            .nest("/api", api_routes)
            .with_state(Arc::clone(&state));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("Error abriendo puerto local en 127.0.0.1:0: {e}"))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let base_url = format!("http://127.0.0.1:{}", addr.port());

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = shutdown_rx.await;
                })
                .await;
        });

        Ok(Self {
            addr,
            base_url,
            state,
            shutdown_tx: Some(shutdown_tx),
        })
    }

    /// Gracefully stops the HTTP listener and cleans up session-scoped Herdr terminals.
    pub async fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(ref bridge) = self.state.herdr {
            let _ = bridge.cleanup_session_agents();
        }
        let mut inner = self.state.inner.lock().expect("state lock poisoned");
        if let Some(mut proxy) = inner.proxy_server.take() {
            drop(inner);
            proxy.shutdown();
        }
    }
}

impl Drop for DaemonServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

async fn require_session_token(
    State(state): State<Arc<DaemonState>>,
    headers: HeaderMap,
    request: Request,
    next: Next,
) -> Response {
    let auth = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let provided = auth.strip_prefix("Bearer ").unwrap_or("");
    if provided.is_empty() || provided != state.config.session_token {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": "No autorizado: falta token de sesión válido."
            })),
        )
            .into_response();
    }
    next.run(request).await
}

async fn handle_health() -> impl IntoResponse {
    Json(serde_json::json!({ "status": "ok" }))
}

async fn handle_get_state(State(state): State<Arc<DaemonState>>) -> impl IntoResponse {
    let snap = build_state_snapshot(&state).await;
    Json(snap)
}

#[derive(Debug, Deserialize)]
struct SetProjectReq {
    path: String,
}

async fn handle_set_project(
    State(state): State<Arc<DaemonState>>,
    Json(req): Json<SetProjectReq>,
) -> impl IntoResponse {
    let trimmed = req.path.trim();
    let candidate = PathBuf::from(trimmed);
    if trimmed.is_empty() || !candidate.is_dir() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "La carpeta seleccionada no existe." })),
        )
            .into_response();
    }
    let branch = detect_git_branch(&candidate);
    let diffs = compute_diffs_for(&candidate, &state.config.paths);
    {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        inner.project_dir = candidate;
        inner.git_branch = branch;
        inner.diffs = diffs;
        inner.notice = Some(String::from("Proyecto activo actualizado."));
    }
    Json(build_state_snapshot(&state).await).into_response()
}

#[derive(Debug, Deserialize)]
struct CreateThreadReq {
    title: Option<String>,
}

async fn handle_create_thread(
    State(state): State<Arc<DaemonState>>,
    Json(req): Json<CreateThreadReq>,
) -> impl IntoResponse {
    let id = format!("conv-{:x}", unix_now_ms_u64() & 0xffff_ffff);
    let title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Nueva conversación")
        .to_string();
    let now_ms = unix_now_ms_i64();
    let (project_key, work_mode) = {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        let work_mode = inner.work_mode;
        let sess = CirSession::new(&id, default_profile(work_mode));
        inner.sessions.insert(id.clone(), sess);
        inner.threads.insert(
            0,
            ThreadSummaryDto {
                id: id.clone(),
                title: title.clone(),
                work_mode,
            },
        );
        inner.active_thread_id = id.clone();
        inner.steps.clear();
        inner.streaming_text.clear();
        inner.streaming_reasoning.clear();
        (inner.project_dir.to_string_lossy().to_string(), work_mode)
    };
    {
        let db_guard = state.db.lock().expect("db lock poisoned");
        let wm = if work_mode == WorkMode::Plan {
            "plan"
        } else {
            "build"
        };
        let _ = db_guard.upsert_thread(&id, &project_key, &title, wm, now_ms);
    }
    Json(build_state_snapshot(&state).await).into_response()
}

async fn handle_select_thread(
    State(state): State<Arc<DaemonState>>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        if !inner.sessions.contains_key(&id) {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": "Conversación no encontrada." })),
            )
                .into_response();
        }
        inner.active_thread_id = id;
        inner.steps.clear();
        inner.streaming_text.clear();
        inner.streaming_reasoning.clear();
    }
    Json(build_state_snapshot(&state).await).into_response()
}

#[derive(Debug, Deserialize)]
struct SetPreferencesReq {
    experience_mode: Option<UiExperienceMode>,
    work_mode: Option<WorkMode>,
    execution_mode: Option<ExecutionMode>,
    active_provider: Option<String>,
    active_model: Option<String>,
}

async fn handle_set_preferences(
    State(state): State<Arc<DaemonState>>,
    Json(req): Json<SetPreferencesReq>,
) -> impl IntoResponse {
    let mut create_turbo_checkpoint = None;
    {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        if let Some(exp) = req.experience_mode {
            inner.experience_mode = exp;
        }
        if let Some(wm) = req.work_mode {
            inner.work_mode = wm;
            let tid = inner.active_thread_id.clone();
            if let Some(sess) = inner.sessions.get_mut(&tid) {
                sess.frozen_profile.work_mode = wm;
            }
            if let Some(t) = inner.threads.iter_mut().find(|t| t.id == tid) {
                t.work_mode = wm;
            }
        }
        if let Some(exec) = req.execution_mode {
            if exec == ExecutionMode::Turbo && inner.execution_mode != ExecutionMode::Turbo {
                create_turbo_checkpoint = Some(inner.project_dir.clone());
            }
            inner.execution_mode = exec;
        }
        if let Some(pid) = req.active_provider {
            inner.active_provider = pid;
        }
        if let Some(mid) = req.active_model {
            inner.active_model = (!mid.trim().is_empty()).then_some(mid);
        }
    }

    if let Some(proj) = create_turbo_checkpoint
        && let Ok(repo) = ShadowGitRepo::init_external(&proj, &state.config.paths)
    {
        let _ = repo.create_checkpoint("auto-turbo");
    }

    Json(build_state_snapshot(&state).await).into_response()
}

#[derive(Debug, Deserialize)]
struct SaveKeyReq {
    api_key: String,
}

async fn handle_save_provider_key(
    State(state): State<Arc<DaemonState>>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<SaveKeyReq>,
) -> impl IntoResponse {
    if !ALL_TIER1_PROVIDERS.contains(&id.as_str()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Proveedor no reconocido." })),
        )
            .into_response();
    }
    let trimmed = req.api_key.trim();
    if trimmed.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "La clave no puede estar vacía." })),
        )
            .into_response();
    }

    state.redactor.register_secret(trimmed);
    if let Err(err) = state.secrets.set_secret(&format!("provider.{id}"), trimmed) {
        let msg = state.redactor.redact(&err.to_string());
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": msg })),
        )
            .into_response();
    }

    {
        let fp = key_fingerprint(Some(trimmed));
        let db_guard = state.db.lock().expect("db lock poisoned");
        let _ = clear_paid_overrides_for_provider(&db_guard, &id, Some(&fp));
        let _ = clear_key_verifications_for_provider(&db_guard, &id, Some(&fp));
    }

    spawn_refresh_and_verify(Arc::clone(&state), id.clone(), true);
    {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        inner.active_provider = id.clone();
        inner.notice = Some(format!(
            "Clave de {} guardada de forma segura. Verificando modelos gratis (20s)...",
            provider_label(&id)
        ));
    }
    Json(build_state_snapshot(&state).await).into_response()
}

async fn handle_delete_provider_key(
    State(state): State<Arc<DaemonState>>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(err) = state.secrets.delete_secret(&format!("provider.{id}")) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": state.redactor.redact(&err.to_string()) })),
        )
            .into_response();
    }

    let snap = {
        let db_guard = state.db.lock().expect("db lock poisoned");
        load_initial_provider_snapshot(
            &db_guard,
            &id,
            None,
            unix_now_ms_i64(),
            DEFAULT_CACHE_TTL_MS,
        )
    };
    {
        let mut guard = state.snapshots.write().await;
        guard.insert(id.clone(), snap);
    }
    {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        inner.notice = Some(format!(
            "Clave de {} eliminada del llavero del sistema.",
            provider_label(&id)
        ));
    }
    Json(build_state_snapshot(&state).await).into_response()
}

async fn handle_refresh_provider(
    State(state): State<Arc<DaemonState>>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if !ALL_TIER1_PROVIDERS.contains(&id.as_str()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Proveedor no reconocido." })),
        )
            .into_response();
    }
    spawn_refresh_provider(Arc::clone(&state), id, true);
    Json(build_state_snapshot(&state).await).into_response()
}

async fn handle_verify_provider(
    State(state): State<Arc<DaemonState>>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if !ALL_TIER1_PROVIDERS.contains(&id.as_str()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Proveedor no reconocido." })),
        )
            .into_response();
    }
    spawn_refresh_and_verify(Arc::clone(&state), id, true);
    Json(build_state_snapshot(&state).await).into_response()
}

#[derive(Debug, Deserialize)]
struct ChatSendReq {
    prompt: String,
}

async fn handle_chat_send(
    State(state): State<Arc<DaemonState>>,
    Json(req): Json<ChatSendReq>,
) -> impl IntoResponse {
    let prompt = req.prompt.trim().to_string();
    if prompt.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Escribe un mensaje para el agente." })),
        )
            .into_response();
    }

    let snaps_clone = state.snapshots.read().await.clone();
    let (thread_id, work_mode, execution_mode, project_dir, combo) = {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        if inner.busy {
            return (
                StatusCode::CONFLICT,
                Json(serde_json::json!({
                    "error": "El agente ya está ejecutando un turno. Usa Parada de Emergencia o espera."
                })),
            )
                .into_response();
        }
        let combo = build_active_combo(
            &snaps_clone,
            &inner.active_provider,
            inner.active_model.as_deref(),
            state.secrets.as_ref(),
        );
        if combo.candidates.is_empty() {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": "No hay modelos verificados o configurados todavía. Añade una clave API o abre Ollama y pulsa Verificar."
                })),
            )
                .into_response();
        }

        let thread_id = inner.active_thread_id.clone();
        let work_mode = inner.work_mode;
        let execution_mode = inner.execution_mode;
        let project_dir = inner.project_dir.clone();

        inner.busy = true;
        inner.emergency_stopped = false;
        inner.streaming_text.clear();
        inner.streaming_reasoning.clear();
        inner.steps.clear();
        inner.notice = None;

        if let Some(sess) = inner.sessions.get_mut(&thread_id) {
            if let Some(first) = combo.candidates.first() {
                sess.frozen_profile.provider_id = first.key.provider_id.clone();
                sess.frozen_profile.model_id = first.key.model_id.clone();
                sess.frozen_profile.account_id = first.key.account_id.clone();
            }
            let next_id = (sess.messages.len() + 1) as u64;
            sess.messages.push(CirMessage {
                id: next_id,
                role: Role::User,
                blocks: vec![ContentBlock::Text {
                    text: prompt.clone(),
                }],
                estimated_tokens: prompt.len() / 4 + 1,
                pinned: false,
            });
        }
        (thread_id, work_mode, execution_mode, project_dir, combo)
    };

    let (cancel_tx, cancel_rx) = watch::channel(false);
    {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        inner.active_cancel_tx = Some(cancel_tx);
    }

    spawn_native_turn(
        Arc::clone(&state),
        thread_id,
        work_mode,
        execution_mode,
        project_dir,
        combo,
        cancel_rx,
    );

    Json(build_state_snapshot(&state).await).into_response()
}

#[derive(Debug, Deserialize)]
struct ResolveApprovalReq {
    approved: bool,
    reason: Option<String>,
}

async fn handle_resolve_approval(
    State(state): State<Arc<DaemonState>>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ResolveApprovalReq>,
) -> impl IntoResponse {
    let now_ms = unix_now_ms_u64();
    let res = {
        let mut guard = state.approvals.lock().expect("approval lock poisoned");
        guard.decide(
            &id,
            ApprovalDecision {
                approved: req.approved,
                reason: req.reason,
            },
            now_ms,
        )
    };
    if let Err(err) = res {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": format!("{err:?}") })),
        )
            .into_response();
    }
    {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        inner.pending_approvals.remove(&id);
    }
    Json(build_state_snapshot(&state).await).into_response()
}

async fn handle_undo(State(state): State<Arc<DaemonState>>) -> impl IntoResponse {
    let (thread_id, project_dir, entry_opt) = {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        let tid = inner.active_thread_id.clone();
        let proj = inner.project_dir.clone();
        let entry = inner
            .undo_stacks
            .get_mut(&tid)
            .and_then(UndoRedoStack::undo);
        (tid, proj, entry)
    };
    let Some(entry) = entry_opt else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "No hay cambios previos para deshacer." })),
        )
            .into_response();
    };
    if let Ok(repo) = ShadowGitRepo::init_external(&project_dir, &state.config.paths)
        && let Err(err) = repo.restore_checkpoint(&entry.commit_oid)
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": state.redactor.redact(&err.to_string()) })),
        )
            .into_response();
    }
    let diffs = compute_diffs_for(&project_dir, &state.config.paths);
    {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        if let Ok(msgs) = serde_json::from_str::<Vec<CirMessage>>(&entry.cir_snapshot_json)
            && let Some(sess) = inner.sessions.get_mut(&thread_id)
        {
            sess.messages = msgs;
        }
        inner.diffs = diffs;
        inner.notice = Some(format!(
            "Cambios revertidos al punto seguro `{}`.",
            entry.label
        ));
    }
    Json(build_state_snapshot(&state).await).into_response()
}

async fn handle_redo(State(state): State<Arc<DaemonState>>) -> impl IntoResponse {
    let (thread_id, project_dir, entry_opt) = {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        let tid = inner.active_thread_id.clone();
        let proj = inner.project_dir.clone();
        let entry = inner
            .undo_stacks
            .get_mut(&tid)
            .and_then(UndoRedoStack::redo);
        (tid, proj, entry)
    };
    let Some(entry) = entry_opt else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "No hay pasos para rehacer." })),
        )
            .into_response();
    };
    if let Ok(repo) = ShadowGitRepo::init_external(&project_dir, &state.config.paths)
        && let Err(err) = repo.restore_checkpoint(&entry.commit_oid)
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": state.redactor.redact(&err.to_string()) })),
        )
            .into_response();
    }
    let diffs = compute_diffs_for(&project_dir, &state.config.paths);
    {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        if let Ok(msgs) = serde_json::from_str::<Vec<CirMessage>>(&entry.cir_snapshot_json)
            && let Some(sess) = inner.sessions.get_mut(&thread_id)
        {
            sess.messages = msgs;
        }
        inner.diffs = diffs;
        inner.notice = Some(format!("Reaplicado punto `{}`.", entry.label));
    }
    Json(build_state_snapshot(&state).await).into_response()
}

async fn handle_get_diffs(State(state): State<Arc<DaemonState>>) -> impl IntoResponse {
    let proj = {
        let inner = state.inner.lock().expect("state lock poisoned");
        inner.project_dir.clone()
    };
    let diffs = compute_diffs_for(&proj, &state.config.paths);
    {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        inner.diffs = diffs.clone();
    }
    Json(diffs)
}

#[derive(Debug, Deserialize)]
struct DiffHunkQuery {
    path: String,
}

async fn handle_get_diff_hunks(
    State(state): State<Arc<DaemonState>>,
    Query(q): Query<DiffHunkQuery>,
) -> impl IntoResponse {
    let proj = {
        let inner = state.inner.lock().expect("state lock poisoned");
        inner.project_dir.clone()
    };
    let hunks: Vec<DiffHunk> = ShadowGitRepo::init_external(&proj, &state.config.paths)
        .and_then(|repo| repo.hunks_for_file(&q.path))
        .unwrap_or_default();
    Json(hunks)
}

#[derive(Debug, Deserialize)]
struct SpawnAgentReq {
    kind: OrchestratedAgentKind,
    name: Option<String>,
    prompt: Option<String>,
    #[serde(default)]
    isolate_worktree: bool,
    #[serde(default)]
    use_arccode_proxy: bool,
}

async fn handle_spawn_agent(
    State(state): State<Arc<DaemonState>>,
    Json(req): Json<SpawnAgentReq>,
) -> impl IntoResponse {
    let Some(ref bridge) = state.herdr else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({
                "error": "herdr-core no está disponible en esta sesión."
            })),
        )
            .into_response();
    };

    let (project_dir, mut proxy_creds) = {
        let inner = state.inner.lock().expect("state lock poisoned");
        let creds = inner
            .proxy_server
            .as_ref()
            .map(|p| (p.base_url.clone(), p.session_token.clone()));
        (inner.project_dir.clone(), creds)
    };

    if req.use_arccode_proxy && proxy_creds.is_none() {
        let snaps = state.snapshots.read().await.clone();
        let combo = {
            let inner = state.inner.lock().expect("state lock poisoned");
            build_active_combo(
                &snaps,
                &inner.active_provider,
                inner.active_model.as_deref(),
                state.secrets.as_ref(),
            )
        };
        let combo_lock = Arc::new(std::sync::RwLock::new(combo));
        let (_tx, rx) = watch::channel(false);
        match LocalProxyServer::start(
            Arc::clone(&state.transport),
            Arc::clone(&state.secrets),
            combo_lock,
            state.redactor.clone(),
            rx,
        )
        .await
        {
            Ok(srv) => {
                proxy_creds = Some((srv.base_url.clone(), srv.session_token.clone()));
                let mut inner = state.inner.lock().expect("state lock poisoned");
                inner.proxy_server = Some(srv);
            }
            Err(err) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "error": state.redactor.redact(&err) })),
                )
                    .into_response();
            }
        }
    }

    let suffix = unix_now_ms_u64() % 10_000;
    let agent_id = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("ag-{}-{suffix}", req.kind.cli_id().unwrap_or("native")));

    let spawn_req = SpawnAgentRequest {
        agent_id,
        kind: req.kind,
        project_dir,
        initial_prompt: req.prompt,
        isolate_worktree: req.isolate_worktree,
        use_arccode_proxy: req.use_arccode_proxy,
        proxy_base_url: proxy_creds.as_ref().map(|p| p.0.clone()),
        proxy_session_token: proxy_creds.map(|p| p.1),
    };

    match bridge.spawn_agent(&spawn_req, &state.mediator).await {
        Ok(handle) => {
            {
                let mut inner = state.inner.lock().expect("state lock poisoned");
                inner.notice = Some(format!(
                    "Agente `{}` iniciado en terminal segura.",
                    handle.record.display_name
                ));
                inner.agents.push(ManagedAgent { handle });
            }
            Json(build_state_snapshot(&state).await).into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": state.redactor.redact(&err) })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct AgentSendReq {
    text: String,
}

async fn handle_agent_send(
    State(state): State<Arc<DaemonState>>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<AgentSendReq>,
) -> impl IntoResponse {
    let Some(ref bridge) = state.herdr else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": "herdr-core no disponible." })),
        )
            .into_response();
    };
    let tid = {
        let inner = state.inner.lock().expect("state lock poisoned");
        inner
            .agents
            .iter()
            .find(|a| a.handle.record.agent_id == id)
            .and_then(|a| a.handle.record.terminal_id.clone())
    };
    let Some(tid) = tid else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Agente no encontrado." })),
        )
            .into_response();
    };
    if let Err(err) = bridge.send_prompt_verified(&tid, &req.text) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": state.redactor.redact(&err) })),
        )
            .into_response();
    }
    Json(build_state_snapshot(&state).await).into_response()
}

async fn handle_agent_pause(
    State(state): State<Arc<DaemonState>>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    let Some(ref bridge) = state.herdr else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": "herdr-core no disponible." })),
        )
            .into_response();
    };
    let tid = {
        let inner = state.inner.lock().expect("state lock poisoned");
        inner
            .agents
            .iter()
            .find(|a| a.handle.record.agent_id == id)
            .and_then(|a| a.handle.record.terminal_id.clone())
    };
    if let Some(tid) = tid {
        let _ = bridge.pause_agent(&tid);
    }
    Json(build_state_snapshot(&state).await).into_response()
}

async fn handle_agent_cancel(
    State(state): State<Arc<DaemonState>>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    let Some(ref bridge) = state.herdr else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": "herdr-core no disponible." })),
        )
            .into_response();
    };
    let removed = {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        let proj = inner.project_dir.clone();
        let pos = inner
            .agents
            .iter()
            .position(|a| a.handle.record.agent_id == id);
        pos.map(|idx| (proj, inner.agents.remove(idx)))
    };
    if let Some((proj, agent)) = removed
        && let Some(tid) = agent.handle.record.terminal_id.as_deref()
    {
        let _ = bridge
            .cancel_agent(tid, &proj, agent.handle.workspace.as_ref(), &state.mediator)
            .await;
    }
    Json(build_state_snapshot(&state).await).into_response()
}

async fn handle_agent_screen(
    State(state): State<Arc<DaemonState>>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    let Some(ref bridge) = state.herdr else {
        return Json(serde_json::json!({ "screen": "" })).into_response();
    };
    let tid = {
        let inner = state.inner.lock().expect("state lock poisoned");
        inner
            .agents
            .iter()
            .find(|a| a.handle.record.agent_id == id)
            .and_then(|a| a.handle.record.terminal_id.clone())
    };
    let scr = tid
        .as_deref()
        .and_then(|t| bridge.read_screen(t, 45).ok())
        .map(|s| state.redactor.redact(&s))
        .unwrap_or_default();
    if !scr.is_empty() {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        inner.screen_cache.insert(id, scr.clone());
    }
    Json(serde_json::json!({ "screen": scr })).into_response()
}

async fn handle_emergency_stop(State(state): State<Arc<DaemonState>>) -> impl IntoResponse {
    let cancelled_approvals = {
        let mut guard = state.approvals.lock().expect("approval lock poisoned");
        guard.cancel_all()
    };
    let mut cancelled_agents = 0usize;
    if let Some(ref bridge) = state.herdr {
        cancelled_agents = bridge.cleanup_session_agents().unwrap_or(0);
    }
    let _ = state.mediator.ports.release_all();
    {
        let mut inner = state.inner.lock().expect("state lock poisoned");
        if let Some(tx) = inner.active_cancel_tx.take() {
            let _ = tx.send(true);
        }
        inner.busy = false;
        inner.emergency_stopped = true;
        inner.pending_approvals.clear();
        inner.agents.clear();
        inner.notice = Some(format!(
            "Parada de emergencia activada ({cancelled_approvals} aprobaciones y {cancelled_agents} agentes detenidos)."
        ));
    }
    Json(build_state_snapshot(&state).await).into_response()
}

fn spawn_refresh_provider(state: Arc<DaemonState>, provider_id: String, force_refresh: bool) {
    tokio::spawn(async move {
        let api_key = state
            .secrets
            .get_secret(&format!("provider.{provider_id}"))
            .ok()
            .flatten();
        if let Some(ref k) = api_key {
            state.redactor.register_secret(k);
        }
        let base_url =
            (provider_id == PROVIDER_OLLAMA).then(|| state.config.ollama_base_url.clone());
        let now_ms = unix_now_ms_i64();

        let cache_lookup = {
            let db_guard = state.db.lock().expect("db lock poisoned");
            lookup_fresh_or_stale_cache(
                &db_guard,
                &provider_id,
                api_key.as_deref(),
                now_ms,
                DEFAULT_CACHE_TTL_MS,
                force_refresh,
            )
        };
        let mut snap = match cache_lookup {
            Ok(fresh) => fresh,
            Err(stale_fallback) => {
                let fetch_res = state
                    .fetcher
                    .fetch_models(&provider_id, api_key.as_deref(), base_url.as_deref())
                    .await;
                let db_guard = state.db.lock().expect("db lock poisoned");
                commit_discovered_catalog(
                    &db_guard,
                    &provider_id,
                    api_key.as_deref(),
                    now_ms,
                    DEFAULT_CACHE_TTL_MS,
                    fetch_res,
                    stale_fallback,
                )
            }
        };
        if let Some(ref err) = snap.last_error {
            snap.last_error = Some(state.redactor.redact(err));
        }
        {
            let mut guard = state.snapshots.write().await;
            guard.insert(provider_id, snap);
        }
    });
}

fn spawn_refresh_and_verify(state: Arc<DaemonState>, provider_id: String, force_reprobe: bool) {
    const PROBE_CONCURRENCY: usize = 3;
    tokio::spawn(async move {
        let api_key = state
            .secrets
            .get_secret(&format!("provider.{provider_id}"))
            .ok()
            .flatten()
            .filter(|k| !k.trim().is_empty());
        if let Some(ref k) = api_key {
            state.redactor.register_secret(k);
        }
        if provider_requires_key_for_discovery(&provider_id) && api_key.is_none() {
            return;
        }

        let base_url =
            (provider_id == PROVIDER_OLLAMA).then(|| state.config.ollama_base_url.clone());
        let now_ms = unix_now_ms_i64();
        let fetch_res = state
            .fetcher
            .fetch_models(&provider_id, api_key.as_deref(), base_url.as_deref())
            .await;
        let snap = {
            let db_guard = state.db.lock().expect("db lock poisoned");
            commit_discovered_catalog(
                &db_guard,
                &provider_id,
                api_key.as_deref(),
                now_ms,
                DEFAULT_CACHE_TTL_MS,
                fetch_res,
                None,
            )
        };
        {
            let mut guard = state.snapshots.write().await;
            guard.insert(provider_id.clone(), snap.clone());
        }

        let fp = key_fingerprint(api_key.as_deref());
        let existing_verifs = if force_reprobe {
            HashMap::new()
        } else {
            let db_guard = state.db.lock().expect("db lock poisoned");
            load_key_verifications_map(&db_guard, &provider_id, &fp).unwrap_or_default()
        };

        let mut queue: VecDeque<String> = snap
            .models
            .iter()
            .filter(|m| {
                m.modality == ModelModality::ChatCode
                    && !m.is_auto_alias
                    && !m.is_legacy_or_snapshot
                    && m.pricing != ModelPricingTier::PaidOnly
                    && (force_reprobe || !existing_verifs.contains_key(&m.model_id))
            })
            .map(|m| m.model_id.clone())
            .collect();

        let total = queue.len();
        let mut checked = 0usize;
        let mut verified_free = 0usize;
        let mut marked_paid = 0usize;

        {
            let mut pguard = state.verifications.lock().expect("verif lock poisoned");
            pguard.insert(
                provider_id.clone(),
                VerificationProgressDto {
                    in_progress: total > 0,
                    checked: 0,
                    total,
                    verified_free: 0,
                    marked_paid: 0,
                },
            );
        }

        let mut join_set: JoinSet<(String, ModelProbeStatus)> = JoinSet::new();
        while join_set.len() < PROBE_CONCURRENCY
            && let Some(model_id) = queue.pop_front()
        {
            let fetcher = Arc::clone(&state.fetcher);
            let pid = provider_id.clone();
            let key_opt = api_key.clone();
            let base_opt = base_url.clone();
            join_set.spawn(async move {
                let status = match tokio::time::timeout(
                    Duration::from_secs(PROBE_TIMEOUT_SECS),
                    fetcher.probe_model_free_tier(
                        &pid,
                        &model_id,
                        key_opt.as_deref(),
                        base_opt.as_deref(),
                    ),
                )
                .await
                {
                    Ok(res) => res,
                    Err(_) => ModelProbeStatus::Degraded {
                        short_tag: String::from("Timeout 20s"),
                        reason: String::from("La sonda excedió 20 segundos sin respuesta."),
                    },
                };
                (model_id, status)
            });
        }

        while let Some(joined) = join_set.join_next().await {
            if let Ok((model_id, mut probe)) = joined {
                let now_ms = unix_now_ms_i64();
                match &mut probe {
                    ModelProbeStatus::VerifiedFree => {
                        let db_guard = state.db.lock().expect("db lock poisoned");
                        let _ = save_model_probe_outcome(
                            &db_guard,
                            &provider_id,
                            &model_id,
                            &fp,
                            &probe,
                            now_ms,
                        );
                        verified_free += 1;
                    }
                    ModelProbeStatus::PaidOnly { reason } => {
                        *reason = state.redactor.redact(reason);
                        {
                            let db_guard = state.db.lock().expect("db lock poisoned");
                            let _ = save_model_probe_outcome(
                                &db_guard,
                                &provider_id,
                                &model_id,
                                &fp,
                                &probe,
                                now_ms,
                            );
                        }
                        marked_paid += 1;
                    }
                    ModelProbeStatus::Degraded { reason, .. } => {
                        *reason = state.redactor.redact(reason);
                        let db_guard = state.db.lock().expect("db lock poisoned");
                        let _ = save_model_probe_outcome(
                            &db_guard,
                            &provider_id,
                            &model_id,
                            &fp,
                            &probe,
                            now_ms,
                        );
                    }
                    ModelProbeStatus::Inconclusive { .. } => {}
                }
                checked += 1;
                {
                    let mut pguard = state.verifications.lock().expect("verif lock poisoned");
                    pguard.insert(
                        provider_id.clone(),
                        VerificationProgressDto {
                            in_progress: true,
                            checked,
                            total,
                            verified_free,
                            marked_paid,
                        },
                    );
                }
            }

            if let Some(next_model) = queue.pop_front() {
                let fetcher = Arc::clone(&state.fetcher);
                let pid = provider_id.clone();
                let key_opt = api_key.clone();
                let base_opt = base_url.clone();
                join_set.spawn(async move {
                    let status = match tokio::time::timeout(
                        Duration::from_secs(PROBE_TIMEOUT_SECS),
                        fetcher.probe_model_free_tier(
                            &pid,
                            &next_model,
                            key_opt.as_deref(),
                            base_opt.as_deref(),
                        ),
                    )
                    .await
                    {
                        Ok(res) => res,
                        Err(_) => ModelProbeStatus::Degraded {
                            short_tag: String::from("Timeout 20s"),
                            reason: String::from("La sonda excedió 20 segundos sin respuesta."),
                        },
                    };
                    (next_model, status)
                });
            }
        }

        let reloaded = {
            let db_guard = state.db.lock().expect("db lock poisoned");
            load_provider_catalog(
                &db_guard,
                &provider_id,
                &fp,
                unix_now_ms_i64(),
                DEFAULT_CACHE_TTL_MS,
            )
            .ok()
            .flatten()
        };
        if let Some(refreshed) = reloaded {
            let mut guard = state.snapshots.write().await;
            guard.insert(provider_id.clone(), refreshed);
        }
        {
            let mut pguard = state.verifications.lock().expect("verif lock poisoned");
            pguard.insert(
                provider_id.clone(),
                VerificationProgressDto {
                    in_progress: false,
                    checked: total,
                    total,
                    verified_free,
                    marked_paid,
                },
            );
        }
        let mut inner = state.inner.lock().expect("state lock poisoned");
        inner.notice = Some(format!(
            "{} verificado: {verified_free} gratis activos, {marked_paid} de pago ocultos.",
            provider_label(&provider_id)
        ));
    });
}

fn spawn_native_turn(
    state: Arc<DaemonState>,
    thread_id: String,
    work_mode: WorkMode,
    execution_mode: ExecutionMode,
    project_dir: PathBuf,
    combo: ComboConfig,
    mut cancel_rx: watch::Receiver<bool>,
) {
    tokio::spawn(async move {
        let (event_tx, mut event_rx) = mpsc::channel::<UiEvent>(128);
        let (step_tx, mut step_rx) = mpsc::unbounded_channel::<AgentStepEvent>();

        let pump_state = Arc::clone(&state);
        let pump_handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    ev = event_rx.recv() => {
                        let Some(ev) = ev else { break; };
                        apply_ui_event(&pump_state, ev);
                    }
                    st = step_rx.recv() => {
                        if let Some(step) = st {
                            let mut inner = pump_state.inner.lock().expect("state lock poisoned");
                            inner.steps.push(step);
                        }
                    }
                }
            }
            while let Ok(step) = step_rx.try_recv() {
                let mut inner = pump_state.inner.lock().expect("state lock poisoned");
                inner.steps.push(step);
            }
        });

        let (mut session, mut undo_stack) = {
            let inner = state.inner.lock().expect("state lock poisoned");
            let sess = inner
                .sessions
                .get(&thread_id)
                .cloned()
                .unwrap_or_else(|| CirSession::new(&thread_id, default_profile(work_mode)));
            let stack = inner
                .undo_stacks
                .get(&thread_id)
                .cloned()
                .unwrap_or_default();
            (sess, stack)
        };
        let mut router_guard = state.router.lock().await;
        let mut estimator = TokenEstimator::new();
        let mut paid_records: Vec<PaidModelRecord> = Vec::new();
        let mut degraded_records: Vec<DegradedModelRecord> = Vec::new();

        let res = run_native_agent_turn(NativeAgentContext {
            paths: &state.config.paths,
            db: &state.db,
            project_dir: &project_dir,
            thread_id: &thread_id,
            work_mode,
            execution_mode,
            max_steps: None,
            transport: &state.transport,
            router: &mut router_guard,
            combo: &combo,
            session: &mut session,
            estimator: &mut estimator,
            secrets: state.secrets.as_ref(),
            ollama_base_url: Some(&state.config.ollama_base_url),
            redactor: &state.redactor,
            approvals: &state.approvals,
            undo_stack: &mut undo_stack,
            paid_records: &mut paid_records,
            degraded_records: &mut degraded_records,
            event_tx: Some(&event_tx),
            step_tx: Some(&step_tx),
            cancel_rx: &mut cancel_rx,
        })
        .await;
        drop(router_guard);

        drop(event_tx);
        drop(step_tx);
        let _ = pump_handle.await;

        let diffs = compute_diffs_for(&project_dir, &state.config.paths);
        let mut inner = state.inner.lock().expect("state lock poisoned");
        inner.busy = false;
        inner.active_cancel_tx = None;
        inner.sessions.insert(thread_id.clone(), session);
        inner.undo_stacks.insert(thread_id.clone(), undo_stack);
        inner.diffs = diffs;
        match res {
            Ok(summary) => {
                let seq = (inner.steps.len() + 1) as u64;
                inner.steps.push(AgentStepEvent {
                    seq,
                    thread_id,
                    step: summary.steps_taken,
                    kind: AgentStepKind::TurnFinished,
                    title: format!(
                        "Completado con {} ({})",
                        summary.model_id, summary.provider_id
                    ),
                    detail: None,
                    timestamp_ms: unix_now_ms_u64(),
                });
                inner.notice = Some(format!(
                    "Turno terminado ({} pasos, {} herramientas).",
                    summary.steps_taken, summary.tool_calls_executed
                ));
            }
            Err(err) => {
                let safe_err = state.redactor.redact(&format!("{err:?}"));
                inner.notice = Some(format!("Turno interrumpido: {safe_err}"));
            }
        }
    });
}

fn apply_ui_event(state: &Arc<DaemonState>, ev: UiEvent) {
    let mut inner = state.inner.lock().expect("state lock poisoned");
    match ev {
        UiEvent::StreamDelta {
            text_delta,
            reasoning_delta,
            ..
        } => {
            if !text_delta.is_empty() {
                inner
                    .streaming_text
                    .push_str(&state.redactor.redact(&text_delta));
            }
            if !reasoning_delta.is_empty() {
                inner
                    .streaming_reasoning
                    .push_str(&state.redactor.redact(&reasoning_delta));
            }
        }
        UiEvent::ApprovalRequested {
            request_id,
            thread_id,
            command_preview,
            is_write_action,
        } => {
            inner.pending_approvals.insert(
                request_id.clone(),
                PendingApprovalDto {
                    request_id,
                    thread_id,
                    command_preview: state.redactor.redact(&command_preview),
                    is_write_action,
                },
            );
        }
        UiEvent::ApprovalResolved { request_id, .. } => {
            inner.pending_approvals.remove(&request_id);
        }
        UiEvent::Notice { message } => {
            inner.notice = Some(state.redactor.redact(&message));
        }
        UiEvent::ErrorOccurred { message, .. } => {
            inner.notice = Some(state.redactor.redact(&message));
        }
        _ => {}
    }
}

async fn build_state_snapshot(state: &Arc<DaemonState>) -> DaemonStateSnapshot {
    let snaps = state.snapshots.read().await.clone();
    let verifs = state
        .verifications
        .lock()
        .expect("verif lock poisoned")
        .clone();

    let providers: Vec<ProviderSummaryDto> = ALL_TIER1_PROVIDERS
        .iter()
        .map(|pid| {
            let has_key = *pid == PROVIDER_OLLAMA
                || state
                    .secrets
                    .get_secret(&format!("provider.{pid}"))
                    .ok()
                    .flatten()
                    .is_some_and(|k| !k.trim().is_empty());
            let snap = snaps.get(*pid);
            let models: Vec<DiscoveredModel> = snap
                .map(|s| {
                    let mut m = s.models.clone();
                    normalize_discovered_models(pid, &mut m);
                    m
                })
                .unwrap_or_default();
            let verified_free_count = models.iter().filter(|m| m.verified_free).count();
            let degraded_count = models
                .iter()
                .filter(|m| m.probe_failure_reason.is_some())
                .count();
            let paid_count = models
                .iter()
                .filter(|m| m.pricing == ModelPricingTier::PaidOnly)
                .count();
            let mut progress = verifs.get(*pid).cloned().unwrap_or_default();
            if !progress.in_progress && progress.total == 0 {
                progress.verified_free = verified_free_count;
                progress.marked_paid = paid_count;
            }
            ProviderSummaryDto {
                provider_id: (*pid).to_string(),
                display_name: provider_label(pid).to_string(),
                has_key,
                source: snap.map_or(CatalogSource::Empty, |s| s.source),
                stale: snap.is_some_and(|s| s.stale),
                last_error: snap
                    .and_then(|s| s.last_error.as_deref())
                    .map(|e| state.redactor.redact(e)),
                verified_free_count,
                degraded_count,
                paid_count,
                models,
                verification: progress,
            }
        })
        .collect();

    let mut inner = state.inner.lock().expect("state lock poisoned");
    // Refresh live agent status against herdr-core if available without blocking excessively.
    let mut agents_dto = Vec::with_capacity(inner.agents.len());
    let agent_snapshots: Vec<(OrchestratedAgentRecord, Option<String>)> = inner
        .agents
        .iter_mut()
        .map(|managed| {
            if let Some(ref bridge) = state.herdr
                && let Some(ref tid) = managed.handle.record.terminal_id
                && let Ok(st) = bridge.poll_agent_state(tid, managed.handle.monitor.as_mut())
            {
                managed.handle.record.state = st;
            }
            (
                managed.handle.record.clone(),
                managed.handle.record.terminal_id.clone(),
            )
        })
        .collect();

    for (rec, _tid) in agent_snapshots {
        let scr = inner
            .screen_cache
            .get(&rec.agent_id)
            .cloned()
            .unwrap_or_default();
        agents_dto.push(SupervisedAgentDto {
            record: rec,
            screen_tail: scr,
        });
    }

    let tid = inner.active_thread_id.clone();
    let messages: Vec<ChatMessageDto> = inner
        .sessions
        .get(&tid)
        .map(|sess| {
            sess.messages
                .iter()
                .filter_map(|m| {
                    let role = match m.role {
                        Role::User => "user",
                        Role::Assistant => "assistant",
                        Role::System | Role::Tool => return None,
                    };
                    let mut text = String::new();
                    let mut reasoning = None;
                    let mut tools = Vec::new();
                    for b in &m.blocks {
                        match b {
                            ContentBlock::Text { text: t } => text.push_str(t),
                            ContentBlock::Reasoning { text: r } => {
                                reasoning = Some(state.redactor.redact(r));
                            }
                            ContentBlock::ToolCall { name, .. } => tools.push(name.clone()),
                            ContentBlock::ToolResult { .. } => {}
                        }
                    }
                    let text = state.redactor.redact(&text);
                    if text.is_empty() && tools.is_empty() && reasoning.is_none() {
                        return None;
                    }
                    Some(ChatMessageDto {
                        role: role.to_string(),
                        text,
                        reasoning,
                        tool_summary: (!tools.is_empty()).then(|| tools.join(", ")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let context_tokens_est = inner
        .sessions
        .get(&tid)
        .map(|s| {
            s.messages
                .iter()
                .map(|m| m.estimated_tokens.max(1))
                .sum::<usize>()
        })
        .unwrap_or(0);
    let can_undo = inner
        .undo_stacks
        .get(&tid)
        .is_some_and(UndoRedoStack::can_undo);
    let can_redo = inner
        .undo_stacks
        .get(&tid)
        .is_some_and(UndoRedoStack::can_redo);

    let project_name = inner
        .project_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Proyecto")
        .to_string();

    let pending_approvals: Vec<PendingApprovalDto> =
        inner.pending_approvals.values().cloned().collect();

    DaemonStateSnapshot {
        session_id: state.config.session_id.clone(),
        project_dir: inner.project_dir.to_string_lossy().to_string(),
        project_name,
        git_branch: inner.git_branch.clone(),
        active_thread_id: inner.active_thread_id.clone(),
        experience_mode: inner.experience_mode,
        work_mode: inner.work_mode,
        execution_mode: inner.execution_mode,
        active_provider: inner.active_provider.clone(),
        active_model: inner.active_model.clone(),
        busy: inner.busy,
        emergency_stopped: inner.emergency_stopped,
        context_tokens_est,
        context_tokens_max: 128_000,
        streaming_text: inner.streaming_text.clone(),
        streaming_reasoning: inner.streaming_reasoning.clone(),
        notice: inner.notice.clone().map(|n| state.redactor.redact(&n)),
        providers,
        threads: inner.threads.clone(),
        messages,
        steps: inner.steps.clone(),
        pending_approvals,
        diffs: inner.diffs.clone(),
        can_undo,
        can_redo,
        agents: agents_dto,
        installed_clis: discover_all_cli_adapters(),
        herdr_core_available: state.herdr.is_some(),
        telemetry_enabled: false,
        redactor_active: true,
    }
}

fn build_active_combo(
    snaps: &HashMap<String, ProviderCatalogSnapshot>,
    active_provider: &str,
    active_model: Option<&str>,
    secrets: &dyn SecretStore,
) -> ComboConfig {
    let mut candidates = Vec::new();

    // 1) Explicit user choice first if its provider has credentials (or is Ollama).
    if let Some(model_id) = active_model
        && provider_usable(active_provider, secrets)
    {
        let caps = snaps
            .get(active_provider)
            .and_then(|s| s.models.iter().find(|m| m.model_id == model_id))
            .map(|m| m.capabilities.clone())
            .unwrap_or_else(default_free_caps);
        candidates.push(ComboCandidate {
            key: CandidateKey {
                provider_id: active_provider.to_string(),
                model_id: model_id.to_string(),
                account_id: account_for(active_provider),
            },
            tier: 0,
            weight: 100,
            capabilities: caps,
        });
    }

    // 2) Auto-failover pool of verified / free models across configured providers.
    for pid in ALL_TIER1_PROVIDERS {
        if !provider_usable(pid, secrets) {
            continue;
        }
        let Some(snap) = snaps.get(pid) else {
            continue;
        };
        for model in &snap.models {
            if model.modality != ModelModality::ChatCode
                || model.pricing == ModelPricingTier::PaidOnly
                || model.probe_failure_reason.is_some()
                || (pid == active_provider && active_model == Some(model.model_id.as_str()))
            {
                continue;
            }
            if !model.verified_free && model.pricing != ModelPricingTier::FreeConfirmed {
                continue;
            }
            candidates.push(ComboCandidate {
                key: CandidateKey {
                    provider_id: pid.to_string(),
                    model_id: model.model_id.clone(),
                    account_id: account_for(pid),
                },
                tier: if model.verified_free { 1 } else { 2 },
                weight: 50,
                capabilities: model.capabilities.clone(),
            });
            if candidates.len() >= 12 {
                break;
            }
        }
    }

    ComboConfig {
        id: String::from("arccode-free-auto"),
        name: String::from("Relevo gratuito automático"),
        candidates,
        ..ComboConfig::default()
    }
}

fn default_free_caps() -> ModelCapabilities {
    ModelCapabilities {
        max_context_tokens: 64_000,
        effective_tpm_cap: None,
        supports_tools: true,
        supports_json_schema: false,
        supports_vision: false,
    }
}

fn account_for(provider_id: &str) -> String {
    if provider_id == PROVIDER_OLLAMA {
        String::from("local")
    } else {
        String::from("default")
    }
}

fn provider_usable(provider_id: &str, secrets: &dyn SecretStore) -> bool {
    if provider_id == PROVIDER_OLLAMA {
        return true;
    }
    secrets
        .get_secret(&format!("provider.{provider_id}"))
        .ok()
        .flatten()
        .is_some_and(|k| !k.trim().is_empty())
}

fn pick_default_provider(
    snaps: &HashMap<String, ProviderCatalogSnapshot>,
    secrets: &dyn SecretStore,
) -> String {
    for pid in ALL_TIER1_PROVIDERS {
        if provider_usable(pid, secrets)
            && snaps
                .get(pid)
                .is_some_and(|s| s.models.iter().any(|m| m.verified_free))
        {
            return pid.to_string();
        }
    }
    for pid in ALL_TIER1_PROVIDERS {
        if provider_usable(pid, secrets) && pid != PROVIDER_OLLAMA {
            return pid.to_string();
        }
    }
    String::from(PROVIDER_OPENROUTER)
}

fn default_profile(work_mode: WorkMode) -> SessionProfile {
    SessionProfile {
        provider_id: String::from(PROVIDER_OPENROUTER),
        model_id: String::new(),
        account_id: String::from("default"),
        work_mode,
        reasoning_effort: None,
    }
}

fn pick_default_model_for(
    snaps: &HashMap<String, ProviderCatalogSnapshot>,
    provider_id: &str,
) -> Option<String> {
    let snap = snaps.get(provider_id)?;
    snap.models
        .iter()
        .find(|m| m.verified_free && m.modality == ModelModality::ChatCode)
        .or_else(|| {
            snap.models.iter().find(|m| {
                m.modality == ModelModality::ChatCode && m.pricing != ModelPricingTier::PaidOnly
            })
        })
        .map(|m| m.model_id.clone())
}

fn provider_label(provider_id: &str) -> &'static str {
    match provider_id {
        "ai_studio" => "Google AI Studio",
        "openrouter" => "OpenRouter",
        "cerebras" => "Cerebras",
        "ollama" => "Ollama Local",
        _ => "Proveedor",
    }
}

fn detect_git_branch(project_dir: &Path) -> String {
    let mut cmd = Command::new("git");
    cmd.args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(project_dir);
    platform::configure_background_command(&mut cmd);
    match cmd.output() {
        Ok(out) if out.status.success() => {
            let b = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if b.is_empty() {
                String::from("sin git")
            } else {
                b
            }
        }
        _ => String::from("sin git"),
    }
}

fn compute_diffs_for(project_dir: &Path, paths: &AppPaths) -> Vec<DiffNumstatEntry> {
    ShadowGitRepo::init_external(project_dir, paths)
        .and_then(|repo| repo.numstat_against_head())
        .unwrap_or_default()
}

fn unix_now_ms_i64() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn unix_now_ms_u64() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
