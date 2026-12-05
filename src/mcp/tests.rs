use bitefoundry_mcp::{
    read_line_bounded, run_io, BoundedLine, INVALID_REQUEST, MAX_RPC_LINE_BYTES,
};
use serde_json::{json, Value};
use tokio::io::BufReader;

use super::*;

#[test]
fn test_mcp_exposes_22_english_tools() {
    let tools = tool_definitions();
    assert_eq!(tools.len(), 22);
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .collect();
    for expected in [
        "whoami",
        "list_workspaces",
        "list_users",
        "search_pages",
        "get_page",
        "get_page_blocks",
        "create_page",
        "update_page",
        "append_blocks",
        "update_block",
        "toggle_todo",
        "replace_page_markdown",
        "delete_block",
        "archive_page",
        "list_databases",
        "query_database",
        "create_database_item",
        "update_database_item",
        "list_comments",
        "add_comment",
        "download_media",
        "sync_now",
    ] {
        assert!(names.contains(&expected), "Missing MCP tool: {expected}");
    }
    for costed in [
        "sync_now",
        "get_page",
        "get_page_blocks",
        "search_pages",
        "query_database",
        "list_databases",
        "list_users",
        "list_comments",
        "create_page",
        "append_blocks",
        "replace_page_markdown",
        "download_media",
    ] {
        let tool = tools.iter().find(|t| t["name"] == costed).unwrap();
        assert!(
            tool["description"].as_str().unwrap().contains("Cost:"),
            "{costed} must state its request cost"
        );
    }
    let sync_now = tools.iter().find(|t| t["name"] == "sync_now").unwrap();
    assert_eq!(
        sync_now["inputSchema"]["properties"]["full"]["type"],
        "boolean"
    );
    for tool in &tools {
        let len = tool["description"].as_str().unwrap_or("").chars().count();
        assert!(
            len < 600,
            "{} description is {len} characters",
            tool["name"]
        );
    }
    for tool in &tools {
        let desc = tool["description"].as_str().unwrap_or("");
        assert!(!desc.is_empty());
        assert!(
            !desc.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c)),
            "MCP description must be 100% English: {desc}"
        );
    }
    let get_page = tools.iter().find(|t| t["name"] == "get_page").unwrap();
    assert_eq!(
        get_page["inputSchema"]["properties"]["fields"]["type"],
        "array"
    );
}

#[test]
fn test_mcp_every_tool_property_has_description() {
    let tools = tool_definitions();
    for tool in &tools {
        let tool_name = tool["name"].as_str().unwrap_or("<unknown>");
        let props = tool["inputSchema"]["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("{tool_name} must define inputSchema.properties object"));
        for (prop_name, schema) in props {
            let desc = schema
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            assert!(
                !desc.is_empty(),
                "MCP tool `{tool_name}` property `{prop_name}` is missing a non-empty description"
            );
            assert!(
                !desc.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c)),
                "MCP tool `{tool_name}` property `{prop_name}` description must be 100% English: {desc}"
            );
        }
    }
}

