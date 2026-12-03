use std::time::Duration;

use anyhow::Result;
use reqwest::{
    header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER},
    Method, StatusCode,
};
use serde_json::{json, Value};
use tokio::time::Instant;

use crate::config::NOTION_API_VERSION;

use super::{
    NotionApiError, NotionClient, MAX_RETRIES, MIN_RETRY_AFTER_SECS, STATUS_SERVICE_OVERLOAD,
};

impl NotionClient {
    /// Remaining cooldown recorded from the most recent HTTP 429/529 `Retry-After` response.
    pub fn rate_limit_remaining(&self) -> Duration {
        self.rate_limit_remaining_at(Instant::now())
    }

    fn rate_limit_remaining_at(&self, now: Instant) -> Duration {
        let guard = self
            .rate_limit_until
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .and_then(|until| until.checked_duration_since(now))
            .unwrap_or(Duration::ZERO)
    }

    pub(super) fn record_rate_limit_wait(&self, wait: Duration) {
        self.record_rate_limit_wait_at(Instant::now(), wait);
    }

    pub(super) fn record_rate_limit_wait_at(&self, now: Instant, wait: Duration) {
        let target = now + wait;
        let mut guard = self
            .rate_limit_until
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.is_none_or(|cur| target > cur) {
            *guard = Some(target);
        }
    }

    pub(super) async fn wait_for_rate_limit_cooldown(&self) {
        self.wait_for_rate_limit_cooldown_with(Instant::now, tokio::time::sleep)
            .await;
    }

    pub(super) async fn wait_for_rate_limit_cooldown_with<N, S, Fut>(
        &self,
        mut now_fn: N,
        mut sleep_fn: S,
    ) where
        N: FnMut() -> Instant,
        S: FnMut(Duration) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        loop {
            let remaining = self.rate_limit_remaining_at(now_fn());
            if remaining.is_zero() {
                return;
            }
            sleep_fn(remaining).await;
        }
    }

    pub(super) fn parse_retry_after_header(
        raw: Option<&str>,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Duration {
        let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Duration::from_secs(1);
        };
        if let Ok(secs) = trimmed.parse::<f64>() {
            if secs.is_finite() && secs >= 0.0 {
                if let Ok(dur) = Duration::try_from_secs_f64(secs.max(MIN_RETRY_AFTER_SECS)) {
                    return dur;
                }
            }
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(trimmed) {
            let delta = dt.with_timezone(&chrono::Utc).signed_duration_since(now);
            let secs = (delta.num_milliseconds() as f64) / 1000.0;
            if secs.is_finite() {
                if let Ok(dur) = Duration::try_from_secs_f64(secs.max(MIN_RETRY_AFTER_SECS)) {
                    return dur;
                }
            }
        }
        Duration::from_secs(1)
    }

    fn parse_retry_after(resp: &reqwest::Response) -> Duration {
        let raw = resp
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok());
        Self::parse_retry_after_header(raw, chrono::Utc::now())
    }

    /// Executes an authenticated Notion REST API request with HTTP 429 (`Retry-After`) and 5xx retry.
    pub(super) async fn request_json(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value> {
        self.request_json_version(method, path, body, NOTION_API_VERSION)
            .await
    }

    pub(super) async fn request_json_version(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        version: &str,
    ) -> Result<Value> {
        let token = self.auth.access_token().await?;
        let url = if path.starts_with("http://") || path.starts_with("https://") {
            path.to_string()
        } else {
            format!("{}/{}", self.api_base_url, path.trim_start_matches('/'))
        };

        // A gateway error or timeout can arrive after a write has already landed.
        let can_replay = match method {
            Method::POST => {
                let mut segments = path.trim_start_matches('/').split('/');
                path == "/search"
                    || matches!(
                        (segments.next(), segments.next(), segments.next(), segments.next()),
                        (Some("databases" | "data_sources"), Some(id), Some("query"), None) if !id.is_empty()
                    )
            }
            Method::PATCH => !path.ends_with("/children"),
            _ => true,
        };
        let mut attempt = 0usize;
        loop {
            self.wait_for_rate_limit_cooldown().await;

            let mut req = self
                .http
                .request(method.clone(), &url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header("Notion-Version", version);
            if let Some(ref payload) = body {
                req = req.header(CONTENT_TYPE, "application/json").json(payload);
            }

            let resp = match req.send().await {
                Ok(r) => r,
                Err(err)
                    if attempt < MAX_RETRIES
                        && ((err.is_connect() && !err.is_timeout())
                            || (can_replay && err.is_timeout())) =>
                {
                    attempt += 1;
                    tokio::time::sleep(Duration::from_millis(250 * (1u64 << attempt.min(4)))).await;
                    continue;
                }
                Err(err) => {
                    return Err(crate::http::transport_error(
                        err,
                        format!("Notion API request failed: {method} {url}"),
                    ));
                }
            };

            let status = resp.status();
            if status == StatusCode::TOO_MANY_REQUESTS {
                let wait = Self::parse_retry_after(&resp);
                self.record_rate_limit_wait(wait);
                if attempt < MAX_RETRIES {
                    attempt += 1;
                    continue;
                }
            }

            if status.as_u16() == STATUS_SERVICE_OVERLOAD {
                let wait = Self::parse_retry_after(&resp);
                let text = resp.text().await.unwrap_or_default();
                let parsed: Value =
                    serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
                let code = parsed
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("service_overload");
                if code != "public_api_request_blocked" {
                    self.record_rate_limit_wait(wait);
                    if can_replay && attempt < MAX_RETRIES {
                        attempt += 1;
                        continue;
                    }
                }
                let msg = parsed
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| text.trim());
                return Err(NotionApiError {
                    status: status.as_u16(),
                    code: code.to_string(),
                    message: msg.to_string(),
                }
                .into());
            }

            if matches!(
                status,
                StatusCode::BAD_GATEWAY
                    | StatusCode::SERVICE_UNAVAILABLE
                    | StatusCode::GATEWAY_TIMEOUT
            ) && can_replay
                && attempt < MAX_RETRIES
            {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(300 * (1u64 << attempt.min(4)))).await;
                continue;
            }

            let text = resp.text().await.unwrap_or_default();
            let parsed: Value =
                serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));

            if !status.is_success() {
                let code = parsed
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("api_error");
                let msg = parsed
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| text.trim());
                return Err(NotionApiError {
                    status: status.as_u16(),
                    code: code.to_string(),
                    message: msg.to_string(),
                }
                .into());
            }

            return Ok(parsed);
        }
    }
}
