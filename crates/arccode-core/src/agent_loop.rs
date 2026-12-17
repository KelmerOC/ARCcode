//! Pure domain contracts for ARCcode's native coding agent, multi-agent orchestration,
//! and progressive text editing (`apply_progressive_edit`).

use serde::{Deserialize, Serialize};

use crate::agent_detect::AgentState;

/// Kind of step emitted in the append-only native agent log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStepKind {
    TurnStarted,
    Thinking,
    ToolRequested,
    ApprovalPending,
    ToolCompleted,
    Compacted,
    TurnFinished,
    Error,
}

/// Append-only step record rendered as collapsible steps in ARCcode AGY.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStepEvent {
    pub seq: u64,
    pub thread_id: String,
    pub step: usize,
    pub kind: AgentStepKind,
    pub title: String,
    pub detail: Option<String>,
    pub timestamp_ms: u64,
}

/// Declarative tool specification passed to LLM provider adapters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters_schema: serde_json::Value,
    pub is_mutating: bool,
}

/// Single tool invocation emitted by an LLM response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCallRecord {
    pub id: String,
    pub name: String,
    pub args_json: String,
}

/// Summary of a completed multi-step native agent turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeTurnSummary {
    pub thread_id: String,
    pub provider_id: String,
    pub model_id: String,
    pub final_text: String,
    pub steps_taken: usize,
    pub tool_calls_executed: usize,
    pub failovers_used: usize,
}

/// Kind of orchestrated agent supervised via `herdr-core` or native runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrchestratedAgentKind {
    Native,
    OpenCode,
    Claude,
    Codex,
    Gemini,
}

impl OrchestratedAgentKind {
    /// Human-readable display label.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Native => "Agente ARCcode",
            Self::OpenCode => "OpenCode",
            Self::Claude => "Claude Code",
            Self::Codex => "Codex CLI",
            Self::Gemini => "Gemini CLI",
        }
    }

    /// CLI binary name when external.
    pub fn cli_id(self) -> Option<&'static str> {
        match self {
            Self::Native => None,
            Self::OpenCode => Some("opencode"),
            Self::Claude => Some("claude"),
            Self::Codex => Some("codex"),
            Self::Gemini => Some("gemini"),
        }
    }
}

/// Live metadata for an orchestrated agent instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrchestratedAgentRecord {
    pub agent_id: String,
    pub kind: OrchestratedAgentKind,
    pub display_name: String,
    pub terminal_id: Option<String>,
    pub worktree_path: Option<String>,
    pub state: AgentState,
    pub last_message: String,
    pub created_at_ms: u64,
    pub uses_arccode_proxy: bool,
}

/// Strategy used by [`apply_progressive_edit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditStrategy {
    Exact,
    LineTrimmed,
    BlockAnchor,
}

/// Outcome of a safe progressive replacement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressiveEditOutcome {
    pub updated_text: String,
    pub strategy: EditStrategy,
    pub replacements: usize,
    pub diff_preview: String,
}

