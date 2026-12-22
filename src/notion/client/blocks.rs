use std::sync::Arc;

use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use reqwest::Method;
use serde_json::{json, Value};
use tokio::sync::Semaphore;

use crate::{
    config::NOTION_API_VERSION,
    models::{normalize_notion_id, NotionBlock},
    notion::rich_text::chunk_payload,
    parser::parse_notion_block,
};

use super::{
    NotionClient, BLOCK_TREE_CONCURRENCY, DEFAULT_BLOCK_TREE_DEPTH, MAX_APPEND_BATCH_SIZE,
};

fn validate_path_segment(raw: &str) -> Result<String> {
    if matches!(raw, "" | "." | "..")
        || raw.contains(['/', '\\', '?', '#', '%'])
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(crate::models::coded(
            "invalid_input",
            "Invalid block ID path segment",
        ));
    }
    Ok(normalize_notion_id(raw))
}

impl NotionClient {
    /// `GET /v1/blocks/{block_id}`
    pub async fn get_block(&self, block_id: &str, page_id: &str) -> Result<NotionBlock> {
        let val = self.get_block_json(block_id).await?;
        Ok(parse_notion_block(&val, page_id, None))
    }

    pub(crate) async fn get_block_json(&self, block_id: &str) -> Result<Value> {
        let id = validate_path_segment(block_id)?;
        self.request_json(Method::GET, &format!("/blocks/{id}"), None)
            .await
    }

    /// `GET /v1/blocks/{block_id}` returning the block's raw `(parent_type, parent_id)`.
    pub async fn get_block_parent_raw(&self, block_id: &str) -> Result<(String, Option<String>)> {
        let id = validate_path_segment(block_id)?;
        let val = self
            .request_json(Method::GET, &format!("/blocks/{id}"), None)
            .await?;
        Ok(crate::parser::parse_parent(val.get("parent")))
    }

