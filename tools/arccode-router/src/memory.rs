//! Stage 7A: Persistent per-project memory engine (`<arcapp_home>\memory\<project_hash>\entries.json`)
//! with Windows-parity project hashing, strict secret blocking, atomic persistence, search/ranking,
//! and deterministic UTF-8-safe Markdown context packaging for ArcCode.

use crate::policy::{is_within, normalize_path, project_hash};
use crate::redact::SecretRedactor;
use crate::state::{AppPaths, write_atomic};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;

pub const MEMORY_SCHEMA_VERSION: u32 = 1;
pub const MAX_MEMORY_ID_LEN: usize = 64;
pub const MAX_MEMORY_TITLE_CHARS: usize = 160;
pub const MAX_MEMORY_CONTENT_BYTES: usize = 8_192;
pub const MAX_MEMORY_TAGS: usize = 16;
pub const MAX_MEMORY_TAG_LEN: usize = 48;
pub const MAX_MEMORY_SOURCE_LEN: usize = 32;
pub const DEFAULT_CONTEXT_MAX_BYTES: usize = 8_192;
pub const MIN_CONTEXT_MAX_BYTES: usize = 512;
pub const MAX_CONTEXT_MAX_BYTES: usize = 32_768;

const RESERVED_MEMORY_IDS: &[&str] = &[
    "projects", "context", "entries", "index", "con", "prn", "aux", "nul", "com1", "com2", "com3",
    "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6",
    "lpt7", "lpt8", "lpt9",
];

fn memory_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn default_schema_version() -> u32 {
    MEMORY_SCHEMA_VERSION
}

fn default_source() -> String {
    "manual".to_owned()
}

/// Structured error returned by memory operations so HTTP handlers map status codes and codes cleanly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl MemoryError {
    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: 400,
            code,
            message: message.into(),
        }
    }

    pub fn not_found(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: 404,
            code,
            message: message.into(),
        }
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: 409,
            code,
            message: message.into(),
        }
    }

    pub fn internal(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: 500,
            code,
            message: message.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Decision,
    Fact,
    Convention,
    Bugfix,
    Note,
    SessionSummary,
}

