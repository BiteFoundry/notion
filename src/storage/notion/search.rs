use std::collections::HashMap;

use anyhow::Result;
use rusqlite::params;

use crate::{models::NotionSearchHit, storage::Storage};

impl Storage {
    /// Full-text search across `pages_fts` (title + plain_text + properties_summary) with
    /// automatic Korean / CJK / short `<3`-char `LIKE` fallback.
    pub fn search_local(
        &self,
        workspace_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<NotionSearchHit>> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let lim = limit.clamp(1, 200) as i64;
        let conn = self.reader();

        let use_like_only = trimmed.chars().count() < 3
            || bitefoundry_sqlite::should_use_like_fallback(trimmed, self.fts_tokenizer());

        let mut hits = Vec::new();
        if !use_like_only {
            if let Some(fts_query) = bitefoundry_sqlite::build_fts5_query(trimmed) {
                if let Ok(mut stmt) = conn.prepare_cached(
                    "SELECT pages_fts.page_id, pages_fts.workspace_id, pages_fts.item_type, pages_fts.title,
                            snippet(pages_fts, 4, '[', ']', '...', 18) AS snip,
                            CASE WHEN pages_fts.item_type = 'database' THEN d.icon ELSE p.icon END,
                            CASE WHEN pages_fts.item_type = 'database' THEN d.url ELSE p.url END,
                            CASE WHEN pages_fts.item_type = 'database' THEN d.last_edited_time ELSE p.last_edited_time END
                     FROM pages_fts
                     LEFT JOIN pages p
                       ON pages_fts.item_type != 'database'
                      AND p.workspace_id = pages_fts.workspace_id
                      AND p.id = pages_fts.page_id
                     LEFT JOIN databases d
                       ON pages_fts.item_type = 'database'
                      AND d.workspace_id = pages_fts.workspace_id
                      AND d.id = pages_fts.page_id
                     WHERE pages_fts.workspace_id = ?1 AND pages_fts MATCH ?2
                       AND ((pages_fts.item_type = 'database' AND d.id IS NOT NULL)
                            OR (pages_fts.item_type != 'database' AND p.id IS NOT NULL))
                     ORDER BY bm25(pages_fts)
                     LIMIT ?3",
                ) {
                    if let Ok(rows) = stmt.query_map(params![workspace_id, fts_query, lim], |r| {
                        Ok(NotionSearchHit {
                            id: r.get(0)?,
                            workspace_id: r.get(1)?,
                            item_type: r.get(2)?,
                            title: r.get(3)?,
                            snippet: r.get::<_, String>(4)?.replace('\n', " "),
                            icon: r.get(5)?,
                            url: r.get(6)?,
                            last_edited_time: r.get(7)?,
                        })
                    }) {
                        for hit in rows.flatten() {
                            hits.push(hit);
                        }
                    }
                }
            }
        }

        if hits.is_empty() {
            // Korean <3 char & substring LIKE fallback across both pages and databases
            let like_pat = format!("%{}%", bitefoundry_sqlite::escape_like(trimmed));
            let mut stmt = conn.prepare_cached(
                "SELECT id, workspace_id, 'page' AS item_type, title, icon, url, last_edited_time,
                        CASE
                            WHEN plain_text != '' THEN plain_text
                            ELSE properties_summary
                        END AS snip
                 FROM pages
                 WHERE workspace_id = ?1 AND archived = 0
                   AND (
                       lower(title) LIKE lower(?2) ESCAPE '\\'
                       OR lower(plain_text) LIKE lower(?2) ESCAPE '\\'
                       OR lower(properties_summary) LIKE lower(?2) ESCAPE '\\'
                   )
                 UNION ALL
                 SELECT id, workspace_id, 'database' AS item_type, title, icon, url, last_edited_time,
                        description AS snip
                 FROM databases
                 WHERE workspace_id = ?1 AND archived = 0
                   AND (
                       lower(title) LIKE lower(?2) ESCAPE '\\'
                       OR lower(description) LIKE lower(?2) ESCAPE '\\'
                   )
                 ORDER BY last_edited_time DESC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![workspace_id, like_pat, lim], |r| {
                let raw_snip: String = r.get(7)?;
                Ok(NotionSearchHit {
                    id: r.get(0)?,
                    workspace_id: r.get(1)?,
                    item_type: r.get(2)?,
                    title: r.get(3)?,
                    icon: r.get(4)?,
                    url: r.get(5)?,
                    last_edited_time: r.get(6)?,
                    snippet: bitefoundry_sqlite::build_contextual_snippet(&raw_snip, trimmed, 140),
                })
            })?;
            for row in rows {
                hits.push(row?);
            }
        }

        Ok(hits)
    }

