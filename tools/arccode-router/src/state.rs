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
    pub created_at: DateTime<Utc>,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelTarget {
    pub provider: String,
    pub model: String,
}

impl ModelTarget {
    #[allow(dead_code)]
    pub fn canonical(&self) -> String {
        format!("{}/{}", self.provider, self.model)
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

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProviderUsage {
    pub requests: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub rotations: u64,
    pub estimated_cost_usd: f64,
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
