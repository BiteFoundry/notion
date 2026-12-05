//! Axum route handlers for the local Notion HTTP JSON API (`notion serve`).

use std::sync::Arc;

use axum::{
    extract::{Path as AxumPath, Query, State},
    Json,
};
use serde_json::{json, Value};

use crate::{cli, sync};

use super::{
    map_anyhow_error,
    types::{
        AddCommentBody, AppendBlocksBody, CreateDbItemBody, CreatePageBody, DeleteBlockParams,
        OfflineParams, PageGetParams, PagesListParams, PatchBlockBody, PatchPageBody, QueryDbBody,
        ReplaceMarkdownBody, SearchParams, SyncParams,
    },
    ApiError, ApiState,
};

pub(super) async fn health_handler() -> Json<Value> {
    Json(json!({
        "ok": true,
        "service": "notion-cli",
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

pub(super) async fn whoami_handler(
    State(state): State<Arc<ApiState>>,
) -> Result<Json<Value>, ApiError> {
    let val = cli::op_whoami(&state.config, &state.auth, &state.client)
        .await
        .map_err(map_anyhow_error)?;
    Ok(Json(val))
}

pub(super) async fn workspaces_handler(State(state): State<Arc<ApiState>>) -> Json<Value> {
    Json(cli::op_list_workspaces(&state.config))
}

pub(super) async fn search_handler(
    State(state): State<Arc<ApiState>>,
    Query(q): Query<SearchParams>,
) -> Result<Json<Value>, ApiError> {
    let hits = cli::op_search(
        &state.client,
        &state.storage,
        &q.q,
        q.remote,
        q.offline,
        q.limit,
    )
    .await
    .map_err(map_anyhow_error)?;
    Ok(Json(
        json!({ "ok": true, "count": hits.len(), "results": hits }),
    ))
}

pub(super) async fn list_pages_handler(
    State(state): State<Arc<ApiState>>,
    Query(q): Query<PagesListParams>,
) -> Result<Json<Value>, ApiError> {
    let pages = cli::op_list_pages(
        &state.client,
        &state.storage,
        q.archived,
        q.refresh,
        q.offline,
        usize::MAX,
        None,
    )
    .await
    .map_err(map_anyhow_error)?;
    Ok(Json(
        json!({ "ok": true, "count": pages.items.len(), "pages": pages.items }),
    ))
}

pub(super) async fn get_page_handler(
    State(state): State<Arc<ApiState>>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<PageGetParams>,
) -> Result<Json<Value>, ApiError> {
    if let Some(raw_fields) = q.fields.as_deref() {
        let fields: Vec<String> = raw_fields
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        if !fields.is_empty() {
            let projected = cli::op_get_page_fields(
                &state.client,
                &state.storage,
                &id,
                q.refresh,
                q.offline,
                &fields,
            )
            .await
            .map_err(map_anyhow_error)?;
            return Ok(Json(json!({ "ok": true, "detail": projected })));
        }
    }
    let (detail, comments_has_more) =
        cli::op_get_page_for_output(&state.client, &state.storage, &id, q.refresh, q.offline)
            .await
            .map_err(map_anyhow_error)?;
    Ok(Json(
        json!({ "ok": true, "detail": detail.full_json(comments_has_more) }),
    ))
}

pub(super) async fn create_page_handler(
    State(state): State<Arc<ApiState>>,
    Json(body): Json<CreatePageBody>,
) -> Result<Json<Value>, ApiError> {
    let created = cli::op_create_page(
        &state.client,
        &state.storage,
        &body.parent_id,
        &body.title,
        body.icon.as_deref(),
        body.markdown.as_deref(),
        body.parent_is_database,
        body.properties,
    )
    .await
    .map_err(map_anyhow_error)?;
    Ok(Json(json!({ "ok": true, "page": created })))
}

pub(super) async fn patch_page_handler(
    State(state): State<Arc<ApiState>>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<PatchPageBody>,
) -> Result<Json<Value>, ApiError> {
    // An empty or whitespace icon is ignored, as before.
    let icon = body
        .icon
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let patch = cli::PagePatch {
        title: body.title.as_deref(),
        icon,
        archived: body.archived,
        properties: body.properties,
    };
    let updated = cli::op_patch_page(&state.client, &state.storage, &id, patch)
        .await
        .map_err(map_anyhow_error)?;
    Ok(Json(json!({ "ok": true, "page": updated })))
}

pub(super) async fn get_page_blocks_handler(
    State(state): State<Arc<ApiState>>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<OfflineParams>,
) -> Result<Json<Value>, ApiError> {
    let blocks = cli::op_list_blocks(
        &state.client,
        &state.storage,
        &id,
        q.offline,
        usize::MAX,
        None,
    )
    .await
    .map_err(map_anyhow_error)?;
    Ok(Json(
        json!({ "ok": true, "count": blocks.items.len(), "blocks": blocks.items }),
    ))
}

pub(super) async fn append_page_blocks_handler(
    State(state): State<Arc<ApiState>>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<AppendBlocksBody>,
) -> Result<Json<Value>, ApiError> {
    let blocks = cli::op_append_blocks(&state.client, &state.storage, &id, &body.markdown)
        .await
        .map_err(map_anyhow_error)?;
    Ok(Json(
        json!({ "ok": true, "appended": blocks.len(), "blocks": blocks }),
    ))
}

pub(super) async fn patch_block_handler(
    State(state): State<Arc<ApiState>>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<PatchBlockBody>,
) -> Result<Json<Value>, ApiError> {
    let updated = if let Some(ref text) = body.text {
        cli::op_update_block_text(
            &state.client,
            &state.storage,
            &id,
            body.block_type.as_deref(),
            text,
            body.checked,
        )
        .await
        .map_err(map_anyhow_error)?
    } else {
        cli::op_toggle_todo(&state.client, &state.storage, &id, body.checked)
            .await
            .map_err(map_anyhow_error)?
    };
    Ok(Json(json!({ "ok": true, "block": updated })))
}

pub(super) async fn replace_page_markdown_handler(
    State(state): State<Arc<ApiState>>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<ReplaceMarkdownBody>,
) -> Result<Json<Value>, ApiError> {
    let detail = cli::op_replace_page_markdown(
        &state.client,
        &state.storage,
        &id,
        &body.markdown,
        body.if_last_edited_time.as_deref(),
    )
    .await
    .map_err(map_anyhow_error)?;
    Ok(Json(json!({
        "ok": true,
        "page_id": detail.page.id,
        "last_edited_time": detail.page.last_edited_time,
        "block_count": detail.blocks.len(),
    })))
}

pub(super) async fn delete_block_handler(
    State(state): State<Arc<ApiState>>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<DeleteBlockParams>,
) -> Result<Json<Value>, ApiError> {
    let resp = cli::op_delete_block(
        &state.client,
        &state.storage,
        &id,
        q.if_last_edited_time.as_deref(),
    )
    .await
    .map_err(map_anyhow_error)?;
    Ok(Json(json!({ "ok": true, "deleted": id, "response": resp })))
}

pub(super) async fn list_databases_handler(
    State(state): State<Arc<ApiState>>,
    Query(q): Query<OfflineParams>,
) -> Result<Json<Value>, ApiError> {
    let dbs = cli::op_list_databases(
        &state.client,
        &state.storage,
        q.refresh,
        q.offline,
        usize::MAX,
        None,
    )
    .await
    .map_err(map_anyhow_error)?;
    Ok(Json(
        json!({ "ok": true, "count": dbs.items.len(), "databases": dbs.items }),
    ))
}

pub(super) async fn query_database_handler(
    State(state): State<Arc<ApiState>>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<QueryDbBody>,
) -> Result<Json<Value>, ApiError> {
    let rows = cli::op_query_database(
        &state.client,
        &state.storage,
        &id,
        body.filter,
        body.sorts,
        body.limit,
        body.cursor
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty()),
        body.offline,
    )
    .await
    .map_err(map_anyhow_error)?;
    Ok(Json(json!({
        "ok": true,
        "count": rows.items.len(),
        "rows": rows.items,
        "has_more": rows.has_more,
        "next_cursor": rows.next_cursor,
    })))
}

pub(super) async fn create_database_item_handler(
    State(state): State<Arc<ApiState>>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<CreateDbItemBody>,
) -> Result<Json<Value>, ApiError> {
    let item = cli::op_create_database_item(
        &state.client,
        &state.storage,
        &id,
        &body.title,
        body.status.as_deref(),
        body.properties,
        body.body.as_deref(),
    )
    .await
    .map_err(map_anyhow_error)?;
    Ok(Json(json!({ "ok": true, "item": item })))
}

pub(super) async fn list_comments_handler(
    State(state): State<Arc<ApiState>>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<OfflineParams>,
) -> Result<Json<Value>, ApiError> {
    let comments = cli::op_list_comments(
        &state.client,
        &state.storage,
        &id,
        q.offline,
        usize::MAX,
        None,
    )
    .await
    .map_err(map_anyhow_error)?;
    Ok(Json(
        json!({ "ok": true, "count": comments.items.len(), "comments": comments.items }),
    ))
}

pub(super) async fn add_comment_handler(
    State(state): State<Arc<ApiState>>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<AddCommentBody>,
) -> Result<Json<Value>, ApiError> {
    let comment = cli::op_add_comment(
        &state.client,
        &state.storage,
        &id,
        body.discussion_id.as_deref(),
        &body.text,
    )
    .await
    .map_err(map_anyhow_error)?;
    Ok(Json(json!({ "ok": true, "comment": comment })))
}

pub(super) async fn sync_handler(
    State(state): State<Arc<ApiState>>,
    Query(params): Query<SyncParams>,
) -> Result<Json<Value>, ApiError> {
    let full = params.full;
    let (workspace_id, pages, databases, outcome) =
        sync::sync_workspace_tree_with_options(&state.client, &state.storage, full, |_, _, _| {})
            .await
            .map_err(map_anyhow_error)?;
    Ok(Json(json!({
        "ok": true,
        "workspace_id": workspace_id,
        "pages_count": pages.len(),
        "databases_count": databases.len(),
        "fetched_count": outcome.fetched,
        "complete": true,
        "full": full,
    })))
}
