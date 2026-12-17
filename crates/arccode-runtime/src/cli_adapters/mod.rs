//! Pilot CLI adapter registry (`claude`, `opencode`) and Herdr-inspired hybrid monitor.

use std::path::PathBuf;

use arccode_core::agent_detect::{
    AgentJobTracker, AgentState, CliDetectionManifest, CliHonestyMatrix, DetectionExplain,
    IdleScreenScanSkipInput, OscSignal, PendingIdleConfirmation, TrackedProcessStatus,
    evaluate_manifest,
};
use arccode_core::sandbox::{CliAdapterInfo, SandboxPolicy};
use arccode_core::traits::ExternalCliAdapter;

use self::claude::ClaudeCliAdapter;
use self::codex::CodexCliAdapter;
use self::gemini::GeminiCliAdapter;
use self::opencode::OpenCodeCliAdapter;

pub mod claude;
pub mod codex;
pub mod gemini;
pub mod opencode;

/// Finds `binary_name` on `PATH` (plus standard Windows GUI install paths) purely in Rust `std` (`0` subprocess flashes).
pub fn find_binary_in_path(binary_name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    let candidates: Vec<String> = {
        let lower = binary_name.to_ascii_lowercase();
        if lower.ends_with(".exe") || lower.ends_with(".cmd") || lower.ends_with(".bat") {
            vec![binary_name.to_string()]
        } else {
            vec![
                format!("{binary_name}.exe"),
                format!("{binary_name}.cmd"),
                format!("{binary_name}.bat"),
                binary_name.to_string(),
            ]
        }
    };
    #[cfg(not(windows))]
    let candidates: Vec<String> = vec![binary_name.to_string()];

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for cand in &candidates {
                let full = dir.join(cand);
                if full.is_file() {
                    return Some(full);
                }
            }
        }
    }

    #[cfg(windows)]
    {
        let mut extra_dirs: Vec<PathBuf> = Vec::new();
        if let Some(up) = std::env::var_os("USERPROFILE") {
            let up_path = PathBuf::from(up);
            extra_dirs.push(up_path.join(".opencode").join("bin"));
            extra_dirs.push(up_path.join(".cargo").join("bin"));
            extra_dirs.push(up_path.join("scoop").join("shims"));
            extra_dirs.push(up_path.join(".local").join("bin"));
        }
        if let Some(appdata) = std::env::var_os("APPDATA") {
            extra_dirs.push(PathBuf::from(appdata).join("npm"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            extra_dirs.push(PathBuf::from(local).join("Programs"));
        }
        for dir in extra_dirs {
            for cand in &candidates {
                let full = dir.join(cand);
                if full.is_file() {
                    return Some(full);
                }
            }
        }
    }
    None
}

/// Discovers the 2 Phase 2a pilot CLIs (`claude`, `opencode`) alongside their honesty matrix.
pub fn discover_pilot_adapters() -> Vec<CliAdapterInfo> {
    discover_selected(&["claude", "opencode"])
}

/// Discovers all 4 supported external CLIs (`opencode`, `claude`, `codex`, `gemini`) with real Windows PATH fallbacks.
pub fn discover_all_cli_adapters() -> Vec<CliAdapterInfo> {
    discover_selected(&["opencode", "claude", "codex", "gemini"])
}

fn discover_selected(ids: &[&str]) -> Vec<CliAdapterInfo> {
    ids.iter()
        .filter_map(|id| match *id {
            "opencode" => {
                let a = OpenCodeCliAdapter;
                let p = find_binary_in_path(a.binary_name());
                Some(CliAdapterInfo {
                    cli_id: a.cli_id().to_string(),
                    binary_name: a.binary_name().to_string(),
                    available: p.is_some(),
                    binary_path: p.map(|x| x.to_string_lossy().to_string()),
                    auth_mode: String::from("Entorno real usuario (~/.config/opencode)"),
                    honesty: a.honesty_matrix(),
                })
            }
            "claude" => {
                let a = ClaudeCliAdapter;
                let p = find_binary_in_path(a.binary_name());
                Some(CliAdapterInfo {
                    cli_id: a.cli_id().to_string(),
                    binary_name: a.binary_name().to_string(),
                    available: p.is_some(),
                    binary_path: p.map(|x| x.to_string_lossy().to_string()),
                    auth_mode: String::from("Entorno real usuario (~/.claude)"),
                    honesty: a.honesty_matrix(),
                })
            }
            "codex" => {
                let a = CodexCliAdapter;
                let p = find_binary_in_path(a.binary_name());
                Some(CliAdapterInfo {
                    cli_id: a.cli_id().to_string(),
                    binary_name: a.binary_name().to_string(),
                    available: p.is_some(),
                    binary_path: p.map(|x| x.to_string_lossy().to_string()),
                    auth_mode: String::from("Entorno real usuario (~/.codex)"),
                    honesty: a.honesty_matrix(),
                })
            }
            "gemini" => {
                let a = GeminiCliAdapter;
                let p = find_binary_in_path(a.binary_name());
                Some(CliAdapterInfo {
                    cli_id: a.cli_id().to_string(),
                    binary_name: a.binary_name().to_string(),
                    available: p.is_some(),
                    binary_path: p.map(|x| x.to_string_lossy().to_string()),
                    auth_mode: String::from("Entorno real usuario (~/.gemini)"),
                    honesty: a.honesty_matrix(),
                })
            }
            _ => None,
        })
        .collect()
}

/// Builds a sandboxed [`SandboxPolicy`] for launching `cli_id` in `worktree_dir` with narrow OAuth RW.
pub fn policy_for_pilot_cli(
    cli_id: &str,
    worktree_dir: &str,
    pane_id: &str,
    proxy_base_url: Option<String>,
    home_dir: Option<&str>,
) -> SandboxPolicy {
    let mut policy = SandboxPolicy::for_worktree(worktree_dir, pane_id);
    policy.proxy_base_url = proxy_base_url;
    let rel_oauth = match cli_id {
        "claude" => Some(ClaudeCliAdapter.scoped_oauth_rel_path()),
        "opencode" => Some(OpenCodeCliAdapter.scoped_oauth_rel_path()),
        "codex" => Some(CodexCliAdapter.scoped_oauth_rel_path()),
        "gemini" => Some(GeminiCliAdapter.scoped_oauth_rel_path()),
        _ => None,
    };
    if let (Some(home), Some(rel)) = (home_dir.map(str::trim).filter(|s| !s.is_empty()), rel_oauth)
    {
        let clean = home.trim_end_matches(['/', '\\']);
        policy.oauth_rw_paths.push(format!("{clean}/{rel}"));
    }
    policy
}

/// Looks up the manifest and honesty matrix for any supported external CLI.
pub fn pilot_manifest_and_honesty(
    cli_id: &str,
) -> Option<(CliDetectionManifest, CliHonestyMatrix)> {
    match cli_id {
        "claude" => Some((
            ClaudeCliAdapter.manifest(),
            ClaudeCliAdapter.honesty_matrix(),
        )),
        "opencode" => Some((
            OpenCodeCliAdapter.manifest(),
            OpenCodeCliAdapter.honesty_matrix(),
        )),
        "codex" => Some((CodexCliAdapter.manifest(), CodexCliAdapter.honesty_matrix())),
        "gemini" => Some((
            GeminiCliAdapter.manifest(),
            GeminiCliAdapter.honesty_matrix(),
        )),
        _ => None,
    }
}

/// Live session monitor combining JSON region manifests, OSC signals, `PendingIdleConfirmation`,
/// `IdleScreenScanSkipInput`, and `AgentJobTracker`.
#[derive(Debug, Clone)]
pub struct CliSessionMonitor {
    pub manifest: CliDetectionManifest,
    pub state: AgentState,
    pub last_explain: Option<DetectionExplain>,
    idle_guard: PendingIdleConfirmation,
    skip_scan: IdleScreenScanSkipInput,
    pub job_tracker: AgentJobTracker,
}

impl CliSessionMonitor {
    pub fn new(manifest: CliDetectionManifest, pid: u32, start_token: u64) -> Self {
        Self {
            manifest,
            state: AgentState::Idle,
            last_explain: None,
            idle_guard: PendingIdleConfirmation::default(),
            skip_scan: IdleScreenScanSkipInput::default(),
            job_tracker: AgentJobTracker::new(pid, start_token),
        }
    }

    /// Returns `true` only if `content_seq` changed or the session is not stably idle (`0% CPU` idle).
    pub fn should_scan_screen(&self, content_seq: u64) -> bool {
        self.skip_scan.should_scan(self.state, content_seq)
    }

    /// Evaluates VT lines + OSC signal + process liveness and returns `(state, explain)` if updated.
    #[allow(clippy::too_many_arguments)]
    pub fn poll(
        &mut self,
        lines: &[String],
        osc_signal: Option<&OscSignal>,
        content_seq: u64,
        observed_pid: u32,
        observed_start_token: u64,
        is_stopped_ctrl_z: bool,
        is_alive: bool,
        now_ms: u64,
    ) -> (AgentState, Option<DetectionExplain>, TrackedProcessStatus) {
        let proc_status = self.job_tracker.observe(
            observed_pid,
            observed_start_token,
            is_stopped_ctrl_z,
            is_alive,
        );

        if proc_status == TrackedProcessStatus::Exited
            || proc_status == TrackedProcessStatus::RecycledPid
        {
            self.state = AgentState::Done;
            let explain = DetectionExplain {
                source: String::from("job_tracker"),
                rule_name: format!("{proc_status:?}"),
                matched_state: AgentState::Done,
                region: String::from("process"),
            };
            self.last_explain = Some(explain.clone());
            return (self.state, Some(explain), proc_status);
        }

        if proc_status == TrackedProcessStatus::StoppedCtrlZ {
            // Ctrl+Z suspends process in background without tearing down or erroring the session.
            self.state = AgentState::Idle;
            let explain = DetectionExplain {
                source: String::from("job_tracker"),
                rule_name: String::from("ctrl_z_background"),
                matched_state: AgentState::Idle,
                region: String::from("process"),
            };
            self.last_explain = Some(explain.clone());
            return (self.state, Some(explain), proc_status);
        }

        if !self.should_scan_screen(content_seq) {
            return (self.state, self.last_explain.clone(), proc_status);
        }

        if let Some((raw_state, explain)) = evaluate_manifest(&self.manifest, lines, osc_signal) {
            let explicit_idle =
                matches!(raw_state, AgentState::Idle) && explain.source == "json_region_rule";
            let stabilized = self
                .idle_guard
                .step(self.state, raw_state, explicit_idle, now_ms);
            self.state = stabilized;
            if stabilized == raw_state {
                self.last_explain = Some(explain.clone());
            }
            self.skip_scan.record_scan(self.state, content_seq);
            return (self.state, self.last_explain.clone(), proc_status);
        }

        // No explicit rule matched; apply PendingIdleConfirmation before leaving Working.
        let stabilized = self
            .idle_guard
            .step(self.state, AgentState::Idle, false, now_ms);
        self.state = stabilized;
        self.skip_scan.record_scan(self.state, content_seq);
        (self.state, self.last_explain.clone(), proc_status)
    }
}
