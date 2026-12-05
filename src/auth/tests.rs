use axum::{
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD as B64_STANDARD, Engine as _};
use reqwest::header::AUTHORIZATION;
use serde_json::Value;

use super::*;
use crate::config::{EnvVarGuard, NOTION_API_VERSION, TEST_ENV_LOCK};

fn saved_login(token: &str, workspace_id: &str) -> StoredCredential {
    StoredCredential {
        workspace_profile: "work".into(),
        access_token: token.into(),
        workspace_id: workspace_id.into(),
        workspace_name: "Work".into(),
        workspace_icon: None,
        bot_id: None,
        bot_name: None,
        auth_mode: "integration".into(),
    }
}

#[tokio::test]
async fn env_token_gets_its_own_cache_partition_only_when_it_differs_from_the_saved_login() {
    let _lock = TEST_ENV_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let cfg_dir = dir.path().to_string_lossy().to_string();
    let _guard = EnvVarGuard::set(&[
        ("NOTION_CONFIG_DIR", Some(&cfg_dir)),
        ("NOTION_DISABLE_KEYRING", Some("1")),
        ("NOTION_TOKEN", Some("ntn_env_token_x")),
    ]);
    let cfg = AppConfig {
        active_workspace: "work".into(),
        ..Default::default()
    };
    let auth = AuthManager::new(cfg, None).unwrap();

    // No saved login: the profile name, as before.
    assert_eq!(auth.active_workspace_id().await, "work");
    let cred = auth.current_credential().await.unwrap();
    assert_eq!(cred.access_token, "ntn_env_token_x");
    assert_eq!(cred.workspace_id, "work");
    assert_eq!(cred.auth_mode, "env");

    // A saved login with the same token: its workspace ID, as before.
    *auth.cached_cred.write().await = Some(saved_login("ntn_env_token_x", "ws-saved-1"));
    assert_eq!(auth.active_workspace_id().await, "ws-saved-1");
    assert_eq!(
        auth.current_credential().await.unwrap().workspace_id,
        "ws-saved-1"
    );

    // A saved login with another token: the env token gets a partition of its own.
    *auth.cached_cred.write().await = Some(saved_login("ntn_saved_token_y", "ws-saved-1"));
    let partition_x = auth.active_workspace_id().await;
    assert!(partition_x.starts_with("env-"), "{partition_x}");
    assert_eq!(partition_x.len(), "env-".len() + 12);
    assert!(partition_x[4..].chars().all(|c| c.is_ascii_hexdigit()));
    assert!(
        !partition_x.contains("token"),
        "the token must not appear in the ID"
    );
    assert_eq!(
        auth.active_workspace_id().await,
        partition_x,
        "stable across calls"
    );
    let cred = auth.current_credential().await.unwrap();
    assert_eq!(cred.access_token, "ntn_env_token_x");
    assert_eq!(cred.workspace_id, partition_x, "token and partition agree");

    // Another env token: another partition.
    std::env::set_var("NOTION_TOKEN", "ntn_env_token_z");
    let partition_z = auth.active_workspace_id().await;
    assert!(partition_z.starts_with("env-"));
    assert_ne!(partition_z, partition_x);

    // No env token: the saved login's workspace.
    std::env::remove_var("NOTION_TOKEN");
    assert_eq!(auth.active_workspace_id().await, "ws-saved-1");
    assert_eq!(auth.access_token().await.unwrap(), "ntn_saved_token_y");
}

#[tokio::test]
async fn switching_workspace_clears_the_launch_override_on_every_clone() {
    let _lock = TEST_ENV_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let cfg_dir = dir.path().to_string_lossy().to_string();
    let _guard = EnvVarGuard::set(&[
        ("NOTION_CONFIG_DIR", Some(&cfg_dir)),
        ("NOTION_DISABLE_KEYRING", Some("1")),
        ("NOTION_TOKEN", None),
        ("NOTION_WORKSPACE", None),
    ]);
    let cfg = AppConfig {
        active_workspace: "home".into(),
        ..Default::default()
    };
    let auth = AuthManager::new(cfg, Some("a".into())).unwrap();
    let clone = auth.clone();
    assert_eq!(auth.active_workspace_name().await, "a");
    assert_eq!(clone.active_workspace_id().await, "a");

    auth.switch_workspace("b").await.unwrap();
    assert_eq!(auth.active_workspace_name().await, "b");
    assert_eq!(clone.active_workspace_name().await, "b");
    assert_eq!(clone.active_workspace_id().await, "b");
    let saved = AppConfig::load_from(&crate::config::config_file_path()).unwrap();
    assert_eq!(saved.active_workspace, "b");
}

