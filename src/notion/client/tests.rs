use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::time::Instant;

use crate::{auth::AuthManager, config::AppConfig};

use super::{NotionClient, BLOCK_TREE_CONCURRENCY};

async fn mock_client(router: axum::Router) -> NotionClient {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let cfg = AppConfig {
        api_base_url: format!("http://{addr}/v1"),
        ..Default::default()
    };
    NotionClient::new(&cfg, AuthManager::from_token(cfg.clone(), "ntn_test")).unwrap()
}

#[tokio::test]
async fn create_posts_do_not_replay_after_ambiguous_gateway_errors() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for path in ["/pages", "/comments"] {
        for status in [502, 503, 504, 529] {
            let calls = Arc::new(AtomicUsize::new(0));
            let count = calls.clone();
            let router = axum::Router::new().route(
                &format!("/v1{path}"),
                axum::routing::post(move || {
                    let first = count.fetch_add(1, Ordering::SeqCst) == 0;
                    async move {
                        axum::http::StatusCode::from_u16(if first { status } else { 200 }).unwrap()
                    }
                }),
            );
            let client = mock_client(router).await;
            let err = client
                .request_json(reqwest::Method::POST, path, None)
                .await
                .unwrap_err();
            assert_eq!(
                err.downcast_ref::<super::NotionApiError>().unwrap().status,
                status
            );
            assert_eq!(calls.load(Ordering::SeqCst), 1, "{path} {status}");
        }
    }
}

#[tokio::test]
async fn page_edit_appends_deep_children_to_returned_parent_ids() {
    use axum::{extract::Path, routing::patch, Json, Router};
    use serde_json::{json, Value};
    let writes = Arc::new(Mutex::new(Vec::new()));
    let appended = writes.clone();
    let updated = writes.clone();
    let client = mock_client(
        Router::new()
            .route(
                "/v1/blocks/{id}",
                patch(
                    move |Path(id): Path<String>, Json(body): Json<Value>| async move {
                        updated.lock().unwrap().push((id.clone(), body));
                        Json(json!({"id": id, "type": "heading_1"}))
                    },
                ),
            )
            .route(
                "/v1/blocks/{id}/children",
                patch(
                    move |Path(id): Path<String>, Json(body): Json<Value>| async move {
                        appended.lock().unwrap().push((id.clone(), body.clone()));
                        let results: Vec<_> = body["children"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .enumerate()
                            .map(|(i, value)| {
                                let mut block = value.clone();
                                block["id"] = json!(format!("{id}-{i}"));
                                block
                            })
                            .collect();
                        Json(json!({"results": results}))
                    },
                ),
            ),
    )
    .await;
    let heading = crate::parser::parse_notion_block(
        &json!({"id": "heading", "type":"heading_1", "heading_1":{"rich_text":[{"plain_text":"Existing"}]}}),
        "page",
        None,
    );
    crate::page_edit::PageEdit::plan(
        "page",
        &[heading],
        "# Existing\n  - List\n    > ▸ Toggle\n      ### New heading\n        leaf",
    )
    .unwrap()
    .apply(&client, "page")
    .await
    .unwrap();
    let writes = writes.lock().unwrap();
    assert_eq!(writes.len(), 4);
    assert_eq!(
        writes[0],
        (
            "heading".into(),
            json!({"heading_1":{"is_toggleable":true}})
        )
    );
    for (index, (parent, ty)) in [("heading", "bulleted_list_item"), ("heading-0", "toggle")]
        .iter()
        .enumerate()
    {
        let (id, body) = &writes[index + 1];
        assert_eq!(id, parent);
        let child = &body["children"][0];
        assert_eq!(child["type"], *ty);
        assert!(child[*ty].get("children").is_none());
    }
    let (parent, body) = &writes[3];
    assert_eq!(parent, "heading-0-0");
    let heading = &body["children"][0]["heading_3"];
    assert_eq!(heading["is_toggleable"], true);
    assert_eq!(
        heading["children"][0]["paragraph"]["rich_text"][0]["text"]["content"],
        "leaf"
    );
}

#[test]
fn test_parse_retry_after_preserves_values_over_120s_and_http_date() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-11-20T10:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);

    assert_eq!(
        NotionClient::parse_retry_after_header(Some("180"), now),
        Duration::from_secs(180)
    );
    assert_eq!(
        NotionClient::parse_retry_after_header(Some("360.5"), now),
        Duration::from_secs_f64(360.5)
    );
    assert_eq!(
        NotionClient::parse_retry_after_header(Some("0"), now),
        Duration::from_millis(50)
    );
    assert_eq!(
        NotionClient::parse_retry_after_header(Some("Fri, 20 Nov 2026 10:04:00 GMT"), now),
        Duration::from_secs(240)
    );
    assert_eq!(
        NotionClient::parse_retry_after_header(None, now),
        Duration::from_secs(1)
    );
}

