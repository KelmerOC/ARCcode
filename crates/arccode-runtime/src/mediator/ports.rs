//! Resource 4: Localhost port lease manager backed by SQLite `port_leases` (`EADDRINUSE` prevention).

use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use arccode_storage::StorageError;
use arccode_storage::checkpoints::{
    PortLeaseRecord, acquire_port_lease, list_active_leases, release_all_leases,
    release_leases_for_owner, release_port_lease,
};
use arccode_storage::db::StorageDb;

/// Manages unique localhost ports via `PORT=0` probing + SQLite `port_leases`.
#[derive(Clone)]
pub struct PortLeaseManager {
    db: Arc<Mutex<StorageDb>>,
}

impl PortLeaseManager {
    pub fn new(db: Arc<Mutex<StorageDb>>) -> Self {
        Self { db }
    }

    /// Reserves an unused localhost port (`127.0.0.1:0`) and records its lease in SQLite.
    pub fn acquire_ephemeral_port(&self, owner_id: &str, pid: u32) -> Result<u16, StorageError> {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        for _ in 0..16 {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let port = listener.local_addr()?.port();
            drop(listener);

            let guard = self.db.lock().expect("db lock poisoned");
            if acquire_port_lease(&guard, port, owner_id, pid, now_ms)? {
                return Ok(port);
            }
        }
        Err(StorageError::Git(String::from(
            "Unable to acquire a unique localhost port lease after 16 attempts",
        )))
    }

    /// Attempts to lease a specific port for `owner_id`. Returns `Ok(false)` if leased or busy.
    pub fn acquire_specific_port(
        &self,
        port: u16,
        owner_id: &str,
        pid: u32,
    ) -> Result<bool, StorageError> {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let guard = self.db.lock().expect("db lock poisoned");
        acquire_port_lease(&guard, port, owner_id, pid, now_ms)
    }

    /// Releases a single leased port.
    pub fn release_port(&self, port: u16) -> Result<usize, StorageError> {
        let guard = self.db.lock().expect("db lock poisoned");
        release_port_lease(&guard, port)
    }

    /// Releases all ports owned by `owner_id` (e.g. when an agent exits).
    pub fn release_owner(&self, owner_id: &str) -> Result<usize, StorageError> {
        let guard = self.db.lock().expect("db lock poisoned");
        release_leases_for_owner(&guard, owner_id)
    }

    /// Releases every active port lease (used on Emergency Stop and crash recovery).
    pub fn release_all(&self) -> Result<usize, StorageError> {
        let guard = self.db.lock().expect("db lock poisoned");
        release_all_leases(&guard)
    }

    /// Lists all active port leases in SQLite.
    pub fn list_active(&self) -> Result<Vec<PortLeaseRecord>, StorageError> {
        let guard = self.db.lock().expect("db lock poisoned");
        list_active_leases(&guard)
    }
}
