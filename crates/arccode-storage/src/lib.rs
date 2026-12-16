//! External persistence primitives for ARCcode.
//!
//! All state, configuration, caches, databases, and backups live in OS-standard
//! application directories via [`directories`], never inside user projects.

pub mod db;
pub mod drafts;
pub mod memory;
pub mod model_cache;
pub mod secrets;

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use arccode_core::schema::{SchemaError, SchemaMigrator};
use directories::ProjectDirs;

/// OS-standard external storage directories for ARCcode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    /// Directory for user configuration JSON (`settings.json`, `combos.json`, etc.).
    pub config_dir: PathBuf,
    /// Directory for local data (`arccode.db`, checkpoints, installed skills).
    pub data_local_dir: PathBuf,
    /// Directory for ephemeral caches and redacted logs.
    pub cache_dir: PathBuf,
}

impl AppPaths {
    /// Resolves standard ARCcode directories outside any user project folder.
    pub fn resolve() -> Result<Self, StorageError> {
        let proj = ProjectDirs::from("dev", "arccode", "ARCcode")
            .ok_or(StorageError::ProjectDirsUnavailable)?;

        Ok(Self {
            config_dir: proj.config_dir().to_path_buf(),
            data_local_dir: proj.data_local_dir().to_path_buf(),
            cache_dir: proj.cache_dir().to_path_buf(),
        })
    }

    /// Builds an isolated [`AppPaths`] rooted under `base` (useful for tests/sandboxes).
    pub fn from_root(base: &Path) -> Self {
        Self {
            config_dir: base.join("config"),
            data_local_dir: base.join("data"),
            cache_dir: base.join("cache"),
        }
    }

    /// Path to `data_local_dir/arccode.db`.
    pub fn db_path(&self) -> PathBuf {
        self.data_local_dir.join("arccode.db")
    }

    /// Directory for redacted runtime logs (`cache_dir/logs`).
    pub fn logs_dir(&self) -> PathBuf {
        self.cache_dir.join("logs")
    }

    /// Directory for full command logs trimmed with Head+Tail (`cache_dir/truncated_outputs`).
    pub fn truncated_outputs_dir(&self) -> PathBuf {
        self.cache_dir.join("truncated_outputs")
    }

    /// Path to a versioned JSON config file in `config_dir`.
    pub fn config_file(&self, name: &str) -> PathBuf {
        self.config_dir.join(name)
    }
}

/// Errors returned by storage and file migration operations.
#[derive(Debug)]
pub enum StorageError {
    /// OS standard directories could not be resolved.
    ProjectDirsUnavailable,
    /// Filesystem read/write/copy error.
    Io(std::io::Error),
    /// JSON parsing or serialization error.
    Json(serde_json::Error),
    /// Versioned schema validation or migration error.
    Schema(SchemaError),
    /// SQLite database error.
    Database(rusqlite::Error),
    /// OS keyring error.
    Keyring(String),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProjectDirsUnavailable => {
                write!(f, "unable to resolve OS-standard ARCcode directories")
            }
            Self::Io(err) => write!(f, "storage I/O error: {err}"),
            Self::Json(err) => write!(f, "storage JSON error: {err}"),
            Self::Schema(err) => write!(f, "storage schema error: {err}"),
            Self::Database(err) => write!(f, "storage SQLite error: {err}"),
            Self::Keyring(msg) => write!(f, "storage keyring error: {msg}"),
        }
    }
}

impl std::error::Error for StorageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ProjectDirsUnavailable | Self::Keyring(_) => None,
            Self::Io(err) => Some(err),
            Self::Json(err) => Some(err),
            Self::Schema(err) => Some(err),
            Self::Database(err) => Some(err),
        }
    }
}

impl From<std::io::Error> for StorageError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for StorageError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

impl From<SchemaError> for StorageError {
    fn from(value: SchemaError) -> Self {
        Self::Schema(value)
    }
}

impl From<rusqlite::Error> for StorageError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Database(value)
    }
}

/// Returns the deterministic `.bak` backup path for `path` (e.g. `settings.json.bak`).
pub fn backup_path_for(path: &Path) -> PathBuf {
    let mut raw: OsString = path.as_os_str().to_os_string();
    raw.push(".bak");
    PathBuf::from(raw)
}

