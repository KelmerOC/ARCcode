//! Execution runtime for ARCcode.
//!
//! Coordinates background work and communicates with `arccode-ui` over
//! in-process `tokio::sync::mpsc` channels (`ADR-005`). OS-specific primitives
//! are confined strictly inside [`platform`].

pub mod approval;
pub mod catalog;
pub mod engine;
pub mod executor;
pub mod platform;
pub mod providers;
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
                        model_id: String::from("gemini-2.5-flash"),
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
            redactor: &redactor,
            thread_id: "t1",
            requirements: &req,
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
            redactor: &redactor,
            thread_id: "t1",
            requirements: &req,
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
            redactor: &redactor,
            thread_id: "t1",
            requirements: &req,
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
        assert!(offline.models.len() >= 4);
        assert!(!offline.default_combos.is_empty());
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
                model_id: String::from("gemini-2.5-flash"),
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
}
