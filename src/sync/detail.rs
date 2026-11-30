use std::collections::HashSet;

use anyhow::Result;

use crate::{
    models::{NotionDatabase, NotionPage, NotionPageDetail},
    notion::NotionClient,
    parser::{blocks_to_markdown, collect_media_refs},
    storage::Storage,
};

use super::DetailSyncMode;

/// Syncs a database schema and all its rows into SQLite (in parallel).
/// Rows the TUI reads from a database on every background poll.
pub const TUI_DATABASE_ROW_LIMIT: usize = 250;
/// Rows read when the user asks for a database refresh. Reading the whole database lets the
/// archived-row reconcile run; a poll must not do this, it would exhaust the API rate limit.
pub const EXPLICIT_DATABASE_ROW_LIMIT: usize = 5000;

async fn archive_if_not_found(storage: &Storage, ws_id: &str, page_id: &str, err: &anyhow::Error) {
    if NotionClient::is_authoritative_not_found(err) {
        let st_nf = storage.clone();
        let ws_nf = ws_id.to_owned();
        let id_nf = page_id.to_owned();
        let _ = tokio::task::spawn_blocking(move || st_nf.mark_page_archived(&ws_nf, &id_nf)).await;
    }
}

async fn merge_cached_page_metadata(
    storage: &Storage,
    cached_page: &NotionPage,
    mut fresh_page: NotionPage,
) -> NotionPage {
    if fresh_page.plain_text.trim().is_empty() {
        fresh_page.plain_text = cached_page.plain_text.clone();
    }
    let meta_changed = cached_page.title != fresh_page.title
        || cached_page.icon != fresh_page.icon
        || cached_page.archived != fresh_page.archived
        || cached_page.properties != fresh_page.properties
        || cached_page.parent_id != fresh_page.parent_id
        || cached_page.parent_type != fresh_page.parent_type;
    if meta_changed {
        let st_meta = storage.clone();
        let page_meta = fresh_page.clone();
        let _ = tokio::task::spawn_blocking(move || st_meta.upsert_page(&page_meta)).await;
    }
    fresh_page
}

/// Syncs a single page's metadata, recursive block tree, and comments into SQLite.
/// Skips re-fetching blocks when the cached page's `detail_synced_edited_time` already matches Notion.
pub async fn sync_page_detail(
    client: &NotionClient,
    storage: &Storage,
    page_id: &str,
) -> Result<NotionPageDetail> {
    sync_page_detail_with_mode(client, storage, page_id, DetailSyncMode::Conditional).await
}

/// Explicitly forces a fresh fetch of a page's metadata, block tree, and comments,
/// catching nested-block and comment updates even when the parent page timestamp did not change.
pub async fn sync_page_detail_force(
    client: &NotionClient,
    storage: &Storage,
    page_id: &str,
) -> Result<NotionPageDetail> {
    sync_page_detail_with_mode(client, storage, page_id, DetailSyncMode::Force).await
}

/// Page metadata + blocks for compact reads. Issues no /v1/comments request and never writes comment state.
pub async fn sync_page_body(
    client: &NotionClient,
    storage: &Storage,
    page_id: &str,
    force: bool,
) -> Result<NotionPageDetail> {
    let ws_id = client.auth().active_workspace_id().await;
    let norm_id = crate::models::normalize_notion_id(page_id);

    let (page, blocks) = if !force {
        let st_check = storage.clone();
        let ws_check = ws_id.clone();
        let id_check = norm_id.clone();
        let (cached, has_body, detail_synced_ts, body_synced_ts) =
            tokio::task::spawn_blocking(move || {
                let cached = st_check
                    .load_page_detail(&ws_check, &id_check)
                    .ok()
                    .flatten();
                let has_body = st_check
                    .load_cached_children(&ws_check, &id_check)
                    .ok()
                    .flatten()
                    .is_some();
                let detail_ts = st_check
                    .get_page_detail_synced_edited_time(&ws_check, &id_check)
                    .ok()
                    .flatten();
                let body_ts = st_check
                    .get_page_body_synced_edited_time(&ws_check, &id_check)
                    .ok()
                    .flatten();
                (cached, has_body, detail_ts, body_ts)
            })
            .await
            .unwrap_or((None, false, None, None));

        if let Some(mut cached_detail) =
            cached.filter(|_| has_body && (detail_synced_ts.is_some() || body_synced_ts.is_some()))
        {
            let fresh_page = match client.get_page(&norm_id).await {
                Ok(p) => p,
                Err(err) => {
                    archive_if_not_found(storage, &ws_id, &norm_id, &err).await;
                    return Err(err);
                }
            };
            let matched = fresh_page.last_edited_time.as_deref().is_some_and(|ts| {
                detail_synced_ts.as_deref() == Some(ts) || body_synced_ts.as_deref() == Some(ts)
            });
            if matched {
                cached_detail.page =
                    merge_cached_page_metadata(storage, &cached_detail.page, fresh_page).await;
                return Ok(NotionPageDetail {
                    page: cached_detail.page,
                    blocks: cached_detail.blocks,
                    comments: Vec::new(),
                    comments_error: None,
                    markdown: cached_detail.markdown,
                    media: cached_detail.media,
                });
            }
            client.fetch_page_body(&norm_id, Some(fresh_page)).await?
        } else {
            match client.fetch_page_body(&norm_id, None).await {
                Ok(pair) => pair,
                Err(err) => {
                    archive_if_not_found(storage, &ws_id, &norm_id, &err).await;
                    return Err(err);
                }
            }
        }
    } else {
        match client.fetch_page_body(&norm_id, None).await {
            Ok(pair) => pair,
            Err(err) => {
                archive_if_not_found(storage, &ws_id, &norm_id, &err).await;
                return Err(err);
            }
        }
    };

    let st = storage.clone();
    let page_clone = page.clone();
    let blocks_clone = blocks.clone();
    tokio::task::spawn_blocking(move || st.save_page_body(&page_clone, &blocks_clone)).await??;

    let markdown = blocks_to_markdown(&blocks);
    let media = collect_media_refs(&blocks);
    Ok(NotionPageDetail {
        page,
        blocks,
        comments: Vec::new(),
        comments_error: None,
        markdown,
        media,
    })
}