    /// `GET /v1/blocks/{block_id}/children` (single level, full pagination)
    pub async fn list_block_children(
        &self,
        block_id: &str,
        page_id: &str,
        parent_block_id: Option<&str>,
    ) -> Result<Vec<NotionBlock>> {
        let id = validate_path_segment(block_id)?;
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;

        for _ in 0..50 {
            let path = match cursor.as_deref() {
                Some(c) => format!(
                    "/blocks/{id}/children?page_size=100&start_cursor={}",
                    urlencoding::encode(c)
                ),
                None => format!("/blocks/{id}/children?page_size=100"),
            };
            let val = self.request_json(Method::GET, &path, None).await?;
            let results = val
                .get("results")
                .and_then(Value::as_array)
                .context("Notion block children response is missing results")?;
            for item in results {
                out.push(parse_notion_block(item, page_id, parent_block_id));
            }
            if val
                .get("has_more")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                let next = val
                    .get("next_cursor")
                    .and_then(Value::as_str)
                    .filter(|cursor| !cursor.is_empty())
                    .context("Notion block children response is missing its next cursor")?;
                if cursor.as_deref() == Some(next) {
                    bail!("Notion block children response repeated its pagination cursor");
                }
                cursor = Some(next.to_owned());
            } else {
                return Ok(out);
            }
        }
        bail!("Notion block children pagination did not complete")
    }

    /// Recursively fetches a block tree with depth cap, cursor pagination, and a tree-wide
    /// concurrency cap (`BLOCK_TREE_CONCURRENCY`) to avoid Notion 429 bursts on deep trees.
    pub async fn fetch_block_tree(
        &self,
        root_block_id: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<NotionBlock>> {
        let page_id = validate_path_segment(root_block_id)?;
        let limit = max_depth.unwrap_or(DEFAULT_BLOCK_TREE_DEPTH);
        let sem = Arc::new(Semaphore::new(BLOCK_TREE_CONCURRENCY));
        self.fetch_block_tree_rec(&page_id, &page_id, None, limit, &sem)
            .await
    }

    /// Hydrates recursive children for an existing slice of blocks (e.g. newly appended
    /// container blocks) using the same tree-wide concurrency bound.
    pub(crate) async fn hydrate_block_subtrees(
        &self,
        blocks: &mut [NotionBlock],
        page_id: &str,
    ) -> Result<()> {
        let norm_page = normalize_notion_id(page_id);
        let sem = Arc::new(Semaphore::new(BLOCK_TREE_CONCURRENCY));
        self.hydrate_children(blocks, &norm_page, DEFAULT_BLOCK_TREE_DEPTH, &sem)
            .await
    }

    /// One page of a block's direct children (each with its subtree), following Notion cursors up to `limit`.
    pub async fn fetch_block_tree_page(
        &self,
        root_block_id: &str,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<(Vec<NotionBlock>, bool, Option<String>)> {
        if limit == 0 {
            bail!("Invalid limit 0: must be at least 1");
        }
        let page_id = validate_path_segment(root_block_id)?;
        let mut out = Vec::new();
        let mut cur: Option<String> = cursor.map(str::to_owned);
        let mut last_has_more = false;
        let mut last_next_cursor: Option<String> = None;

        loop {
            let remaining = limit.saturating_sub(out.len());
            if remaining == 0 {
                break;
            }
            let page_size = remaining.min(100);
            let path = match cur.as_deref() {
                Some(c) => format!(
                    "/blocks/{page_id}/children?page_size={page_size}&start_cursor={}",
                    urlencoding::encode(c)
                ),
                None => format!("/blocks/{page_id}/children?page_size={page_size}"),
            };
            let val = self.request_json(Method::GET, &path, None).await?;
            let results = val
                .get("results")
                .and_then(Value::as_array)
                .context("Notion block children response is missing results")?;
            for item in results {
                out.push(parse_notion_block(item, &page_id, None));
            }
            let has_more = val
                .get("has_more")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if has_more {
                let next = val
                    .get("next_cursor")
                    .and_then(Value::as_str)
                    .filter(|c| !c.is_empty())
                    .context("Notion block children response is missing its next cursor")?;
                if cur.as_deref() == Some(next) {
                    bail!("Notion block children response repeated its pagination cursor");
                }
                last_has_more = true;
                last_next_cursor = Some(next.to_owned());
                if out.len() >= limit {
                    break;
                }
                cur = Some(next.to_owned());
            } else {
                last_has_more = false;
                last_next_cursor = None;
                break;
            }
        }
        let sem = Arc::new(Semaphore::new(BLOCK_TREE_CONCURRENCY));
        self.hydrate_children(&mut out, &page_id, DEFAULT_BLOCK_TREE_DEPTH, &sem)
            .await?;
        Ok((out, last_has_more, last_next_cursor))
    }

    fn hydrate_children<'a>(
        &'a self,
        blocks: &'a mut [NotionBlock],
        page_id: &'a str,
        remaining_depth: usize,
        sem: &'a Arc<Semaphore>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            if remaining_depth == 0 {
                return Ok(());
            }
            // Stream sibling child fetches with `buffer_unordered(BLOCK_TREE_CONCURRENCY)` gated
            // by a single tree-wide semaphore: eliminates chunk head-of-line blocking while
            // capping total concurrent HTTP requests across all recursion depths at <= 3.
            let targets: Vec<(usize, String)> = blocks
                .iter()
                .enumerate()
                .filter_map(|(i, blk)| {
                    let should_recurse = blk.has_children
                        && blk.children.is_empty()
                        && !matches!(
                            blk.block_type.as_str(),
                            "child_page" | "child_database" | "unsupported"
                        );
                    should_recurse.then(|| (i, blk.id.clone()))
                })
                .collect();

            if targets.is_empty() {
                return Ok(());
            }

            let mut stream =
                futures_util::stream::iter(targets.into_iter().map(|(idx, bid)| async move {
                    let res = self
                        .fetch_block_tree_rec(&bid, page_id, Some(&bid), remaining_depth - 1, sem)
                        .await;
                    (idx, res)
                }))
                .buffer_unordered(BLOCK_TREE_CONCURRENCY);

            while let Some((idx, res)) = stream.next().await {
                blocks[idx].children = res?;
            }
            Ok(())
        })
    }

    fn fetch_block_tree_rec<'a>(
        &'a self,
        block_id: &'a str,
        page_id: &'a str,
        parent_block_id: Option<&'a str>,
        remaining_depth: usize,
        sem: &'a Arc<Semaphore>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<NotionBlock>>> + Send + 'a>>
    {
        Box::pin(async move {
            // Acquire permit strictly around the HTTP fetch and drop it before recursing into
            // children so nested recursion can never deadlock on the shared semaphore.
            let mut blocks = {
                let _permit = sem
                    .acquire()
                    .await
                    .context("Block tree concurrency semaphore closed")?;
                self.list_block_children(block_id, page_id, parent_block_id)
                    .await?
            };
            if remaining_depth > 0 {
                self.hydrate_children(&mut blocks, page_id, remaining_depth, sem)
                    .await?;
            }
            Ok(blocks)
        })
    }

    /// `PATCH /v1/blocks/{block_id}/children` (automatically chunks by 100 blocks per Notion API limits).
    pub async fn append_block_children(
        &self,
        block_id: &str,
        children: Vec<Value>,
    ) -> Result<Vec<NotionBlock>> {
        self.append_block_children_after(block_id, None, children)
            .await
    }

    /// `PATCH /v1/blocks/{block_id}/children` with an optional `"after"` anchor block ID
    /// (automatically chunks by 100 blocks per Notion API limits, chaining `"after"` across chunks).
    pub async fn append_block_children_after(
        &self,
        block_id: &str,
        after: Option<&str>,
        children: Vec<Value>,
    ) -> Result<Vec<NotionBlock>> {
        self.insert_block_children(block_id, after, false, children)
            .await
    }

    pub(crate) async fn insert_block_children(
        &self,
        block_id: &str,
        after: Option<&str>,
        at_start: bool,
        children: Vec<Value>,
    ) -> Result<Vec<NotionBlock>> {
        // Split over-long text spans before batching, so nothing is sent when a block cannot fit.
        let mut children = Value::Array(children);
        chunk_payload(&mut children)?;
        let Value::Array(children) = children else {
            bail!("chunk_payload changed children root type");
        };
        let mut pending = std::collections::VecDeque::from([(block_id.to_owned(), children)]);
        let mut roots = Vec::new();
        while let Some((parent, mut siblings)) = pending.pop_front() {
            let mut deferred = Vec::new();
            for (idx, block) in siblings.iter_mut().enumerate() {
                let Some(kind) = block["type"].as_str().map(str::to_owned) else {
                    continue;
                };
                // Raw column lists (unlike Markdown drafts) require populated columns at creation.
                if kind == "column_list" {
                    continue;
                }
                let Some(fields) = block.get_mut(&kind).and_then(Value::as_object_mut) else {
                    continue;
                };
                let Some(nested) = fields.get_mut("children").and_then(Value::as_array_mut) else {
                    continue;
                };
                // The response identifies direct children only. Create the parent separately
                // when its subtree needs another level, then append using its returned ID.
                if nested.iter().any(|child| {
                    child["type"]
                        .as_str()
                        .is_some_and(|ty| child[ty]["children"].is_array())
                }) {
                    let children = std::mem::take(nested);
                    fields.remove("children");
                    deferred.push((idx, children));
                } else if nested.len() > MAX_APPEND_BATCH_SIZE {
                    // In particular, tables must be created with at least one row.
                    deferred.push((idx, nested.split_off(MAX_APPEND_BATCH_SIZE)));
                }
            }
            let first = roots.is_empty();
            let mut created = self
                .append_sibling_batches(
                    &parent,
                    if first { after } else { None },
                    first && at_start,
                    &siblings,
                )
                .await?;
            for (idx, children) in deferred {
                created[idx].has_children = true;
                pending.push_back((created[idx].id.clone(), children));
            }
            if first {
                roots = created;
            }
        }
        Ok(roots)
    }

    async fn append_sibling_batches(
        &self,
        block_id: &str,
        after: Option<&str>,
        at_start: bool,
        children: &[Value],
    ) -> Result<Vec<NotionBlock>> {
        let id = validate_path_segment(block_id)?;
        let mut created = Vec::new();
        let mut cursor_after = after
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_notion_id);
        for chunk in children.chunks(MAX_APPEND_BATCH_SIZE) {
            let mut body = serde_json::Map::new();
            body.insert("children".into(), json!(chunk));
            if let Some(ref after_id) = cursor_after {
                body.insert("after".into(), json!(after_id));
            }
            // Only the newer block API can insert before the first sibling.
            // Keep the existing API version and `after` for all other placements.
            let version = if at_start && created.is_empty() {
                body.insert("position".into(), json!({ "type": "start" }));
                "2026-03-11"
            } else {
                NOTION_API_VERSION
            };
            let val = self
                .request_json_version(
                    Method::PATCH,
                    &format!("/blocks/{id}/children"),
                    Some(Value::Object(body)),
                    version,
                )
                .await?;
            let results = val
                .get("results")
                .and_then(Value::as_array)
                .filter(|results| results.len() == chunk.len())
                .context("Notion did not confirm every appended block")?;
            for item in results {
                let parsed = parse_notion_block(item, &id, None);
                if parsed.id.is_empty()
                    || created
                        .iter()
                        .any(|block: &NotionBlock| block.id == parsed.id)
                {
                    bail!("Notion did not return a distinct ID for every appended block");
                }
                created.push(parsed);
            }
            cursor_after = created.last().map(|block| block.id.clone());
        }
        Ok(created)
    }

    /// `PATCH /v1/blocks/{block_id}`
    pub async fn update_block(
        &self,
        block_id: &str,
        page_id: &str,
        mut payload: Value,
    ) -> Result<NotionBlock> {
        chunk_payload(&mut payload)?;
        let id = validate_path_segment(block_id)?;
        let val = self
            .request_json(Method::PATCH, &format!("/blocks/{id}"), Some(payload))
            .await?;
        Ok(parse_notion_block(&val, page_id, None))
    }

    /// Toggles a `to_do` block's `checked` field via `PATCH /v1/blocks/{block_id}`.
    pub async fn set_todo_checked(
        &self,
        block_id: &str,
        page_id: &str,
        checked: bool,
    ) -> Result<NotionBlock> {
        self.update_block(
            block_id,
            page_id,
            json!({ "to_do": { "checked": checked } }),
        )
        .await
    }

    /// `DELETE /v1/blocks/{block_id}`
    pub async fn delete_block(&self, block_id: &str) -> Result<Value> {
        let id = validate_path_segment(block_id)?;
        self.request_json(Method::DELETE, &format!("/blocks/{id}"), None)
            .await
    }
}
