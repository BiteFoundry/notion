//! Write parity across MCP and HTTP, conditional writes, `POST /mcp`, users pagination, and
//! CLI stdin and login contracts.

use std::{
    fs,
    process::{Output, Stdio},
    sync::{atomic::Ordering, Arc},
};

use notion_cli::{
    auth::AuthManager, cli, config::AppConfig, mcp, notion::NotionClient, serve, storage::Storage,
};
use reqwest::StatusCode;
use serde_json::{json, Value};
use tokio::{io::AsyncWriteExt, net::TcpListener, process::Command};

use crate::harness::{
    mcp_runtime, notion_cli_cmd, page_obj, paragraph_block, start_mock_server, ReadContractMock,
};

const PAGE: &str = "5a5a5a5a-0000-4000-8000-000000000001";
const BLK_A: &str = "5a5a5a5a-0000-4000-8000-0000000000a1";
const BLK_B: &str = "5a5a5a5a-0000-4000-8000-0000000000b1";
const BLK_UNTIMED: &str = "5a5a5a5a-0000-4000-8000-0000000000c1";
const EDITED: &str = "2026-11-20T02:00:00.000Z";
const STALE: &str = "2026-11-19T00:00:00.000Z";
const API_KEY: &str = "local-secret";

type Runtime = (AppConfig, AuthManager, NotionClient, Storage);

/// One page of three paragraphs; every block but `BLK_UNTIMED` carries `last_edited_time`.
fn write_mock() -> ReadContractMock {
    let mock = ReadContractMock::default();
    mock.pages
        .lock()
        .unwrap()
        .insert(PAGE.into(), page_obj(PAGE, "Parity", EDITED));
    let timed = |id: &str, text: &str| {
        let mut block = paragraph_block(id, text);
        block["last_edited_time"] = json!(EDITED);
        block
    };
    let blocks = vec![
        timed(BLK_A, "Alpha"),
        timed(BLK_B, "Beta"),
        paragraph_block(BLK_UNTIMED, "Untimed"),
    ];
    mock.blocks.lock().unwrap().insert(PAGE.into(), blocks);
    mock
}

fn users(count: usize) -> Vec<Value> {
    (0..count)
        .map(|i| {
            json!({
                "object": "user",
                "id": format!("user-{i:03}"),
                "type": "person",
                "name": format!("Workspace Member {i:03}")
            })
        })
        .collect()
}

/// Every write the mock received: block PATCH/DELETE, children appends and page PATCH.
fn writes(mock: &ReadContractMock) -> usize {
    mock.block_writes.lock().unwrap().len()
        + mock.block_patch_reqs.lock().unwrap().len()
        + mock.page_patch_reqs.lock().unwrap().len()
}

fn block_writes(mock: &ReadContractMock) -> Vec<(String, String, Value)> {
    mock.block_writes.lock().unwrap().clone()
}

/// The text a block PATCH writes, joined across its rich-text spans.
fn patched_text(body: &Value) -> String {
    body.as_object()
        .into_iter()
        .flat_map(|fields| fields.values())
        .flat_map(|field| field["rich_text"].as_array().into_iter().flatten())
        .filter_map(|span| span["text"]["content"].as_str())
        .collect()
}

/// The text of a tool error result; panics when the call succeeded.
fn tool_error(resp: &Value) -> String {
    assert_eq!(
        resp["result"]["isError"],
        json!(true),
        "expected a tool error: {resp}"
    );
    resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

async fn mcp_call(rt: &Runtime, name: &str, arguments: Value) -> Value {
    let (cfg, auth, client, storage) = rt;
    let req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments }
    });
    mcp::handle_request_value(cfg, auth, client, storage, req)
        .await
        .unwrap()
}

