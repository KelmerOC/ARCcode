//! Deterministic combo routing, circuit breaker (`max_trusted_cooldown`),
//! `HTTP 499` cancellation guard, and embedded `HTTP 200` error inspection.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::guard::{GuardRejection, ModelCapabilities, TurnRequirements, evaluate_candidate};

/// Unique key isolating circuit-breaker state per `(provider, model, account)`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CandidateKey {
    pub provider_id: String,
    pub model_id: String,
    pub account_id: String,
}

/// Weighted candidate inside a normal combo chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComboCandidate {
    pub key: CandidateKey,
    pub tier: u8,
    pub weight: u32,
    pub capabilities: ModelCapabilities,
}

/// Policy when no candidate matches turn capability requirements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnCapabilityMismatch {
    #[default]
    DowngradeCompatible,
    PauseAndAsk,
}

/// Policy when every candidate in a combo is unavailable or cooling down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnAllFailed {
    #[default]
    PauseAndNotify,
    WaitShortestCooldown,
    FallbackLocalOllama,
}

/// Differentiated timeouts for thinking models vs hung TCP streams.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeoutConfig {
    /// Time-to-first-token timeout after HTTP 200 OK (default: 10 s).
    pub ttft_ms: u64,
    /// Idle gap between chunks/reasoning/keepalive pings (default: 18 s).
    pub chunk_idle_ms: u64,
    /// Absolute ceiling per turn (default: 120 s).
    pub request_ms: u64,
}

impl Default for TimeoutConfig {
    fn default() -> Self {
        Self {
            ttft_ms: 10_000,
            chunk_idle_ms: 18_000,
            request_ms: 120_000,
        }
    }
}

/// Normal combo definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComboConfig {
    pub id: String,
    pub name: String,
    pub candidates: Vec<ComboCandidate>,
    pub on_capability_mismatch: OnCapabilityMismatch,
    pub on_all_failed: OnAllFailed,
    pub allowed_fails: u32,
    pub base_cooldown_secs: u64,
    /// Upper bound preventing 7-day weekly reset headers from locking out accounts.
    pub max_trusted_cooldown_secs: u64,
    pub timeouts: TimeoutConfig,
}

impl Default for ComboConfig {
    fn default() -> Self {
        Self {
            id: String::from("tier1-free"),
            name: String::from("Tier 1 Free Combo"),
            candidates: Vec::new(),
            on_capability_mismatch: OnCapabilityMismatch::DowngradeCompatible,
            on_all_failed: OnAllFailed::PauseAndNotify,
            allowed_fails: 2,
            base_cooldown_secs: 20,
            max_trusted_cooldown_secs: 300,
            timeouts: TimeoutConfig::default(),
        }
    }
}

/// Circuit breaker state for a single [`CandidateKey`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CircuitState {
    Closed { consecutive_fails: u32 },
    Open { reopen_at_ms: u64 },
    HalfOpen,
}

impl Default for CircuitState {
    fn default() -> Self {
        Self::Closed {
            consecutive_fails: 0,
        }
    }
}

/// Strict classification of HTTP/stream failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpFailureKind {
    /// Client/user cancelled stream (`HTTP 499`): never retry or open circuit.
    ClientAborted499,
    /// Rate limit (`429`), separate from OAuth credential errors.
    RateLimited429 { retry_after_secs: Option<u64> },
    /// Upstream transient failure (`502`, `503`, `529`, or network/TLS drop).
    TransientUpstream { status: u16 },
    /// Error payload embedded inside an `HTTP 200 OK` response body/SSE frame.
    EmbeddedErrorIn200 { code: String, message: String },
    /// Time-to-first-token timeout elapsed before any content arrived.
    TtftTimeout,
    /// No chunk or keepalive arrived within `chunk_idle_ms`.
    ChunkIdleTimeout,
    /// Overall request timeout exceeded.
    RequestTimeout,
    /// `400 Bad Request` — never rotate blindly.
    BadRequest400 {
        context_overflow: bool,
        message: String,
    },
    /// `401` / `402` / `403` / `invalid_grant` credential or account-wide billing failure.
    AuthOrBilling { status: u16, reason: String },
    /// Specific model requires a paid plan or has zero free-tier quota (`limit: 0`, `402`, `403 billing`).
    /// Excludes only that model without disabling healthy free models on the same key.
    ModelPaidOnlyOrQuotaZero { status: u16, reason: String },
    /// Model was retired or removed upstream (`404` / `model_not_found`).
    ModelRetiredOrNotFound { status: u16, reason: String },
}

