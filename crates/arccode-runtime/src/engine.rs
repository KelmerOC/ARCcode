//! Single-process `tokio::sync::mpsc` runtime engine (`ADR-005`) with live
//! dynamic model discovery, SQLite cache fallback, and `PaidOnly` self-healing (`ADR-012`).

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arccode_core::cir::{CirSession, ContentBlock, Role, SessionProfile};
use arccode_core::commands::{ExecutionMode, WorkMode};
use arccode_core::guard::{ModelCapabilities, TurnRequirements};
use arccode_core::model_discovery::{
    ALL_TIER1_PROVIDERS, ComboSubstitutionWarning, DEFAULT_OLLAMA_BASE_URL, ModelModality,
    ModelPricingTier, ModelProbeStatus, PROVIDER_AI_STUDIO, PROVIDER_CEREBRAS, PROVIDER_OLLAMA,
    PROVIDER_OPENROUTER, ProviderCatalogSnapshot, apply_combo_substitutions, check_combo_health,
    key_fingerprint, missing_key_message, normalize_discovered_models, ollama_not_detected_message,
};
use arccode_core::router::{CandidateKey, ComboConfig, ComboRouter};
use arccode_core::sandbox::{SandboxPolicy, TurboGuardrails, UndoRedoEntry, UndoRedoStack};
use arccode_core::{CommandInvocation, UiEvent};
use arccode_storage::AppPaths;
use arccode_storage::checkpoints::{CheckpointRecord, save_checkpoint};
use arccode_storage::db::StorageDb;
use arccode_storage::drafts::save_draft;
use arccode_storage::model_cache::{
    DEFAULT_CACHE_TTL_MS, KeyVerificationEntry, clear_key_verifications_for_provider,
    clear_paid_overrides_for_provider, clear_provider_cache, load_key_verifications_map,
    load_paid_overrides_map, load_provider_catalog, mark_model_paid_only, save_model_probe_outcome,
};
use arccode_storage::secrets::{OsKeyringStore, SecretStore};
use arccode_storage::shadow_git::{ShadowGitRepo, compute_hunks_with_gix, revert_agent_paths};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

use crate::approval::{ApprovalCoordinator, ApprovalDecision};
use crate::catalog::{
    CatalogDocument, build_single_model_combo, load_catalog, sync_catalog_with_snapshots,
};
use crate::cli_adapters::{discover_pilot_adapters, find_binary_in_path, policy_for_pilot_cli};
use crate::discovery::{
    ModelDiscoveryFetcher, PROBE_TIMEOUT_SECS, ReqwestDiscoveryFetcher, commit_discovered_catalog,
    load_initial_provider_snapshot, lookup_fresh_or_stale_cache,
};
use crate::executor::{DegradedModelRecord, ExecutionContext, PaidModelRecord, execute_combo_turn};
use crate::mediator::ResourceMediator;
use crate::providers::{LlmTransport, ReqwestLlmTransport};
use crate::proxy_axum::LocalProxyServer;
use crate::pty::{PtySession, default_interactive_shell};
use crate::secret_redactor::{RedactedFileLogger, SecretRedactor};
use crate::tokens::TokenEstimator;

/// Core runtime state driving MVP chat turns, Phase 2a PTY/sandbox/mediator, discovery, and approvals.
pub struct RuntimeEngine {
    paths: AppPaths,
    db: Arc<StdMutex<StorageDb>>,
    catalog: CatalogDocument,
    router: ComboRouter,
    sessions: HashMap<String, CirSession>,
    estimator: TokenEstimator,
    redactor: SecretRedactor,
    logger: Option<RedactedFileLogger>,
    secrets: Arc<dyn SecretStore>,
    transport: Arc<dyn LlmTransport>,
    fetcher: Arc<dyn ModelDiscoveryFetcher>,
    provider_snapshots: HashMap<String, ProviderCatalogSnapshot>,
    ollama_base_url: String,
    cache_ttl_ms: i64,
    probe_delay_ms: u64,
    approvals: ApprovalCoordinator,
    cancel_tx: watch::Sender<bool>,
    execution_mode: ExecutionMode,
    mediator: ResourceMediator,
    active_ptys: HashMap<String, PtySession>,
    undo_stacks: HashMap<String, UndoRedoStack>,
    active_project_dir: Option<PathBuf>,
    proxy_server: Option<LocalProxyServer>,
}

impl RuntimeEngine {
    /// Initializes the external SQLite store, offline/cached catalogs, and OS keyring.
    pub fn initialize_default() -> Result<Self, String> {
        let paths = AppPaths::resolve().map_err(|e| e.to_string())?;
        let db = StorageDb::open_external(&paths).map_err(|e| e.to_string())?;
        let secrets: Arc<dyn SecretStore> = Arc::new(OsKeyringStore);
        let transport: Arc<dyn LlmTransport> = Arc::new(ReqwestLlmTransport::new());
        let fetcher: Arc<dyn ModelDiscoveryFetcher> = Arc::new(ReqwestDiscoveryFetcher::new());
        let mut engine = Self::with_components_and_fetcher(paths, db, secrets, transport, fetcher);
        engine.active_project_dir = detect_initial_project_dir();
        Ok(engine)
    }

    /// Creates an isolated engine for headless/smoke tests using the default HTTP discovery fetcher.
    pub fn with_components(
        paths: AppPaths,
        db: StorageDb,
        secrets: Arc<dyn SecretStore>,
        transport: Arc<dyn LlmTransport>,
    ) -> Self {
        let fetcher: Arc<dyn ModelDiscoveryFetcher> = Arc::new(ReqwestDiscoveryFetcher::new());
        Self::with_components_and_fetcher(paths, db, secrets, transport, fetcher)
    }

    /// Creates an isolated engine with an injectable [`ModelDiscoveryFetcher`] for unit tests.
    pub fn with_components_and_fetcher(
        paths: AppPaths,
        db: StorageDb,
        secrets: Arc<dyn SecretStore>,
        transport: Arc<dyn LlmTransport>,
        fetcher: Arc<dyn ModelDiscoveryFetcher>,
    ) -> Self {
        let mut catalog = load_catalog(&paths);
        let redactor = SecretRedactor::new();
        let logger = RedactedFileLogger::new(&paths, redactor.clone()).ok();
        let (cancel_tx, _) = watch::channel(false);
        let mut router = ComboRouter::new();
        let now_ms = unix_now_ms_i64();
        let cache_ttl_ms = DEFAULT_CACHE_TTL_MS;

        let mut provider_snapshots = HashMap::new();
        for provider_id in ALL_TIER1_PROVIDERS {
            let api_key = secrets
                .get_secret(&format!("provider.{provider_id}"))
                .ok()
                .flatten();
            if let Some(ref k) = api_key {
                redactor.register_secret(k);
            }
            let snap = load_initial_provider_snapshot(
                &db,
                provider_id,
                api_key.as_deref(),
                now_ms,
                cache_ttl_ms,
            );
            apply_snapshot_paid_overrides_to_router(
                &db,
                &mut router,
                provider_id,
                api_key.as_deref(),
            );
            provider_snapshots.insert(provider_id.to_string(), snap);
        }

        let ordered_snaps: Vec<ProviderCatalogSnapshot> = ALL_TIER1_PROVIDERS
            .iter()
            .filter_map(|p| provider_snapshots.get(*p).cloned())
            .collect();
        let configured = compute_configured_providers(secrets.as_ref(), &provider_snapshots);
        sync_catalog_with_snapshots(&mut catalog, &ordered_snaps, &configured);

        let shared_db = Arc::new(StdMutex::new(db));
        let mediator = ResourceMediator::new(paths.clone(), Arc::clone(&shared_db), 3);

        Self {
            paths,
            db: shared_db,
            catalog,
            router,
            sessions: HashMap::new(),
            estimator: TokenEstimator::new(),
            redactor,
            logger,
            secrets,
            transport,
            fetcher,
            provider_snapshots,
            ollama_base_url: String::from(DEFAULT_OLLAMA_BASE_URL),
            cache_ttl_ms,
            probe_delay_ms: 350,
            approvals: ApprovalCoordinator::new(),
            cancel_tx,
            execution_mode: ExecutionMode::Safe,
            mediator,
            active_ptys: HashMap::new(),
            undo_stacks: HashMap::new(),
            active_project_dir: None,
            proxy_server: None,
        }
    }

