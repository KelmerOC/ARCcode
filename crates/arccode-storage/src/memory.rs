//! 3-layer Engram-style persistent memory over SQLite FTS5 (`<= 800` tokens injected).

use rusqlite::params;

use crate::StorageError;
use crate::db::StorageDb;

/// Default hard budget for memory context injected into prompts.
pub const DEFAULT_MEMORY_TOKEN_BUDGET: usize = 800;

/// Scope separating global user preferences from per-project knowledge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryScope {
    Global,
    Project(String),
}

impl MemoryScope {
    fn as_db_str(&self) -> String {
        match self {
            Self::Global => String::from("global"),
            Self::Project(id) => format!("project:{id}"),
        }
    }

    fn from_db_str(raw: &str) -> Self {
        if let Some(id) = raw.strip_prefix("project:") {
            Self::Project(id.to_string())
        } else {
            Self::Global
        }
    }
}

/// Hygiene status allowing stale memories to be flagged or reviewed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryStatus {
    Active,
    NeedsReview,
}

impl MemoryStatus {
    fn as_db_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::NeedsReview => "needs_review",
        }
    }

    fn from_db_str(raw: &str) -> Self {
        match raw {
            "needs_review" => Self::NeedsReview,
            _ => Self::Active,
        }
    }
}

/// Layer 1 compact search hit (~100 tokens/item: ID + topic_key + title + snippet).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemorySearchHit {
    pub id: i64,
    pub scope: MemoryScope,
    pub topic_key: String,
    pub title: String,
    pub snippet: String,
    pub status: MemoryStatus,
    pub updated_at_ms: i64,
}

/// Layer 2/3 full observation record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryObservation {
    pub id: i64,
    pub scope: MemoryScope,
    pub topic_key: String,
    pub title: String,
    pub summary: String,
    pub detail: String,
    pub status: MemoryStatus,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Inserts or updates a memory entry keyed by `(scope, topic_key)` (Engram upsert).
pub fn upsert_memory(
    db: &StorageDb,
    scope: &MemoryScope,
    topic_key: &str,
    title: &str,
    summary: &str,
    detail: &str,
    now_ms: i64,
) -> Result<i64, StorageError> {
    let scope_str = scope.as_db_str();
    db.conn().execute(
        r#"
        INSERT INTO memories (scope, topic_key, title, summary, detail, status, created_at_ms, updated_at_ms)
        VALUES (?1, ?2, ?3, ?4, ?5, 'active', ?6, ?6)
        ON CONFLICT(scope, topic_key) DO UPDATE SET
            title = excluded.title,
            summary = excluded.summary,
            detail = excluded.detail,
            status = 'active',
            updated_at_ms = excluded.updated_at_ms
        "#,
        params![scope_str, topic_key, title, summary, detail, now_ms],
    )?;

    let id: i64 = db.conn().query_row(
        "SELECT id FROM memories WHERE scope = ?1 AND topic_key = ?2",
        params![scope_str, topic_key],
        |row| row.get(0),
    )?;
    Ok(id)
}

/// Updates hygiene status (`active` vs `needs_review`).
pub fn set_memory_status(
    db: &StorageDb,
    id: i64,
    status: MemoryStatus,
) -> Result<(), StorageError> {
    db.conn().execute(
        "UPDATE memories SET status = ?1 WHERE id = ?2",
        params![status.as_db_str(), id],
    )?;
    Ok(())
}

/// Deletes a memory observation cleanly.
pub fn delete_memory(db: &StorageDb, id: i64) -> Result<(), StorageError> {
    db.conn()
        .execute("DELETE FROM memories WHERE id = ?1", params![id])?;
    Ok(())
}

/// Layer 1 (`mem_search`): lightweight FTS5 search returning compact snippets.
pub fn mem_search(
    db: &StorageDb,
    query: &str,
    project_id: Option<&str>,
    limit: usize,
) -> Result<Vec<MemorySearchHit>, StorageError> {
    let project_scope = project_id
        .map(|p| format!("project:{p}"))
        .unwrap_or_else(|| String::from("global"));

    let fts_terms: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{w}\"*"))
        .collect();

    if fts_terms.is_empty() {
        let mut stmt = db.conn().prepare(
            r#"
            SELECT id, scope, topic_key, title, summary, status, updated_at_ms
            FROM memories
            WHERE status = 'active' AND (scope = 'global' OR scope = ?1)
            ORDER BY updated_at_ms DESC, id DESC
            LIMIT ?2
            "#,
        )?;
        let rows = stmt.query_map(params![project_scope, limit as i64], map_hit_row)?;
        return collect_rows(rows);
    }

    let match_expr = fts_terms.join(" OR ");
    let mut stmt = db.conn().prepare(
        r#"
        SELECT m.id, m.scope, m.topic_key, m.title, m.summary, m.status, m.updated_at_ms
        FROM memories_fts
        JOIN memories m ON memories_fts.rowid = m.id
        WHERE memories_fts MATCH ?1
          AND m.status = 'active'
          AND (m.scope = 'global' OR m.scope = ?2)
        ORDER BY bm25(memories_fts), m.updated_at_ms DESC
        LIMIT ?3
        "#,
    )?;
    let rows = stmt.query_map(
        params![match_expr, project_scope, limit as i64],
        map_hit_row,
    )?;
    collect_rows(rows)
}

