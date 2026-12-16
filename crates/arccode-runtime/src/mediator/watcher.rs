//! Resource 6: External user file edit detector (`notify 9.0.0` + debounce + FNV-1a 64-bit/`len`/`mtime`).
//!
//! Pauses agent writes and blocks `GIT_Q` on paths edited externally by the user in `< 1.5 s`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use arccode_core::sandbox::normalize_slash_path;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;

/// Compact file fingerprint (`FNV-1a 64-bit std` + byte length + mtime nanos).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileSignature {
    pub fnv1a_64: u64,
    pub len: u64,
    pub mtime_nanos: u128,
}

impl FileSignature {
    /// Computes signature for `path` using pure Rust `std` (zero extra crypto crates).
    pub fn compute(path: &Path) -> std::io::Result<Self> {
        let bytes = fs::read(path)?;
        let meta = fs::metadata(path)?;
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);

        let mut hash: u64 = 0xcbf29ce484222325;
        for b in &bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x100000001b3);
        }

        Ok(Self {
            fnv1a_64: hash,
            len: meta.len(),
            mtime_nanos,
        })
    }
}

/// Notification emitted when an external user edit is confirmed outside agent writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalEditNotice {
    pub path: PathBuf,
    pub normalized_path: String,
    pub signature: FileSignature,
}

/// Watches a project directory with `notify 9.0.0` + debounce + FNV-1a self-write suppression.
pub struct ExternalEditWatcher {
    _watcher: RecommendedWatcher,
    known_agent_signatures: Arc<Mutex<HashMap<String, FileSignature>>>,
}

impl ExternalEditWatcher {
    /// Starts watching `root_dir` with `debounce_ms` (500 ms recommended so detection stays `< 1.5 s`).
    pub fn start(
        root_dir: &Path,
        debounce_ms: u64,
        out_tx: mpsc::UnboundedSender<ExternalEditNotice>,
    ) -> Result<Self, String> {
        let known_agent_signatures: Arc<Mutex<HashMap<String, FileSignature>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let sigs_ref = Arc::clone(&known_agent_signatures);
        let debounce = Duration::from_millis(debounce_ms);

        let (raw_tx, mut raw_rx) = mpsc::unbounded_channel::<PathBuf>();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(ev) = res
                && matches!(
                    ev.kind,
                    EventKind::Create(_) | EventKind::Modify(_) | EventKind::Any
                )
            {
                for path in ev.paths {
                    let _ = raw_tx.send(path);
                }
            }
        })
        .map_err(|e| format!("Failed to initialize notify watcher: {e}"))?;

        watcher
            .watch(root_dir, RecursiveMode::Recursive)
            .map_err(|e| format!("Failed to watch `{}`: {e}", root_dir.display()))?;

        tokio::spawn(async move {
            let mut last_seen: HashMap<String, Instant> = HashMap::new();
            while let Some(path) = raw_rx.recv().await {
                if !path.is_file() {
                    continue;
                }
                let norm = normalize_slash_path(&path.to_string_lossy());
                if norm.contains("/.git/") || norm.ends_with("/.git") {
                    continue;
                }

                let now = Instant::now();
                if let Some(prev) = last_seen.get(&norm)
                    && now.duration_since(*prev) < debounce
                {
                    continue;
                }
                last_seen.insert(norm.clone(), now);

                // Brief settle wait so partial OS flushes complete before hashing.
                tokio::time::sleep(Duration::from_millis(60)).await;
                let Ok(sig) = FileSignature::compute(&path) else {
                    continue;
                };

                let is_self_write = sigs_ref
                    .lock()
                    .ok()
                    .and_then(|map| map.get(&norm).copied())
                    .is_some_and(|known| known == sig);

                if !is_self_write {
                    let _ = out_tx.send(ExternalEditNotice {
                        path,
                        normalized_path: norm,
                        signature: sig,
                    });
                }
            }
        });

        Ok(Self {
            _watcher: watcher,
            known_agent_signatures,
        })
    }

    /// Records the signature written by an ARCcode agent so `notify` suppresses self-echoes.
    pub fn record_agent_write(&self, path: &Path) {
        if let Ok(sig) = FileSignature::compute(path) {
            let norm = normalize_slash_path(&path.to_string_lossy());
            if let Ok(mut guard) = self.known_agent_signatures.lock() {
                guard.insert(norm, sig);
            }
        }
    }
}
