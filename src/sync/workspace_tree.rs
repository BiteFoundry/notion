use std::collections::HashSet;

use anyhow::{Context, Result};

use crate::{
    models::{NotionDatabase, NotionPage, NotionPageSummary},
    notion::{NotionClient, SearchFilterObject},
    storage::Storage,
};

use super::{
    reconcile::{reconcile_missing_objects, resolve_block_owners},
    SyncOutcome,
};

pub(super) type WorkspaceTree = (String, Vec<NotionPageSummary>, Vec<NotionDatabase>);

struct StreamedSearch {
    fetched: usize,
    newest_edited: Option<String>,
    /// Page and database IDs seen in this pass; collected only for a full rescan.
    seen: Option<(HashSet<String>, HashSet<String>)>,
}

async fn stream_workspace_search<F>(
    client: &NotionClient,
    storage: &Storage,
    expected_workspace_id: &str,
    watermark: Option<&str>,
    collect_seen: bool,
    on_batch: &mut F,
) -> std::result::Result<StreamedSearch, (usize, anyhow::Error)>
where
    F: FnMut(usize, usize, usize),
{
    let mut cursor: Option<String> = None;
    let mut pages_total = 0usize;
    let mut dbs_total = 0usize;
    let mut batch_num = 0usize;
    let mut newest_edited: Option<String> = None;
    let mut seen = collect_seen.then(|| (HashSet::new(), HashSet::new()));

    loop {
        let fetched_so_far = pages_total + dbs_total;
        if client.auth().active_workspace_id().await != expected_workspace_id {
            return Err((
                fetched_so_far,
                anyhow::anyhow!("Active workspace changed during sync; aborted to protect cache"),
            ));
        }
        batch_num += 1;
        let batch = client
            .search(None, SearchFilterObject::All, 100, cursor.as_deref())
            .await
            .map_err(|err| (fetched_so_far, err))?;

        if client.auth().active_workspace_id().await != expected_workspace_id {
            return Err((
                fetched_so_far,
                anyhow::anyhow!(
                    "Active workspace changed during sync; aborted before writing cache"
                ),
            ));
        }

        for p in &batch.pages {
            if let Some(ts) = p.last_edited_time.as_deref().filter(|s| !s.is_empty()) {
                if newest_edited.as_deref().is_none_or(|cur| ts > cur) {
                    newest_edited = Some(ts.to_string());
                }
            }
            if let Some((ref mut seen_pages, _)) = seen {
                seen_pages.insert(p.id.clone());
            }
        }
        for d in &batch.databases {
            if let Some(ts) = d.last_edited_time.as_deref().filter(|s| !s.is_empty()) {
                if newest_edited.as_deref().is_none_or(|cur| ts > cur) {
                    newest_edited = Some(ts.to_string());
                }
            }
            if let Some((_, ref mut seen_dbs)) = seen {
                seen_dbs.insert(d.id.clone());
            }
        }

        let hit_watermark = if let Some(wm) = watermark.filter(|s| !s.is_empty()) {
            let mut oldest_in_batch: Option<&str> = None;
            for p in &batch.pages {
                if let Some(ts) = p.last_edited_time.as_deref().filter(|s| !s.is_empty()) {
                    if oldest_in_batch.is_none_or(|cur| ts < cur) {
                        oldest_in_batch = Some(ts);
                    }
                }
            }
            for d in &batch.databases {
                if let Some(ts) = d.last_edited_time.as_deref().filter(|s| !s.is_empty()) {
                    if oldest_in_batch.is_none_or(|cur| ts < cur) {
                        oldest_in_batch = Some(ts);
                    }
                }
            }
            oldest_in_batch.is_some_and(|oldest| oldest < wm)
        } else {
            false
        };

        let batch_pages_len = batch.pages.len();
        let batch_dbs_len = batch.databases.len();
        let batch_pages = batch.pages;
        let batch_dbs = batch.databases;
        let st = storage.clone();
        let upsert_res = tokio::task::spawn_blocking(move || -> Result<()> {
            st.upsert_pages(&batch_pages)?;
            st.upsert_databases(&batch_dbs)?;
            Ok(())
        })
        .await
        .map_err(|err| (fetched_so_far, anyhow::Error::from(err)))
        .and_then(|inner| inner.map_err(|err| (fetched_so_far, err)));
        upsert_res?;

        pages_total += batch_pages_len;
        dbs_total += batch_dbs_len;
        let fetched = pages_total + dbs_total;
        on_batch(batch_num, pages_total, dbs_total);

        if hit_watermark || !batch.has_more {
            return Ok(StreamedSearch {
                fetched,
                newest_edited,
                seen,
            });
        }
        let next = match batch.next_cursor.as_deref().filter(|c| !c.is_empty()) {
            Some(c) => c,
            None => {
                return Err((
                    fetched,
                    anyhow::anyhow!("Notion search response is missing its next cursor"),
                ));
            }
        };
        if cursor.as_deref() == Some(next) {
            return Err((
                fetched,
                anyhow::anyhow!("Notion search response repeated its pagination cursor"),
            ));
        }
        cursor = Some(next.to_owned());
    }
}