/// Syncs a single page detail using `mode`.
pub async fn sync_page_detail_with_mode(
    client: &NotionClient,
    storage: &Storage,
    page_id: &str,
    mode: DetailSyncMode,
) -> Result<NotionPageDetail> {
    sync_page_detail_with_mode_tracked(client, storage, page_id, mode)
        .await
        .map(|(detail, _)| detail)
}

pub(super) async fn sync_page_detail_with_mode_tracked(
    client: &NotionClient,
    storage: &Storage,
    page_id: &str,
    mode: DetailSyncMode,
) -> Result<(NotionPageDetail, bool)> {
    let ws_id = client.auth().active_workspace_id().await;
    let norm_id = crate::models::normalize_notion_id(page_id);

    if mode == DetailSyncMode::Force {
        return fetch_and_save_forced_page_detail(client, storage, &norm_id, false)
            .await
            .map(|detail| (detail, true));
    }

    let st_check = storage.clone();
    let ws_check = ws_id.clone();
    let id_check = norm_id.clone();
    let (cached, detail_synced_ts) = tokio::task::spawn_blocking(move || {
        let cached = st_check
            .load_page_detail(&ws_check, &id_check)
            .ok()
            .flatten();
        let synced_ts = st_check
            .get_page_detail_synced_edited_time(&ws_check, &id_check)
            .ok()
            .flatten();
        (cached, synced_ts)
    })
    .await
    .unwrap_or((None, None));

    let detail = if let (Some(mut cached_detail), Some(synced_ts)) = (cached, detail_synced_ts) {
        let fresh_page = match client.get_page(&norm_id).await {
            Ok(p) => p,
            Err(err) => {
                archive_if_not_found(storage, &ws_id, &norm_id, &err).await;
                return Err(err);
            }
        };
        if fresh_page.last_edited_time.as_deref() == Some(synced_ts.as_str()) {
            // Body version matches: reuse cached blocks & comments (0 block/comment GETs),
            // while still applying any metadata changes (title/icon/properties/archived).
            cached_detail.page =
                merge_cached_page_metadata(storage, &cached_detail.page, fresh_page).await;
            return Ok((cached_detail, false));
        }
        client.fetch_page_detail_with_page(fresh_page).await?
    } else {
        // Cold cache, migrated pre-v14 row (`detail_synced_edited_time IS NULL`), or invalidated detail.
        client.fetch_page_detail(&norm_id).await?
    };

    let st = storage.clone();
    let detail_clone = detail.clone();
    tokio::task::spawn_blocking(move || st.save_page_detail(&detail_clone)).await??;
    Ok((detail, true))
}

pub(super) async fn fetch_and_save_forced_page_detail(
    client: &NotionClient,
    storage: &Storage,
    page_id: &str,
    check_current: bool,
) -> Result<NotionPageDetail> {
    let detail = match client.fetch_page_detail(page_id).await {
        Ok(detail) => detail,
        Err(err) => {
            if NotionClient::is_authoritative_not_found(&err) {
                let st = storage.clone();
                let ws_id = client.auth().active_workspace_id().await;
                let id = page_id.to_owned();
                let _ =
                    tokio::task::spawn_blocking(move || st.mark_page_archived(&ws_id, &id)).await;
            }
            return Err(err);
        }
    };
    let st = storage.clone();
    tokio::task::spawn_blocking(move || {
        if check_current {
            st.save_page_detail_if_changed(&detail)?;
        } else {
            st.save_page_detail(&detail)?;
        }
        Ok(detail)
    })
    .await?
}

/// Reads up to `max_rows` rows of a database into the cache. The returned flag is `true` when the
/// database has more rows than were read; cached rows are then left as they are, because a row
/// that was not read cannot be told apart from an archived one.
pub async fn sync_database_rows(
    client: &NotionClient,
    storage: &Storage,
    database_id: &str,
    max_rows: usize,
) -> Result<(Option<NotionDatabase>, Vec<NotionPage>, bool)> {
    let ws_id = client.auth().active_workspace_id().await;
    let norm_db_id = crate::models::normalize_notion_id(database_id);
    let (db_res, rows_res) = tokio::join!(
        client.get_database(&norm_db_id),
        client.query_database_all_with_meta(&norm_db_id, None, None, max_rows, None),
    );
    let db = db_res.ok();
    let (rows, has_more, _) = rows_res?;
    let st = storage.clone();
    let db_clone = db.clone();
    let rows_clone = rows.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        if let Some(ref d) = db_clone {
            st.upsert_database(d)?;
        }
        st.upsert_pages(&rows_clone)?;
        if !has_more {
            let active_row_ids: HashSet<String> = rows_clone.iter().map(|r| r.id.clone()).collect();
            st.reconcile_database_rows_archived(&ws_id, &norm_db_id, &active_row_ids)?;
        }
        Ok(())
    })
    .await??;
    Ok((db, rows, has_more))
}
