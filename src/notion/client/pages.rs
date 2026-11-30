use anyhow::Result;
use reqwest::Method;
use serde_json::{json, Value};

use crate::{
    auth::parse_notion_user,
    models::{normalize_notion_id, NotionBlock, NotionPage, NotionPageDetail, NotionUser},
    notion::rich_text::chunk_payload,
    parser::{
        blocks_to_markdown, blocks_to_plain_text, collect_media_refs, parse_notion_database,
        parse_notion_page,
    },
};

use super::{NotionClient, SearchFilterObject, SearchResponse};

impl NotionClient {
    /// `GET /v1/users/me`
    pub async fn get_me(&self) -> Result<NotionUser> {
        let val = self.request_json(Method::GET, "/users/me", None).await?;
        Ok(parse_notion_user(&val))
    }

    /// `GET /v1/users` (paginated)
    pub async fn list_users(&self) -> Result<Vec<NotionUser>> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let path = match cursor.as_deref() {
                Some(c) => format!(
                    "/users?page_size=100&start_cursor={}",
                    urlencoding::encode(c)
                ),
                None => "/users?page_size=100".to_string(),
            };
            let val = self.request_json(Method::GET, &path, None).await?;
            if let Some(results) = val.get("results").and_then(Value::as_array) {
                for item in results {
                    out.push(parse_notion_user(item));
                }
            }
            if val
                .get("has_more")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                cursor = val
                    .get("next_cursor")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if cursor.is_none() {
                    break;
                }
            } else {
                break;
            }
        }
        Ok(out)
    }

    /// `POST /v1/search` (single page)
    pub async fn search(
        &self,
        query: Option<&str>,
        filter: SearchFilterObject,
        page_size: usize,
        start_cursor: Option<&str>,
    ) -> Result<SearchResponse> {
        let workspace_id = self.auth.active_workspace_id().await;
        let mut body = serde_json::Map::new();
        if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
            body.insert("query".into(), json!(q));
        }
        match filter {
            SearchFilterObject::Page => {
                body.insert(
                    "filter".into(),
                    json!({ "property": "object", "value": "page" }),
                );
            }
            SearchFilterObject::Database => {
                body.insert(
                    "filter".into(),
                    json!({ "property": "object", "value": "database" }),
                );
            }
            SearchFilterObject::All => {}
        }
        body.insert(
            "sort".into(),
            json!({ "direction": "descending", "timestamp": "last_edited_time" }),
        );
        body.insert("page_size".into(), json!(page_size.clamp(1, 100)));
        if let Some(c) = start_cursor {
            body.insert("start_cursor".into(), json!(c));
        }

        let val = self
            .request_json(Method::POST, "/search", Some(Value::Object(body)))
            .await?;

        let mut pages = Vec::new();
        let mut databases = Vec::new();
        if let Some(results) = val.get("results").and_then(Value::as_array) {
            for item in results {
                match item.get("object").and_then(Value::as_str) {
                    Some("page") => {
                        if let Ok(p) = parse_notion_page(item, &workspace_id) {
                            pages.push(p);
                        }
                    }
                    Some("database") => {
                        if let Ok(db) = parse_notion_database(item, &workspace_id) {
                            databases.push(db);
                        }
                    }
                    _ => {}
                }
            }
        }

        let has_more = val
            .get("has_more")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let next_cursor = val
            .get("next_cursor")
            .and_then(Value::as_str)
            .map(str::to_string);

        Ok(SearchResponse {
            pages,
            databases,
            has_more,
            next_cursor,
        })
    }

    /// Paginated `POST /v1/search` fetching up to `max_items` across pages & databases.
    pub async fn search_all(
        &self,
        query: Option<&str>,
        filter: SearchFilterObject,
        max_items: usize,
    ) -> Result<SearchResponse> {
        self.search_incremental(query, filter, max_items, None, |_, _, _| {})
            .await
    }

    /// Incremental paginated `POST /v1/search` (sorted by `last_edited_time` descending).
    /// When `stop_before_edited` is provided, stops paginating as soon as a batch reaches items
    /// already older than or equal to the watermark — turning repeat syncs into a single API call.
    pub async fn search_incremental<F>(
        &self,
        query: Option<&str>,
        filter: SearchFilterObject,
        max_items: usize,
        stop_before_edited: Option<&str>,
        mut on_batch: F,
    ) -> Result<SearchResponse>
    where
        F: FnMut(usize, usize, usize),
    {
        let mut all_pages = Vec::new();
        let mut all_dbs = Vec::new();
        let mut cursor: Option<String> = None;
        let limit = max_items.max(1);
        let mut batch_num = 0usize;

        loop {
            batch_num += 1;
            let batch = self
                .search(query, filter, 100.min(limit), cursor.as_deref())
                .await?;

            // Check if this batch crossed our previous sync watermark (results are sorted newest-first)
            let hit_watermark = if let Some(wm) = stop_before_edited.filter(|s| !s.is_empty()) {
                let mut oldest_in_batch: Option<&str> = None;
                for p in &batch.pages {
                    if let Some(ts) = p.last_edited_time.as_deref().filter(|s| !s.is_empty()) {
                        if oldest_in_batch.is_none_or(|cur| ts < cur) {
                            oldest_in_batch = Some(ts);
                        }
                    }
                }
                for d in &batch.databases {
                    if let Some(ts) = d.last_edited_time.as_deref().filter(|s| !s.is_empty()) {
                        if oldest_in_batch.is_none_or(|cur| ts < cur) {
                            oldest_in_batch = Some(ts);
                        }
                    }
                }
                oldest_in_batch.is_some_and(|oldest| oldest < wm)
            } else {
                false
            };

            all_pages.extend(batch.pages);
            all_dbs.extend(batch.databases);
            on_batch(batch_num, all_pages.len(), all_dbs.len());

            if hit_watermark
                || !batch.has_more
                || batch.next_cursor.is_none()
                || all_pages.len() + all_dbs.len() >= limit
            {
                return Ok(SearchResponse {
                    pages: all_pages,
                    databases: all_dbs,
                    has_more: !hit_watermark && batch.has_more,
                    next_cursor: if hit_watermark {
                        None
                    } else {
                        batch.next_cursor
                    },
                });
            }
            cursor = batch.next_cursor;
        }
    }

    /// `GET /v1/pages/{page_id}`
    pub async fn get_page(&self, page_id: &str) -> Result<NotionPage> {
        let id = normalize_notion_id(page_id);
        let workspace_id = self.auth.active_workspace_id().await;
        let val = self
            .request_json(Method::GET, &format!("/pages/{id}"), None)
            .await?;
        parse_notion_page(&val, &workspace_id)
    }

    /// `POST /v1/pages`
    pub async fn create_page(&self, mut payload: Value) -> Result<NotionPage> {
        chunk_payload(&mut payload)?;
        let workspace_id = self.auth.active_workspace_id().await;
        let val = self
            .request_json(Method::POST, "/pages", Some(payload))
            .await?;
        parse_notion_page(&val, &workspace_id)
    }

    /// `PATCH /v1/pages/{page_id}`
    pub async fn update_page(&self, page_id: &str, mut payload: Value) -> Result<NotionPage> {
        chunk_payload(&mut payload)?;
        let id = normalize_notion_id(page_id);
        let workspace_id = self.auth.active_workspace_id().await;
        let val = self
            .request_json(Method::PATCH, &format!("/pages/{id}"), Some(payload))
            .await?;
        parse_notion_page(&val, &workspace_id)
    }

    /// Archives or unarchives a page via `PATCH /v1/pages/{page_id}`.
    pub async fn set_page_archived(&self, page_id: &str, archived: bool) -> Result<NotionPage> {
        self.update_page(page_id, json!({ "archived": archived }))
            .await
    }

    /// Moves a page to a new parent via `POST /v1/pages/{page_id}/move` (API version `2026-03-11`).
    ///
    /// Notion's move endpoint accepts `{ "type": "page_id", "page_id": target_id }` or
    /// `{ "type": "data_source_id", "data_source_id": target_id }` (moving to workspace root is
    /// not supported by the Notion REST API).
    pub async fn move_page(&self, page_id: &str, parent: Value) -> Result<Value> {
        let id = normalize_notion_id(page_id);
        self.request_json_version(
            Method::POST,
            &format!("/pages/{id}/move"),
            Some(json!({ "parent": parent })),
            "2026-03-11",
        )
        .await
    }

    /// Fetches a complete `NotionPageDetail` (page metadata + recursive blocks + comments) in parallel.
    pub async fn fetch_page_detail(&self, page_id: &str) -> Result<NotionPageDetail> {
        let id = normalize_notion_id(page_id);
        let (page_res, blocks_res, comments_res) = tokio::join!(
            self.get_page(&id),
            self.fetch_block_tree(&id, None),
            self.list_comments(&id),
        );
        let mut page = page_res?;
        let blocks = blocks_res?;
        let (comments, comments_error) = match comments_res {
            Ok(comments) => (comments, None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        let plain_text = blocks_to_plain_text(&blocks);
        let markdown = blocks_to_markdown(&blocks);
        let media = collect_media_refs(&blocks);
        page.plain_text = plain_text;
        Ok(NotionPageDetail {
            page,
            blocks,
            comments,
            comments_error,
            markdown,
            media,
        })
    }

    /// Fetches blocks & comments in parallel for an already-fetched `NotionPage`.
    pub async fn fetch_page_detail_with_page(
        &self,
        mut page: NotionPage,
    ) -> Result<NotionPageDetail> {
        let id = normalize_notion_id(&page.id);
        let (blocks_res, comments_res) =
            tokio::join!(self.fetch_block_tree(&id, None), self.list_comments(&id),);
        let blocks = blocks_res?;
        let (comments, comments_error) = match comments_res {
            Ok(comments) => (comments, None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        page.plain_text = blocks_to_plain_text(&blocks);
        let markdown = blocks_to_markdown(&blocks);
        let media = collect_media_refs(&blocks);
        Ok(NotionPageDetail {
            page,
            blocks,
            comments,
            comments_error,
            markdown,
            media,
        })
    }

    /// Page metadata and block tree only; never calls /v1/comments.
    pub async fn fetch_page_body(
        &self,
        page_id: &str,
        known_page: Option<NotionPage>,
    ) -> Result<(NotionPage, Vec<NotionBlock>)> {
        let id = normalize_notion_id(page_id);
        let (mut page, blocks) = match known_page {
            Some(page) => {
                let blocks = self.fetch_block_tree(&id, None).await?;
                (page, blocks)
            }
            None => {
                let (page_res, blocks_res) =
                    tokio::join!(self.get_page(&id), self.fetch_block_tree(&id, None),);
                (page_res?, blocks_res?)
            }
        };
        page.plain_text = blocks_to_plain_text(&blocks);
        Ok((page, blocks))
    }
}