/// Performs an incremental workspace tree sync (`POST /v1/search`) into SQLite.
/// Uses the stored `last_edited_time` watermark to stop early on unchanged batches.
pub async fn sync_workspace_tree(
    client: &NotionClient,
    storage: &Storage,
) -> Result<(String, Vec<NotionPage>, Vec<NotionDatabase>)> {
    let (workspace_id, pages, databases, _) =
        sync_workspace_tree_with_options_for_workspace(client, storage, None, false, |_, _, _| {})
            .await?;
    Ok((workspace_id, pages, databases))
}

/// Performs a workspace tree sync with optional full-rescan override and batch progress callback.
/// Returns page summaries; callers that need full pages use the `_for_workspace` variant.
pub async fn sync_workspace_tree_with_options<F>(
    client: &NotionClient,
    storage: &Storage,
    full_rescan: bool,
    on_batch: F,
) -> Result<(
    String,
    Vec<NotionPageSummary>,
    Vec<NotionDatabase>,
    SyncOutcome,
)>
where
    F: FnMut(usize, usize, usize),
{
    let ((workspace_id, pages, databases), outcome) =
        sync_workspace_tree_summaries_with_options(client, storage, None, full_rescan, on_batch)
            .await?;
    Ok((workspace_id, pages, databases, outcome))
}

/// Performs a workspace tree sync bound to `expected_workspace_id` (if provided).
/// Aborts without mutating `storage` if the active workspace switches mid-sync.
pub async fn sync_workspace_tree_with_options_for_workspace<F>(
    client: &NotionClient,
    storage: &Storage,
    expected_workspace_id: Option<&str>,
    full_rescan: bool,
    on_batch: F,
) -> Result<(String, Vec<NotionPage>, Vec<NotionDatabase>, SyncOutcome)>
where
    F: FnMut(usize, usize, usize),
{
    let ((workspace_id, _, databases), outcome) = sync_workspace_tree_summaries_with_options(
        client,
        storage,
        expected_workspace_id,
        full_rescan,
        on_batch,
    )
    .await?;
    let st = storage.clone();
    let ws = workspace_id.clone();
    let pages = tokio::task::spawn_blocking(move || st.list_pages(&ws, true)).await??;
    Ok((workspace_id, pages, databases, outcome))
}

pub(crate) async fn sync_workspace_tree_summaries(
    client: &NotionClient,
    storage: &Storage,
) -> Result<WorkspaceTree> {
    sync_workspace_tree_summaries_with_options(client, storage, None, false, |_, _, _| {})
        .await
        .map(|(tree, _)| tree)
}

fn workspace_complete_key(workspace_id: &str) -> String {
    format!("workspace-complete:{workspace_id}")
}

