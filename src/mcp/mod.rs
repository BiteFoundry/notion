//! Standalone Notion stdio MCP (Model Context Protocol, JSON-RPC 2.0) server (`notion mcp`),
//! powered by [`bitefoundry_mcp`].
//!
//! Exposes 20 Notion page, block, database, user, and workspace tools:
//! `whoami`, `list_workspaces`, `list_users`, `search_pages`, `get_page`, `get_page_blocks`,
//! `create_page`, `update_page`, `append_blocks`, `update_block`, `toggle_todo`, `archive_page`,
//! `list_databases`, `query_database`, `create_database_item`, `update_database_item`,
//! `list_comments`, `add_comment`, `download_media`, `sync_now`.

mod catalog;
mod handlers;

#[cfg(test)]
mod tests;

use anyhow::Result;
use bitefoundry_mcp::{
    handle_json_line, run_stdio, tool_catalog, BoxFuture, McpError, McpHandler, McpServerConfig,
    McpToolDef, ToolCallOutput,
};
use serde_json::Value;

use crate::{auth::AuthManager, config::AppConfig, notion::NotionClient, storage::Storage};

const SERVER_NAME: &str = "notion-cli";

/// Returns the JSON tool catalog exposed by MCP `tools/list` (and verified by `tests/docs_sync.rs`).
pub fn tool_definitions() -> Vec<Value> {
    tool_catalog(&catalog::tool_defs(), false)
}

fn server_config() -> McpServerConfig {
    // Preserve full compact JSON text parity with `structuredContent` while enforcing
    // `bitefoundry_mcp`'s default 8 MiB `MAX_RPC_LINE_BYTES` bounded stdin line cap.
    McpServerConfig::new(SERVER_NAME, env!("CARGO_PKG_VERSION")).with_max_output_chars(usize::MAX)
}

struct NotionMcpHandler {
    config: AppConfig,
    auth: AuthManager,
    client: NotionClient,
    storage: Storage,
    tools: Vec<McpToolDef>,
}

impl NotionMcpHandler {
    fn new(config: AppConfig, auth: AuthManager, client: NotionClient, storage: Storage) -> Self {
        Self {
            config,
            auth,
            client,
            storage,
            tools: catalog::tool_defs(),
        }
    }
}

impl McpHandler for NotionMcpHandler {
    fn tools(&self) -> &[McpToolDef] {
        &self.tools
    }

    fn call_tool<'a>(
        &'a self,
        name: &'a str,
        args: Value,
    ) -> BoxFuture<'a, Result<ToolCallOutput, McpError>> {
        Box::pin(async move {
            match handlers::dispatch_tool(
                &self.config,
                &self.auth,
                &self.client,
                &self.storage,
                name,
                &args,
            )
            .await
            {
                Ok(value) => ToolCallOutput::json_structured(&value),
                Err(err) => Ok(ToolCallOutput::error(format!("Error: {err}"))),
            }
        })
    }
}

/// Runs the bounded stdio JSON-RPC 2.0 MCP server until stdin reaches EOF.
pub async fn run(
    config: AppConfig,
    auth: AuthManager,
    client: NotionClient,
    storage: Storage,
) -> Result<()> {
    let handler = NotionMcpHandler::new(config, auth, client, storage);
    run_stdio(server_config(), handler).await?;
    Ok(())
}

/// Handles a single JSON-RPC 2.0 MCP message and returns an optional JSON response
/// (`None` for notifications).
pub async fn handle_request_value(
    config: &AppConfig,
    auth: &AuthManager,
    client: &NotionClient,
    storage: &Storage,
    req: Value,
) -> Option<Value> {
    let line = serde_json::to_string(&req).ok()?;
    let handler = NotionMcpHandler::new(
        config.clone(),
        auth.clone(),
        client.clone(),
        storage.clone(),
    );
    let resp = handle_json_line(&line, &server_config(), &handler).await?;
    serde_json::from_str(&resp).ok()
}
