//! 6-Resource Parallelism Mediator (`ADR-007`, `phase-2a.md`):
//! 1. Files (`WorktreeManager` + external `ShadowGitRepo`)
//! 2. Git `index.lock` (`GIT_Q` serialized queue)
//! 3. Packages & builds (`LockfileMutexCoordinator`)
//! 4. Localhost ports (`PortLeaseManager` backed by SQLite `port_leases`)
//! 5. Global concurrency preset (`Semaphore`)
//! 6. External user edits (`ExternalEditWatcher` pausing agent & blocking `GIT_Q`)

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use arccode_storage::AppPaths;
use arccode_storage::db::StorageDb;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub mod lockfiles;
pub mod ports;
pub mod watcher;
pub mod worktrees;

use self::lockfiles::LockfileMutexCoordinator;
use self::ports::PortLeaseManager;
use self::worktrees::WorktreeManager;

/// Unified coordinator for all 6 concurrency resources across active agents.
#[derive(Clone)]
pub struct ResourceMediator {
    pub worktrees: WorktreeManager,
    pub lockfiles: LockfileMutexCoordinator,
    pub ports: PortLeaseManager,
    global_command_slots: Arc<Semaphore>,
    paused_agents: Arc<Mutex<BTreeSet<String>>>,
}

impl ResourceMediator {
    /// Initializes the 6-resource mediator with `max_parallel_commands` from the active preset.
    pub fn new(paths: AppPaths, db: Arc<Mutex<StorageDb>>, max_parallel_commands: usize) -> Self {
        Self {
            worktrees: WorktreeManager::new(paths),
            lockfiles: LockfileMutexCoordinator::new(),
            ports: PortLeaseManager::new(db),
            global_command_slots: Arc::new(Semaphore::new(max_parallel_commands.max(1))),
            paused_agents: Arc::new(Mutex::new(BTreeSet::new())),
        }
    }

    /// Resource 5: Acquires a global preset concurrency slot.
    pub async fn acquire_command_slot(&self) -> Result<OwnedSemaphorePermit, String> {
        self.global_command_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| String::from("Global command semaphore closed"))
    }

    /// Pauses writes for `agent_id` and blocks `GIT_Q` for `edited_path` on external user edit.
    pub fn pause_on_external_edit(&self, agent_id: Option<&str>, edited_path: &Path) {
        self.worktrees.block_path_for_external_edit(edited_path);
        if let Some(id) = agent_id
            && let Ok(mut guard) = self.paused_agents.lock()
        {
            guard.insert(id.to_string());
        }
    }

    /// Returns `true` if `agent_id` is currently paused due to an external user edit.
    pub fn is_agent_paused(&self, agent_id: &str) -> bool {
        self.paused_agents
            .lock()
            .map(|g| g.contains(agent_id))
            .unwrap_or(false)
    }

    /// Resumes an agent once external edits are resolved.
    pub fn resume_agent(&self, agent_id: &str) {
        if let Ok(mut guard) = self.paused_agents.lock() {
            guard.remove(agent_id);
        }
    }

    /// Releases all active port leases and clears pause flags on Emergency Stop.
    pub fn emergency_release_all(&self) -> usize {
        if let Ok(mut guard) = self.paused_agents.lock() {
            guard.clear();
        }
        self.ports.release_all().unwrap_or(0)
    }
}
