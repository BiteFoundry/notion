//! MCP tool dispatch handlers backed by [`bitefoundry_mcp::Args`].

use std::path::PathBuf;

use anyhow::{bail, Result};
use bitefoundry_mcp::Args;
use serde_json::{json, Value};

use crate::{
    auth::AuthManager,
    cli,
    config::AppConfig,
    notion::{media, NotionClient},
    storage::Storage,
    sync,
};

pub(super) async fn dispatch_tool(
    config: &AppConfig,
    auth: &AuthManager,
    client: &NotionClient,
    storage: &Storage,
    name: &str,
    raw_args: &Value,
) -> Result<Value> {
    let args = Args::new(raw_args)?;
    let opt_bool = |key: &str, default: bool| -> Result<bool> {
        Ok(args.optional_bool(key)?.unwrap_or(default))
    };
    let limit_arg =
        |default: usize| -> Result<usize> { Ok(args.optional_usize("limit")?.unwrap_or(default)) };
    let cursor = args.optional_str("cursor")?;

    match name {
        "whoami" => cli::op_whoami(config, auth, client).await,
        "list_workspaces" => Ok(cli::op_list_workspaces(config)),
        "list_users" => {
            let list = cli::op_list_users(client, limit_arg(50)?, cursor.as_deref()).await?;
            Ok(cli::list_envelope("users", &list))
        }
        "search_pages" => {
            let query = args.required_str("query")?;
            let remote = opt_bool("remote", false)?;
            let offline = opt_bool("offline", false)?;
            let limit = limit_arg(30)?;
            let hits = cli::op_search(client, storage, &query, remote, offline, limit).await?;
            Ok(json!({ "ok": true, "count": hits.len(), "results": hits }))
        }
        "get_page" => handle_get_page(client, storage, &args).await,
        "get_page_blocks" => {
            let page = args.required_str("page")?;
            let offline = opt_bool("offline", false)?;
            let list = cli::op_list_blocks(
                client,
                storage,
                &page,
                offline,
                limit_arg(50)?,
                cursor.as_deref(),
            )
            .await?;
            let incomplete = crate::parser::incomplete_block_ids(&list.items);
            let mut val = cli::list_envelope("blocks", &list);
            if let Some(map) = val.as_object_mut() {
                map.insert("incomplete_blocks".into(), json!(incomplete));
            }
            Ok(val)
        }
        "create_page" => {
            let parent_id = args.required_str("parent_id")?;
            let title = args.required_str("title")?;
            let icon = args.optional_str("icon")?;
            let markdown = args.optional_str("markdown")?;
            let parent_is_db = opt_bool("parent_is_database", false)?;
            let created = cli::op_create_page(
                client,
                storage,
                &parent_id,
                &title,
                icon.as_deref(),
                markdown.as_deref(),
                parent_is_db,
                None,
            )
            .await?;
            Ok(serde_json::to_value(created)?)
        }
        "update_page" => handle_update_page(client, storage, &args).await,
        "append_blocks" => {
            let page = args.required_str("page")?;
            let markdown = args.required_str("markdown")?;
            let blocks = cli::op_append_blocks(client, storage, &page, &markdown).await?;
            if opt_bool("compact", true)? {
                let block_ids: Vec<&str> = blocks.iter().map(|b| b.id.as_str()).collect();
                Ok(json!({ "ok": true, "appended": blocks.len(), "block_ids": block_ids }))
            } else {
                Ok(json!({ "ok": true, "appended": blocks.len(), "blocks": blocks }))
            }
        }
        "update_block" => {
            let block_id = args.required_str("block_id")?;
            let text = args
                .optional_text("text")?
                .ok_or_else(|| anyhow::anyhow!("Missing required string argument `text`"))?;
            let block_type = args.optional_str("block_type")?;
            let checked = args.optional_bool("checked")?;
            let updated = cli::op_update_block_text(
                client,
                storage,
                &block_id,
                block_type.as_deref(),
                &text,
                checked,
            )
            .await?;
            Ok(serde_json::to_value(updated)?)
        }
        "toggle_todo" => {
            let block_id = args.required_str("block_id")?;
            let checked = args.optional_bool("checked")?;
            let updated = cli::op_toggle_todo(client, storage, &block_id, checked).await?;
            Ok(serde_json::to_value(updated)?)
        }
        "replace_page_markdown" => {
            args.required_true("confirm")?;
            let page = args.required_str("page")?;
            let markdown = args
                .optional_text("markdown")?
                .ok_or_else(|| anyhow::anyhow!("Missing required string argument `markdown`"))?;
            let expected = args.optional_str("if_last_edited_time")?;
            let detail = cli::op_replace_page_markdown(
                client,
                storage,
                &page,
                &markdown,
                expected.as_deref(),
            )
            .await?;
            Ok(json!({
                "ok": true,
                "page_id": detail.page.id,
                "last_edited_time": detail.page.last_edited_time,
                "block_count": detail.blocks.len(),
            }))
        }
        "delete_block" => {
            args.required_true("confirm")?;
            let block_id = args.required_str("block_id")?;
            let expected = args.optional_str("if_last_edited_time")?;
            let resp =
                cli::op_delete_block(client, storage, &block_id, expected.as_deref()).await?;
            Ok(json!({ "ok": true, "deleted": block_id, "response": resp }))
        }
        "archive_page" => {
            args.required_true("confirm")?;
            let page = args.required_str("page")?;
            let archived = opt_bool("archived", true)?;
            let updated = cli::op_archive_page(client, storage, &page, archived).await?;
            Ok(serde_json::to_value(updated)?)
        }
        "list_databases" => {
            let refresh = opt_bool("refresh", false)?;
            let offline = opt_bool("offline", false)?;
            let list = cli::op_list_databases(
                client,
                storage,
                refresh,
                offline,
                limit_arg(50)?,
                cursor.as_deref(),
            )
            .await?;
            Ok(cli::list_envelope("databases", &list))
        }
        "query_database" => {
            let database = args.required_str("database")?;
            let filter = args.get("filter").cloned().filter(|v| !v.is_null());
            let sorts = args.get("sorts").cloned().filter(|v| !v.is_null());
            let limit = limit_arg(50)?;
            let offline = opt_bool("offline", false)?;
            let list = cli::op_query_database(
                client,
                storage,
                &database,
                filter,
                sorts,
                limit,
                cursor.as_deref(),
                offline,
            )
            .await?;
            Ok(cli::list_envelope("rows", &list))
        }
        "create_database_item" => {
            let database = args.required_str("database")?;
            let title = args.required_str("title")?;
            let status = args.optional_str("status")?;
            let properties = args.get("properties").cloned().filter(|v| !v.is_null());
            let body = args.optional_str("body")?;
            let created = cli::op_create_database_item(
                client,
                storage,
                &database,
                &title,
                status.as_deref(),
                properties,
                body.as_deref(),
            )
            .await?;
            Ok(serde_json::to_value(created)?)
        }
        "update_database_item" => {
            let page_id = args.required_str("page_id")?;
            let title = args.optional_str("title")?;
            let status = args.optional_str("status")?;
            let properties = args.get("properties").cloned().filter(|v| !v.is_null());
            let updated = cli::op_update_database_item(
                client,
                storage,
                &page_id,
                title.as_deref(),
                status.as_deref(),
                properties,
            )
            .await?;
            Ok(serde_json::to_value(updated)?)
        }
        "list_comments" => {
            let page = args.required_str("page")?;
            let offline = opt_bool("offline", false)?;
            let list = cli::op_list_comments(
                client,
                storage,
                &page,
                offline,
                limit_arg(50)?,
                cursor.as_deref(),
            )
            .await?;
            Ok(cli::list_envelope("comments", &list))
        }
        "add_comment" => {
            let page = args.required_str("page")?;
            let text = args.required_str("text")?;
            let discussion_id = args.optional_str("discussion_id")?;
            let comment =
                cli::op_add_comment(client, storage, &page, discussion_id.as_deref(), &text)
                    .await?;
            Ok(serde_json::to_value(comment)?)
        }
        "download_media" => {
            let target = args.required_str("target")?;
            let out_dir = args.optional_str("out_dir")?.map(PathBuf::from);
            let res =
                media::download_media_target(config, client, &target, out_dir.as_deref()).await?;
            Ok(serde_json::to_value(res)?)
        }
        "sync_now" => {
            let full = opt_bool("full", false)?;
            let (ws_id, pages, databases, outcome) =
                sync::sync_workspace_tree_with_options(client, storage, full, |_, _, _| {}).await?;
            Ok(json!({
                "ok": true,
                "workspace_id": ws_id,
                "pages_count": pages.len(),
                "databases_count": databases.len(),
                "fetched_count": outcome.fetched,
                "complete": true,
                "full": full,
            }))
        }
        other => bail!("Unknown MCP tool: {other}"),
    }
}

