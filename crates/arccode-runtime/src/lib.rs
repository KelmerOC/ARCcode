//! Execution runtime for ARCcode.
//!
//! Coordinates background work and communicates with `arccode-ui` over
//! in-process `tokio::sync::mpsc` channels (`ADR-005`). OS-specific primitives
//! are confined strictly inside [`platform`].

pub mod approval;
pub mod catalog;
pub mod cli_adapters;
pub mod discovery;
pub mod engine;
pub mod executor;
pub mod herdr_bridge;
pub mod mediator;
pub mod native_agent;
pub mod platform;
pub mod providers;
pub mod proxy_axum;
pub mod pty;
pub mod safe_exec;
pub mod secret_redactor;
pub mod sse_parser;
pub mod tokens;

use arccode_core::{CommandInvocation, UiEvent};
use tokio::sync::mpsc;

/// Bidirectional in-process channel endpoints connecting UI and runtime.
pub struct RuntimeChannelPair {
    /// Sender used by `arccode-ui` to dispatch commands.
    pub command_tx: mpsc::Sender<CommandInvocation>,
    /// Receiver consumed by `arccode-runtime` to process commands.
    pub command_rx: mpsc::Receiver<CommandInvocation>,
    /// Sender used by `arccode-runtime` to emit UI events.
    pub event_tx: mpsc::Sender<UiEvent>,
    /// Receiver consumed by `arccode-ui` to render state updates.
    pub event_rx: mpsc::Receiver<UiEvent>,
}

