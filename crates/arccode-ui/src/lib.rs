//! Interchangeable `iced 0.14.0` UI shell for ARCcode (`ADR-002` / `ADR-005`).
//!
//! Communicates exclusively via [`arccode_core::CommandInvocation`] and
//! [`arccode_core::UiEvent`] without coupling to runtime internals.

use arccode_core::{APP_NAME, CommandId, CommandInvocation};

/// Baseline shell configuration for Phase 0 initialization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiShellConfig {
    /// Window title displayed by the desktop shell.
    pub title: String,
    /// Identifier of the active JSON theme pack.
    pub initial_theme_name: String,
}

impl Default for UiShellConfig {
    fn default() -> Self {
        Self {
            title: String::from(APP_NAME),
            initial_theme_name: String::from("dark"),
        }
    }
}

impl UiShellConfig {
    /// Maps the initial shell theme configuration to an `iced::Theme`.
    pub fn default_iced_theme(&self) -> iced::Theme {
        match self.initial_theme_name.as_str() {
            "light" => iced::Theme::Light,
            _ => iced::Theme::Dark,
        }
    }

    /// Builds a baseline [`CommandInvocation`] to verify UI ↔ Core wiring.
    pub fn ping_command() -> CommandInvocation {
        CommandInvocation {
            id: CommandId::new("system.ping"),
            args: serde_json::json!({ "phase": "F0" }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_shell_defaults_and_iced_theme_work_headless() {
        let cfg = UiShellConfig::default();
        assert_eq!(cfg.title, "ARCcode");
        assert_eq!(cfg.default_iced_theme(), iced::Theme::Dark);

        let cmd = UiShellConfig::ping_command();
        assert_eq!(cmd.id.0, "system.ping");
    }
}
