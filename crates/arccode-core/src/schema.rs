//! Versioned JSON schema envelopes and pure forward migration primitives.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

/// Baseline JSON schema version required on all persisted ARCcode files.
pub const SCHEMA_VERSION_V1: u32 = 1;

/// Preserved unknown JSON fields for forward/backward compatibility.
pub type ExtraFields = BTreeMap<String, serde_json::Value>;

/// Standard versioned JSON document envelope (`"schema_version": 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VersionedDocument<T> {
    /// Explicit schema version tag for deterministic migrations.
    pub schema_version: u32,
    /// Typed domain payload flattened at the document root.
    #[serde(flatten)]
    pub payload: T,
    /// Unrecognized fields preserved across read/write and migration cycles.
    #[serde(flatten)]
    pub extra_fields: ExtraFields,
}

impl<T> VersionedDocument<T> {
    /// Wraps `payload` in a [`VersionedDocument`] tagged with [`SCHEMA_VERSION_V1`].
    pub fn new_v1(payload: T) -> Self {
        Self {
            schema_version: SCHEMA_VERSION_V1,
            payload,
            extra_fields: BTreeMap::new(),
        }
    }
}

/// Errors produced when validating or migrating versioned JSON documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaError {
    /// Document is missing the required `"schema_version"` field.
    MissingSchemaVersion,
    /// `"schema_version"` is present but is not a valid non-negative `u32`.
    InvalidSchemaVersionType,
    /// Document declares a newer version than this build supports.
    UnsupportedFutureVersion { found: u32, max_supported: u32 },
    /// No registered migration step advances from `from` toward `target`.
    MissingMigrationStep { from: u32, target: u32 },
    /// A migration step reported a transformation failure.
    MigrationFailed { from: u32, to: u32, reason: String },
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingSchemaVersion => {
                write!(
                    f,
                    "missing required `schema_version` field in JSON document"
                )
            }
            Self::InvalidSchemaVersionType => {
                write!(f, "`schema_version` must be an unsigned 32-bit integer")
            }
            Self::UnsupportedFutureVersion {
                found,
                max_supported,
            } => write!(
                f,
                "unsupported future schema_version {found} (max supported: {max_supported})"
            ),
            Self::MissingMigrationStep { from, target } => write!(
                f,
                "missing schema migration step from v{from} to target v{target}"
            ),
            Self::MigrationFailed { from, to, reason } => {
                write!(f, "schema migration v{from} -> v{to} failed: {reason}")
            }
        }
    }
}

impl std::error::Error for SchemaError {}

/// A pure, deterministic JSON migration step between two schema versions.
pub trait SchemaMigration: Send + Sync {
    /// Source schema version handled by this step.
    fn source_version(&self) -> u32;

    /// Resulting schema version produced by this step.
    fn target_version(&self) -> u32;

    /// Transforms the JSON value from `source_version` to `target_version`,
    /// preserving unrecognized fields.
    fn migrate(&self, value: serde_json::Value) -> Result<serde_json::Value, SchemaError>;
}

/// Result of running [`SchemaMigrator::migrate_value`].
#[derive(Debug, Clone, PartialEq)]
pub struct MigrationOutcome {
    /// Final JSON value at `to_version`.
    pub value: serde_json::Value,
    /// Original `schema_version` detected in the input document.
    pub from_version: u32,
    /// Target `schema_version` after migration.
    pub to_version: u32,
    /// `true` if one or more migration steps executed.
    pub migrated: bool,
}

/// Chains pure [`SchemaMigration`] steps up to `target_version`.
#[derive(Default)]
pub struct SchemaMigrator {
    target_version: u32,
    steps: Vec<Box<dyn SchemaMigration>>,
}

impl SchemaMigrator {
    /// Creates a migrator targeting `target_version`.
    pub fn new(target_version: u32) -> Self {
        Self {
            target_version,
            steps: Vec::new(),
        }
    }

    /// Returns the target schema version configured on this migrator.
    pub fn target_version(&self) -> u32 {
        self.target_version
    }

    /// Registers a migration step.
    pub fn register(&mut self, step: Box<dyn SchemaMigration>) {
        self.steps.push(step);
    }

    /// Validates `"schema_version"` and executes chained migrations until
    /// `target_version` is reached.
    pub fn migrate_value(
        &self,
        mut value: serde_json::Value,
    ) -> Result<MigrationOutcome, SchemaError> {
        let initial_version = extract_schema_version(&value)?;
        if initial_version > self.target_version {
            return Err(SchemaError::UnsupportedFutureVersion {
                found: initial_version,
                max_supported: self.target_version,
            });
        }

        if initial_version == self.target_version {
            return Ok(MigrationOutcome {
                value,
                from_version: initial_version,
                to_version: initial_version,
                migrated: false,
            });
        }

        let mut current = initial_version;
        while current < self.target_version {
            let step = self
                .steps
                .iter()
                .find(|s| {
                    s.source_version() == current
                        && s.target_version() > current
                        && s.target_version() <= self.target_version
                })
                .ok_or(SchemaError::MissingMigrationStep {
                    from: current,
                    target: self.target_version,
                })?;

            let next_version = step.target_version();
            value = step.migrate(value)?;
            set_schema_version(&mut value, next_version, current)?;
            current = next_version;
        }

        Ok(MigrationOutcome {
            value,
            from_version: initial_version,
            to_version: current,
            migrated: true,
        })
    }
}

