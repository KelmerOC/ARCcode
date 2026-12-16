//! Output sanitization, Head+Tail trimming, and 80% CIR compaction with real RAM eviction.

use crate::cir::{CirSession, ContentBlock, PrecomputedCompaction, Role};

/// Policy governing Head+Tail truncation of verbose command/tool outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadTailPolicy {
    pub max_lines: usize,
    pub head_lines: usize,
    pub tail_lines: usize,
}

impl Default for HeadTailPolicy {
    fn default() -> Self {
        Self {
            max_lines: 150,
            head_lines: 40,
            tail_lines: 80,
        }
    }
}

/// Output produced by [`trim_head_tail`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrimResult {
    pub text: String,
    pub total_lines: usize,
    pub was_truncated: bool,
    pub full_log_pointer: Option<String>,
}

/// Policy governing CIR context compaction (`max(15%, 16k tokens)` free buffer).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompactionPolicy {
    pub trigger_ratio: f64,
    pub min_buffer_ratio: f64,
    pub min_buffer_tokens: usize,
    pub keep_recent_turns: usize,
}

impl Default for CompactionPolicy {
    fn default() -> Self {
        Self {
            trigger_ratio: 0.80,
            min_buffer_ratio: 0.15,
            min_buffer_tokens: 16_000,
            keep_recent_turns: 4,
        }
    }
}

/// Strips ANSI CSI/OSC escape sequences and collapses `\r` progress overwrites in pure `std`.
pub fn strip_ansi_and_progress(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        cleaned.push(ch);
    }

    // Collapse carriage-return progress updates (`foo 10%\rfoo 100%` -> `foo 100%`).
    let mut lines_out = Vec::new();
    for line in cleaned.split('\n') {
        let stripped = line.trim_end_matches('\r');
        if let Some(last_segment) = stripped.rsplit('\r').next() {
            lines_out.push(last_segment);
        }
    }
    lines_out.join("\n")
}

/// Applies Head+Tail trimming when sanitized output exceeds `policy.max_lines`.
pub fn trim_head_tail(
    raw: &str,
    policy: &HeadTailPolicy,
    full_log_pointer: Option<&str>,
) -> TrimResult {
    let sanitized = strip_ansi_and_progress(raw);
    let lines: Vec<&str> = sanitized.lines().collect();
    let total_lines = lines.len();

    if total_lines <= policy.max_lines || total_lines <= policy.head_lines + policy.tail_lines {
        return TrimResult {
            text: sanitized,
            total_lines,
            was_truncated: false,
            full_log_pointer: None,
        };
    }

    let head = &lines[..policy.head_lines];
    let tail_start = total_lines.saturating_sub(policy.tail_lines);
    let tail = &lines[tail_start..];
    let omitted = tail_start.saturating_sub(policy.head_lines);

    let pointer_line = match full_log_pointer {
        Some(path) => format!("... [{omitted} lines omitted; full log saved at: {path}] ..."),
        None => format!("... [{omitted} lines omitted] ..."),
    };

    let mut out = String::new();
    out.push_str(&head.join("\n"));
    out.push('\n');
    out.push_str(&pointer_line);
    out.push('\n');
    out.push_str(&tail.join("\n"));

    TrimResult {
        text: out,
        total_lines,
        was_truncated: true,
        full_log_pointer: full_log_pointer.map(str::to_string),
    }
}

/// Computes the reserved free buffer `max(15%, 16k tokens)` adapted for smaller windows.
pub fn compute_free_buffer_tokens(context_window: usize, policy: &CompactionPolicy) -> usize {
    if context_window == 0 {
        return 0;
    }
    let ratio_tokens = ((context_window as f64) * policy.min_buffer_ratio).ceil() as usize;
    let target = ratio_tokens.max(policy.min_buffer_tokens);
    target.min(context_window / 2).max(1)
}

/// Returns `true` when CIR usage reaches the compaction trigger (default 80%)
/// or leaves less than the required free buffer.
pub fn should_compact(
    used_tokens: usize,
    context_window: usize,
    policy: &CompactionPolicy,
) -> bool {
    if context_window == 0 {
        return false;
    }
    let trigger_tokens = ((context_window as f64) * policy.trigger_ratio).floor() as usize;
    let free_buffer = compute_free_buffer_tokens(context_window, policy);
    let max_usable = context_window.saturating_sub(free_buffer);
    used_tokens >= trigger_tokens || used_tokens > max_usable
}

/// Precomputes a lightweight structured summary for older messages during idle windows.
pub fn precompute_compaction_summary(
    session: &CirSession,
    policy: &CompactionPolicy,
) -> Option<PrecomputedCompaction> {
    if session.messages.len() <= policy.keep_recent_turns {
        return None;
    }
    let cutoff = session.messages.len() - policy.keep_recent_turns;
    let mut lines = Vec::new();
    let mut covered = 0usize;

    for msg in &session.messages[..cutoff] {
        if msg.pinned {
            continue;
        }
        covered += 1;
        let snippet =
            msg.blocks
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    ContentBlock::ToolResult {
                        content,
                        evicted: false,
                        ..
                    } => Some(content.as_str()),
                    ContentBlock::ToolCall { name, .. } => Some(name.as_str()),
                    ContentBlock::Reasoning { .. }
                    | ContentBlock::ToolResult { evicted: true, .. } => None,
                })
                .next()
                .unwrap_or("");
        let short: String = snippet.chars().take(120).collect();
        lines.push(format!("- [{:?}#{}] {}", msg.role, msg.id, short));
    }

    if covered == 0 {
        return None;
    }

    let summary_text = format!(
        "Compacted summary of {covered} earlier messages:\n{}",
        lines.join("\n")
    );
    let estimated_summary_tokens = summary_text.len().div_ceil(4).max(1);

    Some(PrecomputedCompaction {
        summary_text,
        covered_messages: covered,
        estimated_summary_tokens,
    })
}