#[tokio::test]
async fn test_rate_limit_cooldown_honors_over_120s_and_extension_while_sleeping() {
    let cfg = AppConfig::default();
    let auth = AuthManager::from_token(cfg.clone(), "ntn_test_cooldown");
    let client = NotionClient::new(&cfg, auth).unwrap();

    // Deterministic virtual clock anchored at an Instant (zero wall-clock sleep).
    let origin = Instant::now();
    let elapsed = Arc::new(Mutex::new(Duration::ZERO));
    let recorded_sleeps = Arc::new(Mutex::new(Vec::<Duration>::new()));

    // Initial 10s cooldown recorded at t=0.
    client.record_rate_limit_wait_at(origin, Duration::from_secs(10));

    let elapsed_now = Arc::clone(&elapsed);
    let elapsed_sleep = Arc::clone(&elapsed);
    let sleeps_cap = Arc::clone(&recorded_sleeps);
    let client_ext = client.clone();

    client
        .wait_for_rate_limit_cooldown_with(
            move || origin + *elapsed_now.lock().unwrap(),
            move |dur| {
                let elapsed_sleep = Arc::clone(&elapsed_sleep);
                let sleeps_cap = Arc::clone(&sleeps_cap);
                let client_ext = client_ext.clone();
                async move {
                    let call_idx = {
                        let mut s = sleeps_cap.lock().unwrap();
                        s.push(dur);
                        s.len()
                    };
                    if call_idx == 1 {
                        // Mid-sleep (t=5s), another request receives Retry-After: 240s (>120s!)
                        // extending cooldown to t = 5s + 240s = 245s.
                        client_ext.record_rate_limit_wait_at(
                            origin + Duration::from_secs(5),
                            Duration::from_secs(240),
                        );
                    }
                    *elapsed_sleep.lock().unwrap() += dur;
                }
            },
        )
        .await;

    let sleeps = recorded_sleeps.lock().unwrap().clone();
    assert_eq!(
        sleeps,
        vec![Duration::from_secs(10), Duration::from_secs(235)],
        "waiter must re-check cooldown after waking and honor full >120s extension"
    );
    assert_eq!(*elapsed.lock().unwrap(), Duration::from_secs(245));
}

#[tokio::test]
async fn test_rate_limit_cooldown_real_concurrent_extension_while_sleeping() {
    let cfg = AppConfig::default();
    let auth = AuthManager::from_token(cfg.clone(), "ntn_test_cooldown_live");
    let client = NotionClient::new(&cfg, auth).unwrap();

    let start = Instant::now();
    client.record_rate_limit_wait(Duration::from_millis(80));
    let waiter_client = client.clone();
    let waiter = tokio::spawn(async move {
        waiter_client.wait_for_rate_limit_cooldown().await;
        Instant::now()
    });

    tokio::time::sleep(Duration::from_millis(30)).await;
    // Extend cooldown while waiter is mid-sleep
    client.record_rate_limit_wait(Duration::from_millis(160));

    let finished = waiter.await.unwrap();
    assert!(
        finished.duration_since(start) >= Duration::from_millis(170),
        "concurrent waiter must honor cooldown extended while sleeping (elapsed={:?})",
        finished.duration_since(start)
    );
}

