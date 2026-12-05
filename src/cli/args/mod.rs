//! CLI argument definitions (`clap`) and hyphen-literal normalization helpers.

mod normalize;
mod subcommands;

use std::{ffi::OsString, path::PathBuf};

use anyhow::Result;
use clap::{Parser, Subcommand};
use serde_json::{json, Value};

use crate::{config::DEFAULT_SERVE_PORT, models::CodedError, notion::NotionApiError};

pub(super) use normalize::normalize_cli_args;
pub use subcommands::{
    BlocksCommand, CommentsCommand, DaemonCommand, DbCommand, PagesCommand, UsersCommand,
    WorkspacesCommand,
};

#[derive(Debug, Parser)]
#[command(
    name = "notion",
    version,
    about = "Notion terminal client & AI agent toolkit (CLI · TUI · HTTP API · MCP)",
    long_about = "Notion-native terminal workspace: Pages, Interactive Blocks, Databases (Table/Board/List), Comments & Multi-Workspace.\nRun without arguments to open the interactive Notion TUI."
)]
pub struct Cli {
    /// Override active workspace profile name (or set NOTION_WORKSPACE)
    #[arg(long, short = 'w', global = true)]
    pub workspace: Option<String>,

    /// Override TUI color theme for this session (e.g. default, midnight-dark, nord, dracula, or custom .toml name)
    #[arg(long, global = true)]
    pub theme: Option<String>,

