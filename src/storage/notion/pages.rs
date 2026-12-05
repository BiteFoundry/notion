use std::collections::HashSet;

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

use crate::{
    models::{NotionDatabase, NotionPage, NotionPageSummary},
    storage::Storage,
};

use super::{
    database_fts_rowid, delete_fts_rowid, get_page, map_database_row, map_page_row, page_fts_rowid,
    refresh_fts_row,
};

impl Storage {
    pub fn upsert_pages(&self, pages: &[NotionPage]) -> Result<()> {
        if pages.is_empty() {
            return Ok(());
        }
        let mut conn = self.writer();
        let tx = conn.transaction()?;
        for page in pages {
            upsert_page_in_tx(&tx, page)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_page(&self, page: &NotionPage) -> Result<()> {
        let mut conn = self.writer();
        let tx = conn.transaction()?;
        upsert_page_in_tx(&tx, page)?;
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_databases(&self, dbs: &[NotionDatabase]) -> Result<()> {
        if dbs.is_empty() {
            return Ok(());
        }
        let mut conn = self.writer();
        let tx = conn.transaction()?;
        for db in dbs {
            upsert_database_in_tx(&tx, db)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_database(&self, db: &NotionDatabase) -> Result<()> {
        let mut conn = self.writer();
        let tx = conn.transaction()?;
        upsert_database_in_tx(&tx, db)?;
        tx.commit()?;
        Ok(())
    }

    /// Marks a single page as archived and removes its `pages_fts` row after authoritative
    /// confirmation from `GET /v1/pages/{id}` (archived/in_trash or HTTP 404 `object_not_found`).
    pub fn mark_page_archived(&self, workspace_id: &str, page_id: &str) -> Result<()> {
        let mut conn = self.writer();
        let tx = conn.transaction()?;
        let rowid: Option<i64> = tx
            .prepare_cached(
                "UPDATE pages SET archived = 1 WHERE workspace_id = ?1 AND id = ?2 RETURNING rowid",
            )?
            .query_row(params![workspace_id, page_id], |r| r.get(0))
            .optional()?;
        if let Some(rid) = rowid {
            delete_fts_rowid(&tx, page_fts_rowid(rid))?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Marks a single database as archived and removes its `pages_fts` row after authoritative
    /// confirmation from `GET /v1/databases/{id}` (archived/in_trash or HTTP 404 `object_not_found`).
    pub fn mark_database_archived(&self, workspace_id: &str, database_id: &str) -> Result<()> {
        let mut conn = self.writer();
        let tx = conn.transaction()?;
        let rowid: Option<i64> = tx
            .prepare_cached(
                "UPDATE databases SET archived = 1 WHERE workspace_id = ?1 AND id = ?2 RETURNING rowid",
            )?
            .query_row(params![workspace_id, database_id], |r| r.get(0))
            .optional()?;
        if let Some(rid) = rowid {
            delete_fts_rowid(&tx, database_fts_rowid(rid))?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Reconciles a complete, unfiltered database query against SQLite, marking rows absent from
    /// the remote query as archived and pruning them from `pages_fts`.
    pub fn reconcile_database_rows_archived(
        &self,
        workspace_id: &str,
        database_id: &str,
        active_row_ids: &HashSet<String>,
    ) -> Result<usize> {
        let mut conn = self.writer();
        let tx = conn.transaction()?;

        let cached_rows: Vec<(i64, String)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT rowid, id FROM pages
                 WHERE workspace_id = ?1 AND parent_type = 'database_id' AND parent_id = ?2 AND archived = 0",
            )?;
            let ids = stmt
                .query_map(params![workspace_id, database_id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?
                .filter_map(|r| r.ok())
                .collect();
            ids
        };
        let mut archived_rows = 0usize;
        {
            let mut archive_stmt =
                tx.prepare_cached("UPDATE pages SET archived = 1 WHERE rowid = ?1")?;
            let mut fts_del_stmt = tx.prepare_cached("DELETE FROM pages_fts WHERE rowid = ?1")?;
            for (page_rowid, rid) in cached_rows {
                if !active_row_ids.contains(&rid) {
                    archive_stmt.execute(params![page_rowid])?;
                    fts_del_stmt.execute(params![page_fts_rowid(page_rowid)])?;
                    archived_rows += 1;
                }
            }
        }

        tx.commit()?;
        Ok(archived_rows)
    }

    pub fn update_page_parent(
        &self,
        workspace_id: &str,
        page_id: &str,
        parent_type: &str,
        parent_id: Option<&str>,
    ) -> Result<()> {
        let conn = self.writer();
        conn.prepare_cached(
            "UPDATE pages SET parent_type = ?1, parent_id = ?2 WHERE workspace_id = ?3 AND id = ?4",
        )?
        .execute(params![parent_type, parent_id, workspace_id, page_id])?;
        Ok(())
    }

    pub fn toggle_page_favorite(&self, workspace_id: &str, page_id: &str) -> Result<bool> {
        let conn = self.writer();
        let current: bool = conn
            .prepare_cached("SELECT is_favorite FROM pages WHERE workspace_id = ?1 AND id = ?2")?
            .query_row(params![workspace_id, page_id], |r| {
                Ok(r.get::<_, i64>(0)? != 0)
            })
            .optional()?
            .unwrap_or(false);
        let next = !current;
        conn.prepare_cached(
            "UPDATE pages SET is_favorite = ?1 WHERE workspace_id = ?2 AND id = ?3",
        )?
        .execute(params![i64::from(next), workspace_id, page_id])?;
        Ok(next)
    }

    pub fn toggle_database_favorite(&self, workspace_id: &str, database_id: &str) -> Result<bool> {
        let conn = self.writer();
        let current: bool = conn
            .prepare_cached(
                "SELECT is_favorite FROM databases WHERE workspace_id = ?1 AND id = ?2",
            )?
            .query_row(params![workspace_id, database_id], |r| {
                Ok(r.get::<_, i64>(0)? != 0)
            })
            .optional()?
            .unwrap_or(false);
        let next = !current;
        conn.prepare_cached(
            "UPDATE databases SET is_favorite = ?1 WHERE workspace_id = ?2 AND id = ?3",
        )?
        .execute(params![i64::from(next), workspace_id, database_id])?;
        Ok(next)
    }

    pub fn list_pages(
        &self,
        workspace_id: &str,
        include_archived: bool,
    ) -> Result<Vec<NotionPage>> {
        let conn = self.reader();
        let sql = if include_archived {
            "SELECT id, workspace_id, parent_type, parent_id, title, icon, cover_url, url,
                    archived, is_favorite, properties_json, plain_text, created_time, last_edited_time, synced_at,
                    created_by, last_edited_by
             FROM pages WHERE workspace_id = ?1
             ORDER BY is_favorite DESC, last_edited_time DESC, title ASC"
        } else {
            "SELECT id, workspace_id, parent_type, parent_id, title, icon, cover_url, url,
                    archived, is_favorite, properties_json, plain_text, created_time, last_edited_time, synced_at,
                    created_by, last_edited_by
             FROM pages WHERE workspace_id = ?1 AND archived = 0
             ORDER BY is_favorite DESC, last_edited_time DESC, title ASC"
        };
        let mut stmt = conn.prepare_cached(sql)?;
        let rows = stmt.query_map(params![workspace_id], map_page_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Cached pages whose ID equals `query` or whose title matches it ignoring ASCII case
    /// (whole title, or any substring when `partial`), in [`Self::list_pages`] order.
    pub fn find_cached_pages(
        &self,
        workspace_id: &str,
        query: &str,
        partial: bool,
    ) -> Result<Vec<NotionPage>> {
        let conn = self.reader();
        let title_match = if partial {
            "instr(lower(title), lower(?2)) > 0"
        } else {
            "title = ?2 COLLATE NOCASE"
        };
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT id, workspace_id, parent_type, parent_id, title, icon, cover_url, url,
                    archived, is_favorite, properties_json, plain_text, created_time, last_edited_time, synced_at,
                    created_by, last_edited_by
             FROM pages WHERE workspace_id = ?1 AND ({title_match} OR id = ?2)
             ORDER BY is_favorite DESC, last_edited_time DESC, title ASC"
        ))?;
        let rows = stmt.query_map(params![workspace_id, query], map_page_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn list_page_summaries(&self, workspace_id: &str) -> Result<Vec<NotionPageSummary>> {
        let conn = self.reader();
        let mut stmt = conn.prepare_cached(
            "SELECT id, workspace_id, parent_type, parent_id, title, icon, url,
                    archived, is_favorite, properties_summary, last_edited_time
             FROM pages WHERE workspace_id = ?1
             ORDER BY is_favorite DESC, last_edited_time DESC, title ASC",
        )?;
        let rows = stmt.query_map(params![workspace_id], |r| {
            Ok(NotionPageSummary {
                id: r.get(0)?,
                workspace_id: r.get(1)?,
                parent_type: r.get(2)?,
                parent_id: r.get(3)?,
                title: r.get(4)?,
                icon: r.get(5)?,
                url: r.get(6)?,
                archived: r.get::<_, i64>(7)? != 0,
                is_favorite: r.get::<_, i64>(8)? != 0,
                properties_summary: r.get(9)?,
                last_edited_time: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn list_database_rows(
        &self,
        workspace_id: &str,
        database_id: &str,
    ) -> Result<Vec<NotionPage>> {
        let conn = self.reader();
        let mut stmt = conn.prepare_cached(
            "SELECT id, workspace_id, parent_type, parent_id, title, icon, cover_url, url,
                    archived, is_favorite, properties_json, plain_text, created_time, last_edited_time, synced_at,
                    created_by, last_edited_by
             FROM pages
             WHERE workspace_id = ?1 AND parent_type = 'database_id' AND parent_id = ?2 AND archived = 0
             ORDER BY last_edited_time DESC, title ASC",
        )?;
        let rows = stmt.query_map(params![workspace_id, database_id], map_page_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_page(&self, workspace_id: &str, page_id: &str) -> Result<Option<NotionPage>> {
        let conn = self.reader();
        get_page(&conn, workspace_id, page_id)
    }

    pub fn list_databases(&self, workspace_id: &str) -> Result<Vec<NotionDatabase>> {
        let conn = self.reader();
        let mut stmt = conn.prepare_cached(
            "SELECT id, workspace_id, parent_type, parent_id, title, icon, description, schema_json,
                    url, archived, is_favorite, last_edited_time, synced_at
             FROM databases WHERE workspace_id = ?1 AND archived = 0
             ORDER BY is_favorite DESC, last_edited_time DESC, title ASC",
        )?;
        let rows = stmt.query_map(params![workspace_id], map_database_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_database(
        &self,
        workspace_id: &str,
        database_id: &str,
    ) -> Result<Option<NotionDatabase>> {
        let conn = self.reader();
        let res = conn
            .prepare_cached(
                "SELECT id, workspace_id, parent_type, parent_id, title, icon, description, schema_json,
                        url, archived, is_favorite, last_edited_time, synced_at
                 FROM databases WHERE workspace_id = ?1 AND id = ?2",
            )?
            .query_row(params![workspace_id, database_id], map_database_row)
            .optional()
            .map_err(Into::into);
        res
    }
}

pub(super) fn upsert_page_in_tx(tx: &Connection, page: &NotionPage) -> Result<()> {
    let props_json = serde_json::to_string(&page.properties).unwrap_or_else(|_| "{}".into());
    let props_summary = page.properties_summary();

    // Preserve local `is_favorite` and non-empty `plain_text` if incoming sync only had page metadata
    let existing: Option<(i64, String)> = tx
        .prepare_cached(
            "SELECT is_favorite, plain_text FROM pages WHERE workspace_id = ?1 AND id = ?2",
        )?
        .query_row(params![page.workspace_id, page.id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    let is_fav = page.is_favorite || existing.as_ref().is_some_and(|(f, _)| *f != 0);
    let effective_plain = if page.plain_text.trim().is_empty() {
        existing.map(|(_, p)| p).unwrap_or_default()
    } else {
        page.plain_text.clone()
    };

    let page_rowid: i64 = tx
        .prepare_cached(
            "INSERT INTO pages (
                id, workspace_id, parent_type, parent_id, title, icon, cover_url, url,
                archived, is_favorite, properties_json, properties_summary, plain_text,
                created_time, last_edited_time, created_by, last_edited_by, synced_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
             ON CONFLICT(workspace_id, id) DO UPDATE SET
                parent_type = excluded.parent_type,
                parent_id = excluded.parent_id,
                title = excluded.title,
                icon = excluded.icon,
                cover_url = excluded.cover_url,
                url = excluded.url,
                archived = excluded.archived,
                is_favorite = excluded.is_favorite,
                properties_json = excluded.properties_json,
                properties_summary = excluded.properties_summary,
                plain_text = excluded.plain_text,
                created_time = COALESCE(excluded.created_time, pages.created_time),
                last_edited_time = excluded.last_edited_time,
                created_by = COALESCE(excluded.created_by, pages.created_by),
                last_edited_by = COALESCE(excluded.last_edited_by, pages.last_edited_by),
                synced_at = excluded.synced_at
             RETURNING rowid",
        )?
        .query_row(
            params![
                page.id,
                page.workspace_id,
                page.parent_type,
                page.parent_id,
                page.title,
                page.icon,
                page.cover_url,
                page.url,
                i64::from(page.archived),
                i64::from(is_fav),
                props_json,
                props_summary,
                effective_plain,
                page.created_time,
                page.last_edited_time,
                page.created_by,
                page.last_edited_by,
                page.synced_at
                    .clone()
                    .unwrap_or_else(|| chrono::Utc::now().to_rfc3339()),
            ],
            |r| r.get(0),
        )?;

    let fts_rowid = page_fts_rowid(page_rowid);
    if page.archived {
        delete_fts_rowid(tx, fts_rowid)?;
    } else {
        refresh_fts_row(
            tx,
            fts_rowid,
            &page.id,
            &page.workspace_id,
            "page",
            &page.title,
            &effective_plain,
            &props_summary,
        )?;
    }
    Ok(())
}

fn upsert_database_in_tx(tx: &Connection, db: &NotionDatabase) -> Result<()> {
    let schema_json = serde_json::to_string(&db.schema).unwrap_or_else(|_| "{}".into());
    let existing_fav: i64 = tx
        .prepare_cached("SELECT is_favorite FROM databases WHERE workspace_id = ?1 AND id = ?2")?
        .query_row(params![db.workspace_id, db.id], |r| r.get(0))
        .optional()?
        .unwrap_or(0);
    let is_fav = db.is_favorite || existing_fav != 0;

    let db_rowid: i64 = tx
        .prepare_cached(
            "INSERT INTO databases (
                id, workspace_id, parent_type, parent_id, title, icon, description, schema_json,
                url, archived, is_favorite, last_edited_time, synced_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(workspace_id, id) DO UPDATE SET
                parent_type = excluded.parent_type,
                parent_id = excluded.parent_id,
                title = excluded.title,
                icon = excluded.icon,
                description = excluded.description,
                schema_json = excluded.schema_json,
                url = excluded.url,
                archived = excluded.archived,
                is_favorite = excluded.is_favorite,
                last_edited_time = excluded.last_edited_time,
                synced_at = excluded.synced_at
             RETURNING rowid",
        )?
        .query_row(
            params![
                db.id,
                db.workspace_id,
                db.parent_type,
                db.parent_id,
                db.title,
                db.icon,
                db.description,
                schema_json,
                db.url,
                i64::from(db.archived),
                i64::from(is_fav),
                db.last_edited_time,
                db.synced_at
                    .clone()
                    .unwrap_or_else(|| chrono::Utc::now().to_rfc3339()),
            ],
            |r| r.get(0),
        )?;

    let fts_rowid = database_fts_rowid(db_rowid);
    if db.archived {
        delete_fts_rowid(tx, fts_rowid)?;
    } else {
        refresh_fts_row(
            tx,
            fts_rowid,
            &db.id,
            &db.workspace_id,
            "database",
            &db.title,
            &db.description,
            "",
        )?;
    }
    Ok(())
}
