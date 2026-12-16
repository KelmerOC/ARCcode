//! Pure declarative multi-CLI state detection engine (Herdr-inspired, `ADR-011`).
//!
//! Evaluates JSON-serialized region-scoped pattern rules, OSC terminal signals,
//! `PendingIdleConfirmation` (3x100ms, 700ms cap), `IdleScreenScanSkipInput` (`content_seq`),
//! and `AgentJobTracker` (`pid`, `start_token`) in pure Rust `std` with zero `regex` or `toml`.

use serde::{Deserialize, Serialize};

use crate::schema::SCHEMA_VERSION_V1;

/// Unified live state of a supervised agent or external CLI pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Working,
    Blocked,
    Idle,
    Done,
    Error,
}

/// Terminal viewport region targeted by a [`StateMatchRule`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RegionSelector {
    FullScreen,
    TopLines { count: usize },
    BottomLines { count: usize },
    BottomNonEmptyLines { count: usize },
    AfterLastHorizontalRule,
    PromptBoxBody,
}

/// ReDoS-immune linear pattern DSL primitives evaluated in pure Rust `std`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PatternRule {
    Prefix { value: String },
    Contains { value: String },
    ContainsAll { values: Vec<String> },
    CharRange { min: char, max: char },
    MinRepeat { ch: char, count: usize },
    ColumnZero { rule: Box<PatternRule> },
    Not { rule: Box<PatternRule> },
}

impl PatternRule {
    /// Evaluates this rule against a single normalized terminal line.
    pub fn matches_line(&self, line: &str) -> bool {
        match self {
            Self::Prefix { value } => line.trim_start().starts_with(value.as_str()),
            Self::Contains { value } => line.contains(value.as_str()),
            Self::ContainsAll { values } => {
                !values.is_empty() && values.iter().all(|v| line.contains(v.as_str()))
            }
            Self::CharRange { min, max } => line.chars().any(|c| c >= *min && c <= *max),
            Self::MinRepeat { ch, count } => {
                if *count == 0 {
                    return true;
                }
                let mut run = 0usize;
                for c in line.chars() {
                    if c == *ch {
                        run += 1;
                        if run >= *count {
                            return true;
                        }
                    } else {
                        run = 0;
                    }
                }
                false
            }
            Self::ColumnZero { rule } => match rule.as_ref() {
                Self::Prefix { value } => line.starts_with(value.as_str()),
                other => {
                    if line.starts_with(char::is_whitespace) {
                        false
                    } else {
                        other.matches_line(line)
                    }
                }
            },
            Self::Not { rule } => !rule.matches_line(line),
        }
    }
}

/// Single declarative rule mapping a region + pattern to an [`AgentState`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateMatchRule {
    pub rule_name: String,
    pub state: AgentState,
    pub region: RegionSelector,
    pub pattern: PatternRule,
}

/// Honest capability matrix communicated to the user per CLI adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliHonestyMatrix {
    pub cli_id: String,
    pub managed_by_cli_label: String,
    pub mid_turn_failover_supported: bool,
    pub context_metering_label: String,
    pub approval_support_label: String,
    pub pause_behavior_label: String,
    pub worktree_revert_supported: bool,
    pub auth_isolation_note: String,
}

/// Versioned JSON detection manifest (`schema_version: 1`) for an external CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliDetectionManifest {
    pub schema_version: u32,
    pub cli_id: String,
    #[serde(default)]
    pub osc_working_keywords: Vec<String>,
    #[serde(default)]
    pub osc_blocked_keywords: Vec<String>,
    #[serde(default)]
    pub osc_done_keywords: Vec<String>,
    pub rules: Vec<StateMatchRule>,
}

impl CliDetectionManifest {
    /// Validates `schema_version == 1` and non-empty `cli_id`.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != SCHEMA_VERSION_V1 {
            return Err(format!(
                "unsupported manifest schema_version: {}",
                self.schema_version
            ));
        }
        if self.cli_id.trim().is_empty() {
            return Err(String::from("manifest cli_id cannot be empty"));
        }
        Ok(())
    }
}

