use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use crate::{
    models::{NotionBlock, NotionPage, NotionPageDetail},
    parser::{blocks_to_markdown, collect_media_refs},
    storage::Storage,
};

use super::{
    block_reads::load_page_blocks,
    blocks::replace_page_blocks_in_tx,
    cacheable_synced_edited_time,
    comments::{load_page_comments, replace_page_comments_in_tx},
    detail_sync_marker, get_page, page_fts_rowid,
    pages::upsert_page_in_tx,
};

impl Storage {
    /// Saves a full `NotionPageDetail` atomically (page metadata + blocks + comments + FTS5)
    /// and records `detail_synced_edited_time` only after blocks and comments are stored.
    pub fn save_page_detail(&self, detail: &NotionPageDetail) -> Result<()> {
        self.store_page_detail(detail, false)?;
        Ok(())
    }

    /// Stores page metadata and blocks only. Leaves comments, comments_error, comments_fetched
    /// and detail_synced_edited_time untouched.
    pub fn save_page_body(&self, page: &NotionPage, blocks: &[NotionBlock]) -> Result<()> {
        let mut conn = self.writer();
        let tx = conn.transaction()?;
        upsert_page_in_tx(&tx, page)?;
        replace_page_blocks_in_tx(&tx, &page.workspace_id, &page.id, blocks)?;
        let body_synced = cacheable_synced_edited_time(page.last_edited_time.as_deref());
        tx.prepare_cached(
            "UPDATE pages SET body_synced_edited_time = ?1 WHERE workspace_id = ?2 AND id = ?3",
        )?
        .execute(params![body_synced, page.workspace_id, page.id])?;
        tx.commit()?;
        Ok(())
    }

    /// Returns the remote `last_edited_time` recorded when blocks were last fetched via compact sync.
    pub fn get_page_body_synced_edited_time(
        &self,
        workspace_id: &str,
        page_id: &str,
    ) -> Result<Option<String>> {
        let conn = self.reader();
        let ts: Option<String> = conn
            .prepare_cached(
                "SELECT body_synced_edited_time FROM pages WHERE workspace_id = ?1 AND id = ?2",
            )?
            .query_row(params![workspace_id, page_id], |r| {
                r.get::<_, Option<String>>(0)
            })
            .optional()?
            .flatten()
            .filter(|s| !s.trim().is_empty());
        Ok(ts)
    }

    /// Records a fresh poll and returns whether it replaced the cached detail.
    pub(crate) fn save_page_detail_if_changed(&self, detail: &NotionPageDetail) -> Result<bool> {
        self.store_page_detail(detail, true)
    }

    fn store_page_detail(&self, detail: &NotionPageDetail, check_current: bool) -> Result<bool> {
        let mut conn = self.writer();
        let tx = if check_current {
            conn.transaction_with_behavior(TransactionBehavior::Immediate)?
        } else {
            conn.transaction()?
        };
        if check_current && page_detail_matches(&tx, detail)? {
            tx.prepare_cached(
                "UPDATE pages SET synced_at = ?1 WHERE workspace_id = ?2 AND id = ?3",
            )?
            .execute(params![
                chrono::Utc::now().to_rfc3339(),
                detail.page.workspace_id,
                detail.page.id
            ])?;
            tx.commit()?;
            return Ok(false);
        }
        upsert_page_in_tx(&tx, &detail.page)?;
        replace_page_blocks_in_tx(
            &tx,
            &detail.page.workspace_id,
            &detail.page.id,
            &detail.blocks,
        )?;
        if detail.comments_error.is_none() {
            replace_page_comments_in_tx(
                &tx,
                &detail.page.workspace_id,
                &detail.page.id,
                &detail.comments,
            )?;
            let comments_fetched: i64 =
                if detail.comments.len() == crate::notion::DETAIL_COMMENTS_LIMIT + 1 {
                    2
                } else {
                    1
                };
            tx.prepare_cached(
                "UPDATE pages SET comments_fetched = ?1 WHERE workspace_id = ?2 AND id = ?3",
            )?
            .execute(params![
                comments_fetched,
                detail.page.workspace_id,
                detail.page.id
            ])?;
        }
        let synced_edited = if detail.comments_error.is_none() {
            cacheable_synced_edited_time(detail.page.last_edited_time.as_deref())
        } else {
            None
        };
        tx.prepare_cached(
            "UPDATE pages SET detail_synced_edited_time = ?1, comments_error = ?2
             WHERE workspace_id = ?3 AND id = ?4",
        )?
        .execute(params![
            synced_edited,
            detail.comments_error,
            detail.page.workspace_id,
            detail.page.id
        ])?;
        tx.commit()?;
        Ok(true)
    }