fn extract_schema_version(value: &serde_json::Value) -> Result<u32, SchemaError> {
    let raw = value
        .get("schema_version")
        .ok_or(SchemaError::MissingSchemaVersion)?;
    let num = raw.as_u64().ok_or(SchemaError::InvalidSchemaVersionType)?;
    u32::try_from(num).map_err(|_| SchemaError::InvalidSchemaVersionType)
}

fn set_schema_version(
    value: &mut serde_json::Value,
    version: u32,
    from: u32,
) -> Result<(), SchemaError> {
    let obj = value
        .as_object_mut()
        .ok_or_else(|| SchemaError::MigrationFailed {
            from,
            to: version,
            reason: String::from("migrated document must remain a JSON object"),
        })?;
    obj.insert(
        String::from("schema_version"),
        serde_json::Value::from(version),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct SampleConfig {
        theme: String,
    }

    struct V1ToV2;
    impl SchemaMigration for V1ToV2 {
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

    struct V2ToV3;
    impl SchemaMigration for V2ToV3 {
        fn source_version(&self) -> u32 {
            2
        }
        fn target_version(&self) -> u32 {
            3
        }
        fn migrate(&self, mut value: serde_json::Value) -> Result<serde_json::Value, SchemaError> {
            if let Some(obj) = value.as_object_mut() {
                obj.insert(String::from("language"), json!("es"));
            }
            Ok(value)
        }
    }

    #[test]
    fn versioned_document_roundtrip_preserves_extra_fields() {
        let raw = json!({
            "schema_version": 1,
            "theme": "oled-black",
            "future_plugin_flag": true,
            "nested_extra": { "a": 42 }
        });

        let doc: VersionedDocument<SampleConfig> =
            serde_json::from_value(raw).expect("deserialize versioned document");
        assert_eq!(doc.schema_version, SCHEMA_VERSION_V1);
        assert_eq!(doc.payload.theme, "oled-black");
        assert_eq!(
            doc.extra_fields.get("future_plugin_flag"),
            Some(&json!(true))
        );

        let reserialized = serde_json::to_value(&doc).expect("reserialize versioned document");
        assert_eq!(reserialized["schema_version"], json!(1));
        assert_eq!(reserialized["theme"], json!("oled-black"));
        assert_eq!(reserialized["future_plugin_flag"], json!(true));
        assert_eq!(reserialized["nested_extra"]["a"], json!(42));
    }

    #[test]
    fn migrator_chains_steps_and_preserves_unknown_fields() {
        let mut migrator = SchemaMigrator::new(3);
        migrator.register(Box::new(V1ToV2));
        migrator.register(Box::new(V2ToV3));

        let input = json!({
            "schema_version": 1,
            "theme": "dark",
            "user_extra": "keep-me"
        });

        let outcome = migrator.migrate_value(input).expect("migration succeeds");
        assert!(outcome.migrated);
        assert_eq!(outcome.from_version, 1);
        assert_eq!(outcome.to_version, 3);
        assert_eq!(outcome.value["schema_version"], json!(3));
        assert_eq!(outcome.value["density"], json!("comfort"));
        assert_eq!(outcome.value["language"], json!("es"));
        assert_eq!(outcome.value["user_extra"], json!("keep-me"));
    }

    #[test]
    fn migrator_noop_when_already_at_target() {
        let migrator = SchemaMigrator::new(1);
        let input = json!({ "schema_version": 1, "theme": "dark" });

        let outcome = migrator
            .migrate_value(input.clone())
            .expect("noop succeeds");
        assert!(!outcome.migrated);
        assert_eq!(outcome.from_version, 1);
        assert_eq!(outcome.to_version, 1);
        assert_eq!(outcome.value, input);
    }

    #[test]
    fn migrator_rejects_missing_and_future_versions() {
        let migrator = SchemaMigrator::new(1);

        let missing = migrator.migrate_value(json!({ "theme": "dark" }));
        assert_eq!(missing, Err(SchemaError::MissingSchemaVersion));

        let future = migrator.migrate_value(json!({ "schema_version": 99 }));
        assert_eq!(
            future,
            Err(SchemaError::UnsupportedFutureVersion {
                found: 99,
                max_supported: 1
            })
        );
    }
}
