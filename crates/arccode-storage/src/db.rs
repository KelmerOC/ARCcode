//! Bundled SQLite WAL + FTS5 persistence store located strictly outside user projects.

use std::fs;

use arccode_core::cir::{CirMessage, ContentBlock, Role};
use rusqlite::{Connection, OptionalExtension, params};

use crate::{AppPaths, StorageError};

/// SQLite storage handle configured with WAL journal mode and FTS5 indexing.
pub struct StorageDb {
    conn: Connection,
}

impl StorageDb {
    /// Opens or creates `data_local_dir/arccode.db` in WAL mode.
    pub fn open_external(paths: &AppPaths) -> Result<Self, StorageError> {
        fs::create_dir_all(&paths.data_local_dir)?;
        let db_path = paths.db_path();
        let conn = Connection::open(db_path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init_conn(conn)
    }

    /// Opens an ephemeral in-memory SQLite database for deterministic unit tests.
    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        Self::init_conn(conn)
    }

    fn init_conn(conn: Connection) -> Result<Self, StorageError> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "busy_timeout", 5000_i64)?;
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS threads (
                id TEXT PRIMARY KEY,
                project_key TEXT NOT NULL,
                title TEXT NOT NULL,
                work_mode TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS cir_messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                thread_id TEXT NOT NULL,
                seq INTEGER NOT NULL,
                role TEXT NOT NULL,
                blocks_json TEXT NOT NULL,
                estimated_tokens INTEGER NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0,
                FOREIGN KEY(thread_id) REFERENCES threads(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS drafts (
                thread_id TEXT PRIMARY KEY,
                content TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS memories (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                scope TEXT NOT NULL,
                topic_key TEXT NOT NULL,
                title TEXT NOT NULL,
                summary TEXT NOT NULL,
                detail TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'active',
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                UNIQUE(scope, topic_key)
            );

            CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(
                title,
                summary,
                detail,
                content='memories',
                content_rowid='id'
            );

            CREATE TRIGGER IF NOT EXISTS memories_ai AFTER INSERT ON memories BEGIN
                INSERT INTO memories_fts(rowid, title, summary, detail)
                VALUES (new.id, new.title, new.summary, new.detail);
            END;

            CREATE TRIGGER IF NOT EXISTS memories_ad AFTER DELETE ON memories BEGIN
                INSERT INTO memories_fts(memories_fts, rowid, title, summary, detail)
                VALUES ('delete', old.id, old.title, old.summary, old.detail);
            END;

            CREATE TRIGGER IF NOT EXISTS memories_au AFTER UPDATE ON memories BEGIN
                INSERT INTO memories_fts(memories_fts, rowid, title, summary, detail)
                VALUES ('delete', old.id, old.title, old.summary, old.detail);
                INSERT INTO memories_fts(rowid, title, summary, detail)
                VALUES (new.id, new.title, new.summary, new.detail);
            END;

            CREATE TABLE IF NOT EXISTS provider_catalog_meta (
                provider_id TEXT PRIMARY KEY,
                updated_at_ms INTEGER NOT NULL,
                source TEXT NOT NULL,
                last_error TEXT,
                cache_version INTEGER NOT NULL DEFAULT 1
            );

            CREATE TABLE IF NOT EXISTS provider_models_cache (
                provider_id TEXT NOT NULL,
                model_id TEXT NOT NULL,
                display_name TEXT NOT NULL,
                pricing TEXT NOT NULL,
                modality TEXT NOT NULL,
                is_auto_alias INTEGER NOT NULL DEFAULT 0,
                is_legacy_or_snapshot INTEGER NOT NULL DEFAULT 0,
                max_context_tokens INTEGER NOT NULL,
                effective_tpm_cap INTEGER,
                max_output_tokens INTEGER,
                supports_tools INTEGER NOT NULL DEFAULT 0,
                supports_json_schema INTEGER NOT NULL DEFAULT 0,
                supports_vision INTEGER NOT NULL DEFAULT 0,
                input_cost_per_m REAL NOT NULL DEFAULT 0.0,
                output_cost_per_m REAL NOT NULL DEFAULT 0.0,
                verified_free INTEGER NOT NULL DEFAULT 0,
                sort_order INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (provider_id, model_id)
            );

            CREATE TABLE IF NOT EXISTS model_paid_overrides (
                provider_id TEXT NOT NULL,
                model_id TEXT NOT NULL,
                key_fingerprint TEXT NOT NULL,
                reason TEXT NOT NULL,
                marked_at_ms INTEGER NOT NULL,
                PRIMARY KEY (provider_id, model_id, key_fingerprint)
            );

            CREATE TABLE IF NOT EXISTS model_key_verifications (
                provider_id TEXT NOT NULL,
                model_id TEXT NOT NULL,
                key_fingerprint TEXT NOT NULL,
                tier TEXT NOT NULL,
                reason TEXT,
                checked_at_ms INTEGER NOT NULL,
                PRIMARY KEY (provider_id, model_id, key_fingerprint)
            );

            CREATE TABLE IF NOT EXISTS port_leases (
                port INTEGER PRIMARY KEY,
                owner_id TEXT NOT NULL,
                pid INTEGER NOT NULL,
                acquired_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS checkpoints (
                id TEXT PRIMARY KEY,
                project_hash TEXT NOT NULL,
                agent_id TEXT NOT NULL,
                thread_id TEXT NOT NULL,
                commit_oid TEXT NOT NULL,
                cir_json TEXT NOT NULL,
                label TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            "#,
        )?;
        // Forward-compatible migrations for existing arccode.db files.
        let _ = conn.execute(
            "ALTER TABLE provider_models_cache ADD COLUMN is_legacy_or_snapshot INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE provider_catalog_meta ADD COLUMN cache_version INTEGER NOT NULL DEFAULT 1",
            [],
        );
        Ok(Self { conn })
    }

    /// Exposes the underlying SQLite connection for storage modules.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Flushes and truncates the SQLite WAL journal cleanly (used on shutdown/emergency stop).
    pub fn checkpoint_wal(&self) -> Result<(), StorageError> {
        self.conn
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }

    /// Creates or updates thread metadata.
    pub fn upsert_thread(
        &self,
        id: &str,
        project_key: &str,
        title: &str,
        work_mode: &str,
        updated_at_ms: i64,
    ) -> Result<(), StorageError> {
        self.conn.execute(
            r#"
            INSERT INTO threads (id, project_key, title, work_mode, updated_at_ms)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(id) DO UPDATE SET
                project_key = excluded.project_key,
                title = excluded.title,
                work_mode = excluded.work_mode,
                updated_at_ms = excluded.updated_at_ms
            "#,
            params![id, project_key, title, work_mode, updated_at_ms],
        )?;
        Ok(())
    }

    /// Lists saved thread IDs and titles ordered by most recent update.
    pub fn list_threads(&self) -> Result<Vec<(String, String, String)>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, work_mode FROM threads ORDER BY updated_at_ms DESC, id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    /// Appends a finalized [`CirMessage`] to `thread_id`.
    pub fn append_cir_message(
        &self,
        thread_id: &str,
        msg: &CirMessage,
    ) -> Result<(), StorageError> {
        let role_str = serde_json::to_string(&msg.role)?;
        let blocks_json = serde_json::to_string(&msg.blocks)?;
        let next_seq: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM cir_messages WHERE thread_id = ?1",
                params![thread_id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(1);

        self.conn.execute(
            r#"
            INSERT INTO cir_messages (thread_id, seq, role, blocks_json, estimated_tokens, pinned)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            "#,
            params![
                thread_id,
                next_seq,
                role_str.trim_matches('"'),
                blocks_json,
                msg.estimated_tokens as i64,
                i64::from(msg.pinned)
            ],
        )?;
        Ok(())
    }

    /// Loads ordered [`CirMessage`] records for `thread_id`.
    pub fn load_cir_messages(&self, thread_id: &str) -> Result<Vec<CirMessage>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT seq, role, blocks_json, estimated_tokens, pinned FROM cir_messages WHERE thread_id = ?1 ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map(params![thread_id], |row| {
            let seq: i64 = row.get(0)?;
            let role_raw: String = row.get(1)?;
            let blocks_raw: String = row.get(2)?;
            let est: i64 = row.get(3)?;
            let pinned: i64 = row.get(4)?;
            Ok((seq, role_raw, blocks_raw, est, pinned))
        })?;

        let mut out = Vec::new();
        for row in rows {
            let (seq, role_raw, blocks_raw, est, pinned) = row?;
            let role: Role = serde_json::from_str(&format!("\"{role_raw}\""))?;
            let blocks: Vec<ContentBlock> = serde_json::from_str(&blocks_raw)?;
            out.push(CirMessage {
                id: u64::try_from(seq).unwrap_or(0),
                role,
                blocks,
                estimated_tokens: usize::try_from(est).unwrap_or(0),
                pinned: pinned != 0,
            });
        }
        Ok(out)
    }
}
