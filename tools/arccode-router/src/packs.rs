//! Phase 6A: Reusable, shareable packs stored as `<arccode_dir>\packs\<pack-id>.json`.
//!
//! Packs store only logical provider/model definitions, team roles, permission mode,
//! logical skill names, and logical MCP server names. Local `key_id` bindings and API
//! secrets are strictly forbidden in pack files, exports, and imports.

use crate::orchestration::{key_is_usable, orchestrator_view, shared_key_conflicts};
use crate::providers::{find_provider, normalize_provider_id};
use crate::redact::SecretRedactor;
use crate::state::{
    AppPaths, KeyRecord, KeyStatus, ModelTarget, OrchestratorConfig, RouterState, ThinkingLevel,
    slugify_combo_id, write_atomic,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

pub const PACK_SCHEMA_VERSION: u32 = 1;
pub const MAX_PACK_ID_LEN: usize = 64;

const RESERVED_SLUGS: &[&str] = &[
    "import", "export", "apply", "list", "new", "con", "prn", "aux", "nul", "com1", "com2",
    "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5",
    "lpt6", "lpt7", "lpt8", "lpt9",
];

const FORBIDDEN_CREDENTIAL_KEYS: &[&str] = &[
    "key_id",
    "keyid",
    "api_key",
    "apikey",
    "credential_target",
    "secret",
    "secrets",
    "password",
    "access_token",
    "refresh_token",
    "private_key",
    "authorization",
];

fn default_schema_version() -> u32 {
    PACK_SCHEMA_VERSION
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    Review,
    Auto,
    Turbo,
}

impl Default for PermissionMode {
    fn default() -> Self {
        Self::Review
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackOrchestratorSlot {
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub thinking_effort: ThinkingLevel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackWorkerSlot {
    pub role: String,
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub thinking_effort: ThinkingLevel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackTeam {
    pub orchestrator: PackOrchestratorSlot,
    #[serde(default)]
    pub workers: Vec<PackWorkerSlot>,
    #[serde(default)]
    pub permission_mode: PermissionMode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pack {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub team: PackTeam,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub mcp_servers: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackSummary {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub permission_mode: PermissionMode,
    pub orchestrator_provider: String,
    pub orchestrator_model: String,
    pub worker_count: usize,
    pub skills_count: usize,
    pub mcp_servers_count: usize,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Pack {
    pub fn summary(&self) -> PackSummary {
        PackSummary {
            schema_version: self.schema_version,
            id: self.id.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            tags: self.tags.clone(),
            permission_mode: self.team.permission_mode.clone(),
            orchestrator_provider: self.team.orchestrator.provider.clone(),
            orchestrator_model: self.team.orchestrator.model.clone(),
            worker_count: self.team.workers.len(),
            skills_count: self.skills.len(),
            mcp_servers_count: self.mcp_servers.len(),
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
struct RawPackInput {
    #[serde(default = "default_schema_version")]
    schema_version: u32,
    #[serde(default)]
    id: Option<String>,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    created_at: Option<DateTime<Utc>>,
    team: PackTeam,
    #[serde(default)]
    skills: Vec<String>,
    #[serde(default)]
    mcp_servers: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingRequirement {
    /// unsupported_provider | missing_provider_key | missing_model | model_not_verified
    pub kind: String,
    pub role: String,
    pub provider: String,
    pub model: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedSlot {
    pub role: String,
    pub provider: String,
    pub model: String,
    pub thinking_effort: ThinkingLevel,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_label: Option<String>,
    pub available_keys: usize,
    /// resolved | missing_key | missing_model | model_not_verified | unsupported_provider
    pub status: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct PackEvaluation {
    pub orchestrator: ResolvedSlot,
    pub workers: Vec<ResolvedSlot>,
    pub missing_requirements: Vec<MissingRequirement>,
    pub warnings: Vec<String>,
    pub shared_key_conflicts: Vec<Value>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ApplyPackResult {
    pub ok: bool,
    pub pack_id: String,
    pub dry_run: bool,
    pub applied: bool,
    pub orchestrator_id: String,
    pub permission_mode: PermissionMode,
    pub skills: Vec<String>,
    pub mcp_servers: Vec<String>,
    pub resolution: PackEvaluation,
    pub missing_requirements: Vec<MissingRequirement>,
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orchestrator: Option<Value>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ImportPackResult {
    pub ok: bool,
    pub pack: Pack,
    pub missing_requirements: Vec<MissingRequirement>,
    pub warnings: Vec<String>,
}

/// Validates a pack slug: `[a-z0-9-]`, 1..=64 chars, no leading/trailing `-`,
/// no path traversal (`..`, `/`, `\`), and not a reserved route or Windows device name.
pub fn validate_pack_id(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("[invalid_pack_id] El id del pack no puede estar vacio.".to_owned());
    }
    if id.len() > MAX_PACK_ID_LEN {
        return Err(format!(
            "[invalid_pack_id] El id del pack supera el maximo de {MAX_PACK_ID_LEN} caracteres."
        ));
    }
    if id.contains("..") || id.contains('/') || id.contains('\\') {
        return Err(
            "[invalid_pack_id] El id del pack no puede contener '..' ni separadores de ruta."
                .to_owned(),
        );
    }
    if id.starts_with('-') || id.ends_with('-') {
        return Err(
            "[invalid_pack_id] El id del pack debe empezar y terminar con letra minuscula o digito."
                .to_owned(),
        );
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(
            "[invalid_pack_id] El id del pack solo admite caracteres [a-z0-9-].".to_owned(),
        );
    }
    if RESERVED_SLUGS.contains(&id) {
        return Err(format!(
            "[invalid_pack_id] El id '{id}' esta reservado y no puede usarse como pack."
        ));
    }
    Ok(())
}

/// Resolves `<arccode_dir>\packs\<pack-id>.json` after strict slug and boundary checks.
pub fn pack_file_path(paths: &AppPaths, id: &str) -> Result<PathBuf, String> {
    validate_pack_id(id)?;
    let file_name = format!("{id}.json");
    let candidate = paths.packs_dir.join(&file_name);
    if candidate.parent() != Some(paths.packs_dir.as_path())
        || candidate.file_name().and_then(|f| f.to_str()) != Some(file_name.as_str())
    {
        return Err("[invalid_pack_id] Ruta de pack fuera del directorio permitido.".to_owned());
    }
    Ok(candidate)
}

/// Rejects any raw JSON payload containing forbidden local/credential keys (`key_id`, `api_key`, etc.)
/// or unredacted secrets/API keys anywhere in keys or string values.
pub fn reject_secrets_and_forbidden_fields(
    value: &Value,
    redactor: &SecretRedactor,
) -> Result<(), String> {
    scan_json_value(value, "$", redactor)
}

fn scan_json_value(
    value: &Value,
    field_path: &str,
    redactor: &SecretRedactor,
) -> Result<(), String> {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let key_lower = k.trim().to_ascii_lowercase();
                if FORBIDDEN_CREDENTIAL_KEYS.contains(&key_lower.as_str()) {
                    return Err(format!(
                        "[secret_detected] Campo prohibido '{k}' en {field_path}: los packs no pueden incluir key_id ni credenciales."
                    ));
                }
                if redactor.contains_secret(k) {
                    return Err(format!(
                        "[secret_detected] Se detecto un secreto o API key en el nombre de campo bajo {field_path}."
                    ));
                }
                let child_path = format!("{field_path}.{k}");
                scan_json_value(v, &child_path, redactor)?;
            }
            Ok(())
        }
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                let child_path = format!("{field_path}[{idx}]");
                scan_json_value(item, &child_path, redactor)?;
            }
            Ok(())
        }
        Value::String(s) => {
            if redactor.contains_secret(s) {
                return Err(format!(
                    "[secret_detected] Se detecto un posible secreto o API key en '{field_path}'. Elimina cualquier credencial antes de guardar o importar."
                ));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn clean_list(items: Vec<String>, redactor: &SecretRedactor) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let cleaned = redactor.redact(item.trim());
        let trimmed = cleaned.trim().to_owned();
        if !trimmed.is_empty() && !out.contains(&trimmed) {
            out.push(trimmed);
        }
    }
    out
}

/// Runs all text fields in a `Pack` through `SecretRedactor` (defense-in-depth on save & export).
pub fn sanitize_pack(pack: &mut Pack, redactor: &SecretRedactor) {
    pack.name = redactor.redact(pack.name.trim()).trim().to_owned();
    pack.description = redactor.redact(pack.description.trim()).trim().to_owned();
    pack.tags = clean_list(std::mem::take(&mut pack.tags), redactor);
    pack.team.orchestrator.provider =
        normalize_provider_id(&redactor.redact(&pack.team.orchestrator.provider));
    pack.team.orchestrator.model = redactor
        .redact(pack.team.orchestrator.model.trim())
        .trim()
        .to_owned();
    for w in &mut pack.team.workers {
        w.role = redactor.redact(w.role.trim()).trim().to_owned();
        w.provider = normalize_provider_id(&redactor.redact(&w.provider));
        w.model = redactor.redact(w.model.trim()).trim().to_owned();
    }
    pack.skills = clean_list(std::mem::take(&mut pack.skills), redactor);
    pack.mcp_servers = clean_list(std::mem::take(&mut pack.mcp_servers), redactor);
}

fn derive_slug_from_name(name: &str) -> Result<String, String> {
    let mut slug = slugify_combo_id(name);
    if slug.len() > MAX_PACK_ID_LEN {
        slug.truncate(MAX_PACK_ID_LEN);
        slug = slug.trim_end_matches('-').to_owned();
    }
    if slug.is_empty() {
        slug = "pack".to_owned();
    } else if RESERVED_SLUGS.contains(&slug.as_str()) {
        slug = format!("pack-{slug}");
        if slug.len() > MAX_PACK_ID_LEN {
            slug.truncate(MAX_PACK_ID_LEN);
            slug = slug.trim_end_matches('-').to_owned();
        }
    }
    validate_pack_id(&slug)?;
    Ok(slug)
}

fn parse_and_validate_pack(
    paths: &AppPaths,
    raw_value: &Value,
    redactor: &SecretRedactor,
    require_explicit_id: bool,
) -> Result<Pack, String> {
    // Allow direct Pack JSON (export format) or `{ "pack": { ... } }` wrapper on import.
    let target_value = if require_explicit_id {
        if let Some(inner) = raw_value.get("pack").filter(|v| v.is_object()) {
            inner
        } else {
            raw_value
        }
    } else {
        raw_value
    };

    if !target_value.is_object() {
        return Err("[invalid_request] El cuerpo del pack debe ser un objeto JSON.".to_owned());
    }

    reject_secrets_and_forbidden_fields(raw_value, redactor)?;

    let raw: RawPackInput = serde_json::from_value(target_value.clone())
        .map_err(|e| format!("[invalid_pack] Esquema de pack invalido: {e}"))?;

    if raw.schema_version != PACK_SCHEMA_VERSION {
        return Err(format!(
            "[unsupported_schema_version] schema_version {} no soportada (esperado: {PACK_SCHEMA_VERSION}).",
            raw.schema_version
        ));
    }

    let name = raw.name.trim();
    if name.is_empty() {
        return Err("[invalid_pack] El nombre del pack no puede estar vacio.".to_owned());
    }

    let id = match raw.id {
        Some(explicit) => {
            validate_pack_id(&explicit)?;
            explicit
        }
        None => {
            if require_explicit_id {
                return Err(
                    "[invalid_pack_id] El pack importado debe incluir un campo 'id' valido."
                        .to_owned(),
                );
            }
            derive_slug_from_name(name)?
        }
    };

    let orch_provider = normalize_provider_id(&raw.team.orchestrator.provider);
    let orch_model = raw.team.orchestrator.model.trim().to_owned();
    if orch_provider.is_empty() || orch_model.is_empty() {
        return Err(
            "[invalid_pack] team.orchestrator debe indicar 'provider' y 'model' no vacios."
                .to_owned(),
        );
    }

    let mut workers = Vec::with_capacity(raw.team.workers.len());
    for (idx, w) in raw.team.workers.into_iter().enumerate() {
        let role = w.role.trim().to_owned();
        let provider = normalize_provider_id(&w.provider);
        let model = w.model.trim().to_owned();
        if role.is_empty() || provider.is_empty() || model.is_empty() {
            return Err(format!(
                "[invalid_pack] team.workers[{idx}] debe indicar 'role', 'provider' y 'model' no vacios."
            ));
        }
        workers.push(PackWorkerSlot {
            role,
            provider,
            model,
            thinking_effort: w.thinking_effort,
        });
    }

    let now = Utc::now();
    let existing_created = load_pack(paths, &id).ok().flatten().map(|p| p.created_at);
    let created_at = existing_created.or(raw.created_at).unwrap_or(now);

    let mut pack = Pack {
        schema_version: PACK_SCHEMA_VERSION,
        id,
        name: name.to_owned(),
        description: raw.description,
        tags: raw.tags,
        created_at,
        updated_at: now,
        team: PackTeam {
            orchestrator: PackOrchestratorSlot {
                provider: orch_provider,
                model: orch_model,
                thinking_effort: raw.team.orchestrator.thinking_effort,
            },
            workers,
            permission_mode: raw.team.permission_mode,
        },
        skills: raw.skills,
        mcp_servers: raw.mcp_servers,
    };

    sanitize_pack(&mut pack, redactor);
    Ok(pack)
}

pub fn save_pack(paths: &AppPaths, pack: &Pack, redactor: &SecretRedactor) -> Result<Pack, String> {
    let mut clean = pack.clone();
    validate_pack_id(&clean.id)?;
    sanitize_pack(&mut clean, redactor);
    let path = pack_file_path(paths, &clean.id)?;
    paths.ensure_dirs()?;
    let json_text = serde_json::to_string_pretty(&clean)
        .map_err(|e| format!("Error serializando pack '{}': {e}", clean.id))?;
    write_atomic(&path, json_text.as_bytes())?;
    Ok(clean)
}

pub fn load_pack(paths: &AppPaths, id: &str) -> Result<Option<Pack>, String> {
    let path = pack_file_path(paths, id)?;
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path)
        .map_err(|e| format!("Error leyendo pack '{}': {e}", path.display()))?;
    let pack: Pack = serde_json::from_str(&text)
        .map_err(|e| format!("JSON invalido en pack '{}': {e}", path.display()))?;
    Ok(Some(pack))
}

pub fn list_packs(paths: &AppPaths) -> Result<Vec<PackSummary>, String> {
    if !paths.packs_dir.exists() {
        return Ok(Vec::new());
    }
    let entries = fs::read_dir(&paths.packs_dir)
        .map_err(|e| format!("Error listando {}: {e}", paths.packs_dir.display()))?;
    let mut summaries = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if validate_pack_id(stem).is_err() {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(pack) = serde_json::from_str::<Pack>(&text) {
            summaries.push(pack.summary());
        }
    }
    summaries.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(summaries)
}

pub fn delete_pack(paths: &AppPaths, id: &str) -> Result<bool, String> {
    let path = pack_file_path(paths, id)?;
    if !path.exists() {
        return Ok(false);
    }
    fs::remove_file(&path)
        .map_err(|e| format!("Error eliminando pack '{}': {e}", path.display()))?;
    Ok(true)
}

pub fn upsert_pack_from_value(
    paths: &AppPaths,
    raw_value: &Value,
    redactor: &SecretRedactor,
) -> Result<Pack, String> {
    let pack = parse_and_validate_pack(paths, raw_value, redactor, false)?;
    save_pack(paths, &pack, redactor)
}

pub fn export_pack(
    paths: &AppPaths,
    id: &str,
    redactor: &SecretRedactor,
) -> Result<Option<Pack>, String> {
    let Some(mut pack) = load_pack(paths, id)? else {
        return Ok(None);
    };
    sanitize_pack(&mut pack, redactor);
    Ok(Some(pack))
}

pub fn import_pack_from_value(
    paths: &AppPaths,
    state: &RouterState,
    raw_value: &Value,
    redactor: &SecretRedactor,
) -> Result<ImportPackResult, String> {
    let pack = parse_and_validate_pack(paths, raw_value, redactor, true)?;
    let saved = save_pack(paths, &pack, redactor)?;
    let eval = evaluate_pack_against_state(state, &saved, Utc::now().timestamp_millis());
    Ok(ImportPackResult {
        ok: true,
        pack: saved,
        missing_requirements: eval.missing_requirements,
        warnings: eval.warnings,
    })
}

fn select_first_valid_key<'a>(
    state: &'a RouterState,
    provider_id: &str,
    now_ms: i64,
) -> (Option<&'a KeyRecord>, usize, bool) {
    let Some(pstate) = state.providers.get(provider_id) else {
        return (None, 0, false);
    };
    let usable: Vec<&KeyRecord> = pstate
        .keys
        .iter()
        .filter(|k| key_is_usable(k, now_ms))
        .collect();
    if let Some(&first) = usable.first() {
        return (Some(first), usable.len(), false);
    }
    let cooling: Vec<&KeyRecord> = pstate
        .keys
        .iter()
        .filter(|k| k.enabled && k.status != KeyStatus::InvalidKey)
        .collect();
    if let Some(&first) = cooling.first() {
        return (Some(first), cooling.len(), true);
    }
    (None, 0, false)
}

fn resolve_slot(
    state: &RouterState,
    role: &str,
    provider: &str,
    model: &str,
    thinking_effort: ThinkingLevel,
    now_ms: i64,
    missing: &mut Vec<MissingRequirement>,
    warnings: &mut Vec<String>,
) -> ResolvedSlot {
    let norm_provider = normalize_provider_id(provider);
    if let Err(reason) = find_provider(&norm_provider) {
        let msg = format!("Rol '{role}': {reason}");
        missing.push(MissingRequirement {
            kind: "unsupported_provider".to_owned(),
            role: role.to_owned(),
            provider: norm_provider.clone(),
            model: model.to_owned(),
            message: msg.clone(),
        });
        warnings.push(msg);
        return ResolvedSlot {
            role: role.to_owned(),
            provider: norm_provider,
            model: model.to_owned(),
            thinking_effort,
            key_id: None,
            key_label: None,
            available_keys: 0,
            status: "unsupported_provider".to_owned(),
        };
    }

    let (chosen, available_keys, in_cooldown) = select_first_valid_key(state, &norm_provider, now_ms);
    let Some(key_rec) = chosen else {
        let msg = format!(
            "Rol '{role}': el proveedor '{norm_provider}' no tiene ninguna API key activa configurada para '{model}'."
        );
        missing.push(MissingRequirement {
            kind: "missing_provider_key".to_owned(),
            role: role.to_owned(),
            provider: norm_provider.clone(),
            model: model.to_owned(),
            message: msg.clone(),
        });
        warnings.push(msg);
        return ResolvedSlot {
            role: role.to_owned(),
            provider: norm_provider,
            model: model.to_owned(),
            thinking_effort,
            key_id: None,
            key_label: None,
            available_keys: 0,
            status: "missing_key".to_owned(),
        };
    };

    if in_cooldown {
        warnings.push(format!(
            "Rol '{role}': la clave '{}' de '{norm_provider}' esta temporalmente en cooldown.",
            key_rec.label
        ));
    }

    let status = match key_rec.models.iter().find(|m| m.id == model) {
        Some(m) if m.status.is_green() => "resolved".to_owned(),
        Some(m) => {
            let msg = format!(
                "Rol '{role}': el modelo '{norm_provider}/{model}' no esta verificado en verde en '{}' ({}).",
                key_rec.label, m.status_label
            );
            missing.push(MissingRequirement {
                kind: "model_not_verified".to_owned(),
                role: role.to_owned(),
                provider: norm_provider.clone(),
                model: model.to_owned(),
                message: msg.clone(),
            });
            warnings.push(msg);
            "model_not_verified".to_owned()
        }
        None => {
            let msg = format!(
                "Rol '{role}': el modelo '{norm_provider}/{model}' no aparece en el catalogo actual de '{}' (refresca el proveedor o verifica disponibilidad).",
                key_rec.label
            );
            missing.push(MissingRequirement {
                kind: "missing_model".to_owned(),
                role: role.to_owned(),
                provider: norm_provider.clone(),
                model: model.to_owned(),
                message: msg.clone(),
            });
            warnings.push(msg);
            "missing_model".to_owned()
        }
    };

    ResolvedSlot {
        role: role.to_owned(),
        provider: norm_provider,
        model: model.to_owned(),
        thinking_effort,
        key_id: Some(key_rec.key_id.clone()),
        key_label: Some(key_rec.label.clone()),
        available_keys,
        status,
    }
}

fn slot_to_target(slot: &ResolvedSlot) -> ModelTarget {
    ModelTarget::new(&slot.provider, &slot.model, slot.key_id.as_deref())
}

pub fn evaluate_pack_against_state(
    state: &RouterState,
    pack: &Pack,
    now_ms: i64,
) -> PackEvaluation {
    let mut missing = Vec::new();
    let mut warnings = Vec::new();

    let orchestrator = resolve_slot(
        state,
        "orchestrator",
        &pack.team.orchestrator.provider,
        &pack.team.orchestrator.model,
        pack.team.orchestrator.thinking_effort.clone(),
        now_ms,
        &mut missing,
        &mut warnings,
    );

    let mut workers = Vec::with_capacity(pack.team.workers.len());
    for w in &pack.team.workers {
        workers.push(resolve_slot(
            state,
            &w.role,
            &w.provider,
            &w.model,
            w.thinking_effort.clone(),
            now_ms,
            &mut missing,
            &mut warnings,
        ));
    }

    let orch_targets = vec![slot_to_target(&orchestrator)];
    let worker_targets: Vec<ModelTarget> = workers.iter().map(slot_to_target).collect();
    let conflicts = shared_key_conflicts(state, &orch_targets, &worker_targets);
    if !conflicts.is_empty() {
        warnings.push(
            "Orquestador y obreros comparten al menos una API key local: se habilitara encolado secuencial (allow_shared_key)."
                .to_owned(),
        );
    }

    PackEvaluation {
        orchestrator,
        workers,
        missing_requirements: missing,
        warnings,
        shared_key_conflicts: conflicts,
    }
}

/// Applies a saved pack against `RouterState`.
/// - `dry_run = true`: computes key/model resolution, warnings, and missing requirements without mutating state.
/// - `dry_run = false`: creates or updates `OrchestratorConfig` (with `id == pack.id`) in `state.orchestrators`
///   without modifying any configured API keys.
pub fn apply_pack_to_state(
    state: &mut RouterState,
    pack: &Pack,
    dry_run: bool,
) -> ApplyPackResult {
    let now_ms = Utc::now().timestamp_millis();
    let eval = evaluate_pack_against_state(state, pack, now_ms);
    let orchestrator_id = pack.id.clone();

    let mut applied_orch_view = None;
    if !dry_run {
        let orch_targets = vec![slot_to_target(&eval.orchestrator)];
        let mut worker_targets: Vec<ModelTarget> = Vec::new();
        for w in &eval.workers {
            let target = slot_to_target(w);
            if !worker_targets.contains(&target) {
                worker_targets.push(target);
            }
        }
        let favorite = state
            .orchestrators
            .iter()
            .find(|o| o.id == orchestrator_id)
            .is_some_and(|o| o.favorite);

        let orch = OrchestratorConfig {
            id: orchestrator_id.clone(),
            name: pack.name.clone(),
            favorite,
            orchestrators: orch_targets,
            workers: worker_targets,
            allow_shared_key: !eval.shared_key_conflicts.is_empty(),
            thinking: Some(pack.team.orchestrator.thinking_effort.clone()),
            updated_at: Utc::now(),
        };

        if let Some(existing) = state
            .orchestrators
            .iter_mut()
            .find(|o| o.id == orchestrator_id)
        {
            *existing = orch.clone();
        } else {
            state.orchestrators.push(orch.clone());
        }
        applied_orch_view = Some(orchestrator_view(state, &orch, now_ms));
    }

    let missing_requirements = eval.missing_requirements.clone();
    let warnings = eval.warnings.clone();

    ApplyPackResult {
        ok: true,
        pack_id: pack.id.clone(),
        dry_run,
        applied: !dry_run,
        orchestrator_id,
        permission_mode: pack.team.permission_mode.clone(),
        skills: pack.skills.clone(),
        mcp_servers: pack.mcp_servers.clone(),
        resolution: eval,
        missing_requirements,
        warnings,
        orchestrator: applied_orch_view,
    }
}
