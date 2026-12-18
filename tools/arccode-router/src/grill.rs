//! Stage 7B: `/grill-me` interview engine + immutable session frozen profile
//! (`<arcapp_home>\grill\<project_hash>\<session_id>.json`) with strict secret blocking,
//! one-open-question-at-a-time invariant, deterministic UTF-8-safe prompt-pack builder,
//! and automatic decision curation into `memory.rs` (`source: "grill_me"`).

use crate::memory::{
    CreateMemoryRequest, MAX_MEMORY_CONTENT_BYTES, MAX_MEMORY_TITLE_CHARS, MemoryError, MemoryKind,
    create_memory_entry, validate_project_hash,
};
use crate::policy::{is_within, normalize_path, project_hash};
use crate::redact::SecretRedactor;
use crate::state::{AppPaths, write_atomic};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;

pub const GRILL_SCHEMA_VERSION: u32 = 1;
pub const MAX_SESSION_ID_LEN: usize = 64;
pub const MAX_GOAL_CHARS: usize = 400;
pub const MAX_FROZEN_RULES: usize = 20;
pub const MAX_FROZEN_RULE_CHARS: usize = 240;
pub const MAX_QUESTION_CHARS: usize = 1_000;
pub const MAX_RECOMMENDED_CHARS: usize = 300;
pub const MAX_ANSWER_CHARS: usize = 4_000;
pub const MAX_SUMMARY_BYTES: usize = 4_096;
pub const DEFAULT_PROMPT_PACK_MAX_BYTES: usize = 4_096;
pub const MIN_PROMPT_PACK_MAX_BYTES: usize = 512;
pub const MAX_PROMPT_PACK_MAX_BYTES: usize = 16_384;

const RESERVED_SESSION_IDS: &[&str] = &[
    "sessions",
    "turn",
    "complete",
    "prompt-pack",
    "index",
    "con",
    "prn",
    "aux",
    "nul",
    "com1",
    "com2",
    "com3",
    "com4",
    "com5",
    "com6",
    "com7",
    "com8",
    "com9",
    "lpt1",
    "lpt2",
    "lpt3",
    "lpt4",
    "lpt5",
    "lpt6",
    "lpt7",
    "lpt8",
    "lpt9",
];

/// Lock dedicated to `/grill-me` session storage.
/// Lock ordering invariant: ALWAYS acquire `grill_lock()` BEFORE calling `memory.rs`
/// (`grill -> memory`). `memory.rs` never calls `grill.rs`, eliminating deadlocks.
fn grill_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn default_schema_version() -> u32 {
    GRILL_SCHEMA_VERSION
}

/// Structured error returned by `/grill-me` operations so HTTP handlers map status codes cleanly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrillError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl GrillError {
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

