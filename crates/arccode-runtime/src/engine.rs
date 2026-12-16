//! Single-process `tokio::sync::mpsc` runtime engine (`ADR-005`).

use std::collections::HashMap;
use std::sync::Arc;

use arccode_core::cir::{CirSession, ContentBlock, Role, SessionProfile};
use arccode_core::commands::WorkMode;
use arccode_core::guard::TurnRequirements;
use arccode_core::router::{ComboConfig, ComboRouter};
use arccode_core::{CommandInvocation, UiEvent};
use arccode_storage::AppPaths;
use arccode_storage::db::StorageDb;
use arccode_storage::drafts::save_draft;
use arccode_storage::secrets::{OsKeyringStore, SecretStore};
use tokio::sync::{mpsc, watch};

use crate::approval::{ApprovalCoordinator, ApprovalDecision};
use crate::catalog::{CatalogDocument, load_catalog};
use crate::executor::{ExecutionContext, execute_combo_turn};
use crate::providers::{LlmTransport, ReqwestLlmTransport};
use crate::secret_redactor::{RedactedFileLogger, SecretRedactor};
use crate::tokens::TokenEstimator;

/// Core runtime state driving MVP chat turns, secrets, approvals, and drafts.
pub struct RuntimeEngine {
    paths: AppPaths,
    db: StorageDb,
    catalog: CatalogDocument,
    router: ComboRouter,
    sessions: HashMap<String, CirSession>,
    estimator: TokenEstimator,
    redactor: SecretRedactor,
    logger: Option<RedactedFileLogger>,
    secrets: Arc<dyn SecretStore>,
    transport: Arc<dyn LlmTransport>,
    approvals: ApprovalCoordinator,
    cancel_tx: watch::Sender<bool>,
}

impl RuntimeEngine {
    /// Initializes the external SQLite store, offline catalog, and OS keyring.
    pub fn initialize_default() -> Result<Self, String> {
        let paths = AppPaths::resolve().map_err(|e| e.to_string())?;
        let db = StorageDb::open_external(&paths).map_err(|e| e.to_string())?;
        let catalog = load_catalog(&paths);
        let redactor = SecretRedactor::new();
        let logger = RedactedFileLogger::new(&paths, redactor.clone()).ok();
        let secrets: Arc<dyn SecretStore> = Arc::new(OsKeyringStore);
        let transport: Arc<dyn LlmTransport> = Arc::new(ReqwestLlmTransport::new());
        let (cancel_tx, _) = watch::channel(false);

        Ok(Self {
            paths,
            db,
            catalog,
            router: ComboRouter::new(),
            sessions: HashMap::new(),
            estimator: TokenEstimator::new(),
            redactor,
            logger,
            secrets,
            transport,
            approvals: ApprovalCoordinator::new(),
            cancel_tx,
        })
    }

    /// Creates an isolated engine for headless/smoke tests.
    pub fn with_components(
        paths: AppPaths,
        db: StorageDb,
        secrets: Arc<dyn SecretStore>,
        transport: Arc<dyn LlmTransport>,
    ) -> Self {
        let catalog = load_catalog(&paths);
        let redactor = SecretRedactor::new();
        let logger = RedactedFileLogger::new(&paths, redactor.clone()).ok();
        let (cancel_tx, _) = watch::channel(false);

        Self {
            paths,
            db,
            catalog,
            router: ComboRouter::new(),
            sessions: HashMap::new(),
            estimator: TokenEstimator::new(),
            redactor,
            logger,
            secrets,
            transport,
            approvals: ApprovalCoordinator::new(),
            cancel_tx,
        }
    }

    pub fn catalog(&self) -> &CatalogDocument {
        &self.catalog
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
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
            "agent.emergency_stop" => {
                let _ = self.cancel_tx.send(true);
                let cancelled_approvals = self.approvals.cancel_all();
                self.log("WARN", "Emergency stop triggered by user");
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
                let _ = save_draft(&self.db, thread_id, content, now_ms);
            }
            "secret.set" => {
                if let (Some(key), Some(val)) = (
                    cmd.args.get("key").and_then(|v| v.as_str()),
                    cmd.args.get("value").and_then(|v| v.as_str()),
                ) {
                    self.redactor.register_secret(val);
                    match self.secrets.set_secret(key, val) {
                        Ok(()) => {
                            let _ = event_tx
                                .send(UiEvent::Notice {
                                    message: format!("Secret stored in OS keyring for `{key}`"),
                                })
                                .await;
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

                let combo_id = cmd
                    .args
                    .get("combo_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("tier1-free");
                let combo = self
                    .catalog
                    .default_combos
                    .iter()
                    .find(|c| c.id == combo_id)
                    .cloned()
                    .unwrap_or_else(ComboConfig::default);

                let est_tokens = self.estimator.estimate_text(&prompt);
                let session = ensure_session_in(&mut self.sessions, &self.db, &thread_id);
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

                let result = execute_combo_turn(ExecutionContext {
                    transport: &self.transport,
                    router: &mut self.router,
                    combo: &combo,
                    session,
                    estimator: &mut self.estimator,
                    secrets: self.secrets.as_ref(),
                    redactor: &self.redactor,
                    thread_id: &thread_id,
                    requirements: &req,
                    event_tx: Some(event_tx),
                    cancel_rx: &mut cancel_rx,
                })
                .await;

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
                        let msg = self.redactor.redact(&format!("{err:?}"));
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
}

fn ensure_session_in<'a>(
    sessions: &'a mut HashMap<String, CirSession>,
    db: &StorageDb,
    thread_id: &str,
) -> &'a mut CirSession {
    sessions.entry(thread_id.to_string()).or_insert_with(|| {
        let _ = db.upsert_thread(thread_id, "default", thread_id, "build", 0);
        CirSession::new(
            format!("sess-{thread_id}"),
            SessionProfile {
                provider_id: String::from("ai_studio"),
                model_id: String::from("gemini-2.5-flash"),
                account_id: String::from("default"),
                work_mode: WorkMode::Build,
                reasoning_effort: None,
            },
        )
    })
}
