//! OS-specific primitives isolated from domain and UI crates (`ADR-007`).

use std::path::Path;
use std::process::Command;

use arccode_core::sandbox::{SandboxPolicy, is_path_within, normalize_slash_path};

pub mod linux;
pub mod macos;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
pub mod windows;

/// Environment variables stripped from every sandboxed subprocess (host keys never enter child env).
pub const SCRUBBED_SECRET_ENV_VARS: &[&str] = &[
    "OPENROUTER_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "CEREBRAS_API_KEY",
    "GROQ_API_KEY",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
];

/// Target operating system classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformKind {
    Windows,
    MacOs,
    Linux,
    Other,
}

/// Platform process/sandbox capability summary for the current host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformCapabilities {
    /// Detected target OS family.
    pub kind: PlatformKind,
    /// Process creation flags applied to child processes (e.g. `CREATE_NO_WINDOW` on Windows).
    pub process_creation_flags: u32,
    /// Whether POSIX process groups (`setpgid`/`killpg`) are available.
    pub supports_posix_process_groups: bool,
}

/// Returns the host platform capabilities using OS-isolated adapters.
pub fn current_capabilities() -> PlatformCapabilities {
    #[cfg(windows)]
    {
        windows::capabilities()
    }
    #[cfg(unix)]
    {
        unix::capabilities()
    }
    #[cfg(not(any(windows, unix)))]
    {
        PlatformCapabilities {
            kind: PlatformKind::Other,
            process_creation_flags: 0,
            supports_posix_process_groups: false,
        }
    }
}

/// Configures a background subprocess (`CREATE_NO_WINDOW` on Windows to avoid black console flashes).
pub fn configure_background_command(cmd: &mut Command) {
    #[cfg(windows)]
    {
        windows::configure_background_command(cmd);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Cross-platform process-tree handle used to kill spawned agent/PTY trees on Emergency Stop.
#[derive(Debug)]
pub struct ProcessTreeHandle {
    #[cfg(windows)]
    job: windows::WindowsJobObject,
    #[cfg(unix)]
    pgid: std::sync::atomic::AtomicI32,
}

impl ProcessTreeHandle {
    /// Allocates an OS-native process-tree containment handle.
    pub fn new() -> Result<Self, String> {
        #[cfg(windows)]
        {
            Ok(Self {
                job: windows::WindowsJobObject::new()?,
            })
        }
        #[cfg(unix)]
        {
            Ok(Self {
                pgid: std::sync::atomic::AtomicI32::new(0),
            })
        }
        #[cfg(not(any(windows, unix)))]
        {
            Ok(Self {})
        }
    }

    /// Registers a newly spawned child PID inside this containment tree.
    pub fn attach_pid(&self, pid: u32) -> Result<(), String> {
        #[cfg(windows)]
        {
            self.job.assign_pid(pid)
        }
        #[cfg(unix)]
        {
            self.pgid
                .store(pid as i32, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = pid;
            Ok(())
        }
    }

    /// Terminates every process in the containment tree immediately.
    pub fn kill_tree(&self) {
        #[cfg(windows)]
        {
            self.job.terminate_all();
        }
        #[cfg(unix)]
        {
            let pgid = self.pgid.load(std::sync::atomic::Ordering::SeqCst);
            unix::kill_process_group(pgid);
        }
    }
}

/// Validates that `candidate_path` is permitted by `policy` (blocks `~/.ssh`, `~/.aws`,
/// and external directories outside `worktree_dir` + narrow `oauth_rw_paths`).
pub fn validate_sandbox_path_access(
    policy: &SandboxPolicy,
    candidate_path: &Path,
) -> Result<(), String> {
    let norm = normalize_slash_path(&candidate_path.to_string_lossy());
    let lower = norm.to_ascii_lowercase();
    if lower.contains("/.ssh")
        || lower.ends_with("/.ssh")
        || lower.contains("/.aws")
        || lower.ends_with("/.aws")
    {
        return Err(format!(
            "Sandbox denied access to sensitive credential path `{norm}`"
        ));
    }

    for blocked in &policy.blocked_sensitive_paths {
        let cleaned = blocked.trim_start_matches('~').to_ascii_lowercase();
        if !cleaned.is_empty() && lower.contains(&cleaned) {
            return Err(format!("Sandbox denied blocked path `{norm}`"));
        }
    }

    let wt = normalize_slash_path(&policy.worktree_dir);
    if !wt.is_empty() && is_path_within(&norm, &wt) {
        return Ok(());
    }

    for oauth in &policy.oauth_rw_paths {
        let clean_oauth = normalize_slash_path(oauth);
        if !clean_oauth.is_empty() && is_path_within(&norm, &clean_oauth) {
            return Ok(());
        }
    }

    Err(format!(
        "Sandbox denied access outside worktree `{}`: `{norm}`",
        policy.worktree_dir
    ))
}

/// Builds a scrubbed subprocess [`Command`] configured with `CREATE_NO_WINDOW` (Windows),
/// isolated process groups (Unix), `ARCCODE_ENV=1`, `ARCCODE_PANE_ID`, and optional localhost proxy URL.
pub fn build_sandboxed_command(policy: &SandboxPolicy, program: &str, args: &[String]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args);
    if !policy.worktree_dir.trim().is_empty() {
        cmd.current_dir(&policy.worktree_dir);
    }

    for secret_var in SCRUBBED_SECRET_ENV_VARS {
        cmd.env_remove(secret_var);
    }

    cmd.env("ARCCODE_ENV", "1");
    cmd.env("ARCCODE_PANE_ID", &policy.arccode_pane_id);
    if let Some(proxy_url) = &policy.proxy_base_url {
        cmd.env("OPENAI_BASE_URL", proxy_url);
        cmd.env("ANTHROPIC_BASE_URL", proxy_url);
    }

    configure_background_command(&mut cmd);
    #[cfg(unix)]
    unix::configure_isolated_process_group(&mut cmd);

    cmd
}