impl MemoryKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Decision => "decision",
            Self::Fact => "fact",
            Self::Convention => "convention",
            Self::Bugfix => "bugfix",
            Self::Note => "note",
            Self::SessionSummary => "session_summary",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, MemoryError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "decision" => Ok(Self::Decision),
            "fact" => Ok(Self::Fact),
            "convention" => Ok(Self::Convention),
            "bugfix" => Ok(Self::Bugfix),
            "note" => Ok(Self::Note),
            "session_summary" => Ok(Self::SessionSummary),
            other => Err(MemoryError::bad_request(
                "invalid_kind",
                format!(
                    "Tipo de memoria invalido '{other}'. Usa: decision, fact, convention, bugfix, note o session_summary."
                ),
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEntry {
    pub id: String,
    pub kind: MemoryKind,
    pub title: String,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default = "default_source")]
    pub source: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryStore {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub project_hash: String,
    pub repo_root: String,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub entries: Vec<MemoryEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryProjectSummary {
    pub project_hash: String,
    pub repo_root: String,
    pub entry_count: usize,
    pub pinned_count: usize,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Default)]
pub struct ListMemoryFilter {
    pub repo_path: Option<String>,
    pub project_hash: Option<String>,
    pub kind: Option<String>,
    pub tag: Option<String>,
    pub q: Option<String>,
    pub pinned: Option<bool>,
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ListMemoryResponse {
    pub ok: bool,
    pub project_hash: String,
    pub repo_root: String,
    pub entries: Vec<MemoryEntry>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CreateMemoryRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub repo_path: String,
    pub kind: MemoryKind,
    pub title: String,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateMemoryResponse {
    pub ok: bool,
    pub project_hash: String,
    pub entry: MemoryEntry,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct UpdateMemoryRequest {
    #[serde(default)]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub project_hash: Option<String>,
    #[serde(default)]
    pub kind: Option<MemoryKind>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UpdateMemoryResponse {
    pub ok: bool,
    pub project_hash: String,
    pub entry: MemoryEntry,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeleteMemoryResponse {
    pub ok: bool,
    pub deleted: bool,
    pub id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct MemoryContextRequest {
    #[serde(default)]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub project_hash: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub kinds: Vec<MemoryKind>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryContextResponse {
    pub ok: bool,
    pub project_hash: String,
    pub included_ids: Vec<String>,
    pub total_entries: usize,
    pub bytes: usize,
    pub truncated: bool,
    pub markdown: String,
}

// =============================================================================================
// Validation, Normalization, Path Confinement, and Secret Blocking
// =============================================================================================

/// Validates a memory entry identifier strictly as `[a-z0-9-]` (1..=64 chars, no `..` or
/// separators, no leading/trailing hyphens, and not a reserved route or Windows device name).
pub fn validate_memory_id(id: &str) -> Result<(), MemoryError> {
    if id.is_empty() || id.len() > MAX_MEMORY_ID_LEN {
        return Err(MemoryError::bad_request(
            "invalid_memory_id",
            format!("El id de memoria debe tener entre 1 y {MAX_MEMORY_ID_LEN} caracteres."),
        ));
    }
    if id.contains("..") || id.contains('/') || id.contains('\\') {
        return Err(MemoryError::bad_request(
            "invalid_memory_id",
            "El id de memoria no puede contener '..' ni separadores de ruta.",
        ));
    }
    if id.starts_with('-') || id.ends_with('-') {
        return Err(MemoryError::bad_request(
            "invalid_memory_id",
            "El id de memoria no puede empezar ni terminar con '-'.",
        ));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(MemoryError::bad_request(
            "invalid_memory_id",
            "El id de memoria solo puede contener [a-z0-9-].",
        ));
    }
    if RESERVED_MEMORY_IDS.contains(&id) {
        return Err(MemoryError::bad_request(
            "invalid_memory_id",
            format!("El id de memoria '{id}' esta reservado."),
        ));
    }
    Ok(())
}

/// Generates a unique valid memory slug (`[a-z0-9-]`, 1..=64 chars, no outer hyphens) from `title`.
/// Falls back to `mem-<suffix>` if `title` has no valid ASCII alphanumeric characters.
pub fn generate_memory_id(title: &str) -> String {
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let mut prefix = String::new();
    let mut last_dash = false;
    for ch in title.trim().to_ascii_lowercase().chars() {
        if prefix.len() >= 40 {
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
    let clean = prefix.trim_matches('-');
    if clean.is_empty() {
        format!("mem-{suffix}")
    } else {
        format!("{clean}-{suffix}")
    }
}

pub fn validate_project_hash(raw: &str) -> Result<String, MemoryError> {
    let trimmed = raw.trim();
    if trimmed.len() != 16
        || !trimmed
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(MemoryError::bad_request(
            "invalid_project_hash",
            "project_hash debe ser una cadena hexadecimal en minusculas de exactamente 16 caracteres.",
        ));
    }
    Ok(trimmed.to_owned())
}

fn resolve_project_identity(
    repo_path: Option<&str>,
    raw_hash: Option<&str>,
    require_repo_path: bool,
) -> Result<(String, Option<String>), MemoryError> {
    let clean_repo = repo_path.map(str::trim).filter(|s| !s.is_empty());
    let clean_hash = raw_hash.map(str::trim).filter(|s| !s.is_empty());

    if let Some(rp) = clean_repo {
        let norm_repo = normalize_path(rp).map_err(|e| {
            MemoryError::bad_request("invalid_repo_path", format!("repo_path invalido: {e}"))
        })?;
        let computed = project_hash(&norm_repo);
        if let Some(h) = clean_hash {
            let valid_h = validate_project_hash(h)?;
            if valid_h != computed {
                return Err(MemoryError::bad_request(
                    "project_hash_mismatch",
                    "project_hash no coincide con el repo_path proporcionado.",
                ));
            }
        }
        return Ok((computed, Some(norm_repo)));
    }

    if !require_repo_path {
        if let Some(h) = clean_hash {
            let valid_h = validate_project_hash(h)?;
            return Ok((valid_h, None));
        }
    }

    if require_repo_path {
        Err(MemoryError::bad_request(
            "invalid_repo_path",
            "Debes especificar 'repo_path'.",
        ))
    } else {
        Err(MemoryError::bad_request(
            "missing_project_ref",
            "Debes especificar 'repo_path' o 'project_hash'.",
        ))
    }
}

fn normalize_title(raw: &str) -> Result<String, MemoryError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(MemoryError::bad_request(
            "invalid_title",
            "El titulo ('title') no puede estar vacio.",
        ));
    }
    if trimmed.chars().count() > MAX_MEMORY_TITLE_CHARS {
        return Err(MemoryError::bad_request(
            "invalid_title",
            format!("El titulo supera el maximo de {MAX_MEMORY_TITLE_CHARS} caracteres."),
        ));
    }
    Ok(trimmed.to_owned())
}

fn normalize_content(raw: &str) -> Result<String, MemoryError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(MemoryError::bad_request(
            "invalid_content",
            "El contenido ('content') no puede estar vacio.",
        ));
    }
    if trimmed.len() > MAX_MEMORY_CONTENT_BYTES {
        return Err(MemoryError::bad_request(
            "invalid_content",
            format!(
                "El contenido supera el maximo permitido de {MAX_MEMORY_CONTENT_BYTES} bytes UTF-8."
            ),
        ));
    }
    Ok(trimmed.to_owned())
}

fn normalize_tag_slug(raw: &str) -> Option<String> {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if slug.len() >= MAX_MEMORY_TAG_LEN {
            break;
        }
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            slug.push(ch);
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn normalize_tags(raw_tags: &[String]) -> Result<Vec<String>, MemoryError> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for raw in raw_tags {
        if let Some(slug) = normalize_tag_slug(raw) {
            if seen.insert(slug.clone()) {
                out.push(slug);
            }
        }
    }
    if out.len() > MAX_MEMORY_TAGS {
        return Err(MemoryError::bad_request(
            "invalid_tags",
            format!("Se permiten como maximo {MAX_MEMORY_TAGS} tags por entrada."),
        ));
    }
    Ok(out)
}

fn normalize_source(raw: Option<&str>) -> Result<String, MemoryError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default_source());
    };
    let lower = s.to_ascii_lowercase();
    if lower.len() > MAX_MEMORY_SOURCE_LEN
        || !lower
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return Err(MemoryError::bad_request(
            "invalid_source",
            format!(
                "source invalido: usa hasta {MAX_MEMORY_SOURCE_LEN} caracteres [a-z0-9_-] (ej. manual, arcapp, arccode, grill_me)."
            ),
        ));
    }
    Ok(lower)
}