    pub fn execution_mode(&self) -> ExecutionMode {
        self.execution_mode
    }

    pub fn active_pty_count(&self) -> usize {
        self.active_ptys.len()
    }

    pub fn mediator(&self) -> &ResourceMediator {
        &self.mediator
    }

    pub fn set_active_project_dir(&mut self, dir: PathBuf) {
        self.active_project_dir = Some(dir);
    }

    pub fn active_project_dir(&self) -> Option<&PathBuf> {
        self.active_project_dir.as_ref()
    }

    fn effective_project_dir(&self) -> String {
        self.active_project_dir
            .clone()
            .or_else(detect_initial_project_dir)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default()
    }

    pub fn catalog(&self) -> &CatalogDocument {
        &self.catalog
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    pub fn snapshot_for(&self, provider_id: &str) -> Option<&ProviderCatalogSnapshot> {
        self.provider_snapshots.get(provider_id)
    }

    pub fn set_cache_ttl_ms(&mut self, ttl_ms: i64) {
        self.cache_ttl_ms = ttl_ms.max(0);
    }

    pub fn set_probe_delay_ms(&mut self, delay_ms: u64) {
        self.probe_delay_ms = delay_ms;
    }

    /// Emits initial cached/offline provider snapshots, key status, and combo health warnings to UI.
    pub async fn emit_initial_state(&mut self, event_tx: &mpsc::Sender<UiEvent>) {
        for provider_id in ALL_TIER1_PROVIDERS {
            if let Some(snap) = self.provider_snapshots.get(provider_id) {
                let _ = event_tx
                    .send(UiEvent::CatalogUpdated {
                        snapshot: snap.clone(),
                    })
                    .await;
            }
        }
        let _ = event_tx
            .send(UiEvent::ProviderStatusUpdated {
                configured_providers: self.configured_providers_list(),
            })
            .await;
        let warnings = self.collect_combo_warnings();
        let _ = event_tx
            .send(UiEvent::ComboHealthWarnings { warnings })
            .await;
        let _ = event_tx
            .send(UiEvent::ExecutionModeChanged {
                mode: self.execution_mode,
            })
            .await;
        let _ = event_tx
            .send(UiEvent::CliAdaptersStatus {
                adapters: discover_pilot_adapters(),
            })
            .await;
    }

    fn configured_providers_list(&self) -> Vec<String> {
        compute_configured_providers(self.secrets.as_ref(), &self.provider_snapshots)
    }

    fn ordered_snapshots(&self) -> Vec<ProviderCatalogSnapshot> {
        ALL_TIER1_PROVIDERS
            .iter()
            .filter_map(|p| self.provider_snapshots.get(*p).cloned())
            .collect()
    }

    fn collect_combo_warnings(&self) -> Vec<ComboSubstitutionWarning> {
        let snaps = self.ordered_snapshots();
        let mut warnings = Vec::new();
        for combo in &self.catalog.default_combos {
            warnings.extend(check_combo_health(combo, &snaps));
        }
        warnings
    }

    async fn refresh_provider_and_emit(
        &mut self,
        provider_id: &str,
        force_refresh: bool,
        event_tx: &mpsc::Sender<UiEvent>,
    ) {
        if force_refresh {
            self.router.clear_provider_paid_overrides(provider_id);
        }
        let api_key = self
            .secrets
            .get_secret(&format!("provider.{provider_id}"))
            .ok()
            .flatten();
        if let Some(ref k) = api_key {
            self.redactor.register_secret(k);
        }

        if force_refresh {
            let fp = key_fingerprint(api_key.as_deref());
            let db_guard = self.db.lock().expect("db lock poisoned");
            let _ = clear_paid_overrides_for_provider(&db_guard, provider_id, Some(&fp));
            let _ = clear_key_verifications_for_provider(&db_guard, provider_id, Some(&fp));
        }

        let base_url = (provider_id == PROVIDER_OLLAMA).then(|| self.ollama_base_url.clone());
        let now_ms = unix_now_ms_i64();

        let cache_lookup = {
            let db_guard = self.db.lock().expect("db lock poisoned");
            lookup_fresh_or_stale_cache(
                &db_guard,
                provider_id,
                api_key.as_deref(),
                now_ms,
                self.cache_ttl_ms,
                force_refresh,
            )
        };
        let mut snapshot = match cache_lookup {
            Ok(fresh) => fresh,
            Err(stale_fallback) => {
                let fetch_res = self
                    .fetcher
                    .fetch_models(provider_id, api_key.as_deref(), base_url.as_deref())
                    .await;
                let db_guard = self.db.lock().expect("db lock poisoned");
                commit_discovered_catalog(
                    &db_guard,
                    provider_id,
                    api_key.as_deref(),
                    now_ms,
                    self.cache_ttl_ms,
                    fetch_res,
                    stale_fallback,
                )
            }
        };

        if let Some(ref err) = snapshot.last_error {
            snapshot.last_error = Some(self.redactor.redact(err));
        }

        self.provider_snapshots
            .insert(provider_id.to_string(), snapshot.clone());
        let ordered = self.ordered_snapshots();
        let configured = self.configured_providers_list();
        sync_catalog_with_snapshots(&mut self.catalog, &ordered, &configured);

        let _ = event_tx.send(UiEvent::CatalogUpdated { snapshot }).await;
        let _ = event_tx
            .send(UiEvent::ProviderStatusUpdated {
                configured_providers: configured,
            })
            .await;
        let warnings = self.collect_combo_warnings();
        let _ = event_tx
            .send(UiEvent::ComboHealthWarnings { warnings })
            .await;
        let _ = event_tx
            .send(UiEvent::ExecutionModeChanged {
                mode: self.execution_mode,
            })
            .await;
        let _ = event_tx
            .send(UiEvent::CliAdaptersStatus {
                adapters: discover_pilot_adapters(),
            })
            .await;
    }

    /// Runs a concurrency-controlled (`3` parallel, strict `20 s` per probe) chat check (`max_tokens: 1`)
    /// across ALL providers (`OpenRouter`, `Google AI Studio`, `Cerebras`, `Ollama`, and future adapters),
    /// persisting `VerifiedFree` (`✓`), `Degraded` (`✕`), and `PaidOnly` per `(provider_id, key_fingerprint)`.
    async fn verify_provider_free_models(
        &mut self,
        provider_id: &str,
        force_reprobe: bool,
        event_tx: &mpsc::Sender<UiEvent>,
    ) {
        const PROBE_CONCURRENCY: usize = 3;

        let api_key = self
            .secrets
            .get_secret(&format!("provider.{provider_id}"))
            .ok()
            .flatten()
            .filter(|k| !k.trim().is_empty());

        let requires_key = provider_id != PROVIDER_OLLAMA;
        if requires_key && api_key.is_none() {
            let _ = event_tx
                .send(UiEvent::FreeVerificationStatus {
                    provider_id: provider_id.to_string(),
                    in_progress: false,
                    checked: 0,
                    total: 0,
                    verified_free: 0,
                    marked_paid: 0,
                })
                .await;
            return;
        }

        let fp = key_fingerprint(api_key.as_deref());
        if force_reprobe {
            {
                let db_guard = self.db.lock().expect("db lock poisoned");
                let _ = clear_key_verifications_for_provider(&db_guard, provider_id, Some(&fp));
                let _ = clear_paid_overrides_for_provider(&db_guard, provider_id, Some(&fp));
                if let Ok(Some(mut reloaded)) = load_provider_catalog(
                    &db_guard,
                    provider_id,
                    &fp,
                    unix_now_ms_i64(),
                    self.cache_ttl_ms,
                ) {
                    if let Some(prev) = self.provider_snapshots.get(provider_id) {
                        reloaded.source = prev.source;
                        reloaded.stale = prev.stale;
                    }
                    self.provider_snapshots
                        .insert(provider_id.to_string(), reloaded);
                }
            }
            self.router.clear_provider_paid_overrides(provider_id);
        }

        let existing_verifs = if force_reprobe {
            HashMap::new()
        } else {
            let db_guard = self.db.lock().expect("db lock poisoned");
            load_key_verifications_map(&db_guard, provider_id, &fp).unwrap_or_default()
        };

        let mut queue = self
            .provider_snapshots
            .get(provider_id)
            .map(|snap| probe_candidates_for_snapshot(snap, force_reprobe, &existing_verifs))
            .unwrap_or_default();

        if queue.is_empty()
            && (force_reprobe
                || self
                    .provider_snapshots
                    .get(provider_id)
                    .is_none_or(|s| s.models.is_empty()))
        {
            self.refresh_provider_and_emit(provider_id, true, event_tx)
                .await;
            queue = self
                .provider_snapshots
                .get(provider_id)
                .map(|snap| probe_candidates_for_snapshot(snap, force_reprobe, &existing_verifs))
                .unwrap_or_default();
        }

        if queue.is_empty() {
            let _ = event_tx
                .send(UiEvent::FreeVerificationStatus {
                    provider_id: provider_id.to_string(),
                    in_progress: false,
                    checked: 0,
                    total: 0,
                    verified_free: 0,
                    marked_paid: 0,
                })
                .await;
            if force_reprobe {
                let provider_label = provider_display_label(provider_id);
                let detail = self
                    .provider_snapshots
                    .get(provider_id)
                    .and_then(|s| s.last_error.as_deref())
                    .map(|e| format!(" ({e})"))
                    .unwrap_or_default();
                let _ = event_tx
                    .send(UiEvent::Notice {
                        message: format!(
                            "{provider_label}: no se encontraron modelos gratuitos candidatos para verificar{detail}."
                        ),
                    })
                    .await;
            }
            return;
        }

        let total = queue.len();
        let mut checked = 0usize;
        let mut verified_free = 0usize;
        let mut marked_paid = 0usize;
        let mut marked_degraded = 0usize;
        let mut inconclusive = 0usize;
        let mut last_inconclusive_reason: Option<String> = None;
        let account_id = if provider_id == PROVIDER_OLLAMA {
            String::from("local")
        } else {
            String::from("default")
        };
        let base_url = (provider_id == PROVIDER_OLLAMA).then(|| self.ollama_base_url.clone());

        let _ = event_tx
            .send(UiEvent::FreeVerificationStatus {
                provider_id: provider_id.to_string(),
                in_progress: true,
                checked: 0,
                total,
                verified_free: 0,
                marked_paid: 0,
            })
            .await;

        let mut join_set: JoinSet<(String, ModelProbeStatus)> = JoinSet::new();
        while join_set.len() < PROBE_CONCURRENCY
            && let Some(model_id) = queue.pop_front()
        {
            let fetcher = Arc::clone(&self.fetcher);
            let pid = provider_id.to_string();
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
                        let db_guard = self.db.lock().expect("db lock poisoned");
                        let _ = save_model_probe_outcome(
                            &db_guard,
                            provider_id,
                            &model_id,
                            &fp,
                            &probe,
                            now_ms,
                        );
                        verified_free += 1;
                    }
                    ModelProbeStatus::PaidOnly { reason } => {
                        let clean_reason = self.redactor.redact(reason);
                        *reason = clean_reason.clone();
                        {
                            let db_guard = self.db.lock().expect("db lock poisoned");
                            let _ = save_model_probe_outcome(
                                &db_guard,
                                provider_id,
                                &model_id,
                                &fp,
                                &probe,
                                now_ms,
                            );
                        }
                        self.router.mark_model_paid_only(
                            CandidateKey {
                                provider_id: provider_id.to_string(),
                                model_id,
                                account_id: account_id.clone(),
                            },
                            clean_reason,
                        );
                        marked_paid += 1;
                    }
                    ModelProbeStatus::Degraded { reason, .. } => {
                        let clean_reason = self.redactor.redact(reason);
                        *reason = clean_reason;
                        let db_guard = self.db.lock().expect("db lock poisoned");
                        let _ = save_model_probe_outcome(
                            &db_guard,
                            provider_id,
                            &model_id,
                            &fp,
                            &probe,
                            now_ms,
                        );
                        marked_degraded += 1;
                    }
                    ModelProbeStatus::Inconclusive { reason } => {
                        inconclusive += 1;
                        let clean_reason = self.redactor.redact(reason);
                        if last_inconclusive_reason.is_none() {
                            last_inconclusive_reason = Some(clean_reason);
                        }
                    }
                }
                checked += 1;

                let _ = event_tx
                    .send(UiEvent::FreeVerificationStatus {
                        provider_id: provider_id.to_string(),
                        in_progress: true,
                        checked,
                        total,
                        verified_free,
                        marked_paid,
                    })
                    .await;
            }

