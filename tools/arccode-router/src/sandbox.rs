//! Phase 6C: Isolated Git worktree sandboxes (`<arcapp_home>\sandboxes\<project_hash>\<sandbox_id>\`)
//! with persistent atomic indexing, UTF-8-safe 64 KiB diff truncation, controlled promotion with
//! automatic conflict abort, and policy-verified cleanup.
//!
//! All `git` invocations execute directly via `std::process::Command::new("git")` with discrete
//! arguments (never through a shell) and `CREATE_NO_WINDOW` on Windows.

use crate::packs::PermissionMode;
use crate::policy::{
    IsolationCapabilities, LogicalPolicyIsolator, OsIsolator, PolicyGuard, default_os_isolator,
    is_within, normalize_path, project_hash,
};
use crate::state::{AppPaths, write_atomic};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;

pub const SANDBOX_SCHEMA_VERSION: u32 = 1;
pub const MAX_SANDBOX_ID_LEN: usize = 64;
pub const MAX_DIFF_BYTES: usize = 65_536;
pub const SANDBOX_BRANCH_PREFIX: &str = "arccode/sandbox-";

const RESERVED_SANDBOX_SLUGS: &[&str] = &[
    "index", "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7",
    "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

fn index_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn default_schema_version() -> u32 {
    SANDBOX_SCHEMA_VERSION
}

fn default_true() -> bool {
    true
}

/// Structured error returned by sandbox operations so HTTP handlers map status codes and
/// conflict file lists cleanly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
    pub conflicts: Vec<String>,
}

