use std::{sync::Arc, time::Duration};

use tokio::sync::mpsc;

use crate::{
    models::{CoreEvent, NotionDatabase, NotionPage, NotionPageSummary},
    notion::NotionClient,
    storage::Storage,
};

use super::{
    active::run_tree_refresh, compute_next_active_delay, digest::tree_digest, spawn_sync_engine,
    sync_workspace_tree_summaries, FocusTarget, SyncCommand,
};

#[test]
fn tree_digest_tracks_displayed_metadata_at_the_same_edit_time() {
    let mut page = NotionPage {
        id: "page".into(),
        last_edited_time: Some("2026-11-20T06:00:00Z".into()),
        ..Default::default()
    };
    let mut databases = vec![NotionDatabase {
        id: "db".into(),
        last_edited_time: page.last_edited_time.clone(),
        ..Default::default()
    }];
    let digest = |page: &NotionPage, dbs: &[NotionDatabase]| {
        tree_digest("workspace", &[NotionPageSummary::from(page)], dbs).unwrap()
    };
    let original = digest(&page, &databases);
    page.plain_text = "Changed body".into();
    page.synced_at = Some("local page sync".into());
    databases[0].synced_at = Some("local database sync".into());
    assert_eq!(digest(&page, &databases), original);

    page.title = "Updated title".into();
    assert_ne!(digest(&page, &databases), original);
    page.title.clear();
    page.icon = Some("🔔".into());
    assert_ne!(digest(&page, &databases), original);
    page.icon = None;
    page.is_favorite = true;
    assert_ne!(digest(&page, &databases), original);
    page.is_favorite = false;
    databases[0].description = "Updated description".into();
    assert_ne!(digest(&page, &databases), original);
}

#[test]
fn test_compute_next_active_delay_scales_deep_pages_and_honors_retry_after() {
    // Small page (<= 5 HTTP requests) uses base interval (5s default)
    assert_eq!(
        compute_next_active_delay(5_000, 3, Duration::ZERO),
        Duration::from_millis(5_000)
    );
    assert_eq!(
        compute_next_active_delay(5_000, 5, Duration::ZERO),
        Duration::from_millis(5_000)
    );
    // Deep page scales proportionally (~1s/request, capped at 30s)
    assert_eq!(
        compute_next_active_delay(5_000, 12, Duration::ZERO),
        Duration::from_millis(12_000)
    );
    assert_eq!(
        compute_next_active_delay(5_000, 45, Duration::ZERO),
        Duration::from_millis(30_000)
    );
    // Explicit slower user interval (> 30s) is respected
    assert_eq!(
        compute_next_active_delay(40_000, 20, Duration::ZERO),
        Duration::from_millis(40_000)
    );
    // Rate-limit Retry-After (including >120s) always wins when larger than paced delay
    assert_eq!(
        compute_next_active_delay(5_000, 4, Duration::from_secs(9)),
        Duration::from_secs(9)
    );
    assert_eq!(
        compute_next_active_delay(5_000, 4, Duration::from_secs(240)),
        Duration::from_secs(240)
    );
}

