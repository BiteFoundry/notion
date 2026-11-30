use anyhow::{bail, Context, Result};
use reqwest::Method;
use serde_json::{json, Value};

use crate::{
    models::{normalize_notion_id, NotionComment},
    notion::rich_text::chunk_payload,
    parser::parse_notion_comment,
};

use super::{NotionClient, DETAIL_COMMENTS_LIMIT};

impl NotionClient {
    /// `GET /v1/comments?block_id={id}` paginated up to `limit` starting at `cursor`.
    pub async fn list_comments_page(
        &self,
        block_id: &str,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<(Vec<NotionComment>, bool, Option<String>)> {
        if limit == 0 {
            bail!("Invalid limit 0: must be at least 1");
        }
        let id = normalize_notion_id(block_id);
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
                    "/comments?block_id={}&page_size={page_size}&start_cursor={}",
                    urlencoding::encode(&id),
                    urlencoding::encode(c)
                ),
                None => format!(
                    "/comments?block_id={}&page_size={page_size}",
                    urlencoding::encode(&id)
                ),
            };
            let val = self.request_json(Method::GET, &path, None).await?;
            if let Some(results) = val.get("results").and_then(Value::as_array) {
                for item in results {
                    out.push(parse_notion_comment(item, &id));
                }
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
                    .context("Notion comments response is missing its next cursor")?;
                if cur.as_deref() == Some(next) {
                    bail!("Notion comments response repeated its pagination cursor");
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
        Ok((out, last_has_more, last_next_cursor))
    }

    /// `GET /v1/comments?block_id={id}` (for page detail: up to `DETAIL_COMMENTS_LIMIT + 1`).
    pub async fn list_comments(&self, block_id: &str) -> Result<Vec<NotionComment>> {
        let (comments, _, _) = self
            .list_comments_page(block_id, DETAIL_COMMENTS_LIMIT + 1, None)
            .await?;
        Ok(comments)
    }

    /// `POST /v1/comments` (on a page or existing discussion thread)
    pub async fn add_comment(
        &self,
        page_id: Option<&str>,
        discussion_id: Option<&str>,
        text: &str,
    ) -> Result<NotionComment> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            bail!("Comment text cannot be empty");
        }
        let mut payload = serde_json::Map::new();
        if let Some(disc) = discussion_id.map(str::trim).filter(|s| !s.is_empty()) {
            payload.insert("discussion_id".into(), json!(disc));
        } else if let Some(pid) = page_id.map(str::trim).filter(|s| !s.is_empty()) {
            payload.insert(
                "parent".into(),
                json!({ "page_id": normalize_notion_id(pid) }),
            );
        } else {
            bail!("Either `page_id` or `discussion_id` is required to add a comment");
        }
        payload.insert(
            "rich_text".into(),
            json!([{ "type": "text", "text": { "content": trimmed } }]),
        );
        let mut payload = Value::Object(payload);
        chunk_payload(&mut payload)?;
        let val = self
            .request_json(Method::POST, "/comments", Some(payload))
            .await?;
        let pid = page_id.map(normalize_notion_id).unwrap_or_default();
        Ok(parse_notion_comment(&val, &pid))
    }
}
