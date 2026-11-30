use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

use crate::{models::NotionComment, storage::Storage};

use super::{CachedComments, CommentsSummary};

impl Storage {
    pub fn replace_page_comments(
        &self,
        workspace_id: &str,
        page_id: &str,
        comments: &[NotionComment],
        complete: bool,
    ) -> Result<()> {
        let mut conn = self.writer();
        let tx = conn.transaction()?;
        replace_page_comments_in_tx(&tx, workspace_id, page_id, comments)?;
        let fetched: i64 = if complete { 1 } else { 2 };
        tx.prepare_cached(
            "UPDATE pages SET comments_error = NULL, comments_fetched = ?1 WHERE workspace_id = ?2 AND id = ?3",
        )?
        .execute(params![fetched, workspace_id, page_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Incrementally records a newly created comment into SQLite when the page's complete
    /// comment list is already cached, avoiding a full paginated `GET /v1/comments` refetch.
    /// Returns `Ok(true)` if cached in-place, or `Ok(false)` after invalidating the detail
    /// sync marker so the next full read fetches comments cleanly.
    pub fn append_cached_comment(
        &self,
        workspace_id: &str,
        page_id: &str,
        comment: &NotionComment,
    ) -> Result<bool> {
        let mut conn = self.writer();
        let tx = conn.transaction()?;
        let row: Option<(i64, Option<String>)> = tx
            .prepare_cached(
                "SELECT comments_fetched, comments_error FROM pages WHERE workspace_id = ?1 AND id = ?2",
            )?
            .query_row(params![workspace_id, page_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        if matches!(row, Some((1, None))) {
            let rt_json = serde_json::to_string(&comment.rich_text).unwrap_or_else(|_| "[]".into());
            tx.prepare_cached(
                "INSERT OR REPLACE INTO comments
                 (id, workspace_id, page_id, discussion_id, author, body, rich_text_json, created_time)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?
            .execute(params![
                comment.id,
                workspace_id,
                page_id,
                comment.discussion_id,
                comment.author,
                comment.body,
                rt_json,
                comment.created_time
            ])?;
            tx.commit()?;
            return Ok(true);
        }
        tx.prepare_cached(
            "UPDATE pages SET detail_synced_edited_time = NULL WHERE workspace_id = ?1 AND id = ?2",
        )?
        .execute(params![workspace_id, page_id])?;
        tx.commit()?;
        Ok(false)
    }

    /// Comment state and count from existing markers; reads no comment bodies.
    pub(crate) fn cached_comments_summary(
        &self,
        workspace_id: &str,
        page_id: &str,
    ) -> Result<CommentsSummary> {
        let conn = self.reader();
        let row: Option<(i64, Option<String>, i64)> = conn
            .prepare_cached(
                "SELECT comments_fetched, comments_error,
                        (SELECT COUNT(*) FROM comments
                         WHERE workspace_id = ?1 AND page_id = ?2)
                 FROM pages WHERE workspace_id = ?1 AND id = ?2",
            )?
            .query_row(params![workspace_id, page_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        Ok(match row {
            None => CommentsSummary {
                state: "not_fetched",
                count: None,
                error: None,
            },
            Some((_, Some(err), _)) => CommentsSummary {
                state: "failed",
                count: None,
                error: Some(err),
            },
            Some((1, None, count)) => CommentsSummary {
                state: "cached",
                count: Some(count.max(0) as usize),
                error: None,
            },
            Some((2, None, _)) => CommentsSummary {
                state: "partial",
                count: None,
                error: None,
            },
            Some((_, None, _)) => CommentsSummary {
                state: "not_fetched",
                count: None,
                error: None,
            },
        })
    }

    pub fn load_page_comments(
        &self,
        workspace_id: &str,
        page_id: &str,
    ) -> Result<Vec<NotionComment>> {
        let conn = self.reader();
        load_page_comments(&conn, workspace_id, page_id)
    }

    pub(crate) fn load_cached_comments(
        &self,
        workspace_id: &str,
        page_id: &str,
    ) -> Result<CachedComments> {
        let conn = self.reader();
        let row: Option<(i64, Option<String>)> = conn
            .prepare_cached(
                "SELECT comments_fetched, comments_error FROM pages WHERE workspace_id = ?1 AND id = ?2",
            )?
            .query_row(params![workspace_id, page_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        match row {
            None => Ok(CachedComments::NotFetched),
            Some((_, Some(err))) => Ok(CachedComments::Failed(err)),
            Some((1, None)) => Ok(CachedComments::Complete(load_page_comments(
                &conn,
                workspace_id,
                page_id,
            )?)),
            Some((2, None)) => Ok(CachedComments::Partial(load_page_comments(
                &conn,
                workspace_id,
                page_id,
            )?)),
            Some((_, None)) => Ok(CachedComments::NotFetched),
        }
    }

    /// True when the cache holds only the first part of this page's comments.
    pub(crate) fn comments_partial(&self, workspace_id: &str, page_id: &str) -> Result<bool> {
        let conn = self.reader();
        let fetched: Option<i64> = conn
            .prepare_cached(
                "SELECT comments_fetched FROM pages WHERE workspace_id = ?1 AND id = ?2",
            )?
            .query_row(params![workspace_id, page_id], |r| r.get(0))
            .optional()?;
        Ok(fetched == Some(2))
    }
}

pub(super) fn load_page_comments(
    conn: &Connection,
    workspace_id: &str,
    page_id: &str,
) -> Result<Vec<NotionComment>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, page_id, discussion_id, author, body, rich_text_json, created_time
         FROM comments
         WHERE workspace_id = ?1 AND page_id = ?2
         ORDER BY created_time ASC",
    )?;
    let rows = stmt.query_map(params![workspace_id, page_id], |r| {
        let rt_json: String = r.get(5)?;
        let rich_text = serde_json::from_str(&rt_json).unwrap_or_default();
        Ok(NotionComment {
            id: r.get(0)?,
            page_id: r.get(1)?,
            discussion_id: r.get(2)?,
            author: r.get(3)?,
            body: r.get(4)?,
            rich_text,
            created_time: r.get(6)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub(super) fn replace_page_comments_in_tx(
    tx: &Connection,
    workspace_id: &str,
    page_id: &str,
    comments: &[NotionComment],
) -> Result<()> {
    tx.prepare_cached("DELETE FROM comments WHERE workspace_id = ?1 AND page_id = ?2")?
        .execute(params![workspace_id, page_id])?;
    let mut stmt = tx.prepare_cached(
        "INSERT OR REPLACE INTO comments
         (id, workspace_id, page_id, discussion_id, author, body, rich_text_json, created_time)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for c in comments {
        let rt_json = serde_json::to_string(&c.rich_text).unwrap_or_else(|_| "[]".into());
        stmt.execute(params![
            c.id,
            workspace_id,
            page_id,
            c.discussion_id,
            c.author,
            c.body,
            rt_json,
            c.created_time
        ])?;
    }
    Ok(())
}
