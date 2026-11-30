//! Typed async Notion REST API v1 client (`https://api.notion.com/v1`, `Notion-Version: 2022-06-28`).
//!
//! Features:
//! - Configurable base URL (supports mock Axum server for E2E tests)
//! - Automatic retry on HTTP 429 honoring `Retry-After` + transient 502/503/504 backoff
//! - Cursor pagination (`start_cursor` / `has_more`)
//! - Recursive block tree fetching with depth cap
//! - Automatic 100-block batching on `PATCH /v1/blocks/{block_id}/children`

mod blocks;
mod comments;
mod databases;
mod pages;
mod transport;

#[cfg(test)]
mod tests;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result};
use reqwest::StatusCode;
use tokio::time::Instant;

use crate::{
    auth::AuthManager,
    config::AppConfig,
    models::{NotionDatabase, NotionPage},
};

const MAX_RETRIES: usize = 4;
const DEFAULT_BLOCK_TREE_DEPTH: usize = 12;
const BLOCK_TREE_CONCURRENCY: usize = 3;
/// Comments carried inside a page detail. One extra comment is fetched to learn whether more exist.
pub const DETAIL_COMMENTS_LIMIT: usize = 2000;
const MAX_APPEND_BATCH_SIZE: usize = 100;
const STATUS_SERVICE_OVERLOAD: u16 = 529;
const MIN_RETRY_AFTER_SECS: f64 = 0.05;

#[derive(Debug, Clone)]
pub struct NotionApiError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl std::fmt::Display for NotionApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match StatusCode::from_u16(self.status) {
            Ok(st) => write!(
                f,
                "Notion API error (HTTP {st}, {}): {}",
                self.code, self.message
            ),
            Err(_) => write!(
                f,
                "Notion API error (HTTP {}, {}): {}",
                self.status, self.code, self.message
            ),
        }
    }
}

impl std::error::Error for NotionApiError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchFilterObject {
    All,
    Page,
    Database,
}

#[derive(Debug, Clone, Default)]
pub struct SearchResponse {
    pub pages: Vec<NotionPage>,
    pub databases: Vec<NotionDatabase>,
    pub has_more: bool,
    pub next_cursor: Option<String>,
}

#[derive(Clone)]
pub struct NotionClient {
    http: reqwest::Client,
    auth: AuthManager,
    api_base_url: String,
    rate_limit_until: Arc<Mutex<Option<Instant>>>,
}

impl NotionClient {
    pub fn new(config: &AppConfig, auth: AuthManager) -> Result<Self> {
        let http = crate::http::client_builder()?
            .timeout(Duration::from_secs(45))
            .connect_timeout(Duration::from_secs(15))
            .tcp_nodelay(true)
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_keepalive(Duration::from_secs(60))
            .user_agent(format!("notion-cli/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .context("Failed to initialize Notion HTTP client")?;
        Ok(Self {
            http,
            auth,
            api_base_url: config
                .effective_api_base_url()
                .trim_end_matches('/')
                .to_string(),
            rate_limit_until: Arc::new(Mutex::new(None)),
        })
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.api_base_url = base_url.into().trim_end_matches('/').to_string();
        self
    }

    pub fn base_url(&self) -> &str {
        &self.api_base_url
    }

    pub fn http_client(&self) -> &reqwest::Client {
        &self.http
    }

    pub fn auth(&self) -> &AuthManager {
        &self.auth
    }

    /// Returns `true` only when a Notion API error is an authoritative HTTP 404 `object_not_found`.
    /// Transient 5xx, 429, network, auth (401/403), or generic errors return `false`.
    pub fn is_authoritative_not_found(err: &anyhow::Error) -> bool {
        let msg = err.to_string();
        msg.contains("HTTP 404") && msg.contains("object_not_found")
    }
}