#[test]
fn test_mcp_every_tool_has_valid_annotations_and_strict_schema() {
    let tools = tool_definitions();
    assert_eq!(tools.len(), 22);

    for tool in &tools {
        let tool_name = tool["name"].as_str().unwrap_or("<unknown>");

        assert_eq!(
            tool["inputSchema"]["type"], "object",
            "MCP tool `{tool_name}` inputSchema.type must be \"object\""
        );
        assert_eq!(
            tool["inputSchema"]["additionalProperties"],
            json!(false),
            "MCP tool `{tool_name}` must set inputSchema.additionalProperties = false"
        );

        let ann = tool["annotations"]
            .as_object()
            .unwrap_or_else(|| panic!("MCP tool `{tool_name}` is missing annotations object"));
        let title = ann
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        assert!(
            !title.is_empty(),
            "MCP tool `{tool_name}` annotations.title must be non-empty"
        );
        assert!(
            !title
                .chars()
                .any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c)),
            "MCP tool `{tool_name}` annotations.title must be 100% English: {title}"
        );
        for key in [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ] {
            assert!(
                ann.get(key).is_some_and(Value::is_boolean),
                "MCP tool `{tool_name}` missing boolean annotation `{key}`"
            );
        }
        if ann["readOnlyHint"].as_bool() == Some(true) {
            assert_eq!(
                ann["destructiveHint"].as_bool(),
                Some(false),
                "Read-only MCP tool `{tool_name}` must not set destructiveHint = true"
            );
        }
    }

    let by_name = |name: &str| {
        tools
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("Missing tool `{name}`"))
    };
    for destructive in ["archive_page", "replace_page_markdown", "delete_block"] {
        let tool = by_name(destructive);
        assert_eq!(tool["annotations"]["destructiveHint"], json!(true));
        let schema = &tool["inputSchema"];
        assert!(schema["required"]
            .as_array()
            .is_some_and(|req| req.contains(&json!("confirm"))));
        assert_eq!(schema["properties"]["confirm"]["type"], "boolean");
    }
    assert_eq!(
        by_name("list_workspaces")["annotations"]["openWorldHint"],
        json!(false)
    );
    for ro in [
        "whoami",
        "list_workspaces",
        "list_users",
        "search_pages",
        "get_page",
        "get_page_blocks",
        "list_databases",
        "query_database",
        "list_comments",
    ] {
        assert_eq!(
            by_name(ro)["annotations"]["readOnlyHint"],
            json!(true),
            "`{ro}` should be readOnlyHint = true"
        );
    }
    for rw in [
        "create_page",
        "update_page",
        "append_blocks",
        "update_block",
        "toggle_todo",
        "replace_page_markdown",
        "delete_block",
        "archive_page",
        "create_database_item",
        "update_database_item",
        "add_comment",
        "download_media",
        "sync_now",
    ] {
        assert_eq!(
            by_name(rw)["annotations"]["readOnlyHint"],
            json!(false),
            "`{rw}` should be readOnlyHint = false"
        );
    }
}

#[tokio::test]
async fn mcp_stdio_enforces_8mib_bounded_line_cap_and_recovers() {
    let cfg = server_config(false, DEFAULT_MAX_OUTPUT_CHARS);
    assert_eq!(cfg.max_line_bytes, MAX_RPC_LINE_BYTES);

    // Bounded reader drains oversized frames without unbounded allocation.
    let mut raw = Vec::new();
    raw.extend_from_slice(&[b'x'; 128]);
    raw.push(b'\n');
    raw.extend_from_slice(b"ok\n");
    let mut reader = BufReader::with_capacity(16, raw.as_slice());
    assert_eq!(
        read_line_bounded(&mut reader, 32).await.unwrap(),
        BoundedLine::TooLong
    );
    assert_eq!(
        read_line_bounded(&mut reader, 32).await.unwrap(),
        BoundedLine::Line("ok".to_string())
    );

    // Full server loop emits INVALID_REQUEST for an oversized frame and serves the next ping.
    let app_cfg = AppConfig::default();
    let auth = AuthManager::from_token(app_cfg.clone(), "ntn_test_token");
    let client = NotionClient::new(&app_cfg, auth.clone()).unwrap();
    let storage = Storage::open_in_memory().unwrap();
    let handler = NotionMcpHandler::new(app_cfg, auth, client, storage);

    let mut input = Vec::new();
    input.extend_from_slice(&[b'A'; 128]);
    input.push(b'\n');
    input.extend_from_slice(br#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#);
    input.push(b'\n');

    let mut output = Vec::new();
    run_io(
        cfg.with_max_line_bytes(64),
        handler,
        BufReader::new(input.as_slice()),
        &mut output,
    )
    .await
    .unwrap();

    let lines: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["error"]["code"], INVALID_REQUEST);
    assert_eq!(lines[1]["id"], 7);
    assert_eq!(lines[1]["result"], json!({}));
}

