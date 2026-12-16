//! Resource 1 (Files / Git Worktrees / Shadow Git) and Resource 2 (Serialized `GIT_Q` queue).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};

use arccode_core::sandbox::{DiffHunk, DiffNumstatEntry, normalize_slash_path};
use arccode_storage::shadow_git::{
    ShadowGitRepo, compute_hunks_with_gix, compute_numstat, ensure_not_too_broad, new_git_command,
    project_hash_for_path, revert_agent_paths,
};
use arccode_storage::{AppPaths, StorageError};
use tokio::sync::Mutex;

/// Slugifies an agent/branch identifier safely for filesystem paths and Git branch names.
pub fn slugify_agent_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        String::from("agent")
    } else {
        trimmed.to_string()
    }
}

/// Allocated isolated workspace for a single agent (`GitWorktree` or `ShadowGit`).
#[derive(Debug, Clone)]
pub struct AgentWorkspace {
    pub agent_id: String,
    pub branch_name: String,
    pub work_dir: PathBuf,
    pub git_dir: PathBuf,
    pub base_oid: String,
    pub uses_worktree: bool,
}

/// Coordinates external Git worktrees, external shadow git fallback, and serialized `GIT_Q`.
#[derive(Clone)]
pub struct WorktreeManager {
    paths: AppPaths,
    /// Serialized `GIT_Q` preventing concurrent `index.lock` errors on integration.
    git_q: Arc<Mutex<()>>,
    /// Paths edited externally by the user; `GIT_Q` refuses automated integration on these paths.
    blocked_paths: Arc<StdMutex<BTreeSet<String>>>,
}

impl WorktreeManager {
    pub fn new(paths: AppPaths) -> Self {
        Self {
            paths,
            git_q: Arc::new(Mutex::new(())),
            blocked_paths: Arc::new(StdMutex::new(BTreeSet::new())),
        }
    }

    /// Blocks automated `GIT_Q` integration for `path` (called when user edits externally).
    pub fn block_path_for_external_edit(&self, path: &Path) {
        let norm = normalize_slash_path(&path.to_string_lossy());
        if let Ok(mut guard) = self.blocked_paths.lock() {
            guard.insert(norm);
        }
    }

    /// Clears external edit block for `path` once user acknowledges or saves cleanly.
    pub fn unblock_path(&self, path: &Path) {
        let norm = normalize_slash_path(&path.to_string_lossy());
        if let Ok(mut guard) = self.blocked_paths.lock() {
            guard.remove(&norm);
        }
    }

    /// Returns `true` if `path` is currently locked by an external user edit.
    pub fn is_path_blocked(&self, path: &Path) -> bool {
        let norm = normalize_slash_path(&path.to_string_lossy());
        self.blocked_paths
            .lock()
            .map(|g| g.contains(&norm))
            .unwrap_or(false)
    }