/// Parsed OSC terminal metadata emitted by `alacritty_terminal` (`OSC 0/2` title, `OSC 9;4` progress).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OscSignal {
    Title { title: String },
    Progress { state: u8, percent: Option<u8> },
}

/// Diagnostic explanation returned by `agent explain`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectionExplain {
    pub source: String,
    pub rule_name: String,
    pub matched_state: AgentState,
    pub region: String,
}

/// Extracts the lines selected by `region` from the VT screen buffer.
pub fn select_region_lines<'a>(lines: &'a [String], region: &RegionSelector) -> Vec<&'a str> {
    match region {
        RegionSelector::FullScreen => lines.iter().map(String::as_str).collect(),
        RegionSelector::TopLines { count } => {
            lines.iter().take(*count).map(String::as_str).collect()
        }
        RegionSelector::BottomLines { count } => {
            let start = lines.len().saturating_sub(*count);
            lines[start..].iter().map(String::as_str).collect()
        }
        RegionSelector::BottomNonEmptyLines { count } => {
            let mut non_empty: Vec<&str> = lines
                .iter()
                .map(String::as_str)
                .filter(|l| !l.trim().is_empty())
                .collect();
            let start = non_empty.len().saturating_sub(*count);
            non_empty.drain(start..).collect()
        }
        RegionSelector::AfterLastHorizontalRule => {
            let last_hr = lines.iter().rposition(|l| is_horizontal_rule(l));
            let start = last_hr.map_or(0, |idx| idx + 1);
            lines[start..].iter().map(String::as_str).collect()
        }
        RegionSelector::PromptBoxBody => {
            let mut collected = Vec::new();
            for line in lines.iter().rev().take(12).rev() {
                let trimmed = line.trim();
                if trimmed.starts_with('│')
                    || trimmed.starts_with('|')
                    || trimmed.starts_with('>')
                    || trimmed.starts_with('❯')
                {
                    collected.push(line.as_str());
                }
            }
            if collected.is_empty() {
                let start = lines.len().saturating_sub(4);
                lines[start..].iter().map(String::as_str).collect()
            } else {
                collected
            }
        }
    }
}

fn is_horizontal_rule(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.chars().count() < 6 {
        return false;
    }
    let hr_chars = trimmed
        .chars()
        .filter(|c| matches!(c, '─' | '━' | '-' | '=' | '═'))
        .count();
    hr_chars * 10 >= trimmed.chars().count() * 8
}

/// Evaluates OSC signal first, then JSON region rules in declaration order.
pub fn evaluate_manifest(
    manifest: &CliDetectionManifest,
    lines: &[String],
    osc_signal: Option<&OscSignal>,
) -> Option<(AgentState, DetectionExplain)> {
    if let Some(osc) = osc_signal {
        match osc {
            OscSignal::Progress { state, .. } => {
                // ConEmu / Windows Terminal OSC 9;4 states:
                // 0 = hidden/done, 1 = normal working, 2 = error, 3 = indeterminate working, 4 = paused/blocked
                let mapped = match *state {
                    1 | 3 => Some((AgentState::Working, "osc_progress_working")),
                    2 => Some((AgentState::Error, "osc_progress_error")),
                    4 => Some((AgentState::Blocked, "osc_progress_paused")),
                    0 => Some((AgentState::Idle, "osc_progress_cleared")),
                    _ => None,
                };
                if let Some((agent_state, rule_name)) = mapped {
                    return Some((
                        agent_state,
                        DetectionExplain {
                            source: String::from("osc_progress"),
                            rule_name: String::from(rule_name),
                            matched_state: agent_state,
                            region: String::from("osc"),
                        },
                    ));
                }
            }
            OscSignal::Title { title } => {
                let lower = title.to_ascii_lowercase();
                if manifest
                    .osc_blocked_keywords
                    .iter()
                    .any(|kw| lower.contains(&kw.to_ascii_lowercase()))
                {
                    return Some((
                        AgentState::Blocked,
                        DetectionExplain {
                            source: String::from("osc_title"),
                            rule_name: String::from("osc_blocked_keyword"),
                            matched_state: AgentState::Blocked,
                            region: String::from("osc"),
                        },
                    ));
                }
                if manifest
                    .osc_working_keywords
                    .iter()
                    .any(|kw| lower.contains(&kw.to_ascii_lowercase()))
                {
                    return Some((
                        AgentState::Working,
                        DetectionExplain {
                            source: String::from("osc_title"),
                            rule_name: String::from("osc_working_keyword"),
                            matched_state: AgentState::Working,
                            region: String::from("osc"),
                        },
                    ));
                }
                if manifest
                    .osc_done_keywords
                    .iter()
                    .any(|kw| lower.contains(&kw.to_ascii_lowercase()))
                {
                    return Some((
                        AgentState::Done,
                        DetectionExplain {
                            source: String::from("osc_title"),
                            rule_name: String::from("osc_done_keyword"),
                            matched_state: AgentState::Done,
                            region: String::from("osc"),
                        },
                    ));
                }
            }
        }
    }

    for rule in &manifest.rules {
        let region_lines = select_region_lines(lines, &rule.region);
        if region_lines
            .iter()
            .any(|line| rule.pattern.matches_line(line))
        {
            return Some((
                rule.state,
                DetectionExplain {
                    source: String::from("json_region_rule"),
                    rule_name: rule.rule_name.clone(),
                    matched_state: rule.state,
                    region: format!("{:?}", rule.region),
                },
            ));
        }
    }

    None
}