/// Action returned by [`ComboRouter::record_failure`] or [`ComboRouter::select_next_candidate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailoverDecision {
    AbortClientCancelled,
    RotateToNext { reason: String, cooldown_ms: u64 },
    SkipModelAndRotate { model_id: String, reason: String },
    CompactAndRetry,
    DisableAccountAndRotate { account_id: String },
    DisableAccountAndStop { account_id: String, reason: String },
    PauseAndReport { reason: String },
    FallbackToOllama,
}

/// Deterministic combo router and circuit-breaker state machine.
#[derive(Debug, Default)]
pub struct ComboRouter {
    circuits: BTreeMap<CandidateKey, CircuitState>,
    disabled_accounts: BTreeMap<(String, String), String>,
    paid_or_retired_models: BTreeMap<CandidateKey, String>,
}

impl ComboRouter {
    /// Creates a fresh router with all circuits closed.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the current circuit state for `key`.
    pub fn circuit_state(&self, key: &CandidateKey) -> CircuitState {
        self.circuits.get(key).copied().unwrap_or_default()
    }

    /// Returns `true` if `(provider_id, account_id)` was disabled by auth/billing errors.
    pub fn is_account_disabled(&self, provider_id: &str, account_id: &str) -> bool {
        self.disabled_accounts
            .contains_key(&(provider_id.to_string(), account_id.to_string()))
    }

    /// Returns `true` if this specific `(provider, model, account)` candidate was marked
    /// `PaidOnly` or retired.
    pub fn is_model_excluded(&self, key: &CandidateKey) -> bool {
        self.paid_or_retired_models.contains_key(key)
    }

    /// Marks a specific candidate as `PaidOnly`/retired so future selections skip it.
    pub fn mark_model_paid_only(&mut self, key: CandidateKey, reason: String) {
        self.paid_or_retired_models.insert(key, reason);
    }

    /// Clears model-level `PaidOnly` overrides and disabled-account state for `provider_id`
    /// (called when the user rotates API keys or forces a catalog refresh).
    pub fn clear_provider_paid_overrides(&mut self, provider_id: &str) {
        self.paid_or_retired_models
            .retain(|k, _| k.provider_id != provider_id);
        self.disabled_accounts
            .retain(|(prov, _), _| prov != provider_id);
    }

    /// Resets circuit breaker state to `Closed` after a healthy turn.
    pub fn record_success(&mut self, key: &CandidateKey) {
        self.circuits.insert(
            key.clone(),
            CircuitState::Closed {
                consecutive_fails: 0,
            },
        );
    }