async fn start_api(
    rt: &Runtime,
    options: serve::ServeOptions,
) -> (String, tokio::task::JoinHandle<()>) {
    let (cfg, auth, client, storage) = rt;
    let state = Arc::new(serve::ApiState {
        config: cfg.clone(),
        auth: auth.clone(),
        client: client.clone(),
        storage: storage.clone(),
        api_key: Some(API_KEY.into()),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    let app = serve::build_router_with(state, options);
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (api, server)
}

async fn post_mcp(api: &str, key: Option<&str>, body: Value) -> reqwest::Response {
    let mut req = reqwest::Client::new()
        .post(format!("{api}/mcp"))
        .json(&body);
    if let Some(key) = key {
        req = req.bearer_auth(key);
    }
    req.send().await.unwrap()
}

async fn mcp_rpc(api: &str, method: &str, params: Value) -> Value {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let resp = post_mcp(api, Some(API_KEY), body).await;
    assert_eq!(resp.status(), StatusCode::OK);
    resp.json().await.unwrap()
}

fn tool_names(list: &Value) -> Vec<String> {
    list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_string())
        .collect()
}

async fn run_with_stdin(mut cmd: Command, input: &str) -> Output {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).await.unwrap();
    drop(stdin);
    child.wait_with_output().await.unwrap()
}

#[tokio::test]
async fn list_users_fetches_only_requested_pages_and_resumes_both_cursor_kinds() {
    let mock = ReadContractMock::default();
    *mock.users.lock().unwrap() = users(250);
    let (base, server) = start_mock_server(mock.clone()).await;
    let (_, _, client, _) = mcp_runtime(&base);
    let sizes = || std::mem::take(&mut *mock.user_page_sizes.lock().unwrap());

    let first = cli::op_list_users(&client, 30, None).await.unwrap();
    assert_eq!(first.items.len(), 30);
    assert_eq!(first.items[29].id, "user-029");
    assert!(first.has_more);
    assert_eq!(first.next_cursor.as_deref(), Some("cur-30"));
    assert_eq!(sizes(), [30]);

    // Notion's own cursor resumes across the 100-user page boundary.
    let second = cli::op_list_users(&client, 150, first.next_cursor.as_deref())
        .await
        .unwrap();
    assert_eq!(second.items.len(), 150);
    assert_eq!(second.items[0].id, "user-030");
    assert_eq!(second.items[149].id, "user-179");
    assert_eq!(second.next_cursor.as_deref(), Some("cur-180"));
    assert_eq!(sizes(), [100, 50]);

    // A decimal cursor from earlier releases is still an offset.
    let legacy = cli::op_list_users(&client, 10, Some("120")).await.unwrap();
    assert_eq!(legacy.items.len(), 10);
    assert_eq!(legacy.items[0].id, "user-120");
    assert_eq!(legacy.next_cursor.as_deref(), Some("cur-130"));
    assert_eq!(sizes(), [100, 30]);

    let tail = cli::op_list_users(&client, 100, Some("cur-200"))
        .await
        .unwrap();
    assert_eq!(tail.items.len(), 50);
    assert!(!tail.has_more);
    assert_eq!(tail.next_cursor, None);
    assert_eq!(sizes(), [100]);

    // The plain-text CLI still lists everyone.
    let cfg_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let out = notion_cli_cmd(&base, cfg_dir.path(), data_dir.path())
        .args(["users", "list"])
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.lines().filter(|l| l.contains("(user-")).count(), 250);
    assert_eq!(sizes(), [100, 100, 100]);

    // A cursor that does not advance ends the full listing instead of looping.
    mock.users_repeat_cursor.store(true, Ordering::SeqCst);
    let Err(err) = cli::op_list_users(&client, usize::MAX, None).await else {
        panic!("a repeated users cursor must end the listing");
    };
    assert!(
        err.to_string().contains("repeated its pagination cursor"),
        "{err:#}"
    );
    assert_eq!(sizes(), [100, 100]);
    server.abort();
}