    /// Prepares an isolated workspace for `agent_id`:
    /// - If `project_dir/.git` exists -> creates an external Git worktree under `data_local_dir/worktrees/`.
    /// - Otherwise -> initializes external shadow git under `data_local_dir/checkpoints/` (`tooBroad` guarded).
    pub async fn prepare_agent_workspace(
        &self,
        project_dir: &Path,
        agent_id: &str,
    ) -> Result<AgentWorkspace, StorageError> {
        ensure_not_too_broad(project_dir, &self.paths)?;
        let _q = self.git_q.lock().await;

        let slug = slugify_agent_id(agent_id);
        let proj_hash = project_hash_for_path(project_dir);

        if project_dir.join(".git").exists() {
            let wt_root = self.paths.worktrees_dir().join(&proj_hash);
            fs::create_dir_all(&wt_root)?;
            let wt_dir = wt_root.join(&slug);
            let branch = format!("arccode/{slug}");

            if wt_dir.exists() {
                let _ = self.remove_worktree_inner(project_dir, &wt_dir);
            }

            let head_out = new_git_command()
                .current_dir(project_dir)
                .args(["rev-parse", "HEAD"])
                .output()?;
            if !head_out.status.success() {
                return Err(StorageError::Git(format!(
                    "git rev-parse HEAD failed: {}",
                    String::from_utf8_lossy(&head_out.stderr)
                )));
            }
            let base_oid = String::from_utf8_lossy(&head_out.stdout).trim().to_string();

            let add_out = new_git_command()
                .current_dir(project_dir)
                .args(["worktree", "add", "-B", &branch])
                .arg(&wt_dir)
                .arg(&base_oid)
                .output()?;
            if !add_out.status.success() {
                return Err(StorageError::Git(format!(
                    "git worktree add failed: {}",
                    String::from_utf8_lossy(&add_out.stderr)
                )));
            }

            let git_dir = project_dir.join(".git").join("worktrees").join(&slug);
            let resolved_git_dir = if git_dir.exists() {
                git_dir
            } else {
                project_dir.join(".git")
            };

            Ok(AgentWorkspace {
                agent_id: agent_id.to_string(),
                branch_name: branch,
                work_dir: wt_dir,
                git_dir: resolved_git_dir,
                base_oid,
                uses_worktree: true,
            })
        } else {
            let shadow = ShadowGitRepo::init_external(project_dir, &self.paths)?;
            let base_oid = shadow.create_checkpoint(&format!("base-{slug}"))?;
            Ok(AgentWorkspace {
                agent_id: agent_id.to_string(),
                branch_name: String::from("shadow-main"),
                work_dir: project_dir.to_path_buf(),
                git_dir: shadow.git_dir,
                base_oid,
                uses_worktree: false,
            })
        }
    }

    /// Serialized `GIT_Q` integration: commits agent worktree changes and merges/cherry-picks into
    /// `project_dir` without `index.lock` collisions, refusing any externally-edited path.
    pub async fn commit_and_integrate_serialized(
        &self,
        project_dir: &Path,
        workspace: &AgentWorkspace,
        commit_message: &str,
        touched_rel_paths: &[String],
    ) -> Result<String, StorageError> {
        let _q = self.git_q.lock().await;

        for rel in touched_rel_paths {
            let full_target = project_dir.join(rel);
            if self.is_path_blocked(&full_target) {
                return Err(StorageError::Git(format!(
                    "GIT_Q blocked: `{rel}` was modified externally by the user"
                )));
            }
        }

        if !workspace.uses_worktree {
            let add_out = new_git_command()
                .arg("--git-dir")
                .arg(&workspace.git_dir)
                .arg("--work-tree")
                .arg(&workspace.work_dir)
                .args(["add", "-A"])
                .output()?;
            if !add_out.status.success() {
                return Err(StorageError::Git(
                    String::from_utf8_lossy(&add_out.stderr).to_string(),
                ));
            }
            let c_out = new_git_command()
                .arg("--git-dir")
                .arg(&workspace.git_dir)
                .arg("--work-tree")
                .arg(&workspace.work_dir)
                .args(["commit", "--allow-empty", "-m", commit_message])
                .output()?;
            if !c_out.status.success() {
                return Err(StorageError::Git(
                    String::from_utf8_lossy(&c_out.stderr).to_string(),
                ));
            }
            let rev = new_git_command()
                .arg("--git-dir")
                .arg(&workspace.git_dir)
                .arg("--work-tree")
                .arg(&workspace.work_dir)
                .args(["rev-parse", "HEAD"])
                .output()?;
            return Ok(String::from_utf8_lossy(&rev.stdout).trim().to_string());
        }

        // Real Git worktree: commit inside worktree, then apply/cherry-pick into main repo under GIT_Q.
        let wt_add = new_git_command()
            .current_dir(&workspace.work_dir)
            .args(["add", "-A"])
            .output()?;
        if !wt_add.status.success() {
            return Err(StorageError::Git(
                String::from_utf8_lossy(&wt_add.stderr).to_string(),
            ));
        }

        let wt_commit = new_git_command()
            .current_dir(&workspace.work_dir)
            .args(["commit", "--allow-empty", "-m", commit_message])
            .output()?;
        if !wt_commit.status.success() {
            return Err(StorageError::Git(
                String::from_utf8_lossy(&wt_commit.stderr).to_string(),
            ));
        }

        let wt_rev = new_git_command()
            .current_dir(&workspace.work_dir)
            .args(["rev-parse", "HEAD"])
            .output()?;
        let wt_oid = String::from_utf8_lossy(&wt_rev.stdout).trim().to_string();

        // Integrate into main repo using `git cherry-pick --no-commit` or `git merge --no-ff`?
        // Applying only non-empty commit via `cherry-pick` keeps main branch clean and serialized under GIT_Q!
        if wt_oid != workspace.base_oid {
            let cp = new_git_command()
                .current_dir(project_dir)
                .args(["cherry-pick", &wt_oid])
                .output()?;
            if !cp.status.success() {
                let _ = new_git_command()
                    .current_dir(project_dir)
                    .args(["cherry-pick", "--abort"])
                    .output();
                return Err(StorageError::Git(format!(
                    "GIT_Q cherry-pick conflict for {}: {}",
                    workspace.agent_id,
                    String::from_utf8_lossy(&cp.stderr).trim()
                )));
            }
        }

        let main_rev = new_git_command()
            .current_dir(project_dir)
            .args(["rev-parse", "HEAD"])
            .output()?;
        Ok(String::from_utf8_lossy(&main_rev.stdout).trim().to_string())
    }

