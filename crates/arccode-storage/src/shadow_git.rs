//! External Shadow Git checkpoints, `tooBroad` guard, `gix 0.70.0` Level-2 hunk diffs,
//! Level-1 `numstat` summaries, and selective per-agent reversion.
//!
//! Never writes `.git` or hidden files inside user project folders.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use arccode_core::sandbox::{
    DiffHunk, DiffLine, DiffLineKind, DiffNumstatEntry, is_too_broad_path,
};

use crate::{AppPaths, StorageError};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Computes deterministic FNV-1a 64-bit hex hash for a canonical project path.
pub fn project_hash_for_path(path: &Path) -> String {
    let norm = path.to_string_lossy().replace('\\', "/");
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in norm.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// Resolves user `$HOME` / `USERPROFILE` for `tooBroad` checks without extra crates.
fn detect_home_dir() -> Option<String> {
    std::env::var("HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("USERPROFILE")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
}

/// Enforces the `tooBroad` checkpoint guard before initializing or restoring checkpoints.
pub fn ensure_not_too_broad(project_dir: &Path, paths: &AppPaths) -> Result<(), StorageError> {
    let home = detect_home_dir();
    let data_dir = paths.data_local_dir.to_string_lossy().to_string();
    let target = project_dir.to_string_lossy().to_string();
    if is_too_broad_path(&target, home.as_deref(), Some(&data_dir)) {
        return Err(StorageError::TooBroadPath(target));
    }
    Ok(())
}

/// Builds a `git` subprocess configured with `CREATE_NO_WINDOW` on Windows.
pub fn new_git_command() -> Command {
    let mut cmd = Command::new("git");
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn run_git_with_dirs(
    git_dir: &Path,
    work_tree: &Path,
    args: &[&str],
) -> Result<String, StorageError> {
    let output = new_git_command()
        .arg("--git-dir")
        .arg(git_dir)
        .arg("--work-tree")
        .arg(work_tree)
        .args(args)
        .output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(StorageError::Git(format!(
            "git {:?} failed ({}): {} {}",
            args,
            output.status,
            stderr.trim(),
            stdout.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// External Shadow Git repository rooted under `data_local_dir/checkpoints/<project_hash>`.
#[derive(Debug, Clone)]
pub struct ShadowGitRepo {
    pub work_tree: PathBuf,
    pub git_dir: PathBuf,
    pub project_hash: String,
}

impl ShadowGitRepo {
    /// Opens or initializes an external shadow git repo for `work_tree` after verifying `tooBroad`.
    pub fn init_external(work_tree: &Path, paths: &AppPaths) -> Result<Self, StorageError> {
        ensure_not_too_broad(work_tree, paths)?;
        let project_hash = project_hash_for_path(work_tree);
        let git_dir = paths.project_checkpoint_dir(&project_hash);
        if !git_dir.join("HEAD").exists() {
            fs::create_dir_all(&git_dir)?;
            let out = new_git_command()
                .arg("init")
                .arg("--bare")
                .arg(&git_dir)
                .output()?;
            if !out.status.success() {
                return Err(StorageError::Git(format!(
                    "git init --bare failed: {}",
                    String::from_utf8_lossy(&out.stderr)
                )));
            }
            let _ = run_git_with_dirs(&git_dir, work_tree, &["config", "user.name", "ARCcode"]);
            let _ = run_git_with_dirs(
                &git_dir,
                work_tree,
                &["config", "user.email", "arccode@local"],
            );
            let _ = run_git_with_dirs(&git_dir, work_tree, &["config", "core.autocrlf", "false"]);
        }

        Ok(Self {
            work_tree: work_tree.to_path_buf(),
            git_dir,
            project_hash,
        })
    }

    /// Snapshots current `work_tree` contents into the external shadow repo and returns the commit OID.
    pub fn create_checkpoint(&self, message: &str) -> Result<String, StorageError> {
        run_git_with_dirs(&self.git_dir, &self.work_tree, &["add", "-A"])?;
        run_git_with_dirs(
            &self.git_dir,
            &self.work_tree,
            &["commit", "--allow-empty", "-m", message],
        )?;
        let oid = run_git_with_dirs(&self.git_dir, &self.work_tree, &["rev-parse", "HEAD"])?;
        Ok(oid.trim().to_string())
    }

    /// Restores `work_tree` to `target_oid` while preserving all shadow commits for `/redo`.
    pub fn restore_checkpoint(&self, target_oid: &str) -> Result<(), StorageError> {
        let target_files_raw = run_git_with_dirs(
            &self.git_dir,
            &self.work_tree,
            &["ls-tree", "-r", "--name-only", target_oid],
        )?;
        let target_files: std::collections::BTreeSet<String> = target_files_raw
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();

        // Remove any tracked files added after `target_oid` (plus untracked worktree files).
        let current_tracked_raw = run_git_with_dirs(&self.git_dir, &self.work_tree, &["ls-files"])?;
        let current_untracked_raw = run_git_with_dirs(
            &self.git_dir,
            &self.work_tree,
            &["ls-files", "--others", "--exclude-standard"],
        )?;
        for rel in current_tracked_raw
            .lines()
            .chain(current_untracked_raw.lines())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !target_files.contains(rel) {
                let candidate = self.work_tree.join(rel);
                if candidate.is_file() {
                    let _ = fs::remove_file(&candidate);
                }
            }
        }

        run_git_with_dirs(
            &self.git_dir,
            &self.work_tree,
            &["read-tree", "--reset", "-u", target_oid],
        )?;
        Ok(())
    }

    /// Level-1 `numstat` summary comparing `work_tree` against `HEAD`.
    pub fn numstat_against_head(&self) -> Result<Vec<DiffNumstatEntry>, StorageError> {
        compute_numstat(&self.git_dir, &self.work_tree)
    }

    /// Level-2 lazy hunk diff for `rel_path` backed by `gix 0.70.0`.
    pub fn hunks_for_file(&self, rel_path: &str) -> Result<Vec<DiffHunk>, StorageError> {
        compute_hunks_with_gix(&self.git_dir, &self.work_tree, rel_path)
    }
}

/// Computes Level-1 `numstat` entries for either a regular `.git` worktree or external shadow repo.
pub fn compute_numstat(
    git_dir: &Path,
    work_tree: &Path,
) -> Result<Vec<DiffNumstatEntry>, StorageError> {
    // Stage intent-to-add? No, keep index untouched and combine tracked `diff --numstat` + untracked list.
    let mut entries = Vec::new();
    let has_head =
        run_git_with_dirs(git_dir, work_tree, &["rev-parse", "--verify", "HEAD"]).is_ok();
    if has_head {
        let out = run_git_with_dirs(git_dir, work_tree, &["diff", "--numstat", "HEAD"])?;
        for line in out.lines() {
            let parts: Vec<&str> = line.splitn(3, '\t').collect();
            if parts.len() != 3 {
                continue;
            }
            let is_binary = parts[0] == "-" || parts[1] == "-";
            let added = parts[0].parse::<usize>().unwrap_or(0);
            let deleted = parts[1].parse::<usize>().unwrap_or(0);
            entries.push(DiffNumstatEntry {
                path: parts[2].trim().to_string(),
                added,
                deleted,
                is_binary,
            });
        }
    }

    let untracked = run_git_with_dirs(
        git_dir,
        work_tree,
        &["ls-files", "--others", "--exclude-standard"],
    )?;
    for rel in untracked.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if entries.iter().any(|e| e.path == rel) {
            continue;
        }
        let full = work_tree.join(rel);
        let added = fs::read_to_string(&full)
            .map(|c| c.lines().count())
            .unwrap_or(0);
        entries.push(DiffNumstatEntry {
            path: rel.to_string(),
            added,
            deleted: 0,
            is_binary: false,
        });
    }

    Ok(entries)
}

/// Reads `rel_path` from `HEAD` using `gix 0.70.0` (pure Rust, zero FFI) and computes Level-2 hunks
/// against the live working-tree file.
pub fn compute_hunks_with_gix(
    git_dir: &Path,
    work_tree: &Path,
    rel_path: &str,
) -> Result<Vec<DiffHunk>, StorageError> {
    let old_text = read_head_blob_via_gix(git_dir, rel_path)?.unwrap_or_default();
    let full_path = work_tree.join(rel_path);
    let new_text = if full_path.exists() {
        fs::read_to_string(&full_path)?
    } else {
        String::new()
    };
    Ok(build_line_diff_hunks(&old_text, &new_text))
}

/// Uses `gix 0.70.0` (`default-features = false`) to read `rel_path` at `HEAD` in pure Rust.
pub fn read_head_blob_via_gix(
    git_dir: &Path,
    rel_path: &str,
) -> Result<Option<String>, StorageError> {
    let repo = gix::open(git_dir).map_err(|e| StorageError::Git(format!("gix open: {e}")))?;
    let Ok(tree) = repo.head_tree() else {
        return Ok(None);
    };
    let clean_rel = rel_path.replace('\\', "/");
    let Some(entry) = tree
        .lookup_entry_by_path(clean_rel.as_str())
        .map_err(|e| StorageError::Git(format!("gix lookup: {e}")))?
    else {
        return Ok(None);
    };
    let obj = entry
        .object()
        .map_err(|e| StorageError::Git(format!("gix object: {e}")))?;
    if obj.kind != gix::object::Kind::Blob {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&obj.data).to_string()))
}

fn build_line_diff_hunks(old_text: &str, new_text: &str) -> Vec<DiffHunk> {
    if old_text == new_text {
        return Vec::new();
    }
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();

    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix + prefix < old_lines.len()
        && suffix + prefix < new_lines.len()
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid_end = old_lines.len().saturating_sub(suffix);
    let new_mid_end = new_lines.len().saturating_sub(suffix);
    let ctx_before = prefix.saturating_sub(2);
    let ctx_after_end = (old_mid_end + 2).min(old_lines.len());

    let mut lines = Vec::new();
    for line in &old_lines[ctx_before..prefix] {
        lines.push(DiffLine {
            kind: DiffLineKind::Context,
            text: (*line).to_string(),
        });
    }
    for line in &old_lines[prefix..old_mid_end] {
        lines.push(DiffLine {
            kind: DiffLineKind::Removed,
            text: (*line).to_string(),
        });
    }
    for line in &new_lines[prefix..new_mid_end] {
        lines.push(DiffLine {
            kind: DiffLineKind::Added,
            text: (*line).to_string(),
        });
    }
    for line in &old_lines[old_mid_end..ctx_after_end] {
        lines.push(DiffLine {
            kind: DiffLineKind::Context,
            text: (*line).to_string(),
        });
    }

    vec![DiffHunk {
        header: format!(
            "@@ -{},{} +{},{} @@",
            ctx_before + 1,
            old_mid_end.saturating_sub(prefix),
            ctx_before + 1,
            new_mid_end.saturating_sub(prefix)
        ),
        lines,
    }]
}

/// Selectively reverts only `changed_paths` belonging to one agent back to `base_oid`
/// (works identically for Git worktrees and external Shadow Git repos, leaving other agents intact).
pub fn revert_agent_paths(
    git_dir: &Path,
    work_tree: &Path,
    base_oid: &str,
    changed_paths: &[String],
) -> Result<(), StorageError> {
    let base_tree_raw = run_git_with_dirs(
        git_dir,
        work_tree,
        &["ls-tree", "-r", "--name-only", base_oid],
    )?;
    let base_files: std::collections::BTreeSet<String> = base_tree_raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();

    for raw_rel in changed_paths {
        let rel = raw_rel.trim().replace('\\', "/");
        if rel.is_empty() {
            continue;
        }
        if base_files.contains(&rel) {
            run_git_with_dirs(git_dir, work_tree, &["checkout", base_oid, "--", &rel])?;
        } else {
            let full = work_tree.join(&rel);
            if full.is_file() {
                fs::remove_file(&full)?;
            }
        }
    }
    Ok(())
}
