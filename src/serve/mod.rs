//! Local HTTP JSON API server (`notion serve`, default `127.0.0.1:8791`) powered by `axum`
//! and [`bitefoundry_serve`].
//!
//! Endpoints:
//! - `GET /health`
//! - `GET /api/v1/whoami`
//! - `GET /api/v1/workspaces`
//! - `GET /api/v1/search`
//! - `GET /api/v1/pages`, `POST /api/v1/pages`
//! - `GET /api/v1/pages/{id}`, `PATCH /api/v1/pages/{id}`
//! - `GET /api/v1/pages/{id}/blocks`, `POST /api/v1/pages/{id}/blocks`
//! - `PUT /api/v1/pages/{id}/markdown`
//! - `PATCH /api/v1/blocks/{id}`, `DELETE /api/v1/blocks/{id}`
//! - `GET /api/v1/databases`
//! - `POST /api/v1/databases/{id}/query`
//! - `POST /api/v1/databases/{id}/items`
//! - `GET /api/v1/pages/{id}/comments`, `POST /api/v1/pages/{id}/comments`
//! - `POST /api/v1/sync`

mod routes;
mod types;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use anyhow::{bail, Context, Result};
use axum::{
    http::StatusCode,
    routing::{get, patch, post, put},
    Router,
};
pub use bitefoundry_serve::ApiError;
use bitefoundry_serve::{
    harden_router, shutdown_signal, validate_bind_and_auth, AuthConfig, HardenedServeConfig,
    RequestGuardConfig, ServeAuth, DEFAULT_BIND,
};
use tokio::net::TcpListener;

use crate::{auth::AuthManager, config::AppConfig, notion::NotionClient, storage::Storage};

pub struct ApiState {
    pub config: AppConfig,
    pub auth: AuthManager,
    pub client: NotionClient,
    pub storage: Storage,
    pub api_key: Option<String>,
}

/// Environment variable read when `--api-key` is not passed (keeps the key out of the process list).
pub const SERVE_API_KEY_ENV: &str = "NOTION_SERVE_API_KEY";

/// Request-guard settings for the HTTP API router.
///
/// The default allows only loopback `Host` names and no browser origins, which is what
/// [`build_router`] uses.
#[derive(Debug, Clone)]
pub struct ServeOptions {
    /// Extra `Host` names accepted besides `127.0.0.1`, `localhost` and `::1` (port ignored).
    pub allowed_hosts: Vec<String>,
    /// Exact browser origins (`scheme://host[:port]`) that may call the API cross-origin.
    pub cors_origins: Vec<String>,
    /// When false the `Host` header is not checked (non-loopback bind without `--allowed-host`).
    pub enforce_host: bool,
    /// Lists and runs MCP write tools on `POST /mcp` (`--mcp-allow-write`).
    pub mcp_allow_write: bool,
    /// Output budget of one `POST /mcp` tool result (`--mcp-max-output-chars`).
    pub mcp_max_output_chars: usize,
}

impl Default for ServeOptions {
    fn default() -> Self {
        Self {
            allowed_hosts: Vec::new(),
            cors_origins: Vec::new(),
            enforce_host: true,
            mcp_allow_write: false,
            mcp_max_output_chars: bitefoundry_mcp::DEFAULT_MAX_OUTPUT_CHARS,
        }
    }
}

/// Runtime inputs of `notion serve` that come from the command line.
#[derive(Debug, Clone, Default)]
pub struct ServeArgs {
    pub api_key: Option<String>,
    pub allow_keyless: bool,
    pub allowed_hosts: Vec<String>,
    pub cors_origins: Vec<String>,
    pub mcp_allow_write: bool,
    pub mcp_max_output_chars: usize,
}

/// How `/api/v1/*` is protected for one `notion serve` run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyMode {
    /// Key passed with `--api-key` or `NOTION_SERVE_API_KEY`.
    Provided(String),
    /// No key was given on a loopback bind: a random key valid for this run.
    Generated(String),
    /// `--allow-keyless` on a loopback bind.
    Keyless,
}

