//! Central command registry, focus zones, and Build/Plan work modes.

use serde::{Deserialize, Serialize};

use crate::CommandId;

/// Active input focus zone ordered by dispatch precedence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusZone {
    /// Approval modal or inline permission queue (highest priority).
    ApprovalQueue,
    /// Embedded PTY terminal (strict pass-through except explicit allowlist).
    EmbeddedTerminal,
    /// Chat prompt input editor.
    ChatInput,
    /// Multi-agent dashboard view.
    MultiAgentView,
    /// Application-wide global shortcuts.
    Global,
}

/// Primary agent work mode (`Build` vs read-only `Plan`, toggled via `Mod+Shift+B`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkMode {
    /// Agent may propose file edits and tool executions (subject to Safe/Turbo policy).
    #[default]
    Build,
    /// Read-only planning mode: write/edit tools are denied by default.
    Plan,
}

impl WorkMode {
    /// Toggles between `Build` and `Plan`.
    pub fn toggle(self) -> Self {
        match self {
            Self::Build => Self::Plan,
            Self::Plan => Self::Build,
        }
    }

    /// Returns `true` only when write/edit operations are permitted by work mode.
    pub fn allows_write_tools(self) -> bool {
        matches!(self, Self::Build)
    }
}

/// Execution safety policy for tool calls inside `Build` mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    /// Commands/edits outside read-only allowlist require explicit user approval.
    #[default]
    Safe,
    /// Continuous execution with guardrails and automatic checkpoints (Phase 2a).
    Turbo,
}

/// UI complexity level exposed by ARCcode AGY (`Simplified` vs `Engineering`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiExperienceMode {
    /// Everyday calm interface with summary cards and plain-language labels.
    #[default]
    Simplified,
    /// Full engineering interface with diffs, terminals, and multi-agent controls.
    Engineering,
}

impl UiExperienceMode {
    /// Toggles between `Simplified` and `Engineering`.
    pub fn toggle(self) -> Self {
        match self {
            Self::Simplified => Self::Engineering,
            Self::Engineering => Self::Simplified,
        }
    }
}

/// Logical grouping for commands in palette and quick-help views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandCategory {
    Navigation,
    Chat,
    Mode,
    Safety,
    Settings,
    Help,
}

/// Canonical definition of an executable ARCcode command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandSpec {
    /// Stable command identifier.
    pub id: CommandId,
    /// Localization key for UI labels and palette entries.
    pub title_key: String,
    /// Logical command category.
    pub category: CommandCategory,
    /// Focus zones where this command can be triggered directly.
    pub allowed_zones: Vec<FocusZone>,
    /// Whether triggering requires explicit user confirmation.
    pub requires_confirmation: bool,
    /// JSON Schema describing accepted command arguments.
    pub args_schema: serde_json::Value,
}

/// Single source of truth for every command invocable from UI, keyboard, or slash input.
#[derive(Debug, Clone)]
pub struct CommandRegistry {
    specs: Vec<CommandSpec>,
}

impl Default for CommandRegistry {
    fn default() -> Self {
        Self::default_mvp()
    }
}

