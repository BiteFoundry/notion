//! Read-only Notion page domain operations (list, get, compact, field projection).

use anyhow::Result;
use serde_json::Value;

use crate::{
    models::{coded, NotionPage, NotionPageDetail},
    notion::{NotionClient, DETAIL_COMMENTS_LIMIT},
    resolver,
    storage::{notion::CachedComments, Storage},
    sync,
};

use super::super::format::{offset_page, parse_offset_cursor, require_limit, ListPage};

pub async fn op_list_pages(
    client: &NotionClient,
    storage: &Storage,
    include_archived: bool,
    refresh: bool,
    offline: bool,
    limit: usize,
    cursor: Option<&str>,
) -> Result<ListPage<NotionPage>> {
    require_limit(limit)?;
    let _ = parse_offset_cursor(cursor)?;
    let ws_id = client.auth().active_workspace_id().await;
    let all = if !offline {
        let ws_c = ws_id.clone();
        let complete = if refresh {
            false
        } else {
            storage
                .blocking(move |st| Ok(sync::workspace_cache_complete(st, &ws_c)))
                .await
                .unwrap_or(false)
        };
        if refresh || !complete {
            let (_, pages, _) = sync::sync_workspace_tree(client, storage).await?;
            pages
                .into_iter()
                .filter(|p| include_archived || !p.archived)
                .collect()
        } else {
            let ws_c = ws_id.clone();
            storage
                .blocking(move |st| st.list_pages(&ws_c, include_archived))
                .await?
        }
    } else {
        let ws_c = ws_id.clone();
        storage
            .blocking(move |st| st.list_pages(&ws_c, include_archived))
            .await?
    };
    offset_page(all, limit, cursor)
}

pub async fn op_get_page(
    client: &NotionClient,
    storage: &Storage,
    page: &str,
    offline: bool,
) -> Result<NotionPageDetail> {
    op_get_page_with_options(client, storage, page, false, offline).await
}

pub async fn op_get_page_with_options(
    client: &NotionClient,
    storage: &Storage,
    page: &str,
    refresh: bool,
    offline: bool,
) -> Result<NotionPageDetail> {
    let ws_id = client.auth().active_workspace_id().await;
    let id = resolver::resolve_page_id(storage, (!offline).then_some(client), &ws_id, page).await?;
    if offline {
        let ws_c = ws_id.clone();
        let id_c = id.clone();
        let page_label = page.to_string();
        return storage
            .blocking(move |st| {
                let mut detail = st.load_page_detail(&ws_c, &id_c)?.ok_or_else(|| {
                    coded("not_cached", format!("Page '{page_label}' not found in local cache"))
                })?;
                if st.load_cached_children(&ws_c, &id_c)?.is_none() {
                    return Err(coded(
                        "not_cached",
                        format!(
                            "Page '{page_label}' body not found in offline cache (not fetched); read it online once"
                        ),
                    ));
                }
                if detail.comments_error.is_none()
                    && matches!(st.load_cached_comments(&ws_c, &id_c)?, CachedComments::NotFetched)
                {
                    detail.comments_error =
                        Some("Comments not fetched into the offline cache".into());
                }
                Ok(detail)
            })
            .await;
    }
    if refresh {
        sync::sync_page_detail_force(client, storage, &id).await
    } else {
        sync::sync_page_detail(client, storage, &id).await
    }
}

