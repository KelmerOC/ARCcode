//! SQLite persistence for `port_leases` (`EADDRINUSE` mediation) and synchronized
//! `checkpoints` (CIR + Shadow Git / Worktree OID).

use rusqlite::{OptionalExtension, params};

use crate::StorageError;
use crate::db::StorageDb;

/// Active localhost port lease recorded in SQLite `port_leases`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortLeaseRecord {
    pub port: u16,
    pub owner_id: String,
    pub pid: u32,
    pub acquired_at_ms: i64,
}

/// Persisted atomic checkpoint linking a thread's CIR snapshot to a Git commit OID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointRecord {
    pub id: String,
    pub project_hash: String,
    pub agent_id: String,
    pub thread_id: String,
    pub commit_oid: String,
    pub cir_json: String,
    pub label: String,
    pub created_at_ms: i64,
}

/// Acquires `port` exclusively in SQLite `port_leases`. Returns `Ok(false)` if already leased.
pub fn acquire_port_lease(
    db: &StorageDb,
    port: u16,
    owner_id: &str,
    pid: u32,
    acquired_at_ms: i64,
) -> Result<bool, StorageError> {
    let inserted = db.conn().execute(
        r#"
        INSERT OR IGNORE INTO port_leases (port, owner_id, pid, acquired_at_ms)
        VALUES (?1, ?2, ?3, ?4)
        "#,
        params![i64::from(port), owner_id, i64::from(pid), acquired_at_ms],
    )?;
    Ok(inserted == 1)
}

/// Releases one specific port lease.
pub fn release_port_lease(db: &StorageDb, port: u16) -> Result<usize, StorageError> {
    let removed = db.conn().execute(
        "DELETE FROM port_leases WHERE port = ?1",
        params![i64::from(port)],
    )?;
    Ok(removed)
}

/// Releases all port leases owned by `owner_id` (e.g. when an agent exits).
pub fn release_leases_for_owner(db: &StorageDb, owner_id: &str) -> Result<usize, StorageError> {
    let removed = db.conn().execute(
        "DELETE FROM port_leases WHERE owner_id = ?1",
        params![owner_id],
    )?;
    Ok(removed)
}

/// Releases all active port leases (e.g. on Emergency Stop or crash recovery startup).
pub fn release_all_leases(db: &StorageDb) -> Result<usize, StorageError> {
    let removed = db.conn().execute("DELETE FROM port_leases", [])?;
    Ok(removed)
}

/// Lists all currently active port leases ordered by port.
pub fn list_active_leases(db: &StorageDb) -> Result<Vec<PortLeaseRecord>, StorageError> {
    let mut stmt = db
        .conn()
        .prepare("SELECT port, owner_id, pid, acquired_at_ms FROM port_leases ORDER BY port ASC")?;
    let rows = stmt.query_map([], |row| {
        let port: i64 = row.get(0)?;
        let owner_id: String = row.get(1)?;
        let pid: i64 = row.get(2)?;
        let acquired_at_ms: i64 = row.get(3)?;
        Ok(PortLeaseRecord {
            port: u16::try_from(port).unwrap_or(0),
            owner_id,
            pid: u32::try_from(pid).unwrap_or(0),
            acquired_at_ms,
        })
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

/// Saves or updates an atomic checkpoint record.
pub fn save_checkpoint(db: &StorageDb, cp: &CheckpointRecord) -> Result<(), StorageError> {
    db.conn().execute(
        r#"
        INSERT INTO checkpoints (id, project_hash, agent_id, thread_id, commit_oid, cir_json, label, created_at_ms)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        ON CONFLICT(id) DO UPDATE SET
            commit_oid = excluded.commit_oid,
            cir_json = excluded.cir_json,
            label = excluded.label,
            created_at_ms = excluded.created_at_ms
        "#,
        params![
            cp.id,
            cp.project_hash,
            cp.agent_id,
            cp.thread_id,
            cp.commit_oid,
            cp.cir_json,
            cp.label,
            cp.created_at_ms,
        ],
    )?;
    Ok(())
}

/// Loads one checkpoint record by ID.
pub fn load_checkpoint(
    db: &StorageDb,
    checkpoint_id: &str,
) -> Result<Option<CheckpointRecord>, StorageError> {
    let row = db
        .conn()
        .query_row(
            "SELECT id, project_hash, agent_id, thread_id, commit_oid, cir_json, label, created_at_ms FROM checkpoints WHERE id = ?1",
            params![checkpoint_id],
            |row| {
                Ok(CheckpointRecord {
                    id: row.get(0)?,
                    project_hash: row.get(1)?,
                    agent_id: row.get(2)?,
                    thread_id: row.get(3)?,
                    commit_oid: row.get(4)?,
                    cir_json: row.get(5)?,
                    label: row.get(6)?,
                    created_at_ms: row.get(7)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

/// Lists checkpoints for `thread_id` ordered chronologically.
pub fn list_checkpoints_for_thread(
    db: &StorageDb,
    thread_id: &str,
) -> Result<Vec<CheckpointRecord>, StorageError> {
    let mut stmt = db.conn().prepare(
        "SELECT id, project_hash, agent_id, thread_id, commit_oid, cir_json, label, created_at_ms FROM checkpoints WHERE thread_id = ?1 ORDER BY created_at_ms ASC, id ASC",
    )?;
    let rows = stmt.query_map(params![thread_id], |row| {
        Ok(CheckpointRecord {
            id: row.get(0)?,
            project_hash: row.get(1)?,
            agent_id: row.get(2)?,
            thread_id: row.get(3)?,
            commit_oid: row.get(4)?,
            cir_json: row.get(5)?,
            label: row.get(6)?,
            created_at_ms: row.get(7)?,
        })
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}