    /// Applies strict error classification and updates circuit state.
    pub fn record_failure(
        &mut self,
        combo: &ComboConfig,
        key: &CandidateKey,
        failure: &HttpFailureKind,
        now_ms: u64,
        emitted_tokens: usize,
    ) -> FailoverDecision {
        match failure {
            HttpFailureKind::ClientAborted499 => FailoverDecision::AbortClientCancelled,
            HttpFailureKind::BadRequest400 {
                context_overflow,
                message,
            } => {
                if *context_overflow {
                    FailoverDecision::CompactAndRetry
                } else {
                    FailoverDecision::PauseAndReport {
                        reason: format!("HTTP 400 Bad Request: {message}"),
                    }
                }
            }
            HttpFailureKind::AuthOrBilling { status, reason } => {
                self.disabled_accounts.insert(
                    (key.provider_id.clone(), key.account_id.clone()),
                    reason.clone(),
                );
                let has_alternate_account = combo.candidates.iter().any(|c| {
                    !self.is_account_disabled(&c.key.provider_id, &c.key.account_id)
                        && c.key != *key
                });
                if has_alternate_account {
                    FailoverDecision::DisableAccountAndRotate {
                        account_id: key.account_id.clone(),
                    }
                } else {
                    FailoverDecision::DisableAccountAndStop {
                        account_id: key.account_id.clone(),
                        reason: format!("HTTP {status}: {reason}"),
                    }
                }
            }
            HttpFailureKind::ModelPaidOnlyOrQuotaZero { status, reason }
            | HttpFailureKind::ModelRetiredOrNotFound { status, reason } => {
                self.paid_or_retired_models
                    .insert(key.clone(), reason.clone());
                let has_alternate = combo.candidates.iter().any(|c| {
                    c.key != *key
                        && !self.is_account_disabled(&c.key.provider_id, &c.key.account_id)
                        && !self.is_model_excluded(&c.key)
                });
                if has_alternate {
                    FailoverDecision::SkipModelAndRotate {
                        model_id: key.model_id.clone(),
                        reason: format!("HTTP {status}: {reason}"),
                    }
                } else {
                    FailoverDecision::PauseAndReport {
                        reason: format!("HTTP {status}: {reason}"),
                    }
                }
            }
            HttpFailureKind::RateLimited429 { retry_after_secs } => {
                let raw_secs = retry_after_secs.unwrap_or(combo.base_cooldown_secs);
                let bounded_secs = raw_secs.min(combo.max_trusted_cooldown_secs);
                let cooldown_ms = bounded_secs.saturating_mul(1_000);
                self.circuits.insert(
                    key.clone(),
                    CircuitState::Open {
                        reopen_at_ms: now_ms.saturating_add(cooldown_ms),
                    },
                );
                if emitted_tokens == 0 {
                    FailoverDecision::RotateToNext {
                        reason: format!("HTTP 429 (cooldown {bounded_secs}s)"),
                        cooldown_ms,
                    }
                } else {
                    FailoverDecision::PauseAndReport {
                        reason: format!(
                            "Stream interrupted by HTTP 429 after emitting {emitted_tokens} tokens"
                        ),
                    }
                }
            }
            HttpFailureKind::TransientUpstream { status } => {
                self.trip_transient(combo, key, now_ms, emitted_tokens, format!("HTTP {status}"))
            }
            HttpFailureKind::EmbeddedErrorIn200 { code, message } => self.trip_transient(
                combo,
                key,
                now_ms,
                emitted_tokens,
                format!("HTTP 200 embedded error ({code}): {message}"),
            ),
            HttpFailureKind::TtftTimeout => self.trip_transient(
                combo,
                key,
                now_ms,
                emitted_tokens,
                String::from("TTFT timeout"),
            ),
            HttpFailureKind::ChunkIdleTimeout => self.trip_transient(
                combo,
                key,
                now_ms,
                emitted_tokens,
                String::from("Chunk idle timeout"),
            ),
            HttpFailureKind::RequestTimeout => self.trip_transient(
                combo,
                key,
                now_ms,
                emitted_tokens,
                String::from("Request timeout"),
            ),
        }
    }

    fn trip_transient(
        &mut self,
        combo: &ComboConfig,
        key: &CandidateKey,
        now_ms: u64,
        emitted_tokens: usize,
        reason: String,
    ) -> FailoverDecision {
        let prev = self.circuit_state(key);
        let fails = match prev {
            CircuitState::Closed { consecutive_fails } => consecutive_fails.saturating_add(1),
            CircuitState::HalfOpen | CircuitState::Open { .. } => combo.allowed_fails.max(1),
        };
        let bounded_secs = combo
            .base_cooldown_secs
            .min(combo.max_trusted_cooldown_secs);
        let cooldown_ms = bounded_secs.saturating_mul(1_000);

        if fails >= combo.allowed_fails.max(1) {
            self.circuits.insert(
                key.clone(),
                CircuitState::Open {
                    reopen_at_ms: now_ms.saturating_add(cooldown_ms),
                },
            );
        } else {
            self.circuits.insert(
                key.clone(),
                CircuitState::Closed {
                    consecutive_fails: fails,
                },
            );
        }

        if emitted_tokens == 0 {
            FailoverDecision::RotateToNext {
                reason,
                cooldown_ms,
            }
        } else {
            FailoverDecision::PauseAndReport {
                reason: format!("{reason} after emitting {emitted_tokens} tokens"),
            }
        }
    }