/// Allocates a bounded `tokio::sync::mpsc` channel pair for single-process
/// UI ↔ Runtime communication.
pub fn create_channel_pair(capacity: usize) -> RuntimeChannelPair {
    let bounded = capacity.max(1);
    let (command_tx, command_rx) = mpsc::channel(bounded);
    let (event_tx, event_rx) = mpsc::channel(bounded);

    RuntimeChannelPair {
        command_tx,
        command_rx,
        event_tx,
        event_rx,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use arccode_core::CommandId;
    use arccode_core::cir::{CirSession, ContentBlock, Role, SessionProfile};
    use arccode_core::commands::WorkMode;
    use arccode_core::context_trim::{CompactionPolicy, apply_compaction_with_real_eviction};
    use arccode_core::guard::{ModelCapabilities, TurnRequirements};
    use arccode_core::router::{
        CandidateKey, ComboCandidate, ComboConfig, ComboRouter, HttpFailureKind, TimeoutConfig,
    };
    use arccode_storage::AppPaths;
    use arccode_storage::secrets::{InMemorySecretStore, SecretStore};
    use tokio::sync::watch;

    use crate::approval::{ApprovalCoordinator, ApprovalDecision, ApprovalError};
    use crate::catalog::embedded_default_catalog;
    use crate::executor::{ExecutionContext, ExecutorError, execute_combo_turn};
    use crate::providers::{LlmRequest, LlmTransport, StreamBoxFuture, StreamChunk};
    use crate::safe_exec::run_safe_command;
    use crate::secret_redactor::{RedactedFileLogger, SecretRedactor};
    use crate::sse_parser::{SseItem, SseParser, inspect_sse_json_error};
    use crate::tokens::TokenEstimator;

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "arccode_runtime_test_{prefix}_{}_{}",
                std::process::id(),
                nanos
            ));
            fs::create_dir_all(&path).expect("mkdir");
            Self { path }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    enum MockStep {
        Immediate429 { retry_after_secs: u64 },
        HangTtft,
        StreamEmbedded200Error,
        StreamOk(String),
    }

    struct MockTransport {
        calls: AtomicUsize,
        steps: Vec<MockStep>,
        seen_session_ids: std::sync::Mutex<Vec<String>>,
    }

    impl MockTransport {
        fn new(steps: Vec<MockStep>) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                steps,
                seen_session_ids: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    impl LlmTransport for MockTransport {
        fn send_stream<'a>(&'a self, request: &'a LlmRequest) -> StreamBoxFuture<'a> {
            Box::pin(async move {
                self.seen_session_ids
                    .lock()
                    .expect("lock")
                    .push(request.session_id.clone());
                let idx = self.calls.fetch_add(1, Ordering::SeqCst);
                let step = self.steps.get(idx).unwrap_or(&MockStep::HangTtft);

                match step {
                    MockStep::Immediate429 { retry_after_secs } => {
                        Err(HttpFailureKind::RateLimited429 {
                            retry_after_secs: Some(*retry_after_secs),
                        })
                    }
                    MockStep::HangTtft => {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        let (_tx, rx) = mpsc::channel(1);
                        Ok(rx)
                    }
                    MockStep::StreamEmbedded200Error => {
                        let (tx, rx) = mpsc::channel(4);
                        let _ = tx
                            .send(Err(HttpFailureKind::EmbeddedErrorIn200 {
                                code: String::from("upstream_overload"),
                                message: String::from("Overloaded inside 200 OK"),
                            }))
                            .await;
                        Ok(rx)
                    }
                    MockStep::StreamOk(answer) => {
                        let (tx, rx) = mpsc::channel(8);
                        let _ = tx.send(Ok(StreamChunk::Keepalive)).await;
                        let _ = tx
                            .send(Ok(StreamChunk::ReasoningDelta(String::from("checking..."))))
                            .await;
                        let _ = tx.send(Ok(StreamChunk::TextDelta(answer.clone()))).await;
                        let _ = tx
                            .send(Ok(StreamChunk::Usage {
                                prompt_tokens: 40,
                                completion_tokens: 10,
                            }))
                            .await;
                        let _ = tx.send(Ok(StreamChunk::Done)).await;
                        Ok(rx)
                    }
                }
            })
        }
    }

    fn test_combo() -> ComboConfig {
        let caps = ModelCapabilities {
            max_context_tokens: 32_000,
            effective_tpm_cap: None,
            supports_tools: true,
            supports_json_schema: true,
            supports_vision: false,
        };
        ComboConfig {
            id: String::from("test-combo"),
            name: String::from("Test Combo"),
            candidates: vec![
                ComboCandidate {
                    key: CandidateKey {
                        provider_id: String::from("cerebras"),
                        model_id: String::from("qwen-3-32b"),
                        account_id: String::from("acc1"),
                    },
                    tier: 1,
                    weight: 100,
                    capabilities: caps.clone(),
                },
                ComboCandidate {
                    key: CandidateKey {
                        provider_id: String::from("ai_studio"),
                        model_id: String::from("gemini-flash-latest"),
                        account_id: String::from("acc2"),
                    },
                    tier: 2,
                    weight: 90,
                    capabilities: caps.clone(),
                },
                ComboCandidate {
                    key: CandidateKey {
                        provider_id: String::from("openrouter"),
                        model_id: String::from("openrouter/free"),
                        account_id: String::from("acc3"),
                    },
                    tier: 3,
                    weight: 80,
                    capabilities: caps,
                },
            ],
            max_trusted_cooldown_secs: 60,
            timeouts: TimeoutConfig {
                ttft_ms: 40,
                chunk_idle_ms: 80,
                request_ms: 2_000,
            },
            ..Default::default()
        }
    }

    #[test]
    fn platform_capabilities_match_host_target() {
        let caps = platform::current_capabilities();
        #[cfg(windows)]
        {
            assert_eq!(caps.kind, platform::PlatformKind::Windows);
            assert_eq!(caps.process_creation_flags, 0x0800_0000);
            assert!(!caps.supports_posix_process_groups);
        }
        #[cfg(unix)]
        {
            assert!(caps.supports_posix_process_groups);
            assert_eq!(caps.process_creation_flags, 0);
        }
    }

    #[tokio::test]
    async fn channel_pair_transports_commands_and_events() {
        let mut channels = create_channel_pair(8);

        let cmd = CommandInvocation {
            id: CommandId::new("system.ping"),
            args: Default::default(),
        };
        channels
            .command_tx
            .send(cmd.clone())
            .await
            .expect("send command");
        let received_cmd = channels.command_rx.recv().await.expect("recv command");
        assert_eq!(received_cmd, cmd);

        let ev = UiEvent::Ready {
            app_version: String::from("0.1.0"),
        };
        channels.event_tx.send(ev.clone()).await.expect("send ev");
        let received_ev = channels.event_rx.recv().await.expect("recv ev");
        assert_eq!(received_ev, ev);
    }

    #[tokio::test]
    async fn combo_failover_429_and_ttft_timeout_preserve_cir_and_sticky_session_id() {
        let transport_impl = Arc::new(MockTransport::new(vec![
            MockStep::Immediate429 {
                retry_after_secs: 604_800,
            },
            MockStep::HangTtft,
            MockStep::StreamOk(String::from("Recovered answer from OpenRouter")),
        ]));
        let transport: Arc<dyn LlmTransport> = transport_impl.clone();

        let mut router = ComboRouter::new();
        let combo = test_combo();
        let mut session = CirSession::new(
            "sticky-session-abc",
            SessionProfile {
                provider_id: String::from("cerebras"),
                model_id: String::from("qwen-3-32b"),
                account_id: String::from("acc1"),
                work_mode: WorkMode::Build,
                reasoning_effort: None,
            },
        );
        session.push_message(
            Role::User,
            vec![ContentBlock::Text {
                text: String::from("Preserve my CIR turn"),
            }],
            10,
            false,
        );

        let mut estimator = TokenEstimator::new();
        let secrets = InMemorySecretStore::default();
        let redactor = SecretRedactor::new();
        let req = TurnRequirements {
            estimated_prompt_tokens: 50,
            needs_tools: true,
            needs_json_schema: false,
            needs_vision: false,
        };
        let (ev_tx, mut ev_rx) = mpsc::channel(16);
        let (_cancel_tx, mut cancel_rx) = watch::channel(false);

        let outcome = execute_combo_turn(ExecutionContext {
            transport: &transport,
            router: &mut router,
            combo: &combo,
            session: &mut session,
            estimator: &mut estimator,
            secrets: &secrets,
            paid_records: None,
            degraded_records: None,
            ollama_base_url: None,
            redactor: &redactor,
            thread_id: "t1",
            requirements: &req,
            tools: &[],
            event_tx: Some(&ev_tx),
            cancel_rx: &mut cancel_rx,
        })
        .await
        .expect("failover succeeds on 3rd candidate");

        assert_eq!(outcome.provider_id, "openrouter");
        assert_eq!(outcome.failovers_used, 2);
        assert_eq!(outcome.final_text, "Recovered answer from OpenRouter");
        assert_eq!(session.session_id, "sticky-session-abc");
        assert_eq!(session.messages.len(), 2);

        let seen = transport_impl.seen_session_ids.lock().expect("lock");
        assert_eq!(
            *seen,
            vec![
                "sticky-session-abc",
                "sticky-session-abc",
                "sticky-session-abc"
            ]
        );

        let mut failover_events = 0;
        while let Ok(ev) = ev_rx.try_recv() {
            if matches!(ev, UiEvent::FailoverNotice { .. }) {
                failover_events += 1;
            }
        }
        assert_eq!(failover_events, 2);
    }

    #[tokio::test]
    async fn http_499_cancellation_emits_zero_phantom_retries() {
        let transport_impl = Arc::new(MockTransport::new(vec![MockStep::HangTtft]));
        let transport: Arc<dyn LlmTransport> = transport_impl.clone();

        let mut router = ComboRouter::new();
        let combo = test_combo();
        let mut session = CirSession::new(
            "sticky-cancel",
            SessionProfile {
                provider_id: String::from("cerebras"),
                model_id: String::from("qwen-3-32b"),
                account_id: String::from("acc1"),
                work_mode: WorkMode::Build,
                reasoning_effort: None,
            },
        );
        let mut estimator = TokenEstimator::new();
        let secrets = InMemorySecretStore::default();
        let redactor = SecretRedactor::new();
        let req = TurnRequirements {
            estimated_prompt_tokens: 10,
            needs_tools: false,
            needs_json_schema: false,
            needs_vision: false,
        };
        let (cancel_tx, mut cancel_rx) = watch::channel(false);

        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let _ = cancel_tx.send(true);
        });

        let err = execute_combo_turn(ExecutionContext {
            transport: &transport,
            router: &mut router,
            combo: &combo,
            session: &mut session,
            estimator: &mut estimator,
            secrets: &secrets,
            paid_records: None,
            degraded_records: None,
            ollama_base_url: None,
            redactor: &redactor,
            thread_id: "t1",
            requirements: &req,
            tools: &[],
            event_tx: None,
            cancel_rx: &mut cancel_rx,
        })
        .await
        .expect_err("must abort cleanly on 499");

        assert_eq!(err, ExecutorError::Cancelled499);
        assert_eq!(transport_impl.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn embedded_http_200_error_triggers_failover_to_healthy_candidate() {
        let transport_impl = Arc::new(MockTransport::new(vec![
            MockStep::StreamEmbedded200Error,
            MockStep::StreamOk(String::from("Healthy fallback after embedded 200 error")),
        ]));
        let transport: Arc<dyn LlmTransport> = transport_impl;
        let mut router = ComboRouter::new();
        let combo = test_combo();
        let mut session = CirSession::new(
            "sticky-200-err",
            SessionProfile {
                provider_id: String::from("cerebras"),
                model_id: String::from("qwen-3-32b"),
                account_id: String::from("acc1"),
                work_mode: WorkMode::Build,
                reasoning_effort: None,
            },
        );
        let mut estimator = TokenEstimator::new();
        let secrets = InMemorySecretStore::default();
        let redactor = SecretRedactor::new();
        let req = TurnRequirements {
            estimated_prompt_tokens: 10,
            needs_tools: false,
            needs_json_schema: false,
            needs_vision: false,
        };
        let (_cancel_tx, mut cancel_rx) = watch::channel(false);

        let outcome = execute_combo_turn(ExecutionContext {
            transport: &transport,
            router: &mut router,
            combo: &combo,
            session: &mut session,
            estimator: &mut estimator,
            secrets: &secrets,
            paid_records: None,
            degraded_records: None,
            ollama_base_url: None,
            redactor: &redactor,
            thread_id: "t1",
            requirements: &req,
            tools: &[],
            event_tx: None,
            cancel_rx: &mut cancel_rx,
        })
        .await
        .expect("embedded 200 error fails over");
        assert_eq!(outcome.provider_id, "ai_studio");
        assert_eq!(outcome.failovers_used, 1);
    }

    #[test]
    fn sse_parser_reassembles_split_utf8_and_detects_keepalive_and_embedded_200_error() {
        let mut parser = SseParser::new();
        // Multi-byte UTF-8 "ó" = [0xC3, 0xB3] split right across two TCP chunks.
        let part1 = b": keepalive\ndata: {\"choices\":[{\"delta\":{\"content\":\"Hol\xC3";
        let part2 = b"\xB3n\"}}]}\n\n";

        let items1 = parser.push_bytes(part1);
        assert_eq!(items1, vec![SseItem::Keepalive]);

        let items2 = parser.push_bytes(part2);
        assert_eq!(items2.len(), 1);
        if let SseItem::Event { data, .. } = &items2[0] {
            assert!(data.contains("Holón"));
        } else {
            panic!("expected SSE Event");
        }

        let err_json = r#"{"error":{"code":"quota","message":"embedded 200 error"}}"#;
        assert!(inspect_sse_json_error(err_json).is_some());
    }

    #[test]
    fn secret_redactor_masks_keys_in_logs_and_json_with_zero_project_writes() {
        let user_project = TempDirGuard::new("user_project");
        let app_root = TempDirGuard::new("app_cache");
        let paths = AppPaths::from_root(&app_root.path);

        let redactor = SecretRedactor::new();
        let fake_key = "sk-or-v1-supersecret999999";
        redactor.register_secret(fake_key);

        let logger = RedactedFileLogger::new(&paths, redactor.clone()).expect("logger");
        logger
            .log_line(
                "INFO",
                &format!("Auth header Bearer {fake_key} and AIzaSyDummyKey123456"),
            )
            .expect("log");

        let log_contents = fs::read_to_string(logger.log_path()).expect("read log");
        assert!(!log_contents.contains(fake_key));
        assert!(!log_contents.contains("AIzaSyDummyKey123456"));
        assert!(log_contents.contains("[REDACTED]"));

        let redacted_json = redactor.redact_json(&serde_json::json!({
            "api_key": fake_key,
            "nested": { "header": "Bearer secret_inline_token_abc" }
        }));
        let dumped = serde_json::to_string(&redacted_json).expect("dump");
        assert!(!dumped.contains(fake_key));
        assert!(!dumped.contains("secret_inline_token_abc"));

        let entries: Vec<_> = fs::read_dir(&user_project.path).expect("read").collect();
        assert!(entries.is_empty());
    }

    #[test]
    fn safe_exec_runs_head_tail_trimming_outside_project_and_offline_catalog_loads() {
        let user_project = TempDirGuard::new("proj_clean");
        let app_root = TempDirGuard::new("app_logs");
        let paths = AppPaths::from_root(&app_root.path);
        let redactor = SecretRedactor::new();
        redactor.register_secret("sk-secret-line-token");

        #[cfg(windows)]
        let (prog, args): (&str, Vec<&str>) = (
            "cmd",
            vec![
                "/C",
                "for /L %i in (1,1,180) do @echo line_%i_sk-secret-line-token",
            ],
        );
        #[cfg(not(windows))]
        let (prog, args): (&str, Vec<&str>) = (
            "sh",
            vec![
                "-c",
                "i=1; while [ $i -le 180 ]; do echo line_${i}_sk-secret-line-token; i=$((i+1)); done",
            ],
        );

        let res = run_safe_command(&paths, &redactor, "safe-1", prog, &args, &user_project.path)
            .expect("run safe command");
        assert_eq!(res.exit_code, 0);
        assert!(res.trimmed.was_truncated);
        assert!(!res.trimmed.text.contains("sk-secret-line-token"));
        assert!(res.trimmed.text.contains("[REDACTED]"));

        let saved_log = res.redacted_full_log_path.expect("saved truncated log");
        assert!(saved_log.starts_with(&paths.cache_dir));
        let proj_entries: Vec<_> = fs::read_dir(&user_project.path).expect("read").collect();
        assert!(proj_entries.is_empty());

        let offline = embedded_default_catalog();
        assert!(offline.models.is_empty());
        assert!(!offline.default_combos.is_empty());
        assert!(offline.default_combos[0].candidates.is_empty());
    }

    #[tokio::test]
    async fn approval_coordinator_enforces_plan_mode_250ms_guard_and_cancels_orphan_oneshots() {
        let mut coord = ApprovalCoordinator::new();
        assert_eq!(
            coord
                .request_approval("r-plan", true, WorkMode::Plan, 1_000)
                .expect_err("Plan mode must deny writes"),
            ApprovalError::DeniedByPlanMode
        );

        let rx = coord
            .request_approval("r1", true, WorkMode::Build, 1_000)
            .expect("opened in Build mode");
        assert_eq!(coord.pending_count(), 1);

        // < 250ms rejected by dwell guard
        assert!(matches!(
            coord.decide(
                "r1",
                ApprovalDecision {
                    approved: true,
                    reason: None
                },
                1_100
            ),
            Err(ApprovalError::DwellGuardActive { .. })
        ));

        // Cancel all drops pending oneshot cleanly so receiver never hangs
        assert_eq!(coord.cancel_all(), 1);
        assert_eq!(coord.pending_count(), 0);
        assert!(rx.await.is_err());

        // Real compaction eviction integration check
        let mut session = CirSession::new(
            "s-evict",
            SessionProfile {
                provider_id: String::from("ai_studio"),
                model_id: String::from("gemini-flash-latest"),
                account_id: String::from("default"),
                work_mode: WorkMode::Build,
                reasoning_effort: None,
            },
        );
        for i in 0..7 {
            session.push_message(
                Role::Tool,
                vec![ContentBlock::ToolResult {
                    call_id: format!("c{i}"),
                    content: "DATA".repeat(500),
                    is_error: false,
                    evicted: false,
                }],
                500,
                false,
            );
        }
        let evicted =
            apply_compaction_with_real_eviction(&mut session, &CompactionPolicy::default());
        assert!(evicted >= 3);

        // SecretStore sanity
        let store = InMemorySecretStore::default();
        store
            .set_secret("provider.cerebras", "csk-test")
            .expect("set");
        assert_eq!(
            store
                .get_secret("provider.cerebras")
                .expect("get")
                .as_deref(),
            Some("csk-test")
        );
    }

    #[tokio::test]
    async fn paid_only_quota_zero_self_heals_in_sqlite_without_disabling_account() {
        use arccode_core::model_discovery::{
            ModelPricingTier, PROVIDER_AI_STUDIO, key_fingerprint,
        };
        use arccode_storage::db::StorageDb;
        use arccode_storage::model_cache::{
            DEFAULT_CACHE_TTL_MS, load_provider_catalog, save_provider_catalog,
        };

        struct PaidThenFreeTransport {
            seen_models: std::sync::Mutex<Vec<String>>,
        }

        impl LlmTransport for PaidThenFreeTransport {
            fn send_stream<'a>(&'a self, request: &'a LlmRequest) -> StreamBoxFuture<'a> {
                Box::pin(async move {
                    self.seen_models
                        .lock()
                        .expect("lock")
                        .push(request.model_id.clone());
                    if request.model_id == "gemini-4-carbon" {
                        return Err(crate::providers::classify_http_status(
                            429,
                            None,
                            r#"{"error":{"code":429,"message":"limit: 0 for free tier on gemini-4-carbon"}}"#,
                        ));
                    }
                    let (tx, rx) = mpsc::channel(4);
                    let _ = tx
                        .send(Ok(StreamChunk::TextDelta(String::from(
                            "OK from flash-latest",
                        ))))
                        .await;
                    let _ = tx.send(Ok(StreamChunk::Done)).await;
                    Ok(rx)
                })
            }
        }

        let db = StorageDb::open_in_memory().expect("sqlite");
        let initial_models = vec![
            arccode_core::model_discovery::DiscoveredModel {
                provider_id: String::from(PROVIDER_AI_STUDIO),
                model_id: String::from("gemini-4-carbon"),
                display_name: String::from("Gemini 4 Carbon"),
                pricing: ModelPricingTier::FreeCandidate,
                modality: arccode_core::model_discovery::ModelModality::ChatCode,
                is_auto_alias: false,
                is_legacy_or_snapshot: false,
                capabilities: ModelCapabilities {
                    max_context_tokens: 2_000_000,
                    effective_tpm_cap: None,
                    supports_tools: true,
                    supports_json_schema: true,
                    supports_vision: true,
                },
                max_output_tokens: None,
                input_cost_per_m: 0.0,
                output_cost_per_m: 0.0,
                verified_free: false,
                paid_override_reason: None,
                probe_failure_reason: None,
            },
            arccode_core::model_discovery::DiscoveredModel {
                provider_id: String::from(PROVIDER_AI_STUDIO),
                model_id: String::from("gemini-flash-latest"),
                display_name: String::from("Gemini Flash Latest"),
                pricing: ModelPricingTier::FreeCandidate,
                modality: arccode_core::model_discovery::ModelModality::ChatCode,
                is_auto_alias: true,
                is_legacy_or_snapshot: false,
                capabilities: ModelCapabilities {
                    max_context_tokens: 1_000_000,
                    effective_tpm_cap: None,
                    supports_tools: true,
                    supports_json_schema: true,
                    supports_vision: true,
                },
                max_output_tokens: None,
                input_cost_per_m: 0.0,
                output_cost_per_m: 0.0,
                verified_free: false,
                paid_override_reason: None,
                probe_failure_reason: None,
            },
        ];
        save_provider_catalog(
            &db,
            PROVIDER_AI_STUDIO,
            &initial_models,
            10_000,
            arccode_core::model_discovery::CatalogSource::Live,
        )
        .expect("save cache");

        let secrets = InMemorySecretStore::default();
        secrets
            .set_secret("provider.ai_studio", "AIzaFreeKeyTest")
            .expect("set key");

        let transport_impl = Arc::new(PaidThenFreeTransport {
            seen_models: std::sync::Mutex::new(Vec::new()),
        });
        let transport: Arc<dyn LlmTransport> = transport_impl.clone();

        let combo = ComboConfig {
            candidates: vec![
                ComboCandidate {
                    key: CandidateKey {
                        provider_id: String::from(PROVIDER_AI_STUDIO),
                        model_id: String::from("gemini-4-carbon"),
                        account_id: String::from("default"),
                    },
                    tier: 1,
                    weight: 100,
                    capabilities: initial_models[0].capabilities.clone(),
                },
                ComboCandidate {
                    key: CandidateKey {
                        provider_id: String::from(PROVIDER_AI_STUDIO),
                        model_id: String::from("gemini-flash-latest"),
                        account_id: String::from("default"),
                    },
                    tier: 2,
                    weight: 90,
                    capabilities: initial_models[1].capabilities.clone(),
                },
            ],
            ..Default::default()
        };

        let mut router = ComboRouter::new();
        let mut session = CirSession::new(
            "s-heal",
            SessionProfile {
                provider_id: String::from(PROVIDER_AI_STUDIO),
                model_id: String::from("gemini-4-carbon"),
                account_id: String::from("default"),
                work_mode: WorkMode::Build,
                reasoning_effort: None,
            },
        );
        let mut estimator = TokenEstimator::new();
        let redactor = SecretRedactor::new();
        let req = TurnRequirements {
            estimated_prompt_tokens: 10,
            needs_tools: true,
            needs_json_schema: false,
            needs_vision: false,
        };
        let (ev_tx, mut ev_rx) = mpsc::channel(16);
        let (_cancel_tx, mut cancel_rx) = watch::channel(false);

        let mut paid_records = Vec::new();
        let outcome = execute_combo_turn(ExecutionContext {
            transport: &transport,
            router: &mut router,
            combo: &combo,
            session: &mut session,
            estimator: &mut estimator,
            secrets: &secrets,
            paid_records: Some(&mut paid_records),
            degraded_records: None,
            ollama_base_url: None,
            redactor: &redactor,
            thread_id: "t-heal",
            requirements: &req,
            tools: &[],
            event_tx: Some(&ev_tx),
            cancel_rx: &mut cancel_rx,
        })
        .await
        .expect("self-heals to gemini-flash-latest on same API key");

        for rec in &paid_records {
            arccode_storage::model_cache::mark_model_paid_only(
                &db,
                &rec.provider_id,
                &rec.model_id,
                &rec.key_fingerprint,
                &rec.reason,
                rec.marked_at_ms,
            )
            .expect("persist paid override");
        }

        assert_eq!(outcome.model_id, "gemini-flash-latest");
        assert!(!router.is_account_disabled(PROVIDER_AI_STUDIO, "default"));

        // Second turn skips `gemini-4-carbon` immediately without trying it again.
        let outcome2 = execute_combo_turn(ExecutionContext {
            transport: &transport,
            router: &mut router,
            combo: &combo,
            session: &mut session,
            estimator: &mut estimator,
            secrets: &secrets,
            paid_records: None,
            degraded_records: None,
            ollama_base_url: None,
            redactor: &redactor,
            thread_id: "t-heal",
            requirements: &req,
            tools: &[],
            event_tx: None,
            cancel_rx: &mut cancel_rx,
        })
        .await
        .expect("second turn goes directly to gemini-flash-latest");
        assert_eq!(outcome2.model_id, "gemini-flash-latest");

        let seen = transport_impl.seen_models.lock().expect("lock");
        assert_eq!(
            *seen,
            vec![
                "gemini-4-carbon",
                "gemini-flash-latest",
                "gemini-flash-latest"
            ]
        );

        let mut saw_marked_paid_event = false;
        while let Ok(ev) = ev_rx.try_recv() {
            if matches!(
                ev,
                UiEvent::ModelMarkedPaidOnly { ref model_id, .. } if model_id == "gemini-4-carbon"
            ) {
                saw_marked_paid_event = true;
            }
        }
        assert!(saw_marked_paid_event);

        // Persisted in SQLite for that key fingerprint.
        let fp = key_fingerprint(Some("AIzaFreeKeyTest"));
        let cached =
            load_provider_catalog(&db, PROVIDER_AI_STUDIO, &fp, 15_000, DEFAULT_CACHE_TTL_MS)
                .expect("load")
                .expect("cached");
        let carbon = cached
            .models
            .iter()
            .find(|m| m.model_id == "gemini-4-carbon")
            .expect("carbon");
        assert_eq!(carbon.pricing, ModelPricingTier::PaidOnly);
    }

    #[tokio::test]
    async fn discovery_cascade_uses_live_then_sqlite_cache_with_zero_phantom_models() {
        use arccode_core::model_discovery::{
            CatalogSource, DiscoveredModel, ModelModality, ModelPricingTier, PROVIDER_AI_STUDIO,
            PROVIDER_CEREBRAS, PROVIDER_OLLAMA, PROVIDER_OPENROUTER,
        };
        use arccode_storage::db::StorageDb;
        use arccode_storage::model_cache::DEFAULT_CACHE_TTL_MS;

        use crate::discovery::{
            DiscoveryBoxFuture, ModelDiscoveryFetcher, resolve_provider_catalog,
        };
        use crate::engine::RuntimeEngine;

        struct MockFetcher {
            calls: AtomicUsize,
            fail_next: std::sync::atomic::AtomicBool,
        }

        impl ModelDiscoveryFetcher for MockFetcher {
            fn fetch_models<'a>(
                &'a self,
                provider_id: &'a str,
                _api_key: Option<&'a str>,
                _base_url: Option<&'a str>,
            ) -> DiscoveryBoxFuture<'a> {
                Box::pin(async move {
                    self.calls.fetch_add(1, Ordering::SeqCst);
                    if self.fail_next.load(Ordering::SeqCst) {
                        if provider_id == PROVIDER_OLLAMA {
                            return Err(String::from("Ollama no detectado en este equipo"));
                        }
                        return Err(String::from("offline network error"));
                    }
                    Ok(vec![DiscoveredModel {
                        provider_id: provider_id.to_string(),
                        model_id: String::from("qwen/qwen3-coder:free"),
                        display_name: String::from("Qwen 3 Coder Free"),
                        pricing: ModelPricingTier::FreeConfirmed,
                        modality: ModelModality::ChatCode,
                        is_auto_alias: false,
                        is_legacy_or_snapshot: false,
                        capabilities: ModelCapabilities {
                            max_context_tokens: 262_144,
                            effective_tpm_cap: None,
                            supports_tools: true,
                            supports_json_schema: true,
                            supports_vision: false,
                        },
                        max_output_tokens: None,
                        input_cost_per_m: 0.0,
                        output_cost_per_m: 0.0,
                        verified_free: true,
                        paid_override_reason: None,
                        probe_failure_reason: None,
                    }])
                })
            }
        }

        // 1. Empty SQLite + network failure -> Empty (0 phantom models).
        let empty_db = StorageDb::open_in_memory().expect("db");
        let offline_fetcher = MockFetcher {
            calls: AtomicUsize::new(0),
            fail_next: std::sync::atomic::AtomicBool::new(true),
        };
        let empty_snap = resolve_provider_catalog(
            &empty_db,
            &offline_fetcher,
            PROVIDER_OPENROUTER,
            None,
            None,
            1_000,
            DEFAULT_CACHE_TTL_MS,
            false,
        )
        .await;
        assert_eq!(empty_snap.source, CatalogSource::Empty);
        assert!(empty_snap.models.is_empty());
        assert!(empty_snap.last_error.is_some());

        // 1b. AI Studio & Cerebras without API key -> 0 models + clear Spanish prompt, 0 network calls.
        let ai_no_key = resolve_provider_catalog(
            &empty_db,
            &offline_fetcher,
            PROVIDER_AI_STUDIO,
            None,
            None,
            1_000,
            DEFAULT_CACHE_TTL_MS,
            false,
        )
        .await;
        assert_eq!(ai_no_key.source, CatalogSource::Empty);
        assert!(ai_no_key.models.is_empty());
        assert!(
            ai_no_key
                .last_error
                .as_deref()
                .unwrap_or("")
                .contains("API key")
        );

        let cerebras_no_key = resolve_provider_catalog(
            &empty_db,
            &offline_fetcher,
            PROVIDER_CEREBRAS,
            None,
            None,
            1_000,
            DEFAULT_CACHE_TTL_MS,
            false,
        )
        .await;
        assert_eq!(cerebras_no_key.source, CatalogSource::Empty);
        assert!(cerebras_no_key.models.is_empty());

        // 1c. Unreachable Ollama -> 0 models + "Ollama no detectado en este equipo".
        let ollama_missing = resolve_provider_catalog(
            &empty_db,
            &offline_fetcher,
            PROVIDER_OLLAMA,
            None,
            None,
            1_000,
            DEFAULT_CACHE_TTL_MS,
            false,
        )
        .await;
        assert_eq!(ollama_missing.source, CatalogSource::Empty);
        assert!(ollama_missing.models.is_empty());
        assert_eq!(
            ollama_missing.last_error.as_deref(),
            Some("Ollama no detectado en este equipo")
        );

        // 2. Live discovery succeeds and writes SQLite cache.
        offline_fetcher.fail_next.store(false, Ordering::SeqCst);
        let live_snap = resolve_provider_catalog(
            &empty_db,
            &offline_fetcher,
            PROVIDER_OPENROUTER,
            Some("sk-or-test"),
            None,
            2_000,
            DEFAULT_CACHE_TTL_MS,
            false,
        )
        .await;
        assert_eq!(live_snap.source, CatalogSource::Live);
        assert_eq!(live_snap.models[0].model_id, "qwen/qwen3-coder:free");
        let calls_after_live = offline_fetcher.calls.load(Ordering::SeqCst);

        // 3. Within TTL -> returns SqliteCache with ZERO extra network calls.
        let cached_snap = resolve_provider_catalog(
            &empty_db,
            &offline_fetcher,
            PROVIDER_OPENROUTER,
            Some("sk-or-test"),
            None,
            5_000,
            DEFAULT_CACHE_TTL_MS,
            false,
        )
        .await;
        assert_eq!(cached_snap.source, CatalogSource::SqliteCache);
        assert_eq!(
            offline_fetcher.calls.load(Ordering::SeqCst),
            calls_after_live
        );

        // 4. Stale cache + offline error -> falls back to last SQLite cache of real models.
        offline_fetcher.fail_next.store(true, Ordering::SeqCst);
        let stale_offline_snap = resolve_provider_catalog(
            &empty_db,
            &offline_fetcher,
            PROVIDER_OPENROUTER,
            Some("sk-or-test"),
            None,
            2_000 + DEFAULT_CACHE_TTL_MS + 10,
            DEFAULT_CACHE_TTL_MS,
            false,
        )
        .await;
        assert_eq!(stale_offline_snap.source, CatalogSource::SqliteCache);
        assert!(stale_offline_snap.last_error.is_some());
        assert_eq!(
            stale_offline_snap.models[0].model_id,
            "qwen/qwen3-coder:free"
        );

        // 5. RuntimeEngine without configured keys emits clean Spanish ErrorOccurred (never raw `Failed(...)`).
        let app_root = TempDirGuard::new("no_keys_engine");
        let paths = AppPaths::from_root(&app_root.path);
        let db = StorageDb::open_in_memory().expect("mem db");
        let secrets = Arc::new(InMemorySecretStore::default());
        let transport: Arc<dyn LlmTransport> = Arc::new(MockTransport::new(vec![]));
        let fetcher: Arc<dyn ModelDiscoveryFetcher> = Arc::new(MockFetcher {
            calls: AtomicUsize::new(0),
            fail_next: std::sync::atomic::AtomicBool::new(true),
        });
        let mut engine =
            RuntimeEngine::with_components_and_fetcher(paths, db, secrets, transport, fetcher);
        assert!(engine.catalog().default_combos[0].candidates.is_empty());

        let (ev_tx, mut ev_rx) = mpsc::channel(8);
        engine
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("chat.send"),
                    args: serde_json::json!({
                        "thread_id": "t1",
                        "prompt": "hola",
                        "combo_id": "tier1-free"
                    }),
                },
                &ev_tx,
            )
            .await;

        let ev = ev_rx.recv().await.expect("error event emitted immediately");
        match ev {
            UiEvent::ErrorOccurred { message, .. } => {
                assert!(!message.contains("Failed("));
                assert!(!message.contains("No healthy candidate"));
                assert!(message.contains("Ajustes"));
            }
            other => panic!("expected ErrorOccurred, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn ai_studio_probe_verifies_free_models_and_hides_paid_per_key() {
        use arccode_core::model_discovery::{
            ModelFilterOptions, ModelPricingTier, ModelProbeStatus, PROVIDER_AI_STUDIO,
            filter_models, parse_ai_studio_models,
        };
        use arccode_storage::db::StorageDb;

        use crate::discovery::{DiscoveryBoxFuture, ModelDiscoveryFetcher, ProbeBoxFuture};
        use crate::engine::RuntimeEngine;

        struct ProbeFetcher {
            probed: std::sync::Mutex<Vec<String>>,
        }

        impl ModelDiscoveryFetcher for ProbeFetcher {
            fn fetch_models<'a>(
                &'a self,
                provider_id: &'a str,
                _api_key: Option<&'a str>,
                _base_url: Option<&'a str>,
            ) -> DiscoveryBoxFuture<'a> {
                Box::pin(async move {
                    if provider_id == PROVIDER_AI_STUDIO {
                        let payload = serde_json::json!({
                            "models": [
                                { "name": "models/gemini-flash-latest", "supportedGenerationMethods": ["generateContent"] },
                                { "name": "models/gemini-3.8-flash", "supportedGenerationMethods": ["generateContent"] },
                                { "name": "models/gemini-4-carbon", "supportedGenerationMethods": ["generateContent"] },
                                { "name": "models/gemini-2.5-flash", "supportedGenerationMethods": ["generateContent"] },
                                { "name": "models/nano-banana-pro", "supportedGenerationMethods": ["generateContent"] }
                            ]
                        });
                        return Ok(parse_ai_studio_models(&payload));
                    }
                    Ok(Vec::new())
                })
            }

            fn probe_model_free_tier<'a>(
                &'a self,
                _provider_id: &'a str,
                model_id: &'a str,
                _api_key: Option<&'a str>,
                _base_url: Option<&'a str>,
            ) -> ProbeBoxFuture<'a> {
                Box::pin(async move {
                    self.probed.lock().expect("lock").push(model_id.to_string());
                    if model_id == "gemini-4-carbon" {
                        ModelProbeStatus::PaidOnly {
                            reason: String::from("limit: 0 free tier"),
                        }
                    } else {
                        ModelProbeStatus::VerifiedFree
                    }
                })
            }
        }

        let app_root = TempDirGuard::new("probe_ai_studio");
        let paths = AppPaths::from_root(&app_root.path);
        let db = StorageDb::open_in_memory().expect("mem db");
        let secrets = Arc::new(InMemorySecretStore::default());
        let transport: Arc<dyn LlmTransport> = Arc::new(MockTransport::new(vec![]));
        let fetcher_impl = Arc::new(ProbeFetcher {
            probed: std::sync::Mutex::new(Vec::new()),
        });
        let fetcher: Arc<dyn ModelDiscoveryFetcher> = fetcher_impl.clone();

        let mut engine =
            RuntimeEngine::with_components_and_fetcher(paths, db, secrets, transport, fetcher);
        engine.set_probe_delay_ms(0);

        let (ev_tx, mut ev_rx) = mpsc::channel(32);
        engine
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("secret.set"),
                    args: serde_json::json!({
                        "provider_id": PROVIDER_AI_STUDIO,
                        "key": "provider.ai_studio",
                        "value": "AIzaRealKeyTest"
                    }),
                },
                &ev_tx,
            )
            .await;

        // Only filtered current chat/code models are probed (never gemini-2.5 or nano-banana).
        let probed: std::collections::BTreeSet<String> = fetcher_impl
            .probed
            .lock()
            .expect("lock")
            .iter()
            .cloned()
            .collect();
        let expected: std::collections::BTreeSet<String> =
            ["gemini-flash-latest", "gemini-4-carbon", "gemini-3.8-flash"]
                .into_iter()
                .map(String::from)
                .collect();
        assert_eq!(probed, expected);

        let snap = engine.snapshot_for(PROVIDER_AI_STUDIO).expect("snapshot");
        let free_only = filter_models(&snap.models, &ModelFilterOptions::default());
        assert_eq!(free_only.len(), 2);
        assert_eq!(free_only[0].model_id, "gemini-flash-latest");
        assert_eq!(free_only[0].pricing, ModelPricingTier::FreeConfirmed);
        assert!(free_only[0].verified_free);
        assert_eq!(free_only[1].model_id, "gemini-3.8-flash");
        assert_eq!(free_only[1].pricing, ModelPricingTier::FreeConfirmed);
        assert!(!free_only.iter().any(|m| m.model_id == "gemini-4-carbon"));

        let mut saw_verify_done = false;
        while let Ok(ev) = ev_rx.try_recv() {
            if matches!(
                ev,
                UiEvent::FreeVerificationStatus {
                    in_progress: false,
                    verified_free: 2,
                    marked_paid: 1,
                    ..
                }
            ) {
                saw_verify_done = true;
            }
        }
        assert!(saw_verify_done);
    }

    #[tokio::test]
    async fn consecutive_direct_model_sends_work_and_429_reports_exact_cause() {
        use arccode_storage::db::StorageDb;

        use crate::discovery::{DiscoveryBoxFuture, ModelDiscoveryFetcher};
        use crate::engine::RuntimeEngine;

        struct EmptyFetcher;
        impl ModelDiscoveryFetcher for EmptyFetcher {
            fn fetch_models<'a>(
                &'a self,
                _provider_id: &'a str,
                _api_key: Option<&'a str>,
                _base_url: Option<&'a str>,
            ) -> DiscoveryBoxFuture<'a> {
                Box::pin(async { Ok(Vec::new()) })
            }
        }

        let app_root = TempDirGuard::new("consec_openrouter");
        let paths = AppPaths::from_root(&app_root.path);
        let db = StorageDb::open_in_memory().expect("mem db");
        let secrets = Arc::new(InMemorySecretStore::default());
        secrets
            .set_secret("provider.openrouter", "sk-or-v1-test")
            .expect("set key");

        let transport: Arc<dyn LlmTransport> = Arc::new(MockTransport::new(vec![
            MockStep::StreamOk(String::from("Respuesta 1")),
            MockStep::StreamOk(String::from("Respuesta 2")),
            MockStep::Immediate429 {
                retry_after_secs: 12,
            },
        ]));
        let fetcher: Arc<dyn ModelDiscoveryFetcher> = Arc::new(EmptyFetcher);

        let mut engine =
            RuntimeEngine::with_components_and_fetcher(paths, db, secrets, transport, fetcher);
        let (ev_tx, mut ev_rx) = mpsc::channel(32);

        let send_hola = || CommandInvocation {
            id: CommandId::new("chat.send"),
            args: serde_json::json!({
                "thread_id": "t-or",
                "prompt": "Hola",
                "provider_id": "openrouter",
                "model_id": "meta/muse-ember-1.1:free",
                "combo_id": "openrouter/meta/muse-ember-1.1:free"
            }),
        };

        // Turn 1 -> OK
        engine.handle_command(send_hola(), &ev_tx).await;
        let mut texts = Vec::new();
        while let Ok(ev) = ev_rx.try_recv() {
            if let UiEvent::TurnCompleted { final_text, .. } = ev {
                texts.push(final_text);
            }
        }
        assert_eq!(texts, vec!["Respuesta 1"]);

        // Turn 2 -> OK consecutively
        engine.handle_command(send_hola(), &ev_tx).await;
        while let Ok(ev) = ev_rx.try_recv() {
            if let UiEvent::TurnCompleted { final_text, .. } = ev {
                texts.push(final_text);
            }
        }
        assert_eq!(texts, vec!["Respuesta 1", "Respuesta 2"]);

        // Turn 3 -> 429 must report exact 429 + model name, NEVER "Ningún proveedor configurado..."
        engine.handle_command(send_hola(), &ev_tx).await;
        let mut err_msg = None;
        while let Ok(ev) = ev_rx.try_recv() {
            if let UiEvent::ErrorOccurred { message, .. } = ev {
                err_msg = Some(message);
            }
        }
        let msg = err_msg.expect("ErrorOccurred emitted");
        assert!(!msg.contains("Ningún proveedor configurado"), "got: {msg}");
        assert!(msg.contains("429"), "got: {msg}");
        assert!(msg.contains("meta/muse-ember-1.1:free"), "got: {msg}");
    }

    #[tokio::test]
    async fn openrouter_probe_timeout_20s_degrades_model_to_bottom_with_red_x() {
        use arccode_core::model_discovery::{
            ModelProbeStatus, PROVIDER_OPENROUTER, parse_openrouter_models,
        };
        use arccode_storage::db::StorageDb;

        use crate::discovery::{DiscoveryBoxFuture, ModelDiscoveryFetcher, ProbeBoxFuture};
        use crate::engine::RuntimeEngine;

        struct TimeoutFetcher;
        impl ModelDiscoveryFetcher for TimeoutFetcher {
            fn fetch_models<'a>(
                &'a self,
                provider_id: &'a str,
                _api_key: Option<&'a str>,
                _base_url: Option<&'a str>,
            ) -> DiscoveryBoxFuture<'a> {
                Box::pin(async move {
                    if provider_id == PROVIDER_OPENROUTER {
                        let payload = serde_json::json!({
                            "data": [
                                {
                                    "id": "slow/timeout-model:free",
                                    "name": "Slow Timeout Model",
                                    "context_length": 128000,
                                    "pricing": { "prompt": "0", "completion": "0" }
                                },
                                {
                                    "id": "fast/healthy-model:free",
                                    "name": "Fast Healthy Model",
                                    "context_length": 128000,
                                    "pricing": { "prompt": "0", "completion": "0" }
                                }
                            ]
                        });
                        return Ok(parse_openrouter_models(&payload));
                    }
                    Ok(Vec::new())
                })
            }

            fn probe_model_free_tier<'a>(
                &'a self,
                _provider_id: &'a str,
                model_id: &'a str,
                _api_key: Option<&'a str>,
                _base_url: Option<&'a str>,
            ) -> ProbeBoxFuture<'a> {
                Box::pin(async move {
                    if model_id == "slow/timeout-model:free" {
                        ModelProbeStatus::Degraded {
                            short_tag: String::from("Timeout 20s"),
                            reason: String::from("La sonda excedió 20 segundos sin respuesta."),
                        }
                    } else {
                        ModelProbeStatus::VerifiedFree
                    }
                })
            }
        }

        let app_root = TempDirGuard::new("or_timeout_20s");
        let paths = AppPaths::from_root(&app_root.path);
        let db = StorageDb::open_in_memory().expect("mem db");
        let secrets = Arc::new(InMemorySecretStore::default());
        let transport: Arc<dyn LlmTransport> = Arc::new(MockTransport::new(vec![]));
        let fetcher: Arc<dyn ModelDiscoveryFetcher> = Arc::new(TimeoutFetcher);

        let mut engine =
            RuntimeEngine::with_components_and_fetcher(paths, db, secrets, transport, fetcher);
        engine.set_probe_delay_ms(0);
        let (ev_tx, _ev_rx) = mpsc::channel(32);

        engine
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("secret.set"),
                    args: serde_json::json!({
                        "provider_id": PROVIDER_OPENROUTER,
                        "key": "provider.openrouter",
                        "value": "sk-or-timeout-test"
                    }),
                },
                &ev_tx,
            )
            .await;

        let snap = engine.snapshot_for(PROVIDER_OPENROUTER).expect("snapshot");
        assert_eq!(snap.models.len(), 2);
        // Healthy 200 OK model sorted at the top; Timeout 20s moved to the bottom with `Timeout 20s`.
        assert_eq!(snap.models[0].model_id, "fast/healthy-model:free");
        assert!(snap.models[0].verified_free);
        assert_eq!(snap.models[1].model_id, "slow/timeout-model:free");
        assert!(!snap.models[1].verified_free);
        assert_eq!(snap.models[1].probe_short_tag(), Some("Timeout 20s"));

        // Timeout 20s model MUST be excluded from Combo Auto.
        let auto = &engine.catalog().default_combos[0];
        assert_eq!(auto.candidates.len(), 1);
        assert_eq!(auto.candidates[0].key.model_id, "fast/healthy-model:free");
    }

    #[tokio::test]
    async fn openrouter_400_tools_only_scaledown_moves_to_bottom_and_excludes_from_combo_auto() {
        use arccode_core::model_discovery::{
            PROVIDER_OPENROUTER, classify_probe_response, parse_openrouter_models,
        };
        use arccode_storage::db::StorageDb;

        use crate::discovery::{DiscoveryBoxFuture, ModelDiscoveryFetcher, ProbeBoxFuture};
        use crate::engine::RuntimeEngine;

        struct ToolsOnlyFetcher;
        impl ModelDiscoveryFetcher for ToolsOnlyFetcher {
            fn fetch_models<'a>(
                &'a self,
                provider_id: &'a str,
                _api_key: Option<&'a str>,
                _base_url: Option<&'a str>,
            ) -> DiscoveryBoxFuture<'a> {
                Box::pin(async move {
                    if provider_id == PROVIDER_OPENROUTER {
                        let payload = serde_json::json!({
                            "data": [
                                {
                                    "id": "openrouter/free",
                                    "name": "Free Router",
                                    "context_length": 200000,
                                    "pricing": { "prompt": "0", "completion": "0" }
                                },
                                {
                                    "id": "scaledown/toolcall-8b:free",
                                    "name": "ScaleDown ToolCall",
                                    "context_length": 64000,
                                    "pricing": { "prompt": "0", "completion": "0" }
                                }
                            ]
                        });
                        return Ok(parse_openrouter_models(&payload));
                    }
                    Ok(Vec::new())
                })
            }

            fn probe_model_free_tier<'a>(
                &'a self,
                _provider_id: &'a str,
                model_id: &'a str,
                _api_key: Option<&'a str>,
                _base_url: Option<&'a str>,
            ) -> ProbeBoxFuture<'a> {
                Box::pin(async move {
                    if model_id.starts_with("scaledown/toolcall") {
                        classify_probe_response(
                            400,
                            r#"{"error":{"message":"Provider returned error","code":400,"metadata":{"raw":"{\"error\":{\"message\":\"This model requires non-empty tools array\"}}","user_id":"usr_secret_1"}}}"#,
                        )
                    } else {
                        classify_probe_response(
                            200,
                            r#"{"choices":[{"message":{"content":"ok"}}]}"#,
                        )
                    }
                })
            }
        }

        let app_root = TempDirGuard::new("or_tools_only");
        let paths = AppPaths::from_root(&app_root.path);
        let db = StorageDb::open_in_memory().expect("mem db");
        let secrets = Arc::new(InMemorySecretStore::default());
        let transport: Arc<dyn LlmTransport> = Arc::new(MockTransport::new(vec![]));
        let fetcher: Arc<dyn ModelDiscoveryFetcher> = Arc::new(ToolsOnlyFetcher);

        let mut engine =
            RuntimeEngine::with_components_and_fetcher(paths, db, secrets, transport, fetcher);
        engine.set_probe_delay_ms(0);
        let (ev_tx, _ev_rx) = mpsc::channel(32);

        engine
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("secret.set"),
                    args: serde_json::json!({
                        "provider_id": PROVIDER_OPENROUTER,
                        "key": "provider.openrouter",
                        "value": "sk-or-tools-test"
                    }),
                },
                &ev_tx,
            )
            .await;

        let snap = engine.snapshot_for(PROVIDER_OPENROUTER).expect("snapshot");
        assert_eq!(snap.models[0].model_id, "openrouter/free");
        assert_eq!(snap.models[1].model_id, "scaledown/toolcall-8b:free");
        assert_eq!(snap.models[1].probe_short_tag(), Some("Solo tools"));
        assert!(!snap.models[1].is_eligible_for_auto_combo());

        let auto = &engine.catalog().default_combos[0];
        assert!(
            auto.candidates
                .iter()
                .all(|c| c.key.model_id != "scaledown/toolcall-8b:free")
        );
    }

    #[test]
    fn format_failure_for_user_strips_raw_json_and_user_id() {
        use crate::executor::format_failure_for_user;

        let redactor = SecretRedactor::new();
        let combo = ComboConfig::default();
        let raw_json_err = HttpFailureKind::BadRequest400 {
            context_overflow: false,
            message: String::from(
                r#"{"error":{"message":"Provider returned error","code":400,"metadata":{"raw":"{\"error\":{\"message\":\"Must provide non-empty tools\"}}","user_id":"user_private_abc123"}}}"#,
            ),
        };
        let clean = format_failure_for_user(
            "openrouter",
            "scaledown/toolcall:free",
            &raw_json_err,
            &combo,
            &redactor,
        );
        assert!(
            clean.contains("Must provide non-empty tools"),
            "got: {clean}"
        );
        assert!(!clean.contains('{'), "raw JSON leaked: {clean}");
        assert!(!clean.contains("user_id"), "user_id leaked: {clean}");
        assert!(
            !clean.contains("user_private_abc123"),
            "secret id leaked: {clean}"
        );
    }

    #[tokio::test]
    async fn verify_provider_free_models_probes_all_filtered_models_beyond_sixteen() {
        use std::collections::BTreeSet;
        use std::sync::Mutex;

        use arccode_core::model_discovery::{
            ModelPricingTier, PROVIDER_AI_STUDIO, parse_ai_studio_models,
        };
        use arccode_storage::db::StorageDb;

        use crate::discovery::{DiscoveryBoxFuture, ModelDiscoveryFetcher, ProbeBoxFuture};
        use crate::engine::RuntimeEngine;

        struct TwentyModelsFetcher {
            probed: Mutex<BTreeSet<String>>,
        }

        impl ModelDiscoveryFetcher for TwentyModelsFetcher {
            fn fetch_models<'a>(
                &'a self,
                provider_id: &'a str,
                _api_key: Option<&'a str>,
                _base_url: Option<&'a str>,
            ) -> DiscoveryBoxFuture<'a> {
                Box::pin(async move {
                    if provider_id == PROVIDER_AI_STUDIO {
                        let mut models = Vec::new();
                        for i in 1..=20 {
                            models.push(serde_json::json!({
                                "name": format!("models/gemini-4-model-{i:02}"),
                                "displayName": format!("Gemini 4 Model {i:02}"),
                                "inputTokenLimit": 1_000_000,
                                "supportedGenerationMethods": ["generateContent"]
                            }));
                        }
                        return Ok(parse_ai_studio_models(&serde_json::json!({
                            "models": models
                        })));
                    }
                    Ok(Vec::new())
                })
            }

            fn probe_model_free_tier<'a>(
                &'a self,
                _provider_id: &'a str,
                model_id: &'a str,
                _api_key: Option<&'a str>,
                _base_url: Option<&'a str>,
            ) -> ProbeBoxFuture<'a> {
                let model = model_id.to_string();
                Box::pin(async move {
                    self.probed.lock().expect("lock").insert(model);
                    arccode_core::model_discovery::ModelProbeStatus::VerifiedFree
                })
            }
        }

        let app_root = TempDirGuard::new("probe_all_20");
        let paths = AppPaths::from_root(&app_root.path);
        let db = StorageDb::open_in_memory().expect("mem db");
        let secrets = Arc::new(InMemorySecretStore::default());
        let transport: Arc<dyn LlmTransport> = Arc::new(MockTransport::new(vec![]));
        let fetcher_impl = Arc::new(TwentyModelsFetcher {
            probed: Mutex::new(BTreeSet::new()),
        });
        let fetcher: Arc<dyn ModelDiscoveryFetcher> = fetcher_impl.clone();

        let mut engine =
            RuntimeEngine::with_components_and_fetcher(paths, db, secrets, transport, fetcher);
        engine.set_probe_delay_ms(0);
        let (ev_tx, _ev_rx) = mpsc::channel(64);

        engine
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("secret.set"),
                    args: serde_json::json!({
                        "provider_id": PROVIDER_AI_STUDIO,
                        "key": "provider.ai_studio",
                        "value": "AIzaProbeAll20TestKey"
                    }),
                },
                &ev_tx,
            )
            .await;

        assert_eq!(fetcher_impl.probed.lock().expect("lock").len(), 20);
        let snap = engine.snapshot_for(PROVIDER_AI_STUDIO).expect("snapshot");
        assert_eq!(snap.models.len(), 20);
        assert!(
            snap.models
                .iter()
                .all(|m| m.verified_free && m.pricing == ModelPricingTier::FreeConfirmed),
            "every filtered model must be probed without leaving tail models unverified"
        );
    }

    #[test]
    fn multi_os_sandbox_blocks_ssh_aws_scrubs_secrets_and_generates_policies() {
        use std::path::Path;

        use arccode_core::sandbox::SandboxPolicy;

        let temp = TempDirGuard::new("sandbox_multi_os");
        let wt = temp.path.join("worktree");
        let oauth_dir = temp.path.join("claude_oauth");
        fs::create_dir_all(&wt).expect("mkdir wt");
        fs::create_dir_all(&oauth_dir).expect("mkdir oauth");

        let mut policy = SandboxPolicy::for_worktree(wt.to_string_lossy().as_ref(), "pane-test-01");
        policy
            .oauth_rw_paths
            .push(oauth_dir.to_string_lossy().to_string());
        policy.proxy_base_url = Some(String::from("http://127.0.0.1:44444"));

        // Sensitive paths and external folders must be denied; worktree & scoped OAuth allowed.
        assert!(
            platform::validate_sandbox_path_access(&policy, Path::new("/home/u/.ssh/id_rsa"))
                .is_err()
        );
        assert!(
            platform::validate_sandbox_path_access(
                &policy,
                Path::new("C:\\Users\\u\\.aws\\credentials")
            )
            .is_err()
        );
        assert!(
            platform::validate_sandbox_path_access(&policy, &temp.path.join("outside.txt"))
                .is_err()
        );
        assert!(platform::validate_sandbox_path_access(&policy, &wt.join("src/lib.rs")).is_ok());
        assert!(
            platform::validate_sandbox_path_access(&policy, &oauth_dir.join("session.json"))
                .is_ok()
        );

        // macOS Seatbelt profile check
        let sb = platform::macos::render_seatbelt_profile(&policy, Some("/Users/alice"));
        assert!(sb.contains("(deny file-read* file-write* (subpath \"/Users/alice/.ssh\"))"));
        assert!(sb.contains("(deny file-read* file-write* (subpath \"/Users/alice/.aws\"))"));
        assert!(sb.contains(&oauth_dir.to_string_lossy().to_string()));

        // Linux bwrap args check
        let bwrap = platform::linux::build_bwrap_args(
            &policy,
            "claude",
            &[String::from("--version")],
            Some("/home/alice"),
        );
        assert!(bwrap.contains(&String::from("--tmpfs")));
        assert!(bwrap.contains(&String::from("/home/alice")));

        // Child env scrubbing + ARCCODE_ENV=1 + Windows JobObject termination
        #[cfg(windows)]
        {
            let tree = platform::ProcessTreeHandle::new().expect("job object");
            let mut cmd = platform::build_sandboxed_command(
                &policy,
                "cmd",
                &[
                    String::from("/C"),
                    String::from(
                        "echo ARCCODE=%ARCCODE_ENV% KEY=%OPENROUTER_API_KEY% BASE=%OPENAI_BASE_URL%",
                    ),
                ],
            );
            let child = cmd
                .stdout(std::process::Stdio::piped())
                .spawn()
                .expect("spawn");
            tree.attach_pid(child.id()).expect("attach job");
            let out = child.wait_with_output().expect("wait");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(text.contains("ARCCODE=1"), "got: {text}");
            assert!(
                text.contains("KEY=%OPENROUTER_API_KEY%"),
                "host secret leaked: {text}"
            );
            assert!(text.contains("BASE=http://127.0.0.1:44444"), "got: {text}");
        }
    }

    #[tokio::test]
    async fn axum_localhost_proxy_serves_three_protocols_without_leaking_upstream_keys() {
        use std::sync::RwLock;

        use crate::providers::with_json_body;

        let real_secret = "sk-real-upstream-secret-never-sent-to-child";
        let secrets = Arc::new(InMemorySecretStore::default());
        secrets
            .set_secret("provider.openrouter", real_secret)
            .expect("set secret");

        let transport_impl = Arc::new(MockTransport::new(vec![
            MockStep::StreamOk(String::from("reply-chat")),
            MockStep::StreamOk(String::from("reply-responses")),
            MockStep::StreamOk(String::from("reply-anthropic")),
            MockStep::StreamOk(String::from("reply-sse")),
        ]));
        let transport: Arc<dyn LlmTransport> = transport_impl.clone();

        let mut combo = test_combo();
        combo.candidates.clear();
        combo.candidates.push(ComboCandidate {
            key: CandidateKey {
                provider_id: String::from("openrouter"),
                model_id: String::from("openrouter/free"),
                account_id: String::from("default"),
            },
            tier: 1,
            weight: 100,
            capabilities: ModelCapabilities {
                max_context_tokens: 32_000,
                effective_tpm_cap: None,
                supports_tools: false,
                supports_json_schema: false,
                supports_vision: false,
            },
        });

        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let mut proxy = crate::proxy_axum::LocalProxyServer::start(
            transport,
            secrets,
            Arc::new(RwLock::new(combo)),
            SecretRedactor::new(),
            cancel_rx,
        )
        .await
        .expect("start proxy");

        assert!(proxy.base_url.starts_with("http://127.0.0.1:"));
        assert_ne!(proxy.session_token, real_secret);

        let client = reqwest::Client::new();

        // Missing auth -> 401
        let unauth = with_json_body(
            client.post(format!("{}/v1/chat/completions", proxy.base_url)),
            &serde_json::json!({ "messages": [{ "role": "user", "content": "hi" }] }),
        )
        .send()
        .await
        .expect("unauth req");
        assert_eq!(unauth.status().as_u16(), 401);

        // 1. /v1/chat/completions
        let r1 = with_json_body(
            client
                .post(format!("{}/v1/chat/completions", proxy.base_url))
                .bearer_auth(&proxy.session_token)
                .header("x-arccode-session-id", "sticky-p1"),
            &serde_json::json!({
                "model": "ignored",
                "messages": [{ "role": "user", "content": "hello chat" }]
            }),
        )
        .send()
        .await
        .expect("chat completions");
        assert_eq!(r1.status().as_u16(), 200);
        let j1: serde_json::Value =
            serde_json::from_str(&r1.text().await.expect("text1")).expect("json1");
        assert_eq!(j1["choices"][0]["message"]["content"], "reply-chat");

        // 2. /v1/responses
        let r2 = with_json_body(
            client
                .post(format!("{}/v1/responses", proxy.base_url))
                .bearer_auth(&proxy.session_token)
                .header("x-arccode-session-id", "sticky-p2"),
            &serde_json::json!({ "input": "hello responses" }),
        )
        .send()
        .await
        .expect("responses");
        assert_eq!(r2.status().as_u16(), 200);
        let j2: serde_json::Value =
            serde_json::from_str(&r2.text().await.expect("text2")).expect("json2");
        assert_eq!(j2["output"][0]["content"][0]["text"], "reply-responses");

        // 3. /v1/messages (Anthropic)
        let r3 = with_json_body(
            client
                .post(format!("{}/v1/messages", proxy.base_url))
                .header("x-api-key", &proxy.session_token)
                .header("x-arccode-session-id", "sticky-p3"),
            &serde_json::json!({
                "messages": [{ "role": "user", "content": [{"type": "text", "text": "hello claude"}] }]
            }),
        )
        .send()
        .await
        .expect("anthropic messages");
        assert_eq!(r3.status().as_u16(), 200);
        let j3: serde_json::Value =
            serde_json::from_str(&r3.text().await.expect("text3")).expect("json3");
        assert_eq!(j3["content"][0]["text"], "reply-anthropic");

        // 4. SSE streaming emits keepalive comment
        let r4 = with_json_body(
            client
                .post(format!("{}/v1/messages", proxy.base_url))
                .header("x-api-key", &proxy.session_token),
            &serde_json::json!({
                "stream": true,
                "messages": [{ "role": "user", "content": "stream me" }]
            }),
        )
        .send()
        .await
        .expect("sse stream");
        let sse_body = r4.text().await.expect("sse text");
        assert!(sse_body.starts_with(": keepalive\n\n"), "got: {sse_body}");
        assert!(sse_body.contains("reply-sse"));

        let seen = transport_impl.seen_session_ids.lock().expect("lock");
        assert_eq!(seen[0], "sticky-p1");
        assert_eq!(seen[1], "sticky-p2");
        assert_eq!(seen[2], "sticky-p3");

        proxy.shutdown();
    }

    #[tokio::test]
    async fn mediator_parallel_worktrees_ports_lockfiles_and_external_edit_detection() {
        use std::sync::Mutex as StdMutex;

        use arccode_storage::db::StorageDb;

        use crate::mediator::ResourceMediator;
        use crate::mediator::lockfiles::LockfileKind;
        use crate::mediator::watcher::ExternalEditWatcher;

        let root = TempDirGuard::new("mediator_dod");
        let app_root = root.path.join("app_data");
        let proj_dir = root.path.join("repo");
        fs::create_dir_all(&app_root).expect("mkdir app");
        fs::create_dir_all(&proj_dir).expect("mkdir repo");

        let run_git = |args: &[&str]| {
            let mut cmd = arccode_storage::shadow_git::new_git_command();
            cmd.current_dir(&proj_dir).args(args);
            let out = cmd.output().expect("git");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&["init"]);
        run_git(&["config", "user.name", "ARCcode"]);
        run_git(&["config", "user.email", "arccode@local"]);
        fs::write(proj_dir.join("README.md"), "base\n").expect("write base");
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);

        let paths = AppPaths::from_root(&app_root);
        let db = Arc::new(StdMutex::new(StorageDb::open_in_memory().expect("db")));
        let mediator = ResourceMediator::new(paths.clone(), Arc::clone(&db), 4);

        // 1. 3 parallel agents editing different files in external worktrees + unique port leases
        let mut handles = Vec::new();
        for idx in 1..=3 {
            let med = mediator.clone();
            let repo = proj_dir.clone();
            let paths_ref = paths.clone();
            handles.push(tokio::spawn(async move {
                let agent_id = format!("agent-{idx}");
                let _slot = med.acquire_command_slot().await.expect("slot");
                let port = med
                    .ports
                    .acquire_ephemeral_port(&agent_id, 1000 + idx)
                    .expect("lease port");
                let ws = med
                    .worktrees
                    .prepare_agent_workspace(&repo, &agent_id)
                    .await
                    .expect("prepare ws");
                assert!(ws.work_dir.starts_with(paths_ref.worktrees_dir()));

                let fname = format!("file_{idx}.txt");
                fs::write(ws.work_dir.join(&fname), format!("content {idx}\n")).expect("write");

                let oid = med
                    .worktrees
                    .commit_and_integrate_serialized(
                        &repo,
                        &ws,
                        &format!("feat: {agent_id}"),
                        std::slice::from_ref(&fname),
                    )
                    .await
                    .expect("integrate without index.lock");
                assert!(!oid.is_empty());

                med.worktrees
                    .cleanup_worktree(&repo, &ws)
                    .await
                    .expect("cleanup wt");
                med.ports.release_owner(&agent_id).expect("release port");
                port
            }));
        }

        let mut leased_ports = std::collections::BTreeSet::new();
        for h in handles {
            let port = h.await.expect("join agent");
            assert!(leased_ports.insert(port), "duplicate port leased!");
        }
        assert_eq!(leased_ports.len(), 3);
        assert!(mediator.ports.list_active().expect("list").is_empty());
        assert!(proj_dir.join("file_1.txt").exists());
        assert!(proj_dir.join("file_2.txt").exists());
        assert!(proj_dir.join("file_3.txt").exists());

        // 2. Explicit parallel lockfile mutex test on Cargo.lock and package-lock.json
        let active_in_flight = Arc::new(AtomicUsize::new(0));
        let max_concurrent = Arc::new(AtomicUsize::new(0));
        let mut lock_tasks = Vec::new();
        for _ in 0..4 {
            let lockfiles = mediator.lockfiles.clone();
            let active = Arc::clone(&active_in_flight);
            let max_c = Arc::clone(&max_concurrent);
            let scope = proj_dir.to_string_lossy().to_string();
            lock_tasks.push(tokio::spawn(async move {
                let _g1 = lockfiles
                    .acquire_kind(&scope, LockfileKind::CargoLock)
                    .await;
                let cur = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_c.fetch_max(cur, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(25)).await;
                active.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for t in lock_tasks {
            t.await.expect("lockfile task");
        }
        assert_eq!(
            max_concurrent.load(Ordering::SeqCst),
            1,
            "Cargo.lock mutex must strictly serialize concurrent builds"
        );

        let pkg_active = Arc::new(AtomicUsize::new(0));
        let pkg_max = Arc::new(AtomicUsize::new(0));
        let mut pkg_tasks = Vec::new();
        for _ in 0..3 {
            let lockfiles = mediator.lockfiles.clone();
            let active = Arc::clone(&pkg_active);
            let max_c = Arc::clone(&pkg_max);
            let pkg_path = proj_dir.join("package-lock.json");
            pkg_tasks.push(tokio::spawn(async move {
                let _g = lockfiles.acquire_path(&pkg_path).await;
                let cur = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_c.fetch_max(cur, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(20)).await;
                active.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for t in pkg_tasks {
            t.await.expect("pkg lockfile task");
        }
        assert_eq!(pkg_max.load(Ordering::SeqCst), 1);

        // 3. Real notify 9.0.0 external user edit detected in < 1.5s, pausing agent & blocking GIT_Q
        let (notice_tx, mut notice_rx) = mpsc::unbounded_channel();
        let watcher = ExternalEditWatcher::start(&proj_dir, 150, notice_tx).expect("start watcher");

        // Self-write recorded by agent must be suppressed
        let agent_owned = proj_dir.join("agent_self.txt");
        fs::write(&agent_owned, "written by agent\n").expect("write agent_self");
        watcher.record_agent_write(&agent_owned);
        tokio::time::sleep(Duration::from_millis(200)).await;
        while let Ok(ev) = notice_rx.try_recv() {
            assert_ne!(
                ev.path.file_name().and_then(|n| n.to_str()),
                Some("agent_self.txt"),
                "agent self-write should be suppressed by FNV-1a signature"
            );
        }

        // External user edit must arrive within < 1.5 s
        let user_edited = proj_dir.join("file_1.txt");
        fs::write(&user_edited, "user manual override\n").expect("external user write");

        let detected = tokio::time::timeout(Duration::from_millis(1400), async {
            loop {
                if let Some(ev) = notice_rx.recv().await
                    && ev.path.file_name().and_then(|n| n.to_str()) == Some("file_1.txt")
                {
                    return ev;
                }
            }
        })
        .await
        .expect("external edit must be detected in < 1.5 s");

        mediator.pause_on_external_edit(Some("agent-1"), &detected.path);
        assert!(mediator.is_agent_paused("agent-1"));
        assert!(mediator.worktrees.is_path_blocked(&user_edited));

        // GIT_Q must refuse automated commit on the externally edited file
        let ws1 = mediator
            .worktrees
            .prepare_agent_workspace(&proj_dir, "agent-check")
            .await
            .expect("ws check");
        let blocked_res = mediator
            .worktrees
            .commit_and_integrate_serialized(
                &proj_dir,
                &ws1,
                "should fail",
                &[String::from("file_1.txt")],
            )
            .await;
        assert!(
            blocked_res.is_err(),
            "GIT_Q must block externally edited path"
        );
        mediator
            .worktrees
            .cleanup_worktree(&proj_dir, &ws1)
            .await
            .expect("cleanup");
    }

    #[tokio::test]
    async fn pty_arccode_env_passthrough_and_full_emergency_stop_preserves_drafts() {
        use arccode_storage::db::StorageDb;
        use arccode_storage::drafts::load_draft;

        use crate::engine::RuntimeEngine;

        let app_root = TempDirGuard::new("pty_estop");
        let proj_dir = TempDirGuard::new("pty_proj");
        let paths = AppPaths::from_root(&app_root.path);
        let db = StorageDb::open_external(&paths).expect("external db");
        let secrets = Arc::new(InMemorySecretStore::default());
        let transport: Arc<dyn LlmTransport> = Arc::new(MockTransport::new(vec![]));
        let mut engine = RuntimeEngine::with_components(paths.clone(), db, secrets, transport);
        engine.set_active_project_dir(proj_dir.path.clone());

        let (ev_tx, mut ev_rx) = mpsc::channel(64);

        // Save an unsent draft first
        engine
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("draft.save"),
                    args: serde_json::json!({
                        "thread_id": "t-pty",
                        "content": "keep my unsent work",
                        "now_ms": 1234
                    }),
                },
                &ev_tx,
            )
            .await;

        // Spawn interactive shell PTY
        engine
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("terminal.spawn"),
                    args: serde_json::json!({
                        "pane_id": "pty-1",
                        "cols": 80,
                        "rows": 24
                    }),
                },
                &ev_tx,
            )
            .await;
        assert_eq!(engine.active_pty_count(), 1);
        tokio::time::sleep(Duration::from_millis(300)).await;

        // Send a command checking ARCCODE_ENV=1 and pass-through input
        #[cfg(windows)]
        let echo_cmd = "echo ARCCODE_FLAG=%ARCCODE_ENV%\r\n";
        #[cfg(not(windows))]
        let echo_cmd = "echo ARCCODE_FLAG=$ARCCODE_ENV\n";

        engine
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("terminal.input"),
                    args: serde_json::json!({
                        "pane_id": "pty-1",
                        "data": echo_cmd
                    }),
                },
                &ev_tx,
            )
            .await;

        let mut saw_arccode_env = false;
        let mut last_lines: Vec<String> = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(ev)) =
                tokio::time::timeout(Duration::from_millis(250), ev_rx.recv()).await
                && let UiEvent::TerminalSnapshotUpdated { snapshot } = ev
            {
                assert!(snapshot.arccode_env_active);
                assert!(snapshot.content_seq >= 1);
                last_lines = snapshot.lines.clone();
                if snapshot.lines.iter().any(|l| l.contains("ARCCODE_FLAG=1")) {
                    saw_arccode_env = true;
                    break;
                }
            }
        }
        assert!(
            saw_arccode_env,
            "PTY must export ARCCODE_ENV=1 to prevent nested tmux; lines={last_lines:?}"
        );

        // Lease a port and ensure full Emergency Stop releases it, kills PTY, and preserves draft
        let port = engine
            .mediator()
            .ports
            .acquire_ephemeral_port("pty-1", 777)
            .expect("lease port");
        assert!(
            !engine
                .mediator()
                .ports
                .list_active()
                .expect("list")
                .is_empty()
        );

        engine
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("agent.emergency_stop"),
                    args: serde_json::json!({}),
                },
                &ev_tx,
            )
            .await;

        assert_eq!(engine.active_pty_count(), 0);
        assert!(
            engine
                .mediator()
                .ports
                .list_active()
                .expect("list")
                .is_empty()
        );
        let _ = port;

        // Draft remains intact in SQLite after Emergency Stop
        let verify_db = StorageDb::open_external(&paths).expect("reopen db");
        assert_eq!(
            load_draft(&verify_db, "t-pty")
                .expect("load draft")
                .as_deref(),
            Some("keep my unsent work")
        );
    }

    #[test]
    fn pilot_cli_adapters_honesty_hooks_idle_confirmation_and_ctrl_z_work() {
        use std::path::Path;

        use arccode_core::agent_detect::{AgentState, OscSignal, TrackedProcessStatus};
        use arccode_core::traits::ExternalCliAdapter;

        use crate::cli_adapters::claude::ClaudeCliAdapter;
        use crate::cli_adapters::opencode::OpenCodeCliAdapter;
        use crate::cli_adapters::{
            CliSessionMonitor, discover_pilot_adapters, pilot_manifest_and_honesty,
            policy_for_pilot_cli,
        };

        let claude = ClaudeCliAdapter;
        let opencode = OpenCodeCliAdapter;
        assert_eq!(claude.cli_id(), "claude");
        assert_eq!(opencode.cli_id(), "opencode");
        assert_eq!(claude.allowed_hook_events(), &["SessionStart"]);
        assert_eq!(opencode.allowed_hook_events(), &["SessionStart"]);

        let discovered = discover_pilot_adapters();
        assert_eq!(discovered.len(), 2);
        assert!(!discovered[0].honesty.mid_turn_failover_supported);
        assert!(discovered[0].honesty.worktree_revert_supported);

        let policy = policy_for_pilot_cli(
            "claude",
            "D:/wt/claude-1",
            "pane-claude",
            Some(String::from("http://127.0.0.1:45555")),
            Some("C:/Users/alice"),
        );
        assert!(
            platform::validate_sandbox_path_access(
                &policy,
                Path::new("C:/Users/alice/.ssh/id_rsa")
            )
            .is_err()
        );
        assert!(
            platform::validate_sandbox_path_access(
                &policy,
                Path::new("C:/Users/alice/.aws/config")
            )
            .is_err()
        );
        assert!(
            platform::validate_sandbox_path_access(
                &policy,
                Path::new("C:/Users/alice/.claude/oauth.json")
            )
            .is_ok()
        );

        let (manifest, _honesty) = pilot_manifest_and_honesty("claude").expect("claude manifest");
        assert!(manifest.validate().is_ok());
        let mut monitor = CliSessionMonitor::new(manifest, 5555, 88_001);

        // Braille spinner -> Working
        let (st1, exp1, _) = monitor.poll(
            &[
                String::from("──────────"),
                String::from("⠋ Running cargo test"),
            ],
            None,
            10,
            5555,
            88_001,
            false,
            true,
            1_000,
        );
        assert_eq!(st1, AgentState::Working);
        assert_eq!(
            exp1.as_ref().map(|e| e.rule_name.as_str()),
            Some("claude_braille_spinner")
        );

        // OSC Done without explicit visible idle -> PendingIdleConfirmation keeps Working on 1st sample
        let (st2, _, _) = monitor.poll(
            &[String::from("output")],
            Some(&OscSignal::Title {
                title: String::from("Claude - Done"),
            }),
            11,
            5555,
            88_001,
            false,
            true,
            1_050,
        );
        assert_eq!(st2, AgentState::Working);

        // 3 consecutive checks >=100ms apart confirm Done
        let (st3, _, _) = monitor.poll(
            &[String::from("output")],
            Some(&OscSignal::Title {
                title: String::from("Claude - Done"),
            }),
            12,
            5555,
            88_001,
            false,
            true,
            1_160,
        );
        assert_eq!(st3, AgentState::Working);
        let (st4, _, _) = monitor.poll(
            &[String::from("output")],
            Some(&OscSignal::Title {
                title: String::from("Claude - Done"),
            }),
            13,
            5555,
            88_001,
            false,
            true,
            1_270,
        );
        assert_eq!(st4, AgentState::Done);

        // Same content_seq while Done -> IdleScreenScanSkipInput skips screen scan (0% CPU)
        assert!(!monitor.should_scan_screen(13));
        assert!(monitor.should_scan_screen(14));

        // Ctrl+Z suspends process cleanly without breaking session
        let (st5, _, proc_st) = monitor.poll(&[], None, 14, 5555, 88_001, true, true, 1_400);
        assert_eq!(proc_st, TrackedProcessStatus::StoppedCtrlZ);
        assert_eq!(st5, AgentState::Idle);
    }

    #[tokio::test]
    async fn engine_undo_redo_and_turbo_guardrails_work_atomically() {
        use arccode_core::commands::ExecutionMode;
        use arccode_storage::db::StorageDb;

        use crate::engine::RuntimeEngine;

        let root = TempDirGuard::new("undo_turbo");
        let app_root = root.path.join("app_data");
        let proj = root.path.join("proj");
        fs::create_dir_all(&app_root).expect("mkdir app");
        fs::create_dir_all(&proj).expect("mkdir proj");
        fs::write(proj.join("notes.txt"), "v1\n").expect("write v1");

        let paths = AppPaths::from_root(&app_root);
        let db = StorageDb::open_in_memory().expect("db");
        let secrets = Arc::new(InMemorySecretStore::default());
        let transport: Arc<dyn LlmTransport> =
            Arc::new(MockTransport::new(vec![MockStep::StreamOk(String::from(
                "Turn 1 answer",
            ))]));
        let mut engine = RuntimeEngine::with_components(paths, db, secrets, transport);
        engine.set_active_project_dir(proj.clone());

        let (ev_tx, mut ev_rx) = mpsc::channel(32);

        // Toggle Turbo mode -> creates initial auto-checkpoint cp1
        engine
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("mode.toggle_turbo"),
                    args: serde_json::json!({}),
                },
                &ev_tx,
            )
            .await;
        assert_eq!(engine.execution_mode(), ExecutionMode::Turbo);

        // Turbo guardrail blocks ~/.ssh access
        engine
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("turbo.check_action"),
                    args: serde_json::json!({
                        "command": "cat ~/.ssh/id_rsa"
                    }),
                },
                &ev_tx,
            )
            .await;
        let mut saw_guardrail_err = false;
        while let Ok(ev) = ev_rx.try_recv() {
            if let UiEvent::ErrorOccurred { message, .. } = ev
                && message.contains("Turbo guardrail")
            {
                saw_guardrail_err = true;
            }
        }
        assert!(saw_guardrail_err);

        // Modify file and trigger another checkpoint via /undo stack test
        fs::write(proj.join("notes.txt"), "v2\n").expect("write v2");
        engine
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("chat.undo"),
                    args: serde_json::json!({ "thread_id": "default" }),
                },
                &ev_tx,
            )
            .await;
        assert_eq!(
            fs::read_to_string(proj.join("notes.txt")).expect("read"),
            "v1\n"
        );

        engine
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("chat.redo"),
                    args: serde_json::json!({ "thread_id": "default" }),
                },
                &ev_tx,
            )
            .await;
        assert_eq!(
            fs::read_to_string(proj.join("notes.txt")).expect("read"),
            "v1\n"
        );
    }

    #[tokio::test]
    async fn openrouter_verify_free_models_probes_discovered_models_after_stale_paid_overrides() {
        use std::sync::Mutex as StdMutex;

        use arccode_core::model_discovery::{
            ModelProbeStatus, PROVIDER_OPENROUTER, key_fingerprint, parse_openrouter_models,
        };
        use arccode_storage::db::StorageDb;
        use arccode_storage::model_cache::mark_model_paid_only;

        use crate::discovery::{DiscoveryBoxFuture, ModelDiscoveryFetcher, ProbeBoxFuture};
        use crate::engine::RuntimeEngine;

        struct OpenRouterMockFetcher {
            probed_models: StdMutex<Vec<String>>,
            return_401: bool,
        }

        impl ModelDiscoveryFetcher for OpenRouterMockFetcher {
            fn fetch_models<'a>(
                &'a self,
                provider_id: &'a str,
                _api_key: Option<&'a str>,
                _base_url: Option<&'a str>,
            ) -> DiscoveryBoxFuture<'a> {
                Box::pin(async move {
                    if provider_id == PROVIDER_OPENROUTER {
                        let payload = serde_json::json!({
                            "data": [
                                {
                                    "id": "openrouter/free",
                                    "name": "Free Models Router",
                                    "context_length": 200000,
                                    "pricing": { "prompt": "0", "completion": "0" }
                                },
                                {
                                    "id": "qwen/qwen3-coder:free",
                                    "name": "Qwen 3 Coder (free)",
                                    "context_length": 262144,
                                    "pricing": { "prompt": "0", "completion": "0" }
                                },
                                {
                                    "id": "meta-llama/llama-3.3-70b-2025-05:free",
                                    "name": "Llama 3.3 70B (free)",
                                    "context_length": 131072,
                                    "pricing": { "prompt": "0", "completion": "0" }
                                },
                                {
                                    "id": "anthropic/claude-opus-4",
                                    "name": "Claude Opus 4",
                                    "context_length": 200000,
                                    "pricing": { "prompt": "0.000015", "completion": "0.000075" }
                                }
                            ]
                        });
                        return Ok(parse_openrouter_models(&payload));
                    }
                    Ok(Vec::new())
                })
            }

            fn probe_model_free_tier<'a>(
                &'a self,
                _provider_id: &'a str,
                model_id: &'a str,
                _api_key: Option<&'a str>,
                _base_url: Option<&'a str>,
            ) -> ProbeBoxFuture<'a> {
                Box::pin(async move {
                    self.probed_models
                        .lock()
                        .expect("lock")
                        .push(model_id.to_string());
                    if self.return_401 {
                        return ModelProbeStatus::Inconclusive {
                            reason: String::from("HTTP 401: Unauthorized"),
                        };
                    }
                    ModelProbeStatus::VerifiedFree
                })
            }
        }

        let temp = TempDirGuard::new("openrouter_reprobe");
        let paths = AppPaths::from_root(&temp.path);
        let db = StorageDb::open_external(&paths).expect("db");
        let key = "sk-or-v1-mock-test";
        let fp = key_fingerprint(Some(key));
        // Pre-seed stale PaidOnly overrides for all free OpenRouter models to simulate regression scenario.
        for mid in [
            "openrouter/free",
            "qwen/qwen3-coder:free",
            "meta-llama/llama-3.3-70b-2025-05:free",
        ] {
            mark_model_paid_only(&db, PROVIDER_OPENROUTER, mid, &fp, "old quota", 1_000)
                .expect("seed override");
        }

        let secrets = Arc::new(InMemorySecretStore::default());
        secrets
            .set_secret("provider.openrouter", key)
            .expect("set secret");
        let transport: Arc<dyn LlmTransport> = Arc::new(MockTransport::new(vec![]));
        let fetcher_impl = Arc::new(OpenRouterMockFetcher {
            probed_models: StdMutex::new(Vec::new()),
            return_401: false,
        });
        let fetcher: Arc<dyn ModelDiscoveryFetcher> = fetcher_impl.clone();

        let mut engine = RuntimeEngine::with_components_and_fetcher(
            paths.clone(),
            db,
            secrets,
            transport,
            fetcher,
        );
        engine.set_probe_delay_ms(0);
        let (ev_tx, mut ev_rx) = mpsc::channel(32);

        engine
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("models.refresh"),
                    args: serde_json::json!({ "provider_id": PROVIDER_OPENROUTER, "force": true }),
                },
                &ev_tx,
            )
            .await;

        let probed = fetcher_impl.probed_models.lock().expect("lock").clone();
        assert_eq!(
            probed.len(),
            3,
            "All 3 free OpenRouter models (including dated :free) must be probed"
        );

        let mut notices = Vec::new();
        while let Ok(ev) = ev_rx.try_recv() {
            if let UiEvent::Notice { message } = ev {
                notices.push(message);
            }
        }
        assert!(
            notices.iter().any(|m| {
                m.contains(
                    "OpenRouter verificado: 3 ✓ gratis, 0 ✕ no disponibles, 0 solo pago ocultos.",
                )
            }),
            "Unexpected notices: {notices:?}"
        );
        assert!(
            !notices
                .iter()
                .any(|m| m.contains("0 ✓ gratis, 0 ✕ no disponibles, 0 solo pago ocultos")),
            "Must never regress to 0/0/0: {notices:?}"
        );

        // Also ensure Inconclusive probes never report misleading 0/0/0.
        let db2 = StorageDb::open_in_memory().expect("db2");
        let secrets2 = Arc::new(InMemorySecretStore::default());
        secrets2
            .set_secret("provider.openrouter", key)
            .expect("set secret2");
        let fetcher2: Arc<dyn ModelDiscoveryFetcher> = Arc::new(OpenRouterMockFetcher {
            probed_models: StdMutex::new(Vec::new()),
            return_401: true,
        });
        let mut engine2 = RuntimeEngine::with_components_and_fetcher(
            paths,
            db2,
            secrets2,
            Arc::new(MockTransport::new(vec![])),
            fetcher2,
        );
        engine2.set_probe_delay_ms(0);
        let (ev_tx2, mut ev_rx2) = mpsc::channel(32);
        engine2
            .handle_command(
                CommandInvocation {
                    id: CommandId::new("models.verify_free"),
                    args: serde_json::json!({ "provider_id": PROVIDER_OPENROUTER }),
                },
                &ev_tx2,
            )
            .await;
        let mut notices2 = Vec::new();
        while let Ok(ev) = ev_rx2.try_recv() {
            if let UiEvent::Notice { message } = ev {
                notices2.push(message);
            }
        }
        assert!(
            notices2
                .iter()
                .any(|m| m.contains("verificación inconclusa")),
            "Inconclusive probes should explain why instead of 0/0/0: {notices2:?}"
        );
    }

    #[tokio::test]
    async fn pty_session_resize_propagates_cols_and_rows_to_snapshot() {
        use crate::pty::{PtySession, default_interactive_shell};
        use arccode_core::sandbox::SandboxPolicy;

        let proj = TempDirGuard::new("pty_resize");
        let policy =
            SandboxPolicy::for_worktree(proj.path.to_string_lossy().to_string(), "resize-pty");
        let (prog, args) = default_interactive_shell();
        let (ev_tx, _ev_rx) = mpsc::channel(16);

        let pty = PtySession::spawn("resize-pty", &policy, &prog, &args, 80, 24, Some(ev_tx))
            .expect("spawn pty");
        assert_eq!(pty.snapshot().cols, 80);
        assert_eq!(pty.snapshot().rows, 24);

        pty.resize(120, 40).expect("resize pty");
        let resized = pty.snapshot();
        assert_eq!(resized.cols, 120);
        assert_eq!(resized.rows, 40);
        pty.kill();
    }

    struct ScriptedToolTransport {
        calls: AtomicUsize,
        responses: Vec<Vec<StreamChunk>>,
    }

    impl ScriptedToolTransport {
        fn new(responses: Vec<Vec<StreamChunk>>) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                responses,
            }
        }
    }

    impl LlmTransport for ScriptedToolTransport {
        fn send_stream<'a>(&'a self, _request: &'a LlmRequest) -> StreamBoxFuture<'a> {
            Box::pin(async move {
                let idx = self.calls.fetch_add(1, Ordering::SeqCst);
                let chunks = self.responses.get(idx).cloned().unwrap_or_else(|| {
                    vec![
                        StreamChunk::TextDelta(String::from("Done.")),
                        StreamChunk::Done,
                    ]
                });
                let (tx, rx) = mpsc::channel(16);
                for c in chunks {
                    let _ = tx.send(Ok(c)).await;
                }
                Ok(rx)
            })
        }
    }

    #[tokio::test]
    async fn native_agent_plan_read_only_vs_build_safe_edit_pwsh_and_undo() {
        use crate::native_agent::{NativeAgentContext, run_native_agent_turn};
        use arccode_core::cir::{CirSession, ContentBlock, Role, SessionProfile};
        use arccode_core::commands::{ExecutionMode, WorkMode};
        use arccode_core::sandbox::UndoRedoStack;
        use arccode_storage::AppPaths;
        use arccode_storage::db::StorageDb;
        use arccode_storage::secrets::InMemorySecretStore;
        use arccode_storage::shadow_git::ShadowGitRepo;
        use std::sync::Mutex as StdMutex;

        let proj = TempDirGuard::new("native_agent_proj");
        let app_dir = TempDirGuard::new("native_agent_app");
        let target_file = proj.path.join("note.txt");
        fs::write(&target_file, "hello\nworld\n").expect("write initial note.txt");

        let paths = AppPaths {
            config_dir: app_dir.path.join("config"),
            data_local_dir: app_dir.path.join("data"),
            cache_dir: app_dir.path.join("cache"),
        };
        let db = Arc::new(StdMutex::new(StorageDb::open_in_memory().expect("db")));
        let secrets = InMemorySecretStore::default();
        let redactor = SecretRedactor::new();
        let combo = test_combo();

        // 1. Plan mode MUST block mutating `edit_file` without altering disk.
        let plan_transport: Arc<dyn LlmTransport> = Arc::new(ScriptedToolTransport::new(vec![
            vec![
                StreamChunk::ToolCall {
                    id: String::from("c_plan_edit"),
                    name: String::from("edit_file"),
                    args_json: serde_json::json!({
                        "path": "note.txt",
                        "old_text": "world",
                        "new_text": "hacked"
                    })
                    .to_string(),
                },
                StreamChunk::Done,
            ],
            vec![
                StreamChunk::TextDelta(String::from("Plan mode blocked edit cleanly.")),
                StreamChunk::Done,
            ],
        ]));
        let mut router = ComboRouter::new();
        let mut session = CirSession::new(
            "sess-native-test",
            SessionProfile {
                provider_id: String::from("cerebras"),
                model_id: String::from("qwen-3-32b"),
                account_id: String::from("acc1"),
                work_mode: WorkMode::Plan,
                reasoning_effort: None,
            },
        );
        session.push_message(
            Role::User,
            vec![ContentBlock::Text {
                text: String::from("Edit note.txt"),
            }],
            4,
            false,
        );
        let mut estimator = TokenEstimator::new();
        let approvals = Arc::new(StdMutex::new(ApprovalCoordinator::new()));
        let mut undo_stack = UndoRedoStack::default();
        let mut paid = Vec::new();
        let mut degraded = Vec::new();
        let (_cancel_tx, mut cancel_rx) = watch::channel(false);

        let plan_out = run_native_agent_turn(NativeAgentContext {
            paths: &paths,
            db: &db,
            project_dir: &proj.path,
            thread_id: "t-plan",
            work_mode: WorkMode::Plan,
            execution_mode: ExecutionMode::Safe,
            max_steps: Some(5),
            transport: &plan_transport,
            router: &mut router,
            combo: &combo,
            session: &mut session,
            estimator: &mut estimator,
            secrets: &secrets,
            ollama_base_url: None,
            redactor: &redactor,
            approvals: &approvals,
            undo_stack: &mut undo_stack,
            paid_records: &mut paid,
            degraded_records: &mut degraded,
            event_tx: None,
            step_tx: None,
            cancel_rx: &mut cancel_rx,
        })
        .await
        .expect("plan turn finishes");
        assert!(plan_out.final_text.contains("Plan mode blocked"));
        assert_eq!(
            fs::read_to_string(&target_file).expect("read note"),
            "hello\nworld\n"
        );

        // 2. Build + Safe mode: approval -> edit_file -> run_command -> final text -> /undo restores.
        let build_transport: Arc<dyn LlmTransport> = Arc::new(ScriptedToolTransport::new(vec![
            vec![
                StreamChunk::ToolCall {
                    id: String::from("c_build_edit"),
                    name: String::from("edit_file"),
                    args_json: serde_json::json!({
                        "path": "note.txt",
                        "old_text": "world",
                        "new_text": "arccode_phase2"
                    })
                    .to_string(),
                },
                StreamChunk::Done,
            ],
            vec![
                StreamChunk::ToolCall {
                    id: String::from("c_build_cmd"),
                    name: String::from("run_command"),
                    args_json: serde_json::json!({
                        "command": "Write-Output 'SHELL_INHERIT_OK'"
                    })
                    .to_string(),
                },
                StreamChunk::Done,
            ],
            vec![
                StreamChunk::TextDelta(String::from("Edit and command completed.")),
                StreamChunk::Done,
            ],
        ]));
        let (ev_tx, mut ev_rx) = mpsc::channel(32);
        let approvals_bg = Arc::clone(&approvals);
        let approver = tokio::spawn(async move {
            let mut approved_count = 0usize;
            while let Some(ev) = ev_rx.recv().await {
                if let UiEvent::ApprovalRequested { request_id, .. } = ev {
                    tokio::time::sleep(Duration::from_millis(270)).await;
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .expect("clock")
                        .as_millis() as u64;
                    let mut guard = approvals_bg.lock().expect("lock");
                    guard
                        .decide(
                            &request_id,
                            ApprovalDecision {
                                approved: true,
                                reason: None,
                            },
                            now_ms,
                        )
                        .expect("approve action");
                    approved_count += 1;
                    if approved_count >= 2 {
                        break;
                    }
                }
            }
        });

        let build_out = run_native_agent_turn(NativeAgentContext {
            paths: &paths,
            db: &db,
            project_dir: &proj.path,
            thread_id: "t-build",
            work_mode: WorkMode::Build,
            execution_mode: ExecutionMode::Safe,
            max_steps: Some(6),
            transport: &build_transport,
            router: &mut router,
            combo: &combo,
            session: &mut session,
            estimator: &mut estimator,
            secrets: &secrets,
            ollama_base_url: None,
            redactor: &redactor,
            approvals: &approvals,
            undo_stack: &mut undo_stack,
            paid_records: &mut paid,
            degraded_records: &mut degraded,
            event_tx: Some(&ev_tx),
            step_tx: None,
            cancel_rx: &mut cancel_rx,
        })
        .await
        .expect("build turn succeeds");
        drop(ev_tx);
        let _ = approver.await;

        assert_eq!(build_out.tool_calls_executed, 2);
        assert_eq!(
            fs::read_to_string(&target_file).expect("read edited note"),
            "hello\narccode_phase2\n"
        );
        assert!(
            session
                .messages
                .iter()
                .any(|m| m.blocks.iter().any(|b| matches!(b, ContentBlock::ToolResult { content, .. } if content.contains("SHELL_INHERIT_OK")))),
            "pwsh command output must be fed back into CIR"
        );

        // /undo restores pre-turn checkpoint atomically
        let undo_entry = undo_stack.undo().expect("undo entry exists");
        let shadow = ShadowGitRepo::init_external(&proj.path, &paths).expect("shadow");
        shadow
            .restore_checkpoint(&undo_entry.commit_oid)
            .expect("restore checkpoint");
        assert_eq!(
            fs::read_to_string(&target_file).expect("read restored note"),
            "hello\nworld\n"
        );
    }

    #[tokio::test]
    async fn cli_discovery_includes_all_four_and_herdr_bridge_cleans_only_session_labels() {
        use crate::cli_adapters::discover_all_cli_adapters;
        use crate::herdr_bridge::{HerdrBridge, HerdrBridgeConfig, SpawnAgentRequest};
        use crate::mediator::ResourceMediator;
        use arccode_core::agent_loop::OrchestratedAgentKind;
        use arccode_storage::AppPaths;
        use arccode_storage::db::StorageDb;
        use std::sync::Mutex as StdMutex;

        let all = discover_all_cli_adapters();
        let ids: Vec<&str> = all.iter().map(|a| a.cli_id.as_str()).collect();
        assert_eq!(ids, vec!["opencode", "claude", "codex", "gemini"]);

        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .expect("repo root")
            .to_path_buf();
        let Some(mut cfg) = HerdrBridgeConfig::discover(Some(&repo_root), "arccode-f2-sess-test")
        else {
            return;
        };
        cfg.hc_session = Some(String::from("arccode-f2-test"));
        let bridge = HerdrBridge::new(cfg);

        let app_dir = TempDirGuard::new("herdr_bridge_app");
        let proj_dir = TempDirGuard::new("herdr_bridge_proj");
        let paths = AppPaths {
            config_dir: app_dir.path.join("config"),
            data_local_dir: app_dir.path.join("data"),
            cache_dir: app_dir.path.join("cache"),
        };
        let db = Arc::new(StdMutex::new(StorageDb::open_in_memory().expect("db")));
        let mediator = ResourceMediator::new(paths, db, 2);

        let handle = bridge
            .spawn_agent(
                &SpawnAgentRequest {
                    agent_id: String::from("f2-pwsh-worker"),
                    kind: OrchestratedAgentKind::Native,
                    project_dir: proj_dir.path.clone(),
                    initial_prompt: None,
                    isolate_worktree: false,
                    use_arccode_proxy: false,
                    proxy_base_url: None,
                    proxy_session_token: None,
                },
                &mediator,
            )
            .await
            .expect("spawn herdr terminal");
        let tid = handle.record.terminal_id.expect("terminal id");

        // Wait up to ~10s for pwsh real $PROFILE prompt before verified multiline send
        for _ in 0..65 {
            let scr = bridge.read_screen(&tid, 30).unwrap_or_default();
            if scr.contains("╰─❯") || scr.contains("PS ") || scr.contains("Escribe  ayuda") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        bridge
            .send_prompt_verified(
                &tid,
                "# herdr multiline send\nWrite-Output ('HERDR_BRIDGE' + '_F2_OK')",
            )
            .expect("send multiline verified");

        let mut saw_marker = false;
        let mut last_scr = String::new();
        for _ in 0..40 {
            let scr = bridge.read_screen(&tid, 40).unwrap_or_default();
            if scr.contains("HERDR_BRIDGE_F2_OK") {
                saw_marker = true;
                break;
            }
            last_scr = scr;
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        assert!(
            saw_marker,
            "prompt output should appear inside herdr-core terminal; screen was:\n{last_scr}"
        );

        // Spawn an unrelated terminal belonging to another session and ensure cleanup ignores it.
        let other_out = std::process::Command::new(&bridge.config.hc_binary)
            .args([
                "run",
                "--bg",
                "--json",
                "--label",
                "arccode_session=foreign-session",
                "cmd",
                "/c",
                "ping -n 10 127.0.0.1 >nul",
            ])
            .env("HC_SESSION", "arccode-f2-test")
            .output()
            .expect("spawn foreign terminal");
        assert!(other_out.status.success());

        let killed = bridge.cleanup_session_agents().expect("cleanup session");
        assert_eq!(killed, 1);

        let foreign_check = std::process::Command::new(&bridge.config.hc_binary)
            .args(["ls", "--label", "arccode_session=foreign-session", "--json"])
            .env("HC_SESSION", "arccode-f2-test")
            .output()
            .expect("check foreign terminal");
        let foreign_stdout = String::from_utf8_lossy(&foreign_check.stdout);
        assert!(
            foreign_stdout.contains("\"state\":\"live\""),
            "foreign session terminal must stay untouched: {foreign_stdout}"
        );

        let _ = std::process::Command::new(&bridge.config.hc_binary)
            .args(["server", "stop", "--json"])
            .env("HC_SESSION", "arccode-f2-test")
            .output();
    }
}