    /// Returns the remote `last_edited_time` recorded when blocks and comments were last fetched.
    /// `None` means the page detail has never been synced (or was invalidated / migrated).
    pub fn get_page_detail_synced_edited_time(
        &self,
        workspace_id: &str,
        page_id: &str,
    ) -> Result<Option<String>> {
        let conn = self.reader();
        detail_sync_marker(&conn, workspace_id, page_id)
    }

    /// Invalidates only the body sync marker for a single page so the next online read refetches
    /// blocks & comments, while preserving cached blocks for offline reads.
    pub fn invalidate_page_detail(&self, workspace_id: &str, page_id: &str) -> Result<()> {
        let conn = self.writer();
        conn.prepare_cached(
            "UPDATE pages SET detail_synced_edited_time = NULL, body_synced_edited_time = NULL WHERE workspace_id = ?1 AND id = ?2",
        )?
        .execute(params![workspace_id, page_id])?;
        Ok(())
    }

    pub fn load_page_detail(
        &self,
        workspace_id: &str,
        page_id: &str,
    ) -> Result<Option<NotionPageDetail>> {
        let conn = self.reader();
        let Some(page) = get_page(&conn, workspace_id, page_id)? else {
            return Ok(None);
        };
        let blocks = load_page_blocks(&conn, workspace_id, page_id)?;
        let comments = load_page_comments(&conn, workspace_id, page_id)?;
        let comments_error = conn
            .prepare_cached("SELECT comments_error FROM pages WHERE workspace_id = ?1 AND id = ?2")?
            .query_row(params![workspace_id, page_id], |row| row.get(0))
            .optional()?
            .flatten();
        let markdown = blocks_to_markdown(&blocks);
        let media = collect_media_refs(&blocks);
        Ok(Some(NotionPageDetail {
            page,
            blocks,
            comments,
            comments_error,
            markdown,
            media,
        }))
    }
}

fn page_detail_matches(conn: &Connection, detail: &NotionPageDetail) -> Result<bool> {
    let page = &detail.page;
    let workspace_id = &page.workspace_id;
    let page_id = &page.id;
    let marker = detail_sync_marker(conn, workspace_id, page_id)?;
    if marker.is_none() || marker != page.last_edited_time {
        return Ok(false);
    }
    let Some(cached) = get_page(conn, workspace_id, page_id)? else {
        return Ok(false);
    };
    if !crate::models::page_semantically_equal(&cached, page)
        || (!cached.is_favorite && page.is_favorite)
        || load_page_blocks(conn, workspace_id, page_id)? != detail.blocks
        || load_page_comments(conn, workspace_id, page_id)? != detail.comments
    {
        return Ok(false);
    }
    if page.archived {
        return Ok(true);
    }
    let page_rowid: Option<i64> = conn
        .prepare_cached("SELECT rowid FROM pages WHERE workspace_id = ?1 AND id = ?2")?
        .query_row(params![workspace_id, page_id], |row| row.get(0))
        .optional()?;
    let Some(rid) = page_rowid else {
        return Ok(false);
    };
    Ok(conn
        .prepare_cached("SELECT EXISTS (SELECT 1 FROM pages_fts WHERE rowid = ?1)")?
        .query_row(params![page_fts_rowid(rid)], |row| row.get(0))?)
}
