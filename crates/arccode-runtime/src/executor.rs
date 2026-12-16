//! Combo failover executor with TTFT/idle/request timeouts, `HTTP 499` guard,
//! `session_id` sticky preservation, and 80% CIR compaction with real eviction.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arccode_core::UiEvent;
use arccode_core::cir::CirSession;
use arccode_core::context_trim::{
    CompactionPolicy, apply_compaction_with_real_eviction, precompute_compaction_summary,
    should_compact,
};
use arccode_core::guard::{ContextMeter, ContextUsageSource, TurnRequirements};
use arccode_core::model_discovery::key_fingerprint;
use arccode_core::router::{
    CandidateKey, ComboConfig, ComboRouter, FailoverDecision, HttpFailureKind,
};
use arccode_storage::secrets::SecretStore;
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, timeout};

use crate::providers::{LlmRequest, LlmTransport, StreamChunk};
use crate::secret_redactor::SecretRedactor;
use crate::tokens::TokenEstimator;

/// Record of a model flagged as `PaidOnly` during execution so the caller can persist it in SQLite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaidModelRecord {
    pub provider_id: String,
    pub model_id: String,
    pub key_fingerprint: String,
    pub reason: String,
    pub marked_at_ms: i64,
}

/// Result of executing a turn through [`ComboExecutor`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnOutcome {
    pub provider_id: String,
    pub model_id: String,
    pub final_text: String,
    pub failovers_used: usize,
    pub usage_source: ContextUsageSource,
    pub total_tokens: usize,
}

/// Errors terminating a turn without completing an assistant response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutorError {
    /// Client/user cancelled (`HTTP 499`): 0 phantom retries performed.
    Cancelled499,
    /// Execution failed cleanly after exhausting policies/candidates.
    Failed(String),
}

impl ExecutorError {
    /// Formats a clean human-readable message without exposing Rust debug enum wrappers.
    pub fn to_user_message(&self) -> String {
        match self {
            Self::Cancelled499 => String::from("Solicitud cancelada por el usuario."),
            Self::Failed(reason) => reason.clone(),
        }
    }
}

/// Mutable execution dependencies passed to [`execute_combo_turn`].
pub struct ExecutionContext<'a> {
    pub transport: &'a Arc<dyn LlmTransport>,
    pub router: &'a mut ComboRouter,
    pub combo: &'a ComboConfig,
    pub session: &'a mut CirSession,
    pub estimator: &'a mut TokenEstimator,
    pub secrets: &'a dyn SecretStore,
    pub paid_records: Option<&'a mut Vec<PaidModelRecord>>,
    pub ollama_base_url: Option<&'a str>,
    pub redactor: &'a SecretRedactor,
    pub thread_id: &'a str,
    pub requirements: &'a TurnRequirements,
    pub event_tx: Option<&'a mpsc::Sender<UiEvent>>,
    pub cancel_rx: &'a mut watch::Receiver<bool>,
}