impl SandboxError {
    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: 400,
            code,
            message: message.into(),
            conflicts: Vec::new(),
        }
    }

    pub fn not_found(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: 404,
            code,
            message: message.into(),
            conflicts: Vec::new(),
        }
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: 409,
            code,
            message: message.into(),
            conflicts: Vec::new(),
        }
    }

    pub fn conflict_with_files(
        code: &'static str,
        message: impl Into<String>,
        conflicts: Vec<String>,
    ) -> Self {
        Self {
            status: 409,
            code,
            message: message.into(),
            conflicts,
        }
    }

    pub fn internal(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: 500,
            code,
            message: message.into(),
            conflicts: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxEntry {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub repo_root: String,
    pub project_hash: String,
    pub worktree_path: String,
    pub branch: String,
    pub base_branch: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxIndex {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub sandboxes: Vec<SandboxEntry>,
}

impl Default for SandboxIndex {
    fn default() -> Self {
        Self {
            schema_version: SANDBOX_SCHEMA_VERSION,
            sandboxes: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct CreateSandboxRequest {
    pub repo_path: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateSandboxResponse {
    pub ok: bool,
    pub sandbox: SandboxEntry,
    pub main_repo_dirty: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    pub isolation_capabilities: IsolationCapabilities,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SandboxListItem {
    #[serde(flatten)]
    pub entry: SandboxEntry,
    pub exists_on_disk: bool,
    pub dirty: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxDiffStatusEntry {
    pub code: String,
    pub path: String,
    pub untracked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxCommitSummary {
    pub hash: String,
    pub subject: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SandboxDiffResponse {
    pub ok: bool,
    pub id: String,
    pub branch: String,
    pub base_branch: String,
    pub dirty: bool,
    pub status: Vec<SandboxDiffStatusEntry>,
    pub stat: String,
    pub ahead_commits: Vec<SandboxCommitSummary>,
    pub diff: String,
    pub diff_bytes: usize,
    pub truncated: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PromoteSandboxRequest {
    #[serde(default = "default_true")]
    pub dry_run: bool,
    #[serde(default)]
    pub confirm: bool,
}

impl Default for PromoteSandboxRequest {
    fn default() -> Self {
        Self {
            dry_run: true,
            confirm: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PromoteSandboxResponse {
    pub ok: bool,
    pub id: String,
    pub dry_run: bool,
    pub promoted: bool,
    pub branch: String,
    pub base_branch: String,
    pub worktree_dirty: bool,
    pub main_repo_dirty: bool,
    pub commits: Vec<SandboxCommitSummary>,
    pub can_merge_cleanly: bool,
    pub conflicts: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_commit: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiscardSandboxResponse {
    pub ok: bool,
    pub id: String,
    pub removed: bool,
    pub branch_deleted: bool,
    pub warnings: Vec<String>,
}

// =============================================================================================
// Validation, Path Confinement, Argument Builders, and UTF-8 Safe Truncation
// =============================================================================================

/// Validates a sandbox identifier strictly as `[a-z0-9-]` (1..=64 chars, no `..`, no separators,
/// no leading/trailing hyphens, and no reserved slugs or Windows device names).
pub fn validate_sandbox_id(id: &str) -> Result<(), SandboxError> {
    if id.is_empty() || id.len() > MAX_SANDBOX_ID_LEN {
        return Err(SandboxError::bad_request(
            "invalid_sandbox_id",
            format!("El id de sandbox debe tener entre 1 y {MAX_SANDBOX_ID_LEN} caracteres."),
        ));
    }
    if id.contains("..") || id.contains('/') || id.contains('\\') {
        return Err(SandboxError::bad_request(
            "invalid_sandbox_id",
            "El id de sandbox no puede contener '..' ni separadores de ruta.",
        ));
    }
    if id.starts_with('-') || id.ends_with('-') {
        return Err(SandboxError::bad_request(
            "invalid_sandbox_id",
            "El id de sandbox no puede empezar ni terminar con '-'.",
        ));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(SandboxError::bad_request(
            "invalid_sandbox_id",
            "El id de sandbox solo puede contener [a-z0-9-].",
        ));
    }
    if RESERVED_SANDBOX_SLUGS.contains(&id) {
        return Err(SandboxError::bad_request(
            "invalid_sandbox_id",
            format!("El id de sandbox '{id}' esta reservado."),
        ));
    }
    Ok(())
}

/// Generates a unique, valid sandbox slug (`[a-z0-9-]`) optionally prefixed from a human name.
pub fn generate_sandbox_id(name: Option<&str>) -> String {
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let mut prefix = String::new();
    if let Some(raw) = name {
        let mut last_dash = false;
        for ch in raw.trim().to_ascii_lowercase().chars() {
            if prefix.len() >= 28 {
                break;
            }
            if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
                prefix.push(ch);
                last_dash = false;
            } else if !last_dash && !prefix.is_empty() {
                prefix.push('-');
                last_dash = true;
            }
        }
    }
    let clean_prefix = prefix.trim_matches('-');
    if clean_prefix.is_empty() {
        format!("sb-{suffix}")
    } else {
        format!("{clean_prefix}-{suffix}")
    }
}

pub fn sandbox_branch_name(id: &str) -> Result<String, SandboxError> {
    validate_sandbox_id(id)?;
    Ok(format!("{SANDBOX_BRANCH_PREFIX}{id}"))
}

pub fn index_file_path(paths: &AppPaths) -> PathBuf {
    paths.sandboxes_dir.join("index.json")
}

/// Verifies that `worktree_path` normalizes cleanly and resides strictly inside `sandboxes_dir`
/// (never equal to `sandboxes_dir` itself).
pub fn ensure_within_sandboxes_dir(
    worktree_path: &str,
    sandboxes_dir: &Path,
) -> Result<String, SandboxError> {
    let root_raw = sandboxes_dir.to_string_lossy();
    let norm_root = normalize_path(&root_raw).map_err(|e| {
        SandboxError::internal(
            "invalid_sandboxes_dir",
            format!("Directorio base de sandboxes invalido: {e}"),
        )
    })?;
    let norm_wt = normalize_path(worktree_path).map_err(|e| {
        SandboxError::bad_request(
            "sandbox_outside_root",
            format!("Ruta de worktree invalida: {e}"),
        )
    })?;

    if !is_within(&norm_wt, &norm_root) || norm_wt.eq_ignore_ascii_case(&norm_root) {
        return Err(SandboxError::bad_request(
            "sandbox_outside_root",
            format!(
                "Ruta de worktree '{}' rechazada: debe estar estrictamente dentro de '{}'.",
                norm_wt, norm_root
            ),
        ));
    }
    Ok(norm_wt)
}

/// Truncates `input` to at most `max_bytes` bytes strictly on a valid UTF-8 character boundary.
/// Never panics on multibyte characters (accents, CJK, emojis).
pub fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    (input[..end].to_owned(), true)
}

pub fn build_worktree_add_args(repo_root: &str, branch: &str, worktree_path: &str) -> Vec<String> {
    vec![
        "-C".to_owned(),
        repo_root.to_owned(),
        "worktree".to_owned(),
        "add".to_owned(),
        "-b".to_owned(),
        branch.to_owned(),
        worktree_path.to_owned(),
        "HEAD".to_owned(),
    ]
}

pub fn build_worktree_remove_args(repo_root: &str, worktree_path: &str, force: bool) -> Vec<String> {
    let mut args = vec![
        "-C".to_owned(),
        repo_root.to_owned(),
        "worktree".to_owned(),
        "remove".to_owned(),
    ];
    if force {
        args.push("--force".to_owned());
    }
    args.push(worktree_path.to_owned());
    args
}

pub fn build_worktree_prune_args(repo_root: &str) -> Vec<String> {
    vec![
        "-C".to_owned(),
        repo_root.to_owned(),
        "worktree".to_owned(),
        "prune".to_owned(),
    ]
}

pub fn build_branch_delete_args(repo_root: &str, branch: &str, force: bool) -> Vec<String> {
    vec![
        "-C".to_owned(),
        repo_root.to_owned(),
        "branch".to_owned(),
        if force { "-D" } else { "-d" }.to_owned(),
        branch.to_owned(),
    ]
}

pub fn parse_porcelain_status(raw: &str) -> Vec<SandboxDiffStatusEntry> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed_end = line.trim_end_matches('\r');
        if trimmed_end.len() < 3
            || !trimmed_end.is_char_boundary(2)
            || !trimmed_end.is_char_boundary(3)
        {
            continue;
        }
        let code = trimmed_end[..2].to_owned();
        let path = trimmed_end[3..].trim().to_owned();
        if path.is_empty() {
            continue;
        }
        let untracked = code == "??";
        out.push(SandboxDiffStatusEntry {
            code,
            path,
            untracked,
        });
    }
    out
}

pub fn parse_ahead_commits(raw: &str) -> Vec<SandboxCommitSummary> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let clean = line.trim_end_matches('\r');
        if clean.is_empty() {
            continue;
        }
        if let Some((hash, subject)) = clean.split_once('\t') {
            out.push(SandboxCommitSummary {
                hash: hash.trim().to_owned(),
                subject: subject.trim().to_owned(),
            });
        }
    }
    out
}

// =============================================================================================
// Persistent Index I/O (atomic on Windows via state::write_atomic)
// =============================================================================================

pub fn load_index(paths: &AppPaths) -> Result<SandboxIndex, SandboxError> {
    let file = index_file_path(paths);
    if !file.exists() {
        return Ok(SandboxIndex::default());
    }
    let text = fs::read_to_string(&file).map_err(|e| {
        SandboxError::internal(
            "io_error",
            format!("Error leyendo {}: {e}", file.display()),
        )
    })?;
    if text.trim().is_empty() {
        return Ok(SandboxIndex::default());
    }
    serde_json::from_str(&text).map_err(|e| {
        SandboxError::internal(
            "io_error",
            format!("JSON invalido en {}: {e}", file.display()),
        )
    })
}

pub fn save_index(paths: &AppPaths, index: &SandboxIndex) -> Result<(), SandboxError> {
    paths
        .ensure_dirs()
        .map_err(|e| SandboxError::internal("io_error", e))?;
    let file = index_file_path(paths);
    let body = serde_json::to_string_pretty(index).map_err(|e| {
        SandboxError::internal("io_error", format!("Error serializando indice de sandboxes: {e}"))
    })?;
    write_atomic(&file, body.as_bytes()).map_err(|e| SandboxError::internal("io_error", e))
}

// =============================================================================================
// Direct Git Subprocess Execution (Zero Shell, CREATE_NO_WINDOW on Windows)
// =============================================================================================

struct GitOutput {
    status_code: i32,
    success: bool,
    stdout: String,
    stderr: String,
}

fn run_git<I, S>(args: I) -> Result<GitOutput, SandboxError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let mut cmd = Command::new("git");
    cmd.args(args);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            SandboxError::internal(
                "git_not_found",
                "No se encontro el ejecutable 'git' en PATH.",
            )
        } else {
            SandboxError::internal("git_error", format!("No se pudo ejecutar git: {e}"))
        }
    })?;
    Ok(GitOutput {
        status_code: output.status.code().unwrap_or(-1),
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn check_dirty(repo_or_worktree: &str) -> Result<bool, SandboxError> {
    let out = run_git(["-C", repo_or_worktree, "status", "--porcelain=v1"])?;
    if !out.success {
        return Err(SandboxError::internal(
            "git_error",
            format!("git status fallo en '{repo_or_worktree}': {}", out.stderr.trim()),
        ));
    }
    Ok(!out.stdout.trim().is_empty())
}

fn resolve_repo_toplevel(repo_path: &str) -> Result<String, SandboxError> {
    let trimmed = repo_path.trim();
    if trimmed.is_empty() {
        return Err(SandboxError::bad_request(
            "invalid_repo_path",
            "Debes especificar 'repo_path'.",
        ));
    }
    let norm_input = normalize_path(trimmed).map_err(|e| {
        SandboxError::bad_request("invalid_repo_path", format!("repo_path invalido: {e}"))
    })?;
    if !Path::new(&norm_input).is_dir() {
        return Err(SandboxError::bad_request(
            "invalid_repo_path",
            format!("El directorio '{norm_input}' no existe."),
        ));
    }
    let out = run_git(["-C", norm_input.as_str(), "rev-parse", "--show-toplevel"])?;
    if !out.success {
        return Err(SandboxError::bad_request(
            "not_a_git_repo",
            format!(
                "'{norm_input}' no es un repositorio Git valido: {}",
                out.stderr.trim()
            ),
        ));
    }
    let raw_top = out.stdout.trim();
    normalize_path(raw_top).map_err(|e| {
        SandboxError::internal(
            "git_error",
            format!("No se pudo normalizar la raiz del repositorio '{raw_top}': {e}"),
        )
    })
}

fn current_branch_or_head(repo_root: &str) -> Result<(String, bool), SandboxError> {
    let head_check = run_git(["-C", repo_root, "rev-parse", "--verify", "HEAD"])?;
    if !head_check.success {
        return Err(SandboxError::bad_request(
            "empty_repo_no_head",
            "El repositorio Git aun no tiene ningun commit (HEAD no existe).",
        ));
    }
    let sym = run_git(["-C", repo_root, "symbolic-ref", "--short", "HEAD"])?;
    if sym.success && !sym.stdout.trim().is_empty() {
        return Ok((sym.stdout.trim().to_owned(), false));
    }
    Ok((head_check.stdout.trim().to_owned(), true))
}

fn list_ahead_commits(repo_dir: &str, base_branch: &str, branch: &str) -> Result<Vec<SandboxCommitSummary>, SandboxError> {
    let range = format!("{base_branch}..{branch}");
    let out = run_git(["-C", repo_dir, "log", range.as_str(), "--format=%H%x09%s"])?;
    if !out.success {
        return Err(SandboxError::internal(
            "git_error",
            format!("Error consultando commits ({range}): {}", out.stderr.trim()),
        ));
    }
    Ok(parse_ahead_commits(&out.stdout))
}

/// Parses conflicted file paths from `git merge-tree --write-tree --name-only` or standard
/// `CONFLICT (...): Merge conflict in <path>` lines.
fn parse_merge_tree_conflicts(stdout: &str, stderr: &str) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    let mut lines = stdout.lines();
    // Line 1 of `git merge-tree --write-tree --name-only` is the resulting tree OID.
    let _tree_oid = lines.next();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if !trimmed.starts_with("CONFLICT") && !trimmed.starts_with("Auto-merging") {
            if !files.iter().any(|f| f == trimmed) {
                files.push(trimmed.to_owned());
            }
        }
    }
    if files.is_empty() {
        for text in [stdout, stderr] {
            for line in text.lines() {
                if let Some((_, rest)) = line.split_once("Merge conflict in ") {
                    let path = rest.trim();
                    if !path.is_empty() && !files.iter().any(|f| f == path) {
                        files.push(path.to_owned());
                    }
                }
            }
        }
    }
    files
}

/// Performs a 100% read-only conflict probe between `base_branch` and `branch` without modifying
/// the main repository's working tree, index, or HEAD.
fn detect_merge_conflicts_readonly(
    repo_root: &str,
    base_branch: &str,
    branch: &str,
) -> Result<(bool, Vec<String>), SandboxError> {
    // Modern Git (>= 2.38): `git merge-tree --write-tree --name-only <base> <branch>`
    let modern = run_git([
        "-C",
        repo_root,
        "merge-tree",
        "--write-tree",
        "--name-only",
        base_branch,
        branch,
    ])?;
    if modern.success {
        return Ok((true, Vec::new()));
    }
    if modern.status_code == 1 {
        let conflicts = parse_merge_tree_conflicts(&modern.stdout, &modern.stderr);
        return Ok((false, conflicts));
    }

    // Fallback for older Git (< 2.38): read-only 3-way `git merge-tree <base-commit> <base> <branch>`
    let mb = run_git(["-C", repo_root, "merge-base", base_branch, branch])?;
    if !mb.success {
        return Err(SandboxError::internal(
            "git_error",
            format!(
                "No se pudo calcular merge-base entre '{base_branch}' y '{branch}': {}",
                mb.stderr.trim()
            ),
        ));
    }
    let base_commit = mb.stdout.trim();
    let legacy = run_git(["-C", repo_root, "merge-tree", base_commit, base_branch, branch])?;
    let has_conflict = legacy.stdout.contains("<<<<<<<") || legacy.stdout.contains("changed in both");
    if !has_conflict {
        return Ok((true, Vec::new()));
    }
    let mut conflicts = Vec::new();
    let mut capture_next = false;
    for line in legacy.stdout.lines() {
        if line.trim() == "changed in both" {
            capture_next = true;
            continue;
        }
        if capture_next {
            if let Some(path) = line.split_whitespace().last() {
                if !conflicts.iter().any(|c| c == path) {
                    conflicts.push(path.to_owned());
                }
            }
            capture_next = false;
        }
    }
    Ok((false, conflicts))
}

// =============================================================================================
// Core Sandbox Operations (invoked via tokio::task::spawn_blocking from server.rs)
// =============================================================================================

pub fn create_sandbox(
    paths: &AppPaths,
    req: CreateSandboxRequest,
) -> Result<CreateSandboxResponse, SandboxError> {
    let repo_root = resolve_repo_toplevel(&req.repo_path)?;
    let (base_branch, _detached) = current_branch_or_head(&repo_root)?;
    let main_repo_dirty = check_dirty(&repo_root)?;
    let warning = if main_repo_dirty {
        Some(
            "El workspace principal tiene cambios sin commitear: el sandbox parte desde HEAD y no incluye esos cambios sin commitear."
                .to_owned(),
        )
    } else {
        None
    };

    let hash = project_hash(&repo_root);
    let id = generate_sandbox_id(req.name.as_deref());
    let branch = sandbox_branch_name(&id)?;
    let display_name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| id.clone());

    paths
        .ensure_dirs()
        .map_err(|e| SandboxError::internal("io_error", e))?;

    let project_dir = paths.sandboxes_dir.join(&hash);
    fs::create_dir_all(&project_dir).map_err(|e| {
        SandboxError::internal(
            "io_error",
            format!("No se pudo crear {}: {e}", project_dir.display()),
        )
    })?;

    let worktree_buf = project_dir.join(&id);
    let worktree_raw = worktree_buf.to_string_lossy().into_owned();
    let worktree_path = ensure_within_sandboxes_dir(&worktree_raw, &paths.sandboxes_dir)?;

    let _guard = index_lock().lock().expect("sandbox index lock");
    let mut index = load_index(paths)?;
    if index.sandboxes.iter().any(|s| s.id == id) {
        return Err(SandboxError::conflict(
            "sandbox_already_exists",
            format!("Ya existe un sandbox con id '{id}'."),
        ));
    }

    let add_args = build_worktree_add_args(&repo_root, &branch, &worktree_path);
    let add_out = run_git(&add_args)?;
    if !add_out.success {
        let stderr = add_out.stderr.trim();
        if stderr.contains("already exists") {
            return Err(SandboxError::conflict(
                "branch_conflict",
                format!("No se pudo crear la rama o worktree del sandbox: {stderr}"),
            ));
        }
        return Err(SandboxError::internal(
            "git_error",
            format!("git worktree add fallo: {stderr}"),
        ));
    }

    let entry = SandboxEntry {
        schema_version: SANDBOX_SCHEMA_VERSION,
        id,
        name: display_name,
        repo_root,
        project_hash: hash,
        worktree_path,
        branch,
        base_branch,
        created_at: Utc::now(),
    };

    index.sandboxes.push(entry.clone());
    if let Err(err) = save_index(paths, &index) {
        // Best-effort rollback of created worktree if index persistence fails.
        let _ = run_git(build_worktree_remove_args(&entry.repo_root, &entry.worktree_path, true));
        let _ = run_git(build_worktree_prune_args(&entry.repo_root));
        return Err(err);
    }

    let isolation_capabilities = PolicyGuard::new(&entry.worktree_path, PermissionMode::Review)
        .map(|guard| default_os_isolator(guard).check_capabilities())
        .unwrap_or_else(|_| LogicalPolicyIsolator::default().check_capabilities());
    Ok(CreateSandboxResponse {
        ok: true,
        sandbox: entry,
        main_repo_dirty,
        warning,
        isolation_capabilities,
    })
}

pub fn list_sandboxes(
    paths: &AppPaths,
    repo_path_filter: Option<&str>,
) -> Result<Vec<SandboxListItem>, SandboxError> {
    let filter_hash = match repo_path_filter.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let resolved = resolve_repo_toplevel(raw)
                .or_else(|_| {
                    normalize_path(raw).map_err(|e| {
                        SandboxError::bad_request(
                            "invalid_repo_path",
                            format!("repo_path invalido: {e}"),
                        )
                    })
                })?;
            Some(project_hash(&resolved))
        }
        None => None,
    };

    let entries = {
        let _guard = index_lock().lock().expect("sandbox index lock");
        load_index(paths)?.sandboxes
    };

    let mut items = Vec::new();
    for entry in entries {
        if let Some(ref want) = filter_hash {
            if &entry.project_hash != want {
                continue;
            }
        }
        let exists_on_disk = Path::new(&entry.worktree_path).is_dir();
        let dirty = if exists_on_disk {
            check_dirty(&entry.worktree_path).unwrap_or(false)
        } else {
            false
        };
        items.push(SandboxListItem {
            entry,
            exists_on_disk,
            dirty,
        });
    }
    Ok(items)
}

pub fn diff_sandbox(paths: &AppPaths, id: &str) -> Result<SandboxDiffResponse, SandboxError> {
    validate_sandbox_id(id)?;
    let entry = {
        let _guard = index_lock().lock().expect("sandbox index lock");
        load_index(paths)?
            .sandboxes
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(|| {
                SandboxError::not_found("not_found", format!("Sandbox '{id}' no encontrado."))
            })?
    };

    if !Path::new(&entry.worktree_path).is_dir() {
        return Err(SandboxError::not_found(
            "worktree_missing",
            format!("El worktree del sandbox '{id}' ya no existe en disco."),
        ));
    }

    let status_out = run_git(["-C", entry.worktree_path.as_str(), "status", "--porcelain=v1"])?;
    if !status_out.success {
        return Err(SandboxError::internal(
            "git_error",
            format!("git status fallo: {}", status_out.stderr.trim()),
        ));
    }
    let status = parse_porcelain_status(&status_out.stdout);
    let dirty = !status.is_empty();

    let ahead_commits = list_ahead_commits(&entry.worktree_path, &entry.base_branch, &entry.branch)?;

    // Diff against merge-base(base_branch, HEAD) so both sandbox commits and uncommitted edits
    // are visible without noise from unrelated commits on base_branch.
    let merge_base = run_git([
        "-C",
        entry.worktree_path.as_str(),
        "merge-base",
        entry.base_branch.as_str(),
        "HEAD",
    ])?;
    let diff_base = if merge_base.success && !merge_base.stdout.trim().is_empty() {
        merge_base.stdout.trim().to_owned()
    } else {
        "HEAD".to_owned()
    };

    let stat_out = run_git([
        "-C",
        entry.worktree_path.as_str(),
        "diff",
        "--stat",
        diff_base.as_str(),
    ])?;
    if !stat_out.success {
        return Err(SandboxError::internal(
            "git_error",
            format!("git diff --stat fallo: {}", stat_out.stderr.trim()),
        ));
    }

    let diff_out = run_git(["-C", entry.worktree_path.as_str(), "diff", diff_base.as_str()])?;
    if !diff_out.success {
        return Err(SandboxError::internal(
            "git_error",
            format!("git diff fallo: {}", diff_out.stderr.trim()),
        ));
    }

    let (diff, truncated) = truncate_utf8_bytes(&diff_out.stdout, MAX_DIFF_BYTES);
    let diff_bytes = diff.len();

    Ok(SandboxDiffResponse {
        ok: true,
        id: entry.id,
        branch: entry.branch,
        base_branch: entry.base_branch,
        dirty,
        status,
        stat: stat_out.stdout,
        ahead_commits,
        diff,
        diff_bytes,
        truncated,
    })
}

pub fn promote_sandbox(
    paths: &AppPaths,
    id: &str,
    req: PromoteSandboxRequest,
) -> Result<PromoteSandboxResponse, SandboxError> {
    validate_sandbox_id(id)?;
    let entry = {
        let _guard = index_lock().lock().expect("sandbox index lock");
        load_index(paths)?
            .sandboxes
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(|| {
                SandboxError::not_found("not_found", format!("Sandbox '{id}' no encontrado."))
            })?
    };

    if !Path::new(&entry.worktree_path).is_dir() {
        return Err(SandboxError::not_found(
            "worktree_missing",
            format!("El worktree del sandbox '{id}' no existe en disco."),
        ));
    }
    if !Path::new(&entry.repo_root).is_dir() {
        return Err(SandboxError::not_found(
            "repo_missing",
            format!("El repositorio principal '{}' no existe en disco.", entry.repo_root),
        ));
    }

    let mut warnings = Vec::new();
    let worktree_dirty = check_dirty(&entry.worktree_path)?;
    if worktree_dirty {
        warnings.push(
            "El worktree del sandbox tiene cambios sin commitear: solo se integraran commits; los cambios sin commitear no se promoveran."
                .to_owned(),
        );
    }

    let main_repo_dirty = check_dirty(&entry.repo_root)?;
    if main_repo_dirty {
        if !req.dry_run {
            return Err(SandboxError::conflict(
                "main_repo_dirty",
                "El repositorio principal tiene cambios sin commitear. Limpia o commitea el workspace principal antes de promover.",
            ));
        }
        warnings.push(
            "El repositorio principal tiene cambios sin commitear: la promocion real (dry_run=false) sera rechazada con HTTP 409 hasta que el repo principal este limpio."
                .to_owned(),
        );
    }

    let commits = list_ahead_commits(&entry.repo_root, &entry.base_branch, &entry.branch)?;

    if req.dry_run {
        let (can_merge_cleanly, conflicts) = if commits.is_empty() {
            warnings.push("No hay commits nuevos en el sandbox para integrar.".to_owned());
            (true, Vec::new())
        } else {
            detect_merge_conflicts_readonly(&entry.repo_root, &entry.base_branch, &entry.branch)?
        };
        if !can_merge_cleanly {
            warnings.push(
                "Se detectaron posibles conflictos de merge contra la rama base.".to_owned(),
            );
        }
        return Ok(PromoteSandboxResponse {
            ok: true,
            id: entry.id,
            dry_run: true,
            promoted: false,
            branch: entry.branch,
            base_branch: entry.base_branch,
            worktree_dirty,
            main_repo_dirty,
            commits,
            can_merge_cleanly,
            conflicts,
            warnings,
            merge_commit: None,
        });
    }

    if !req.confirm {
        return Err(SandboxError::bad_request(
            "confirmation_required",
            "Para promover cambios al repositorio principal debes enviar dry_run=false y confirm=true.",
        ));
    }

    let (active_branch, detached) = current_branch_or_head(&entry.repo_root)?;
    if detached || active_branch != entry.base_branch {
        return Err(SandboxError::conflict(
            "base_branch_mismatch",
            format!(
                "El repositorio principal esta en '{active_branch}', pero el sandbox espera la rama base '{}'. Cambia a '{}' antes de promover.",
                entry.base_branch, entry.base_branch
            ),
        ));
    }

    if commits.is_empty() {
        warnings.push("No hay commits nuevos en el sandbox para integrar.".to_owned());
        return Ok(PromoteSandboxResponse {
            ok: true,
            id: entry.id,
            dry_run: false,
            promoted: false,
            branch: entry.branch,
            base_branch: entry.base_branch,
            worktree_dirty,
            main_repo_dirty: false,
            commits,
            can_merge_cleanly: true,
            conflicts: Vec::new(),
            warnings,
            merge_commit: None,
        });
    }

    let merge_out = run_git([
        "-C",
        entry.repo_root.as_str(),
        "merge",
        "--no-edit",
        entry.branch.as_str(),
    ])?;
    if !merge_out.success {
        let mut conflicts = Vec::new();
        if let Ok(unmerged) = run_git([
            "-C",
            entry.repo_root.as_str(),
            "diff",
            "--name-only",
            "--diff-filter=U",
        ]) {
            for line in unmerged.stdout.lines() {
                let p = line.trim();
                if !p.is_empty() && !conflicts.iter().any(|c| c == p) {
                    conflicts.push(p.to_owned());
                }
            }
        }
        if conflicts.is_empty() {
            conflicts = parse_merge_tree_conflicts(&merge_out.stdout, &merge_out.stderr);
        }
        // Always abort immediately so the main repository is never left half-merged.
        let _ = run_git(["-C", entry.repo_root.as_str(), "merge", "--abort"]);
        let looks_like_conflict = !conflicts.is_empty()
            || merge_out.stdout.contains("CONFLICT")
            || merge_out.stderr.contains("CONFLICT");
        if looks_like_conflict {
            return Err(SandboxError::conflict_with_files(
                "merge_conflict",
                format!(
                    "Conflicto al fusionar '{}' en '{}'; se ejecuto 'git merge --abort' automaticamente para proteger el repo principal.",
                    entry.branch, entry.base_branch
                ),
                conflicts,
            ));
        }
        return Err(SandboxError::internal(
            "git_error",
            format!(
                "git merge fallo (se ejecuto --abort): {}",
                merge_out.stderr.trim()
            ),
        ));
    }

    let merge_commit = run_git(["-C", entry.repo_root.as_str(), "rev-parse", "HEAD"])
        .ok()
        .filter(|o| o.success)
        .map(|o| o.stdout.trim().to_owned())
        .filter(|s| !s.is_empty());

    Ok(PromoteSandboxResponse {
        ok: true,
        id: entry.id,
        dry_run: false,
        promoted: true,
        branch: entry.branch,
        base_branch: entry.base_branch,
        worktree_dirty,
        main_repo_dirty: false,
        commits,
        can_merge_cleanly: true,
        conflicts: Vec::new(),
        warnings,
        merge_commit,
    })
}

pub fn discard_sandbox(
    paths: &AppPaths,
    id: &str,
    force: bool,
    delete_branch: bool,
) -> Result<DiscardSandboxResponse, SandboxError> {
    validate_sandbox_id(id)?;
    let _guard = index_lock().lock().expect("sandbox index lock");
    let mut index = load_index(paths)?;
    let pos = index
        .sandboxes
        .iter()
        .position(|s| s.id == id)
        .ok_or_else(|| {
            SandboxError::not_found("not_found", format!("Sandbox '{id}' no encontrado."))
        })?;
    let entry = index.sandboxes[pos].clone();

    // Mandatory confinement check BEFORE touching disk or invoking `git worktree remove`.
    let norm_worktree = ensure_within_sandboxes_dir(&entry.worktree_path, &paths.sandboxes_dir)?;

    let mut warnings = Vec::new();
    let repo_exists = Path::new(&entry.repo_root).is_dir();
    let worktree_exists = Path::new(&norm_worktree).exists();

    if worktree_exists {
        if !force && check_dirty(&norm_worktree).unwrap_or(false) {
            return Err(SandboxError::conflict(
                "worktree_dirty",
                format!(
                    "El worktree del sandbox '{id}' tiene cambios locales sin commitear. Usa force=true para descartarlo."
                ),
            ));
        }

        if repo_exists {
            let rm_args = build_worktree_remove_args(&entry.repo_root, &norm_worktree, force);
            let rm_out = run_git(&rm_args)?;
            if !rm_out.success {
                let err_lower = rm_out.stderr.to_ascii_lowercase();
                if !force
                    && (err_lower.contains("modified")
                        || err_lower.contains("untracked")
                        || err_lower.contains("--force"))
                {
                    return Err(SandboxError::conflict(
                        "worktree_dirty",
                        format!(
                            "El worktree del sandbox '{id}' tiene cambios locales sin commitear. Usa force=true para descartarlo."
                        ),
                    ));
                }
                if force && Path::new(&norm_worktree).exists() {
                    fs::remove_dir_all(&norm_worktree).map_err(|e| {
                        SandboxError::internal(
                            "io_error",
                            format!("No se pudo eliminar el directorio del worktree '{norm_worktree}': {e}"),
                        )
                    })?;
                    warnings.push(format!(
                        "git worktree remove fallo ({}); el directorio verificado dentro de sandboxes_dir fue limpiado con force=true.",
                        rm_out.stderr.trim()
                    ));
                } else if Path::new(&norm_worktree).exists() {
                    return Err(SandboxError::internal(
                        "git_error",
                        format!("git worktree remove fallo: {}", rm_out.stderr.trim()),
                    ));
                }
            }
        } else if force {
            fs::remove_dir_all(&norm_worktree).map_err(|e| {
                SandboxError::internal(
                    "io_error",
                    format!("No se pudo eliminar '{norm_worktree}': {e}"),
                )
            })?;
            warnings.push(
                "El repositorio principal ya no existe; se limpio el directorio del worktree dentro de sandboxes_dir."
                    .to_owned(),
            );
        } else {
            return Err(SandboxError::conflict(
                "repo_missing",
                "El repositorio principal ya no existe en disco. Usa force=true para limpiar este sandbox.",
            ));
        }
    } else {
        warnings.push("El directorio del worktree ya no existia en disco; se limpio el registro.".to_owned());
    }

    if repo_exists {
        let prune_out = run_git(build_worktree_prune_args(&entry.repo_root))?;
        if !prune_out.success {
            warnings.push(format!(
                "git worktree prune devolvio aviso: {}",
                prune_out.stderr.trim()
            ));
        }
    }

    // Best-effort cleanup of empty `<sandboxes_dir>/<project_hash>` folder.
    let project_dir = paths.sandboxes_dir.join(&entry.project_hash);
    if project_dir.is_dir() {
        let _ = fs::remove_dir(&project_dir);
    }

    let mut branch_deleted = false;
    if delete_branch {
        if !entry.branch.starts_with(SANDBOX_BRANCH_PREFIX) {
            warnings.push(format!(
                "Se omitio borrar la rama '{}' porque no tiene prefijo '{}'.",
                entry.branch, SANDBOX_BRANCH_PREFIX
            ));
        } else if !repo_exists {
            warnings.push(
                "No se pudo borrar la rama del sandbox porque el repositorio principal no existe."
                    .to_owned(),
            );
        } else {
            let del_args = build_branch_delete_args(&entry.repo_root, &entry.branch, force);
            let del_out = run_git(&del_args)?;
            if del_out.success {
                branch_deleted = true;
            } else {
                warnings.push(format!(
                    "No se pudo eliminar la rama '{}': {}",
                    entry.branch,
                    del_out.stderr.trim()
                ));
            }
        }
    }

    index.sandboxes.remove(pos);
    save_index(paths, &index)?;

    Ok(DiscardSandboxResponse {
        ok: true,
        id: entry.id,
        removed: true,
        branch_deleted,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_app_paths(tag: &str) -> AppPaths {
        let dir = std::env::temp_dir().join(format!(
            "arccode-sandbox-test-{tag}-{}",
            Uuid::new_v4().simple()
        ));
        AppPaths::from_arcapp_home(dir)
    }

    fn git_available() -> bool {
        run_git(["--version"]).is_ok_and(|o| o.success)
    }

    #[test]
    fn sandbox_id_validation_rejects_traversal_reserved_and_invalid_chars() {
        assert!(validate_sandbox_id("feat-auth-1a2b3c4d").is_ok());
        assert!(validate_sandbox_id(&"a".repeat(MAX_SANDBOX_ID_LEN)).is_ok());

        let generated = generate_sandbox_id(Some("Mi Sandbox / Feature #1!"));
        assert!(validate_sandbox_id(&generated).is_ok(), "generated={generated}");
        assert!(sandbox_branch_name(&generated).unwrap().starts_with(SANDBOX_BRANCH_PREFIX));

        let too_long = "a".repeat(MAX_SANDBOX_ID_LEN + 1);
        for bad in [
            "",
            "../escape",
            "..\\escape",
            "a/b",
            "a\\b",
            "-leading",
            "trailing-",
            "UpperCase",
            "has space",
            "has_underscore",
            "index",
            "con",
            "nul",
            too_long.as_str(),
        ] {
            assert!(
                validate_sandbox_id(bad).is_err(),
                "expected invalid sandbox id: {bad:?}"
            );
        }
    }

    #[test]
    fn git_argument_builders_use_discrete_args_without_shell() {
        let add = build_worktree_add_args("d:/repo", "arccode/sandbox-abc12345", "d:/sandboxes/h/abc12345");
        assert_eq!(
            add,
            vec![
                "-C",
                "d:/repo",
                "worktree",
                "add",
                "-b",
                "arccode/sandbox-abc12345",
                "d:/sandboxes/h/abc12345",
                "HEAD",
            ]
        );
        for arg in &add {
            assert!(!arg.contains("cmd /c") && !arg.contains("powershell"));
        }

        let rm_safe = build_worktree_remove_args("d:/repo", "d:/sandboxes/h/abc12345", false);
        assert_eq!(
            rm_safe,
            vec!["-C", "d:/repo", "worktree", "remove", "d:/sandboxes/h/abc12345"]
        );

        let rm_force = build_worktree_remove_args("d:/repo", "d:/sandboxes/h/abc12345", true);
        assert_eq!(
            rm_force,
            vec![
                "-C",
                "d:/repo",
                "worktree",
                "remove",
                "--force",
                "d:/sandboxes/h/abc12345",
            ]
        );

        assert_eq!(
            build_branch_delete_args("d:/repo", "arccode/sandbox-abc12345", false),
            vec!["-C", "d:/repo", "branch", "-d", "arccode/sandbox-abc12345"]
        );
        assert_eq!(
            build_branch_delete_args("d:/repo", "arccode/sandbox-abc12345", true),
            vec!["-C", "d:/repo", "branch", "-D", "arccode/sandbox-abc12345"]
        );
    }

    #[test]
    fn discard_rejects_index_entry_pointing_outside_sandboxes_dir() {
        let paths = temp_app_paths("confinement");
        paths.ensure_dirs().unwrap();

        let outside_dir = std::env::temp_dir().join(format!(
            "arccode-outside-target-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&outside_dir).unwrap();
        let sentinel = outside_dir.join("keep-me.txt");
        fs::write(&sentinel, "do not delete").unwrap();

        let bad_entry = SandboxEntry {
            schema_version: SANDBOX_SCHEMA_VERSION,
            id: "tampered-entry".to_owned(),
            name: "Tampered".to_owned(),
            repo_root: normalize_path(&outside_dir.to_string_lossy()).unwrap(),
            project_hash: "0123456789abcdef".to_owned(),
            worktree_path: normalize_path(&outside_dir.to_string_lossy()).unwrap(),
            branch: "arccode/sandbox-tampered-entry".to_owned(),
            base_branch: "main".to_owned(),
            created_at: Utc::now(),
        };
        save_index(
            &paths,
            &SandboxIndex {
                schema_version: SANDBOX_SCHEMA_VERSION,
                sandboxes: vec![bad_entry],
            },
        )
        .unwrap();

        let err = discard_sandbox(&paths, "tampered-entry", true, false).unwrap_err();
        assert_eq!(err.status, 400);
        assert_eq!(err.code, "sandbox_outside_root");
        assert!(
            sentinel.exists(),
            "discard must NEVER delete anything outside sandboxes_dir"
        );

        let _ = fs::remove_dir_all(&outside_dir);
        let _ = fs::remove_dir_all(&paths.arcapp_home);
    }

    #[test]
    fn sandbox_index_persists_and_replaces_atomically_in_temp_dir() {
        let paths = temp_app_paths("index-atomic");
        paths.ensure_dirs().unwrap();

        assert!(load_index(&paths).unwrap().sandboxes.is_empty());

        let first = SandboxEntry {
            schema_version: SANDBOX_SCHEMA_VERSION,
            id: "sb-one".to_owned(),
            name: "Sandbox One".to_owned(),
            repo_root: "d:/repo/one".to_owned(),
            project_hash: project_hash("D:\\Repo\\One"),
            worktree_path: "d:/sandboxes/h1/sb-one".to_owned(),
            branch: "arccode/sandbox-sb-one".to_owned(),
            base_branch: "main".to_owned(),
            created_at: Utc::now(),
        };
        save_index(
            &paths,
            &SandboxIndex {
                schema_version: SANDBOX_SCHEMA_VERSION,
                sandboxes: vec![first.clone()],
            },
        )
        .unwrap();

        let loaded1 = load_index(&paths).unwrap();
        assert_eq!(loaded1.sandboxes, vec![first.clone()]);

        // Atomic replacement when index.json already exists.
        let second = SandboxEntry {
            id: "sb-two".to_owned(),
            name: "Sandbox Two".to_owned(),
            branch: "arccode/sandbox-sb-two".to_owned(),
            worktree_path: "d:/sandboxes/h1/sb-two".to_owned(),
            ..first.clone()
        };
        save_index(
            &paths,
            &SandboxIndex {
                schema_version: SANDBOX_SCHEMA_VERSION,
                sandboxes: vec![first, second.clone()],
            },
        )
        .unwrap();

        let loaded2 = load_index(&paths).unwrap();
        assert_eq!(loaded2.sandboxes.len(), 2);
        assert_eq!(loaded2.sandboxes[1].id, second.id);

        // No stray `.tmp.*` files left behind in sandboxes_dir.
        let leftovers: Vec<_> = fs::read_dir(&paths.sandboxes_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "stray temp files: {leftovers:?}");

        let _ = fs::remove_dir_all(&paths.arcapp_home);
    }

    #[test]
    fn truncate_utf8_bytes_caps_at_64kib_without_splitting_multibyte_chars() {
        let short = "hola mundo 🚀";
        let (out_short, trunc_short) = truncate_utf8_bytes(short, MAX_DIFF_BYTES);
        assert_eq!(out_short, short);
        assert!(!trunc_short);

        // Build a string whose 4-byte emoji straddles the exact 65536-byte boundary:
        // 65534 ASCII bytes + 4-byte '🚀' (bytes 65534..65538) + trailing text.
        let mut straddle = "a".repeat(MAX_DIFF_BYTES - 2);
        straddle.push('🚀');
        straddle.push_str("—áñ_tail");
        assert!(straddle.len() > MAX_DIFF_BYTES);

        let (clipped, truncated) = truncate_utf8_bytes(&straddle, MAX_DIFF_BYTES);
        assert!(truncated);
        assert!(clipped.len() <= MAX_DIFF_BYTES);
        assert_eq!(clipped.len(), MAX_DIFF_BYTES - 2);
        assert!(std::str::from_utf8(clipped.as_bytes()).is_ok());

        // 3-byte char ('€') straddling boundary (65535 + 3 bytes).
        let mut straddle3 = "b".repeat(MAX_DIFF_BYTES - 1);
        straddle3.push('€');
        let (clipped3, truncated3) = truncate_utf8_bytes(&straddle3, MAX_DIFF_BYTES);
        assert!(truncated3);
        assert_eq!(clipped3.len(), MAX_DIFF_BYTES - 1);
    }

    #[test]
    fn sandbox_lifecycle_integration_with_temp_git_repo() {
        if !git_available() {
            return;
        }

        let paths = temp_app_paths("lifecycle");
        paths.ensure_dirs().unwrap();
        let repo_dir = std::env::temp_dir().join(format!(
            "arccode-sandbox-git-repo-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&repo_dir).unwrap();
        let repo_str = repo_dir.to_string_lossy().into_owned();

        // Initialize temporary Git repository with initial commit (without global git config).
        assert!(run_git(["-C", repo_str.as_str(), "init"]).unwrap().success);
        fs::write(repo_dir.join("README.md"), "linea 1\n").unwrap();
        assert!(
            run_git(["-C", repo_str.as_str(), "add", "README.md"])
                .unwrap()
                .success
        );
        assert!(
            run_git([
                "-C",
                repo_str.as_str(),
                "-c",
                "user.name=ArcCodeTest",
                "-c",
                "user.email=test@arccode.local",
                "commit",
                "-m",
                "initial commit",
            ])
            .unwrap()
            .success
        );

        // Make main repo dirty first to verify detection & warning on create.
        fs::write(repo_dir.join("scratch.txt"), "uncommitted change\n").unwrap();
        let created = create_sandbox(
            &paths,
            CreateSandboxRequest {
                repo_path: repo_str.clone(),
                name: Some("Smoke Test".to_owned()),
            },
        )
        .expect("create sandbox on dirty repo should succeed with warning");
        assert!(created.ok);
        assert!(created.main_repo_dirty);
        assert!(created.warning.is_some());
        assert!(created.isolation_capabilities.path_policy);
        assert!(Path::new(&created.sandbox.worktree_path).is_dir());
        assert!(created.sandbox.branch.starts_with(SANDBOX_BRANCH_PREFIX));

        let sid = created.sandbox.id.clone();

        // List filtered by repo_path finds the sandbox.
        let listed = list_sandboxes(&paths, Some(&repo_str)).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].entry.id, sid);
        assert!(listed[0].exists_on_disk);
        assert!(!listed[0].dirty);

        // Add a committed change + an untracked file inside the sandbox worktree.
        let wt = PathBuf::from(&created.sandbox.worktree_path);
        fs::write(wt.join("README.md"), "linea 1\nlinea 2 desde sandbox\n").unwrap();
        assert!(
            run_git([
                "-C",
                created.sandbox.worktree_path.as_str(),
                "add",
                "README.md"
            ])
            .unwrap()
            .success
        );
        assert!(
            run_git([
                "-C",
                created.sandbox.worktree_path.as_str(),
                "-c",
                "user.name=ArcCodeTest",
                "-c",
                "user.email=test@arccode.local",
                "commit",
                "-m",
                "feat: update readme in sandbox",
            ])
            .unwrap()
            .success
        );
        fs::write(wt.join("untracked-note.txt"), "borrador sin commitear\n").unwrap();

        // Diff must report untracked status, stat, ahead commit, and diff body.
        let diff = diff_sandbox(&paths, &sid).unwrap();
        assert!(diff.ok);
        assert!(diff.dirty);
        assert!(diff.status.iter().any(|s| s.untracked && s.path == "untracked-note.txt"));
        assert!(diff.stat.contains("README.md"));
        assert_eq!(diff.ahead_commits.len(), 1);
        assert!(diff.ahead_commits[0].subject.contains("update readme"));
        assert!(diff.diff.contains("linea 2 desde sandbox"));
        assert!(!diff.truncated);

        // Promote dry_run reports worktree_dirty + main_repo_dirty without touching main repo.
        let dry = promote_sandbox(&paths, &sid, PromoteSandboxRequest::default()).unwrap();
        assert!(dry.dry_run);
        assert!(!dry.promoted);
        assert!(dry.worktree_dirty);
        assert!(dry.main_repo_dirty);
        assert!(dry.can_merge_cleanly);
        assert_eq!(dry.commits.len(), 1);
        assert!(dry.warnings.len() >= 2);

        // Real promote while main repo is dirty MUST abort with HTTP 409.
        let err_dirty = promote_sandbox(
            &paths,
            &sid,
            PromoteSandboxRequest {
                dry_run: false,
                confirm: true,
            },
        )
        .unwrap_err();
        assert_eq!(err_dirty.status, 409);
        assert_eq!(err_dirty.code, "main_repo_dirty");

        // Discard without force must reject dirty worktree with HTTP 409.
        let err_discard = discard_sandbox(&paths, &sid, false, true).unwrap_err();
        assert_eq!(err_discard.status, 409);
        assert_eq!(err_discard.code, "worktree_dirty");

        // Clean main repo, then promote really (confirm=true) and verify README updated.
        fs::remove_file(repo_dir.join("scratch.txt")).unwrap();
        let promoted = promote_sandbox(
            &paths,
            &sid,
            PromoteSandboxRequest {
                dry_run: false,
                confirm: true,
            },
        )
        .expect("promote should succeed when main repo is clean");
        assert!(promoted.promoted);
        assert!(!promoted.dry_run);
        assert!(promoted.merge_commit.is_some());
        let main_readme = fs::read_to_string(repo_dir.join("README.md")).unwrap();
        assert!(main_readme.contains("linea 2 desde sandbox"));
        assert!(!repo_dir.join("untracked-note.txt").exists());

        // Discard with force=true & delete_branch=true cleans worktree, branch, and index.
        let discarded = discard_sandbox(&paths, &sid, true, true).unwrap();
        assert!(discarded.removed);
        assert!(discarded.branch_deleted);
        assert!(!wt.exists());
        assert!(list_sandboxes(&paths, Some(&repo_str)).unwrap().is_empty());

        let _ = fs::remove_dir_all(&repo_dir);
        let _ = fs::remove_dir_all(&paths.arcapp_home);
    }
}
