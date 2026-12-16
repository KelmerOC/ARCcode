//! Draft autosave persistence in SQLite (`every 2 s` / thread switch).

use rusqlite::{OptionalExtension, params};

use crate::StorageError;
use crate::db::StorageDb;

/// Persists or updates the unsent prompt draft for `thread_id`.
pub fn save_draft(
    db: &StorageDb,
    thread_id: &str,
    content: &str,
    now_ms: i64,
) -> Result<(), StorageError> {
    db.conn().execute(
        r#"
        INSERT INTO drafts (thread_id, content, updated_at_ms)
        VALUES (?1, ?2, ?3)
        ON CONFLICT(thread_id) DO UPDATE SET
            content = excluded.content,
            updated_at_ms = excluded.updated_at_ms
        "#,
        params![thread_id, content, now_ms],
    )?;
    Ok(())
}

/// Restores the saved draft for `thread_id`, if present.
pub fn load_draft(db: &StorageDb, thread_id: &str) -> Result<Option<String>, StorageError> {
    let content = db
        .conn()
        .query_row(
            "SELECT content FROM drafts WHERE thread_id = ?1",
            params![thread_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(content)
}

/// Removes the saved draft for `thread_id`.
pub fn clear_draft(db: &StorageDb, thread_id: &str) -> Result<(), StorageError> {
    db.conn().execute(
        "DELETE FROM drafts WHERE thread_id = ?1",
        params![thread_id],
    )?;
    Ok(())
}