fn reject_entry_secrets(
    title: &str,
    content: &str,
    raw_tags: &[String],
    redactor: &SecretRedactor,
) -> Result<(), MemoryError> {
    if redactor.contains_secret(title) {
        return Err(MemoryError::bad_request(
            "secret_detected",
            "Se detecto un posible secreto o clave API en 'title'. Elimina cualquier credencial antes de guardar.",
        ));
    }
    if redactor.contains_secret(content) {
        return Err(MemoryError::bad_request(
            "secret_detected",
            "Se detecto un posible secreto o clave API en 'content'. Elimina cualquier credencial antes de guardar.",
        ));
    }
    for tag in raw_tags {
        if redactor.contains_secret(tag) {
            return Err(MemoryError::bad_request(
                "secret_detected",
                "Se detecto un posible secreto o clave API en 'tags'. Elimina cualquier credencial antes de guardar.",
            ));
        }
    }
    Ok(())
}

/// Resolves `<memory_dir>/<project_hash>/entries.json` after validating `project_hash` and
/// confirming strict containment within `paths.memory_dir` via `policy::is_within`.
pub fn memory_store_file_path(paths: &AppPaths, hash: &str) -> Result<PathBuf, MemoryError> {
    let valid_hash = validate_project_hash(hash)?;
    let root_raw = paths.memory_dir.to_string_lossy();
    let norm_root = normalize_path(&root_raw).map_err(|e| {
        MemoryError::internal(
            "invalid_memory_dir",
            format!("Directorio base de memoria invalido: {e}"),
        )
    })?;

    let candidate = paths.memory_dir.join(&valid_hash).join("entries.json");
    let cand_raw = candidate.to_string_lossy();
    let norm_cand = normalize_path(&cand_raw).map_err(|e| {
        MemoryError::bad_request("memory_outside_root", format!("Ruta de memoria invalida: {e}"))
    })?;

    if !is_within(&norm_cand, &norm_root) || norm_cand.eq_ignore_ascii_case(&norm_root) {
        return Err(MemoryError::bad_request(
            "memory_outside_root",
            format!("Ruta de memoria '{norm_cand}' fuera de '{norm_root}'."),
        ));
    }
    Ok(candidate)
}

fn load_store_unlocked(paths: &AppPaths, hash: &str) -> Result<Option<MemoryStore>, MemoryError> {
    let file = memory_store_file_path(paths, hash)?;
    if !file.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(&file).map_err(|e| {
        MemoryError::internal("io_error", format!("Error leyendo {}: {e}", file.display()))
    })?;
    if text.trim().is_empty() {
        return Ok(None);
    }
    let store: MemoryStore = serde_json::from_str(&text).map_err(|e| {
        MemoryError::internal(
            "io_error",
            format!("JSON invalido en {}: {e}", file.display()),
        )
    })?;
    Ok(Some(store))
}

fn save_store_unlocked(paths: &AppPaths, store: &MemoryStore) -> Result<(), MemoryError> {
    paths
        .ensure_dirs()
        .map_err(|e| MemoryError::internal("io_error", e))?;
    let file = memory_store_file_path(paths, &store.project_hash)?;
    let body = serde_json::to_string_pretty(store).map_err(|e| {
        MemoryError::internal("io_error", format!("Error serializando memoria: {e}"))
    })?;
    write_atomic(&file, body.as_bytes()).map_err(|e| MemoryError::internal("io_error", e))
}

