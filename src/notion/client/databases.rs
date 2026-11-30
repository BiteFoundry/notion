use anyhow::Result;
use reqwest::Method;
use serde_json::{json, Value};

use crate::{
    models::{normalize_notion_id, NotionDatabase, NotionPage},
    parser::{parse_notion_database, parse_notion_page},
};

use super::NotionClient;

impl NotionClient {
    /// `GET /v1/databases/{database_id}`
    pub async fn get_database(&self, database_id: &str) -> Result<NotionDatabase> {
        let id = normalize_notion_id(database_id);
        let workspace_id = self.auth.active_workspace_id().await;
        let val = self
            .request_json(Method::GET, &format!("/databases/{id}"), None)
            .await?;
        parse_notion_database(&val, &workspace_id)
    }

    /// `POST /v1/databases/{database_id}/query` (single page)
    pub async fn query_database(
        &self,
        database_id: &str,
        filter: Option<Value>,
        sorts: Option<Value>,
        page_size: usize,
        start_cursor: Option<&str>,
    ) -> Result<(Vec<NotionPage>, bool, Option<String>)> {
        let id = normalize_notion_id(database_id);
        let workspace_id = self.auth.active_workspace_id().await;
        let mut body = serde_json::Map::new();
        if let Some(f) = filter {
            body.insert("filter".into(), f);
        }
        if let Some(s) = sorts {
            body.insert("sorts".into(), s);
        }
        body.insert("page_size".into(), json!(page_size.clamp(1, 100)));
        if let Some(c) = start_cursor {
            body.insert("start_cursor".into(), json!(c));
        }
        let val = self
            .request_json(
                Method::POST,
                &format!("/databases/{id}/query"),
                Some(Value::Object(body)),
            )
            .await?;

        let mut pages = Vec::new();
        if let Some(results) = val.get("results").and_then(Value::as_array) {
            for item in results {
                if let Ok(p) = parse_notion_page(item, &workspace_id) {
                    pages.push(p);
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
        Ok((pages, has_more, next_cursor))
    }

    /// Paginated `POST /v1/databases/{database_id}/query` returning `(rows, has_more, next_cursor)`.
    pub async fn query_database_all_with_meta(
        &self,
        database_id: &str,
        filter: Option<Value>,
        sorts: Option<Value>,
        max_rows: usize,
        start_cursor: Option<&str>,
    ) -> Result<(Vec<NotionPage>, bool, Option<String>)> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = start_cursor.map(str::to_owned);
        let limit = max_rows.max(1);
        let mut last_has_more = false;
        let mut last_next_cursor: Option<String> = None;
        loop {
            let remaining = limit.saturating_sub(all.len());
            if remaining == 0 {
                break;
            }
            let (rows, has_more, next_cursor) = self
                .query_database(
                    database_id,
                    filter.clone(),
                    sorts.clone(),
                    100.min(remaining),
                    cursor.as_deref(),
                )
                .await?;
            all.extend(rows);
            if !has_more || next_cursor.is_none() {
                last_has_more = has_more;
                last_next_cursor = if has_more { next_cursor } else { None };
                break;
            }
            if all.len() >= limit {
                last_has_more = true;
                last_next_cursor = next_cursor;
                break;
            }
            cursor = next_cursor;
        }
        Ok((all, last_has_more, last_next_cursor))
    }
}