async fn handle_get_page(
    client: &NotionClient,
    storage: &Storage,
    args: &Args<'_>,
) -> Result<Value> {
    let page = args.required_str("page")?;
    let refresh = args.optional_bool("refresh")?.unwrap_or(false);
    let offline = args.optional_bool("offline")?.unwrap_or(false);
    let fields: Option<Vec<String>> = match args.get("fields") {
        None | Some(Value::Null) => None,
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let Some(s) = item.as_str() else {
                    bail!("`fields` must be an array of strings");
                };
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_string());
                }
            }
            (!out.is_empty()).then_some(out)
        }
        Some(_) => bail!("`fields` must be an array of strings"),
    };
    if let Some(req_fields) = fields {
        return cli::op_get_page_fields(client, storage, &page, refresh, offline, &req_fields)
            .await;
    }
    if args.optional_bool("compact")?.unwrap_or(true) {
        return cli::op_get_page_compact(client, storage, &page, refresh, offline, |id| {
            format!(
                "Call get_page with {{\"page\":\"{id}\",\"fields\":[\"<property name>\",...]}} to fetch specific properties or fields without pulling full blocks or comments, or {{\"page\":\"{id}\",\"compact\":false}} for full detail."
            )
        })
        .await;
    }
    let (detail, comments_has_more) =
        cli::op_get_page_for_output(client, storage, &page, refresh, offline).await?;
    Ok(detail.full_json(comments_has_more))
}

async fn handle_update_page(
    client: &NotionClient,
    storage: &Storage,
    args: &Args<'_>,
) -> Result<Value> {
    let page = args.required_str("page")?;
    args.reject_unknown(&["page", "title", "icon"])?;
    let field = |key| match args.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(text)) => Ok(Some(Some(text.as_str()))),
        Some(_) => bail!("`{key}` must be a string or null"),
    };
    let title = field("title")?;
    let icon = field("icon")?.map(|value| value.map(str::trim));
    if icon == Some(Some("")) {
        bail!("Provide an emoji for `icon` or use null to clear it");
    }
    let updated = cli::op_update_page_metadata(client, storage, &page, title, icon).await?;
    Ok(serde_json::to_value(updated)?)
}