fn tokenize_query(raw: Option<&str>) -> Vec<String> {
    let mut terms = Vec::new();
    let Some(q) = raw else {
        return terms;
    };
    for piece in q.split_whitespace() {
        let lower = piece.trim().to_ascii_lowercase();
        if !lower.is_empty() && !terms.iter().any(|t| t == &lower) {
            terms.push(lower);
        }
    }
    terms
}

fn score_entry(entry: &MemoryEntry, terms: &[String]) -> u32 {
    if terms.is_empty() {
        return 0;
    }
    let title_lower = entry.title.to_ascii_lowercase();
    let content_lower = entry.content.to_ascii_lowercase();
    let mut score = 0u32;
    let mut matched_terms = 0usize;

    for term in terms {
        let mut hit = false;
        if title_lower.contains(term.as_str()) {
            score = score.saturating_add(10);
            hit = true;
        }
        if entry.tags.iter().any(|tag| tag.contains(term.as_str())) {
            score = score.saturating_add(6);
            hit = true;
        }
        if content_lower.contains(term.as_str()) {
            score = score.saturating_add(3);
            hit = true;
        }
        if hit {
            matched_terms += 1;
        }
    }

    if matched_terms == terms.len() && matched_terms > 0 {
        score = score.saturating_add(5);
    }
    score
}

/// Truncates `input` to at most `max_bytes` strictly on a valid UTF-8 character boundary.
fn truncate_utf8_exact(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

// =============================================================================================
// Core Operations (invoked via tokio::task::spawn_blocking from server.rs)
// =============================================================================================

pub fn list_memory_projects(paths: &AppPaths) -> Result<Vec<MemoryProjectSummary>, MemoryError> {
    let _guard = memory_lock().lock().expect("memory lock");
    if !paths.memory_dir.is_dir() {
        return Ok(Vec::new());
    }

    let mut projects = Vec::new();
    let read_dir = fs::read_dir(&paths.memory_dir).map_err(|e| {
        MemoryError::internal(
            "io_error",
            format!("Error listando {}: {e}", paths.memory_dir.display()),
        )
    })?;

    for item in read_dir.flatten() {
        if !item.path().is_dir() {
            continue;
        }
        let Some(name) = item.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if validate_project_hash(&name).is_err() {
            continue;
        }
        if let Some(store) = load_store_unlocked(paths, &name)? {
            if store.entries.is_empty() {
                continue;
            }
            let pinned_count = store.entries.iter().filter(|e| e.pinned).count();
            projects.push(MemoryProjectSummary {
                project_hash: store.project_hash,
                repo_root: store.repo_root,
                entry_count: store.entries.len(),
                pinned_count,
                updated_at: store.updated_at,
            });
        }
    }

    projects.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.project_hash.cmp(&b.project_hash))
    });
    Ok(projects)
}

pub fn list_memory(
    paths: &AppPaths,
    filter: ListMemoryFilter,
) -> Result<ListMemoryResponse, MemoryError> {
    let (hash, resolved_repo) = resolve_project_identity(
        filter.repo_path.as_deref(),
        filter.project_hash.as_deref(),
        false,
    )?;

    let kind_filter = match filter.kind.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(MemoryKind::parse(raw)?),
        None => None,
    };
    let tag_filter = filter
        .tag
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(normalize_tag_slug);
    let query_terms = tokenize_query(filter.q.as_deref());

    let store_opt = {
        let _guard = memory_lock().lock().expect("memory lock");
        load_store_unlocked(paths, &hash)?
    };

    let Some(store) = store_opt else {
        return Ok(ListMemoryResponse {
            ok: true,
            project_hash: hash,
            repo_root: resolved_repo.unwrap_or_default(),
            entries: Vec::new(),
        });
    };

    let mut scored: Vec<(u32, MemoryEntry)> = store
        .entries
        .into_iter()
        .filter(|entry| {
            if let Some(ref want_kind) = kind_filter {
                if &entry.kind != want_kind {
                    return false;
                }
            }
            if let Some(ref want_tag) = tag_filter {
                if !entry.tags.iter().any(|t| t == want_tag) {
                    return false;
                }
            }
            if let Some(want_pinned) = filter.pinned {
                if entry.pinned != want_pinned {
                    return false;
                }
            }
            true
        })
        .filter_map(|entry| {
            let score = score_entry(&entry, &query_terms);
            if !query_terms.is_empty() && score == 0 {
                None
            } else {
                Some((score, entry))
            }
        })
        .collect();

    scored.sort_by(|(sa, a), (sb, b)| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| sb.cmp(sa))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.id.cmp(&b.id))
    });

    if let Some(limit) = filter.limit {
        let clamped = limit.clamp(1, 500);
        scored.truncate(clamped);
    }

    let entries = scored.into_iter().map(|(_, e)| e).collect();
    Ok(ListMemoryResponse {
        ok: true,
        project_hash: store.project_hash,
        repo_root: store.repo_root,
        entries,
    })
}

