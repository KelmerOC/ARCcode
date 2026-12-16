//! Isolated Claude Code (`claude`) pilot CLI adapter (`ADR-011`, `phase-2a.md`).

use arccode_core::agent_detect::{
    AgentState, CliDetectionManifest, CliHonestyMatrix, PatternRule, RegionSelector, StateMatchRule,
};
use arccode_core::schema::SCHEMA_VERSION_V1;
use arccode_core::traits::ExternalCliAdapter;

/// Embedded `schema_version: 1` JSON detection manifest for Claude Code.
pub const CLAUDE_MANIFEST_JSON: &str = r#"{
  "schema_version": 1,
  "cli_id": "claude",
  "osc_working_keywords": ["thinking", "working", "running"],
  "osc_blocked_keywords": ["action required", "permission"],
  "osc_done_keywords": ["done", "ready"],
  "rules": [
    {
      "rule_name": "claude_approval_prompt",
      "state": "blocked",
      "region": { "kind": "bottom_non_empty_lines", "count": 6 },
      "pattern": { "op": "contains_all", "values": ["Allow", "[y/N]"] }
    },
    {
      "rule_name": "claude_proceed_prompt",
      "state": "blocked",
      "region": { "kind": "bottom_non_empty_lines", "count": 6 },
      "pattern": { "op": "contains", "value": "Do you want to proceed" }
    },
    {
      "rule_name": "claude_braille_spinner",
      "state": "working",
      "region": { "kind": "after_last_horizontal_rule" },
      "pattern": { "op": "char_range", "min": "⠀", "max": "⣿" }
    },
    {
      "rule_name": "claude_idle_prompt",
      "state": "idle",
      "region": { "kind": "prompt_box_body" },
      "pattern": { "op": "prefix", "value": "❯" }
    }
  ]
}"#;

/// Adapter for Anthropic Claude Code (`claude`).
#[derive(Debug, Clone, Default)]
pub struct ClaudeCliAdapter;

impl ExternalCliAdapter for ClaudeCliAdapter {
    fn cli_id(&self) -> &str {
        "claude"
    }

    fn binary_name(&self) -> &str {
        "claude"
    }
}

impl ClaudeCliAdapter {
    /// Parses the declarative JSON manifest (falling back to typed construction if needed).
    pub fn manifest(&self) -> CliDetectionManifest {
        serde_json::from_str(CLAUDE_MANIFEST_JSON).unwrap_or_else(|_| CliDetectionManifest {
            schema_version: SCHEMA_VERSION_V1,
            cli_id: String::from("claude"),
            osc_working_keywords: vec![String::from("thinking"), String::from("working")],
            osc_blocked_keywords: vec![String::from("action required")],
            osc_done_keywords: vec![String::from("done")],
            rules: vec![StateMatchRule {
                rule_name: String::from("claude_approval_prompt"),
                state: AgentState::Blocked,
                region: RegionSelector::BottomNonEmptyLines { count: 6 },
                pattern: PatternRule::ContainsAll {
                    values: vec![String::from("Allow"), String::from("[y/N]")],
                },
            }],
        })
    }

    /// Per `ADR-011`, hooks are strictly limited to `SessionStart` (zero per-tool shell hooks).
    pub fn allowed_hook_events(&self) -> &'static [&'static str] {
        &["SessionStart"]
    }

    /// Narrow RW OAuth session path relative to `$HOME` (never mounts full `$HOME`).
    pub fn scoped_oauth_rel_path(&self) -> &'static str {
        ".claude"
    }

    /// Honest capability matrix shown directly to users in the UI.
    pub fn honesty_matrix(&self) -> CliHonestyMatrix {
        CliHonestyMatrix {
            cli_id: String::from("claude"),
            managed_by_cli_label: String::from("Gestionado por CLI (Claude Code)"),
            mid_turn_failover_supported: false,
            context_metering_label: String::from("Gestionado por CLI / Proxy local"),
            approval_support_label: String::from("Detección Blocked en PTY + Worktree"),
            pause_behavior_label: String::from("Attach directo PTY (Shift+Esc para salir)"),
            worktree_revert_supported: true,
            auth_isolation_note: String::from(
                "Proxy axum 127.0.0.1 (ANTHROPIC_BASE_URL) u OAuth acotado a ~/.claude; ~/.ssh y ~/.aws bloqueados.",
            ),
        }
    }
}