#[tokio::test]
async fn run_tree_refresh_overlaps_get_me_and_workspace_search() {
    use axum::{
        routing::{get, post},
        Json, Router,
    };
    use serde_json::json;
    use tokio::net::TcpListener;
    use tokio::sync::Barrier;

    let barrier = Arc::new(Barrier::new(2));
    let b_me = Arc::clone(&barrier);
    let b_search = Arc::clone(&barrier);

    let app = Router::new()
        .route(
            "/v1/users/me",
            get(move || {
                let b = Arc::clone(&b_me);
                async move {
                    b.wait().await;
                    Json(json!({
                        "id": "bot-1",
                        "type": "bot",
                        "name": "Overlap Bot",
                        "bot": { "workspace_name": "Overlap WS" }
                    }))
                }
            }),
        )
        .route(
            "/v1/search",
            post(move || {
                let b = Arc::clone(&b_search);
                async move {
                    b.wait().await;
                    Json(json!({
                        "results": [{
                            "object": "page",
                            "id": "page-1",
                            "url": "https://www.notion.so/page-1",
                            "parent": { "type": "workspace", "workspace": true },
                            "archived": false,
                            "last_edited_time": "2026-11-20T02:00:00.000Z",
                            "properties": {
                                "title": { "type": "title", "title": [{ "plain_text": "Home" }] }
                            }
                        }],
                        "has_more": false,
                        "next_cursor": null
                    }))
                }
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(&dir.path().join("sync_overlap.db")).unwrap();
    let cfg = crate::config::AppConfig {
        api_base_url: format!("http://{addr}/v1"),
        ..Default::default()
    };
    let auth = crate::auth::AuthManager::from_token(cfg.clone(), "ntn_overlap");
    let client = NotionClient::new(&cfg, auth).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();

    let result = tokio::time::timeout(
        Duration::from_secs(5),
        run_tree_refresh(&client, &storage, &tx, true, true, None),
    )
    .await
    .expect("get_me and workspace search must overlap via tokio::join!");

    assert!(result.profile_loaded, "profile_loaded should be true");
    let (_, tree) = result
        .result
        .expect("run_tree_refresh should return tree snapshot");
    let (_, pages, _) = tree.expect("loud tree refresh should return workspace tree");
    assert_eq!(pages.len(), 1);
    let mut saw_profile = false;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, CoreEvent::ProfileLoaded(ref u) if u.name == "Overlap Bot") {
            saw_profile = true;
        }
    }
    assert!(saw_profile, "expected ProfileLoaded event");
    server.abort();
}

#[tokio::test]
async fn sync_workspace_tree_resolves_block_owners_concurrently() {
    use axum::{
        extract::Path as AxumPath,
        routing::{get, post},
        Json, Router,
    };
    use serde_json::json;
    use tokio::net::TcpListener;
    use tokio::sync::Barrier;

    let barrier = Arc::new(Barrier::new(3));
    let b_blk = Arc::clone(&barrier);

    let app = Router::new()
        .route(
            "/v1/search",
            post(|| async {
                Json(json!({
                    "results": [
                        {
                            "object": "page",
                            "id": "root-page",
                            "url": "https://www.notion.so/root-page",
                            "parent": { "type": "workspace", "workspace": true },
                            "archived": false,
                            "last_edited_time": "2026-11-20T02:00:00.000Z",
                            "properties": { "title": { "type": "title", "title": [{ "plain_text": "Root" }] } }
                        },
                        {
                            "object": "page",
                            "id": "child-1",
                            "url": "https://www.notion.so/child-1",
                            "parent": { "type": "block_id", "block_id": "blk-1" },
                            "archived": false,
                            "last_edited_time": "2026-11-20T02:01:00.000Z",
                            "properties": { "title": { "type": "title", "title": [{ "plain_text": "Child 1" }] } }
                        },
                        {
                            "object": "page",
                            "id": "child-2",
                            "url": "https://www.notion.so/child-2",
                            "parent": { "type": "block_id", "block_id": "blk-2" },
                            "archived": false,
                            "last_edited_time": "2026-11-20T02:02:00.000Z",
                            "properties": { "title": { "type": "title", "title": [{ "plain_text": "Child 2" }] } }
                        },
                        {
                            "object": "page",
                            "id": "child-3",
                            "url": "https://www.notion.so/child-3",
                            "parent": { "type": "block_id", "block_id": "blk-3" },
                            "archived": false,
                            "last_edited_time": "2026-11-20T02:03:00.000Z",
                            "properties": { "title": { "type": "title", "title": [{ "plain_text": "Child 3" }] } }
                        }
                    ],
                    "has_more": false,
                    "next_cursor": null
                }))
            }),
        )
        .route(
            "/v1/blocks/{id}",
            get(move |AxumPath(id): AxumPath<String>| {
                let b = Arc::clone(&b_blk);
                async move {
                    b.wait().await;
                    Json(json!({
                        "object": "block",
                        "id": id,
                        "type": "column",
                        "parent": { "type": "page_id", "page_id": "root-page" },
                        "has_children": true
                    }))
                }
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(&dir.path().join("block_owners.db")).unwrap();
    let cfg = crate::config::AppConfig {
        api_base_url: format!("http://{addr}/v1"),
        ..Default::default()
    };
    let auth = crate::auth::AuthManager::from_token(cfg.clone(), "ntn_owners");
    let client = NotionClient::new(&cfg, auth).unwrap();

    let (ws_id, pages, _) = tokio::time::timeout(
        Duration::from_secs(5),
        sync_workspace_tree_summaries(&client, &storage),
    )
    .await
    .expect("block-owner lookups must run concurrently in chunks of 3")
    .unwrap();
    assert_eq!(pages.len(), 4);

    let (owners, _) = storage.load_page_parent_hints(&ws_id).unwrap();
    for bid in ["blk-1", "blk-2", "blk-3"] {
        assert_eq!(
            owners.get(bid).map(String::as_str),
            Some("root-page"),
            "expected resolved owner for {bid}"
        );
    }
    server.abort();
}

#[tokio::test]
async fn interactive_focus_prefetches_uncached_siblings_and_periodic_poll_does_not() {
    use axum::{
        extract::Path as AxumPath,
        routing::{get, post},
        Json, Router,
    };
    use serde_json::json;
    use tokio::net::TcpListener;

    let app = Router::new()
        .route(
            "/v1/pages/{id}",
            get(|AxumPath(id): AxumPath<String>| async move {
                let parent = if id.starts_with("row-") {
                    json!({ "type": "database_id", "database_id": "db-1" })
                } else {
                    json!({ "type": "page_id", "page_id": "root-1" })
                };
                Json(json!({
                    "object": "page",
                    "id": id,
                    "url": format!("https://www.notion.so/{id}"),
                    "parent": parent,
                    "archived": false,
                    "last_edited_time": "2026-11-20T02:00:00.000Z",
                    "properties": { "title": { "type": "title", "title": [{ "plain_text": id }] } }
                }))
            }),
        )
        .route(
            "/v1/blocks/{id}/children",
            get(|AxumPath(id): AxumPath<String>| async move {
                Json(json!({
                    "results": [{
                        "object": "block",
                        "id": format!("blk-{id}"),
                        "type": "paragraph",
                        "has_children": false,
                        "paragraph": { "rich_text": [{ "plain_text": format!("body-{id}") }] }
                    }],
                    "has_more": false,
                    "next_cursor": null
                }))
            }),
        )
        .route(
            "/v1/comments",
            get(|| async {
                Json(json!({ "results": [], "has_more": false, "next_cursor": null }))
            }),
        )
        .route(
            "/v1/databases/{id}",
            get(|AxumPath(id): AxumPath<String>| async move {
                Json(json!({
                    "object": "database",
                    "id": id,
                    "url": format!("https://www.notion.so/{id}"),
                    "parent": { "type": "workspace", "workspace": true },
                    "title": [{ "plain_text": "Tasks" }],
                    "description": [],
                    "last_edited_time": "2026-11-20T02:00:00.000Z",
                    "properties": { "Name": { "id": "title", "type": "title", "title": {} } }
                }))
            }),
        )
        .route(
            "/v1/databases/{id}/query",
            post(|AxumPath(id): AxumPath<String>| async move {
                let rows: Vec<serde_json::Value> = ["row-1", "row-2", "row-3"]
                    .into_iter()
                    .map(|rid| {
                        json!({
                            "object": "page",
                            "id": rid,
                            "url": format!("https://www.notion.so/{rid}"),
                            "parent": { "type": "database_id", "database_id": id },
                            "archived": false,
                            "last_edited_time": "2026-11-20T02:00:00.000Z",
                            "properties": { "Name": { "type": "title", "title": [{ "plain_text": rid }] } }
                        })
                    })
                    .collect();
                Json(json!({
                    "results": rows,
                    "has_more": false,
                    "next_cursor": null
                }))
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(&dir.path().join("prefetch.db")).unwrap();
    let cfg = crate::config::AppConfig {
        api_base_url: format!("http://{addr}/v1"),
        active_poll_ms: 120,
        sync_poll_ms: 60_000,
        ..Default::default()
    };
    let auth = crate::auth::AuthManager::from_token(cfg.clone(), "ntn_prefetch");
    let ws_id = auth.active_workspace_id().await;

    let make_page = |id: &str, title: &str, edited: &str| NotionPage {
        id: id.into(),
        workspace_id: ws_id.clone(),
        parent_type: "page_id".into(),
        parent_id: Some("root-1".into()),
        title: title.into(),
        last_edited_time: Some(edited.into()),
        ..Default::default()
    };
    for p in [
        make_page("p-a", "A", "2026-11-20T05:00:00Z"),
        make_page("p-b", "B", "2026-11-20T04:00:00Z"),
        make_page("p-c", "C", "2026-11-20T03:00:00Z"),
        make_page("p-d", "D", "2026-11-20T02:00:00Z"),
    ] {
        storage.upsert_page(&p).unwrap();
    }

    let client = NotionClient::new(&cfg, auth).unwrap();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let ctrl = spawn_sync_engine(cfg, client, storage.clone(), ev_tx);

    // 1. Interactive focus on p-a warms up to SIBLING_PAGE_PREFETCH_LIMIT (2) uncached siblings.
    ctrl.set_focus(FocusTarget {
        page_id: Some("p-a".into()),
        database_id: None,
    });

    let mut page_events = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let b_warm = storage
            .load_cached_children(&ws_id, "p-b")
            .unwrap()
            .is_some();
        let c_warm = storage
            .load_cached_children(&ws_id, "p-c")
            .unwrap()
            .is_some();
        if b_warm && c_warm {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("timed out waiting for interactive sibling prefetch (b={b_warm}, c={c_warm})");
        }
        while let Ok(ev) = ev_rx.try_recv() {
            if let CoreEvent::PageDetailUpdated(d) = ev {
                page_events.push(d.page.id);
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    while let Ok(ev) = ev_rx.try_recv() {
        if let CoreEvent::PageDetailUpdated(d) = ev {
            page_events.push(d.page.id);
        }
    }
    assert!(
        storage
            .load_cached_children(&ws_id, "p-d")
            .unwrap()
            .is_none(),
        "3rd sibling p-d must stay uncached due to SIBLING_PAGE_PREFETCH_LIMIT=2"
    );
    assert!(
        !page_events.iter().any(|id| id == "p-b" || id == "p-c"),
        "silent prefetch must not emit PageDetailUpdated for background siblings: {page_events:?}"
    );

    // 2. Add a brand-new uncached sibling and let periodic active polling tick (>= 250ms).
    // Periodic background polls MUST NOT prefetch siblings.
    storage
        .upsert_page(&make_page("p-e", "E", "2026-11-20T06:00:00Z"))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(280)).await;
    assert!(
        storage
            .load_cached_children(&ws_id, "p-e")
            .unwrap()
            .is_none(),
        "periodic background poll must never trigger sibling prefetch"
    );

    // 3. Interactive database focus warms up to 2 uncached rows (row-1, row-2) and skips row-3.
    ctrl.set_focus(FocusTarget {
        page_id: None,
        database_id: Some("db-1".into()),
    });
    let db_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let r1 = storage
            .load_cached_children(&ws_id, "row-1")
            .unwrap()
            .is_some();
        let r2 = storage
            .load_cached_children(&ws_id, "row-2")
            .unwrap()
            .is_some();
        if r1 && r2 {
            break;
        }
        if tokio::time::Instant::now() >= db_deadline {
            panic!("timed out waiting for interactive DB row prefetch (r1={r1}, r2={r2})");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        storage
            .load_cached_children(&ws_id, "row-3")
            .unwrap()
            .is_none(),
        "3rd database row must stay uncached due to SIBLING_PAGE_PREFETCH_LIMIT=2"
    );

    ctrl.request(SyncCommand::Shutdown);
    server.abort();
}