/// Layer 2 (`mem_timeline`): chronological context window around an anchor memory ID.
pub fn mem_timeline(
    db: &StorageDb,
    anchor_id: i64,
    before: usize,
    after: usize,
) -> Result<Vec<MemorySearchHit>, StorageError> {
    let Some(anchor) = mem_get_observation(db, anchor_id)? else {
        return Ok(Vec::new());
    };
    let scope_str = anchor.scope.as_db_str();

    let mut stmt_before = db.conn().prepare(
        r#"
        SELECT id, scope, topic_key, title, summary, status, updated_at_ms
        FROM memories
        WHERE scope = ?1 AND id < ?2
        ORDER BY id DESC
        LIMIT ?3
        "#,
    )?;
    let mut older = collect_rows(
        stmt_before.query_map(params![scope_str, anchor_id, before as i64], map_hit_row)?,
    )?;
    older.reverse();

    older.push(MemorySearchHit {
        id: anchor.id,
        scope: anchor.scope.clone(),
        topic_key: anchor.topic_key,
        title: anchor.title,
        snippet: anchor.summary,
        status: anchor.status,
        updated_at_ms: anchor.updated_at_ms,
    });

    let mut stmt_after = db.conn().prepare(
        r#"
        SELECT id, scope, topic_key, title, summary, status, updated_at_ms
        FROM memories
        WHERE scope = ?1 AND id > ?2
        ORDER BY id ASC
        LIMIT ?3
        "#,
    )?;
    let newer = collect_rows(
        stmt_after.query_map(params![scope_str, anchor_id, after as i64], map_hit_row)?,
    )?;
    older.extend(newer);
    Ok(older)
}

/// Layer 3 (`mem_get_observation`): fetches full detail for a specific memory ID.
pub fn mem_get_observation(
    db: &StorageDb,
    id: i64,
) -> Result<Option<MemoryObservation>, StorageError> {
    let mut stmt = db.conn().prepare(
        r#"
        SELECT id, scope, topic_key, title, summary, detail, status, created_at_ms, updated_at_ms
        FROM memories
        WHERE id = ?1
        "#,
    )?;
    let mut rows = stmt.query_map(params![id], |row| {
        let scope_raw: String = row.get(1)?;
        let status_raw: String = row.get(6)?;
        Ok(MemoryObservation {
            id: row.get(0)?,
            scope: MemoryScope::from_db_str(&scope_raw),
            topic_key: row.get(2)?,
            title: row.get(3)?,
            summary: row.get(4)?,
            detail: row.get(5)?,
            status: MemoryStatus::from_db_str(&status_raw),
            created_at_ms: row.get(7)?,
            updated_at_ms: row.get(8)?,
        })
    })?;

    match rows.next() {
        Some(Ok(obs)) => Ok(Some(obs)),
        Some(Err(err)) => Err(StorageError::Database(err)),
        None => Ok(None),
    }
}

/// Formats Layer 1 search hits into prompt context bounded by `max_tokens` (`<= 800`).
pub fn build_injected_memory_context(
    db: &StorageDb,
    query: &str,
    project_id: Option<&str>,
    max_tokens: usize,
) -> Result<String, StorageError> {
    let budget = max_tokens.min(DEFAULT_MEMORY_TOKEN_BUDGET);
    let hits = mem_search(db, query, project_id, 12)?;
    let mut out = String::new();
    let mut used_tokens = 0usize;

    for hit in hits {
        let line = format!(
            "[mem#{} {}] {}: {}\n",
            hit.id, hit.topic_key, hit.title, hit.snippet
        );
        let line_tokens = line.len().div_ceil(4).max(1);
        if used_tokens + line_tokens > budget {
            break;
        }
        out.push_str(&line);
        used_tokens += line_tokens;
    }
    Ok(out)
}

fn map_hit_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemorySearchHit> {
    let scope_raw: String = row.get(1)?;
    let summary: String = row.get(4)?;
    let status_raw: String = row.get(5)?;
    let snippet: String = summary.chars().take(180).collect();
    Ok(MemorySearchHit {
        id: row.get(0)?,
        scope: MemoryScope::from_db_str(&scope_raw),
        topic_key: row.get(2)?,
        title: row.get(3)?,
        snippet,
        status: MemoryStatus::from_db_str(&status_raw),
        updated_at_ms: row.get(6)?,
    })
}

fn collect_rows<T>(
    rows: rusqlite::MappedRows<'_, impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>>,
) -> Result<Vec<T>, StorageError> {
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}