/// Returns true only after a full workspace sync has completed for `workspace_id`.
pub fn workspace_cache_complete(storage: &Storage, workspace_id: &str) -> bool {
    storage
        .get_sync_cursor(&workspace_complete_key(workspace_id))
        .is_some()
}

async fn sync_workspace_tree_summaries_with_options<F>(
    client: &NotionClient,
    storage: &Storage,
    expected_workspace_id: Option<&str>,
    full_rescan: bool,
    mut on_batch: F,
) -> Result<(WorkspaceTree, SyncOutcome)>
where
    F: FnMut(usize, usize, usize),
{
    let workspace_id = client.auth().active_workspace_id().await;
    if let Some(expected) = expected_workspace_id {
        if workspace_id != expected {
            anyhow::bail!(
                "Active workspace changed before sync started (expected {expected}, got {workspace_id})"
            );
        }
    }
    let scope_key = format!("workspace:{workspace_id}");
    let complete_key = workspace_complete_key(&workspace_id);

    let (stored_wm, complete) = {
        let st_wm = storage.clone();
        let sk = scope_key.clone();
        let ck = complete_key.clone();
        tokio::task::spawn_blocking(move || {
            let wm = st_wm.get_sync_cursor(&sk);
            let done = st_wm.get_sync_cursor(&ck).is_some();
            (wm, done)
        })
        .await
        .unwrap_or((None, false))
    };

    let watermark = if full_rescan || !complete {
        None
    } else {
        stored_wm.clone()
    };

    let streamed = match stream_workspace_search(
        client,
        storage,
        &workspace_id,
        watermark.as_deref(),
        full_rescan,
        &mut on_batch,
    )
    .await
    {
        Ok(s) => s,
        Err((fetched, err)) => {
            return Err(err).with_context(|| {
                format!(
                    "Workspace sync stopped after {fetched} objects; they stay cached and the next sync starts again from the newest item"
                )
            });
        }
    };

    if client.auth().active_workspace_id().await != workspace_id {
        anyhow::bail!("Active workspace changed during sync; aborted before finalizing cache");
    }

    let newest = match (stored_wm.as_deref(), streamed.newest_edited.as_deref()) {
        (Some(a), Some(b)) => Some(if b > a { b.to_string() } else { a.to_string() }),
        (Some(a), None) => Some(a.to_string()),
        (None, Some(b)) => Some(b.to_string()),
        (None, None) => None,
    };

    let seen_ids = streamed.seen;
    let outcome = SyncOutcome {
        fetched: streamed.fetched,
    };

    let st = storage.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        st.set_sync_cursor(&scope_key, newest.as_deref())?;
        st.set_sync_cursor(&complete_key, Some("1"))?;
        Ok(())
    })
    .await??;

    // Notion Search is not guaranteed to enumerate every accessible object even when `has_more=false`.
    // Never bulk-archive items solely because they are absent from Search. Only on an explicit
    // `full_rescan`, verify a bounded set of missing candidates individually via direct GET by ID
    // and hide entries solely on authoritative `archived`/`in_trash` or HTTP 404 `object_not_found`.
    if let Some((seen_page_ids, seen_db_ids)) = seen_ids {
        reconcile_missing_objects(client, storage, &workspace_id, seen_page_ids, seen_db_ids)
            .await?;
    }

    let st_read = storage.clone();
    let ws_read = workspace_id.clone();
    let (pages, databases, existing_owners) = tokio::task::spawn_blocking(move || -> Result<_> {
        let pages = st_read.list_page_summaries(&ws_read)?;
        let databases = st_read.list_databases(&ws_read)?;
        let (owners, _) = st_read.load_page_parent_hints(&ws_read).unwrap_or_default();
        Ok((pages, databases, owners))
    })
    .await??;

    resolve_block_owners(client, storage, &workspace_id, &pages, existing_owners).await;

    Ok(((workspace_id, pages, databases), outcome))
}