#[tokio::test]
async fn fetch_block_tree_streams_past_slow_sibling_and_caps_total_concurrency_at_3() {
    use axum::{extract::Path as AxumPath, routing::get, Json, Router};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;
    use tokio::sync::Notify;

    let wake_slow_sibling = Arc::new(Notify::new());
    let wake_for_handler = Arc::clone(&wake_slow_sibling);
    let in_flight = Arc::new(AtomicUsize::new(0));
    let peak_in_flight = Arc::new(AtomicUsize::new(0));
    let in_flight_h = Arc::clone(&in_flight);
    let peak_h = Arc::clone(&peak_in_flight);

    let app = Router::new().route(
        "/v1/blocks/{id}/children",
        get(move |AxumPath(id): AxumPath<String>| {
            let wake = Arc::clone(&wake_for_handler);
            let cur = Arc::clone(&in_flight_h);
            let peak = Arc::clone(&peak_h);
            async move {
                // Part A: 4 sibling containers; c0 waits until c3 has started.
                if id == "page-stream" {
                    return Json(json!({
                        "results": [
                            { "id": "c0", "type": "toggle", "has_children": true, "toggle": { "rich_text": [{ "plain_text": "C0" }] } },
                            { "id": "c1", "type": "toggle", "has_children": true, "toggle": { "rich_text": [{ "plain_text": "C1" }] } },
                            { "id": "c2", "type": "toggle", "has_children": true, "toggle": { "rich_text": [{ "plain_text": "C2" }] } },
                            { "id": "c3", "type": "toggle", "has_children": true, "toggle": { "rich_text": [{ "plain_text": "C3" }] } }
                        ],
                        "has_more": false,
                        "next_cursor": null
                    }));
                }
                if id == "c0" {
                    wake.notified().await;
                    return Json(json!({
                        "results": [{ "id": "c0-leaf", "type": "paragraph", "has_children": false, "paragraph": { "rich_text": [{ "plain_text": "leaf0" }] } }],
                        "has_more": false,
                        "next_cursor": null
                    }));
                }
                if id == "c3" {
                    wake.notify_waiters();
                    return Json(json!({
                        "results": [{ "id": "c3-leaf", "type": "paragraph", "has_children": false, "paragraph": { "rich_text": [{ "plain_text": "leaf3" }] } }],
                        "has_more": false,
                        "next_cursor": null
                    }));
                }
                if id == "c1" || id == "c2" {
                    return Json(json!({
                        "results": [{ "id": format!("{id}-leaf"), "type": "paragraph", "has_children": false, "paragraph": { "rich_text": [{ "plain_text": id }] } }],
                        "has_more": false,
                        "next_cursor": null
                    }));
                }

                // Part B: 2-level nested tree (3 parents x 3 children = 9 nested containers).
                let active = cur.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(active, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(20)).await;
                let body = if id == "page-nested" {
                    json!({
                        "results": [
                            { "id": "p0", "type": "toggle", "has_children": true, "toggle": { "rich_text": [{ "plain_text": "P0" }] } },
                            { "id": "p1", "type": "toggle", "has_children": true, "toggle": { "rich_text": [{ "plain_text": "P1" }] } },
                            { "id": "p2", "type": "toggle", "has_children": true, "toggle": { "rich_text": [{ "plain_text": "P2" }] } }
                        ],
                        "has_more": false,
                        "next_cursor": null
                    })
                } else if id.starts_with('p') && id.len() == 2 {
                    json!({
                        "results": [
                            { "id": format!("{id}-k0"), "type": "toggle", "has_children": true, "toggle": { "rich_text": [{ "plain_text": "K0" }] } },
                            { "id": format!("{id}-k1"), "type": "toggle", "has_children": true, "toggle": { "rich_text": [{ "plain_text": "K1" }] } },
                            { "id": format!("{id}-k2"), "type": "toggle", "has_children": true, "toggle": { "rich_text": [{ "plain_text": "K2" }] } }
                        ],
                        "has_more": false,
                        "next_cursor": null
                    })
                } else {
                    json!({
                        "results": [{ "id": format!("{id}-leaf"), "type": "paragraph", "has_children": false, "paragraph": { "rich_text": [{ "plain_text": id }] } }],
                        "has_more": false,
                        "next_cursor": null
                    })
                };
                cur.fetch_sub(1, Ordering::SeqCst);
                Json(body)
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let cfg = AppConfig {
        api_base_url: format!("http://{addr}/v1"),
        ..Default::default()
    };
    let auth = AuthManager::from_token(cfg.clone(), "ntn_test_tree");
    let client = NotionClient::new(&cfg, auth).unwrap();

    // Part A: must NOT deadlock on chunks(3) boundary — c3 must start while c0 is still blocked.
    let streamed = tokio::time::timeout(
        Duration::from_secs(5),
        client.fetch_block_tree("page-stream", None),
    )
    .await
    .expect("buffer_unordered must stream past slow sibling c0 into c3 without chunk barrier")
    .unwrap();
    let ids: Vec<&str> = streamed.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(ids, vec!["c0", "c1", "c2", "c3"]);
    assert_eq!(streamed[0].children[0].id, "c0-leaf");
    assert_eq!(streamed[3].children[0].id, "c3-leaf");

    // Part B: total concurrent requests across all recursion depths must stay <= 3.
    peak_in_flight.store(0, Ordering::SeqCst);
    let nested = tokio::time::timeout(
        Duration::from_secs(5),
        client.fetch_block_tree("page-nested", None),
    )
    .await
    .expect("nested block tree fetch should complete promptly")
    .unwrap();
    let peak = peak_in_flight.load(Ordering::SeqCst);
    assert!(
        (2..=BLOCK_TREE_CONCURRENCY).contains(&peak),
        "expected bounded concurrent peak in 2..={BLOCK_TREE_CONCURRENCY}, got {peak}"
    );
    assert_eq!(nested.len(), 3);
    let leaf_count: usize = nested
        .iter()
        .flat_map(|p| &p.children)
        .map(|k| k.children.len())
        .sum();
    assert_eq!(leaf_count, 9);

    server.abort();
}

#[tokio::test]
async fn unsafe_block_segments_fail_before_transport() {
    let client = mock_client(axum::Router::new()).await;
    for id in [
        "",
        ".",
        "..",
        "../pages/x",
        "abc?foo=1",
        "a/b",
        "a#frag",
        "a\\b",
        "%2f",
        " x",
        "x y",
        "x\u{7f}",
    ] {
        let err = client.get_block_json(id).await.unwrap_err();
        assert_eq!(
            err.downcast_ref::<crate::models::CodedError>()
                .unwrap()
                .code,
            "invalid_input"
        );
    }
}
