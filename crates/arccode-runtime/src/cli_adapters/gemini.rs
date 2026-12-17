//! Isolated Google Gemini CLI (`gemini`) adapter (`ADR-007`, `ADR-011`).

use arccode_core::agent_detect::{
    AgentState, CliDetectionManifest, CliHonestyMatrix, PatternRule, RegionSelector, StateMatchRule,
};
use arccode_core::schema::SCHEMA_VERSION_V1;
use arccode_core::traits::ExternalCliAdapter;

/// Embedded `schema_version: 1` JSON detection manifest for Gemini CLI.
pub const GEMINI_MANIFEST_JSON: &str = r#"{
  "schema_version": 1,
  "cli_id": "gemini",
  "osc_working_keywords": ["gemini", "thinking", "working"],
  "osc_blocked_keywords": ["allow", "confirm", "action required"],
  "osc_done_keywords": ["idle", "done"],
  "rules": [
    {
      "rule_name": "gemini_approval_prompt",
      "state": "blocked",
      "region": { "kind": "bottom_non_empty_lines", "count": 6 },
      "pattern": { "op": "contains_all", "values": ["Allow", "[y/N]"] }
    },
    {
      "rule_name": "gemini_spinner",
      "state": "working",
      "region": { "kind": "bottom_non_empty_lines", "count": 8 },
      "pattern": { "op": "char_range", "min": "⠀", "max": "⣿" }
    },
    {
      "rule_name": "gemini_idle_prompt",
      "state": "idle",
      "region": { "kind": "prompt_box_body" },
      "pattern": { "op": "prefix", "value": ">" }
    }
  ]
}"#;

/// Adapter for Google Gemini CLI (`gemini`).
#[derive(Debug, Clone, Default)]
pub struct GeminiCliAdapter;

impl ExternalCliAdapter for GeminiCliAdapter {
    fn cli_id(&self) -> &str {
        "gemini"
    }

    fn binary_name(&self) -> &str {
        "gemini"
    }
}

impl GeminiCliAdapter {
    pub fn manifest(&self) -> CliDetectionManifest {
        serde_json::from_str(GEMINI_MANIFEST_JSON).unwrap_or_else(|_| CliDetectionManifest {
            schema_version: SCHEMA_VERSION_V1,
            cli_id: String::from("gemini"),
            osc_working_keywords: vec![String::from("working")],
            osc_blocked_keywords: vec![String::from("allow")],
            osc_done_keywords: vec![String::from("done")],
            rules: vec![StateMatchRule {
                rule_name: String::from("gemini_approval_prompt"),
                state: AgentState::Blocked,
                region: RegionSelector::BottomNonEmptyLines { count: 6 },
                pattern: PatternRule::ContainsAll {
                    values: vec![String::from("Allow"), String::from("[y/N]")],
                },
            }],
        })
    }

    pub fn scoped_oauth_rel_path(&self) -> &'static str {
        ".gemini"
    }

    pub fn honesty_matrix(&self) -> CliHonestyMatrix {
        CliHonestyMatrix {
            cli_id: String::from("gemini"),
            managed_by_cli_label: String::from("Gestionado por CLI (Gemini CLI)"),
            mid_turn_failover_supported: false,
            context_metering_label: String::from("Gestionado por CLI (~/.gemini)"),
            approval_support_label: String::from("Detección Blocked en PTY + Worktree"),
            pause_behavior_label: String::from("Interrupción vía Herdr (Ctrl+C)"),
            worktree_revert_supported: true,
            auth_isolation_note: String::from(
                "Entorno real preservado (~/.gemini sin inyectar GEMINI_API_KEY/GOOGLE_API_KEY de ARCcode).",
            ),
        }
    }
}
