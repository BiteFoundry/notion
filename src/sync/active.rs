use anyhow::Result;
use tokio::sync::mpsc;

use crate::{
    models::{
        page_semantically_equal, CoreEvent, NotionDatabase, NotionPage, NotionPageDetail,
        POLL_RETRY_SUMMARY,
    },
    notion::NotionClient,
    storage::Storage,
};

use super::{
    detail::{
        fetch_and_save_forced_page_detail, sync_database_rows, sync_page_detail_with_mode_tracked,
    },
    digest::{
        database_semantically_equal, estimate_page_detail_http_requests,
        page_detail_semantically_equal, tree_digest, TreeDigest,
    },
    workspace_tree::{sync_workspace_tree_summaries, WorkspaceTree},
    DetailSyncMode, FocusTarget,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ActiveTarget {
    Page(String),
    Database(String),
}

impl ActiveTarget {
    pub(super) fn from_focus(focus: &FocusTarget) -> Option<Self> {
        if let Some(ref pid) = focus.page_id {
            Some(Self::Page(pid.clone()))
        } else {
            focus.database_id.clone().map(Self::Database)
        }
    }
}

pub(super) struct ActiveDatabaseOutcome {
    pub(super) database_id: String,
    pub(super) database: Option<NotionDatabase>,
    pub(super) rows: Vec<NotionPage>,
    pub(super) rows_truncated: bool,
    pub(super) changed: bool,
}

pub(super) enum ActiveOutcome {
    Page {
        detail: Box<NotionPageDetail>,
        changed: bool,
        fetched_body: bool,
        http_requests: usize,
    },
    Database(Box<ActiveDatabaseOutcome>),
    Unauthenticated,
    Err,
}

pub(super) struct ActiveDone {
    pub(super) id: u64,
    pub(super) outcome: ActiveOutcome,
}

pub(super) struct TreeDone {
    pub(super) loud: bool,
    pub(super) profile_loaded: bool,
    pub(super) unauthenticated: bool,
    pub(super) result: Option<(TreeDigest, Option<WorkspaceTree>)>,
}

pub(super) async fn run_tree_refresh(
    client: &NotionClient,
    storage: &Storage,
    event_tx: &mpsc::UnboundedSender<CoreEvent>,
    loud: bool,
    fetch_profile: bool,
    previous_digest: Option<TreeDigest>,
) -> TreeDone {
    let me_fut = async {
        if fetch_profile {
            if let Ok(me) = client.get_me().await {
                let _ = event_tx.send(CoreEvent::ProfileLoaded(me));
                return true;
            }
        }
        false
    };
    let tree_fut = async {
        let previous_digest = if !loud && previous_digest.is_none() {
            let workspace_id = client.auth().active_workspace_id().await;
            let st = storage.clone();
            tokio::task::spawn_blocking(move || {
                let pages = st.list_page_summaries(&workspace_id).ok()?;
                let databases = st.list_databases(&workspace_id).ok()?;
                tree_digest(&workspace_id, &pages, &databases).ok()
            })
            .await
            .ok()
            .flatten()
        } else {
            previous_digest
        };
        let snapshot = sync_workspace_tree_summaries(client, storage).await?;
        tokio::task::spawn_blocking(move || {
            let digest = tree_digest(&snapshot.0, &snapshot.1, &snapshot.2)?;
            let update = (loud || Some(digest) != previous_digest).then_some(snapshot);
            Ok((digest, update))
        })
        .await?
    };
    let (profile_loaded, result): (bool, Result<_>) = tokio::join!(me_fut, tree_fut);
    match result {
        Ok(result) => TreeDone {
            loud,
            profile_loaded,
            unauthenticated: false,
            result: Some(result),
        },
        Err(err) if crate::auth::is_unauthenticated_error(&err) => {
            let _ = event_tx.send(CoreEvent::SyncStateChanged {
                busy: false,
                summary: "Not signed in".to_string(),
            });
            TreeDone {
                loud,
                profile_loaded,
                unauthenticated: true,
                result: None,
            }
        }
        Err(err) => {
            let _ = event_tx.send(CoreEvent::SyncError(err.to_string()));
            let _ = event_tx.send(CoreEvent::SyncStateChanged {
                busy: false,
                summary: POLL_RETRY_SUMMARY.to_string(),
            });
            TreeDone {
                loud,
                profile_loaded,
                unauthenticated: false,
                result: None,
            }
        }
    }
}

pub(super) async fn run_page_refresh(
    client: &NotionClient,
    storage: &Storage,
    event_tx: &mpsc::UnboundedSender<CoreEvent>,
    page_id: &str,
    mode: DetailSyncMode,
    emit_unchanged: bool,
) -> ActiveOutcome {
    let id = crate::models::normalize_notion_id(page_id);
    // Compare against the pre-fetch detail for delivery. Another process can save
    // the same payload while this request is in flight.
    let prev_cached = if !emit_unchanged {
        let ws_id = client.auth().active_workspace_id().await;
        let st = storage.clone();
        let id = id.clone();
        tokio::task::spawn_blocking(move || st.load_page_detail(&ws_id, &id).ok().flatten())
            .await
            .ok()
            .flatten()
    } else {
        None
    };

    let result = if mode == DetailSyncMode::Force && !emit_unchanged {
        fetch_and_save_forced_page_detail(client, storage, &id, true)
            .await
            .map(|detail| (detail, true))
    } else {
        sync_page_detail_with_mode_tracked(client, storage, page_id, mode).await
    };

    match result {
        Ok((detail, fetched_body)) => {
            let http_requests = estimate_page_detail_http_requests(&detail.blocks);
            let changed = prev_cached
                .as_ref()
                .is_none_or(|prev| !page_detail_semantically_equal(prev, &detail));
            ActiveOutcome::Page {
                detail: Box::new(detail),
                changed,
                fetched_body,
                http_requests,
            }
        }
        Err(err) if crate::auth::is_unauthenticated_error(&err) => {
            let _ = event_tx.send(CoreEvent::SyncStateChanged {
                busy: false,
                summary: "Not signed in".to_string(),
            });
            ActiveOutcome::Unauthenticated
        }
        Err(err) => {
            let _ = event_tx.send(CoreEvent::SyncError(err.to_string()));
            let _ = event_tx.send(CoreEvent::SyncStateChanged {
                busy: false,
                summary: POLL_RETRY_SUMMARY.to_string(),
            });
            ActiveOutcome::Err
        }
    }
}

pub(super) async fn run_db_refresh(
    client: &NotionClient,
    storage: &Storage,
    event_tx: &mpsc::UnboundedSender<CoreEvent>,
    database_id: &str,
    max_rows: usize,
    emit_unchanged: bool,
) -> ActiveOutcome {
    let prev_cached = if !emit_unchanged {
        let ws_id = client.auth().active_workspace_id().await;
        let norm_db_id = crate::models::normalize_notion_id(database_id);
        let st = storage.clone();
        tokio::task::spawn_blocking(move || {
            let db = st
                .list_databases(&ws_id)
                .ok()
                .and_then(|dbs| dbs.into_iter().find(|d| d.id == norm_db_id));
            let rows = st.list_database_rows(&ws_id, &norm_db_id).ok();
            (db, rows)
        })
        .await
        .ok()
    } else {
        None
    };

    match sync_database_rows(client, storage, database_id, max_rows).await {
        Ok((database, rows, rows_truncated)) => {
            let changed = match prev_cached {
                Some((prev_db, Some(prev_rows))) => {
                    let db_same = match (&prev_db, &database) {
                        (Some(a), Some(b)) => database_semantically_equal(a, b),
                        (None, None) => true,
                        _ => false,
                    };
                    let rows_same = prev_rows.len() == rows.len()
                        && prev_rows
                            .iter()
                            .zip(rows.iter())
                            .all(|(a, b)| page_semantically_equal(a, b));
                    !(db_same && rows_same)
                }
                _ => true,
            };
            ActiveOutcome::Database(Box::new(ActiveDatabaseOutcome {
                database_id: database_id.to_string(),
                database,
                rows,
                rows_truncated,
                changed,
            }))
        }
        Err(err) if crate::auth::is_unauthenticated_error(&err) => {
            let _ = event_tx.send(CoreEvent::SyncStateChanged {
                busy: false,
                summary: "Not signed in".to_string(),
            });
            ActiveOutcome::Unauthenticated
        }
        Err(err) => {
            let _ = event_tx.send(CoreEvent::SyncError(err.to_string()));
            let _ = event_tx.send(CoreEvent::SyncStateChanged {
                busy: false,
                summary: POLL_RETRY_SUMMARY.to_string(),
            });
            ActiveOutcome::Err
        }
    }
}