/// Executes a single assistant turn across a [`ComboConfig`] preserving [`CirSession`].
pub async fn execute_combo_turn(
    mut ctx: ExecutionContext<'_>,
) -> Result<TurnOutcome, ExecutorError> {
    let mut tried: Vec<CandidateKey> = Vec::new();
    let mut failovers_used = 0usize;
    let mut last_candidate_label: Option<String> = None;
    let mut last_failure_detail: Option<String> = None;

    loop {
        if *ctx.cancel_rx.borrow() {
            return Err(ExecutorError::Cancelled499);
        }

        let now_ms = unix_now_ms();
        let candidate = match ctx.router.select_next_candidate(
            ctx.combo,
            ctx.requirements,
            &tried,
            now_ms,
        ) {
            Ok(c) => c.clone(),
            Err(FailoverDecision::FallbackToOllama) => {
                return Err(ExecutorError::Failed(String::from(
                    "Todos los proveedores en la nube alcanzaron su límite temporal; cambia a Ollama local o espera unos segundos.",
                )));
            }
            Err(FailoverDecision::PauseAndReport { reason }) => {
                return Err(ExecutorError::Failed(last_failure_detail.unwrap_or(reason)));
            }
            Err(_) => {
                return Err(ExecutorError::Failed(last_failure_detail.unwrap_or_else(
                    || String::from("No se pudo enrutar la petición con los modelos disponibles."),
                )));
            }
        };

        let cand_label = format!("{}/{}", candidate.key.provider_id, candidate.key.model_id);
        if let Some(prev_label) = last_candidate_label.take() {
            failovers_used += 1;
            if let Some(tx) = ctx.event_tx {
                let _ = tx
                    .send(UiEvent::FailoverNotice {
                        thread_id: ctx.thread_id.to_string(),
                        from_candidate: prev_label,
                        to_candidate: cand_label.clone(),
                        reason: String::from(
                            "Cambio automático al siguiente modelo gratuito disponible",
                        ),
                    })
                    .await;
            }
        }

        // Compact CIR proactively at 80% / max(15%, 16k) before dispatching.
        let compaction_policy = CompactionPolicy::default();
        let est_tokens = ctx.estimator.estimate_cir_messages(&ctx.session.messages);
        if should_compact(
            est_tokens,
            candidate.capabilities.max_context_tokens,
            &compaction_policy,
        ) {
            if ctx.session.precomputed_compaction.is_none() {
                ctx.session.precomputed_compaction =
                    precompute_compaction_summary(ctx.session, &compaction_policy);
            }
            apply_compaction_with_real_eviction(ctx.session, &compaction_policy);
        }

        let secret_key = format!("provider.{}", candidate.key.provider_id);
        let api_key = ctx.secrets.get_secret(&secret_key).ok().flatten();
        if let Some(ref k) = api_key {
            ctx.redactor.register_secret(k);
        }

        let req = LlmRequest {
            provider_id: candidate.key.provider_id.clone(),
            model_id: candidate.key.model_id.clone(),
            account_id: candidate.key.account_id.clone(),
            api_key: api_key.clone(),
            base_url: (candidate.key.provider_id == "ollama")
                .then(|| ctx.ollama_base_url.map(str::to_string))
                .flatten(),
            session_id: ctx.session.session_id.clone(),
            messages: ctx.session.messages.clone(),
            needs_tools: ctx.requirements.needs_tools,
            needs_json_schema: ctx.requirements.needs_json_schema,
        };

        ctx.session.start_stream();
        let attempt_res = run_single_attempt(
            ctx.transport.as_ref(),
            &req,
            &ctx.combo.timeouts,
            ctx.session,
            ctx.estimator,
            ctx.thread_id,
            ctx.event_tx,
            ctx.cancel_rx,
        )
        .await;

        match attempt_res {
            Ok((final_text, usage_source, total_tokens)) => {
                ctx.router.record_success(&candidate.key);
                if let Some(tx) = ctx.event_tx {
                    let _ = tx
                        .send(UiEvent::ContextMeterUpdated {
                            thread_id: ctx.thread_id.to_string(),
                            meter: ContextMeter {
                                used_tokens: total_tokens,
                                max_tokens: candidate.capabilities.max_context_tokens,
                                source: usage_source,
                                provisional: candidate.key.provider_id == "openrouter",
                            },
                        })
                        .await;
                }
                return Ok(TurnOutcome {
                    provider_id: candidate.key.provider_id,
                    model_id: candidate.key.model_id,
                    final_text,
                    failovers_used,
                    usage_source,
                    total_tokens,
                });
            }
            Err((failure, emitted_tokens)) => {
                ctx.session.discard_partial_stream();
                let fail_now_ms = unix_now_ms();
                if let HttpFailureKind::ModelPaidOnlyOrQuotaZero { ref reason, .. } = failure {
                    let clean_reason = ctx.redactor.redact(reason);
                    if let Some(out) = ctx.paid_records.as_deref_mut() {
                        out.push(PaidModelRecord {
                            provider_id: candidate.key.provider_id.clone(),
                            model_id: candidate.key.model_id.clone(),
                            key_fingerprint: key_fingerprint(api_key.as_deref()),
                            reason: clean_reason.clone(),
                            marked_at_ms: fail_now_ms as i64,
                        });
                    }
                    if let Some(tx) = ctx.event_tx {
                        let _ = tx
                            .send(UiEvent::ModelMarkedPaidOnly {
                                provider_id: candidate.key.provider_id.clone(),
                                model_id: candidate.key.model_id.clone(),
                                reason: clean_reason,
                            })
                            .await;
                    }
                }
                let detail = format_failure_for_user(
                    &candidate.key.provider_id,
                    &candidate.key.model_id,
                    &failure,
                    ctx.combo,
                    ctx.redactor,
                );
                let decision = ctx.router.record_failure(
                    ctx.combo,
                    &candidate.key,
                    &failure,
                    fail_now_ms,
                    emitted_tokens,
                );
                match decision {
                    FailoverDecision::AbortClientCancelled => {
                        return Err(ExecutorError::Cancelled499);
                    }
                    FailoverDecision::RotateToNext { .. }
                    | FailoverDecision::SkipModelAndRotate { .. }
                    | FailoverDecision::DisableAccountAndRotate { .. } => {
                        tried.push(candidate.key);
                        let has_more_candidates =
                            ctx.combo.candidates.iter().any(|c| !tried.contains(&c.key));
                        if !has_more_candidates {
                            return Err(ExecutorError::Failed(detail));
                        }
                        last_failure_detail = Some(detail);
                        last_candidate_label = Some(cand_label);
                    }
                    FailoverDecision::CompactAndRetry => {
                        apply_compaction_with_real_eviction(ctx.session, &compaction_policy);
                    }
                    FailoverDecision::DisableAccountAndStop { .. }
                    | FailoverDecision::PauseAndReport { .. } => {
                        return Err(ExecutorError::Failed(detail));
                    }
                    FailoverDecision::FallbackToOllama => {
                        return Err(ExecutorError::Failed(String::from(
                            "Los modelos en la nube están en pausa; intenta con Ollama local.",
                        )));
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_single_attempt(
    transport: &dyn LlmTransport,
    req: &LlmRequest,
    timeouts: &arccode_core::router::TimeoutConfig,
    session: &mut CirSession,
    estimator: &mut TokenEstimator,
    thread_id: &str,
    event_tx: Option<&mpsc::Sender<UiEvent>>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<(String, ContextUsageSource, usize), (HttpFailureKind, usize)> {
    let ttft_dur = Duration::from_millis(timeouts.ttft_ms.max(10));
    let idle_dur = Duration::from_millis(timeouts.chunk_idle_ms.max(10));
    let req_deadline = Instant::now() + Duration::from_millis(timeouts.request_ms.max(20));

    let mut rx = tokio::select! {
        changed = cancel_rx.changed() => {
            if changed.is_ok() && *cancel_rx.borrow() {
                return Err((HttpFailureKind::ClientAborted499, 0));
            }
            return Err((HttpFailureKind::ClientAborted499, 0));
        }
        res = timeout(ttft_dur, transport.send_stream(req)) => {
            match res {
                Ok(Ok(rx)) => rx,
                Ok(Err(failure)) => return Err((failure, 0)),
                Err(_) => return Err((HttpFailureKind::TtftTimeout, 0)),
            }
        }
    };

    let mut emitted_tokens = 0usize;
    let mut final_text = String::new();
    let mut actual_total_tokens: Option<usize> = None;
    let mut got_first_content = false;

    loop {
        if *cancel_rx.borrow() {
            return Err((HttpFailureKind::ClientAborted499, emitted_tokens));
        }

        let remaining_req = req_deadline.saturating_duration_since(Instant::now());
        if remaining_req.is_zero() {
            return Err((HttpFailureKind::RequestTimeout, emitted_tokens));
        }

        let step_budget = if got_first_content {
            idle_dur.min(remaining_req)
        } else {
            ttft_dur.min(remaining_req)
        };

        let next_item = tokio::select! {
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    return Err((HttpFailureKind::ClientAborted499, emitted_tokens));
                }
                continue;
            }
            recv = timeout(step_budget, rx.recv()) => {
                match recv {
                    Ok(Some(item)) => item,
                    Ok(None) => break,
                    Err(_) => {
                        let kind = if got_first_content {
                            HttpFailureKind::ChunkIdleTimeout
                        } else {
                            HttpFailureKind::TtftTimeout
                        };
                        return Err((kind, emitted_tokens));
                    }
                }
            }
        };

        match next_item {
            Ok(StreamChunk::Keepalive) => {
                // Keepalive resets idle timer while reasoning models emit `<think>`.
            }
            Ok(StreamChunk::ReasoningDelta(delta)) => {
                got_first_content = true;
                session.append_stream_reasoning(&delta);
                if let Some(tx) = event_tx {
                    let _ = tx
                        .send(UiEvent::StreamDelta {
                            thread_id: thread_id.to_string(),
                            text_delta: String::new(),
                            reasoning_delta: delta,
                        })
                        .await;
                }
            }
            Ok(StreamChunk::TextDelta(delta)) => {
                got_first_content = true;
                emitted_tokens += delta.len().div_ceil(4).max(1);
                final_text.push_str(&delta);
                session.append_stream_text(&delta);
                if let Some(tx) = event_tx {
                    let _ = tx
                        .send(UiEvent::StreamDelta {
                            thread_id: thread_id.to_string(),
                            text_delta: delta,
                            reasoning_delta: String::new(),
                        })
                        .await;
                }
            }
            Ok(StreamChunk::ToolCall {
                id,
                name,
                args_json,
            }) => {
                got_first_content = true;
                if !session.is_tool_call_completed(&id) {
                    session.push_stream_tool_call(id, name, args_json);
                }
            }
            Ok(StreamChunk::Usage {
                prompt_tokens,
                completion_tokens,
            }) => {
                let est_prompt = estimator.estimate_cir_messages(&session.messages);
                estimator.observe_actual(est_prompt, prompt_tokens);
                actual_total_tokens = Some(prompt_tokens + completion_tokens);
            }
            Ok(StreamChunk::Done) => break,
            Err(failure) => return Err((failure, emitted_tokens)),
        }
    }

    let has_tool_or_reasoning = session
        .streaming_buffer
        .as_ref()
        .is_some_and(|b| !b.tool_calls.is_empty() || !b.reasoning.trim().is_empty());
    if final_text.trim().is_empty() && !has_tool_or_reasoning {
        return Err((
            HttpFailureKind::EmbeddedErrorIn200 {
                code: String::from("empty_response"),
                message: String::from("El proveedor cerró la respuesta sin texto."),
            },
            emitted_tokens,
        ));
    }

    let est_completion = estimator.estimate_text(&final_text);
    session.commit_stream(est_completion);
    let (usage_source, total_tokens) = match actual_total_tokens {
        Some(exact) => (ContextUsageSource::Exact, exact),
        None => (
            ContextUsageSource::Estimated,
            estimator.estimate_cir_messages(&session.messages),
        ),
    };

    Ok((final_text, usage_source, total_tokens))
}

fn format_failure_for_user(
    provider_id: &str,
    model_id: &str,
    failure: &HttpFailureKind,
    combo: &ComboConfig,
    redactor: &SecretRedactor,
) -> String {
    let raw = match failure {
        HttpFailureKind::ClientAborted499 => String::from("Solicitud cancelada por el usuario."),
        HttpFailureKind::RateLimited429 { retry_after_secs } => {
            let secs = retry_after_secs
                .unwrap_or(combo.base_cooldown_secs)
                .min(combo.max_trusted_cooldown_secs);
            format!(
                "Límite temporal HTTP 429 en {provider_id}/{model_id} (espera {secs}s o cambia de modelo)."
            )
        }
        HttpFailureKind::TransientUpstream { status } => {
            format!("Error de red o del proveedor {provider_id}/{model_id} (HTTP {status}).")
        }
        HttpFailureKind::EmbeddedErrorIn200 { code, message } => {
            format!("Error de {provider_id}/{model_id} ({code}): {message}")
        }
        HttpFailureKind::TtftTimeout => format!(
            "Tiempo de espera agotado (TTFT) esperando respuesta de {provider_id}/{model_id}."
        ),
        HttpFailureKind::ChunkIdleTimeout => format!(
            "El flujo de {provider_id}/{model_id} dejó de enviar datos a mitad de la respuesta."
        ),
        HttpFailureKind::RequestTimeout => {
            format!("La petición a {provider_id}/{model_id} superó el tiempo máximo permitido.")
        }
        HttpFailureKind::BadRequest400 {
            context_overflow,
            message,
        } => {
            if *context_overflow {
                format!(
                    "El historial excedió el contexto máximo de {provider_id}/{model_id} ({message})."
                )
            } else {
                format!("Petición rechazada por {provider_id}/{model_id} (HTTP 400): {message}")
            }
        }
        HttpFailureKind::AuthOrBilling { status, reason } => format!(
            "Error de credencial o cuenta en {provider_id} (HTTP {status}): {reason}. Revisa tu API key en Ajustes."
        ),
        HttpFailureKind::ModelPaidOnlyOrQuotaZero { status, reason } => format!(
            "'{model_id}' ({provider_id}) devolvió cuota gratuita 0 / Solo pago (HTTP {status}: {reason})."
        ),
        HttpFailureKind::ModelRetiredOrNotFound { status, reason } => format!(
            "El modelo '{model_id}' ({provider_id}) fue retirado o no existe (HTTP {status}: {reason})."
        ),
    };
    redactor.redact(&raw)
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