/// Decides the API key for a run using [`bitefoundry_serve::validate_bind_and_auth`].
/// Pure so it can be tested without binding a socket.
pub fn resolve_serve_key(
    flag: Option<&str>,
    env: Option<&str>,
    allow_keyless: bool,
    is_loopback: bool,
    host: &str,
) -> Result<KeyMode> {
    let given = [flag, env]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|key| !key.is_empty())
        .map(str::to_string);
    let bind = if is_loopback {
        DEFAULT_BIND.to_string()
    } else {
        host.to_string()
    };
    let shared_opts = bitefoundry_serve::ServeOptions {
        bind,
        port: 0,
        token: given.clone(),
        allow_keyless: allow_keyless && given.is_none(),
        allowed_origins: Vec::new(),
        accept_x_api_key: true,
        foreign_host_status: StatusCode::FORBIDDEN,
    };
    let (_addr, auth) =
        validate_bind_and_auth(&shared_opts).map_err(|err| anyhow::anyhow!("{err}"))?;
    Ok(match auth {
        ServeAuth::Token(key) => KeyMode::Provided(key),
        ServeAuth::GeneratedToken(key) => KeyMode::Generated(key),
        ServeAuth::Keyless => KeyMode::Keyless,
    })
}

fn is_valid_allowed_host(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.ends_with(':')
        || trimmed.contains(['/', '@', '?', '#', '\\', ' '])
        || trimmed.bytes().any(|b| b.is_ascii_control())
    {
        return false;
    }
    if trimmed.parse::<std::net::Ipv6Addr>().is_ok() {
        return true;
    }
    url::Url::parse(&format!("http://{trimmed}")).is_ok_and(|parsed| {
        parsed.host().is_some()
            && parsed.path() == "/"
            && parsed.query().is_none()
            && parsed.fragment().is_none()
            && parsed.username().is_empty()
            && parsed.password().is_none()
    })
}

