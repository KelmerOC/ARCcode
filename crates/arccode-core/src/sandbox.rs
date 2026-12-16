//! Pure Phase 2a contracts for OS sandboxing, `tooBroad` checkpoint guard,
//! Turbo guardrails, synchronized `/undo`/`/redo`, 2-level lazy diffs, and PTY snapshots.
//!
//! Zero filesystem, network, process, or OS calls (`arccode-core` isolation).

use serde::{Deserialize, Serialize};

use crate::agent_detect::CliHonestyMatrix;

/// OS sandbox strictness profile (`ADR-007`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxProfile {
    /// Windows Job Object + Restricted Token + worktree ACL + Env Scrubbing;
    /// macOS Seatbelt; Linux `bwrap` + Landlock.
    #[default]
    CompatibleDefault,
    /// Windows AppContainer / stricter container isolation.
    StrictAppContainer,
}

/// Platform-agnostic sandbox policy enforced by `arccode-runtime/src/platform/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxPolicy {
    pub profile: SandboxProfile,
    pub worktree_dir: String,
    /// Narrow RW mounts strictly limited to CLI OAuth session file/dir (never `$HOME`).
    pub oauth_rw_paths: Vec<String>,
    /// Sensitive host paths explicitly denied (`~/.ssh`, `~/.aws`, browser profiles).
    pub blocked_sensitive_paths: Vec<String>,
    /// Localhost `axum` proxy base URL injected instead of real API keys.
    pub proxy_base_url: Option<String>,
    pub arccode_pane_id: String,
}

impl SandboxPolicy {
    /// Builds a default policy around `worktree_dir` with `~/.ssh` and `~/.aws` blocked.
    pub fn for_worktree(worktree_dir: impl Into<String>, pane_id: impl Into<String>) -> Self {
        Self {
            profile: SandboxProfile::CompatibleDefault,
            worktree_dir: worktree_dir.into(),
            oauth_rw_paths: Vec::new(),
            blocked_sensitive_paths: vec![String::from("~/.ssh"), String::from("~/.aws")],
            proxy_base_url: None,
            arccode_pane_id: pane_id.into(),
        }
    }
}

/// Non-disableable guardrails enforced in Turbo mode (`Phase 2a`).
#[derive(Debug, Clone, Default)]
pub struct TurboGuardrails;

impl TurboGuardrails {
    /// Validates a shell command or target path against non-disableable safety boundaries.
    pub fn validate_action(
        &self,
        command_preview: &str,
        target_path: Option<&str>,
        policy: &SandboxPolicy,
    ) -> Result<(), String> {
        let lower_cmd = command_preview.to_ascii_lowercase();
        let blocked_patterns = [
            ".ssh",
            ".aws",
            "id_rsa",
            "id_ed25519",
            "credentials",
            "rm -rf /",
            "rm -rf ~",
            "format c:",
            "mkfs.",
            "del /s /q c:\\",
            "reg delete hklm",
        ];
        for pat in blocked_patterns {
            if lower_cmd.contains(pat) {
                return Err(format!(
                    "Turbo guardrail blocked sensitive or destructive pattern `{pat}`"
                ));
            }
        }

        if let Some(raw_target) = target_path {
            let norm_target = normalize_slash_path(raw_target);
            let lower_target = norm_target.to_ascii_lowercase();
            if lower_target.contains("/.ssh") || lower_target.contains("/.aws") {
                return Err(format!(
                    "Turbo guardrail blocked sensitive path `{raw_target}`"
                ));
            }
            let norm_worktree = normalize_slash_path(&policy.worktree_dir);
            if !norm_worktree.is_empty() && !is_path_within(&norm_target, &norm_worktree) {
                let allowed_oauth = policy
                    .oauth_rw_paths
                    .iter()
                    .any(|p| is_path_within(&norm_target, &normalize_slash_path(p)));
                if !allowed_oauth {
                    return Err(format!(
                        "Turbo guardrail blocked write outside worktree: `{raw_target}`"
                    ));
                }
            }
        }

        Ok(())
    }
}

