use std::collections::HashMap;

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

use crate::{models::NotionBlock, parser::blocks_to_plain_text, storage::Storage};

use super::{block_reads::cached_child_parent, page_fts_rowid, refresh_fts_row};

impl Storage {
    /// Persists the children of a page or block and updates the owning page's search index.
    pub fn replace_page_blocks(
        &self,
        workspace_id: &str,
        page_id: &str,
        blocks: &[NotionBlock],
    ) -> Result<()> {
        let mut conn = self.writer();
        let tx = conn.transaction()?;
        if let Some((owner_id, _)) = cached_child_parent(&tx, workspace_id, page_id)? {
            replace_nested_children(&tx, workspace_id, &owner_id, page_id, blocks)?;
        } else {
            replace_page_blocks_in_tx(&tx, workspace_id, page_id, blocks)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Incrementally appends server-confirmed blocks into SQLite when the target parent's
    /// children are already cached, recomputing `pages.plain_text` and `pages_fts` without
    /// refetching the entire page block tree. Returns `Ok(true)` if merged into a warm cache,
    /// or `Ok(false)` after invalidating the page's sync markers on a cold cache.
    pub fn append_cached_blocks(
        &self,
        workspace_id: &str,
        parent_id: &str,
        appended: &[NotionBlock],
    ) -> Result<bool> {
        let mut conn = self.writer();
        let tx = conn.transaction()?;
        if let Some((owner_id, has_children)) = cached_child_parent(&tx, workspace_id, parent_id)? {
            let fetched: bool = tx
                .prepare_cached(
                    "SELECT EXISTS (SELECT 1 FROM block_children_fetched WHERE workspace_id = ?1 AND parent_id = ?2)",
                )?
                .query_row(params![workspace_id, parent_id], |r| r.get(0))?;
            let has_rows: bool = tx
                .prepare_cached(
                    "SELECT EXISTS (SELECT 1 FROM blocks WHERE workspace_id = ?1 AND parent_block_id = ?2)",
                )?
                .query_row(params![workspace_id, parent_id], |r| r.get(0))?;
            if !has_children || fetched || has_rows {
                let max_pos: i64 = tx
                    .prepare_cached(
                        "SELECT COALESCE(MAX(position), -1) FROM blocks WHERE workspace_id = ?1 AND page_id = ?2",
                    )?
                    .query_row(params![workspace_id, owner_id], |r| r.get(0))?;
                let mut pos = max_pos + 1;
                insert_blocks_recursive(
                    &tx,
                    workspace_id,
                    &owner_id,
                    Some(parent_id),
                    appended,
                    &mut pos,
                )?;
                if !appended.is_empty() {
                    tx.prepare_cached(
                        "UPDATE blocks SET has_children = 1, content_json = json_set(content_json, '$.has_children', json('true'))
                         WHERE workspace_id = ?1 AND id = ?2",
                    )?
                    .execute(params![workspace_id, parent_id])?;
                }
                mark_children_fetched(&tx, workspace_id, parent_id)?;
                tx.prepare_cached(
                    "UPDATE pages SET detail_synced_edited_time = NULL, body_synced_edited_time = NULL
                     WHERE workspace_id = ?1 AND id = ?2",
                )?
                .execute(params![workspace_id, owner_id])?;
                recompute_page_plain_text_in_tx(&tx, workspace_id, &owner_id)?;
                tx.commit()?;
                return Ok(true);
            }
            tx.prepare_cached(
                "UPDATE pages SET detail_synced_edited_time = NULL, body_synced_edited_time = NULL
                 WHERE workspace_id = ?1 AND id = ?2",
            )?
            .execute(params![workspace_id, owner_id])?;
            tx.commit()?;
            return Ok(false);
        }

        let fetched: bool = tx
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM block_children_fetched WHERE workspace_id = ?1 AND parent_id = ?2)",
            )?
            .query_row(params![workspace_id, parent_id], |r| r.get(0))?;
        let has_rows: bool = tx
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM blocks WHERE workspace_id = ?1 AND page_id = ?2)",
            )?
            .query_row(params![workspace_id, parent_id], |r| r.get(0))?;
        if fetched || has_rows {
            let max_pos: i64 = tx
                .prepare_cached(
                    "SELECT COALESCE(MAX(position), -1) FROM blocks WHERE workspace_id = ?1 AND page_id = ?2",
                )?
                .query_row(params![workspace_id, parent_id], |r| r.get(0))?;
            let mut pos = max_pos + 1;
            insert_blocks_recursive(&tx, workspace_id, parent_id, None, appended, &mut pos)?;
            mark_children_fetched(&tx, workspace_id, parent_id)?;
            tx.prepare_cached(
                "UPDATE pages SET detail_synced_edited_time = NULL, body_synced_edited_time = NULL
                 WHERE workspace_id = ?1 AND id = ?2",
            )?
            .execute(params![workspace_id, parent_id])?;
            recompute_page_plain_text_in_tx(&tx, workspace_id, parent_id)?;
            tx.commit()?;
            return Ok(true);
        }

        tx.prepare_cached(
            "UPDATE pages SET detail_synced_edited_time = NULL, body_synced_edited_time = NULL
             WHERE workspace_id = ?1 AND id = ?2",
        )?
        .execute(params![workspace_id, parent_id])?;
        tx.commit()?;
        Ok(false)
    }

    /// Applies a single server-returned block update (e.g. to-do toggle or text patch) into SQLite,
    /// refreshing `pages.plain_text` and `pages_fts`.
    /// Returns `Ok(Some((page_id, needs_refetch)))` when a target page is known.
    /// When the response alone cannot restore the full block tree (missing cached row or newly
    /// reported children), invalidates that page's `detail_synced_edited_time` and sets `needs_refetch = true`.
    pub fn apply_updated_block(
        &self,
        workspace_id: &str,
        block: &NotionBlock,
    ) -> Result<Option<(String, bool)>> {
        let mut conn = self.writer();
        let tx = conn.transaction()?;

        let existing: Option<(String, Option<String>, i64)> = tx
            .prepare_cached(
                "SELECT page_id, parent_block_id, has_children FROM blocks WHERE workspace_id = ?1 AND id = ?2",
            )?
            .query_row(params![workspace_id, block.id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;

        if let Some((page_id, parent_block_id, existing_has_children)) = existing {
            if block.archived {
                delete_block_subtree_in_tx(&tx, workspace_id, &block.id)?;
                recompute_page_plain_text_in_tx(&tx, workspace_id, &page_id)?;
                tx.commit()?;
                return Ok(Some((page_id, false)));
            }

            let mut flat = block.clone();
            flat.page_id = page_id.clone();
            flat.parent_block_id = parent_block_id;
            flat.children.clear();
            let content_json = serde_json::to_string(&flat).unwrap_or_else(|_| "{}".into());
            let plain = flat.plain_text();
            let has_children_i = i64::from(block.has_children || existing_has_children != 0);

            tx.prepare_cached(
                "UPDATE blocks
                 SET block_type = ?1, content_json = ?2, plain_text = ?3, has_children = ?4
                 WHERE workspace_id = ?5 AND id = ?6",
            )?
            .execute(params![
                block.block_type,
                content_json,
                plain,
                has_children_i,
                workspace_id,
                block.id,
            ])?;
            recompute_page_plain_text_in_tx(&tx, workspace_id, &page_id)?;

            let needs_refetch = block.has_children && existing_has_children == 0;
            if needs_refetch {
                tx.prepare_cached(
                    "UPDATE pages SET detail_synced_edited_time = NULL, body_synced_edited_time = NULL WHERE workspace_id = ?1 AND id = ?2",
                )?
                .execute(params![workspace_id, page_id])?;
            }
            tx.commit()?;
            return Ok(Some((page_id, needs_refetch)));
        }

        // Block is not cached yet; invalidate owning page detail if known so next read refetches.
        if !block.page_id.trim().is_empty() {
            tx.prepare_cached(
                "UPDATE pages SET detail_synced_edited_time = NULL, body_synced_edited_time = NULL WHERE workspace_id = ?1 AND id = ?2",
            )?
            .execute(params![workspace_id, block.page_id])?;
            tx.commit()?;
            return Ok(Some((block.page_id.clone(), true)));
        }

        tx.commit()?;
        Ok(None)
    }

    /// Removes a deleted/archived block (and any nested descendants) from the SQLite cache,
    /// recomputing `pages.plain_text` and `pages_fts`. Returns the owning `page_id` if cached.
    pub fn delete_cached_block(
        &self,
        workspace_id: &str,
        block_id: &str,
    ) -> Result<Option<String>> {
        let mut conn = self.writer();
        let tx = conn.transaction()?;
        let page_id: Option<String> = tx
            .prepare_cached("SELECT page_id FROM blocks WHERE workspace_id = ?1 AND id = ?2")?
            .query_row(params![workspace_id, block_id], |r| r.get(0))
            .optional()?;

        if let Some(pid) = page_id {
            delete_block_subtree_in_tx(&tx, workspace_id, block_id)?;
            recompute_page_plain_text_in_tx(&tx, workspace_id, &pid)?;
            tx.commit()?;
            return Ok(Some(pid));
        }

        tx.commit()?;
        Ok(None)
    }
}

pub(super) fn replace_page_blocks_in_tx(
    tx: &Connection,
    workspace_id: &str,
    page_id: &str,
    blocks: &[NotionBlock],
) -> Result<()> {
    tx.prepare_cached("DELETE FROM blocks WHERE workspace_id = ?1 AND page_id = ?2")?
        .execute(params![workspace_id, page_id])?;
    let mut position = 0i64;
    insert_blocks_recursive(tx, workspace_id, page_id, None, blocks, &mut position)?;
    mark_children_fetched(tx, workspace_id, page_id)?;
    update_page_plain_text_in_tx(tx, workspace_id, page_id, &blocks_to_plain_text(blocks))
}

fn replace_nested_children(
    tx: &Connection,
    workspace_id: &str,
    owner_id: &str,
    parent_id: &str,
    blocks: &[NotionBlock],
) -> Result<()> {
    // Store a nested read under its owning page. The block ID is unique per workspace.
    tx.prepare_cached(
        "WITH RECURSIVE descendants(id) AS (
             SELECT id FROM blocks WHERE workspace_id = ?1 AND parent_block_id = ?2
             UNION
             SELECT b.id FROM blocks b JOIN descendants d ON b.parent_block_id = d.id
             WHERE b.workspace_id = ?1
         )
         DELETE FROM blocks WHERE workspace_id = ?1
           AND (page_id = ?2 OR id IN (SELECT id FROM descendants))",
    )?
    .execute(params![workspace_id, parent_id])?;
    let mut position = 0;
    insert_blocks_recursive(
        tx,
        workspace_id,
        owner_id,
        Some(parent_id),
        blocks,
        &mut position,
    )?;
    tx.prepare_cached(
        "UPDATE blocks SET has_children = ?1, content_json = json_set(content_json, '$.has_children', json(?2))
         WHERE workspace_id = ?3 AND id = ?4",
    )?
    .execute(params![
        !blocks.is_empty(),
        if blocks.is_empty() { "false" } else { "true" },
        workspace_id,
        parent_id
    ])?;
    // Page detail may have changed remotely in addition to this subtree.
    tx.prepare_cached(
        "UPDATE pages SET detail_synced_edited_time = NULL, body_synced_edited_time = NULL WHERE workspace_id = ?1 AND id = ?2",
    )?
    .execute(params![workspace_id, owner_id])?;
    mark_children_fetched(tx, workspace_id, parent_id)?;
    recompute_page_plain_text_in_tx(tx, workspace_id, owner_id)
}