#[tokio::test]
async fn test_integration_token_and_oauth_exchange_against_mock_server() {
    let _lock = TEST_ENV_LOCK.lock().await;
    let tmp = tempfile::tempdir().unwrap();
    let cfg_dir = tmp.path().to_string_lossy().to_string();
    let _guard = EnvVarGuard::set(&[
        ("NOTION_CONFIG_DIR", Some(&cfg_dir)),
        ("NOTION_DISABLE_KEYRING", Some("1")),
        ("NOTION_TOKEN", None),
    ]);

    let app = Router::new()
        .route(
            "/v1/users/me",
            get(|headers: HeaderMap| async move {
                let auth = headers
                    .get(AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                let ver = headers
                    .get("Notion-Version")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if auth != "Bearer ntn_test_secret" || ver != NOTION_API_VERSION {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(serde_json::json!({ "message": "Invalid token" })),
                    )
                        .into_response();
                }
                Json(serde_json::json!({
                    "object": "user",
                    "id": "bot-12345678-aaaa",
                    "name": "Engineering Bot",
                    "type": "bot",
                    "bot": { "workspace_name": "Acme Engineering" }
                }))
                .into_response()
            }),
        )
        .route(
            "/v1/oauth/token",
            post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                let auth = headers
                    .get(AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                let expected = format!("Basic {}", B64_STANDARD.encode("cid-1:csec-2"));
                if auth != expected {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(serde_json::json!({"error":"invalid_client"})),
                    )
                        .into_response();
                }
                assert_eq!(body["code"], "oauth-code-99");
                Json(serde_json::json!({
                    "access_token": "ntn_oauth_access_token",
                    "workspace_id": "ws-oauth-77",
                    "workspace_name": "Design Studio",
                    "workspace_icon": "🎨",
                    "bot_id": "bot-oauth-1",
                    "owner": { "user": { "name": "Alice" } }
                }))
                .into_response()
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
    let auth = AuthManager::new(cfg.clone(), None).unwrap();

    let (cred, user) = auth
        .login_with_token("ntn_test_secret", Some("eng"), true)
        .await
        .unwrap();
    assert_eq!(cred.workspace_profile, "eng");
    assert_eq!(cred.workspace_name, "Acme Engineering");
    assert_eq!(user.name, "Engineering Bot");
    assert_eq!(auth.access_token().await.unwrap(), "ntn_test_secret");

    let oauth_cred = exchange_oauth_code(
        &reqwest::Client::new(),
        &format!("http://{addr}/v1"),
        "cid-1",
        "csec-2",
        "oauth-code-99",
        "http://127.0.0.1:9999/callback",
        Some("design"),
    )
    .await
    .unwrap();
    assert_eq!(oauth_cred.workspace_profile, "design");
    assert_eq!(oauth_cred.workspace_id, "ws-oauth-77");
    assert_eq!(oauth_cred.workspace_icon.as_deref(), Some("🎨"));
    assert_eq!(oauth_cred.auth_mode, "oauth");

    server.abort();
}

#[tokio::test]
async fn unauthenticated_access_token_returns_not_authenticated_error_code() {
    let auth = AuthManager::unauthenticated(AppConfig::default());
    let err = auth.access_token().await.unwrap_err();
    assert!(is_unauthenticated_error(&err));
    let coded = err
        .downcast_ref::<crate::models::CodedError>()
        .expect("expected CodedError");
    assert_eq!(coded.code, "not_authenticated");
}
