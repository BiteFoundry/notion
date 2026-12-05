//! Standalone `@bitefoundry/notion` (`notion`) CLI parser, command dispatcher,
//! and shared domain operations used across CLI, HTTP API (`serve`), and MCP (`mcp`).

mod args;
mod blocks;
mod databases;
mod dispatch;
mod format;
mod pages;
mod props;
mod workspace;

#[cfg(test)]
mod tests;

use anyhow::Result;
use clap::{CommandFactory, FromArgMatches};

use crate::{
    auth::AuthManager,
    config::{self, AppConfig},
    notion::NotionClient,
    serve,
    storage::Storage,
    tui,
};

pub(crate) use self::pages::op_update_page_metadata;
pub use self::{
    args::{
        parse_cli_from, try_fast_help_or_version, BlocksCommand, Cli, Command, CommentsCommand,
        DaemonCommand, DbCommand, PagesCommand, UsersCommand, WorkspacesCommand,
    },
    blocks::{
        op_append_blocks, op_delete_block, op_diff_sync_page_markdown, op_list_blocks,
        op_replace_page_markdown, op_toggle_todo, op_update_block_text,
    },
    databases::{
        op_create_database_item, op_list_databases, op_query_database, op_update_database_item,
    },
    format::{list_envelope, ListPage},
    pages::{
        op_archive_page, op_create_page, op_get_page, op_get_page_compact, op_get_page_fields,
        op_get_page_for_output, op_get_page_with_options, op_list_pages, op_patch_page, PagePatch,
    },
    props::op_get_database,
    workspace::{
        op_add_comment, op_list_comments, op_list_users, op_list_workspaces, op_search, op_whoami,
    },
};

use self::{
    args::{error_envelope, leaf_json_flag, normalize_cli_args},
    blocks::handle_blocks_cmd,
    databases::handle_db_cmd,
    dispatch::{
        handle_download_cmd, handle_login_cmd, handle_logout_cmd, handle_search_cmd,
        handle_sync_cmd, handle_update_cmd, handle_whoami_cmd, LoginArgs,
    },
    format::print_json,
    pages::handle_pages_cmd,
    workspace::{
        handle_comments_cmd, handle_daemon_cmd, handle_doctor_cmd, handle_users_cmd,
        handle_workspaces_cmd,
    },
};

#[cfg(test)]
use self::format::offset_page;

pub async fn run_from_env() -> Result<()> {
    let args = normalize_cli_args(std::env::args_os().collect());
    let matches = Cli::command()
        .try_get_matches_from(args)
        .unwrap_or_else(|e| e.exit());
    let wants_json = leaf_json_flag(&matches);
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    let res = run_cli(cli).await;
    if wants_json {
        if let Err(err) = &res {
            print_json(&error_envelope(err))?;
        }
    }
    res
}

