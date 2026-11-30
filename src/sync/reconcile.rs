use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
};

use anyhow::Result;
use futures_util::StreamExt;

use crate::{
    models::{NotionDatabase, NotionPage, NotionPageSummary},
    notion::NotionClient,
    storage::Storage,
};

const MAX_FULL_RECONCILE_PROBES: usize = 32;

pub(super) async fn reconcile_missing_objects(
    client: &NotionClient,
    storage: &Storage,
    workspace_id: &str,
    seen_page_ids: HashSet<String>,
    seen_db_ids: HashSet<String>,
) -> Result<()> {
    let st_cand = storage.clone();
    let ws_cand = workspace_id.to_owned();
    let (missing_page_ids, missing_db_ids) =
        tokio::task::spawn_blocking(move || -> Result<(Vec<String>, Vec<String>)> {
            let mut missing_pages: Vec<String> = st_cand
                .list_page_summaries(&ws_cand)?
                .into_iter()
                .filter(|p| !p.archived && !seen_page_ids.contains(&p.id))
                .map(|p| p.id)
                .collect();
            let mut missing_dbs: Vec<String> = st_cand
                .list_databases(&ws_cand)?
                .into_iter()
                .filter(|d| !seen_db_ids.contains(&d.id))
                .map(|d| d.id)
                .collect();
            let db_budget = missing_dbs.len().min(MAX_FULL_RECONCILE_PROBES);
            missing_dbs.truncate(db_budget);
            let page_budget = MAX_FULL_RECONCILE_PROBES.saturating_sub(missing_dbs.len());
            missing_pages.truncate(page_budget);
            Ok((missing_pages, missing_dbs))
        })
        .await??;

    let mut confirmed_pages: Vec<NotionPage> = Vec::new();
    let mut not_found_pages: Vec<String> = Vec::new();
    let mut page_probes =
        futures_util::stream::iter(missing_page_ids.into_iter().map(|pid| async move {
            let res = client.get_page(&pid).await;
            (pid, res)
        }))
        .buffer_unordered(3);
    while let Some((pid, probe_res)) = page_probes.next().await {
        match probe_res {
            Ok(page) => confirmed_pages.push(page),
            Err(err) if NotionClient::is_authoritative_not_found(&err) => {
                not_found_pages.push(pid);
            }
            Err(_) => {
                // Preserve cached entry & FTS on transient 5xx / 429 / ambiguous errors.
            }
        }
    }

    let mut confirmed_dbs: Vec<NotionDatabase> = Vec::new();
    let mut not_found_dbs: Vec<String> = Vec::new();
    let mut db_probes =
        futures_util::stream::iter(missing_db_ids.into_iter().map(|did| async move {
            let res = client.get_database(&did).await;
            (did, res)
        }))
        .buffer_unordered(3);
    while let Some((did, probe_res)) = db_probes.next().await {
        match probe_res {
            Ok(db) => confirmed_dbs.push(db),
            Err(err) if NotionClient::is_authoritative_not_found(&err) => {
                not_found_dbs.push(did);
            }
            Err(_) => {
                // Preserve cached entry & FTS on transient 5xx / 429 / ambiguous errors.
            }
        }
    }

    if !confirmed_pages.is_empty()
        || !not_found_pages.is_empty()
        || !confirmed_dbs.is_empty()
        || !not_found_dbs.is_empty()
    {
        let st_apply = storage.clone();
        let ws_apply = workspace_id.to_owned();
        tokio::task::spawn_blocking(move || -> Result<()> {
            st_apply.upsert_pages(&confirmed_pages)?;
            for pid in &not_found_pages {
                st_apply.mark_page_archived(&ws_apply, pid)?;
            }
            st_apply.upsert_databases(&confirmed_dbs)?;
            for did in &not_found_dbs {
                st_apply.mark_database_archived(&ws_apply, did)?;
            }
            Ok(())
        })
        .await??;
    }

    Ok(())
}

/// Resolves `parent_type == "block_id"` container blocks up to their owning page (capped at 25/sync)
/// so sub-pages nested inside toggleable headings/toggles/columns appear under their parent page.
pub(super) async fn resolve_block_owners(
    client: &NotionClient,
    storage: &Storage,
    workspace_id: &str,
    pages: &[NotionPageSummary],
    existing_owners: HashMap<String, String>,
) {
    let mut unresolved_blocks: Vec<String> = Vec::new();
    let mut seen_blocks = HashSet::new();
    for p in pages {
        if p.archived || p.parent_type != "block_id" {
            continue;
        }
        if existing_owners.contains_key(&p.id) {
            continue;
        }
        if let Some(ref bid) = p.parent_id {
            if !bid.trim().is_empty()
                && !existing_owners.contains_key(bid)
                && seen_blocks.insert(bid.clone())
            {
                unresolved_blocks.push(bid.clone());
                if unresolved_blocks.len() >= 25 {
                    break;
                }
            }
        }
    }

    if unresolved_blocks.is_empty() {
        return;
    }

    let resolved_map = Mutex::new(existing_owners);
    let newly_resolved = Mutex::new(Vec::<(String, String)>::new());

    // Resolve container blocks via a bounded `buffer_unordered(3)` stream (matching Notion's
    // ~3 req/s rate limit) while sharing resolved ancestors immediately without chunk barriers.
    let mut block_stream =
        futures_util::stream::iter(unresolved_blocks.into_iter().map(|orig_bid| {
            let resolved_ref = &resolved_map;
            let newly_ref = &newly_resolved;
            async move {
                resolve_single_block_owner(client, orig_bid, resolved_ref, newly_ref).await;
            }
        }))
        .buffer_unordered(3);

    while block_stream.next().await.is_some() {}
    drop(block_stream);

    let newly_resolved = newly_resolved
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !newly_resolved.is_empty() {
        let st_owners = storage.clone();
        let ws_owners = workspace_id.to_owned();
        let _ = tokio::task::spawn_blocking(move || {
            st_owners.upsert_block_owners(&ws_owners, &newly_resolved)
        })
        .await;
    }
}

async fn resolve_single_block_owner(
    client: &NotionClient,
    orig_bid: String,
    resolved_ref: &Mutex<HashMap<String, String>>,
    newly_ref: &Mutex<Vec<(String, String)>>,
) {
    if resolved_ref
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains_key(&orig_bid)
    {
        return;
    }
    let mut cur_id = orig_bid;
    let mut visited_hops: Vec<String> = vec![cur_id.clone()];
    let mut found_owner: Option<String> = None;

    for _ in 0..6 {
        let Ok((ptype, pid)) = client.get_block_parent_raw(&cur_id).await else {
            break;
        };
        match (ptype.as_str(), pid) {
            ("page_id", Some(owner_page_id)) if !owner_page_id.trim().is_empty() => {
                found_owner = Some(owner_page_id);
                break;
            }
            ("block_id", Some(next_bid))
                if !next_bid.trim().is_empty() && !visited_hops.iter().any(|h| h == &next_bid) =>
            {
                let cached = resolved_ref
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .get(&next_bid)
                    .cloned();
                if let Some(cached_owner) = cached {
                    found_owner = Some(cached_owner);
                    break;
                }
                visited_hops.push(next_bid.clone());
                cur_id = next_bid;
            }
            _ => break,
        }
    }

    if let Some(owner_page_id) = found_owner {
        let mut map = resolved_ref
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut added = newly_ref
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for hop_id in visited_hops {
            if !map.contains_key(&hop_id) {
                map.insert(hop_id.clone(), owner_page_id.clone());
                added.push((hop_id, owner_page_id.clone()));
            }
        }
    }
}