impl CommandRegistry {
    /// Builds the Phase 1 MVP command registry.
    pub fn default_mvp() -> Self {
        let specs = vec![
            spec(
                "mode.toggle_build_plan",
                "cmd.mode.toggle_build_plan",
                CommandCategory::Mode,
                vec![FocusZone::Global, FocusZone::ChatInput],
                false,
            ),
            spec(
                "agent.toggle_mode",
                "cmd.agent.toggle_mode",
                CommandCategory::Safety,
                vec![FocusZone::Global],
                true,
            ),
            spec(
                "command.palette",
                "cmd.command.palette",
                CommandCategory::Navigation,
                vec![FocusZone::Global, FocusZone::EmbeddedTerminal],
                false,
            ),
            spec(
                "model.picker",
                "cmd.model.picker",
                CommandCategory::Chat,
                vec![FocusZone::Global, FocusZone::ChatInput],
                false,
            ),
            spec(
                "models.refresh",
                "cmd.models.refresh",
                CommandCategory::Settings,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "models.verify_free",
                "cmd.models.verify_free",
                CommandCategory::Settings,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "combo.apply_substitutions",
                "cmd.combo.apply_substitutions",
                CommandCategory::Settings,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "sidebar.toggle",
                "cmd.sidebar.toggle",
                CommandCategory::Navigation,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "thread.new",
                "cmd.thread.new",
                CommandCategory::Chat,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "thread.close",
                "cmd.thread.close",
                CommandCategory::Chat,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "thread.next",
                "cmd.thread.next",
                CommandCategory::Navigation,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "thread.prev",
                "cmd.thread.prev",
                CommandCategory::Navigation,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "chat.focus",
                "cmd.chat.focus",
                CommandCategory::Navigation,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "chat.send",
                "cmd.chat.send",
                CommandCategory::Chat,
                vec![FocusZone::ChatInput],
                false,
            ),
            spec(
                "search.history",
                "cmd.search.history",
                CommandCategory::Navigation,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "agent.stop_current",
                "cmd.agent.stop_current",
                CommandCategory::Safety,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "agent.emergency_stop",
                "cmd.agent.emergency_stop",
                CommandCategory::Safety,
                vec![
                    FocusZone::Global,
                    FocusZone::ChatInput,
                    FocusZone::ApprovalQueue,
                    FocusZone::EmbeddedTerminal,
                    FocusZone::MultiAgentView,
                ],
                false,
            ),
            spec(
                "approvals.focus",
                "cmd.approvals.focus",
                CommandCategory::Safety,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "ui.toggle_density_mode",
                "cmd.ui.toggle_density_mode",
                CommandCategory::Settings,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "settings.open",
                "cmd.settings.open",
                CommandCategory::Settings,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "help.shortcuts",
                "cmd.help.shortcuts",
                CommandCategory::Help,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "layout.leader",
                "cmd.layout.leader",
                CommandCategory::Navigation,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "terminal.exit_focus",
                "cmd.terminal.exit_focus",
                CommandCategory::Navigation,
                vec![FocusZone::EmbeddedTerminal],
                false,
            ),
            spec(
                "terminal.toggle",
                "cmd.terminal.toggle",
                CommandCategory::Navigation,
                vec![FocusZone::Global, FocusZone::EmbeddedTerminal],
                false,
            ),
            spec(
                "diffs.toggle",
                "cmd.diffs.toggle",
                CommandCategory::Navigation,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "diffs.revert_agent",
                "cmd.diffs.revert_agent",
                CommandCategory::Safety,
                vec![FocusZone::Global],
                true,
            ),
            spec(
                "chat.undo",
                "cmd.chat.undo",
                CommandCategory::Chat,
                vec![FocusZone::ChatInput, FocusZone::Global],
                false,
            ),
            spec(
                "chat.redo",
                "cmd.chat.redo",
                CommandCategory::Chat,
                vec![FocusZone::ChatInput, FocusZone::Global],
                false,
            ),
            spec(
                "mode.toggle_turbo",
                "cmd.mode.toggle_turbo",
                CommandCategory::Safety,
                vec![FocusZone::Global],
                false,
            ),
            spec(
                "cli.launch_pilot",
                "cmd.cli.launch_pilot",
                CommandCategory::Navigation,
                vec![FocusZone::Global],
                false,
            ),
        ];

        Self { specs }
    }

    /// Looks up a command specification by ID.
    pub fn get(&self, id: &CommandId) -> Option<&CommandSpec> {
        self.specs.iter().find(|s| &s.id == id)
    }

    /// Returns all registered commands in stable order.
    pub fn list(&self) -> &[CommandSpec] {
        &self.specs
    }

    /// Returns `true` if `id` is registered and allowed in `zone`.
    pub fn is_allowed_in(&self, id: &CommandId, zone: FocusZone) -> bool {
        self.get(id)
            .is_some_and(|s| s.allowed_zones.contains(&zone))
    }
}

fn spec(
    id: &str,
    title_key: &str,
    category: CommandCategory,
    allowed_zones: Vec<FocusZone>,
    requires_confirmation: bool,
) -> CommandSpec {
    CommandSpec {
        id: CommandId::new(id),
        title_key: String::from(title_key),
        category,
        allowed_zones,
        requires_confirmation,
        args_schema: serde_json::json!({ "type": "object" }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_mode_plan_denies_write_tools_and_toggles() {
        assert!(WorkMode::Build.allows_write_tools());
        assert!(!WorkMode::Plan.allows_write_tools());
        assert_eq!(WorkMode::Build.toggle(), WorkMode::Plan);
        assert_eq!(WorkMode::Plan.toggle(), WorkMode::Build);
    }

    #[test]
    fn registry_contains_core_mvp_commands() {
        let reg = CommandRegistry::default_mvp();
        assert!(reg.is_allowed_in(&CommandId::new("mode.toggle_build_plan"), FocusZone::Global));
        assert!(reg.is_allowed_in(
            &CommandId::new("agent.emergency_stop"),
            FocusZone::EmbeddedTerminal
        ));
        assert!(!reg.is_allowed_in(&CommandId::new("chat.send"), FocusZone::Global));
    }
}
