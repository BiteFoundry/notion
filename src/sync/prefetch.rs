use crate::{notion::NotionClient, storage::Storage};

use super::{active::ActiveTarget, detail::sync_page_detail};

/// Maximum uncached sibling pages (or database rows) quietly warmed after an interactive load.
const SIBLING_PAGE_PREFETCH_LIMIT: usize = 2;

fn is_page_uncached(storage: &Storage, ws_id: &str, page_id: &str) -> bool {
    storage
        .get_page_detail_synced_edited_time(ws_id, page_id)
        .ok()
        .flatten()
        .is_none()
        && storage
            .load_cached_children(ws_id, page_id)
            .ok()
            .flatten()
            .is_none()
}

fn pick_prefetch_candidates(
    storage: &Storage,
    ws_id: &str,
    target: &ActiveTarget,
    limit: usize,
) -> Vec<String> {
    if limit == 0 {
        return Vec::new();
    }
    match target {
        ActiveTarget::Page(active_id) => {
            let Ok(pages) = storage.list_page_summaries(ws_id) else {
                return Vec::new();
            };
            let Some(active_parent) = pages
                .iter()
                .find(|p| p.id == *active_id)
                .map(|p| (p.parent_type.as_str(), p.parent_id.as_deref()))
            else {
                return Vec::new();
            };
            pages
                .iter()
                .filter(|p| {
                    !p.archived
                        && p.id != *active_id
                        && (p.parent_type.as_str(), p.parent_id.as_deref()) == active_parent
                        && is_page_uncached(storage, ws_id, &p.id)
                })
                .take(limit)
                .map(|p| p.id.clone())
                .collect()
        }
        ActiveTarget::Database(db_id) => {
            let Ok(rows) = storage.list_database_rows(ws_id, db_id) else {
                return Vec::new();
            };
            rows.into_iter()
                .filter(|r| !r.archived && is_page_uncached(storage, ws_id, &r.id))
                .take(limit)
                .map(|r| r.id)
                .collect()
        }
    }
}

/// Quietly warms SQLite with up to `SIBLING_PAGE_PREFETCH_LIMIT` uncached sibling pages
/// (or top database rows) after an interactive load, fetching sequentially so each page's
/// 3-way detail fetch stays conservatively within Notion's ~3 req/s rate limit.
pub(super) fn spawn_sibling_prefetch(
    client: NotionClient,
    storage: Storage,
    target: ActiveTarget,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if !client.rate_limit_remaining().is_zero() {
            return;
        }
        let ws_id = client.auth().active_workspace_id().await;
        let st = storage.clone();
        let ws_pick = ws_id.clone();
        let candidates = tokio::task::spawn_blocking(move || {
            pick_prefetch_candidates(&st, &ws_pick, &target, SIBLING_PAGE_PREFETCH_LIMIT)
        })
        .await
        .unwrap_or_default();

        for pid in candidates {
            if !client.rate_limit_remaining().is_zero() {
                break;
            }
            if client.auth().active_workspace_id().await != ws_id {
                break;
            }
            let _ = sync_page_detail(&client, &storage, &pid).await;
        }
    })
}
