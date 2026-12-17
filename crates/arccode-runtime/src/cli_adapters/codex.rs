//! Isolated OpenAI Codex CLI (`codex`) adapter (`ADR-007`, `ADR-011`).

use arccode_core::agent_detect::{
    AgentState, CliDetectionManifest, CliHonestyMatrix, PatternRule, RegionSelector, StateMatchRule,
};
use arccode_core::schema::SCHEMA_VERSION_V1;
use arccode_core::traits::ExternalCliAdapter;

/// Embedded `schema_version: 1` JSON detection manifest for Codex CLI.
pub const CODEX_MANIFEST_JSON: &str = r#"{
  "schema_version": 1,
  "cli_id": "codex",
  "osc_working_keywords": ["codex", "working", "running"],
  "osc_blocked_keywords": ["approve", "confirm", "permission"],
  "osc_done_keywords": ["idle", "done"],
  "rules": [
    {
      "rule_name": "codex_approval_prompt",
      "state": "blocked",
      "region": { "kind": "bottom_non_empty_lines", "count": 6 },
      "pattern": { "op": "contains_all", "values": ["Approve", "[y/N]"] }
    },
    {
      "rule_name": "codex_spinner",
      "state": "working",
      "region": { "kind": "bottom_non_empty_lines", "count": 8 },
      "pattern": { "op": "char_range", "min": "⠀", "max": "⣿" }
    },
    {
      "rule_name": "codex_idle_prompt",
      "state": "idle",
      "region": { "kind": "prompt_box_body" },
      "pattern": { "op": "prefix", "value": "›" }
    }
  ]
}"#;

/// Adapter for OpenAI Codex CLI (`codex`).
#[derive(Debug, Clone, Default)]
pub struct CodexCliAdapter;

impl ExternalCliAdapter for CodexCliAdapter {
    fn cli_id(&self) -> &str {
        "codex"
    }

    fn binary_name(&self) -> &str {
        "codex"
    }
}

impl CodexCliAdapter {
    pub fn manifest(&self) -> CliDetectionManifest {
        serde_json::from_str(CODEX_MANIFEST_JSON).unwrap_or_else(|_| CliDetectionManifest {
            schema_version: SCHEMA_VERSION_V1,
            cli_id: String::from("codex"),
            osc_working_keywords: vec![String::from("working")],
            osc_blocked_keywords: vec![String::from("approve")],
            osc_done_keywords: vec![String::from("done")],
            rules: vec![StateMatchRule {
                rule_name: String::from("codex_approval_prompt"),
                state: AgentState::Blocked,
                region: RegionSelector::BottomNonEmptyLines { count: 6 },
                pattern: PatternRule::ContainsAll {
                    values: vec![String::from("Approve"), String::from("[y/N]")],
                },
            }],
        })
    }

    pub fn scoped_oauth_rel_path(&self) -> &'static str {
        ".codex"
    }

    pub fn honesty_matrix(&self) -> CliHonestyMatrix {
        CliHonestyMatrix {
            cli_id: String::from("codex"),
            managed_by_cli_label: String::from("Gestionado por CLI (Codex CLI)"),
            mid_turn_failover_supported: false,
            context_metering_label: String::from("Gestionado por CLI (~/.codex)"),
            approval_support_label: String::from("Detección Blocked en PTY + Worktree"),
            pause_behavior_label: String::from("Interrupción vía Herdr (Ctrl+C)"),
            worktree_revert_supported: true,
            auth_isolation_note: String::from(
                "Entorno real preservado (~/.codex/auth.json sin inyectar OPENAI_API_KEY salvo proxy opt-in explícito).",
            ),
        }
    }
}