    /// Selects the highest-priority healthy, capability-compatible candidate not yet tried.
    pub fn select_next_candidate<'a>(
        &mut self,
        combo: &'a ComboConfig,
        req: &TurnRequirements,
        tried: &[CandidateKey],
        now_ms: u64,
    ) -> Result<&'a ComboCandidate, FailoverDecision> {
        let mut eligible: Vec<&ComboCandidate> = combo
            .candidates
            .iter()
            .filter(|c| !tried.contains(&c.key))
            .filter(|c| !self.is_account_disabled(&c.key.provider_id, &c.key.account_id))
            .filter(|c| !self.is_model_excluded(&c.key))
            .filter(|c| evaluate_candidate(&c.capabilities, req).is_ok())
            .collect();

        if eligible.is_empty() {
            if combo.candidates.is_empty() {
                return Err(FailoverDecision::PauseAndReport {
                    reason: String::from(
                        "No hay proveedores configurados con modelos disponibles. Abre Ajustes (⚙) e ingresa una API key o inicia Ollama.",
                    ),
                });
            }

            let untried: Vec<&ComboCandidate> = combo
                .candidates
                .iter()
                .filter(|c| !tried.contains(&c.key))
                .collect();

            if untried.is_empty() {
                return Err(FailoverDecision::PauseAndReport {
                    reason: String::from("Todos los modelos candidatos fallaron en este turno."),
                });
            }

            for cand in &untried {
                if let Some(reason) = self
                    .disabled_accounts
                    .get(&(cand.key.provider_id.clone(), cand.key.account_id.clone()))
                {
                    return Err(FailoverDecision::PauseAndReport {
                        reason: format!(
                            "Credencial rechazada para {}: {reason}. Revisa tu API key en Ajustes (⚙).",
                            cand.key.provider_id
                        ),
                    });
                }
            }

            for cand in &untried {
                if let Some(reason) = self.paid_or_retired_models.get(&cand.key) {
                    return Err(FailoverDecision::PauseAndReport {
                        reason: format!(
                            "El modelo '{}' ({}) está marcado como Solo pago o retirado ({reason}). Elige otro modelo gratuito.",
                            cand.key.model_id, cand.key.provider_id
                        ),
                    });
                }
            }

            if let Some(cand) = untried.first()
                && let Err(rej) = evaluate_candidate(&cand.capabilities, req)
            {
                let detail = match rej {
                    GuardRejection::ExceedsContextWindow {
                        estimated,
                        max_context,
                    } => format!(
                        "El hilo supera la ventana de contexto de {}/{} (~{estimated} > {max_context} tokens).",
                        cand.key.provider_id, cand.key.model_id
                    ),
                    GuardRejection::ExceedsEffectiveTpmCap {
                        estimated,
                        effective_tpm_cap,
                    } => format!(
                        "La petición supera el límite TPM de {}/{} (~{estimated} > {effective_tpm_cap} tokens/min).",
                        cand.key.provider_id, cand.key.model_id
                    ),
                    GuardRejection::MissingToolSupport => format!(
                        "El modelo {}/{} no soporta herramientas requeridas para este turno.",
                        cand.key.provider_id, cand.key.model_id
                    ),
                    GuardRejection::MissingJsonSchemaSupport => format!(
                        "El modelo {}/{} no soporta JSON Schema requerido para este turno.",
                        cand.key.provider_id, cand.key.model_id
                    ),
                    GuardRejection::MissingVisionSupport => format!(
                        "El modelo {}/{} no soporta entrada visual requerida para este turno.",
                        cand.key.provider_id, cand.key.model_id
                    ),
                };
                return Err(FailoverDecision::PauseAndReport { reason: detail });
            }

            return Err(FailoverDecision::PauseAndReport {
                reason: String::from(
                    "No se pudo seleccionar un candidato compatible para este turno.",
                ),
            });
        }

        eligible.sort_by(|a, b| a.tier.cmp(&b.tier).then_with(|| b.weight.cmp(&a.weight)));

        let mut shortest_open: Option<(&ComboCandidate, u64)> = None;
        for cand in &eligible {
            let state = self.circuit_state(&cand.key);
            match state {
                CircuitState::Closed { .. } | CircuitState::HalfOpen => return Ok(*cand),
                CircuitState::Open { reopen_at_ms } => {
                    if now_ms >= reopen_at_ms {
                        self.circuits
                            .insert(cand.key.clone(), CircuitState::HalfOpen);
                        return Ok(*cand);
                    }
                    let replace = shortest_open.is_none_or(|(_, best)| reopen_at_ms < best);
                    if replace {
                        shortest_open = Some((*cand, reopen_at_ms));
                    }
                }
            }
        }

        // Safety valve or `on_all_failed` policy when all eligible candidates are Open.
        match combo.on_all_failed {
            OnAllFailed::WaitShortestCooldown => {
                if let Some((cand, _)) = shortest_open {
                    self.circuits
                        .insert(cand.key.clone(), CircuitState::HalfOpen);
                    Ok(cand)
                } else {
                    Err(FailoverDecision::PauseAndReport {
                        reason: String::from("Todos los modelos del combo fallaron."),
                    })
                }
            }
            OnAllFailed::FallbackLocalOllama => Err(FailoverDecision::FallbackToOllama),
            OnAllFailed::PauseAndNotify => {
                let reason = if let Some((cand, reopen_at_ms)) = shortest_open {
                    let remaining_secs = reopen_at_ms.saturating_sub(now_ms).div_ceil(1_000).max(1);
                    format!(
                        "El modelo '{}' ({}) está en pausa temporal por error o límite reciente (reintenta en {remaining_secs}s).",
                        cand.key.model_id, cand.key.provider_id
                    )
                } else {
                    String::from(
                        "Todos los modelos activos están en pausa temporal por límite de cuota; intenta de nuevo en unos segundos.",
                    )
                };
                Err(FailoverDecision::PauseAndReport { reason })
            }
        }
    }
}