/// Normalizes Windows/POSIX path separators to `/` and strips trailing slashes (preserving `/` or `c:/`).
pub fn normalize_slash_path(raw: &str) -> String {
    let replaced = raw.trim().replace('\\', "/");
    if replaced == "/" {
        return replaced;
    }
    if replaced.len() == 3 && replaced.as_bytes()[1] == b':' && replaced.as_bytes()[2] == b'/' {
        return replaced;
    }
    if replaced.len() == 2 && replaced.as_bytes()[1] == b':' {
        return format!("{replaced}/");
    }
    let trimmed = replaced.trim_end_matches('/');
    if trimmed.is_empty() {
        String::from("/")
    } else {
        trimmed.to_string()
    }
}

fn paths_equal(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Returns `true` if `candidate` equals or lies inside `parent` (normalized slash paths).
pub fn is_path_within(candidate: &str, parent: &str) -> bool {
    let c = normalize_slash_path(candidate);
    let p = normalize_slash_path(parent);
    if paths_equal(&c, &p) {
        return true;
    }
    let prefix = if p.ends_with('/') { p } else { format!("{p}/") };
    if c.len() <= prefix.len() {
        return false;
    }
    c[..prefix.len()].eq_ignore_ascii_case(&prefix)
}

fn is_filesystem_root(norm: &str) -> bool {
    if norm == "/" {
        return true;
    }
    let bytes = norm.as_bytes();
    bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/'
}

/// `tooBroad` checkpoint guard (`ADR-011`, `phase-2a.md`):
/// Rejects `/`, drive roots (`C:\`), `$HOME`, `data_local_dir`, and ancestors of `data_local_dir`
/// so shadow git checkpoints never capture dotfiles or the user's entire home directory.
pub fn is_too_broad_path(
    target_path: &str,
    home_dir: Option<&str>,
    data_local_dir: Option<&str>,
) -> bool {
    let target = normalize_slash_path(target_path);
    if target.is_empty() || is_filesystem_root(&target) {
        return true;
    }

    if let Some(home) = home_dir.map(normalize_slash_path).filter(|h| !h.is_empty()) {
        if paths_equal(&target, &home) {
            return true;
        }
        // Reject ancestors of $HOME (e.g. `/Users` or `C:/Users`).
        if is_path_within(&home, &target) {
            return true;
        }
    }

    if let Some(data_dir) = data_local_dir
        .map(normalize_slash_path)
        .filter(|d| !d.is_empty())
        && (paths_equal(&target, &data_dir)
            || is_path_within(&target, &data_dir)
            || is_path_within(&data_dir, &target))
    {
        return true;
    }

    false
}

/// Single atomic snapshot pairing CIR conversation JSON with a Shadow Git / worktree checkpoint OID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoRedoEntry {
    pub checkpoint_id: String,
    pub commit_oid: String,
    pub cir_snapshot_json: String,
    pub label: String,
}

/// Synchronized `/undo` and `/redo` timeline stack per thread.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoRedoStack {
    undo_stack: Vec<UndoRedoEntry>,
    redo_stack: Vec<UndoRedoEntry>,
}

impl UndoRedoStack {
    pub fn push(&mut self, entry: UndoRedoEntry) {
        self.undo_stack.push(entry);
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> Option<UndoRedoEntry> {
        let entry = self.undo_stack.pop()?;
        self.redo_stack.push(entry.clone());
        Some(entry)
    }

    pub fn redo(&mut self) -> Option<UndoRedoEntry> {
        let entry = self.redo_stack.pop()?;
        self.undo_stack.push(entry.clone());
        Some(entry)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn latest_checkpoint_id(&self) -> Option<&str> {
        self.undo_stack.last().map(|e| e.checkpoint_id.as_str())
    }
}

/// Level-1 lightweight diff stat (`git diff --numstat`) for agent cards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffNumstatEntry {
    pub path: String,
    pub added: usize,
    pub deleted: usize,
    pub is_binary: bool,
}

/// Line classification inside a Level-2 diff hunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffLineKind {
    Context,
    Added,
    Removed,
}

/// Single line inside a [`DiffHunk`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
}

/// Level-2 hunk-by-hunk diff loaded lazily only when focused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffHunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
}

/// ANSI / xterm-256 / 24-bit RGB color reference for a PTY cell span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalColor {
    #[default]
    DefaultFg,
    DefaultBg,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// Contiguous horizontal run of PTY cells sharing identical colors and text attributes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TerminalCellSpan {
    pub start_col: u16,
    pub text: String,
    pub fg: TerminalColor,
    pub bg: TerminalColor,
    pub inverse: bool,
    pub bold: bool,
    pub dim: bool,
}