/// Prevents false `Done`/`Idle` transitions between consecutive tool calls (`ADR-011`).
///
/// Requires `3` consecutive non-working samples spaced by at least `100 ms`, capped at `700 ms`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingIdleConfirmation {
    pending_since_ms: Option<u64>,
    last_check_ms: Option<u64>,
    confirmations: u8,
    pub required_confirmations: u8,
    pub min_interval_ms: u64,
    pub max_wait_ms: u64,
}

impl Default for PendingIdleConfirmation {
    fn default() -> Self {
        Self {
            pending_since_ms: None,
            last_check_ms: None,
            confirmations: 0,
            required_confirmations: 3,
            min_interval_ms: 100,
            max_wait_ms: 700,
        }
    }
}

impl PendingIdleConfirmation {
    /// Evaluates a raw detected state transition at `now_ms`, returning the stabilized [`AgentState`].
    pub fn step(
        &mut self,
        current_state: AgentState,
        raw_candidate: AgentState,
        explicit_visible_idle: bool,
        now_ms: u64,
    ) -> AgentState {
        if matches!(
            raw_candidate,
            AgentState::Working | AgentState::Blocked | AgentState::Error
        ) {
            self.reset();
            return raw_candidate;
        }

        if explicit_visible_idle || current_state != AgentState::Working {
            self.reset();
            return raw_candidate;
        }

        // Currently Working and candidate is Idle/Done without an explicit visible idle prompt.
        let started = *self.pending_since_ms.get_or_insert(now_ms);
        if now_ms.saturating_sub(started) >= self.max_wait_ms {
            self.reset();
            return raw_candidate;
        }

        let can_count = match self.last_check_ms {
            None => true,
            Some(prev) => now_ms.saturating_sub(prev) >= self.min_interval_ms,
        };
        if can_count {
            self.confirmations = self.confirmations.saturating_add(1);
            self.last_check_ms = Some(now_ms);
        }

        if self.confirmations >= self.required_confirmations {
            self.reset();
            raw_candidate
        } else {
            AgentState::Working
        }
    }

    /// Resets any pending confirmation window.
    pub fn reset(&mut self) {
        self.pending_since_ms = None;
        self.last_check_ms = None;
        self.confirmations = 0;
    }

    pub fn confirmations(&self) -> u8 {
        self.confirmations
    }
}

/// Skips full VT screen scans when the pane is idle and `content_seq` has not changed (`0% CPU`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IdleScreenScanSkipInput {
    last_scanned_seq: Option<u64>,
    last_state: Option<AgentState>,
}

impl IdleScreenScanSkipInput {
    /// Returns `true` only when the screen actually needs to be scanned.
    pub fn should_scan(&self, state: AgentState, content_seq: u64) -> bool {
        if matches!(state, AgentState::Idle | AgentState::Done)
            && self.last_state == Some(state)
            && self.last_scanned_seq == Some(content_seq)
        {
            return false;
        }
        true
    }