pub fn create_memory_entry(
    paths: &AppPaths,
    req: CreateMemoryRequest,
    redactor: &SecretRedactor,
) -> Result<CreateMemoryResponse, MemoryError> {
    let (hash, repo_opt) = resolve_project_identity(Some(&req.repo_path), None, true)?;
    let repo_root = repo_opt.unwrap_or_default();

    reject_entry_secrets(&req.title, &req.content, &req.tags, redactor)?;

    let title = normalize_title(&req.title)?;
    let content = normalize_content(&req.content)?;
    let tags = normalize_tags(&req.tags)?;
    let source = normalize_source(req.source.as_deref())?;

    let id = match req.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => {
            validate_memory_id(custom)?;
            custom.to_owned()
        }
        None => generate_memory_id(&title),
    };
    validate_memory_id(&id)?;

    let now = Utc::now();
    let entry = MemoryEntry {
        id: id.clone(),
        kind: req.kind,
        title,
        content,
        tags,
        pinned: req.pinned,
        source,
        created_at: now,
        updated_at: now,
    };

    let _guard = memory_lock().lock().expect("memory lock");
    let mut store = load_store_unlocked(paths, &hash)?.unwrap_or_else(|| MemoryStore {
        schema_version: MEMORY_SCHEMA_VERSION,
        project_hash: hash.clone(),
        repo_root: repo_root.clone(),
        updated_at: now,
        entries: Vec::new(),
    });

    if store.entries.iter().any(|e| e.id == id) {
        return Err(MemoryError::conflict(
            "memory_id_conflict",
            format!("Ya existe una entrada de memoria con id '{id}' en este proyecto."),
        ));
    }

    store.repo_root = repo_root;
    store.updated_at = now;
    store.entries.push(entry.clone());
    save_store_unlocked(paths, &store)?;

    Ok(CreateMemoryResponse {
        ok: true,
        project_hash: hash,
        entry,
    })
}

pub fn update_memory_entry(
    paths: &AppPaths,
    id: &str,
    req: UpdateMemoryRequest,
    redactor: &SecretRedactor,
) -> Result<UpdateMemoryResponse, MemoryError> {
    validate_memory_id(id)?;
    let (hash, repo_opt) = resolve_project_identity(
        req.repo_path.as_deref(),
        req.project_hash.as_deref(),
        false,
    )?;

    if let Some(ref t) = req.title {
        if redactor.contains_secret(t) {
            return Err(MemoryError::bad_request(
                "secret_detected",
                "Se detecto un posible secreto o clave API en 'title'. Elimina cualquier credencial antes de guardar.",
            ));
        }
    }
    if let Some(ref c) = req.content {
        if redactor.contains_secret(c) {
            return Err(MemoryError::bad_request(
                "secret_detected",
                "Se detecto un posible secreto o clave API en 'content'. Elimina cualquier credencial antes de guardar.",
            ));
        }
    }
    if let Some(ref raw_tags) = req.tags {
        for tag in raw_tags {
            if redactor.contains_secret(tag) {
                return Err(MemoryError::bad_request(
                    "secret_detected",
                    "Se detecto un posible secreto o clave API en 'tags'. Elimina cualquier credencial antes de guardar.",
                ));
            }
        }
    }

    let next_title = match req.title.as_deref() {
        Some(t) => Some(normalize_title(t)?),
        None => None,
    };
    let next_content = match req.content.as_deref() {
        Some(c) => Some(normalize_content(c)?),
        None => None,
    };
    let next_tags = match req.tags.as_deref() {
        Some(ts) => Some(normalize_tags(ts)?),
        None => None,
    };
    let next_source = match req.source.as_deref() {
        Some(s) => Some(normalize_source(Some(s))?),
        None => None,
    };

    let _guard = memory_lock().lock().expect("memory lock");
    let Some(mut store) = load_store_unlocked(paths, &hash)? else {
        return Err(MemoryError::not_found(
            "not_found",
            format!("Entrada de memoria '{id}' no encontrada."),
        ));
    };

    let Some(entry) = store.entries.iter_mut().find(|e| e.id == id) else {
        return Err(MemoryError::not_found(
            "not_found",
            format!("Entrada de memoria '{id}' no encontrada."),
        ));
    };

    if let Some(kind) = req.kind {
        entry.kind = kind;
    }
    if let Some(title) = next_title {
        entry.title = title;
    }
    if let Some(content) = next_content {
        entry.content = content;
    }
    if let Some(tags) = next_tags {
        entry.tags = tags;
    }
    if let Some(pinned) = req.pinned {
        entry.pinned = pinned;
    }
    if let Some(source) = next_source {
        entry.source = source;
    }

    let now = Utc::now();
    entry.updated_at = now;
    let updated_entry = entry.clone();

    if let Some(repo_root) = repo_opt {
        store.repo_root = repo_root;
    }
    store.updated_at = now;
    save_store_unlocked(paths, &store)?;

    Ok(UpdateMemoryResponse {
        ok: true,
        project_hash: store.project_hash,
        entry: updated_entry,
    })
}