impl From<MemoryError> for GrillError {
    fn from(err: MemoryError) -> Self {
        Self {
            status: err.status,
            code: err.code,
            message: err.message,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrillMode {
    #[default]
    Gentle,
    Strict,
}

impl GrillMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gentle => "gentle",
            Self::Strict => "strict",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrillSessionStatus {
    Active,
    Completed,
    Cancelled,
}

impl GrillSessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, GrillError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "active" => Ok(Self::Active),
            "completed" => Ok(Self::Completed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(GrillError::bad_request(
                "invalid_status",
                format!("Estado de sesion /grill-me invalido '{other}'. Usa: active, completed o cancelled."),
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrillQaTurn {
    pub index: usize,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_option: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrillSession {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub id: String,
    pub project_hash: String,
    pub repo_root: String,
    pub goal: String,
    #[serde(default)]
    pub mode: GrillMode,
    pub status: GrillSessionStatus,
    #[serde(default)]
    pub frozen_profile: Vec<String>,
    #[serde(default)]
    pub qa_log: Vec<GrillQaTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub promoted_memory_ids: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CreateGrillSessionRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub repo_path: String,
    pub goal: String,
    #[serde(default)]
    pub mode: GrillMode,
    #[serde(default)]
    pub frozen_profile: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GrillSessionResponse {
    pub ok: bool,
    pub session: GrillSession,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ListGrillSessionsResponse {
    pub ok: bool,
    pub project_hash: String,
    pub sessions: Vec<GrillSession>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct GrillTurnRequest {
    #[serde(default)]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub project_hash: Option<String>,
    #[serde(default)]
    pub question: Option<String>,
    #[serde(default)]
    pub recommended_option: Option<String>,
    #[serde(default)]
    pub answer: Option<String>,
    /// Explicitly rejected if present: `frozen_profile` is immutable once created.
    #[serde(default)]
    pub frozen_profile: Option<Value>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct CompleteGrillRequest {
    #[serde(default)]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub project_hash: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub status: Option<GrillSessionStatus>,
    #[serde(default)]
    pub promote_to_memory: bool,
    #[serde(default)]
    pub memory_kind: Option<MemoryKind>,
    #[serde(default)]
    pub memory_title: Option<String>,
    #[serde(default)]
    pub memory_tags: Vec<String>,
    #[serde(default)]
    pub memory_pinned: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompleteGrillResponse {
    pub ok: bool,
    pub session: GrillSession,
    pub promoted_memory_ids: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct GrillPromptPackRequest {
    #[serde(default)]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub project_hash: Option<String>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GrillPromptPackResponse {
    pub ok: bool,
    pub project_hash: String,
    pub session_id: String,
    pub max_bytes: usize,
    pub bytes: usize,
    pub truncated: bool,
    pub rules_included: usize,
    pub decisions_included: usize,
    pub markdown: String,
}

/// Validate a `/grill-me` session slug (`[a-z0-9-]`, 1..=64 chars, no outer hyphens,
/// no path traversal, no reserved route or Windows device names).
pub fn validate_session_id(id: &str) -> Result<(), GrillError> {
    if id.is_empty() || id.len() > MAX_SESSION_ID_LEN {
        return Err(GrillError::bad_request(
            "invalid_id",
            format!("El id de sesion debe tener entre 1 y {MAX_SESSION_ID_LEN} caracteres."),
        ));
    }
    if id.starts_with('-') || id.ends_with('-') {
        return Err(GrillError::bad_request(
            "invalid_id",
            "El id de sesion no puede empezar ni terminar con guion.",
        ));
    }
    if id.contains("..") || id.contains('/') || id.contains('\\') {
        return Err(GrillError::bad_request(
            "invalid_id",
            "El id de sesion no puede contener separadores ni '..'.",
        ));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(GrillError::bad_request(
            "invalid_id",
            "El id de sesion solo admite [a-z0-9-].",
        ));
    }
    if RESERVED_SESSION_IDS.contains(&id) {
        return Err(GrillError::bad_request(
            "invalid_id",
            format!("El id de sesion '{id}' esta reservado."),
        ));
    }
    Ok(())
}

/// Generate a safe, unique session slug from `goal` (fallback `grill-<8hex>` if `goal` has no ASCII alphanumerics).
pub fn generate_session_id(goal: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in goal.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 48 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_owned();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    if slug.is_empty() || RESERVED_SESSION_IDS.contains(&slug.as_str()) {
        return format!("grill-{suffix}");
    }
    let max_prefix = MAX_SESSION_ID_LEN.saturating_sub(suffix.len() + 1);
    let prefix = slug[..slug.len().min(max_prefix)].trim_end_matches('-');
    if prefix.is_empty() {
        format!("grill-{suffix}")
    } else {
        format!("{prefix}-{suffix}")
    }
}

fn check_no_secret(field: &str, value: &str, redactor: &SecretRedactor) -> Result<(), GrillError> {
    if redactor.contains_secret(value) {
        return Err(GrillError::bad_request(
            "secret_detected",
            format!(
                "Se detecto un posible secreto en '{field}'. Nunca guardes claves API ni tokens en /grill-me."
            ),
        ));
    }
    Ok(())
}

fn resolve_project_ref(
    repo_path: Option<&str>,
    hash_opt: Option<&str>,
) -> Result<(String, Option<String>), GrillError> {
    if let Some(rp) = repo_path.map(str::trim).filter(|s| !s.is_empty()) {
        let normalized = normalize_path(rp).map_err(|e| {
            GrillError::bad_request("invalid_repo_path", format!("repo_path invalido: {e}"))
        })?;
        if normalized.is_empty() {
            return Err(GrillError::bad_request(
                "invalid_repo_path",
                "repo_path no puede estar vacio.",
            ));
        }
        let derived = project_hash(&normalized);
        if let Some(h) = hash_opt.map(str::trim).filter(|s| !s.is_empty()) {
            let valid_h = validate_project_hash(h)?;
            if valid_h != derived {
                return Err(GrillError::bad_request(
                    "project_hash_mismatch",
                    "project_hash no coincide con el repo_path indicado.",
                ));
            }
        }
        return Ok((derived, Some(normalized)));
    }
    if let Some(h) = hash_opt.map(str::trim).filter(|s| !s.is_empty()) {
        let valid_h = validate_project_hash(h)?;
        return Ok((valid_h, None));
    }
    Err(GrillError::bad_request(
        "missing_project_ref",
        "Debes especificar repo_path o project_hash.",
    ))
}

fn ensure_within_dir(child: &std::path::Path, root: &std::path::Path) -> Result<(), GrillError> {
    let root_raw = root.to_string_lossy();
    let norm_root = normalize_path(&root_raw).map_err(|e| {
        GrillError::internal(
            "invalid_grill_dir",
            format!("Directorio base de /grill-me invalido: {e}"),
        )
    })?;
    let child_raw = child.to_string_lossy();
    let norm_child = normalize_path(&child_raw).map_err(|e| {
        GrillError::bad_request("path_escape", format!("Ruta de /grill-me invalida: {e}"))
    })?;
    if !is_within(&norm_child, &norm_root) || norm_child.eq_ignore_ascii_case(&norm_root) {
        return Err(GrillError::bad_request(
            "path_escape",
            format!("Ruta '{norm_child}' fuera de '{norm_root}'."),
        ));
    }
    Ok(())
}

fn grill_project_dir(paths: &AppPaths, hash: &str) -> Result<PathBuf, GrillError> {
    let valid = validate_project_hash(hash)?;
    let dir = paths.grill_dir.join(&valid);
    ensure_within_dir(&dir, &paths.grill_dir)?;
    Ok(dir)
}

pub fn grill_session_file_path(
    paths: &AppPaths,
    hash: &str,
    session_id: &str,
) -> Result<PathBuf, GrillError> {
    validate_session_id(session_id)?;
    let project_dir = grill_project_dir(paths, hash)?;
    let file = project_dir.join(format!("{session_id}.json"));
    ensure_within_dir(&file, &project_dir)?;
    Ok(file)
}

fn load_session_from_disk(
    paths: &AppPaths,
    hash: &str,
    session_id: &str,
) -> Result<GrillSession, GrillError> {
    let path = grill_session_file_path(paths, hash, session_id)?;
    if !path.exists() {
        return Err(GrillError::not_found(
            "not_found",
            format!("No existe la sesion /grill-me '{session_id}' para este proyecto."),
        ));
    }
    let raw = fs::read_to_string(&path).map_err(|e| {
        GrillError::internal(
            "io_error",
            format!("Error leyendo sesion /grill-me '{session_id}': {e}"),
        )
    })?;
    serde_json::from_str::<GrillSession>(&raw).map_err(|e| {
        GrillError::internal(
            "corrupt_session",
            format!("JSON invalido en sesion /grill-me '{session_id}': {e}"),
        )
    })
}

fn save_session_to_disk(paths: &AppPaths, session: &GrillSession) -> Result<(), GrillError> {
    let path = grill_session_file_path(paths, &session.project_hash, &session.id)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            GrillError::internal(
                "io_error",
                format!("No se pudo crear directorio de /grill-me: {e}"),
            )
        })?;
    }
    let bytes = serde_json::to_vec_pretty(session).map_err(|e| {
        GrillError::internal(
            "serialize_error",
            format!("No se pudo serializar la sesion /grill-me: {e}"),
        )
    })?;
    write_atomic(&path, &bytes).map_err(|e| GrillError::internal("io_error", e))
}

fn validate_goal(raw: &str, redactor: &SecretRedactor) -> Result<String, GrillError> {
    let clean = raw.trim();
    if clean.is_empty() {
        return Err(GrillError::bad_request(
            "invalid_goal",
            "El objetivo (goal) de /grill-me no puede estar vacio.",
        ));
    }
    if clean.chars().count() > MAX_GOAL_CHARS {
        return Err(GrillError::bad_request(
            "invalid_goal",
            format!("El objetivo supera el maximo de {MAX_GOAL_CHARS} caracteres."),
        ));
    }
    check_no_secret("goal", clean, redactor)?;
    Ok(clean.to_owned())
}

fn validate_frozen_profile(
    rules: &[String],
    redactor: &SecretRedactor,
) -> Result<Vec<String>, GrillError> {
    if rules.len() > MAX_FROZEN_RULES {
        return Err(GrillError::bad_request(
            "invalid_frozen_profile",
            format!("frozen_profile admite como maximo {MAX_FROZEN_RULES} reglas."),
        ));
    }
    let mut cleaned = Vec::with_capacity(rules.len());
    for (idx, raw) in rules.iter().enumerate() {
        let rule = raw.trim();
        if rule.is_empty() {
            return Err(GrillError::bad_request(
                "invalid_frozen_profile",
                format!("La regla #{} de frozen_profile no puede estar vacia.", idx + 1),
            ));
        }
        if rule.chars().count() > MAX_FROZEN_RULE_CHARS {
            return Err(GrillError::bad_request(
                "invalid_frozen_profile",
                format!(
                    "La regla #{} de frozen_profile supera {MAX_FROZEN_RULE_CHARS} caracteres.",
                    idx + 1
                ),
            ));
        }
        check_no_secret("frozen_profile", rule, redactor)?;
        cleaned.push(rule.to_owned());
    }
    Ok(cleaned)
}

fn truncate_utf8_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_owned();
    }
    input.chars().take(max_chars).collect()
}

fn truncate_utf8_bytes_with_suffix(input: &str, max_bytes: usize, suffix: &str) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_owned(), false);
    }
    if max_bytes <= suffix.len() {
        let mut end = max_bytes.min(suffix.len());
        while end > 0 && !suffix.is_char_boundary(end) {
            end -= 1;
        }
        return (suffix[..end].to_owned(), true);
    }
    let budget = max_bytes - suffix.len();
    let mut cut = budget.min(input.len());
    while cut > 0 && !input.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut out = String::with_capacity(cut + suffix.len());
    out.push_str(&input[..cut]);
    out.push_str(suffix);
    (out, true)
}

/// Create a new `/grill-me` interview session with an immutable `frozen_profile`.
pub fn create_grill_session(
    paths: &AppPaths,
    req: CreateGrillSessionRequest,
    redactor: &SecretRedactor,
) -> Result<GrillSessionResponse, GrillError> {
    let (hash, repo_root_opt) = resolve_project_ref(Some(&req.repo_path), None)?;
    let repo_root = match repo_root_opt {
        Some(r) => r,
        None => normalize_path(&req.repo_path).map_err(|e| {
            GrillError::bad_request("invalid_repo_path", format!("repo_path invalido: {e}"))
        })?,
    };
    let goal = validate_goal(&req.goal, redactor)?;
    let frozen_profile = validate_frozen_profile(&req.frozen_profile, redactor)?;

    let session_id = match req.id {
        Some(raw) => {
            let trimmed = raw.trim().to_ascii_lowercase();
            validate_session_id(&trimmed)?;
            trimmed
        }
        None => generate_session_id(&goal),
    };

    let _guard = grill_lock().lock().expect("grill lock");
    let path = grill_session_file_path(paths, &hash, &session_id)?;
    if path.exists() {
        return Err(GrillError::conflict(
            "duplicate_id",
            format!("Ya existe una sesion /grill-me con id '{session_id}' en este proyecto."),
        ));
    }

    let now = Utc::now();
    let session = GrillSession {
        schema_version: GRILL_SCHEMA_VERSION,
        id: session_id,
        project_hash: hash,
        repo_root,
        goal,
        mode: req.mode,
        status: GrillSessionStatus::Active,
        frozen_profile,
        qa_log: Vec::new(),
        summary: None,
        promoted_memory_ids: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    save_session_to_disk(paths, &session)?;
    Ok(GrillSessionResponse { ok: true, session })
}

/// List `/grill-me` sessions for a project, optionally filtered by `status`, sorted by `updated_at` desc.
pub fn list_grill_sessions(
    paths: &AppPaths,
    repo_path: Option<&str>,
    hash_opt: Option<&str>,
    status_filter: Option<&str>,
) -> Result<ListGrillSessionsResponse, GrillError> {
    let (hash, _) = resolve_project_ref(repo_path, hash_opt)?;
    let parsed_status = match status_filter.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(GrillSessionStatus::parse(raw)?),
        None => None,
    };

    let _guard = grill_lock().lock().expect("grill lock");
    let dir = grill_project_dir(paths, &hash)?;
    if !dir.exists() {
        return Ok(ListGrillSessionsResponse {
            ok: true,
            project_hash: hash,
            sessions: Vec::new(),
        });
    }

    let mut sessions = Vec::new();
    let read_dir = fs::read_dir(&dir).map_err(|e| {
        GrillError::internal(
            "io_error",
            format!("Error leyendo sesiones /grill-me del proyecto: {e}"),
        )
    })?;
    for entry in read_dir.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if ensure_within_dir(&p, &dir).is_err() {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(sess) = serde_json::from_str::<GrillSession>(&raw) else {
            continue;
        };
        if parsed_status.is_none_or(|st| sess.status == st) {
            sessions.push(sess);
        }
    }
    sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.id.cmp(&b.id)));
    Ok(ListGrillSessionsResponse {
        ok: true,
        project_hash: hash,
        sessions,
    })
}

/// Retrieve a single `/grill-me` session by id.
pub fn get_grill_session(
    paths: &AppPaths,
    session_id: &str,
    repo_path: Option<&str>,
    hash_opt: Option<&str>,
) -> Result<GrillSessionResponse, GrillError> {
    let (hash, _) = resolve_project_ref(repo_path, hash_opt)?;
    let _guard = grill_lock().lock().expect("grill lock");
    let session = load_session_from_disk(paths, &hash, session_id)?;
    Ok(GrillSessionResponse { ok: true, session })
}

/// Record either one new question (`question`) OR the answer to the currently open question (`answer`).
/// Enforces immutable `frozen_profile`, mutual exclusivity of `question`/`answer`, and strict 1-at-a-time Q&A.
pub fn record_grill_turn(
    paths: &AppPaths,
    session_id: &str,
    req: GrillTurnRequest,
    redactor: &SecretRedactor,
) -> Result<GrillSessionResponse, GrillError> {
    if req.frozen_profile.is_some() {
        return Err(GrillError::bad_request(
            "frozen_profile_immutable",
            "frozen_profile es inmutable desde la creacion de la sesion /grill-me.",
        ));
    }

    let (hash, _) = resolve_project_ref(req.repo_path.as_deref(), req.project_hash.as_deref())?;

    let has_q = req.question.is_some();
    let has_a = req.answer.is_some();
    if has_q && has_a {
        return Err(GrillError::bad_request(
            "invalid_turn",
            "Envia solo 'question' o solo 'answer' por turno, no ambos simultaneamente.",
        ));
    }
    if !has_q && !has_a {
        return Err(GrillError::bad_request(
            "invalid_turn",
            "Debes enviar 'question' o 'answer' en el turno.",
        ));
    }

    // Validate fields and secrets BEFORE touching lock/disk.
    let validated_question = if let Some(raw_q) = req.question {
        let q = raw_q.trim();
        if q.is_empty() {
            return Err(GrillError::bad_request(
                "invalid_question",
                "La pregunta no puede estar vacia.",
            ));
        }
        if q.chars().count() > MAX_QUESTION_CHARS {
            return Err(GrillError::bad_request(
                "invalid_question",
                format!("La pregunta supera el maximo de {MAX_QUESTION_CHARS} caracteres."),
            ));
        }
        check_no_secret("question", q, redactor)?;
        let rec = match req.recommended_option {
            Some(raw_rec) => {
                let r = raw_rec.trim();
                if r.is_empty() {
                    None
                } else {
                    if r.chars().count() > MAX_RECOMMENDED_CHARS {
                        return Err(GrillError::bad_request(
                            "invalid_recommended_option",
                            format!(
                                "recommended_option supera {MAX_RECOMMENDED_CHARS} caracteres."
                            ),
                        ));
                    }
                    check_no_secret("recommended_option", r, redactor)?;
                    Some(r.to_owned())
                }
            }
            None => None,
        };
        Some((q.to_owned(), rec))
    } else {
        None
    };

    let validated_answer = if let Some(raw_a) = req.answer {
        let a = raw_a.trim();
        if a.is_empty() {
            return Err(GrillError::bad_request(
                "invalid_answer",
                "La respuesta no puede estar vacia.",
            ));
        }
        if a.chars().count() > MAX_ANSWER_CHARS {
            return Err(GrillError::bad_request(
                "invalid_answer",
                format!("La respuesta supera el maximo de {MAX_ANSWER_CHARS} caracteres."),
            ));
        }
        check_no_secret("answer", a, redactor)?;
        Some(a.to_owned())
    } else {
        None
    };

    let _guard = grill_lock().lock().expect("grill lock");
    let mut session = load_session_from_disk(paths, &hash, session_id)?;
    if session.status != GrillSessionStatus::Active {
        return Err(GrillError::conflict(
            "already_closed",
            format!(
                "La sesion /grill-me '{}' ya esta cerrada ({}).",
                session.id,
                session.status.as_str()
            ),
        ));
    }

    let now = Utc::now();
    if let Some((question, recommended_option)) = validated_question {
        if session.qa_log.last().is_some_and(|t| t.answer.is_none()) {
            return Err(GrillError::conflict(
                "pending_question",
                "Ya existe una pregunta abierta sin respuesta. Respondela antes de hacer otra.",
            ));
        }
        let index = session.qa_log.len() + 1;
        session.qa_log.push(GrillQaTurn {
            index,
            question,
            recommended_option,
            answer: None,
            answered_at: None,
        });
    } else if let Some(answer) = validated_answer {
        let Some(open_turn) = session.qa_log.last_mut().filter(|t| t.answer.is_none()) else {
            return Err(GrillError::conflict(
                "no_pending_question",
                "No hay ninguna pregunta pendiente por responder en esta sesion.",
            ));
        };
        open_turn.answer = Some(answer);
        open_turn.answered_at = Some(now);
    }

    session.updated_at = now;
    save_session_to_disk(paths, &session)?;
    Ok(GrillSessionResponse { ok: true, session })
}

fn build_memory_content_from_session(session: &GrillSession) -> String {
    let mut body = String::new();
    body.push_str(&format!("Objetivo: {}\n", session.goal));
    if !session.frozen_profile.is_empty() {
        body.push_str("\nReglas congeladas:\n");
        for rule in &session.frozen_profile {
            body.push_str(&format!("- {rule}\n"));
        }
    }
    let answered: Vec<&GrillQaTurn> = session
        .qa_log
        .iter()
        .filter(|t| t.answer.is_some())
        .collect();
    if !answered.is_empty() {
        body.push_str("\nDecisiones acordadas:\n");
        for turn in answered {
            let ans = turn.answer.as_deref().unwrap_or_default();
            body.push_str(&format!("{}. P: {}\n   R: {}\n", turn.index, turn.question, ans));
        }
    }
    if let Some(sum) = session.summary.as_deref().filter(|s| !s.is_empty()) {
        body.push_str(&format!("\nResumen:\n{sum}\n"));
    }
    let (bounded, _) =
        truncate_utf8_bytes_with_suffix(body.trim_end(), MAX_MEMORY_CONTENT_BYTES, "...");
    bounded
}

/// Complete (or cancel) a `/grill-me` session and optionally promote curated decisions to `memory.rs`.
pub fn complete_grill_session(
    paths: &AppPaths,
    session_id: &str,
    req: CompleteGrillRequest,
    redactor: &SecretRedactor,
) -> Result<CompleteGrillResponse, GrillError> {
    let (hash, _) = resolve_project_ref(req.repo_path.as_deref(), req.project_hash.as_deref())?;

    let target_status = req.status.unwrap_or(GrillSessionStatus::Completed);
    if target_status == GrillSessionStatus::Active {
        return Err(GrillError::bad_request(
            "invalid_status",
            "Para cerrar la sesion usa status 'completed' o 'cancelled'.",
        ));
    }

    // Validate summary and memory fields (including strict secret detection) BEFORE acquiring lock or persisting.
    let clean_summary = match req.summary {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                if trimmed.len() > MAX_SUMMARY_BYTES {
                    return Err(GrillError::bad_request(
                        "invalid_summary",
                        format!("El resumen supera el maximo de {MAX_SUMMARY_BYTES} bytes."),
                    ));
                }
                check_no_secret("summary", trimmed, redactor)?;
                Some(trimmed.to_owned())
            }
        }
        None => None,
    };

    let custom_title = match req.memory_title {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                check_no_secret("memory_title", trimmed, redactor)?;
                Some(truncate_utf8_chars(trimmed, MAX_MEMORY_TITLE_CHARS))
            }
        }
        None => None,
    };

    let mut clean_tags: Vec<String> = vec!["grill-me".to_owned()];
    for raw_tag in &req.memory_tags {
        let t = raw_tag.trim();
        if t.is_empty() {
            continue;
        }
        check_no_secret("memory_tags", t, redactor)?;
        let norm = t.to_ascii_lowercase();
        if !clean_tags.contains(&norm) {
            clean_tags.push(norm);
        }
    }

    // Strict lock ordering: acquire `grill_lock` FIRST, then call `memory::create_memory_entry`
    // (which acquires `memory_lock`). Never reverse this order.
    let _guard = grill_lock().lock().expect("grill lock");
    let mut session = load_session_from_disk(paths, &hash, session_id)?;
    if session.status != GrillSessionStatus::Active {
        return Err(GrillError::conflict(
            "already_closed",
            format!(
                "La sesion /grill-me '{}' ya fue cerrada ({}).",
                session.id,
                session.status.as_str()
            ),
        ));
    }

    session.status = target_status;
    session.summary = clean_summary;
    session.updated_at = Utc::now();

    if req.promote_to_memory && target_status == GrillSessionStatus::Completed {
        let title = custom_title.unwrap_or_else(|| {
            truncate_utf8_chars(&format!("Grill: {}", session.goal), MAX_MEMORY_TITLE_CHARS)
        });
        let content = build_memory_content_from_session(&session);
        let kind = req.memory_kind.unwrap_or(MemoryKind::Decision);
        let created = create_memory_entry(
            paths,
            CreateMemoryRequest {
                id: None,
                repo_path: session.repo_root.clone(),
                kind,
                title,
                content,
                tags: clean_tags,
                pinned: req.memory_pinned,
                source: Some("grill_me".to_owned()),
            },
            redactor,
        )?;
        session.promoted_memory_ids.push(created.entry.id);
    }

    save_session_to_disk(paths, &session)?;
    let promoted_memory_ids = session.promoted_memory_ids.clone();
    Ok(CompleteGrillResponse {
        ok: true,
        session,
        promoted_memory_ids,
    })
}