    /// Cleans up a worktree strictly verifying `.git` exists inside `project_dir` before removing.
    pub async fn cleanup_worktree(
        &self,
        project_dir: &Path,
        workspace: &AgentWorkspace,
    ) -> Result<(), StorageError> {
        if !workspace.uses_worktree {
            return Ok(());
        }
        let _q = self.git_q.lock().await;
        self.remove_worktree_inner(project_dir, &workspace.work_dir)
    }

    fn remove_worktree_inner(&self, project_dir: &Path, wt_dir: &Path) -> Result<(), StorageError> {
        if !project_dir.join(".git").exists() {
            return Err(StorageError::Git(String::from(
                "Refusing worktree cleanup without `.git` repository",
            )));
        }
        let out = new_git_command()
            .current_dir(project_dir)
            .args(["worktree", "remove", "--force"])
            .arg(wt_dir)
            .output()?;
        if !out.status.success() && wt_dir.exists() {
            let _ = fs::remove_dir_all(wt_dir);
            let _ = new_git_command()
                .current_dir(project_dir)
                .args(["worktree", "prune"])
                .output();
        }
        Ok(())
    }

    /// Level-1 `numstat` summary for an agent's workspace.
    pub fn numstat(
        &self,
        workspace: &AgentWorkspace,
    ) -> Result<Vec<DiffNumstatEntry>, StorageError> {
        compute_numstat(&workspace.git_dir, &workspace.work_dir)
    }

    /// Level-2 lazy hunk diff for one file using `gix 0.70.0`.
    pub fn hunks_for_file(
        &self,
        workspace: &AgentWorkspace,
        rel_path: &str,
    ) -> Result<Vec<DiffHunk>, StorageError> {
        compute_hunks_with_gix(&workspace.git_dir, &workspace.work_dir, rel_path)
    }

    /// Selectively reverts only one agent's modified paths back to `workspace.base_oid`.
    pub async fn revert_agent(
        &self,
        workspace: &AgentWorkspace,
        changed_paths: &[String],
    ) -> Result<(), StorageError> {
        let _q = self.git_q.lock().await;
        revert_agent_paths(
            &workspace.git_dir,
            &workspace.work_dir,
            &workspace.base_oid,
            changed_paths,
        )
    }
}