fn mark_children_fetched(tx: &Connection, workspace_id: &str, parent_id: &str) -> Result<()> {
    tx.prepare_cached(
        "INSERT OR IGNORE INTO block_children_fetched (workspace_id, parent_id) VALUES (?1, ?2)",
    )?
    .execute(params![workspace_id, parent_id])?;
    Ok(())
}

fn delete_block_subtree_in_tx(tx: &Connection, workspace_id: &str, block_id: &str) -> Result<()> {
    tx.prepare_cached(
        "WITH RECURSIVE sub(id) AS (
             SELECT ?2
             UNION ALL
             SELECT b.id FROM blocks b
             JOIN sub s ON b.parent_block_id = s.id
             WHERE b.workspace_id = ?1
         )
         DELETE FROM blocks WHERE workspace_id = ?1 AND id IN (SELECT id FROM sub)",
    )?
    .execute(params![workspace_id, block_id])?;
    Ok(())
}

/// Rebuilds the page text from each row's stored own text, matching
/// `blocks_to_plain_text` over the cached tree without decoding `content_json`.
fn recompute_page_plain_text_in_tx(
    tx: &Connection,
    workspace_id: &str,
    page_id: &str,
) -> Result<()> {
    let mut stmt = tx.prepare_cached(
        "SELECT id, parent_block_id, plain_text FROM blocks
         WHERE workspace_id = ?1 AND page_id = ?2
         ORDER BY position ASC",
    )?;
    let mut children: HashMap<Option<String>, Vec<(String, String)>> = HashMap::new();
    for row in stmt.query_map(params![workspace_id, page_id], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
    })? {
        let (id, parent, text): (String, Option<String>, String) = row?;
        children.entry(parent).or_default().push((id, text));
    }
    fn subtree(
        children: &HashMap<Option<String>, Vec<(String, String)>>,
        id: &str,
        own: &str,
    ) -> String {
        let mut out = own.to_owned();
        for (child_id, child_own) in children.get(&Some(id.to_owned())).into_iter().flatten() {
            let text = subtree(children, child_id, child_own);
            if !text.trim().is_empty() {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&text);
            }
        }
        out
    }
    let plain = children
        .get(&None)
        .into_iter()
        .flatten()
        .map(|(id, own)| subtree(&children, id, own))
        .filter(|text| !text.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    update_page_plain_text_in_tx(tx, workspace_id, page_id, &plain)
}

