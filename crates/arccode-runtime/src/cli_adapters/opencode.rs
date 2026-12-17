//! Isolated OpenCode CLI (`opencode`) pilot adapter (`ADR-011`, `phase-2a.md`).

use arccode_core::agent_detect::{
    AgentState, CliDetectionManifest, CliHonestyMatrix, PatternRule, RegionSelector, StateMatchRule,
};
use arccode_core::schema::SCHEMA_VERSION_V1;
use arccode_core::traits::ExternalCliAdapter;

/// Embedded `schema_version: 1` JSON detection manifest for OpenCode CLI.
pub const OPENCODE_MANIFEST_JSON: &str = r#"{
  "schema_version": 1,
  "cli_id": "opencode",
  "osc_working_keywords": ["opencode", "generating", "working"],
  "osc_blocked_keywords": ["action required", "confirm"],
  "osc_done_keywords": ["idle", "done"],
  "rules": [
    {
      "rule_name": "opencode_confirm_prompt",
      "state": "blocked",
      "region": { "kind": "bottom_non_empty_lines", "count": 6 },
      "pattern": { "op": "contains_all", "values": ["Approve", "[y/N]"] }
    },
    {
      "rule_name": "opencode_braille_spinner",
      "state": "working",
      "region": { "kind": "bottom_non_empty_lines", "count": 8 },
      "pattern": { "op": "char_range", "min": "⠀", "max": "⣿" }
    },
    {
      "rule_name": "opencode_generating_status",
      "state": "working",
      "region": { "kind": "bottom_lines", "count": 4 },
      "pattern": { "op": "contains", "value": "Generating" }
    },
    {
      "rule_name": "opencode_idle_prompt",
      "state": "idle",
      "region": { "kind": "prompt_box_body" },
      "pattern": { "op": "prefix", "value": ">" }
    }
  ]
}"#;

/// Adapter for OpenCode CLI (`opencode`).
#[derive(Debug, Clone, Default)]
pub struct OpenCodeCliAdapter;

impl ExternalCliAdapter for OpenCodeCliAdapter {
    fn cli_id(&self) -> &str {
        "opencode"
    }

    fn binary_name(&self) -> &str {
        "opencode"
    }
}

impl OpenCodeCliAdapter {
    pub fn manifest(&self) -> CliDetectionManifest {
        serde_json::from_str(OPENCODE_MANIFEST_JSON).unwrap_or_else(|_| CliDetectionManifest {
            schema_version: SCHEMA_VERSION_V1,
            cli_id: String::from("opencode"),
            osc_working_keywords: vec![String::from("working")],
            osc_blocked_keywords: vec![String::from("action required")],
            osc_done_keywords: vec![String::from("done")],
            rules: vec![StateMatchRule {
                rule_name: String::from("opencode_confirm_prompt"),
                state: AgentState::Blocked,
                region: RegionSelector::BottomNonEmptyLines { count: 6 },
                pattern: PatternRule::ContainsAll {
                    values: vec![String::from("Approve"), String::from("[y/N]")],
                },
            }],
        })
    }

    pub fn allowed_hook_events(&self) -> &'static [&'static str] {
        &["SessionStart"]
    }

    pub fn scoped_oauth_rel_path(&self) -> &'static str {
        ".local/share/opencode"
    }

    pub fn honesty_matrix(&self) -> CliHonestyMatrix {
        CliHonestyMatrix {
            cli_id: String::from("opencode"),
            managed_by_cli_label: String::from("Gestionado por CLI (OpenCode)"),
            mid_turn_failover_supported: false,
            context_metering_label: String::from("Gestionado por CLI / Proxy local"),
            approval_support_label: String::from("Detección Blocked en PTY + Worktree"),
            pause_behavior_label: String::from("Attach directo PTY (Shift+Esc para salir)"),
            worktree_revert_supported: true,
            auth_isolation_note: String::from(
                "Entorno real del usuario preservado (~/.config/opencode y ~/.local/share/opencode); proxy local solo opt-in con token efímero.",
            ),
        }
    }
}