#[tokio::test]
async fn mcp_get_page_compact_omitted_properties_and_selective_fields_projection() {
    use axum::{extract::State, routing::get, Json, Router};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::net::TcpListener;

    #[derive(Clone, Default)]
    struct MockState {
        block_reqs: Arc<AtomicUsize>,
        comment_reqs: Arc<AtomicUsize>,
    }

    let page_id = "11111111-1111-1111-1111-111111111111";
    let state = MockState::default();
    let app = Router::new()
        .route(
            "/v1/pages/11111111-1111-1111-1111-111111111111",
            get(|| async {
                Json(json!({
                    "object": "page",
                    "id": "11111111-1111-1111-1111-111111111111",
                    "url": "https://www.notion.so/11111111111111111111111111111111",
                    "parent": { "type": "database_id", "database_id": "db-stories" },
                    "archived": false,
                    "created_time": "2026-01-01T00:00:00.000Z",
                    "last_edited_time": "2026-11-01T00:00:00.000Z",
                    "created_by": { "object": "user", "id": "u-creator", "name": "Alice" },
                    "last_edited_by": { "object": "user", "id": "u-editor" },
                    "properties": {
                        "Name": { "type": "title", "title": [{ "plain_text": "Checkout Flow" }] },
                        "Status": { "type": "status", "status": { "name": "In Review", "color": "blue" } },
                        "Acceptance Criteria": {
                            "type": "rich_text",
                            "rich_text": [{ "plain_text": "1. Card validates\n2. Receipt emailed" }]
                        },
                        "Empty Field": { "type": "rich_text", "rich_text": [] }
                    }
                }))
            }),
        )
        .route(
            "/v1/blocks/11111111-1111-1111-1111-111111111111/children",
            get(|State(st): State<MockState>| async move {
                st.block_reqs.fetch_add(1, Ordering::SeqCst);
                Json(json!({
                    "object": "list",
                    "results": [
                        {
                            "object": "block",
                            "id": "blk-1",
                            "type": "paragraph",
                            "has_children": false,
                            "paragraph": {
                                "rich_text": [{ "type": "text", "text": { "content": "Overview text" }, "plain_text": "Overview text" }]
                            }
                        }
                    ],
                    "has_more": false,
                    "next_cursor": Value::Null
                }))
            }),
        )
        .route(
            "/v1/comments",
            get(|State(st): State<MockState>| async move {
                st.comment_reqs.fetch_add(1, Ordering::SeqCst);
                Json(json!({
                    "object": "list",
                    "results": [
                        {
                            "object": "comment",
                            "id": "cmt-1",
                            "parent": { "type": "page_id", "page_id": "11111111-1111-1111-1111-111111111111" },
                            "discussion_id": "disc-1",
                            "created_by": { "object": "user", "id": "u-1", "name": "Reviewer" },
                            "created_time": "2026-11-01T01:00:00.000Z",
                            "rich_text": [{ "plain_text": "Looks good" }]
                        }
                    ],
                    "has_more": false,
                    "next_cursor": Value::Null
                }))
            }),
        )
        .with_state(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let base_url = format!("http://{addr}/v1");
    let mut cfg = AppConfig {
        api_base_url: base_url.clone(),
        ..Default::default()
    };
    cfg.upsert_workspace(
        crate::config::WorkspaceProfile {
            name: "default".into(),
            workspace_id: "default".into(),
            workspace_name: "Test".into(),
            auth_mode: "integration".into(),
            api_base_url: Some(base_url),
            ..Default::default()
        },
        true,
    );
    let auth = AuthManager::from_token(cfg.clone(), "ntn_test_token");
    let client = NotionClient::new(&cfg, auth.clone()).unwrap();
    let storage = Storage::open_in_memory().unwrap();

    // 1. Compact get_page surfaces populated properties in omitted.properties & mentions `fields` in hint.
    let compact_resp = handle_request_value(
        &cfg,
        &auth,
        &client,
        &storage,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "get_page", "arguments": { "page": page_id } }
        }),
    )
    .await
    .unwrap();
    assert_eq!(compact_resp["result"]["isError"], false, "{compact_resp}");
    let compact = &compact_resp["result"]["structuredContent"];
    assert_eq!(
        compact["omitted"]["properties"],
        json!([
            { "name": "Acceptance Criteria", "type": "rich_text" },
            { "name": "Name", "type": "title" },
            { "name": "Status", "type": "status" }
        ])
    );
    let hint = compact["hint"].as_str().unwrap();
    assert!(
        hint.contains("fields"),
        "hint should mention fields: {hint}"
    );
    assert_eq!(state.comment_reqs.load(Ordering::SeqCst), 0);

    // 2. Selective fields (metadata + dynamic properties) fetches NEITHER blocks NOR comments!
    let blocks_before = state.block_reqs.load(Ordering::SeqCst);
    let proj_resp = handle_request_value(
        &cfg,
        &auth,
        &client,
        &storage,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "get_page",
                "arguments": {
                    "page": page_id,
                    "fields": ["acceptance criteria", "properties.Status", "url", "created_by", "last_edited_by", "UnknownProp"]
                }
            }
        }),
    )
    .await
    .unwrap();
    assert_eq!(proj_resp["result"]["isError"], false, "{proj_resp}");
    let proj = &proj_resp["result"]["structuredContent"];
    assert_eq!(
        proj["properties"]["Acceptance Criteria"]["value"],
        "1. Card validates\n2. Receipt emailed"
    );
    assert_eq!(proj["properties"]["Status"]["value"]["name"], "In Review");
    assert_eq!(
        proj["url"],
        "https://www.notion.so/11111111111111111111111111111111"
    );
    assert_eq!(proj["created_by"], "Alice");
    assert_eq!(proj["last_edited_by"], "u-editor");
    assert_eq!(proj["missing_fields"], json!(["UnknownProp"]));
    assert!(proj.get("comments").is_none());
    assert!(proj.get("blocks").is_none());
    assert_eq!(state.block_reqs.load(Ordering::SeqCst), blocks_before);
    assert_eq!(state.comment_reqs.load(Ordering::SeqCst), 0);

    // 3. Requesting body_markdown still does NOT fetch comments.
    let body_resp = handle_request_value(
        &cfg,
        &auth,
        &client,
        &storage,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "get_page",
                "arguments": {
                    "page": page_id,
                    "fields": ["body_markdown", "Status"]
                }
            }
        }),
    )
    .await
    .unwrap();
    assert_eq!(body_resp["result"]["isError"], false, "{body_resp}");
    let body = &body_resp["result"]["structuredContent"];
    assert!(body["body_markdown"]
        .as_str()
        .unwrap()
        .contains("Overview text"));
    assert_eq!(body["properties"]["Status"]["value"]["name"], "In Review");
    assert!(body.get("missing_fields").is_none());
    assert_eq!(state.comment_reqs.load(Ordering::SeqCst), 0);

    // 4. Requesting `comments` explicitly DOES fetch comments.
    let cmt_resp = handle_request_value(
        &cfg,
        &auth,
        &client,
        &storage,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "get_page",
                "arguments": {
                    "page": page_id,
                    "fields": ["comments"]
                }
            }
        }),
    )
    .await
    .unwrap();
    assert_eq!(cmt_resp["result"]["isError"], false, "{cmt_resp}");
    let cmt = &cmt_resp["result"]["structuredContent"];
    assert_eq!(cmt["comments"].as_array().unwrap().len(), 1);
    assert_eq!(cmt["comments"][0]["body"], "Looks good");
    assert_eq!(state.comment_reqs.load(Ordering::SeqCst), 1);

    server.abort();
}