pub(super) fn map_anyhow_error(err: anyhow::Error) -> ApiError {
    let msg = err.to_string();
    let conflict = err.chain().any(|cause| {
        cause
            .downcast_ref::<crate::models::CodedError>()
            .is_some_and(|coded| coded.code == "conflict")
    });
    let status = err
        .chain()
        .find_map(|cause| cause.downcast_ref::<crate::notion::NotionApiError>())
        .and_then(|api| StatusCode::from_u16(api.status).ok())
        .or(conflict.then_some(StatusCode::CONFLICT))
        .unwrap_or_else(|| {
            let lower = msg.to_ascii_lowercase();
            if lower.contains("not found") || lower.contains("404") {
                StatusCode::NOT_FOUND
            } else if lower.contains("empty")
                || lower.contains("invalid")
                || lower.contains("required")
            {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        });
    let code = match status {
        StatusCode::BAD_REQUEST => "bad_request",
        StatusCode::UNAUTHORIZED => "unauthorized",
        StatusCode::FORBIDDEN => "forbidden",
        StatusCode::NOT_FOUND => "not_found",
        StatusCode::CONFLICT => "conflict",
        StatusCode::TOO_MANY_REQUESTS => "rate_limited",
        _ if status.is_client_error() => "client_error",
        _ => "internal_error",
    };
    ApiError::new(status, code, msg)
}

fn build_inner_router(state: Arc<ApiState>) -> Router {
    Router::new()
        .route("/health", get(routes::health_handler))
        .route("/api/v1/whoami", get(routes::whoami_handler))
        .route("/api/v1/workspaces", get(routes::workspaces_handler))
        .route("/api/v1/search", get(routes::search_handler))
        .route(
            "/api/v1/pages",
            get(routes::list_pages_handler).post(routes::create_page_handler),
        )
        .route(
            "/api/v1/pages/{id}",
            get(routes::get_page_handler).patch(routes::patch_page_handler),
        )
        .route(
            "/api/v1/pages/{id}/blocks",
            get(routes::get_page_blocks_handler).post(routes::append_page_blocks_handler),
        )
        .route(
            "/api/v1/pages/{id}/markdown",
            put(routes::replace_page_markdown_handler),
        )
        .route(
            "/api/v1/blocks/{id}",
            patch(routes::patch_block_handler).delete(routes::delete_block_handler),
        )
        .route("/api/v1/databases", get(routes::list_databases_handler))
        .route(
            "/api/v1/databases/{id}/query",
            post(routes::query_database_handler),
        )
        .route(
            "/api/v1/databases/{id}/items",
            post(routes::create_database_item_handler),
        )
        .route(
            "/api/v1/pages/{id}/comments",
            get(routes::list_comments_handler).post(routes::add_comment_handler),
        )
        .route("/api/v1/sync", post(routes::sync_handler))
        .with_state(state)
}

pub fn build_router(state: Arc<ApiState>) -> Router {
    build_router_with(state, ServeOptions::default())
}

/// `build_router` with explicit `Host` / origin settings (used by `notion serve`).
pub fn build_router_with(state: Arc<ApiState>, options: ServeOptions) -> Router {
    let auth = match state
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(str::to_string)
    {
        Some(key) => ServeAuth::Token(key),
        None => ServeAuth::Keyless,
    };
    let guard = RequestGuardConfig::new(
        options.enforce_host,
        &options.cors_origins,
        StatusCode::FORBIDDEN,
    )
    .with_allowed_hosts(options.allowed_hosts);
    let auth_cfg = AuthConfig::new(auth).with_accept_x_api_key(true);
    let hardened_cfg = HardenedServeConfig::new(guard, auth_cfg);
    let mcp = crate::mcp::http_router(
        state.config.clone(),
        state.auth.clone(),
        state.client.clone(),
        state.storage.clone(),
        options.mcp_allow_write,
        options.mcp_max_output_chars,
    );
    harden_router(build_inner_router(state).merge(mcp), &hardened_cfg)
}

pub async fn run(
    config: AppConfig,
    auth: AuthManager,
    client: NotionClient,
    storage: Storage,
    host: &str,
    port: u16,
    args: ServeArgs,
) -> Result<()> {
    let env_key = std::env::var(SERVE_API_KEY_ENV).ok();
    let given_key = [args.api_key.as_deref(), env_key.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|key| !key.is_empty())
        .map(str::to_string);

    let shared_opts = bitefoundry_serve::ServeOptions {
        bind: host.to_string(),
        port,
        token: given_key.clone(),
        allow_keyless: args.allow_keyless && given_key.is_none(),
        allowed_origins: args.cors_origins.clone(),
        accept_x_api_key: true,
        foreign_host_status: StatusCode::FORBIDDEN,
    };
    let (addr, serve_auth) = validate_bind_and_auth(&shared_opts)
        .map_err(|err| anyhow::anyhow!("{err}"))
        .context("Invalid notion serve configuration")?;

    for allowed in &args.allowed_hosts {
        if !is_valid_allowed_host(allowed) {
            bail!("Invalid --allowed-host {allowed:?}: expected a host name or IP address");
        }
    }

    let mut allowed_hosts = args.allowed_hosts.clone();
    allowed_hosts.push(host.to_string());
    let options = ServeOptions {
        // A wildcard bind such as 0.0.0.0 cannot enumerate its valid names, and that mode
        // always requires a key, so the Host check there is opt-in through --allowed-host.
        enforce_host: addr.ip().is_loopback() || !args.allowed_hosts.is_empty(),
        allowed_hosts,
        cors_origins: args.cors_origins,
        mcp_allow_write: args.mcp_allow_write,
        mcp_max_output_chars: args.mcp_max_output_chars,
    };

    let state = Arc::new(ApiState {
        config,
        auth,
        client,
        storage,
        api_key: serve_auth.token().map(str::to_string),
    });
    let app = build_router_with(state, options);
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("Failed to bind HTTP API server on {addr}"))?;
    let local_addr = listener
        .local_addr()
        .with_context(|| format!("Failed to inspect bound address on {addr}"))?;

    // All notices go to stderr; the generated key is shown once and never stored.
    match &serve_auth {
        ServeAuth::Token(_) => {}
        ServeAuth::GeneratedToken(key) => {
            eprintln!("API key (generated, valid for this run): {key}");
            eprintln!(
                "Send it as `Authorization: Bearer <key>` or `x-api-key: <key>`. Pass --api-key or set {SERVE_API_KEY_ENV} to choose your own; --allow-keyless turns the key off."
            );
        }
        ServeAuth::Keyless => {
            eprintln!(
                "Warning: --allow-keyless is set; any local process can call this API without a key."
            );
        }
    }
    eprintln!("@bitefoundry/notion HTTP API listening on http://{local_addr}");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("HTTP API server error")
}
