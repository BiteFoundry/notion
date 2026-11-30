use std::collections::HashMap;

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

use crate::{models::NotionBlock, storage::Storage};

impl Storage {
    pub fn load_page_blocks(&self, workspace_id: &str, page_id: &str) -> Result<Vec<NotionBlock>> {
        let conn = self.reader();
        load_page_blocks(&conn, workspace_id, page_id)
    }

    pub(crate) fn has_cached_block(&self, workspace_id: &str, block_id: &str) -> bool {
        let conn = self.reader();
        conn.prepare_cached("SELECT 1 FROM blocks WHERE workspace_id = ?1 AND id = ?2 LIMIT 1")
            .and_then(|mut stmt| {
                stmt.query_row(params![workspace_id, block_id], |_| Ok(()))
                    .optional()
            })
            .ok()
            .flatten()
            .is_some()
    }

    pub(crate) fn load_cached_children(
        &self,
        workspace_id: &str,
        parent_id: &str,
    ) -> Result<Option<Vec<NotionBlock>>> {
        let conn = self.reader();
        let tx = conn.unchecked_transaction()?;
        let (blocks, known_empty) = match cached_child_parent(&tx, workspace_id, parent_id)? {
            Some((page_id, has_children)) => {
                let mut blocks = load_blocks_under(&tx, workspace_id, &page_id, Some(parent_id))?;
                // Match the standalone online tree, whose root is the requested block.
                set_tree_page_id(&mut blocks, parent_id);
                (blocks, !has_children)
            }
            None => (load_page_blocks(&tx, workspace_id, parent_id)?, false),
        };
        if known_empty || !blocks.is_empty() {
            return Ok(Some(blocks));
        }
        let fetched = tx
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM block_children_fetched
                 WHERE workspace_id = ?1 AND parent_id = ?2)",
            )?
            .query_row(params![workspace_id, parent_id], |row| {
                row.get::<_, bool>(0)
            })?;
        Ok(fetched.then_some(blocks))
    }
}

pub(super) fn load_page_blocks(
    conn: &Connection,
    workspace_id: &str,
    page_id: &str,
) -> Result<Vec<NotionBlock>> {
    load_blocks_under(conn, workspace_id, page_id, None)
}

fn load_blocks_under(
    conn: &Connection,
    workspace_id: &str,
    page_id: &str,
    parent_id: Option<&str>,
) -> Result<Vec<NotionBlock>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, parent_block_id, content_json
         FROM blocks
         WHERE workspace_id = ?1 AND page_id = ?2
         ORDER BY position ASC",
    )?;
    let flat: Vec<(String, Option<String>, NotionBlock)> = stmt
        .query_map(params![workspace_id, page_id], |r| {
            let id: String = r.get(0)?;
            let parent_id: Option<String> = r.get(1)?;
            let json_str: String = r.get(2)?;
            Ok((id, parent_id, json_str))
        })?
        .filter_map(|res| res.ok())
        .filter_map(|(id, parent_id, json_str)| {
            let mut blk = serde_json::from_str::<NotionBlock>(&json_str).ok()?;
            blk.children.clear();
            Some((id, parent_id, blk))
        })
        .collect();

    Ok(rebuild_block_tree(flat, parent_id.map(str::to_owned)))
}

pub(super) fn cached_child_parent(
    conn: &Connection,
    workspace_id: &str,
    parent_id: &str,
) -> Result<Option<(String, bool)>> {
    Ok(conn
        .prepare_cached(
            "SELECT page_id, has_children FROM blocks
             WHERE workspace_id = ?1 AND id = ?2
               AND block_type NOT IN ('child_page', 'child_database')
               AND NOT EXISTS (SELECT 1 FROM pages WHERE workspace_id = ?1 AND id = ?2)",
        )?
        .query_row(params![workspace_id, parent_id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?)
}

fn set_tree_page_id(blocks: &mut [NotionBlock], page_id: &str) {
    for block in blocks {
        block.page_id = page_id.to_owned();
        set_tree_page_id(&mut block.children, page_id);
    }
}

fn rebuild_block_tree(
    flat: Vec<(String, Option<String>, NotionBlock)>,
    root: Option<String>,
) -> Vec<NotionBlock> {
    let mut children_map: HashMap<Option<String>, Vec<NotionBlock>> = HashMap::new();
    for (_id, parent_id, blk) in flat {
        children_map.entry(parent_id).or_default().push(blk);
    }
    fn attach(
        parent: Option<String>,
        map: &mut HashMap<Option<String>, Vec<NotionBlock>>,
    ) -> Vec<NotionBlock> {
        let Some(mut list) = map.remove(&parent) else {
            return Vec::new();
        };
        for item in &mut list {
            item.children = attach(Some(item.id.clone()), map);
        }
        list
    }
    attach(root, &mut children_map)
}