pub async fn run_cli(cli: Cli) -> Result<()> {
    let mut config = AppConfig::load();
    if let Some(ref ws) = cli.workspace {
        config.override_workspace(ws.clone());
    }
    if let Some(ref theme) = cli.theme {
        let trimmed = theme.trim();
        if !trimmed.is_empty() {
            config.override_theme(trimmed.to_string());
        }
    }
    let workspace_override = cli.workspace.clone();
    let theme_override = cli.theme.clone();
    let no_nerd_fonts = cli.no_nerd_fonts;

    let Some(command) = cli.command else {
        return launch_tui(config, workspace_override, no_nerd_fonts).await;
    };

    match command {
        Command::Tui => launch_tui(config, workspace_override, no_nerd_fonts).await,
        Command::Login {
            token,
            oauth,
            client_id,
            client_secret,
            port,
            redirect_uri,
            no_browser,
            no_qr,
            no_activate,
            json: as_json,
        } => {
            handle_login_cmd(
                config,
                workspace_override,
                LoginArgs {
                    token,
                    oauth,
                    client_id,
                    client_secret,
                    port,
                    redirect_uri,
                    no_browser,
                    no_qr,
                    no_activate,
                    as_json,
                },
            )
            .await
        }
        Command::Logout { json: as_json } => {
            handle_logout_cmd(config, workspace_override, as_json).await
        }
        Command::Whoami { json: as_json } => {
            handle_whoami_cmd(&config, workspace_override, as_json).await
        }
        Command::Workspaces { action } => handle_workspaces_cmd(config, action).await,
        Command::Search {
            query,
            remote,
            offline,
            limit,
            json: as_json,
        } => {
            handle_search_cmd(
                &config,
                workspace_override,
                query,
                remote,
                offline,
                limit,
                as_json,
            )
            .await
        }
        Command::Pages { action } => {
            let (_auth, client, storage) = open_runtime(&config, workspace_override).await?;
            handle_pages_cmd(
                &config,
                theme_override.as_deref(),
                no_nerd_fonts,
                &client,
                &storage,
                action,
            )
            .await
        }
        Command::Blocks { action } => {
            let (_auth, client, storage) = open_runtime(&config, workspace_override).await?;
            handle_blocks_cmd(&client, &storage, action).await
        }
        Command::Db { action } => {
            let (_auth, client, storage) = open_runtime(&config, workspace_override).await?;
            handle_db_cmd(
                &config,
                theme_override.as_deref(),
                no_nerd_fonts,
                &client,
                &storage,
                action,
            )
            .await
        }
        Command::Comments { action } => {
            let (_auth, client, storage) = open_runtime(&config, workspace_override).await?;
            handle_comments_cmd(&client, &storage, action).await
        }
        Command::Users { action } => {
            let (_auth, client) = open_client(&config, workspace_override)?;
            handle_users_cmd(&client, action).await
        }
        Command::Download {
            target,
            out_dir,
            json: as_json,
        } => handle_download_cmd(&config, workspace_override, target, out_dir, as_json).await,
        Command::Sync {
            full,
            json: as_json,
        } => handle_sync_cmd(&config, workspace_override, full, as_json).await,
        Command::Daemon { action } => handle_daemon_cmd(config, action).await,
        Command::Serve {
            host,
            port,
            api_key,
            allow_keyless,
            allowed_host,
            cors_origin,
            mcp_allow_write,
            mcp_max_output_chars,
        } => {
            let (auth, client, storage) = open_runtime(&config, workspace_override).await?;
            let args = serve::ServeArgs {
                api_key,
                allow_keyless,
                allowed_hosts: allowed_host,
                cors_origins: cors_origin,
                mcp_allow_write,
                mcp_max_output_chars,
            };
            serve::run(config, auth, client, storage, &host, port, args).await
        }
        Command::Mcp {
            read_only,
            max_output_chars,
        } => {
            crate::mcp::run_with_options(config, workspace_override, read_only, max_output_chars)
                .await
        }
        Command::Doctor {
            online,
            json: as_json,
        } => handle_doctor_cmd(&config, workspace_override, online, as_json).await,
        Command::Update {
            check,
            force,
            json: as_json,
        } => handle_update_cmd(&config, check, force, as_json).await,
    }
}

async fn launch_tui(
    config: AppConfig,
    workspace_override: Option<String>,
    no_nerd_fonts: bool,
) -> Result<()> {
    let (auth, client, storage) = open_runtime(&config, workspace_override).await?;
    tui::run_with_options(config, auth, client, storage, no_nerd_fonts).await
}

pub(super) async fn open_runtime(
    config: &AppConfig,
    workspace_override: Option<String>,
) -> Result<(AuthManager, NotionClient, Storage)> {
    let (auth, client) = open_client(config, workspace_override)?;
    let ws_id = auth.active_workspace_id().await;
    let storage = Storage::open(&config::db_path(Some(&ws_id)))?;
    Ok((auth, client, storage))
}

/// Auth and API client for commands that never read the local cache.
pub(super) fn open_client(
    config: &AppConfig,
    workspace_override: Option<String>,
) -> Result<(AuthManager, NotionClient)> {
    let auth = AuthManager::new(config.clone(), workspace_override)?;
    let client = NotionClient::new(config, auth.clone())?;
    Ok((auth, client))
}
