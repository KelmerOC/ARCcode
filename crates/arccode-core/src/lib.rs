#![forbid(unsafe_code)]

//! Pure domain core for ARCcode.
//!
//! `arccode-core` contains zero UI, network, filesystem, or OS-specific
//! dependencies. All crates depend inward on these contracts.

pub mod schema;
pub mod traits;

use serde::{Deserialize, Serialize};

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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiEvent {
    /// Signals that the runtime initialized cleanly.
    Ready { app_version: String },
    /// Informational status notice for the user interface.
    Notice { message: String },
}