/// Compact page JSON. Fetches metadata + blocks only; comment facts come from cache markers.
pub async fn op_get_page_compact(
    client: &NotionClient,
    storage: &Storage,
    page: &str,
    refresh: bool,
    offline: bool,
    hint_for: impl Fn(&str) -> String,
) -> Result<Value> {
    let ws_id = client.auth().active_workspace_id().await;
    let id = resolver::resolve_page_id(storage, (!offline).then_some(client), &ws_id, page).await?;
    let detail = if offline {
        let ws_c = ws_id.clone();
        let id_c = id.clone();
        let page_label = page.to_string();
        storage
            .blocking(move |st| {
                let detail = st.load_page_detail(&ws_c, &id_c)?.ok_or_else(|| {
                    coded("not_cached", format!("Page '{page_label}' not found in local cache"))
                })?;
                if st.load_cached_children(&ws_c, &id_c)?.is_none() {
                    return Err(coded(
                        "not_cached",
                        format!(
                            "Page '{page_label}' body not found in offline cache (not fetched); read it online once"
                        ),
                    ));
                }
                Ok(detail)
            })
            .await?
    } else {
        sync::sync_page_body(client, storage, &id, refresh).await?
    };
    let ws_c = ws_id.clone();
    let pid_c = detail.page.id.clone();
    let summary = storage
        .blocking(move |st| st.cached_comments_summary(&ws_c, &pid_c))
        .await?;
    Ok(detail.compact(
        hint_for(&detail.page.id),
        summary.state,
        summary.count,
        summary.error.as_deref(),
    ))
}

/// Selective field/property projection for a Notion page.
/// Avoids fetching comments unless `"comments"` is explicitly requested, and avoids
/// fetching block trees when only page metadata/properties are requested.
pub async fn op_get_page_fields(
    client: &NotionClient,
    storage: &Storage,
    page: &str,
    refresh: bool,
    offline: bool,
    fields: &[String],
) -> Result<Value> {
    let (needs_blocks, needs_comments) = NotionPageDetail::requested_fields_needs(fields);
    if needs_comments {
        let (detail, comments_has_more) =
            op_get_page_for_output(client, storage, page, refresh, offline).await?;
        return Ok(detail.project_fields(fields, Some(comments_has_more)));
    }

    let ws_id = client.auth().active_workspace_id().await;
    let id = resolver::resolve_page_id(storage, (!offline).then_some(client), &ws_id, page).await?;

    if needs_blocks {
        let detail = if offline {
            let ws_c = ws_id.clone();
            let id_c = id.clone();
            let page_label = page.to_string();
            storage
                .blocking(move |st| {
                    let detail = st.load_page_detail(&ws_c, &id_c)?.ok_or_else(|| {
                        coded("not_cached", format!("Page '{page_label}' not found in local cache"))
                    })?;
                    if st.load_cached_children(&ws_c, &id_c)?.is_none() {
                        return Err(coded(
                            "not_cached",
                            format!(
                                "Page '{page_label}' body not found in offline cache (not fetched); read it online once"
                            ),
                        ));
                    }
                    Ok(detail)
                })
                .await?
        } else {
            sync::sync_page_body(client, storage, &id, refresh).await?
        };
        return Ok(detail.project_fields(fields, None));
    }

    let loaded_page = if offline {
        let ws_c = ws_id.clone();
        let id_c = id.clone();
        storage
            .blocking(move |st| st.get_page(&ws_c, &id_c))
            .await?
            .ok_or_else(|| {
                coded(
                    "not_cached",
                    format!("Page '{page}' not found in local cache"),
                )
            })?
    } else {
        let fresh = client.get_page(&id).await?;
        let fresh_c = fresh.clone();
        let _ = storage.blocking(move |st| st.upsert_page(&fresh_c)).await;
        fresh
    };
    let detail = NotionPageDetail {
        page: loaded_page,
        ..Default::default()
    };
    Ok(detail.project_fields(fields, None))
}

/// Full page detail plus whether more comments exist than the detail carries.
pub async fn op_get_page_for_output(
    client: &NotionClient,
    storage: &Storage,
    page: &str,
    refresh: bool,
    offline: bool,
) -> Result<(NotionPageDetail, bool)> {
    let ws_id = client.auth().active_workspace_id().await;
    let detail = op_get_page_with_options(client, storage, page, refresh, offline).await?;
    let comments_has_more = if detail.comments_error.is_some() {
        false
    } else if detail.comments.len() > DETAIL_COMMENTS_LIMIT {
        true
    } else {
        let ws_c = ws_id.clone();
        let pid_c = detail.page.id.clone();
        storage
            .blocking(move |st| st.comments_partial(&ws_c, &pid_c))
            .await?
    };
    Ok((detail, comments_has_more))
}