    /// Records the result of a completed screen scan.
    pub fn record_scan(&mut self, state: AgentState, content_seq: u64) {
        self.last_state = Some(state);
        self.last_scanned_seq = Some(content_seq);
    }
}

/// Liveness classification produced by [`AgentJobTracker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackedProcessStatus {
    Running,
    /// Suspended via `Ctrl+Z` (`SIGTSTP`): session stays alive in background without erroring.
    StoppedCtrlZ,
    Exited,
    /// Original process terminated and OS recycled the same PID with a different start token.
    RecycledPid,
}

/// Tracks `(pid, start_token)` to distinguish `Ctrl+Z` suspension from exit or PID recycling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentJobTracker {
    pub pid: u32,
    pub start_token: u64,
    pub status: TrackedProcessStatus,
}

impl AgentJobTracker {
    pub fn new(pid: u32, start_token: u64) -> Self {
        Self {
            pid,
            start_token,
            status: TrackedProcessStatus::Running,
        }
    }

    /// Updates tracked state from host process probe `(observed_pid, observed_start_token, is_stopped, is_alive)`.
    pub fn observe(
        &mut self,
        observed_pid: u32,
        observed_start_token: u64,
        is_stopped_ctrl_z: bool,
        is_alive: bool,
    ) -> TrackedProcessStatus {
        if !is_alive {
            self.status = TrackedProcessStatus::Exited;
            return self.status;
        }
        if observed_pid != self.pid || observed_start_token != self.start_token {
            self.status = TrackedProcessStatus::RecycledPid;
            return self.status;
        }
        self.status = if is_stopped_ctrl_z {
            TrackedProcessStatus::StoppedCtrlZ
        } else {
            TrackedProcessStatus::Running
        };
        self.status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pattern_dsl_evaluates_all_primitives_without_regex() {
        assert!(
            PatternRule::Prefix {
                value: String::from("❯")
            }
            .matches_line("  ❯ ready")
        );
        assert!(
            PatternRule::Contains {
                value: String::from("Allow")
            }
            .matches_line("Allow tool write? [y/N]")
        );
        assert!(
            PatternRule::ContainsAll {
                values: vec![String::from("[y/N]"), String::from("bash")]
            }
            .matches_line("Run bash command? [y/N]")
        );
        assert!(
            PatternRule::CharRange {
                min: '\u{2800}',
                max: '\u{28FF}',
            }
            .matches_line("⠋ Thinking...")
        );
        assert!(
            PatternRule::MinRepeat {
                ch: '─', count: 6
            }
            .matches_line("──────────")
        );
        assert!(
            !PatternRule::MinRepeat {
                ch: '─', count: 6
            }
            .matches_line("───")
        );
        assert!(
            PatternRule::ColumnZero {
                rule: Box::new(PatternRule::Prefix {
                    value: String::from("Error:")
                })
            }
            .matches_line("Error: failed")
        );
        assert!(
            !PatternRule::ColumnZero {
                rule: Box::new(PatternRule::Prefix {
                    value: String::from("Error:")
                })
            }
            .matches_line("  Error: indented")
        );
        assert!(
            PatternRule::Not {
                rule: Box::new(PatternRule::Contains {
                    value: String::from("Error")
                })
            }
            .matches_line("All good")
        );
    }

    #[test]
    fn manifest_evaluates_osc_and_json_region_rules() {
        let manifest = CliDetectionManifest {
            schema_version: SCHEMA_VERSION_V1,
            cli_id: String::from("claude"),
            osc_working_keywords: vec![String::from("thinking"), String::from("working")],
            osc_blocked_keywords: vec![String::from("action required")],
            osc_done_keywords: vec![String::from("done")],
            rules: vec![
                StateMatchRule {
                    rule_name: String::from("approval_prompt"),
                    state: AgentState::Blocked,
                    region: RegionSelector::BottomNonEmptyLines { count: 4 },
                    pattern: PatternRule::ContainsAll {
                        values: vec![String::from("Allow"), String::from("[y/N]")],
                    },
                },
                StateMatchRule {
                    rule_name: String::from("braille_spinner"),
                    state: AgentState::Working,
                    region: RegionSelector::AfterLastHorizontalRule,
                    pattern: PatternRule::CharRange {
                        min: '\u{2800}',
                        max: '\u{28FF}',
                    },
                },
            ],
        };
        assert!(manifest.validate().is_ok());

        let json_roundtrip: CliDetectionManifest =
            serde_json::from_str(&serde_json::to_string(&manifest).expect("serialize"))
                .expect("deserialize");
        assert_eq!(json_roundtrip, manifest);

        let lines = vec![
            String::from("Old output"),
            String::from("────────────────"),
            String::from("Allow file write? [y/N]"),
        ];
        let (state, explain) = evaluate_manifest(&manifest, &lines, None).expect("matched");
        assert_eq!(state, AgentState::Blocked);
        assert_eq!(explain.rule_name, "approval_prompt");

        let osc = OscSignal::Title {
            title: String::from("Claude - Action Required"),
        };
        let (osc_state, osc_explain) =
            evaluate_manifest(&manifest, &[], Some(&osc)).expect("osc matched");
        assert_eq!(osc_state, AgentState::Blocked);
        assert_eq!(osc_explain.source, "osc_title");
    }

    #[test]
    fn pending_idle_confirmation_requires_3x100ms_or_700ms_cap_and_avoids_false_done() {
        let mut guard = PendingIdleConfirmation::default();
        // Check 1 at 1000ms -> still Working
        assert_eq!(
            guard.step(AgentState::Working, AgentState::Done, false, 1_000),
            AgentState::Working
        );
        // Too soon at 1040ms (<100ms) -> still count 1, Working
        assert_eq!(
            guard.step(AgentState::Working, AgentState::Done, false, 1_040),
            AgentState::Working
        );
        assert_eq!(guard.confirmations(), 1);
        // Check 2 at 1110ms -> Working
        assert_eq!(
            guard.step(AgentState::Working, AgentState::Done, false, 1_110),
            AgentState::Working
        );
        // Tool call resumes Working -> resets confirmation window
        assert_eq!(
            guard.step(AgentState::Working, AgentState::Working, false, 1_150),
            AgentState::Working
        );
        assert_eq!(guard.confirmations(), 0);

        // Fresh 3x100ms idle sequence confirms Done
        assert_eq!(
            guard.step(AgentState::Working, AgentState::Done, false, 2_000),
            AgentState::Working
        );
        assert_eq!(
            guard.step(AgentState::Working, AgentState::Done, false, 2_110),
            AgentState::Working
        );
        assert_eq!(
            guard.step(AgentState::Working, AgentState::Done, false, 2_220),
            AgentState::Done
        );

        // 700ms cap settles even if interval checks were sparse
        let mut cap_guard = PendingIdleConfirmation::default();
        assert_eq!(
            cap_guard.step(AgentState::Working, AgentState::Idle, false, 3_000),
            AgentState::Working
        );
        assert_eq!(
            cap_guard.step(AgentState::Working, AgentState::Idle, false, 3_700),
            AgentState::Idle
        );
    }

    #[test]
    fn idle_screen_scan_skip_input_and_job_tracker_ctrl_z() {
        let mut skip = IdleScreenScanSkipInput::default();
        assert!(skip.should_scan(AgentState::Idle, 42));
        skip.record_scan(AgentState::Idle, 42);
        // Same content_seq while Idle => skip scan (0% CPU)
        assert!(!skip.should_scan(AgentState::Idle, 42));
        // New VT output increments content_seq => must scan
        assert!(skip.should_scan(AgentState::Idle, 43));

        let mut tracker = AgentJobTracker::new(4242, 99_001);
        assert_eq!(
            tracker.observe(4242, 99_001, true, true),
            TrackedProcessStatus::StoppedCtrlZ
        );
        assert_eq!(
            tracker.observe(4242, 99_001, false, true),
            TrackedProcessStatus::Running
        );
        assert_eq!(
            tracker.observe(4242, 99_999, false, true),
            TrackedProcessStatus::RecycledPid
        );
        assert_eq!(
            tracker.observe(4242, 99_001, false, false),
            TrackedProcessStatus::Exited
        );
    }
}
