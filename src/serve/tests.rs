use axum::http::{header, StatusCode};
use bitefoundry_serve::{is_loopback_host_header, normalize_origin, origin_allowed};
use serde_json::{json, Value};

use super::*;

#[test]
fn host_and_origin_helpers_accept_valid_and_reject_lookalikes() {
    for ok in ["127.0.0.1:8791", "localhost", "[::1]:8791", "localhost:1"] {
        assert!(is_loopback_host_header(ok), "{ok}");
    }
    for bad in [
        "evil.example",
        "127.0.0.1.evil.example",
        "localhost.evil.example:8791",
        "evil.example:8791",
        "",
    ] {
        assert!(!is_loopback_host_header(bad), "{bad}");
    }

    let allowed = vec!["https://app.example.com".to_string(), "*".to_string()];
    assert!(origin_allowed("https://app.example.com", &allowed));
    assert!(origin_allowed("HTTPS://APP.EXAMPLE.COM", &allowed));
    assert!(origin_allowed("https://app.example.com:443", &allowed));
    assert!(!origin_allowed("http://app.example.com", &allowed));
    assert!(!origin_allowed(
        "https://app.example.com.evil.example",
        &allowed
    ));
    assert!(!origin_allowed("https://app.example.com:8443", &allowed));
    assert!(!origin_allowed("null", &allowed));
    assert!(!origin_allowed("*", &allowed));
    assert_eq!(normalize_origin("https://app.example.com/path"), None);
    assert_eq!(normalize_origin("*"), None);
    assert!(!origin_allowed("http://127.0.0.1:8791", &[]));
}

#[test]
fn serve_key_resolution_covers_loopback_and_remote_binds() {
    // Non-loopback without a key always fails, with or without --allow-keyless.
    for keyless in [false, true] {
        let err = resolve_serve_key(None, None, keyless, false, "0.0.0.0").unwrap_err();
        assert!(
            err.to_string()
                .to_ascii_lowercase()
                .contains("refusing to bind non-loopback"),
            "{err}"
        );
    }
    assert!(resolve_serve_key(Some("  "), Some(""), false, false, "0.0.0.0").is_err());
    assert_eq!(
        resolve_serve_key(Some("k1"), None, false, false, "0.0.0.0").unwrap(),
        KeyMode::Provided("k1".into())
    );

    // Loopback without a key generates 32 random bytes (64 hex characters).
    let KeyMode::Generated(first) =
        resolve_serve_key(None, None, false, true, "127.0.0.1").unwrap()
    else {
        panic!("expected a generated key");
    };
    let KeyMode::Generated(second) =
        resolve_serve_key(None, Some(" "), false, true, "127.0.0.1").unwrap()
    else {
        panic!("expected a generated key");
    };
    assert_eq!(first.len(), 64);
    assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(first, second);

    // --allow-keyless only applies on loopback and only when no key was given.
    assert_eq!(
        resolve_serve_key(None, None, true, true, "127.0.0.1").unwrap(),
        KeyMode::Keyless
    );
    assert_eq!(
        resolve_serve_key(Some("k2"), None, true, true, "127.0.0.1").unwrap(),
        KeyMode::Provided("k2".into())
    );
    // The flag wins over the environment variable.
    assert_eq!(
        resolve_serve_key(Some("flag"), Some("env"), false, true, "127.0.0.1").unwrap(),
        KeyMode::Provided("flag".into())
    );
    assert_eq!(
        resolve_serve_key(None, Some("env"), false, true, "127.0.0.1").unwrap(),
        KeyMode::Provided("env".into())
    );
}