            if let Some(next_model) = queue.pop_front() {
                if self.probe_delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(self.probe_delay_ms)).await;
                }
                let fetcher = Arc::clone(&self.fetcher);
                let pid = provider_id.to_string();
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

        let loaded_refreshed = {
            let db_guard = self.db.lock().expect("db lock poisoned");
            load_provider_catalog(
                &db_guard,
                provider_id,
                &fp,
                unix_now_ms_i64(),
                self.cache_ttl_ms,
            )
            .ok()
            .flatten()
        };
        if let Some(mut refreshed) = loaded_refreshed {
            if let Some(prev) = self.provider_snapshots.get(provider_id) {
                refreshed.source = prev.source;
                refreshed.stale = prev.stale;
            }
            self.provider_snapshots
                .insert(provider_id.to_string(), refreshed.clone());
            let ordered = self.ordered_snapshots();
            let configured = self.configured_providers_list();
            sync_catalog_with_snapshots(&mut self.catalog, &ordered, &configured);
            let _ = event_tx
                .send(UiEvent::CatalogUpdated {
                    snapshot: refreshed,
                })
                .await;
            let warnings = self.collect_combo_warnings();
            let _ = event_tx
                .send(UiEvent::ComboHealthWarnings { warnings })
                .await;
        }

        let _ = event_tx
            .send(UiEvent::FreeVerificationStatus {
                provider_id: provider_id.to_string(),
                in_progress: false,
                checked: total,
                total,
                verified_free,
                marked_paid,
            })
            .await;

        let provider_label = provider_display_label(provider_id);
        let notice_msg = if verified_free == 0
            && marked_degraded == 0
            && marked_paid == 0
            && inconclusive > 0
        {
            let reason = last_inconclusive_reason
                .as_deref()
                .unwrap_or("Error de autenticación o red");
            format!(
                "{provider_label}: verificación inconclusa ({inconclusive}/{total} — {reason})."
            )
        } else if inconclusive > 0 {
            format!(
                "{provider_label} verificado: {verified_free} ✓ gratis, {marked_degraded} ✕ no disponibles, {marked_paid} solo pago ocultos ({inconclusive} inconclusos)."
            )
        } else {
            format!(
                "{provider_label} verificado: {verified_free} ✓ gratis, {marked_degraded} ✕ no disponibles, {marked_paid} solo pago ocultos."
            )
        };
        let _ = event_tx
            .send(UiEvent::Notice {
                message: notice_msg,
            })
            .await;
    }

    fn log(&self, level: &str, msg: &str) {
        if let Some(logger) = &self.logger {
            let _ = logger.log_line(level, msg);
        }
    }

    /// Processes one [`CommandInvocation`] from `arccode-ui` and emits [`UiEvent`]s.
    pub async fn handle_command(
        &mut self,
        cmd: CommandInvocation,
        event_tx: &mpsc::Sender<UiEvent>,
    ) {
        match cmd.id.0.as_str() {
            "mode.toggle_build_plan" => {
                let thread_id = cmd
                    .args
                    .get("thread_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default")
                    .to_string();
                let session = ensure_session_in(&mut self.sessions, &self.db, &thread_id);
                session.frozen_profile.work_mode = session.frozen_profile.work_mode.toggle();
                let mode = session.frozen_profile.work_mode;
                let _ = event_tx
                    .send(UiEvent::WorkModeChanged { thread_id, mode })
                    .await;
            }
            "mode.toggle_turbo" => {
                self.execution_mode = match self.execution_mode {
                    ExecutionMode::Safe => ExecutionMode::Turbo,
                    ExecutionMode::Turbo => ExecutionMode::Safe,
                };
                if self.execution_mode == ExecutionMode::Turbo
                    && let Some(proj) = self.active_project_dir.clone()
                {
                    let _ = self
                        .create_shadow_checkpoint_for(
                            "default",
                            "main",
                            &proj,
                            "auto-turbo",
                            event_tx,
                        )
                        .await;
                }
                let _ = event_tx
                    .send(UiEvent::ExecutionModeChanged {
                        mode: self.execution_mode,
                    })
                    .await;
            }
            "project.set_active" => {
                if let Some(raw_path) = cmd
                    .args
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    self.active_project_dir = Some(PathBuf::from(raw_path));
                }
            }
            "terminal.toggle" | "terminal.spawn" | "terminal.restart" => {
                let pane_id = cmd
                    .args
                    .get("pane_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("main-pty")
                    .to_string();
                let force_restart = cmd.id.0 == "terminal.restart"
                    || cmd
                        .args
                        .get("force_restart")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                if force_restart {
                    if let Some(old_pty) = self.active_ptys.remove(&pane_id) {
                        kill_pty_fast(old_pty);
                    }
                } else if let Some(existing) = self.active_ptys.get(&pane_id) {
                    let snapshot = existing.snapshot();
                    let _ = event_tx
                        .send(UiEvent::TerminalSnapshotUpdated { snapshot })
                        .await;
                    return;
                }
                let cols = cmd.args.get("cols").and_then(|v| v.as_u64()).unwrap_or(96) as u16;
                let rows = cmd.args.get("rows").and_then(|v| v.as_u64()).unwrap_or(24) as u16;
                let custom_prog = cmd
                    .args
                    .get("program")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let (default_prog, default_args) = default_interactive_shell();
                let program = custom_prog.unwrap_or(&default_prog).to_string();
                let args: Vec<String> = cmd
                    .args
                    .get("args")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or(default_args);
                let wt_dir = self.effective_project_dir();
                let policy = SandboxPolicy::for_worktree(wt_dir, &pane_id);
                match PtySession::spawn(
                    pane_id.clone(),
                    &policy,
                    &program,
                    &args,
                    cols,
                    rows,
                    Some(event_tx.clone()),
                ) {
                    Ok(pty) => {
                        let snapshot = pty.snapshot();
                        self.active_ptys.insert(pane_id, pty);
                        let _ = event_tx
                            .send(UiEvent::TerminalSnapshotUpdated { snapshot })
                            .await;
                    }
                    Err(err) => {
                        let _ = event_tx
                            .send(UiEvent::ErrorOccurred {
                                thread_id: None,
                                message: err,
                            })
                            .await;
                    }
                }
            }
            "terminal.input" => {
                let pane_id = cmd
                    .args
                    .get("pane_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("main-pty");
                let text_data = cmd.args.get("data").and_then(|v| v.as_str()).unwrap_or("");
                if let Some(pty) = self.active_ptys.get(pane_id) {
                    let _ = pty.write_input(text_data.as_bytes());
                }
            }
            "terminal.resize" => {
                let pane_id = cmd
                    .args
                    .get("pane_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("main-pty");
                let cols = cmd.args.get("cols").and_then(|v| v.as_u64()).unwrap_or(96) as u16;
                let rows = cmd.args.get("rows").and_then(|v| v.as_u64()).unwrap_or(24) as u16;
                if let Some(pty) = self.active_ptys.get(pane_id) {
                    let _ = pty.resize(cols, rows);
                    let snapshot = pty.snapshot();
                    let _ = event_tx
                        .send(UiEvent::TerminalSnapshotUpdated { snapshot })
                        .await;
                }
            }
            "terminal.kill" => {
                let pane_id = cmd
                    .args
                    .get("pane_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("main-pty");
                if let Some(pty) = self.active_ptys.remove(pane_id) {
                    kill_pty_fast(pty);
                    let _ = event_tx
                        .send(UiEvent::TerminalExited {
                            pane_id: pane_id.to_string(),
                            exit_code: 0,
                        })
                        .await;
                }
            }
            "cli.launch_pilot" => {
                let cli_id = cmd
                    .args
                    .get("cli_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("claude");
                let pane_id = cmd
                    .args
                    .get("pane_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or(cli_id)
                    .to_string();
                let force_restart = cmd
                    .args
                    .get("force_restart")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let cols = cmd.args.get("cols").and_then(|v| v.as_u64()).unwrap_or(96) as u16;
                let rows = cmd.args.get("rows").and_then(|v| v.as_u64()).unwrap_or(24) as u16;
                let bin_name = match cli_id {
                    "opencode" => "opencode",
                    _ => "claude",
                };
                let Some(bin_path) = find_binary_in_path(bin_name) else {
                    let _ = event_tx
                        .send(UiEvent::Notice {
                            message: format!(
                                "CLI `{bin_name}` no está instalado en PATH (el adaptador y su matriz de honestidad están listos)."
                            ),
                        })
                        .await;
                    return;
                };
                if force_restart && let Some(old_pty) = self.active_ptys.remove(&pane_id) {
                    kill_pty_fast(old_pty);
                }
                let use_arccode_proxy = cmd
                    .args
                    .get("use_arccode_proxy")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let proxy_url = if use_arccode_proxy {
                    if let Err(err) = self.ensure_proxy_started().await {
                        let _ = event_tx
                            .send(UiEvent::ErrorOccurred {
                                thread_id: None,
                                message: err,
                            })
                            .await;
                        return;
                    }
                    self.proxy_server.as_ref().map(|p| p.base_url.clone())
                } else {
                    None
                };
                let wt_dir = self.effective_project_dir();
                let home = std::env::var("HOME")
                    .or_else(|_| std::env::var("USERPROFILE"))
                    .ok();
                let policy =
                    policy_for_pilot_cli(cli_id, &wt_dir, &pane_id, proxy_url, home.as_deref());
                let (spawn_prog, spawn_args) = resolve_cli_spawn_command(&bin_path);
                match PtySession::spawn(
                    pane_id.clone(),
                    &policy,
                    &spawn_prog,
                    &spawn_args,
                    cols,
                    rows,
                    Some(event_tx.clone()),
                ) {
                    Ok(pty) => {
                        let snapshot = pty.snapshot();
                        self.active_ptys.insert(pane_id, pty);
                        let _ = event_tx
                            .send(UiEvent::TerminalSnapshotUpdated { snapshot })
                            .await;
                    }
                    Err(err) => {
                        let _ = event_tx
                            .send(UiEvent::ErrorOccurred {
                                thread_id: None,
                                message: err,
                            })
                            .await;
                    }
                }
            }
            "chat.undo" | "chat.redo" => {
                let is_undo = cmd.id.0 == "chat.undo";
                let thread_id = cmd
                    .args
                    .get("thread_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default")
                    .to_string();
                self.handle_undo_redo(&thread_id, is_undo, event_tx).await;
            }
            "diffs.toggle" => {
                let agent_id = cmd
                    .args
                    .get("agent_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("main")
                    .to_string();
                if let Some(proj) = self.active_project_dir.clone() {
                    if let Ok(shadow) = ShadowGitRepo::init_external(&proj, &self.paths)
                        && let Ok(entries) = shadow.numstat_against_head()
                    {
                        let _ = event_tx
                            .send(UiEvent::DiffSummaryUpdated { agent_id, entries })
                            .await;
                    }
                } else {
                    let _ = event_tx
                        .send(UiEvent::DiffSummaryUpdated {
                            agent_id,
                            entries: Vec::new(),
                        })
                        .await;
                }
            }
            "diffs.load_hunks" => {
                let agent_id = cmd
                    .args
                    .get("agent_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("main")
                    .to_string();
                let file_path = cmd
                    .args
                    .get("file_path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(proj) = self.active_project_dir.clone()
                    && !file_path.is_empty()
                {
                    let git_dir = if proj.join(".git").exists() {
                        proj.join(".git")
                    } else if let Ok(shadow) = ShadowGitRepo::init_external(&proj, &self.paths) {
                        shadow.git_dir
                    } else {
                        return;
                    };
                    if let Ok(hunks) = compute_hunks_with_gix(&git_dir, &proj, &file_path) {
                        let _ = event_tx
                            .send(UiEvent::DiffHunksLoaded {
                                agent_id,
                                file_path,
                                hunks,
                            })
                            .await;
                    }
                }
            }
            "diffs.revert_agent" => {
                let agent_id = cmd
                    .args
                    .get("agent_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("main")
                    .to_string();
                let paths: Vec<String> = cmd
                    .args
                    .get("paths")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(proj) = self.active_project_dir.clone()
                    && !paths.is_empty()
                    && let Ok(shadow) = ShadowGitRepo::init_external(&proj, &self.paths)
                    && let Some(base_oid) = cmd.args.get("base_oid").and_then(|v| v.as_str())
                    && revert_agent_paths(&shadow.git_dir, &proj, base_oid, &paths).is_ok()
                {
                    let entries = shadow.numstat_against_head().unwrap_or_default();
                    let _ = event_tx
                        .send(UiEvent::DiffSummaryUpdated {
                            agent_id: agent_id.clone(),
                            entries,
                        })
                        .await;
                    let _ = event_tx
                        .send(UiEvent::Notice {
                            message: format!("Cambios del agente `{agent_id}` revertidos."),
                        })
                        .await;
                }
            }
            "turbo.check_action" => {
                let preview = cmd
                    .args
                    .get("command")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let target = cmd.args.get("target_path").and_then(|v| v.as_str());
                let wt = self
                    .active_project_dir
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default();
                let policy = SandboxPolicy::for_worktree(wt, "turbo");
                if let Err(err) = (TurboGuardrails).validate_action(preview, target, &policy) {
                    let _ = event_tx
                        .send(UiEvent::ErrorOccurred {
                            thread_id: None,
                            message: err,
                        })
                        .await;
                }
            }
            "agent.emergency_stop" => {
                let _ = self.cancel_tx.send(true);
                let cancelled_approvals = self.approvals.cancel_all();

                let pty_ids: Vec<String> = self.active_ptys.keys().cloned().collect();
                for pid in pty_ids {
                    if let Some(pty) = self.active_ptys.remove(&pid) {
                        kill_pty_fast(pty);
                        let _ = event_tx
                            .send(UiEvent::TerminalExited {
                                pane_id: pid,
                                exit_code: -1,
                            })
                            .await;
                    }
                }
                if let Some(mut proxy) = self.proxy_server.take() {
                    proxy.shutdown();
                }
                let released_ports = self.mediator.emergency_release_all();
                {
                    let db_guard = self.db.lock().expect("db lock poisoned");
                    let _ = db_guard.checkpoint_wal();
                }

                self.log(
                    "WARN",
                    &format!(
                        "Emergency stop triggered by user (cancelled_approvals={cancelled_approvals}, released_ports={released_ports})"
                    ),
                );
                let stack = self.undo_stacks.get("default");
                let _ = event_tx
                    .send(UiEvent::UndoRedoStatus {
                        can_undo: stack.is_some_and(UndoRedoStack::can_undo),
                        can_redo: stack.is_some_and(UndoRedoStack::can_redo),
                        last_checkpoint_id: stack
                            .and_then(UndoRedoStack::latest_checkpoint_id)
                            .map(str::to_string),
                    })
                    .await;
                let _ = event_tx
                    .send(UiEvent::EmergencyStopped {
                        cancelled_approvals,
                    })
                    .await;
            }
            "draft.save" => {
                let thread_id = cmd
                    .args
                    .get("thread_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default");
                let content = cmd
                    .args
                    .get("content")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let now_ms = cmd.args.get("now_ms").and_then(|v| v.as_i64()).unwrap_or(0);
                let db_guard = self.db.lock().expect("db lock poisoned");
                let _ = save_draft(&db_guard, thread_id, content, now_ms);
            }
            "models.refresh" => {
                if let Some(url) = cmd
                    .args
                    .get("ollama_base_url")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    self.ollama_base_url = url.to_string();
                }
                let force = cmd
                    .args
                    .get("force")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let target = cmd
                    .args
                    .get("provider_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("all");

                if target == "all" {
                    for provider_id in ALL_TIER1_PROVIDERS {
                        let can_query_without_key =
                            matches!(provider_id, PROVIDER_OPENROUTER | PROVIDER_OLLAMA);
                        let has_key = self
                            .secrets
                            .get_secret(&format!("provider.{provider_id}"))
                            .ok()
                            .flatten()
                            .is_some_and(|k| !k.trim().is_empty());
                        if can_query_without_key || has_key {
                            self.refresh_provider_and_emit(provider_id, force, event_tx)
                                .await;
                            if has_key || provider_id == PROVIDER_OLLAMA {
                                self.verify_provider_free_models(provider_id, force, event_tx)
                                    .await;
                            }
                        }
                    }
                } else if ALL_TIER1_PROVIDERS.contains(&target) {
                    self.refresh_provider_and_emit(target, force, event_tx)
                        .await;
                    self.verify_provider_free_models(target, force, event_tx)
                        .await;
                }
            }
            "models.verify_free" => {
                let target = cmd
                    .args
                    .get("provider_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("all");
                if target == "all" {
                    for pid in ALL_TIER1_PROVIDERS {
                        let has_key = self
                            .secrets
                            .get_secret(&format!("provider.{pid}"))
                            .ok()
                            .flatten()
                            .is_some_and(|k| !k.trim().is_empty());
                        if has_key || pid == PROVIDER_OLLAMA {
                            if self
                                .provider_snapshots
                                .get(pid)
                                .is_none_or(|s| s.models.is_empty())
                            {
                                self.refresh_provider_and_emit(pid, false, event_tx).await;
                            }
                            self.verify_provider_free_models(pid, true, event_tx).await;
                        }
                    }
                } else {
                    if self
                        .provider_snapshots
                        .get(target)
                        .is_none_or(|s| s.models.is_empty())
                    {
                        self.refresh_provider_and_emit(target, false, event_tx)
                            .await;
                    }
                    self.verify_provider_free_models(target, true, event_tx)
                        .await;
                }
            }
            "models.refresh_stale" => {
                for provider_id in ALL_TIER1_PROVIDERS {
                    let is_stale = self
                        .provider_snapshots
                        .get(provider_id)
                        .is_none_or(|s| s.stale);
                    if !is_stale {
                        continue;
                    }
                    let can_query_without_key =
                        matches!(provider_id, PROVIDER_OPENROUTER | PROVIDER_OLLAMA);
                    let has_key = self
                        .secrets
                        .get_secret(&format!("provider.{provider_id}"))
                        .ok()
                        .flatten()
                        .is_some_and(|k| !k.trim().is_empty());
                    if can_query_without_key || has_key {
                        self.refresh_provider_and_emit(provider_id, false, event_tx)
                            .await;
                        if has_key || provider_id == PROVIDER_OLLAMA {
                            self.verify_provider_free_models(provider_id, false, event_tx)
                                .await;
                        }
                    }
                }
            }
            "ollama.set_base_url" => {
                if let Some(url) = cmd
                    .args
                    .get("base_url")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    self.ollama_base_url = url.to_string();
                    self.refresh_provider_and_emit(PROVIDER_OLLAMA, true, event_tx)
                        .await;
                    self.verify_provider_free_models(PROVIDER_OLLAMA, true, event_tx)
                        .await;
                }
            }
            "combo.apply_substitutions" => {
                let snaps = self.ordered_snapshots();
                let warnings = self.collect_combo_warnings();
                let mut total_replaced = 0usize;
                for combo in &mut self.catalog.default_combos {
                    total_replaced += apply_combo_substitutions(combo, &warnings, &snaps);
                }
                let remaining = self.collect_combo_warnings();
                let _ = event_tx
                    .send(UiEvent::ComboHealthWarnings {
                        warnings: remaining,
                    })
                    .await;
                let msg = if total_replaced > 0 {
                    format!(
                        "Se sustituyeron {total_replaced} modelo(s) retirados o de pago por alternativas gratuitas activas."
                    )
                } else {
                    String::from("Todos los combos ya apuntan a modelos gratuitos activos.")
                };
                let _ = event_tx.send(UiEvent::Notice { message: msg }).await;
            }
            "secret.set" => {
                let explicit_provider = cmd
                    .args
                    .get("provider_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let key_name = cmd
                    .args
                    .get("key")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .or_else(|| explicit_provider.as_ref().map(|p| format!("provider.{p}")));

                if let (Some(key), Some(val)) =
                    (key_name, cmd.args.get("value").and_then(|v| v.as_str()))
                {
                    self.redactor.register_secret(val);
                    match self.secrets.set_secret(&key, val) {
                        Ok(()) => {
                            let _ = event_tx
                                .send(UiEvent::Notice {
                                    message: format!("Clave guardada en llavero del SO ({key})."),
                                })
                                .await;
                            let _ = event_tx
                                .send(UiEvent::ProviderStatusUpdated {
                                    configured_providers: self.configured_providers_list(),
                                })
                                .await;

                            let provider_id = explicit_provider
                                .or_else(|| key.strip_prefix("provider.").map(str::to_string));
                            if let Some(pid) = provider_id
                                && ALL_TIER1_PROVIDERS.contains(&pid.as_str())
                            {
                                {
                                    let db_guard = self.db.lock().expect("db lock poisoned");
                                    let _ = clear_provider_cache(&db_guard, &pid);
                                    let _ =
                                        clear_paid_overrides_for_provider(&db_guard, &pid, None);
                                    let _ =
                                        clear_key_verifications_for_provider(&db_guard, &pid, None);
                                }
                                self.refresh_provider_and_emit(&pid, true, event_tx).await;
                                self.verify_provider_free_models(&pid, true, event_tx).await;
                            }
                        }
                        Err(err) => {
                            let _ = event_tx
                                .send(UiEvent::ErrorOccurred {
                                    thread_id: None,
                                    message: self.redactor.redact(&err.to_string()),
                                })
                                .await;
                        }
                    }
                }
            }
            "approval.decide" => {
                let request_id = cmd
                    .args
                    .get("request_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let approved = cmd
                    .args
                    .get("approved")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let reason = cmd
                    .args
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let now_ms = cmd.args.get("now_ms").and_then(|v| v.as_u64()).unwrap_or(0);
                match self.approvals.decide(
                    request_id,
                    ApprovalDecision {
                        approved,
                        reason: reason.clone(),
                    },
                    now_ms,
                ) {
                    Ok(()) => {
                        let _ = event_tx
                            .send(UiEvent::ApprovalResolved {
                                request_id: request_id.to_string(),
                                approved,
                                reason,
                            })
                            .await;
                    }
                    Err(err) => {
                        let _ = event_tx
                            .send(UiEvent::Notice {
                                message: format!("Approval guard: {err:?}"),
                            })
                            .await;
                    }
                }
            }
            "chat.send" => {
                let thread_id = cmd
                    .args
                    .get("thread_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default")
                    .to_string();
                let prompt = cmd
                    .args
                    .get("prompt")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if prompt.is_empty() {
                    return;
                }

                let _ = self.cancel_tx.send(false);
                let mut cancel_rx = self.cancel_tx.subscribe();

                let combo = match self.validate_and_resolve_combo_for_chat(&cmd.args) {
                    Ok(c) => c,
                    Err(user_msg) => {
                        self.log("WARN", &user_msg);
                        let _ = event_tx
                            .send(UiEvent::ErrorOccurred {
                                thread_id: Some(thread_id),
                                message: user_msg,
                            })
                            .await;
                        return;
                    }
                };
                let est_tokens = self.estimator.estimate_text(&prompt);
                let session = ensure_session_in(&mut self.sessions, &self.db, &thread_id);
                let prev_msg_len = session.messages.len();
                session.push_message(
                    Role::User,
                    vec![ContentBlock::Text {
                        text: prompt.clone(),
                    }],
                    est_tokens,
                    false,
                );

                let total_est = self.estimator.estimate_cir_messages(&session.messages);
                let req = TurnRequirements {
                    estimated_prompt_tokens: total_est,
                    needs_tools: false,
                    needs_json_schema: false,
                    needs_vision: false,
                };

                let mut paid_records: Vec<PaidModelRecord> = Vec::new();
                let mut degraded_records: Vec<DegradedModelRecord> = Vec::new();
                let result = execute_combo_turn(ExecutionContext {
                    transport: &self.transport,
                    router: &mut self.router,
                    combo: &combo,
                    session,
                    estimator: &mut self.estimator,
                    secrets: self.secrets.as_ref(),
                    paid_records: Some(&mut paid_records),
                    degraded_records: Some(&mut degraded_records),
                    ollama_base_url: Some(&self.ollama_base_url),
                    redactor: &self.redactor,
                    thread_id: &thread_id,
                    requirements: &req,
                    tools: &[],
                    event_tx: Some(event_tx),
                    cancel_rx: &mut cancel_rx,
                })
                .await;

                if result.is_err()
                    && let Some(session) = self.sessions.get_mut(&thread_id)
                {
                    session.messages.truncate(prev_msg_len);
                }

                for rec in paid_records {
                    let db_guard = self.db.lock().expect("db lock poisoned");
                    let _ = mark_model_paid_only(
                        &db_guard,
                        &rec.provider_id,
                        &rec.model_id,
                        &rec.key_fingerprint,
                        &rec.reason,
                        rec.marked_at_ms,
                    );
                }

                for rec in degraded_records {
                    let status = ModelProbeStatus::Degraded {
                        short_tag: rec.short_tag,
                        reason: rec.reason,
                    };
                    let db_guard = self.db.lock().expect("db lock poisoned");
                    let _ = save_model_probe_outcome(
                        &db_guard,
                        &rec.provider_id,
                        &rec.model_id,
                        &rec.key_fingerprint,
                        &status,
                        rec.marked_at_ms,
                    );
                }

                // Re-sync snapshots from SQLite in case execution marked any model PaidOnly or Degraded.
                self.sync_paid_overrides_from_db(event_tx).await;

                if result.is_ok()
                    && self.execution_mode == ExecutionMode::Turbo
                    && let Some(proj) = self.active_project_dir.clone()
                {
                    let _ = self
                        .create_shadow_checkpoint_for(
                            &thread_id,
                            "turbo",
                            &proj,
                            "turbo-turn",
                            event_tx,
                        )
                        .await;
                }

                match result {
                    Ok(outcome) => {
                        let _ = event_tx
                            .send(UiEvent::TurnCompleted {
                                thread_id,
                                provider_id: outcome.provider_id,
                                model_id: outcome.model_id,
                                final_text: outcome.final_text,
                            })
                            .await;
                    }
                    Err(err) => {
                        let msg = self.redactor.redact(&err.to_user_message());
                        self.log("ERROR", &msg);
                        let _ = event_tx
                            .send(UiEvent::ErrorOccurred {
                                thread_id: Some(thread_id),
                                message: msg,
                            })
                            .await;
                    }
                }
            }
            _ => {}
        }
    }

    fn validate_and_resolve_combo_for_chat(
        &self,
        args: &serde_json::Value,
    ) -> Result<ComboConfig, String> {
        let explicit_provider = args
            .get("provider_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let explicit_model = args
            .get("model_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if let Some(provider_id) = explicit_provider
            && provider_id != "tier1-free"
        {
            if provider_id == PROVIDER_OLLAMA {
                let has_local_models = self
                    .provider_snapshots
                    .get(PROVIDER_OLLAMA)
                    .is_some_and(|s| !s.models.is_empty());
                if !has_local_models {
                    return Err(format!(
                        "{}. Instálalo o descarga un modelo en este equipo.",
                        ollama_not_detected_message(true)
                    ));
                }
            } else {
                let has_key = self
                    .secrets
                    .get_secret(&format!("provider.{provider_id}"))
                    .ok()
                    .flatten()
                    .is_some_and(|k| !k.trim().is_empty());
                if !has_key {
                    return Err(format!(
                        "{}. Agrégala en Ajustes antes de enviar mensajes.",
                        missing_key_message(provider_id, true)
                    ));
                }
            }

            let model_id = explicit_model.ok_or_else(|| {
                String::from(
                    "No hay ningún modelo seleccionado para este proveedor. Pulsa Actualizar (↻) o revisa los filtros en Ajustes.",
                )
            })?;
            let caps = self.lookup_model_caps(provider_id, model_id);
            return Ok(build_single_model_combo(provider_id, model_id, caps));
        }

        let combo_id = args
            .get("combo_id")
            .and_then(|v| v.as_str())
            .unwrap_or("tier1-free");

        if let Some((provider_id, model_id)) = combo_id.split_once('/')
            && ALL_TIER1_PROVIDERS.contains(&provider_id)
        {
            let caps = self.lookup_model_caps(provider_id, model_id);
            return Ok(build_single_model_combo(provider_id, model_id, caps));
        }

        let combo = self
            .catalog
            .default_combos
            .iter()
            .find(|c| c.id == combo_id)
            .cloned()
            .unwrap_or_default();

        if combo.candidates.is_empty() {
            return Err(String::from(
                "No hay ningún proveedor configurado con modelos reales disponibles. Abre Ajustes e ingresa una API key (Google AI Studio, OpenRouter o Cerebras) o inicia Ollama.",
            ));
        }

        Ok(combo)
    }

    fn lookup_model_caps(&self, provider_id: &str, model_id: &str) -> ModelCapabilities {
        self.provider_snapshots
            .get(provider_id)
            .and_then(|s| s.models.iter().find(|m| m.model_id == model_id))
            .map(|m| m.capabilities.clone())
            .unwrap_or(ModelCapabilities {
                max_context_tokens: 128_000,
                effective_tpm_cap: None,
                supports_tools: true,
                supports_json_schema: true,
                supports_vision: false,
            })
    }

    async fn sync_paid_overrides_from_db(&mut self, event_tx: &mpsc::Sender<UiEvent>) {
        let mut any_changed = false;
        let now_ms = unix_now_ms_i64();

        for provider_id in ALL_TIER1_PROVIDERS {
            let api_key = self
                .secrets
                .get_secret(&format!("provider.{provider_id}"))
                .ok()
                .flatten();
            let fp = key_fingerprint(api_key.as_deref());
            let (overrides, verifs) = {
                let db_guard = self.db.lock().expect("db lock poisoned");
                (
                    load_paid_overrides_map(&db_guard, provider_id, &fp).unwrap_or_default(),
                    load_key_verifications_map(&db_guard, provider_id, &fp).unwrap_or_default(),
                )
            };
            if overrides.is_empty() && verifs.is_empty() {
                continue;
            }
            if let Some(snap) = self.provider_snapshots.get_mut(provider_id) {
                let mut snap_changed = false;
                for model in &mut snap.models {
                    if let Some(KeyVerificationEntry::Degraded { short_tag, reason }) =
                        verifs.get(&model.model_id)
                    {
                        let tag_str = format!("{short_tag} · {reason}");
                        if model.probe_failure_reason.as_deref() != Some(tag_str.as_str()) {
                            model.verified_free = false;
                            model.probe_failure_reason = Some(tag_str);
                            snap_changed = true;
                        }
                    }
                    if let Some(reason) = overrides.get(&model.model_id)
                        && model.pricing != ModelPricingTier::PaidOnly
                    {
                        model.pricing = ModelPricingTier::PaidOnly;
                        model.verified_free = false;
                        model.paid_override_reason = Some(reason.clone());
                        snap_changed = true;
                    }
                }
                if snap_changed {
                    normalize_discovered_models(provider_id, &mut snap.models);
                    snap.updated_at_ms = snap.updated_at_ms.max(now_ms);
                    any_changed = true;
                    let _ = event_tx
                        .send(UiEvent::CatalogUpdated {
                            snapshot: snap.clone(),
                        })
                        .await;
                }
            }
        }

        if any_changed {
            let ordered = self.ordered_snapshots();
            let configured = self.configured_providers_list();
            sync_catalog_with_snapshots(&mut self.catalog, &ordered, &configured);
            let warnings = self.collect_combo_warnings();
            let _ = event_tx
                .send(UiEvent::ComboHealthWarnings { warnings })
                .await;
        }
    }

    async fn ensure_proxy_started(&mut self) -> Result<(), String> {
        if self.proxy_server.is_some() {
            return Ok(());
        }
        let combo = self
            .catalog
            .default_combos
            .first()
            .cloned()
            .unwrap_or_default();
        let cancel_rx = self.cancel_tx.subscribe();
        let server = LocalProxyServer::start(
            Arc::clone(&self.transport),
            Arc::clone(&self.secrets),
            Arc::new(std::sync::RwLock::new(combo)),
            self.redactor.clone(),
            cancel_rx,
        )
        .await?;
        self.proxy_server = Some(server);
        Ok(())
    }

    async fn create_shadow_checkpoint_for(
        &mut self,
        thread_id: &str,
        agent_id: &str,
        project_dir: &std::path::Path,
        label: &str,
        event_tx: &mpsc::Sender<UiEvent>,
    ) -> Result<String, String> {
        let shadow =
            ShadowGitRepo::init_external(project_dir, &self.paths).map_err(|e| e.to_string())?;
        let oid = shadow.create_checkpoint(label).map_err(|e| e.to_string())?;
        let cir_json = {
            let session = ensure_session_in(&mut self.sessions, &self.db, thread_id);
            serde_json::to_string(session).map_err(|e| e.to_string())?
        };
        let now_ms = unix_now_ms_i64();
        let cp_id = format!("cp-{thread_id}-{now_ms}");
        {
            let db_guard = self.db.lock().expect("db lock poisoned");
            let _ = save_checkpoint(
                &db_guard,
                &CheckpointRecord {
                    id: cp_id.clone(),
                    project_hash: shadow.project_hash.clone(),
                    agent_id: agent_id.to_string(),
                    thread_id: thread_id.to_string(),
                    commit_oid: oid.clone(),
                    cir_json: cir_json.clone(),
                    label: label.to_string(),
                    created_at_ms: now_ms,
                },
            );
        }
        let stack = self.undo_stacks.entry(thread_id.to_string()).or_default();
        stack.push(UndoRedoEntry {
            checkpoint_id: cp_id.clone(),
            commit_oid: oid,
            cir_snapshot_json: cir_json,
            label: label.to_string(),
        });
        let _ = event_tx
            .send(UiEvent::CheckpointCreated {
                checkpoint_id: cp_id.clone(),
                agent_id: agent_id.to_string(),
                label: label.to_string(),
            })
            .await;
        let _ = event_tx
            .send(UiEvent::UndoRedoStatus {
                can_undo: stack.can_undo(),
                can_redo: stack.can_redo(),
                last_checkpoint_id: stack.latest_checkpoint_id().map(str::to_string),
            })
            .await;
        Ok(cp_id)
    }

    async fn handle_undo_redo(
        &mut self,
        thread_id: &str,
        is_undo: bool,
        event_tx: &mpsc::Sender<UiEvent>,
    ) {
        let Some(proj) = self.active_project_dir.clone() else {
            let _ = event_tx
                .send(UiEvent::Notice {
                    message: String::from("Sin proyecto activo para ejecutar /undo o /redo."),
                })
                .await;
            return;
        };

        let entry_opt = {
            let stack = self.undo_stacks.entry(thread_id.to_string()).or_default();
            if is_undo { stack.undo() } else { stack.redo() }
        };

        let Some(entry) = entry_opt else {
            let msg = if is_undo {
                "No hay checkpoints previos para deshacer (/undo)."
            } else {
                "No hay checkpoints para rehacer (/redo)."
            };
            let _ = event_tx
                .send(UiEvent::Notice {
                    message: String::from(msg),
                })
                .await;
            return;
        };

        match ShadowGitRepo::init_external(&proj, &self.paths) {
            Ok(shadow) => {
                if let Err(err) = shadow.restore_checkpoint(&entry.commit_oid) {
                    let _ = event_tx
                        .send(UiEvent::ErrorOccurred {
                            thread_id: Some(thread_id.to_string()),
                            message: err.to_string(),
                        })
                        .await;
                    return;
                }
                if let Ok(restored_cir) =
                    serde_json::from_str::<CirSession>(&entry.cir_snapshot_json)
                {
                    self.sessions.insert(thread_id.to_string(), restored_cir);
                }
                let stack = self.undo_stacks.get(thread_id);
                let _ = event_tx
                    .send(UiEvent::UndoRedoStatus {
                        can_undo: stack.is_some_and(UndoRedoStack::can_undo),
                        can_redo: stack.is_some_and(UndoRedoStack::can_redo),
                        last_checkpoint_id: stack
                            .and_then(UndoRedoStack::latest_checkpoint_id)
                            .map(str::to_string),
                    })
                    .await;
                let action = if is_undo { "/undo" } else { "/redo" };
                let _ = event_tx
                    .send(UiEvent::Notice {
                        message: format!(
                            "{action} aplicado atómicamente (CIR + Shadow Git `{}`)",
                            entry.checkpoint_id
                        ),
                    })
                    .await;
            }
            Err(err) => {
                let _ = event_tx
                    .send(UiEvent::ErrorOccurred {
                        thread_id: Some(thread_id.to_string()),
                        message: err.to_string(),
                    })
                    .await;
            }
        }
    }
}

fn probe_candidates_for_snapshot(
    snap: &ProviderCatalogSnapshot,
    force_reprobe: bool,
    existing_verifs: &HashMap<String, KeyVerificationEntry>,
) -> VecDeque<String> {
    snap.models
        .iter()
        .filter(|m| {
            m.modality == ModelModality::ChatCode
                && !m.is_legacy_or_snapshot
                && m.pricing != ModelPricingTier::PaidOnly
        })
        .filter(|m| force_reprobe || !existing_verifs.contains_key(&m.model_id))
        .map(|m| m.model_id.clone())
        .collect()
}

fn kill_pty_fast(pty: PtySession) {
    pty.kill();
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(move || drop(pty));
    }
}

fn resolve_cli_spawn_command(bin_path: &std::path::Path) -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        let lower = bin_path.to_string_lossy().to_ascii_lowercase();
        if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            return (
                String::from("cmd.exe"),
                vec![String::from("/C"), bin_path.to_string_lossy().to_string()],
            );
        }
    }
    (bin_path.to_string_lossy().to_string(), Vec::new())
}

fn find_project_ancestor(start: &std::path::Path) -> Option<PathBuf> {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        if dir.join("Cargo.toml").is_file() || dir.join(".git").exists() {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    None
}

fn is_target_build_subdir(dir: &std::path::Path) -> bool {
    let norm = dir
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    norm.ends_with("/target/release")
        || norm.ends_with("/target/debug")
        || norm.ends_with("/target")
}

fn is_home_or_system_dir(dir: &std::path::Path) -> bool {
    let norm = dir
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase();
    if norm.ends_with("/windows/system32") || norm.ends_with("/windows/syswow64") {
        return true;
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        let home_norm = PathBuf::from(home)
            .to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_ascii_lowercase();
        if !home_norm.is_empty() && norm == home_norm {
            return true;
        }
    }
    false
}

/// Resolves the initial active project directory so the embedded PTY opens inside
/// the active repository/workspace rather than `$HOME` or `target/release`.
pub fn detect_initial_project_dir() -> Option<PathBuf> {
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(proj) = find_project_ancestor(&cwd) {
            return Some(proj);
        }
        if !is_target_build_subdir(&cwd) && !is_home_or_system_dir(&cwd) {
            return Some(cwd);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
        && let Some(proj) = find_project_ancestor(parent)
    {
        return Some(proj);
    }
    std::env::current_dir()
        .ok()
        .filter(|d| !is_home_or_system_dir(d))
}

fn provider_display_label(provider_id: &str) -> &str {
    match provider_id {
        PROVIDER_AI_STUDIO => "Google AI Studio",
        PROVIDER_OPENROUTER => "OpenRouter",
        PROVIDER_CEREBRAS => "Cerebras",
        PROVIDER_OLLAMA => "Ollama Local",
        other => other,
    }
}

fn compute_configured_providers(
    secrets: &dyn SecretStore,
    snapshots: &HashMap<String, ProviderCatalogSnapshot>,
) -> Vec<String> {
    let mut out = Vec::new();
    for provider_id in [PROVIDER_AI_STUDIO, PROVIDER_OPENROUTER, PROVIDER_CEREBRAS] {
        if secrets
            .get_secret(&format!("provider.{provider_id}"))
            .ok()
            .flatten()
            .is_some_and(|k| !k.trim().is_empty())
        {
            out.push(provider_id.to_string());
        }
    }
    if snapshots
        .get(PROVIDER_OLLAMA)
        .is_some_and(|s| !s.models.is_empty())
    {
        out.push(String::from(PROVIDER_OLLAMA));
    }
    out
}

fn apply_snapshot_paid_overrides_to_router(
    db: &StorageDb,
    router: &mut ComboRouter,
    provider_id: &str,
    api_key: Option<&str>,
) {
    let fp = key_fingerprint(api_key);
    let account_id = if provider_id == PROVIDER_OLLAMA {
        "local"
    } else {
        "default"
    };
    if let Ok(overrides) = load_paid_overrides_map(db, provider_id, &fp) {
        for (model_id, reason) in overrides {
            router.mark_model_paid_only(
                CandidateKey {
                    provider_id: provider_id.to_string(),
                    model_id,
                    account_id: account_id.to_string(),
                },
                reason,
            );
        }
    }
}

fn ensure_session_in<'a>(
    sessions: &'a mut HashMap<String, CirSession>,
    db: &StdMutex<StorageDb>,
    thread_id: &str,
) -> &'a mut CirSession {
    sessions.entry(thread_id.to_string()).or_insert_with(|| {
        if let Ok(guard) = db.lock() {
            let _ = guard.upsert_thread(thread_id, "default", thread_id, "build", 0);
        }
        CirSession::new(
            format!("sess-{thread_id}"),
            SessionProfile {
                provider_id: String::from("ai_studio"),
                model_id: String::from("gemini-flash-latest"),
                account_id: String::from("default"),
                work_mode: WorkMode::Build,
                reasoning_effort: None,
            },
        )
    })
}

fn unix_now_ms_i64() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
