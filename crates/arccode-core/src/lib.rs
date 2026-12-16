#![forbid(unsafe_code)]

//! Pure domain core for ARCcode.
//!
//! `arccode-core` contains zero UI, network, filesystem, or OS-specific
//! dependencies. All crates depend inward on these contracts.

pub mod cir;
pub mod commands;
pub mod context_trim;
pub mod guard;
pub mod keymap;
pub mod model_discovery;
pub mod router;
pub mod schema;
pub mod traits;
pub mod ui_utils;

use serde::{Deserialize, Serialize};

use crate::commands::WorkMode;
use crate::guard::ContextMeter;
use crate::model_discovery::{ComboSubstitutionWarning, ProviderCatalogSnapshot};

/// Official application display name.
pub const APP_NAME: &str = "ARCcode";

/// Official CLI/desktop binary name.
pub const BINARY_NAME: &str = "arccode";

/// Current JSON document schema version.
pub const CURRENT_SCHEMA_VERSION: u32 = schema::SCHEMA_VERSION_V1;

/// Unique identifier for an action registered in `CommandRegistry`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CommandId(pub String);

impl CommandId {
    /// Creates a new [`CommandId`] from any string-like value.
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

/// Decoupled command message sent from `arccode-ui` to `arccode-runtime`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandInvocation {
    /// Identifier of the invoked command.
    pub id: CommandId,
    /// Structured JSON payload for command parameters.
    pub args: serde_json::Value,
}

/// Decoupled event emitted from `arccode-runtime` toward `arccode-ui`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiEvent {
    /// Signals that the runtime initialized cleanly.
    Ready { app_version: String },
    /// Informational status notice for the user interface.
    Notice { message: String },
    /// Active thread work mode (`Build` vs `Plan`) updated.
    WorkModeChanged { thread_id: String, mode: WorkMode },
    /// Streaming assistant text/reasoning delta.
    StreamDelta {
        thread_id: String,
        text_delta: String,
        reasoning_delta: String,
    },
    /// Assistant turn finished cleanly with provider/model attribution.
    TurnCompleted {
        thread_id: String,
        provider_id: String,
        model_id: String,
        final_text: String,
    },
    /// Automatic combo failover notice displayed inline in chat bar.
    FailoverNotice {
        thread_id: String,
        from_candidate: String,
        to_candidate: String,
        reason: String,
    },
    /// Safe Mode execution requests explicit user approval.
    ApprovalRequested {
        request_id: String,
        thread_id: String,
        command_preview: String,
        is_write_action: bool,
    },
    /// Safe Mode approval request settled or cancelled.
    ApprovalResolved {
        request_id: String,
        approved: bool,
        reason: Option<String>,
    },
    /// Sanitized ANSI/plain command output streamed to the lightweight viewer.
    AnsiOutputLine {
        thread_id: String,
        line: String,
        truncated_log_path: Option<String>,
    },
    /// Updated context consumption bar (`Exact` vs `Estimated`).
    ContextMeterUpdated {
        thread_id: String,
        meter: ContextMeter,
    },
    /// Emergency stop (`Mod+Shift+Backspace`) completed.
    EmergencyStopped { cancelled_approvals: usize },
    /// Updated catalog snapshot for one provider (live, SQLite cache, or offline fallback).
    CatalogUpdated { snapshot: ProviderCatalogSnapshot },
    /// Progress and summary of lightweight per-key free-tier verification (`maxOutputTokens: 1`).
    FreeVerificationStatus {
        provider_id: String,
        in_progress: bool,
        checked: usize,
        total: usize,
        verified_free: usize,
        marked_paid: usize,
    },
    /// Combo health warnings when a combo references retired or paid-only models.
    ComboHealthWarnings {
        warnings: Vec<ComboSubstitutionWarning>,
    },
    /// Automatic self-healing marked a model `PaidOnly` after a free-tier quota-0/billing failure.
    ModelMarkedPaidOnly {
        provider_id: String,
        model_id: String,
        reason: String,
    },
    /// Live runtime failure degraded a model (`Timeout 20s`, `429`, `Solo tools`, `Error`)
    /// so it moves to the bottom with `✕` and is excluded from `Combo Auto` until refresh.
    ModelProbeDegraded {
        provider_id: String,
        model_id: String,
        short_tag: String,
        reason: String,
    },
    /// Providers that currently have credentials configured (or local availability like Ollama).
    ProviderStatusUpdated { configured_providers: Vec<String> },
    /// Recoverable error surfaced to the UI.
    ErrorOccurred {
        thread_id: Option<String>,
        message: String,
    },
}