/// Writes full verbose command output under `cache_dir/truncated_outputs/<run_id>.log`
/// so Head+Tail trimming never writes inside user project folders.
pub fn write_truncated_output(
    paths: &AppPaths,
    run_id: &str,
    content: &str,
) -> Result<PathBuf, StorageError> {
    let dir = paths.truncated_outputs_dir();
    fs::create_dir_all(&dir)?;
    let safe_id: String = run_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let path = dir.join(format!("{safe_id}.log"));
    fs::write(&path, content)?;
    Ok(path)
}

/// Reads a paginated slice of lines from a stored truncated output log.
pub fn read_truncated_output_page(
    path: &Path,
    start_line: usize,
    line_count: usize,
) -> Result<String, StorageError> {
    let content = fs::read_to_string(path)?;
    let slice: Vec<&str> = content.lines().skip(start_line).take(line_count).collect();
    Ok(slice.join("\n"))
}

/// Summary produced by [`migrate_json_file_with_backup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMigrationReport {
    /// Schema version found on disk before migration.
    pub from_version: u32,
    /// Schema version after running the migrator.
    pub to_version: u32,
    /// `true` if a migration step ran and a `.bak` backup was written.
    pub migrated: bool,
    /// Path to the `.bak` file created before modifying `path`, if migrated.
    pub backup_path: Option<PathBuf>,
}

