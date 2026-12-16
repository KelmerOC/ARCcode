//! Resource 3: Per-lockfile mutex coordinator (`Cargo.lock`, `package-lock.json`,
//! `pnpm-lock.yaml`, `uv.lock`) preventing package/build corruption under parallel agents.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};

use arccode_core::sandbox::normalize_slash_path;
use tokio::sync::{Mutex, OwnedMutexGuard};

/// Canonical lockfile categories recognized by the mediator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LockfileKind {
    CargoLock,
    PackageLockJson,
    PnpmLockYaml,
    UvLock,
}

impl LockfileKind {
    pub fn from_file_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "cargo.lock" => Some(Self::CargoLock),
            "package-lock.json" => Some(Self::PackageLockJson),
            "pnpm-lock.yaml" => Some(Self::PnpmLockYaml),
            "uv.lock" => Some(Self::UvLock),
            _ => None,
        }
    }

    pub fn canonical_filename(self) -> &'static str {
        match self {
            Self::CargoLock => "Cargo.lock",
            Self::PackageLockJson => "package-lock.json",
            Self::PnpmLockYaml => "pnpm-lock.yaml",
            Self::UvLock => "uv.lock",
        }
    }
}

/// Coordinates exclusive async mutexes per lockfile path or shared lockfile key.
#[derive(Clone, Default)]
pub struct LockfileMutexCoordinator {
    locks: Arc<StdMutex<HashMap<String, Arc<Mutex<()>>>>>,
}

impl LockfileMutexCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock_for_key(&self, key: &str) -> Arc<Mutex<()>> {
        let mut map = self.locks.lock().expect("lockfile map poisoned");
        map.entry(key.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    /// Acquires exclusive mutex for a specific lockfile path (e.g. `proj/Cargo.lock`).
    pub async fn acquire_path(&self, lockfile_path: &Path) -> OwnedMutexGuard<()> {
        let norm = normalize_slash_path(&lockfile_path.to_string_lossy()).to_ascii_lowercase();
        let mtx = self.lock_for_key(&norm);
        mtx.lock_owned().await
    }

    /// Acquires exclusive mutex for a logical `(scope_key, LockfileKind)` pair.
    pub async fn acquire_kind(&self, scope_key: &str, kind: LockfileKind) -> OwnedMutexGuard<()> {
        let key = format!(
            "{}::{}",
            normalize_slash_path(scope_key).to_ascii_lowercase(),
            kind.canonical_filename()
        );
        let mtx = self.lock_for_key(&key);
        mtx.lock_owned().await
    }
}