/// Replaces `old_text` with `new_text` inside `original` using progressive fallbacks:
/// 1. `Exact` (respecting CRLF/LF normalization when unique),
/// 2. `LineTrimmed` (ignoring trailing whitespace / line-ending mismatch when unique),
/// 3. `BlockAnchor` (unique first+last line anchor for blocks >= 3 lines with middle overlap).
pub fn apply_progressive_edit(
    original: &str,
    old_text: &str,
    new_text: &str,
) -> Result<ProgressiveEditOutcome, String> {
    if old_text.is_empty() {
        return Err(String::from("old_text no puede estar vacío."));
    }

    let line_ending = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let norm_orig = original.replace("\r\n", "\n");
    let norm_old = old_text.replace("\r\n", "\n");
    let norm_new = new_text.replace("\r\n", "\n");

    // 1. Exact match (over normalized LF, preserving original EOL on output).
    let exact_matches: Vec<usize> = norm_orig
        .match_indices(&norm_old)
        .map(|(idx, _)| idx)
        .collect();
    if exact_matches.len() > 1 {
        return Err(format!(
            "Coincidencia ambigua: se encontraron {} ocurrencias exactas. Incluye más líneas de contexto.",
            exact_matches.len()
        ));
    }
    if let Some(&pos) = exact_matches.first() {
        let mut updated = String::with_capacity(norm_orig.len() + norm_new.len());
        updated.push_str(&norm_orig[..pos]);
        updated.push_str(&norm_new);
        updated.push_str(&norm_orig[pos + norm_old.len()..]);
        let final_text = restore_line_ending(&updated, line_ending);
        return Ok(ProgressiveEditOutcome {
            updated_text: final_text,
            strategy: EditStrategy::Exact,
            replacements: 1,
            diff_preview: build_compact_diff(&norm_old, &norm_new),
        });
    }

    let orig_lines: Vec<&str> = norm_orig.split('\n').collect();
    let old_lines: Vec<&str> = norm_old.split('\n').collect();

    // 2. Line-trimmed match (trailing whitespace tolerance, then full trim fallback).
    if let Some((start, end)) =
        find_unique_line_span(&orig_lines, &old_lines, |a, b| a.trim_end() == b.trim_end())?
    {
        let updated = splice_lines(&orig_lines, start, end, &norm_new);
        return Ok(ProgressiveEditOutcome {
            updated_text: restore_line_ending(&updated, line_ending),
            strategy: EditStrategy::LineTrimmed,
            replacements: 1,
            diff_preview: build_compact_diff(&norm_old, &norm_new),
        });
    }

    if let Some((start, end)) =
        find_unique_line_span(&orig_lines, &old_lines, |a, b| a.trim() == b.trim())?
    {
        let updated = splice_lines(&orig_lines, start, end, &norm_new);
        return Ok(ProgressiveEditOutcome {
            updated_text: restore_line_ending(&updated, line_ending),
            strategy: EditStrategy::LineTrimmed,
            replacements: 1,
            diff_preview: build_compact_diff(&norm_old, &norm_new),
        });
    }

    // 3. Block-anchor match (>= 3 lines: unique matching first + last trimmed lines + middle similarity).
    if old_lines.len() >= 3 && orig_lines.len() >= old_lines.len() {
        let first_anchor = old_lines.first().map(|s| s.trim()).unwrap_or("");
        let last_anchor = old_lines.last().map(|s| s.trim()).unwrap_or("");
        if !first_anchor.is_empty() && !last_anchor.is_empty() {
            let mut anchor_spans = Vec::new();
            let window = old_lines.len();
            for start in 0..=orig_lines.len() - window {
                let end = start + window;
                if orig_lines[start].trim() == first_anchor
                    && orig_lines[end - 1].trim() == last_anchor
                {
                    let middle_matches = orig_lines[start + 1..end - 1]
                        .iter()
                        .zip(old_lines[1..window - 1].iter())
                        .filter(|(a, b)| a.trim() == b.trim())
                        .count();
                    let middle_total = (window - 2).max(1);
                    if middle_matches * 2 >= middle_total {
                        anchor_spans.push((start, end));
                    }
                }
            }
            if anchor_spans.len() > 1 {
                return Err(format!(
                    "Coincidencia ambigua por anclas de bloque ({} bloques). Incluye más contexto.",
                    anchor_spans.len()
                ));
            }
            if let Some(&(start, end)) = anchor_spans.first() {
                let updated = splice_lines(&orig_lines, start, end, &norm_new);
                return Ok(ProgressiveEditOutcome {
                    updated_text: restore_line_ending(&updated, line_ending),
                    strategy: EditStrategy::BlockAnchor,
                    replacements: 1,
                    diff_preview: build_compact_diff(&norm_old, &norm_new),
                });
            }
        }
    }

    Err(String::from(
        "No se encontró el fragmento `old_text` en el archivo. Vuelve a leer el archivo para obtener las líneas exactas.",
    ))
}