/// Compacts `session` using real RAM eviction (clearing and shrinking old buffers).
/// Returns the number of messages/tool payloads evicted.
pub fn apply_compaction_with_real_eviction(
    session: &mut CirSession,
    policy: &CompactionPolicy,
) -> usize {
    let precomputed = session
        .precomputed_compaction
        .take()
        .or_else(|| precompute_compaction_summary(session, policy));

    let Some(compaction) = precomputed else {
        return 0;
    };

    if session.messages.len() <= policy.keep_recent_turns {
        return 0;
    }

    let cutoff = session.messages.len() - policy.keep_recent_turns;
    let mut evicted_count = 0usize;
    let mut retained = Vec::with_capacity(session.messages.len());

    let mut inserted_summary = false;
    for (idx, mut msg) in session.messages.drain(..).enumerate() {
        if idx < cutoff && !msg.pinned {
            // Explicitly free large heap buffers before dropping.
            for block in &mut msg.blocks {
                if let ContentBlock::ToolResult {
                    content, evicted, ..
                } = block
                {
                    content.clear();
                    content.shrink_to_fit();
                    *evicted = true;
                }
            }
            evicted_count += 1;
            if !inserted_summary {
                retained.push(crate::cir::CirMessage {
                    id: 0,
                    role: Role::System,
                    blocks: vec![ContentBlock::Text {
                        text: compaction.summary_text.clone(),
                    }],
                    estimated_tokens: compaction.estimated_summary_tokens,
                    pinned: false,
                });
                inserted_summary = true;
            }
            continue;
        }

        // Also evict any older non-recent tool result payloads that remain pinned/retained.
        if idx < cutoff {
            let mut changed = false;
            for block in &mut msg.blocks {
                if let ContentBlock::ToolResult {
                    content, evicted, ..
                } = block
                    && !*evicted
                {
                    content.clear();
                    content.shrink_to_fit();
                    *evicted = true;
                    changed = true;
                    evicted_count += 1;
                }
            }
            if changed {
                msg.estimated_tokens = msg.blocks.iter().map(ContentBlock::approx_tokens).sum();
            }
        }
        retained.push(msg);
    }

    session.messages = retained;
    evicted_count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cir::SessionProfile;
    use crate::commands::WorkMode;

    #[test]
    fn head_tail_trims_long_ansi_output_and_attaches_pointer() {
        let mut raw = String::new();
        for i in 1..=200 {
            raw.push_str(&format!("\x1b[32mline {i}\x1b[0m\n"));
        }

        let res = trim_head_tail(
            &raw,
            &HeadTailPolicy::default(),
            Some("cache/truncated_outputs/run-1.log"),
        );
        assert!(res.was_truncated);
        assert_eq!(res.total_lines, 200);
        assert!(res.text.contains("line 1\n"));
        assert!(res.text.contains("line 40\n"));
        assert!(!res.text.contains("line 90\n"));
        assert!(res.text.contains("line 121\n"));
        assert!(res.text.contains("line 200"));
        assert!(res.text.contains("cache/truncated_outputs/run-1.log"));
        assert!(!res.text.contains("\x1b["));
    }

    #[test]
    fn compaction_at_80_percent_evicts_old_payloads_from_ram() {
        let policy = CompactionPolicy::default();
        assert_eq!(compute_free_buffer_tokens(128_000, &policy), 19_200);
        assert_eq!(compute_free_buffer_tokens(32_000, &policy), 16_000);
        assert!(should_compact(80_000, 100_000, &policy));
        assert!(!should_compact(40_000, 100_000, &policy));

        let mut session = CirSession::new(
            "s1",
            SessionProfile {
                provider_id: String::from("ai_studio"),
                model_id: String::from("gemini-2.5-flash"),
                account_id: String::from("default"),
                work_mode: WorkMode::Build,
                reasoning_effort: None,
            },
        );
        session.push_message(
            Role::System,
            vec![ContentBlock::Text {
                text: String::from("System prompt"),
            }],
            10,
            true,
        );
        for i in 0..8 {
            session.push_message(
                Role::Tool,
                vec![ContentBlock::ToolResult {
                    call_id: format!("c{i}"),
                    content: "X".repeat(4_000),
                    is_error: false,
                    evicted: false,
                }],
                1_000,
                false,
            );
        }

        let before_tokens = session.total_estimated_tokens();
        let pre = precompute_compaction_summary(&session, &policy);
        assert!(pre.is_some());
        session.precomputed_compaction = pre;

        let evicted = apply_compaction_with_real_eviction(&mut session, &policy);
        assert!(evicted >= 4);
        assert!(session.total_estimated_tokens() < before_tokens);
        assert!(
            session
                .messages
                .iter()
                .any(|m| m.pinned && m.role == Role::System)
        );
    }
}