fn update_page_plain_text_in_tx(
    tx: &Connection,
    workspace_id: &str,
    page_id: &str,
    plain: &str,
) -> Result<()> {
    tx.prepare_cached(
        "UPDATE pages SET plain_text = ?1, synced_at = ?2 WHERE workspace_id = ?3 AND id = ?4",
    )?
    .execute(params![
        plain,
        chrono::Utc::now().to_rfc3339(),
        workspace_id,
        page_id
    ])?;
    let row: Option<(i64, String, String, i64)> = tx
        .prepare_cached(
            "SELECT rowid, title, properties_summary, archived FROM pages WHERE workspace_id = ?1 AND id = ?2",
        )?
        .query_row(params![workspace_id, page_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()?;
    if let Some((page_rowid, title, props_summary, archived)) = row {
        if archived == 0 {
            refresh_fts_row(
                tx,
                page_fts_rowid(page_rowid),
                page_id,
                workspace_id,
                "page",
                &title,
                plain,
                &props_summary,
            )?;
        }
    }
    Ok(())
}

fn insert_blocks_recursive(
    tx: &Connection,
    workspace_id: &str,
    page_id: &str,
    parent_block_id: Option<&str>,
    blocks: &[NotionBlock],
    position: &mut i64,
) -> Result<()> {
    for blk in blocks {
        let mut flat = blk.clone();
        flat.children.clear();
        flat.page_id = page_id.to_owned();
        if let Some(parent) = parent_block_id {
            flat.parent_block_id = Some(parent.to_owned());
        }
        let content_json = serde_json::to_string(&flat).unwrap_or_else(|_| "{}".into());
        let plain = flat.plain_text();
        tx.prepare_cached(
            "INSERT OR REPLACE INTO blocks
             (id, page_id, parent_block_id, workspace_id, position, block_type, content_json, plain_text, has_children)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )?
        .execute(params![
            blk.id,
            page_id,
            parent_block_id,
            workspace_id,
            *position,
            blk.block_type,
            content_json,
            plain,
            i64::from(blk.has_children || !blk.children.is_empty()),
        ])?;
        *position += 1;
        if !blk.children.is_empty() {
            insert_blocks_recursive(
                tx,
                workspace_id,
                page_id,
                Some(&blk.id),
                &blk.children,
                position,
            )?;
            mark_children_fetched(tx, workspace_id, &blk.id)?;
        } else if blk.has_children
            && !matches!(blk.block_type.as_str(), "child_page" | "child_database")
        {
            // A depth-limited snapshot indicates children that it did not cache.
            tx.prepare_cached(
                "DELETE FROM block_children_fetched WHERE workspace_id = ?1 AND parent_id = ?2",
            )?
            .execute(params![workspace_id, blk.id])?;
        }
    }
    Ok(())
}