    pub fn set_sync_cursor(&self, scope_key: &str, cursor: Option<&str>) -> Result<()> {
        let conn = self.writer();
        conn.prepare_cached(
            "INSERT INTO sync_cursors (scope_key, cursor, last_synced_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(scope_key) DO UPDATE SET
                cursor = excluded.cursor,
                last_synced_at = excluded.last_synced_at",
        )?
        .execute(params![scope_key, cursor, chrono::Utc::now().to_rfc3339()])?;
        Ok(())
    }

    pub fn get_sync_cursor(&self, scope_key: &str) -> Option<String> {
        let conn = self.reader();
        let res = conn
            .prepare_cached("SELECT cursor FROM sync_cursors WHERE scope_key = ?1")
            .ok()?
            .query_row(params![scope_key], |r| r.get::<_, Option<String>>(0))
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty());
        res
    }

    pub fn last_synced_at(&self, scope_key: &str) -> Option<String> {
        let conn = self.reader();
        let res = conn
            .prepare_cached("SELECT last_synced_at FROM sync_cursors WHERE scope_key = ?1")
            .ok()?
            .query_row(params![scope_key], |r| r.get(0))
            .ok();
        res
    }

    /// Persists resolved `block_id -> owner_page_id` mappings (for pages whose `parent_type == "block_id"`).
    pub fn upsert_block_owners(
        &self,
        workspace_id: &str,
        entries: &[(String, String)],
    ) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut conn = self.writer();
        let tx = conn.transaction()?;
        let now = chrono::Utc::now().to_rfc3339();
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO block_owners (workspace_id, block_id, owner_page_id, updated_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(workspace_id, block_id) DO UPDATE SET
                    owner_page_id = excluded.owner_page_id,
                    updated_at = excluded.updated_at",
            )?;
            for (block_id, owner_page_id) in entries {
                if block_id.trim().is_empty() || owner_page_id.trim().is_empty() {
                    continue;
                }
                stmt.execute(params![workspace_id, block_id, owner_page_id, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Loads local parent resolution hints for sidebar page classification and ordering:
    /// - `block_owner_pages`: maps `block_id -> owner_page_id` (from `block_owners`, plus the cached
    ///   `blocks` that are `child_page` blocks or the `block_id` parent of a page)
    /// - `child_page_positions`: maps `child_page_id -> position` on its parent page.
    pub fn load_page_parent_hints(
        &self,
        workspace_id: &str,
    ) -> Result<(HashMap<String, String>, HashMap<String, i64>)> {
        let conn = self.reader();
        let mut block_owner_pages: HashMap<String, String> = HashMap::new();
        let mut child_page_positions: HashMap<String, i64> = HashMap::new();

        if let Ok(mut stmt) = conn.prepare_cached(
            "SELECT block_id, owner_page_id FROM block_owners WHERE workspace_id = ?1",
        ) {
            if let Ok(rows) = stmt.query_map(params![workspace_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            }) {
                for (block_id, owner_page_id) in rows.flatten() {
                    block_owner_pages.insert(block_id, owner_page_id);
                }
            }
        }

        let mut stmt = conn.prepare_cached(
            "SELECT id, page_id, block_type, position
             FROM blocks
             WHERE workspace_id = ?1
               AND (block_type = 'child_page'
                    OR id IN (SELECT parent_id FROM pages
                              WHERE workspace_id = ?1 AND parent_type = 'block_id'
                                AND parent_id IS NOT NULL))",
        )?;
        let rows = stmt.query_map(params![workspace_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        for row in rows {
            let (id, page_id, block_type, position) = row?;
            block_owner_pages.insert(id.clone(), page_id);
            if block_type == "child_page" {
                child_page_positions.insert(id, position);
            }
        }

        Ok((block_owner_pages, child_page_positions))
    }
}
