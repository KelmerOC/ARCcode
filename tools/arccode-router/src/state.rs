use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyStatus {
    Active,
    Cooldown,
    InvalidKey,
}

impl Default for KeyStatus {
    fn default() -> Self {
        Self::Active
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelProbeStatus {
    Ok,
    Timeout,
    RateLimited,
    Unavailable,
    AuthError,
    Error,
}

impl ModelProbeStatus {
    pub fn is_green(&self) -> bool {
        *self == Self::Ok
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProbedModel {
    pub id: String,
    pub name: String,
    pub status: ModelProbeStatus,
    pub status_label: String,
    pub latency_ms: Option<u64>,
    pub context_limit: Option<u64>,
    pub output_limit: Option<u64>,
    pub tools_supported: bool,
    pub reasoning_supported: bool,
    pub checked_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KeyRecord {
    pub key_id: String,
    pub label: String,
    pub fingerprint: String,
    pub credential_target: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub status: KeyStatus,
    pub cooldown_until_ms: Option<i64>,
    #[serde(default)]
    pub consecutive_429s: u32,
    pub last_error: Option<String>,
    #[serde(default)]
    pub models: Vec<ProbedModel>,
    /// Explicit per-API model selection (model ids chosen by the user for this key).
    #[serde(default)]
    pub selected_models: BTreeSet<String>,
    pub created_at: DateTime<Utc>,
}

/// Virtual key id used for the keyless local Ollama provider (no Credential Manager entry).
pub const LOCAL_OLLAMA_KEY_ID: &str = "local-ollama";

impl KeyRecord {
    /// Virtual local keys have no Credential Manager entry.
    pub fn is_virtual(&self) -> bool {
        self.credential_target.is_empty()
    }

    pub fn new_local_virtual() -> Self {
        Self {
            key_id: LOCAL_OLLAMA_KEY_ID.to_owned(),
            label: "Local (Ollama)".to_owned(),
            fingerprint: "local".to_owned(),
            credential_target: String::new(),
            enabled: true,
            status: KeyStatus::Active,
            cooldown_until_ms: None,
            consecutive_429s: 0,
            last_error: None,
            models: Vec::new(),
            selected_models: BTreeSet::new(),
            created_at: Utc::now(),
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProviderState {
    #[serde(default)]
    pub keys: Vec<KeyRecord>,
    #[serde(default)]
    pub active_index: usize,
    pub last_refreshed_at: Option<DateTime<Utc>>,
    pub catalog_error: Option<String>,
    /// True when the last catalog refresh failed because the endpoint was unreachable.
    #[serde(default)]
    pub catalog_offline: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComboRole {
    Orchestrator,
    Worker,
}

impl Default for ComboRole {
    fn default() -> Self {
        Self::Worker
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingLevel {
    Low,
    Medium,
    High,
}

impl Default for ThinkingLevel {
    fn default() -> Self {
        Self::Medium
    }
}

/// Target of a combo/orchestrator slot: `<provider>/<model>` optionally pinned to one API key.
/// Deserializes from legacy `"provider/model"` strings, legacy `{provider, model}` objects and
/// the new `{provider, key_id?, model_id}` objects. Serializes with both `model` and `model_id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelTarget {
    pub provider: String,
    pub model: String,
    pub key_id: Option<String>,
}

pub type TargetRef = ModelTarget;

#[derive(Serialize)]
struct ModelTargetOut<'a> {
    provider: &'a str,
    model: &'a str,
    model_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    key_id: Option<&'a str>,
}

impl Serialize for ModelTarget {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        ModelTargetOut {
            provider: &self.provider,
            model: &self.model,
            model_id: &self.model,
            key_id: self.key_id.as_deref(),
        }
        .serialize(serializer)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawModelTarget {
    Str(String),
    Obj {
        provider: String,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        model_id: Option<String>,
        #[serde(default)]
        key_id: Option<String>,
    },
}

impl<'de> Deserialize<'de> for ModelTarget {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match RawModelTarget::deserialize(deserializer)? {
            RawModelTarget::Str(s) => ModelTarget::parse(&s).map_err(serde::de::Error::custom),
            RawModelTarget::Obj {
                provider,
                model,
                model_id,
                key_id,
            } => {
                let model = model
                    .or(model_id)
                    .map(|m| m.trim().to_owned())
                    .filter(|m| !m.is_empty())
                    .ok_or_else(|| serde::de::Error::custom("Modelo vacio en target."))?;
                Ok(ModelTarget {
                    provider: crate::providers::normalize_provider_id(&provider),
                    model,
                    key_id: key_id.map(|k| k.trim().to_owned()).filter(|k| !k.is_empty()),
                })
            }
        }
    }
}

impl ModelTarget {
    #[allow(dead_code)]
    pub fn canonical(&self) -> String {
        format!("{}/{}", self.provider, self.model)
    }

    pub fn new(provider: &str, model: &str, key_id: Option<&str>) -> Self {
        Self {
            provider: provider.to_owned(),
            model: model.to_owned(),
            key_id: key_id.map(str::to_owned),
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        let Some((prov, model)) = trimmed.split_once('/') else {
            return Err(format!(
                "Formato invalido de modelo '{raw}'. Usa '<proveedor>/<modelo>'."
            ));
        };
        let norm_prov = crate::providers::normalize_provider_id(prov);
        crate::providers::find_provider(&norm_prov)?;
        let model = model.trim();
        if model.is_empty() {
            return Err(format!("Modelo vacio en '{raw}'."));
        }
        Ok(Self {
            provider: norm_prov,
            model: model.to_owned(),
            key_id: None,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ComboConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub role: ComboRole,
    #[serde(default)]
    pub models: Vec<ModelTarget>,
    #[serde(default)]
    pub thinking: ThinkingLevel,
    pub updated_at: DateTime<Utc>,
}

fn default_combo_updated() -> DateTime<Utc> {
    Utc::now()
}

/// Orchestrator entity: a pool of orchestrator targets and a pool of worker targets.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OrchestratorConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub orchestrators: Vec<TargetRef>,
    #[serde(default)]
    pub workers: Vec<TargetRef>,
    #[serde(default)]
    pub allow_shared_key: bool,
    #[serde(default)]
    pub thinking: Option<ThinkingLevel>,
    #[serde(default = "default_combo_updated")]
    pub updated_at: DateTime<Utc>,
}

/// One routed turn (or sub-task call) recorded for per-turn auditing.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TurnAuditEntry {
    pub id: String,
    pub session_id: Option<String>,
    pub subtask: Option<String>,
    pub orch_id: Option<String>,
    /// direct | combo | orchestrator | worker | worker_solo
    pub role: String,
    pub provider: String,
    pub model: String,
    pub key_id: Option<String>,
    pub masked_api: String,
    pub latency_ms: u64,
    pub queued_ms: u64,
    /// ok | error | rate_limited | context_window_too_small | missing_api
    pub status: String,
    pub http_status: u16,
    pub rotations: u64,
    pub model_fallbacks: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub timestamp_ms: i64,
}

pub const MAX_AUDIT_ENTRIES: usize = 500;

pub fn push_audit(state: &mut RouterState, entry: TurnAuditEntry) {
    state.audit.push(entry);
    if state.audit.len() > MAX_AUDIT_ENTRIES {
        let excess = state.audit.len() - MAX_AUDIT_ENTRIES;
        state.audit.drain(0..excess);
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProviderUsage {
    pub requests: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub rotations: u64,
    pub estimated_cost_usd: f64,
}

/// Per-candidate `(provider, key_id, model)` cooldown entry for timeouts, stalls, and broken SSE streams.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CandidateCooldown {
    pub cooldown_until_ms: i64,
    #[serde(default)]
    pub consecutive_failures: u32,
    #[serde(default)]
    pub last_reason: Option<String>,
}

/// Canonical lookup key for a `(provider, key_id, model)` candidate cooldown entry.
pub fn candidate_cooldown_key(provider: &str, key_id: &str, model: &str) -> String {
    format!("{provider}/{key_id}/{model}")
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UsageTotals {
    pub total_requests: u64,
    pub total_prompt_tokens: u64,
    pub total_completion_tokens: u64,
    pub total_rotations: u64,
    pub total_model_fallbacks: u64,
    #[serde(default)]
    pub by_provider: BTreeMap<String, ProviderUsage>,
    pub last_provider: Option<String>,
    pub last_model: Option<String>,
    pub last_key_slot: Option<String>,
    #[serde(default)]
    pub last_key_id: Option<String>,
    #[serde(default)]
    pub last_context_window: Option<u64>,
    #[serde(default)]
    pub last_updated_at_ms: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RouterState {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderState>,
    #[serde(default)]
    pub favorites: BTreeSet<String>,
    #[serde(default)]
    pub combos: Vec<ComboConfig>,
    #[serde(default)]
    pub usage: UsageTotals,
    #[serde(default)]
    pub orchestrators: Vec<OrchestratorConfig>,
    #[serde(default)]
    pub audit: Vec<TurnAuditEntry>,
    #[serde(default)]
    pub candidate_cooldowns: BTreeMap<String, CandidateCooldown>,
}

fn default_version() -> u32 {
    1
}

impl Default for RouterState {
    fn default() -> Self {
        Self {
            version: default_version(),
            providers: BTreeMap::new(),
            favorites: BTreeSet::new(),
            combos: Vec::new(),
            usage: UsageTotals::default(),
            orchestrators: Vec::new(),
            audit: Vec::new(),
            candidate_cooldowns: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RuntimeInfo {
    pub port: u16,
    pub pid: u32,
    pub base_url: String,
    pub started_at: DateTime<Utc>,
}

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub arcapp_home: PathBuf,
    pub arccode_config_dir: PathBuf,
    pub router_dir: PathBuf,
    pub packs_dir: PathBuf,
    pub sandboxes_dir: PathBuf,
    pub memory_dir: PathBuf,
    pub grill_dir: PathBuf,
    pub state_file: PathBuf,
    pub runtime_file: PathBuf,
    pub models_dev_cache: PathBuf,
    pub models_dev_meta: PathBuf,
    pub opencode_config_file: PathBuf,
    pub scope: String,
}

impl AppPaths {
    pub fn from_arcapp_home(arcapp_home: impl AsRef<Path>) -> Self {
        let arcapp_home = arcapp_home.as_ref().to_path_buf();
        let arccode_root = arcapp_home.join("arccode");
        let arccode_config_dir = arccode_root.join("config");
        let router_dir = arccode_root.join("router");
        let packs_dir = arccode_root.join("packs");
        let sandboxes_dir = arcapp_home.join("sandboxes");
        let memory_dir = arcapp_home.join("memory");
        let grill_dir = arcapp_home.join("grill");
        let canonical_str = arcapp_home.to_string_lossy().to_ascii_lowercase();
        let scope = fnv1a_hex(canonical_str.as_bytes());
        Self {
            state_file: router_dir.join("state.json"),
            runtime_file: router_dir.join("runtime.json"),
            models_dev_cache: router_dir.join("models-dev-cache.json"),
            models_dev_meta: router_dir.join("models-dev-meta.json"),
            opencode_config_file: arccode_config_dir.join("opencode.json"),
            arccode_config_dir,
            router_dir,
            packs_dir,
            sandboxes_dir,
            memory_dir,
            grill_dir,
            arcapp_home,
            scope,
        }
    }

    pub fn resolve_default() -> Self {
        let env_path = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let home = env_path("ARCAPP_HOME")
            .or_else(|| env_path("HERDR_APP_HOME"))
            .unwrap_or_else(|| {
                let user_home = if cfg!(windows) {
                    env_path("USERPROFILE").or_else(|| env_path("HOME"))
                } else {
                    env_path("HOME")
                }
                .unwrap_or_else(|| PathBuf::from("."));
                env_path("XDG_CONFIG_HOME")
                    .unwrap_or_else(|| user_home.join(".config"))
                    .join("arcapp")
            });
        Self::from_arcapp_home(home)
    }

    pub fn ensure_dirs(&self) -> Result<(), String> {
        fs::create_dir_all(&self.arccode_config_dir).map_err(|e| {
            format!(
                "No se pudo crear {}: {e}",
                self.arccode_config_dir.display()
            )
        })?;
        fs::create_dir_all(&self.router_dir)
            .map_err(|e| format!("No se pudo crear {}: {e}", self.router_dir.display()))?;
        fs::create_dir_all(&self.packs_dir)
            .map_err(|e| format!("No se pudo crear {}: {e}", self.packs_dir.display()))?;
        fs::create_dir_all(&self.sandboxes_dir)
            .map_err(|e| format!("No se pudo crear {}: {e}", self.sandboxes_dir.display()))?;
        fs::create_dir_all(&self.memory_dir)
            .map_err(|e| format!("No se pudo crear {}: {e}", self.memory_dir.display()))?;
        fs::create_dir_all(&self.grill_dir)
            .map_err(|e| format!("No se pudo crear {}: {e}", self.grill_dir.display()))?;
        Ok(())
    }

    pub fn load_state(&self) -> Result<RouterState, String> {
        if !self.state_file.exists() {
            return Ok(RouterState::default());
        }
        let text = fs::read_to_string(&self.state_file)
            .map_err(|e| format!("Error leyendo {}: {e}", self.state_file.display()))?;
        if text.trim().is_empty() {
            return Ok(RouterState::default());
        }
        serde_json::from_str(&text)
            .map_err(|e| format!("JSON invalido en {}: {e}", self.state_file.display()))
    }

    pub fn save_state(&self, state: &RouterState) -> Result<(), String> {
        self.ensure_dirs()?;
        let body = serde_json::to_string_pretty(state)
            .map_err(|e| format!("Error serializando estado: {e}"))?;
        write_atomic(&self.state_file, body.as_bytes())
    }

    pub fn write_runtime(&self, runtime: &RuntimeInfo) -> Result<(), String> {
        self.ensure_dirs()?;
        let body = serde_json::to_string_pretty(runtime)
            .map_err(|e| format!("Error serializando runtime: {e}"))?;
        write_atomic(&self.runtime_file, body.as_bytes())
    }

    pub fn read_runtime(&self) -> Result<Option<RuntimeInfo>, String> {
        if !self.runtime_file.exists() {
            return Ok(None);
        }
        let text = fs::read_to_string(&self.runtime_file)
            .map_err(|e| format!("Error leyendo {}: {e}", self.runtime_file.display()))?;
        let parsed = serde_json::from_str(&text)
            .map_err(|e| format!("JSON invalido en {}: {e}", self.runtime_file.display()))?;
        Ok(Some(parsed))
    }
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("No se pudo crear {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension(format!("tmp.{}", Uuid::new_v4()));
    fs::write(&tmp, bytes).map_err(|e| format!("Error escribiendo {}: {e}", tmp.display()))?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Error renombrando a {}: {e}", path.display())
    })
}

fn fnv1a_hex(data: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

pub fn slugify_combo_id(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in name.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        "combo".to_owned()
    } else {
        trimmed
    }
}

pub fn sort_models(provider_id: &str, models: &mut [ProbedModel], favorites: &BTreeSet<String>) {
    models.sort_by(|a, b| {
        let a_green = a.status.is_green();
        let b_green = b.status.is_green();
        let a_fav = favorites.contains(&format!("{provider_id}/{}", a.id));
        let b_fav = favorites.contains(&format!("{provider_id}/{}", b.id));
        b_green
            .cmp(&a_green)
            .then_with(|| {
                if a_green && b_green {
                    b_fav.cmp(&a_fav)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| {
                let la = a.latency_ms.unwrap_or(u64::MAX);
                let lb = b.latency_ms.unwrap_or(u64::MAX);
                la.cmp(&lb)
            })
            .then_with(|| a.id.cmp(&b.id))
    });
}
