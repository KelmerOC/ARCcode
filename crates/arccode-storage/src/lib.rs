//! External persistence primitives for ARCcode.
//!
//! All state, configuration, caches, and backups live in OS-standard
//! application directories via [`directories`], never inside user projects.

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
    /// Directory for local data (SQLite DB, checkpoints, installed skills).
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
        }
    }
}

impl std::error::Error for StorageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ProjectDirsUnavailable => None,
            Self::Io(err) => Some(err),
            Self::Json(err) => Some(err),
            Self::Schema(err) => Some(err),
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

/// Returns the deterministic `.bak` backup path for `path` (e.g. `settings.json.bak`).
pub fn backup_path_for(path: &Path) -> PathBuf {
    let mut raw: OsString = path.as_os_str().to_os_string();
    raw.push(".bak");
    PathBuf::from(raw)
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
}