    /// Use pure 7-bit ASCII glyphs instead of Unicode icons (also enabled by BITEFOUNDRY_ASCII=1 or TERM=dumb)
    #[arg(long, global = true)]
    pub no_nerd_fonts: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Sign in to Notion via Internal Integration Token (default) or Public OAuth 2.0 (`--oauth`)
    #[command(visible_alias = "in")]
    Login {
        /// Internal Integration Token (`ntn_...` or `secret_...`)
        #[arg(long)]
        token: Option<String>,
        /// Use Public OAuth 2.0 loopback flow instead of internal integration token
        #[arg(long)]
        oauth: bool,
        #[arg(long)]
        client_id: Option<String>,
        #[arg(long)]
        client_secret: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        redirect_uri: Option<String>,
        /// Do not auto-open the web browser during login
        #[arg(long)]
        no_browser: bool,
        /// Do not print a terminal QR code during login
        #[arg(long)]
        no_qr: bool,
        /// Keep the current active workspace instead of switching to the new profile
        #[arg(long)]
        no_activate: bool,
        #[arg(long)]
        json: bool,
    },
    /// Remove stored credentials for the active (or `--workspace`) profile
    #[command(visible_alias = "out")]
    Logout {
        #[arg(long)]
        json: bool,
    },
    /// Show currently authenticated Notion bot/user and active workspace
    Whoami {
        #[arg(long)]
        json: bool,
    },
    /// Manage multi-workspace profiles (`list`, `use`, `add`, `remove`)
    #[command(visible_alias = "ws")]
    Workspaces {
        #[command(subcommand)]
        action: WorkspacesCommand,
    },
    /// Search Notion pages and databases (local SQLite FTS5 + Korean <3 char LIKE, or `--remote`)
    Search {
        query: String,
        #[arg(long)]
        remote: bool,
        #[arg(long)]
        offline: bool,
        #[arg(long, default_value_t = 30)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Work with Notion pages (`list`, `get`, `create`, `append`, `edit`, `export`, `archive`)
    Pages {
        #[command(subcommand)]
        action: PagesCommand,
    },
    /// Work with Notion blocks (`list`, `append`, `toggle`, `delete`)
    Blocks {
        #[command(subcommand)]
        action: BlocksCommand,
    },
    /// Work with Notion databases (`list`, `get`, `query`, `create-item`, `update-item`)
    Db {
        #[command(subcommand)]
        action: DbCommand,
    },
    /// List or post Notion page comments
    Comments {
        #[command(subcommand)]
        action: CommentsCommand,
    },
    /// List Notion workspace users (`list`)
    Users {
        #[command(subcommand)]
        action: UsersCommand,
    },
    /// Download a Notion media URL or image/file/pdf block ID to local disk
    Download {
        target: String,
        #[arg(long)]
        out_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Synchronize workspace pages & databases into local SQLite WAL + FTS5 cache. Streams every accessible object into the cache on the first run; later runs stop at the last synced edit time.
    Sync {
        /// Force a full rescan instead of incremental `last_edited_time` sync
        #[arg(long)]
        full: bool,
        #[arg(long)]
        json: bool,
    },
    /// Manage optional single-instance background sync daemon
    Daemon {
        #[command(subcommand)]
        action: DaemonCommand,
    },
    /// Start local HTTP JSON API server (default `127.0.0.1:8791`)
    #[command(visible_alias = "api")]
    Serve {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = DEFAULT_SERVE_PORT)]
        port: u16,
        /// API key required on `/api/v1/*` (or set `NOTION_SERVE_API_KEY`); generated per run when omitted
        #[arg(long)]
        api_key: Option<String>,
        /// Serve without an API key (loopback binds only)
        #[arg(long, alias = "no-auth")]
        allow_keyless: bool,
        /// Extra `Host` header name to accept besides loopback names (repeatable)
        #[arg(long, value_name = "HOST")]
        allowed_host: Vec<String>,
        /// Exact browser origin allowed to call the API with CORS, e.g. `https://app.example.com` (repeatable)
        #[arg(long, alias = "allowed-origin", value_name = "ORIGIN")]
        cors_origin: Vec<String>,
        /// List and run write tools on `POST /mcp` (read-only by default)
        #[arg(long)]
        mcp_allow_write: bool,
        /// Character budget for one `POST /mcp` tool result before truncation
        #[arg(long, default_value_t = bitefoundry_mcp::DEFAULT_MAX_OUTPUT_CHARS)]
        mcp_max_output_chars: usize,
    },
    /// Run stdio JSON-RPC 2.0 MCP server
    #[command(visible_alias = "mcp-server")]
    Mcp {
        /// Hide write tools and reject direct calls to them
        #[arg(long)]
        read_only: bool,
        /// Character budget for tool output before truncation
        #[arg(long, default_value_t = crate::mcp::DEFAULT_MAX_OUTPUT_CHARS)]
        max_output_chars: usize,
    },
    /// Open the interactive Notion Terminal UI
    Tui,
    /// Diagnose configuration, SQLite WAL/FTS5, keyring, terminal image protocol, and optional online API check
    Doctor {
        #[arg(long, visible_alias = "probe")]
        online: bool,
        #[arg(long)]
        json: bool,
    },
    /// Check for or install the latest GitHub Release binary
    #[command(visible_alias = "self-update")]
    Update {
        #[arg(long)]
        check: bool,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
}

pub fn try_fast_help_or_version() -> Option<Result<()>> {
    let args: Vec<String> = std::env::args().collect();
    let version = bitefoundry_runtime::cli::try_fast_help_or_version(
        &args,
        "notion",
        env!("CARGO_PKG_VERSION"),
    )?;
    println!("{version}");
    Some(Ok(()))
}

pub fn parse_cli_from<I, T>(args: I) -> std::result::Result<Cli, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let raw: Vec<OsString> = args.into_iter().map(Into::into).collect();
    let normalized = normalize_cli_args(raw);
    Cli::try_parse_from(normalized)
}

pub(super) fn leaf_json_flag(mut matches: &clap::ArgMatches) -> bool {
    while let Some((_, sub)) = matches.subcommand() {
        matches = sub;
    }
    matches
        .try_get_one::<bool>("json")
        .ok()
        .flatten()
        .copied()
        .unwrap_or(false)
}

pub(super) fn error_envelope(err: &anyhow::Error) -> Value {
    let message = format!("{err:#}");
    if let Some(ce) = err.chain().find_map(|c| c.downcast_ref::<CodedError>()) {
        let mut obj = serde_json::Map::new();
        obj.insert("code".into(), json!(ce.code));
        obj.insert("message".into(), json!(message));
        if let Some(details) = &ce.details {
            obj.insert("details".into(), details.clone());
        }
        return json!({ "ok": false, "error": Value::Object(obj) });
    }
    let code = err
        .chain()
        .find_map(|c| c.downcast_ref::<NotionApiError>())
        .map(|e| e.code.as_str())
        .unwrap_or("error");
    json!({
        "ok": false,
        "error": {
            "code": code,
            "message": message,
        }
    })
}