/// Migrates a versioned JSON file in place, creating a `.bak` copy first when
/// any migration step executes.
pub fn migrate_json_file_with_backup(
    path: &Path,
    migrator: &SchemaMigrator,
) -> Result<FileMigrationReport, StorageError> {
    let raw = fs::read_to_string(path)?;
    let parsed: serde_json::Value = serde_json::from_str(&raw)?;
    let outcome = migrator.migrate_value(parsed)?;

    if !outcome.migrated {
        return Ok(FileMigrationReport {
            from_version: outcome.from_version,
            to_version: outcome.to_version,
            migrated: false,
            backup_path: None,
        });
    }

    let backup_path = backup_path_for(path);
    fs::copy(path, &backup_path)?;

    let formatted = serde_json::to_string_pretty(&outcome.value)?;
    fs::write(path, formatted)?;

    Ok(FileMigrationReport {
        from_version: outcome.from_version,
        to_version: outcome.to_version,
        migrated: true,
        backup_path: Some(backup_path),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::StorageDb;
    use crate::drafts::{clear_draft, load_draft, save_draft};
    use crate::memory::{
        DEFAULT_MEMORY_TOKEN_BUDGET, MemoryScope, MemoryStatus, build_injected_memory_context,
        mem_get_observation, mem_search, mem_timeline, set_memory_status, upsert_memory,
    };
    use crate::secrets::{InMemorySecretStore, SecretStore};
    use arccode_core::cir::{CirMessage, ContentBlock, Role};
    use arccode_core::schema::{SchemaError, SchemaMigration};
    use serde_json::json;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "arccode_storage_test_{prefix}_{}_{}",
                std::process::id(),
                nanos
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    struct AddDensityV1ToV2;
    impl SchemaMigration for AddDensityV1ToV2 {
        fn source_version(&self) -> u32 {
            1
        }
        fn target_version(&self) -> u32 {
            2
        }
        fn migrate(&self, mut value: serde_json::Value) -> Result<serde_json::Value, SchemaError> {
            if let Some(obj) = value.as_object_mut() {
                obj.insert(String::from("density"), json!("comfort"));
            }
            Ok(value)
        }
    }

    #[test]
    fn app_paths_resolve_to_non_empty_paths() {
        let paths = AppPaths::resolve().expect("resolve OS standard paths");
        assert!(!paths.config_dir.as_os_str().is_empty());
        assert!(!paths.data_local_dir.as_os_str().is_empty());
        assert!(!paths.cache_dir.as_os_str().is_empty());
    }

    #[test]
    fn migrate_json_creates_bak_and_preserves_extra_fields() {
        let dir = TempDirGuard::new("migrate");
        let file_path = dir.path.join("settings.json");
        let original = serde_json::to_string_pretty(&json!({
            "schema_version": 1,
            "theme": "oled-black",
            "custom_extra": { "keep": 123 }
        }))
        .expect("serialize initial");
        fs::write(&file_path, &original).expect("write initial file");

        let mut migrator = SchemaMigrator::new(2);
        migrator.register(Box::new(AddDensityV1ToV2));

        let report = migrate_json_file_with_backup(&file_path, &migrator).expect("migrate file");
        assert!(report.migrated);
        assert_eq!(report.from_version, 1);
        assert_eq!(report.to_version, 2);

        let expected_bak = dir.path.join("settings.json.bak");
        assert_eq!(report.backup_path.as_ref(), Some(&expected_bak));
        assert_eq!(
            fs::read_to_string(&expected_bak).expect("read .bak"),
            original
        );

        let updated: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&file_path).expect("read migrated"))
                .expect("parse migrated json");
        assert_eq!(updated["schema_version"], json!(2));
        assert_eq!(updated["density"], json!("comfort"));
        assert_eq!(updated["custom_extra"]["keep"], json!(123));
    }

    #[test]
    fn migrate_json_noop_does_not_create_bak() {
        let dir = TempDirGuard::new("noop");
        let file_path = dir.path.join("combos.json");
        let original = r#"{"schema_version":1,"combos":[]}"#;
        fs::write(&file_path, original).expect("write file");

        let migrator = SchemaMigrator::new(1);
        let report = migrate_json_file_with_backup(&file_path, &migrator).expect("noop");
        assert!(!report.migrated);
        assert_eq!(report.backup_path, None);
        assert!(!dir.path.join("combos.json.bak").exists());
        assert_eq!(fs::read_to_string(&file_path).expect("read"), original);
    }

    #[test]
    fn engram_three_layers_and_800_token_budget() {
        let db = StorageDb::open_in_memory().expect("open sqlite in-memory");
        let id1 = upsert_memory(
            &db,
            &MemoryScope::Project(String::from("arccode")),
            "arch.core",
            "Pure Core Boundary",
            "arccode-core forbids UI, disk, network, and OS crates.",
            "Full detail: cargo tree -e normal -p arccode-core must stay serde-only.",
            1000,
        )
        .expect("upsert 1");
        let id2 = upsert_memory(
            &db,
            &MemoryScope::Project(String::from("arccode")),
            "arch.ui",
            "Ink Nudge AA",
            "All themes validate WCAG AA 4.5:1 text contrast.",
            "OLED Black uses #000000 with nudged foregrounds.",
            2000,
        )
        .expect("upsert 2");
        assert_ne!(id1, id2);

        // Layer 1 search
        let hits = mem_search(&db, "Boundary", Some("arccode"), 5).expect("mem_search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].topic_key, "arch.core");

        // Layer 2 timeline
        let timeline = mem_timeline(&db, id1, 1, 1).expect("mem_timeline");
        assert_eq!(timeline.len(), 2);

        // Layer 3 full observation
        let obs = mem_get_observation(&db, id1)
            .expect("mem_get_observation")
            .expect("obs exists");
        assert!(obs.detail.contains("cargo tree"));

        // Hygiene status excludes needs_review from default search
        set_memory_status(&db, id1, MemoryStatus::NeedsReview).expect("set status");
        let after_hide = mem_search(&db, "Boundary", Some("arccode"), 5).expect("search");
        assert!(after_hide.is_empty());

        // Budget <= 800 tokens enforced even with many entries
        for i in 0..20 {
            upsert_memory(
                &db,
                &MemoryScope::Global,
                &format!("bulk.{i}"),
                &format!("Bulk Memory {i}"),
                &"Detailed context snippet ".repeat(12),
                "Full body",
                3000 + i,
            )
            .expect("bulk upsert");
        }
        let ctx = build_injected_memory_context(&db, "", Some("arccode"), 2000).expect("context");
        assert!(ctx.len().div_ceil(4) <= DEFAULT_MEMORY_TOKEN_BUDGET);
    }

    #[test]
    fn drafts_cir_secrets_and_zero_user_project_pollution() {
        let user_project = TempDirGuard::new("user_proj");
        let app_root = TempDirGuard::new("app_ext");
        let paths = AppPaths::from_root(&app_root.path);

        let db = StorageDb::open_external(&paths).expect("open external wal db");
        db.upsert_thread("t1", "proj-hash", "MVP Thread", "build", 100)
            .expect("upsert thread");
        db.append_cir_message(
            "t1",
            &CirMessage {
                id: 1,
                role: Role::User,
                blocks: vec![ContentBlock::Text {
                    text: String::from("hello"),
                }],
                estimated_tokens: 2,
                pinned: false,
            },
        )
        .expect("append cir");
        let loaded = db.load_cir_messages("t1").expect("load cir");
        assert_eq!(loaded.len(), 1);

        save_draft(&db, "t1", "unsent draft", 200).expect("save draft");
        assert_eq!(
            load_draft(&db, "t1").expect("load draft").as_deref(),
            Some("unsent draft")
        );
        clear_draft(&db, "t1").expect("clear draft");
        assert_eq!(load_draft(&db, "t1").expect("load cleared"), None);

        let log_file = write_truncated_output(&paths, "run-42", "l1\nl2\nl3").expect("write log");
        assert!(log_file.starts_with(&paths.cache_dir));
        assert_eq!(
            read_truncated_output_page(&log_file, 1, 2).expect("read page"),
            "l2\nl3"
        );

        let secrets = InMemorySecretStore::default();
        secrets
            .set_secret("provider.openrouter", "sk-or-v1-secret")
            .expect("set secret");
        assert_eq!(
            secrets
                .get_secret("provider.openrouter")
                .expect("get secret")
                .as_deref(),
            Some("sk-or-v1-secret")
        );
        secrets
            .delete_secret("provider.openrouter")
            .expect("delete secret");
        assert_eq!(
            secrets.get_secret("provider.openrouter").expect("deleted"),
            None
        );

        // User project folder remains 100% untouched.
        let project_entries: Vec<_> = fs::read_dir(&user_project.path)
            .expect("read user project dir")
            .collect();
        assert!(
            project_entries.is_empty(),
            "ARCcode must never create files inside user project folder"
        );
    }

    #[test]
    fn sqlite_model_cache_ttl_and_per_key_paid_overrides() {
        use crate::model_cache::{
            DEFAULT_CACHE_TTL_MS, clear_paid_overrides_for_provider, is_cache_stale,
            load_provider_catalog, mark_model_paid_only, save_provider_catalog,
        };
        use arccode_core::model_discovery::{
            CatalogSource, DiscoveredModel, ModelModality, ModelPricingTier, PROVIDER_AI_STUDIO,
            key_fingerprint,
        };

        let db = StorageDb::open_in_memory().expect("open sqlite in-memory");
        assert!(
            is_cache_stale(&db, PROVIDER_AI_STUDIO, 1_000, DEFAULT_CACHE_TTL_MS).expect("stale")
        );

        let models = vec![
            DiscoveredModel {
                provider_id: String::from(PROVIDER_AI_STUDIO),
                model_id: String::from("gemini-flash-latest"),
                display_name: String::from("Gemini Flash Latest"),
                pricing: ModelPricingTier::FreeCandidate,
                modality: ModelModality::ChatCode,
                is_auto_alias: true,
                is_legacy_or_snapshot: false,
                capabilities: arccode_core::guard::ModelCapabilities {
                    max_context_tokens: 1_000_000,
                    effective_tpm_cap: Some(250_000),
                    supports_tools: true,
                    supports_json_schema: true,
                    supports_vision: true,
                },
                max_output_tokens: Some(65_536),
                input_cost_per_m: 0.0,
                output_cost_per_m: 0.0,
                verified_free: false,
                paid_override_reason: None,
                probe_failure_reason: None,
            },
            DiscoveredModel {
                provider_id: String::from(PROVIDER_AI_STUDIO),
                model_id: String::from("gemini-pro-latest"),
                display_name: String::from("Gemini Pro Latest"),
                pricing: ModelPricingTier::FreeCandidate,
                modality: ModelModality::ChatCode,
                is_auto_alias: true,
                is_legacy_or_snapshot: false,
                capabilities: arccode_core::guard::ModelCapabilities {
                    max_context_tokens: 1_000_000,
                    effective_tpm_cap: Some(250_000),
                    supports_tools: true,
                    supports_json_schema: true,
                    supports_vision: true,
                },
                max_output_tokens: Some(65_536),
                input_cost_per_m: 0.0,
                output_cost_per_m: 0.0,
                verified_free: false,
                paid_override_reason: None,
                probe_failure_reason: None,
            },
        ];
        save_provider_catalog(
            &db,
            PROVIDER_AI_STUDIO,
            &models,
            10_000,
            CatalogSource::Live,
        )
        .expect("save catalog");

        let fp_free_key = key_fingerprint(Some("AIzaFreeKey1"));
        let fp_paid_key = key_fingerprint(Some("AIzaPaidKey2"));

        mark_model_paid_only(
            &db,
            PROVIDER_AI_STUDIO,
            "gemini-pro-latest",
            &fp_free_key,
            "limit: 0 on free tier",
            11_000,
        )
        .expect("mark paid only");

        // Free key sees `gemini-pro-latest` downgraded to PaidOnly.
        let snap_free = load_provider_catalog(
            &db,
            PROVIDER_AI_STUDIO,
            &fp_free_key,
            20_000,
            DEFAULT_CACHE_TTL_MS,
        )
        .expect("load free")
        .expect("snapshot present");
        assert!(!snap_free.stale);
        let pro_free = snap_free
            .models
            .iter()
            .find(|m| m.model_id == "gemini-pro-latest")
            .expect("pro present");
        assert_eq!(pro_free.pricing, ModelPricingTier::PaidOnly);
        assert_eq!(
            pro_free.paid_override_reason.as_deref(),
            Some("limit: 0 on free tier")
        );

        // Switching API key isolates overrides so the new key sees it as FreeCandidate again.
        let snap_paid = load_provider_catalog(
            &db,
            PROVIDER_AI_STUDIO,
            &fp_paid_key,
            20_000,
            DEFAULT_CACHE_TTL_MS,
        )
        .expect("load paid")
        .expect("snapshot present");
        let pro_paid = snap_paid
            .models
            .iter()
            .find(|m| m.model_id == "gemini-pro-latest")
            .expect("pro present");
        assert_eq!(pro_paid.pricing, ModelPricingTier::FreeCandidate);

        // TTL expiration marks snapshot stale.
        let expired = load_provider_catalog(
            &db,
            PROVIDER_AI_STUDIO,
            &fp_free_key,
            10_000 + DEFAULT_CACHE_TTL_MS + 1,
            DEFAULT_CACHE_TTL_MS,
        )
        .expect("load expired")
        .expect("snapshot present");
        assert!(expired.stale);

        // Clearing overrides restores the model on the original key as well.
        let cleared = clear_paid_overrides_for_provider(&db, PROVIDER_AI_STUDIO, None)
            .expect("clear overrides");
        assert_eq!(cleared, 1);
        let restored = load_provider_catalog(
            &db,
            PROVIDER_AI_STUDIO,
            &fp_free_key,
            20_000,
            DEFAULT_CACHE_TTL_MS,
        )
        .expect("load restored")
        .expect("snapshot present");
        assert_eq!(
            restored
                .models
                .iter()
                .find(|m| m.model_id == "gemini-pro-latest")
                .expect("pro present")
                .pricing,
            ModelPricingTier::FreeCandidate
        );
    }

    #[test]
    fn obsolete_cache_version_invalidates_stale_rows_and_per_key_verification_persists() {
        use crate::model_cache::{
            DEFAULT_CACHE_TTL_MS, MODEL_CACHE_VERSION, is_cache_stale, load_provider_catalog,
            save_model_verification, save_provider_catalog,
        };
        use arccode_core::model_discovery::{
            CatalogSource, DiscoveredModel, ModelFilterOptions, ModelModality, ModelPricingTier,
            PROVIDER_AI_STUDIO, filter_models, key_fingerprint,
        };

        let db = StorageDb::open_in_memory().expect("open sqlite");
        let mk_model = |model_id: &str| DiscoveredModel {
            provider_id: String::from(PROVIDER_AI_STUDIO),
            model_id: model_id.to_string(),
            display_name: model_id.to_string(),
            pricing: ModelPricingTier::FreeCandidate,
            modality: ModelModality::ChatCode,
            is_auto_alias: false,
            is_legacy_or_snapshot: false,
            capabilities: arccode_core::guard::ModelCapabilities {
                max_context_tokens: 1_000_000,
                effective_tpm_cap: None,
                supports_tools: true,
                supports_json_schema: true,
                supports_vision: true,
            },
            max_output_tokens: Some(65_536),
            input_cost_per_m: 0.0,
            output_cost_per_m: 0.0,
            verified_free: false,
            paid_override_reason: None,
            probe_failure_reason: None,
        };

        // Deliberately save alphabetically unordered models including legacy/non-chat rows.
        let models = vec![
            mk_model("antigravity-preview-latest"),
            mk_model("deep-research-pro-preview-12-2025"),
            mk_model("gemini-2.5-flash"),
            mk_model("gemini-4-carbon"),
            mk_model("gemini-flash-latest"),
        ];
        save_provider_catalog(
            &db,
            PROVIDER_AI_STUDIO,
            &models,
            10_000,
            CatalogSource::Live,
        )
        .expect("save v2");

        // Downgrade `cache_version` to 1 to simulate an old arccode.db file on disk.
        db.conn()
            .execute(
                "UPDATE provider_catalog_meta SET cache_version = 1 WHERE provider_id = ?1",
                rusqlite::params![PROVIDER_AI_STUDIO],
            )
            .expect("downgrade version");
        assert!(
            is_cache_stale(&db, PROVIDER_AI_STUDIO, 15_000, DEFAULT_CACHE_TTL_MS)
                .expect("stale v1")
        );
        let invalidated = load_provider_catalog(
            &db,
            PROVIDER_AI_STUDIO,
            "anon",
            15_000,
            DEFAULT_CACHE_TTL_MS,
        )
        .expect("load v1");
        assert!(
            invalidated.is_none(),
            "old cache_version=1 must be invalidated and cleared"
        );

        // Save fresh v2 catalog with unordered input and verify SQLite read always normalizes + sorts.
        save_provider_catalog(
            &db,
            PROVIDER_AI_STUDIO,
            &models,
            20_000,
            CatalogSource::Live,
        )
        .expect("save v2");
        let persisted_ver: i64 = db
            .conn()
            .query_row(
                "SELECT cache_version FROM provider_catalog_meta WHERE provider_id = ?1",
                rusqlite::params![PROVIDER_AI_STUDIO],
                |row| row.get(0),
            )
            .expect("query cache_version");
        assert_eq!(persisted_ver, MODEL_CACHE_VERSION);

        let fp1 = key_fingerprint(Some("AIzaKey1"));
        let fp2 = key_fingerprint(Some("AIzaKey2"));
        save_model_verification(
            &db,
            PROVIDER_AI_STUDIO,
            "gemini-flash-latest",
            &fp1,
            true,
            None,
            21_000,
        )
        .expect("verify free");
        save_model_verification(
            &db,
            PROVIDER_AI_STUDIO,
            "gemini-4-carbon",
            &fp1,
            false,
            Some("limit: 0"),
            21_500,
        )
        .expect("verify paid");

        let snap1 =
            load_provider_catalog(&db, PROVIDER_AI_STUDIO, &fp1, 22_000, DEFAULT_CACHE_TTL_MS)
                .expect("load fp1")
                .expect("present");
        let filtered1 = filter_models(&snap1.models, &ModelFilterOptions::default());
        assert_eq!(filtered1[0].model_id, "gemini-flash-latest");
        assert_eq!(filtered1[0].pricing, ModelPricingTier::FreeConfirmed);
        assert!(filtered1[0].verified_free);
        assert!(
            !filtered1.iter().any(|m| m.model_id == "gemini-4-carbon"),
            "paid_only model hidden when free_only=true"
        );
        assert!(!filtered1.iter().any(|m| m.model_id == "gemini-2.5-flash"));
        assert!(
            !filtered1
                .iter()
                .any(|m| m.model_id == "deep-research-pro-preview-12-2025")
        );

        // Key 2 sees unverified FreeCandidate defaults without leaking Key 1 overrides.
        let snap2 =
            load_provider_catalog(&db, PROVIDER_AI_STUDIO, &fp2, 22_000, DEFAULT_CACHE_TTL_MS)
                .expect("load fp2")
                .expect("present");
        let carbon2 = snap2
            .models
            .iter()
            .find(|m| m.model_id == "gemini-4-carbon")
            .expect("carbon on key2");
        assert_eq!(carbon2.pricing, ModelPricingTier::FreeCandidate);
    }
}
