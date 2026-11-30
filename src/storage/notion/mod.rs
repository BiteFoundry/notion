//! Workspace-scoped Notion SQLite CRUD + FTS5 search with Korean `<3` char `LIKE` fallback.

mod block_reads;
mod blocks;
mod comments;
mod detail;
mod pages;
mod search;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

use crate::models::{
    NotionComment, NotionDatabase, NotionPage, NotionPropertySchema, NotionPropertyValue,
};

pub(crate) enum CachedComments {
    NotFetched,
    Failed(String),
    Complete(Vec<NotionComment>),
    Partial(Vec<NotionComment>),
}

pub(crate) struct CommentsSummary {
    /// "cached" | "partial" | "failed" | "not_fetched"
    pub state: &'static str,
    pub count: Option<usize>,
    pub error: Option<String>,
}

fn cacheable_synced_edited_time(last_edited_time: Option<&str>) -> Option<&str> {
    let ts = last_edited_time?.trim();
    if ts.is_empty() {
        return None;
    }
    if let Ok(edited) = chrono::DateTime::parse_from_rfc3339(ts) {
        let age_secs = chrono::Utc::now()
            .signed_duration_since(edited.with_timezone(&chrono::Utc))
            .num_seconds()
            .abs();
        if age_secs <= 90 {
            return None;
        }
    }
    Some(ts)
}

#[inline]
fn page_fts_rowid(page_rowid: i64) -> i64 {
    page_rowid.saturating_mul(2)
}

#[inline]
fn database_fts_rowid(db_rowid: i64) -> i64 {
    db_rowid.saturating_mul(2).saturating_add(1)
}

fn delete_fts_rowid(tx: &Connection, fts_rowid: i64) -> Result<()> {
    tx.prepare_cached("DELETE FROM pages_fts WHERE rowid = ?1")?
        .execute(params![fts_rowid])?;
    Ok(())
}

fn get_page(conn: &Connection, workspace_id: &str, page_id: &str) -> Result<Option<NotionPage>> {
    conn.prepare_cached(
        "SELECT id, workspace_id, parent_type, parent_id, title, icon, cover_url, url,
                archived, is_favorite, properties_json, plain_text, created_time, last_edited_time, synced_at,
                created_by, last_edited_by
         FROM pages WHERE workspace_id = ?1 AND id = ?2",
    )?
    .query_row(params![workspace_id, page_id], map_page_row)
    .optional()
    .map_err(Into::into)
}

fn detail_sync_marker(
    conn: &Connection,
    workspace_id: &str,
    page_id: &str,
) -> Result<Option<String>> {
    let ts: Option<String> = conn
        .prepare_cached(
            "SELECT detail_synced_edited_time FROM pages WHERE workspace_id = ?1 AND id = ?2",
        )?
        .query_row(params![workspace_id, page_id], |r| {
            r.get::<_, Option<String>>(0)
        })
        .optional()?
        .flatten()
        .filter(|s| !s.trim().is_empty());
    Ok(ts)
}

#[allow(clippy::too_many_arguments)]
fn refresh_fts_row(
    tx: &Connection,
    fts_rowid: i64,
    page_id: &str,
    workspace_id: &str,
    item_type: &str,
    title: &str,
    plain_text: &str,
    properties_summary: &str,
) -> Result<()> {
    delete_fts_rowid(tx, fts_rowid)?;
    tx.prepare_cached(
        "INSERT INTO pages_fts (rowid, page_id, workspace_id, item_type, title, plain_text, properties_summary)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        fts_rowid,
        page_id,
        workspace_id,
        item_type,
        title,
        plain_text,
        properties_summary
    ])?;
    Ok(())
}

fn map_page_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<NotionPage> {
    let props_json: String = r.get(10)?;
    let properties: BTreeMap<String, NotionPropertyValue> =
        serde_json::from_str(&props_json).unwrap_or_default();
    Ok(NotionPage {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        parent_type: r.get(2)?,
        parent_id: r.get(3)?,
        title: r.get(4)?,
        icon: r.get(5)?,
        cover_url: r.get(6)?,
        url: r.get(7)?,
        archived: r.get::<_, i64>(8)? != 0,
        is_favorite: r.get::<_, i64>(9)? != 0,
        properties,
        plain_text: r.get(11)?,
        created_time: r.get(12)?,
        last_edited_time: r.get(13)?,
        synced_at: r.get(14)?,
        created_by: r.get(15)?,
        last_edited_by: r.get(16)?,
    })
}

fn map_database_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<NotionDatabase> {
    let schema_json: String = r.get(7)?;
    let schema: BTreeMap<String, NotionPropertySchema> =
        serde_json::from_str(&schema_json).unwrap_or_default();
    Ok(NotionDatabase {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        parent_type: r.get(2)?,
        parent_id: r.get(3)?,
        title: r.get(4)?,
        icon: r.get(5)?,
        description: r.get(6)?,
        schema,
        url: r.get(8)?,
        archived: r.get::<_, i64>(9)? != 0,
        is_favorite: r.get::<_, i64>(10)? != 0,
        last_edited_time: r.get(11)?,
        synced_at: r.get(12)?,
    })
}