#[tokio::test]
async fn conditional_writes_check_the_remote_time_before_the_first_write() {
    let mock = write_mock();
    let (base, server) = start_mock_server(mock.clone()).await;
    let rt = mcp_runtime(&base);

    // MCP: confirm is required, and a stale or missing remote time stops the call before any
    // read of the block tree or any write.
    let unconfirmed = mcp_call(
        &rt,
        "replace_page_markdown",
        json!({ "page": PAGE, "markdown": "Alpha" }),
    )
    .await;
    assert!(
        tool_error(&unconfirmed).contains("confirm"),
        "{unconfirmed}"
    );
    let stale = mcp_call(
        &rt,
        "replace_page_markdown",
        json!({ "page": PAGE, "markdown": "Alpha changed", "if_last_edited_time": STALE, "confirm": true }),
    )
    .await;
    assert!(tool_error(&stale).contains("was edited after"), "{stale}");
    for (block, expected) in [(BLK_B, STALE), (BLK_UNTIMED, EDITED)] {
        let resp = mcp_call(
            &rt,
            "delete_block",
            json!({ "block_id": block, "if_last_edited_time": expected, "confirm": true }),
        )
        .await;
        assert!(tool_error(&resp).contains("was edited after"), "{resp}");
    }
    assert_eq!(writes(&mock), 0);
    assert_eq!(mock.block_reqs.load(Ordering::SeqCst), 0);

    // The same instant in another RFC 3339 spelling matches.
    let replaced = mcp_call(
        &rt,
        "replace_page_markdown",
        json!({
            "page": PAGE,
            "markdown": "Alpha\n\nBeta 2\n\nUntimed",
            "if_last_edited_time": "2026-11-20T02:00:00Z",
            "confirm": true
        }),
    )
    .await;
    assert_eq!(
        replaced["result"]["structuredContent"]["ok"],
        json!(true),
        "{replaced}"
    );
    let deleted = mcp_call(
        &rt,
        "delete_block",
        json!({ "block_id": BLK_A, "if_last_edited_time": EDITED, "confirm": true }),
    )
    .await;
    assert_eq!(
        deleted["result"]["structuredContent"]["deleted"],
        json!(BLK_A),
        "{deleted}"
    );
    let applied: Vec<(String, String)> = block_writes(&mock)
        .into_iter()
        .map(|(method, id, _)| (method, id))
        .collect();
    assert_eq!(
        applied,
        [
            ("PATCH".to_string(), BLK_B.to_string()),
            ("DELETE".to_string(), BLK_A.to_string())
        ]
    );

    // HTTP: the same refusals answer 409 and write nothing.
    let (api, api_server) = start_api(&rt, serve::ServeOptions::default()).await;
    let http = reqwest::Client::new();
    let put = |body: Value| {
        http.put(format!("{api}/api/v1/pages/{PAGE}/markdown"))
            .header("x-api-key", API_KEY)
            .json(&body)
            .send()
    };
    let delete = |block: &str, expected: &str| {
        http.delete(format!("{api}/api/v1/blocks/{block}"))
            .header("x-api-key", API_KEY)
            .query(&[("if_last_edited_time", expected)])
            .send()
    };
    let before = writes(&mock);
    let conflict = put(json!({ "markdown": "Beta changed", "if_last_edited_time": STALE }))
        .await
        .unwrap();
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    for (block, expected) in [(BLK_B, STALE), (BLK_UNTIMED, EDITED)] {
        let resp = delete(block, expected).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT, "{block}");
    }
    assert_eq!(writes(&mock), before);

    let replaced = put(json!({ "markdown": "Beta 3\n\nUntimed", "if_last_edited_time": EDITED }))
        .await
        .unwrap();
    assert_eq!(replaced.status(), StatusCode::OK);
    let removed = delete(BLK_B, EDITED).await.unwrap();
    assert_eq!(removed.status(), StatusCode::OK);
    let removed: Value = removed.json().await.unwrap();
    assert_eq!(removed["deleted"], json!(BLK_B));
    api_server.abort();
    server.abort();
}