pub fn delete_memory_entry(
    paths: &AppPaths,
    id: &str,
    repo_path: Option<&str>,
    raw_hash: Option<&str>,
) -> Result<DeleteMemoryResponse, MemoryError> {
    validate_memory_id(id)?;
    let (hash, _) = resolve_project_identity(repo_path, raw_hash, false)?;

    let _guard = memory_lock().lock().expect("memory lock");
    let Some(mut store) = load_store_unlocked(paths, &hash)? else {
        return Err(MemoryError::not_found(
            "not_found",
            format!("Entrada de memoria '{id}' no encontrada."),
        ));
    };

    let Some(pos) = store.entries.iter().position(|e| e.id == id) else {
        return Err(MemoryError::not_found(
            "not_found",
            format!("Entrada de memoria '{id}' no encontrada."),
        ));
    };

    store.entries.remove(pos);
    store.updated_at = Utc::now();
    save_store_unlocked(paths, &store)?;

    Ok(DeleteMemoryResponse {
        ok: true,
        deleted: true,
        id: id.to_owned(),
    })
}

pub fn build_memory_context(
    paths: &AppPaths,
    req: MemoryContextRequest,
) -> Result<MemoryContextResponse, MemoryError> {
    let (hash, _) = resolve_project_identity(
        req.repo_path.as_deref(),
        req.project_hash.as_deref(),
        false,
    )?;

    let max_bytes = req
        .max_bytes
        .unwrap_or(DEFAULT_CONTEXT_MAX_BYTES)
        .clamp(MIN_CONTEXT_MAX_BYTES, MAX_CONTEXT_MAX_BYTES);

    let store_opt = {
        let _guard = memory_lock().lock().expect("memory lock");
        load_store_unlocked(paths, &hash)?
    };

    let Some(store) = store_opt else {
        return Ok(MemoryContextResponse {
            ok: true,
            project_hash: hash,
            included_ids: Vec::new(),
            total_entries: 0,
            bytes: 0,
            truncated: false,
            markdown: String::new(),
        });
    };

    let query_terms = tokenize_query(req.query.as_deref());
    let mut candidates: Vec<(u32, MemoryEntry)> = store
        .entries
        .into_iter()
        .filter(|e| req.kinds.is_empty() || req.kinds.contains(&e.kind))
        .map(|e| (score_entry(&e, &query_terms), e))
        .collect();

    let total_entries = candidates.len();
    if total_entries == 0 {
        return Ok(MemoryContextResponse {
            ok: true,
            project_hash: store.project_hash,
            included_ids: Vec::new(),
            total_entries: 0,
            bytes: 0,
            truncated: false,
            markdown: String::new(),
        });
    }

    candidates.sort_by(|(sa, a), (sb, b)| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| sb.cmp(sa))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.id.cmp(&b.id))
    });

    let raw_header = if store.repo_root.is_empty() {
        format!("# Memoria del proyecto ({})\n", store.project_hash)
    } else {
        format!("# Memoria del proyecto ({})\n", store.repo_root)
    };

    let mut markdown = String::new();
    let mut truncated = false;
    let mut included_ids = Vec::new();

    const TRUNC_SUFFIX: &str = "...\n";

    if raw_header.len() <= max_bytes {
        markdown.push_str(&raw_header);
    } else {
        let budget = max_bytes.saturating_sub(TRUNC_SUFFIX.len());
        markdown.push_str(truncate_utf8_exact(&raw_header, budget));
        markdown.push_str(TRUNC_SUFFIX);
        let bytes = markdown.len();
        return Ok(MemoryContextResponse {
            ok: true,
            project_hash: store.project_hash,
            included_ids,
            total_entries,
            bytes,
            truncated: true,
            markdown,
        });
    }

    for (_, entry) in candidates {
        let pin_mark = if entry.pinned { " [pinned]" } else { "" };
        let tags_line = if entry.tags.is_empty() {
            String::new()
        } else {
            format!("Tags: {}\n", entry.tags.join(", "))
        };
        let entry_header = format!(
            "\n## [{}]{pin_mark} {}\n{tags_line}",
            entry.kind.as_str(),
            entry.title
        );
        let full_block = format!("{entry_header}{}\n", entry.content);
        let remaining = max_bytes.saturating_sub(markdown.len());

        if full_block.len() <= remaining {
            markdown.push_str(&full_block);
            included_ids.push(entry.id);
            continue;
        }

        // Entry exceeds remaining budget: truncate cleanly on a UTF-8 boundary if the header +
        // truncation suffix + at least one valid UTF-8 character fit within `remaining`.
        truncated = true;
        if let Some(content_budget) = remaining.checked_sub(entry_header.len() + TRUNC_SUFFIX.len())
            && content_budget > 0
        {
            let clipped = truncate_utf8_exact(&entry.content, content_budget);
            if !clipped.is_empty() {
                markdown.push_str(&entry_header);
                markdown.push_str(clipped);
                markdown.push_str(TRUNC_SUFFIX);
                included_ids.push(entry.id);
            }
        }
        break;
    }

    let bytes = markdown.len();
    debug_assert!(bytes <= max_bytes);

    Ok(MemoryContextResponse {
        ok: true,
        project_hash: store.project_hash,
        included_ids,
        total_entries,
        bytes,
        truncated,
        markdown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_app_paths(tag: &str) -> AppPaths {
        let dir = std::env::temp_dir().join(format!(
            "arccode-memory-test-{tag}-{}",
            Uuid::new_v4().simple()
        ));
        AppPaths::from_arcapp_home(dir)
    }

    #[test]
    fn windows_path_variants_share_identical_project_hash_and_store() {
        let paths = temp_app_paths("win-parity");
        let redactor = SecretRedactor::new();

        let created = create_memory_entry(
            &paths,
            CreateMemoryRequest {
                id: Some("win-convention".to_owned()),
                repo_path: r"D:\Repos\ARCapp\".to_owned(),
                kind: MemoryKind::Convention,
                title: "Usar rutas normalizadas".to_owned(),
                content: "Todas las rutas de proyecto se normalizan antes de hashear.".to_owned(),
                tags: vec!["Windows Paths".to_owned(), "windows-paths".to_owned()],
                pinned: true,
                source: Some("arcapp".to_owned()),
            },
            &redactor,
        )
        .expect("create entry with backslash path");

        assert_eq!(created.entry.tags, vec!["windows-paths"]);

        // Query using forward-slash lowercase and extended `\\?\` variants.
        for variant in ["d:/repos/arcapp/", r"\\?\D:\Repos\ARCapp"] {
            let listed = list_memory(
                &paths,
                ListMemoryFilter {
                    repo_path: Some(variant.to_owned()),
                    ..Default::default()
                },
            )
            .expect("list via equivalent path variant");
            assert_eq!(listed.project_hash, created.project_hash);
            assert_eq!(listed.entries.len(), 1);
            assert_eq!(listed.entries[0].id, "win-convention");
        }

        let _ = fs::remove_dir_all(&paths.arcapp_home);
    }

    #[test]
    fn id_validation_rejects_reserved_routes_and_autogenerates_fallback_slug() {
        for bad in [
            "",
            "projects",
            "context",
            "con",
            "nul",
            "../escape",
            "a/b",
            "-leading",
            "trailing-",
            "UpperCase",
            &"a".repeat(MAX_MEMORY_ID_LEN + 1),
        ] {
            assert!(validate_memory_id(bad).is_err(), "expected invalid id: {bad:?}");
        }

        let fallback = generate_memory_id("🚀✨!!!");
        assert!(fallback.starts_with("mem-"), "fallback={fallback}");
        assert!(validate_memory_id(&fallback).is_ok());

        let normal = generate_memory_id("Decisión: usar Tokio spawn_blocking");
        assert!(validate_memory_id(&normal).is_ok(), "normal={normal}");
    }

    #[test]
    fn secret_blocking_prevents_disk_writes_on_create_and_update() {
        let paths = temp_app_paths("secrets");
        let redactor = SecretRedactor::new();
        redactor.register("custom-vault-secret-998877");

        // Secret in content on create -> 400 secret_detected, zero files created.
        let err_create = create_memory_entry(
            &paths,
            CreateMemoryRequest {
                id: None,
                repo_path: r"D:\Repos\SecretTest".to_owned(),
                kind: MemoryKind::Note,
                title: "Nota con clave".to_owned(),
                content: "Usa sk-proj-0123456789abcdefghij en local".to_owned(),
                tags: vec![],
                pinned: false,
                source: None,
            },
            &redactor,
        )
        .unwrap_err();
        assert_eq!(err_create.status, 400);
        assert_eq!(err_create.code, "secret_detected");
        assert!(list_memory_projects(&paths).unwrap().is_empty());

        // Create clean entry, then attempt update with registered secret in tags -> blocked.
        let ok = create_memory_entry(
            &paths,
            CreateMemoryRequest {
                id: Some("clean-note".to_owned()),
                repo_path: r"D:\Repos\SecretTest".to_owned(),
                kind: MemoryKind::Note,
                title: "Nota limpia".to_owned(),
                content: "Contenido seguro sin credenciales.".to_owned(),
                tags: vec!["seguridad".to_owned()],
                pinned: false,
                source: Some("manual".to_owned()),
            },
            &redactor,
        )
        .unwrap();

        let err_upd = update_memory_entry(
            &paths,
            &ok.entry.id,
            UpdateMemoryRequest {
                project_hash: Some(ok.project_hash.clone()),
                tags: Some(vec!["custom-vault-secret-998877".to_owned()]),
                ..Default::default()
            },
            &redactor,
        )
        .unwrap_err();
        assert_eq!(err_upd.status, 400);
        assert_eq!(err_upd.code, "secret_detected");

        // Reload from disk and verify original clean content is intact.
        let reloaded = list_memory(
            &paths,
            ListMemoryFilter {
                project_hash: Some(ok.project_hash),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(reloaded.entries.len(), 1);
        assert_eq!(reloaded.entries[0].tags, vec!["seguridad"]);

        let _ = fs::remove_dir_all(&paths.arcapp_home);
    }

    #[test]
    fn search_ranking_filtering_atomic_reload_and_utf8_safe_context_packing() {
        let paths = temp_app_paths("ranking-context");
        let redactor = SecretRedactor::new();
        let repo = r"D:\Repos\MemoryPack";

        create_memory_entry(
            &paths,
            CreateMemoryRequest {
                id: Some("pin-rule".to_owned()),
                repo_path: repo.to_owned(),
                kind: MemoryKind::Decision,
                title: "Regla crítica de aislamiento".to_owned(),
                content: "Nunca modificar perfiles globales ni guardar secretos en texto plano."
                    .to_owned(),
                tags: vec!["seguridad".to_owned(), "windows".to_owned()],
                pinned: true,
                source: Some("grill_me".to_owned()),
            },
            &redactor,
        )
        .unwrap();

        create_memory_entry(
            &paths,
            CreateMemoryRequest {
                id: Some("bug-revolver".to_owned()),
                repo_path: repo.to_owned(),
                kind: MemoryKind::Bugfix,
                title: "Fix de rotación en Revólver".to_owned(),
                content: "El cooldown del revólver respeta Retry-After y evita loops.".to_owned(),
                tags: vec!["revolver".to_owned(), "router".to_owned()],
                pinned: false,
                source: Some("arccode".to_owned()),
            },
            &redactor,
        )
        .unwrap();

        // Large multibyte entry to verify strict `markdown.len() <= max_bytes` + `bytes == markdown.len()`.
        let multibyte_body = "ñáéíóú🚀".repeat(120);
        create_memory_entry(
            &paths,
            CreateMemoryRequest {
                id: Some("big-utf8".to_owned()),
                repo_path: repo.to_owned(),
                kind: MemoryKind::SessionSummary,
                title: "Resumen extenso con emojis 🚀".to_owned(),
                content: multibyte_body,
                tags: vec!["resumen".to_owned()],
                pinned: false,
                source: Some("arccode".to_owned()),
            },
            &redactor,
        )
        .unwrap();

        // Verify atomic writes left no `.tmp.*` files behind.
        let hash = project_hash(repo);
        let proj_dir = paths.memory_dir.join(&hash);
        let has_tmp = fs::read_dir(&proj_dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains(".tmp."));
        assert!(!has_tmp, "atomic write must not leave stray temp files");

        // Search with `q` filters and ranks matches.
        let q_res = list_memory(
            &paths,
            ListMemoryFilter {
                repo_path: Some(repo.to_owned()),
                q: Some("revólver".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(q_res.entries.len(), 1);
        assert_eq!(q_res.entries[0].id, "bug-revolver");

        // Filter by kind & tag.
        let kind_res = list_memory(
            &paths,
            ListMemoryFilter {
                repo_path: Some(repo.to_owned()),
                kind: Some("decision".to_owned()),
                tag: Some("windows".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(kind_res.entries.len(), 1);
        assert_eq!(kind_res.entries[0].id, "pin-rule");

        // Context packing with minimum budget (512 bytes) prioritizes pinned, then query hit,
        // and truncates the large multibyte entry safely without exceeding `max_bytes`.
        let ctx = build_memory_context(
            &paths,
            MemoryContextRequest {
                repo_path: Some(repo.to_owned()),
                project_hash: None,
                query: Some("revólver".to_owned()),
                kinds: vec![],
                max_bytes: Some(512),
            },
        )
        .unwrap();
        assert!(ctx.ok);
        assert_eq!(ctx.total_entries, 3);
        assert_eq!(ctx.bytes, ctx.markdown.len());
        assert!(ctx.bytes <= 512, "bytes={} exceeded 512", ctx.bytes);
        assert!(ctx.truncated);
        assert_eq!(ctx.included_ids.first().map(String::as_str), Some("pin-rule"));
        assert!(ctx.included_ids.iter().any(|id| id == "bug-revolver"));
        assert!(std::str::from_utf8(ctx.markdown.as_bytes()).is_ok());

        let _ = fs::remove_dir_all(&paths.arcapp_home);
    }
}