fn find_unique_line_span<F>(
    orig_lines: &[&str],
    old_lines: &[&str],
    eq: F,
) -> Result<Option<(usize, usize)>, String>
where
    F: Fn(&str, &str) -> bool,
{
    if old_lines.is_empty() || orig_lines.len() < old_lines.len() {
        return Ok(None);
    }
    let window = old_lines.len();
    let mut matches = Vec::new();
    for start in 0..=orig_lines.len() - window {
        if orig_lines[start..start + window]
            .iter()
            .zip(old_lines.iter())
            .all(|(a, b)| eq(a, b))
        {
            matches.push((start, start + window));
        }
    }
    if matches.len() > 1 {
        return Err(format!(
            "Coincidencia ambigua ({} bloques similares). Incluye más líneas de contexto.",
            matches.len()
        ));
    }
    Ok(matches.into_iter().next())
}

fn splice_lines(orig_lines: &[&str], start: usize, end: usize, norm_new: &str) -> String {
    let mut out: Vec<&str> = Vec::with_capacity(orig_lines.len());
    out.extend_from_slice(&orig_lines[..start]);
    out.extend(norm_new.split('\n'));
    out.extend_from_slice(&orig_lines[end..]);
    out.join("\n")
}

fn restore_line_ending(norm: &str, line_ending: &str) -> String {
    if line_ending == "\r\n" {
        norm.replace('\n', "\r\n")
    } else {
        norm.to_string()
    }
}

fn build_compact_diff(old_norm: &str, new_norm: &str) -> String {
    let mut lines = Vec::new();
    for l in old_norm.lines().take(20) {
        lines.push(format!("- {l}"));
    }
    for l in new_norm.lines().take(20) {
        lines.push(format!("+ {l}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::UiExperienceMode;

    #[test]
    fn progressive_edit_handles_exact_crlf_trimmed_block_and_ambiguity() {
        // Exact CRLF preservation
        let orig_crlf = "fn a() {\r\n    let x = 1;\r\n}\r\n";
        let out = apply_progressive_edit(orig_crlf, "let x = 1;", "let x = 42;")
            .expect("exact edit should succeed");
        assert_eq!(out.strategy, EditStrategy::Exact);
        assert_eq!(out.updated_text, "fn a() {\r\n    let x = 42;\r\n}\r\n");

        // LineTrimmed fallback (trailing whitespace difference)
        let orig_ws = "fn b() {   \n    let y = 2;\n}\n";
        let out_ws = apply_progressive_edit(
            orig_ws,
            "fn b() {\n    let y = 2;\n}",
            "fn b() {\n    let y = 9;\n}",
        )
        .expect("line-trimmed fallback should succeed");
        assert_eq!(out_ws.strategy, EditStrategy::LineTrimmed);
        assert!(out_ws.updated_text.contains("let y = 9;"));

        // BlockAnchor fallback (first+last anchor + >=50% middle match)
        let orig_anchor = "fn c() {\n    let a = 1;\n    let b = 2;\n    let c = 3;\n}\n";
        let out_anchor = apply_progressive_edit(
            orig_anchor,
            "fn c() {\n    let a = 1;\n    let b = DIFFERENT;\n    let c = 3;\n}",
            "fn c() {\n    return 10;\n}",
        )
        .expect("block anchor should succeed");
        assert_eq!(out_anchor.strategy, EditStrategy::BlockAnchor);
        assert!(out_anchor.updated_text.contains("return 10;"));

        // Ambiguity rejected
        let dup = "let z = 1;\nlet z = 1;\n";
        let err = apply_progressive_edit(dup, "let z = 1;", "let z = 2;")
            .expect_err("duplicate match must fail");
        assert!(err.contains("ambigua"));
    }

    #[test]
    fn agent_step_event_and_ui_experience_mode_serialize() {
        let mode = UiExperienceMode::Simplified.toggle();
        assert_eq!(mode, UiExperienceMode::Engineering);
        let ev = AgentStepEvent {
            seq: 1,
            thread_id: String::from("t1"),
            step: 1,
            kind: AgentStepKind::ToolRequested,
            title: String::from("Leyendo archivo"),
            detail: Some(String::from("src/main.rs")),
            timestamp_ms: 100,
        };
        let json = serde_json::to_string(&ev).expect("serialize");
        assert!(json.contains("tool_requested"));
    }
}