/// One styled row inside [`TerminalSnapshot`] preserving ANSI/256/RGB colors and attributes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TerminalStyledRow {
    pub spans: Vec<TerminalCellSpan>,
}

const fn default_true() -> bool {
    true
}

/// Lightweight immutable snapshot of an embedded PTY VT100 grid for `iced::widget::canvas`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSnapshot {
    pub pane_id: String,
    pub cols: u16,
    pub rows: u16,
    pub lines: Vec<String>,
    #[serde(default)]
    pub styled_rows: Vec<TerminalStyledRow>,
    pub cursor_col: u16,
    pub cursor_row: u16,
    #[serde(default)]
    pub app_cursor_mode: bool,
    #[serde(default)]
    pub alt_screen: bool,
    #[serde(default = "default_true")]
    pub cursor_visible: bool,
    pub title: String,
    pub content_seq: u64,
    pub arccode_env_active: bool,
}

/// Runtime status and honesty disclosure for one external CLI adapter (`claude`, `opencode`, ...).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliAdapterInfo {
    pub cli_id: String,
    pub binary_name: String,
    pub available: bool,
    pub binary_path: Option<String>,
    pub auth_mode: String,
    pub honesty: CliHonestyMatrix,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn too_broad_guard_rejects_root_home_data_dir_and_dotfiles_parent() {
        let home = "/home/alice";
        let data_dir = "/home/alice/.local/share/ARCcode";

        assert!(is_too_broad_path("/", Some(home), Some(data_dir)));
        assert!(is_too_broad_path(
            "C:\\",
            Some("C:\\Users\\alice"),
            Some("C:\\Users\\alice\\AppData\\Local\\ARCcode")
        ));
        assert!(is_too_broad_path("/home/alice", Some(home), Some(data_dir)));
        assert!(is_too_broad_path(
            "/home/alice/",
            Some(home),
            Some(data_dir)
        ));
        assert!(is_too_broad_path(data_dir, Some(home), Some(data_dir)));
        assert!(is_too_broad_path(
            "/home/alice/.local/share/ARCcode/checkpoints",
            Some(home),
            Some(data_dir)
        ));

        // Real project subdirectory outside data_dir is allowed.
        assert!(!is_too_broad_path(
            "/home/alice/projects/my-app",
            Some(home),
            Some(data_dir)
        ));
        assert!(!is_too_broad_path(
            "D:\\Test-repos\\LlmCode",
            Some("C:\\Users\\kelme"),
            Some("C:\\Users\\kelme\\AppData\\Local\\ARCcode")
        ));
    }

    #[test]
    fn turbo_guardrails_block_sensitive_paths_and_outside_worktree_writes() {
        let policy = SandboxPolicy::for_worktree("D:/tmp/wt-agent-1", "pane-1");
        let guard = TurboGuardrails;

        assert!(
            guard
                .validate_action("cat ~/.ssh/id_rsa", None, &policy)
                .is_err()
        );
        assert!(
            guard
                .validate_action(
                    "write file",
                    Some("C:/Users/alice/.aws/credentials"),
                    &policy
                )
                .is_err()
        );
        assert!(
            guard
                .validate_action("write file", Some("D:/other-project/main.rs"), &policy)
                .is_err()
        );
        assert!(
            guard
                .validate_action("cargo test", Some("D:/tmp/wt-agent-1/src/lib.rs"), &policy)
                .is_ok()
        );
    }

    #[test]
    fn undo_redo_stack_tracks_synchronized_entries() {
        let mut stack = UndoRedoStack::default();
        assert!(!stack.can_undo());
        assert!(!stack.can_redo());

        stack.push(UndoRedoEntry {
            checkpoint_id: String::from("cp-1"),
            commit_oid: String::from("oid-1"),
            cir_snapshot_json: String::from("{\"messages\":1}"),
            label: String::from("Turn 1"),
        });
        assert!(stack.can_undo());
        assert_eq!(stack.latest_checkpoint_id(), Some("cp-1"));

        let undone = stack.undo().expect("undo");
        assert_eq!(undone.checkpoint_id, "cp-1");
        assert!(!stack.can_undo());
        assert!(stack.can_redo());

        let redone = stack.redo().expect("redo");
        assert_eq!(redone.commit_oid, "oid-1");
        assert!(stack.can_undo());
        assert!(!stack.can_redo());
    }
}