struct TestServer {
    base_url: String,
    client: reqwest::Client,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn spawn_test_server(
    api_key: Option<&str>,
    options: ServeOptions,
    seed: impl FnOnce(&Storage),
) -> TestServer {
    let mut cfg = AppConfig {
        api_base_url: "http://127.0.0.1:1/v1".into(),
        ..Default::default()
    };
    cfg.upsert_workspace(
        crate::config::WorkspaceProfile {
            name: "ws-test".into(),
            workspace_id: "ws-test".into(),
            workspace_name: "Test Workspace".into(),
            auth_mode: "integration".into(),
            api_base_url: Some("http://127.0.0.1:1/v1".into()),
            ..Default::default()
        },
        true,
    );
    let auth = AuthManager::from_token(cfg.clone(), "ntn_test_token");
    let notion_client = NotionClient::new(&cfg, auth.clone()).unwrap();
    let storage = Storage::open_in_memory().unwrap();
    seed(&storage);

    let state = Arc::new(ApiState {
        config: cfg,
        auth,
        client: notion_client,
        storage,
        api_key: api_key.map(str::to_string),
    });
    let app = build_router_with(state, options);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    TestServer {
        base_url: format!("http://{addr}"),
        client,
        handle,
    }
}

fn sample_page(id: &str, title: &str, plain_text: &str) -> crate::models::NotionPage {
    crate::models::NotionPage {
        id: id.into(),
        workspace_id: "ws-test".into(),
        parent_type: "workspace".into(),
        title: title.into(),
        url: format!("https://www.notion.so/{id}"),
        plain_text: plain_text.into(),
        last_edited_time: Some("2026-01-15T10:00:00.000Z".into()),
        ..Default::default()
    }
}

#[tokio::test]
async fn http_health_returns_ok_and_version_without_auth() {
    let srv = spawn_test_server(Some("secret-key"), ServeOptions::default(), |_| {}).await;
    let resp = srv
        .client
        .get(format!("{}/health", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["ok"], json!(true));
    assert_eq!(body["service"], json!("notion-cli"));
    assert_eq!(body["version"], json!(env!("CARGO_PKG_VERSION")));
}

#[tokio::test]
async fn http_workspaces_returns_configured_workspaces() {
    let srv = spawn_test_server(None, ServeOptions::default(), |_| {}).await;
    let resp = srv
        .client
        .get(format!("{}/api/v1/workspaces", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["ok"], json!(true));
    assert_eq!(body["active_workspace"], json!("ws-test"));
    let workspaces = body["workspaces"].as_array().unwrap();
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0]["workspace_id"], json!("ws-test"));
    assert_eq!(workspaces[0]["workspace_name"], json!("Test Workspace"));
}

#[tokio::test]
async fn http_search_returns_seeded_sqlite_hits_as_valid_json() {
    let srv = spawn_test_server(None, ServeOptions::default(), |storage| {
        storage
            .upsert_pages(&[
                sample_page(
                    "page-arch",
                    "Architecture Roadmap",
                    "Hardening module boundaries and HTTP contract tests",
                ),
                sample_page("page-lunch", "Lunch Menu", "Bibimbap and kimchi stew"),
            ])
            .unwrap();
        storage
            .set_sync_cursor("workspace-complete:ws-test", Some("done"))
            .unwrap();
    })
    .await;

    let resp = srv
        .client
        .get(format!("{}/api/v1/search?q=Architecture", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["ok"], json!(true));
    assert_eq!(body["count"], json!(1));
    let results = body["results"].as_array().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["id"], json!("page-arch"));
    assert_eq!(results[0]["title"], json!("Architecture Roadmap"));

    let empty_resp = srv
        .client
        .get(format!(
            "{}/api/v1/search?q=no-such-term-xyz&offline=true",
            srv.base_url
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(empty_resp.status(), StatusCode::OK);
    let empty_body: Value = empty_resp.json().await.unwrap();
    assert_eq!(empty_body["ok"], json!(true));
    assert_eq!(empty_body["count"], json!(0));
    assert_eq!(empty_body["results"], json!([]));
}

#[tokio::test]
async fn http_pages_list_and_get_offline_return_seeded_data() {
    let srv = spawn_test_server(None, ServeOptions::default(), |storage| {
        let page = sample_page("page-seeded-1", "Runbook", "Deploy checklist");
        let block = crate::models::NotionBlock {
            id: "blk-1".into(),
            page_id: "page-seeded-1".into(),
            block_type: "paragraph".into(),
            kind: crate::models::NotionBlockKind::Paragraph {
                rich_text: vec![crate::models::RichTextSpan::plain("Deploy checklist")],
                color: crate::models::NotionColor::Default,
            },
            ..Default::default()
        };
        storage
            .save_page_detail(&crate::models::NotionPageDetail {
                page,
                blocks: vec![block],
                comments: Vec::new(),
                comments_error: None,
                markdown: "Deploy checklist".into(),
                media: Vec::new(),
            })
            .unwrap();
    })
    .await;

    let list_resp = srv
        .client
        .get(format!("{}/api/v1/pages?offline=true", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_body: Value = list_resp.json().await.unwrap();
    assert_eq!(list_body["ok"], json!(true));
    assert_eq!(list_body["count"], json!(1));
    assert_eq!(list_body["pages"][0]["id"], json!("page-seeded-1"));

    let get_resp = srv
        .client
        .get(format!(
            "{}/api/v1/pages/page-seeded-1?offline=true&fields=title,markdown",
            srv.base_url
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(get_resp.status(), StatusCode::OK);
    let get_body: Value = get_resp.json().await.unwrap();
    assert_eq!(get_body["ok"], json!(true));
    assert_eq!(get_body["detail"]["title"], json!("Runbook"));
    assert_eq!(
        get_body["detail"]["markdown"].as_str().map(str::trim),
        Some("Deploy checklist")
    );
}

#[tokio::test]
async fn http_auth_bearer_and_x_api_key_enforcement() {
    let srv = spawn_test_server(Some("top-secret-token"), ServeOptions::default(), |_| {}).await;
    let url = format!("{}/api/v1/workspaces", srv.base_url);

    // Missing credentials -> 401
    let missing = srv.client.get(&url).send().await.unwrap();
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
    let missing_body: Value = missing.json().await.unwrap();
    assert_eq!(missing_body["ok"], json!(false));
    assert_eq!(missing_body["error"]["code"], json!("unauthorized"));

    // Wrong Bearer token -> 401
    let wrong = srv
        .client
        .get(&url)
        .header(header::AUTHORIZATION, "Bearer wrong-token")
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

    // Missing "Bearer " prefix -> 401
    let raw_auth = srv
        .client
        .get(&url)
        .header(header::AUTHORIZATION, "top-secret-token")
        .send()
        .await
        .unwrap();
    assert_eq!(raw_auth.status(), StatusCode::UNAUTHORIZED);

    // Valid Bearer token -> 200
    let valid_bearer = srv
        .client
        .get(&url)
        .header(header::AUTHORIZATION, "Bearer top-secret-token")
        .send()
        .await
        .unwrap();
    assert_eq!(valid_bearer.status(), StatusCode::OK);
    let bearer_body: Value = valid_bearer.json().await.unwrap();
    assert_eq!(bearer_body["ok"], json!(true));

    // Valid x-api-key header -> 200
    let valid_header = srv
        .client
        .get(&url)
        .header("x-api-key", "top-secret-token")
        .send()
        .await
        .unwrap();
    assert_eq!(valid_header.status(), StatusCode::OK);
    let header_body: Value = valid_header.json().await.unwrap();
    assert_eq!(header_body["ok"], json!(true));
}

#[tokio::test]
async fn http_rejects_foreign_origin_and_cross_site_fetch_with_403() {
    let default_srv = spawn_test_server(None, ServeOptions::default(), |_| {}).await;

    let bad_origin = default_srv
        .client
        .get(format!("{}/health", default_srv.base_url))
        .header(header::ORIGIN, "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);
    let bad_origin_body: Value = bad_origin.json().await.unwrap();
    assert_eq!(bad_origin_body["ok"], json!(false));
    assert_eq!(bad_origin_body["error"]["code"], json!("forbidden_origin"));

    let cross_site = default_srv
        .client
        .get(format!("{}/api/v1/workspaces", default_srv.base_url))
        .header("sec-fetch-site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(cross_site.status(), StatusCode::FORBIDDEN);
    let cross_site_body: Value = cross_site.json().await.unwrap();
    assert_eq!(
        cross_site_body["error"]["code"],
        json!("cross_site_forbidden")
    );

    let cors_srv = spawn_test_server(
        None,
        ServeOptions {
            cors_origins: vec!["https://allowed.example".into()],
            ..ServeOptions::default()
        },
        |_| {},
    )
    .await;

    let allowed = cors_srv
        .client
        .get(format!("{}/health", cors_srv.base_url))
        .header(header::ORIGIN, "https://allowed.example")
        .send()
        .await
        .unwrap();
    assert_eq!(allowed.status(), StatusCode::OK);
    assert_eq!(
        allowed
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("https://allowed.example")
    );

    let rejected = cors_srv
        .client
        .get(format!("{}/health", cors_srv.base_url))
        .header(header::ORIGIN, "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn http_rejects_foreign_host_header_with_403() {
    let default_srv = spawn_test_server(None, ServeOptions::default(), |_| {}).await;

    let bad_host = default_srv
        .client
        .get(format!("{}/health", default_srv.base_url))
        .header(header::HOST, "evil.example:8791")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_host.status(), StatusCode::FORBIDDEN);
    let bad_host_body: Value = bad_host.json().await.unwrap();
    assert_eq!(bad_host_body["ok"], json!(false));
    assert_eq!(bad_host_body["error"]["code"], json!("forbidden_host"));

    let lookalike_host = default_srv
        .client
        .get(format!("{}/api/v1/workspaces", default_srv.base_url))
        .header(header::HOST, "127.0.0.1.evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(lookalike_host.status(), StatusCode::FORBIDDEN);

    let custom_host_srv = spawn_test_server(
        None,
        ServeOptions {
            allowed_hosts: vec!["notion.internal".into()],
            ..ServeOptions::default()
        },
        |_| {},
    )
    .await;
    let allowed_host = custom_host_srv
        .client
        .get(format!("{}/health", custom_host_srv.base_url))
        .header(header::HOST, "notion.internal:8791")
        .send()
        .await
        .unwrap();
    assert_eq!(allowed_host.status(), StatusCode::OK);
}

#[tokio::test]
async fn http_unknown_route_returns_404() {
    let srv = spawn_test_server(None, ServeOptions::default(), |_| {}).await;

    let unknown_api = srv
        .client
        .get(format!("{}/api/v1/does-not-exist", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(unknown_api.status(), StatusCode::NOT_FOUND);

    let unknown_root = srv
        .client
        .get(format!("{}/totally-unknown", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(unknown_root.status(), StatusCode::NOT_FOUND);
}