/// Build a deterministic, byte-bounded UTF-8-safe Markdown prompt pack containing
/// the session's immutable `frozen_profile`, goal, answered `/grill-me` decisions, and summary.
pub fn build_grill_prompt_pack(
    paths: &AppPaths,
    session_id: &str,
    req: GrillPromptPackRequest,
) -> Result<GrillPromptPackResponse, GrillError> {
    let (hash, _) = resolve_project_ref(req.repo_path.as_deref(), req.project_hash.as_deref())?;
    let max_bytes = req
        .max_bytes
        .unwrap_or(DEFAULT_PROMPT_PACK_MAX_BYTES)
        .clamp(MIN_PROMPT_PACK_MAX_BYTES, MAX_PROMPT_PACK_MAX_BYTES);

    let session = {
        let _guard = grill_lock().lock().expect("grill lock");
        load_session_from_disk(paths, &hash, session_id)?
    };

    const TRUNC_SUFFIX: &str = "...\n";
    let mut out = String::new();
    let mut truncated = false;
    let mut rules_included = 0usize;
    let mut decisions_included = 0usize;

    let append_bounded = |buf: &mut String, piece: &str, truncated_flag: &mut bool| -> bool {
        if buf.len() + piece.len() <= max_bytes {
            buf.push_str(piece);
            return true;
        }
        *truncated_flag = true;
        let remaining = max_bytes.saturating_sub(buf.len());
        if remaining > TRUNC_SUFFIX.len() {
            let (clipped, _) = truncate_utf8_bytes_with_suffix(piece, remaining, TRUNC_SUFFIX);
            buf.push_str(&clipped);
        }
        false
    };

    let header = format!(
        "# Perfil y decisiones /grill-me\n- Sesion: {}\n- Modo: {} | Estado: {}\n\n## Objetivo\n{}\n",
        session.id,
        session.mode.as_str(),
        session.status.as_str(),
        session.goal
    );
    if !append_bounded(&mut out, &header, &mut truncated) {
        let bytes = out.len();
        return Ok(GrillPromptPackResponse {
            ok: true,
            project_hash: session.project_hash,
            session_id: session.id,
            max_bytes,
            bytes,
            truncated,
            rules_included,
            decisions_included,
            markdown: out,
        });
    }

    if !session.frozen_profile.is_empty() {
        if append_bounded(&mut out, "\n## Reglas congeladas de sesion\n", &mut truncated) {
            for (idx, rule) in session.frozen_profile.iter().enumerate() {
                let line = format!("{}. {rule}\n", idx + 1);
                if append_bounded(&mut out, &line, &mut truncated) {
                    rules_included += 1;
                } else {
                    break;
                }
            }
        }
    }

    if !truncated {
        let answered: Vec<&GrillQaTurn> = session
            .qa_log
            .iter()
            .filter(|t| t.answer.is_some())
            .collect();
        if !answered.is_empty()
            && append_bounded(&mut out, "\n## Decisiones (/grill-me)\n", &mut truncated)
        {
            for turn in answered {
                let ans = turn.answer.as_deref().unwrap_or_default();
                let block = format!(
                    "- **P{}:** {}\n  **R:** {}\n",
                    turn.index, turn.question, ans
                );
                if append_bounded(&mut out, &block, &mut truncated) {
                    decisions_included += 1;
                } else {
                    break;
                }
            }
        }
    }

    if !truncated
        && let Some(sum) = session.summary.as_deref().filter(|s| !s.is_empty())
    {
        let block = format!("\n## Resumen\n{sum}\n");
        let _ = append_bounded(&mut out, &block, &mut truncated);
    }

    debug_assert!(out.len() <= max_bytes);
    let bytes = out.len();
    Ok(GrillPromptPackResponse {
        ok: true,
        project_hash: session.project_hash,
        session_id: session.id,
        max_bytes,
        bytes,
        truncated,
        rules_included,
        decisions_included,
        markdown: out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{ListMemoryFilter, list_memory};

    fn test_paths(tag: &str) -> AppPaths {
        let base = std::env::temp_dir().join(format!(
            "arccode-grill-unit-{tag}-{}",
            Uuid::new_v4().simple()
        ));
        let paths = AppPaths::from_arcapp_home(base);
        paths.ensure_dirs().expect("ensure dirs");
        paths
    }

    #[test]
    fn session_id_validation_and_non_ascii_fallback() {
        assert!(validate_session_id("auth-flow-v1").is_ok());
        assert!(validate_session_id("../escape").is_err());
        assert!(validate_session_id("con").is_err());
        assert!(validate_session_id("sessions").is_err());
        assert!(validate_session_id("-leading").is_err());

        let fallback = generate_session_id("日本語 🦊 ¡¿?!");
        assert!(fallback.starts_with("grill-"));
        assert!(validate_session_id(&fallback).is_ok());
    }

    #[test]
    fn grill_enforces_one_question_at_a_time_frozen_profile_and_secret_blocking() {
        let paths = test_paths("rules");
        let redactor = SecretRedactor::new();

        // Secret blocked on creation
        let err = create_grill_session(
            &paths,
            CreateGrillSessionRequest {
                id: None,
                repo_path: "D:\\Repos\\Demo".to_owned(),
                goal: "Configurar clave sk-1234567890abcdefghijklmnop".to_owned(),
                mode: GrillMode::Strict,
                frozen_profile: vec![],
            },
            &redactor,
        )
        .unwrap_err();
        assert_eq!(err.status, 400);
        assert_eq!(err.code, "secret_detected");

        // Create clean session with frozen profile
        let created = create_grill_session(
            &paths,
            CreateGrillSessionRequest {
                id: Some("plan-api".to_owned()),
                repo_path: "D:\\Repos\\Demo".to_owned(),
                goal: "Diseñar arquitectura de caché local".to_owned(),
                mode: GrillMode::Strict,
                frozen_profile: vec![
                    "No agregar crates nuevos".to_owned(),
                    "Mantener compatibilidad Windows".to_owned(),
                ],
            },
            &redactor,
        )
        .expect("create session");
        assert_eq!(created.session.frozen_profile.len(), 2);

        // Mutating frozen_profile via /turn is rejected
        let imm = record_grill_turn(
            &paths,
            "plan-api",
            GrillTurnRequest {
                repo_path: Some("D:\\Repos\\Demo".to_owned()),
                question: Some("¿Qué tamaño máximo?".to_owned()),
                frozen_profile: Some(serde_json::json!(["otra regla"])),
                ..Default::default()
            },
            &redactor,
        )
        .unwrap_err();
        assert_eq!(imm.status, 400);
        assert_eq!(imm.code, "frozen_profile_immutable");

        // Sending both question and answer is rejected
        let both = record_grill_turn(
            &paths,
            "plan-api",
            GrillTurnRequest {
                repo_path: Some("D:\\Repos\\Demo".to_owned()),
                question: Some("P1".to_owned()),
                answer: Some("R1".to_owned()),
                ..Default::default()
            },
            &redactor,
        )
        .unwrap_err();
        assert_eq!(both.status, 400);
        assert_eq!(both.code, "invalid_turn");

        // Ask 1st question
        let t1 = record_grill_turn(
            &paths,
            "plan-api",
            GrillTurnRequest {
                repo_path: Some("D:\\Repos\\Demo".to_owned()),
                question: Some("¿Límite en disco por proyecto?".to_owned()),
                recommended_option: Some("16 MB con LRU".to_owned()),
                ..Default::default()
            },
            &redactor,
        )
        .expect("ask q1");
        assert_eq!(t1.session.qa_log.len(), 1);
        assert!(t1.session.qa_log[0].answer.is_none());

        // Asking 2nd question while 1st is open -> 409 pending_question
        let pend = record_grill_turn(
            &paths,
            "plan-api",
            GrillTurnRequest {
                repo_path: Some("D:\\Repos\\Demo".to_owned()),
                question: Some("¿Otra pregunta?".to_owned()),
                ..Default::default()
            },
            &redactor,
        )
        .unwrap_err();
        assert_eq!(pend.status, 409);
        assert_eq!(pend.code, "pending_question");

        // Answer 1st question
        let a1 = record_grill_turn(
            &paths,
            "plan-api",
            GrillTurnRequest {
                repo_path: Some("D:\\Repos\\Demo".to_owned()),
                answer: Some("16 MB por proyecto, rotación atómica.".to_owned()),
                ..Default::default()
            },
            &redactor,
        )
        .expect("answer q1");
        assert_eq!(
            a1.session.qa_log[0].answer.as_deref(),
            Some("16 MB por proyecto, rotación atómica.")
        );

        // Secret in summary blocked before completion/promotion
        let sec_sum = complete_grill_session(
            &paths,
            "plan-api",
            CompleteGrillRequest {
                repo_path: Some("D:\\Repos\\Demo".to_owned()),
                summary: Some("Token ghp_abcdefghijklmnopqrstuvwxyz1234567890".to_owned()),
                promote_to_memory: true,
                ..Default::default()
            },
            &redactor,
        )
        .unwrap_err();
        assert_eq!(sec_sum.status, 400);
        assert_eq!(sec_sum.code, "secret_detected");

        // Complete and promote to memory.rs
        let done = complete_grill_session(
            &paths,
            "plan-api",
            CompleteGrillRequest {
                repo_path: Some("D:\\Repos\\Demo".to_owned()),
                summary: Some("Se acordó caché LRU acotada a 16 MB.".to_owned()),
                promote_to_memory: true,
                memory_pinned: true,
                ..Default::default()
            },
            &redactor,
        )
        .expect("complete session");
        assert_eq!(done.session.status, GrillSessionStatus::Completed);
        assert_eq!(done.promoted_memory_ids.len(), 1);

        // Verify entry exists in memory.rs with source == "grill_me"
        let mem = list_memory(
            &paths,
            ListMemoryFilter {
                repo_path: Some("d:/repos/demo/".to_owned()),
                ..Default::default()
            },
        )
        .expect("list memory");
        assert_eq!(mem.entries.len(), 1);
        assert_eq!(mem.entries[0].source, "grill_me");
        assert_eq!(mem.entries[0].id, done.promoted_memory_ids[0]);
        assert!(mem.entries[0].pinned);

        // Completing again -> 409 already_closed
        let again = complete_grill_session(
            &paths,
            "plan-api",
            CompleteGrillRequest {
                repo_path: Some("D:\\Repos\\Demo".to_owned()),
                ..Default::default()
            },
            &redactor,
        )
        .unwrap_err();
        assert_eq!(again.status, 409);
        assert_eq!(again.code, "already_closed");

        let _ = fs::remove_dir_all(&paths.arcapp_home);
    }

    #[test]
    fn prompt_pack_respects_multibyte_utf8_max_bytes() {
        let paths = test_paths("pack");
        let redactor = SecretRedactor::new();

        create_grill_session(
            &paths,
            CreateGrillSessionRequest {
                id: Some("pack-utf8".to_owned()),
                repo_path: "D:\\Repos\\Utf8".to_owned(),
                goal: "Diseño multilingüe 🚀 con acentos ñáéíóú".to_owned(),
                mode: GrillMode::Gentle,
                frozen_profile: vec![
                    "Preservar precisión española áéíóúñ en cada mensaje 🔒".to_owned();
                    6
                ],
            },
            &redactor,
        )
        .expect("create");
        record_grill_turn(
            &paths,
            "pack-utf8",
            GrillTurnRequest {
                repo_path: Some("D:\\Repos\\Utf8".to_owned()),
                question: Some("¿Soportar emojis 🎯 y caracteres chinos 日本語?".to_owned()),
                ..Default::default()
            },
            &redactor,
        )
        .expect("ask");
        record_grill_turn(
            &paths,
            "pack-utf8",
            GrillTurnRequest {
                repo_path: Some("D:\\Repos\\Utf8".to_owned()),
                answer: Some("Sí, truncando siempre en fronteras UTF-8 válidas 🚀✨.".repeat(8)),
                ..Default::default()
            },
            &redactor,
        )
        .expect("answer");

        let pack = build_grill_prompt_pack(
            &paths,
            "pack-utf8",
            GrillPromptPackRequest {
                repo_path: Some("D:\\Repos\\Utf8".to_owned()),
                max_bytes: Some(512),
                ..Default::default()
            },
        )
        .expect("prompt pack");
        assert_eq!(pack.max_bytes, 512);
        assert_eq!(pack.bytes, pack.markdown.len());
        assert!(pack.markdown.len() <= 512);
        assert!(pack.truncated);
        assert!(pack.markdown.contains("Reglas congeladas"));

        let _ = fs::remove_dir_all(&paths.arcapp_home);
    }
}