#[tokio::test]
async fn http_mcp_needs_the_api_key_starts_read_only_and_keeps_host_paths_on_the_server() {
    let mock = write_mock();
    *mock.users.lock().unwrap() = users(10);
    mock.media
        .lock()
        .unwrap()
        .insert("chart.pdf".into(), b"%PDF-1.4 chart".to_vec());
    let (base, server) = start_mock_server(mock.clone()).await;
    let (mut cfg, auth, client, storage) = mcp_runtime(&base);
    let downloads = tempfile::tempdir().unwrap();
    cfg.download_dir = downloads.path().display().to_string();
    let rt = (cfg, auth, client, storage);

    let (api, read_only) = start_api(&rt, serve::ServeOptions::default()).await;
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
    assert_eq!(
        post_mcp(&api, None, ping).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let init = post_mcp(
        &api,
        Some(API_KEY),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "e2e", "version": "1" }
            }
        }),
    )
    .await;
    assert_eq!(init.status(), StatusCode::OK);
    assert_eq!(
        init.headers()["mcp-protocol-version"].to_str().unwrap(),
        "2025-06-18"
    );
    let init: Value = init.json().await.unwrap();
    assert_eq!(init["result"]["serverInfo"]["name"], "notion-cli");
    let initialized = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    assert_eq!(
        post_mcp(&api, Some(API_KEY), initialized).await.status(),
        StatusCode::ACCEPTED
    );

    let names = tool_names(&mcp_rpc(&api, "tools/list", json!({})).await);
    assert_eq!(names.len(), 9, "{names:?}");
    for write_tool in ["replace_page_markdown", "delete_block", "download_media"] {
        assert!(!names.iter().any(|name| name == write_tool), "{write_tool}");
    }
    let listed = mcp_rpc(
        &api,
        "tools/call",
        json!({ "name": "list_users", "arguments": { "limit": 2 } }),
    )
    .await;
    let listed = &listed["result"]["structuredContent"];
    assert_eq!(listed["users"].as_array().unwrap().len(), 2);
    assert_eq!(listed["next_cursor"], "cur-2");
    let blocked = mcp_rpc(
        &api,
        "tools/call",
        json!({ "name": "delete_block", "arguments": { "block_id": BLK_A, "confirm": true } }),
    )
    .await;
    let reason = tool_error(&blocked);
    assert!(reason.contains("read-only"), "{blocked}");
    assert!(reason.contains("--mcp-allow-write"), "{blocked}");
    assert!(!reason.contains("--read-only"), "{blocked}");
    assert_eq!(writes(&mock), 0);
    read_only.abort();

    // --mcp-allow-write lists every tool; out_dir stays a local-client option.
    let writable = serve::ServeOptions {
        mcp_allow_write: true,
        ..Default::default()
    };
    let (api, writable) = start_api(&rt, writable).await;
    let names = tool_names(&mcp_rpc(&api, "tools/list", json!({})).await);
    assert_eq!(names.len(), 22, "{names:?}");
    let url = format!("{base}/media/chart.pdf");
    let elsewhere = tempfile::tempdir().unwrap();
    let refused = mcp_rpc(
        &api,
        "tools/call",
        json!({ "name": "download_media", "arguments": { "target": url, "out_dir": elsewhere.path() } }),
    )
    .await;
    assert!(
        tool_error(&refused).contains("only available to local MCP clients"),
        "{refused}"
    );
    assert_eq!(mock.media_reqs.load(Ordering::SeqCst), 0);
    assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);
    // A local stdio client still picks the directory and sees the full path.
    let local = mcp_call(
        &rt,
        "download_media",
        json!({ "target": url, "out_dir": elsewhere.path() }),
    )
    .await;
    let local_path = local["result"]["structuredContent"]["path"]
        .as_str()
        .unwrap();
    assert_eq!(
        std::path::Path::new(local_path),
        elsewhere.path().join("chart.pdf")
    );
    let saved = mcp_rpc(
        &api,
        "tools/call",
        json!({ "name": "download_media", "arguments": { "target": url } }),
    )
    .await;
    let saved = &saved["result"]["structuredContent"];
    assert_eq!(saved["path"], "chart.pdf", "{saved}");
    assert_eq!(
        fs::read(downloads.path().join("chart.pdf")).unwrap(),
        b"%PDF-1.4 chart"
    );
    writable.abort();

    // --mcp-max-output-chars bounds one tool result.
    let small = serve::ServeOptions {
        mcp_max_output_chars: 400,
        ..Default::default()
    };
    let (api, small) = start_api(&rt, small).await;
    let listed = mcp_rpc(
        &api,
        "tools/call",
        json!({ "name": "list_users", "arguments": { "limit": 10 } }),
    )
    .await;
    let text = listed["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.chars().count() <= 400, "{text}");
    assert!(
        listed["result"]["structuredContent"]["users"]
            .as_array()
            .unwrap()
            .len()
            < 10
    );
    small.abort();
    server.abort();
}