/// Inspects parsed JSON bodies/events for provider errors embedded inside `HTTP 200 OK`.
pub fn detect_embedded_200_error(payload: &serde_json::Value) -> Option<(String, String)> {
    if let Some(err) = payload.get("error") {
        if let Some(msg) = err.as_str() {
            return Some((String::from("embedded_error"), msg.to_string()));
        }
        if let Some(obj) = err.as_object() {
            let code = obj
                .get("code")
                .and_then(|v| v.as_str().or_else(|| v.as_u64().map(|_| "numeric")))
                .unwrap_or("upstream_error")
                .to_string();
            let message = obj
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("Embedded error in HTTP 200 payload")
                .to_string();
            return Some((code, message));
        }
    }

    if payload.get("status").and_then(|v| v.as_str()) == Some("error") {
        let message = payload
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("Upstream status=error in HTTP 200 payload")
            .to_string();
        return Some((String::from("status_error"), message));
    }

    if let Some(choices) = payload.get("choices").and_then(|v| v.as_array())
        && let Some(first) = choices.first()
        && first.get("finish_reason").and_then(|v| v.as_str()) == Some("error")
    {
        return Some((
            String::from("finish_reason_error"),
            String::from("Stream finished with finish_reason=error"),
        ));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mk_candidate(provider: &str, model: &str, account: &str, tier: u8) -> ComboCandidate {
        ComboCandidate {
            key: CandidateKey {
                provider_id: provider.to_string(),
                model_id: model.to_string(),
                account_id: account.to_string(),
            },
            tier,
            weight: 100,
            capabilities: ModelCapabilities {
                max_context_tokens: 128_000,
                effective_tpm_cap: None,
                supports_tools: true,
                supports_json_schema: true,
                supports_vision: false,
            },
        }
    }

    #[test]
    fn http_499_aborts_immediately_with_zero_retries_and_closed_circuit() {
        let combo = ComboConfig {
            candidates: vec![mk_candidate("cerebras", "llama", "acc1", 1)],
            ..Default::default()
        };
        let mut router = ComboRouter::new();
        let key = combo.candidates[0].key.clone();

        let decision =
            router.record_failure(&combo, &key, &HttpFailureKind::ClientAborted499, 1_000, 0);
        assert_eq!(decision, FailoverDecision::AbortClientCancelled);
        assert_eq!(
            router.circuit_state(&key),
            CircuitState::Closed {
                consecutive_fails: 0
            }
        );
    }

    #[test]
    fn rate_limit_429_respects_max_trusted_cooldown_and_keeps_oauth_healthy() {
        let combo = ComboConfig {
            candidates: vec![
                mk_candidate("cerebras", "qwen", "acc1", 1),
                mk_candidate("ai_studio", "gemini-flash", "acc2", 2),
            ],
            max_trusted_cooldown_secs: 120,
            ..Default::default()
        };
        let mut router = ComboRouter::new();
        let first = combo.candidates[0].key.clone();

        // 7-day header (604_800s) is clamped to 120s.
        let decision = router.record_failure(
            &combo,
            &first,
            &HttpFailureKind::RateLimited429 {
                retry_after_secs: Some(604_800),
            },
            10_000,
            0,
        );
        assert_eq!(
            decision,
            FailoverDecision::RotateToNext {
                reason: String::from("HTTP 429 (cooldown 120s)"),
                cooldown_ms: 120_000,
            }
        );
        assert!(!router.is_account_disabled("cerebras", "acc1"));
        assert_eq!(
            router.circuit_state(&first),
            CircuitState::Open {
                reopen_at_ms: 130_000
            }
        );

        let req = TurnRequirements {
            estimated_prompt_tokens: 1_000,
            needs_tools: true,
            needs_json_schema: false,
            needs_vision: false,
        };
        let next = router
            .select_next_candidate(&combo, &req, &[], 10_000)
            .expect("second candidate selected");
        assert_eq!(next.key.provider_id, "ai_studio");
    }

    #[test]
    fn detects_embedded_errors_in_http_200() {
        let payload = json!({
            "error": {
                "code": "rate_limit_exceeded",
                "message": "quota exhausted upstream"
            }
        });
        let detected = detect_embedded_200_error(&payload);
        assert_eq!(
            detected,
            Some((
                String::from("rate_limit_exceeded"),
                String::from("quota exhausted upstream")
            ))
        );
    }

    #[test]
    fn router_reports_exact_cause_instead_of_generic_missing_provider_message() {
        let mut router = ComboRouter::new();
        let combo = ComboConfig {
            candidates: vec![mk_candidate(
                "openrouter",
                "meta/muse-ember-1.1:free",
                "default",
                2,
            )],
            ..Default::default()
        };
        let key = combo.candidates[0].key.clone();
        let req = TurnRequirements {
            estimated_prompt_tokens: 100,
            needs_tools: false,
            needs_json_schema: false,
            needs_vision: false,
        };

        // 1. Open cooldown reports exact model + remaining seconds.
        let _ = router.record_failure(
            &combo,
            &key,
            &HttpFailureKind::RateLimited429 {
                retry_after_secs: Some(15),
            },
            1_000,
            0,
        );
        let err_cd = router
            .select_next_candidate(&combo, &req, &[], 2_000)
            .expect_err("open cooldown");
        match err_cd {
            FailoverDecision::PauseAndReport { reason } => {
                assert!(!reason.contains("Ningún proveedor configurado"));
                assert!(reason.contains("meta/muse-ember-1.1:free"));
                assert!(reason.contains("14s"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        // 2. PaidOnly exclusion reports exact model + reason.
        router.clear_provider_paid_overrides("openrouter");
        router.mark_model_paid_only(key.clone(), String::from("limit: 0"));
        let err_paid = router
            .select_next_candidate(&combo, &req, &[], 2_000)
            .expect_err("paid exclusion");
        match err_paid {
            FailoverDecision::PauseAndReport { reason } => {
                assert!(!reason.contains("Ningún proveedor configurado"));
                assert!(reason.contains("Solo pago"));
                assert!(reason.contains("meta/muse-ember-1.1:free"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        // 3. Context limit rejection reports exact token mismatch.
        router.clear_provider_paid_overrides("openrouter");
        let huge_req = TurnRequirements {
            estimated_prompt_tokens: 500_000,
            needs_tools: false,
            needs_json_schema: false,
            needs_vision: false,
        };
        let err_ctx = router
            .select_next_candidate(&combo, &huge_req, &[], 2_000)
            .expect_err("context overflow");
        match err_ctx {
            FailoverDecision::PauseAndReport { reason } => {
                assert!(!reason.contains("Ningún proveedor configurado"));
                assert!(reason.contains("ventana de contexto"));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