#[tokio::test]
async fn cli_dash_reads_block_text_and_page_markdown_from_stdin() {
    let mock = write_mock();
    let (base, server) = start_mock_server(mock.clone()).await;
    let cfg_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let notion = |args: &[&str]| {
        let mut cmd = notion_cli_cmd(&base, cfg_dir.path(), data_dir.path());
        cmd.args(args);
        cmd
    };

    let edited = run_with_stdin(
        notion(&["blocks", "edit", BLK_A, "--text-file", "-", "--json"]),
        "Alpha from stdin",
    )
    .await;
    assert!(
        edited.status.success(),
        "{}",
        String::from_utf8_lossy(&edited.stderr)
    );
    let replaced = run_with_stdin(
        notion(&["pages", "edit", PAGE, "--file", "-", "--json"]),
        "Alpha from stdin\n\nBeta from stdin\n\nUntimed",
    )
    .await;
    assert!(
        replaced.status.success(),
        "{}",
        String::from_utf8_lossy(&replaced.stderr)
    );

    let writes = block_writes(&mock);
    assert_eq!(writes.len(), 2, "{writes:?}");
    assert_eq!(
        (writes[0].0.as_str(), writes[0].1.as_str()),
        ("PATCH", BLK_A)
    );
    assert_eq!(patched_text(&writes[0].2), "Alpha from stdin");
    assert_eq!(
        (writes[1].0.as_str(), writes[1].1.as_str()),
        ("PATCH", BLK_B)
    );
    assert_eq!(patched_text(&writes[1].2), "Beta from stdin");
    server.abort();
}

#[tokio::test]
async fn workspace_logins_honor_no_activate_and_never_replace_a_broken_config() {
    let (base, server) = start_mock_server(ReadContractMock::default()).await;
    let cfg_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let notion = |args: &[&str]| {
        let mut cmd = notion_cli_cmd(&base, cfg_dir.path(), data_dir.path());
        cmd.env_remove("NOTION_TOKEN").args(args);
        cmd
    };
    let stdout = |out: &Output| String::from_utf8_lossy(&out.stdout).into_owned();

    // The first profile becomes active even with --no-activate.
    let out = notion(&[
        "workspaces",
        "add",
        "first",
        "--token",
        "ntn_first",
        "--no-activate",
        "--json",
    ])
    .output()
    .await
    .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let added: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(added["active_workspace"], "first");
    let out = notion(&[
        "workspaces",
        "add",
        "second",
        "--token",
        "ntn_second",
        "--no-activate",
    ])
    .output()
    .await
    .unwrap();
    assert!(
        stdout(&out)
            .contains("Active workspace stays 'first'. Switch with: notion workspaces use second"),
        "{}",
        stdout(&out)
    );
    let out = notion(&["workspaces", "add", "third", "--token", "ntn_third"])
        .output()
        .await
        .unwrap();
    assert!(
        stdout(&out).contains("Active workspace is now 'third'."),
        "{}",
        stdout(&out)
    );

    // A config.toml that does not parse is reported and left alone; the login stores nothing.
    let config_path = cfg_dir.path().join("config.toml");
    let credentials = cfg_dir.path().join("credentials.json");
    let saved_credentials = fs::read(&credentials).unwrap();
    fs::write(&config_path, "active_workspace = [broken").unwrap();
    let out = notion(&["workspaces", "add", "fourth", "--token", "ntn_fourth"])
        .output()
        .await
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Warning:") && stderr.contains("Login not saved"),
        "{stderr}"
    );
    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        "active_workspace = [broken"
    );
    assert_eq!(fs::read(&credentials).unwrap(), saved_credentials);

    let out = notion(&["doctor", "--json"]).output().await.unwrap();
    let doctor: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doctor["config_ok"], json!(false));
    assert!(doctor["config_error"]
        .as_str()
        .is_some_and(|err| !err.is_empty()));
    server.abort();
}
