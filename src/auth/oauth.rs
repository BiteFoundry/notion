//! OAuth URL/code exchange, Notion user validation, QR rendering, and per-workspace
//! keyring / `0600` credential file persistence powered by `bitefoundry-auth`.

use std::{collections::HashMap, fs, path::Path};

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64_STANDARD, Engine as _};
use bitefoundry_auth::{
    write_atomic_0600, KeyringStoreConfig, KeyringTokenStore, TokenBackend, TokenStore,
};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::{
    config::{credential_fallback_path, KEYRING_SERVICE_NAME, NOTION_API_VERSION},
    models::NotionUser,
};

use super::StoredCredential;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CredentialFileStore {
    #[serde(default)]
    workspaces: HashMap<String, StoredCredential>,
}

/// Renders a compact, scannable Unicode half-block (`▀`, `▄`, `█`, ` `) QR code for terminal display.
pub fn render_terminal_qr(data: &str) -> Option<String> {
    let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
    let width = code.width();
    let quiet = 1usize;
    let total = width + quiet * 2;

    let is_dark = |x: usize, y: usize| -> bool {
        if x < quiet || y < quiet || x >= width + quiet || y >= width + quiet {
            false
        } else {
            matches!(code[(x - quiet, y - quiet)], qrcode::Color::Dark)
        }
    };

    let mut out = String::new();
    let mut y = 0;
    while y < total {
        out.push_str("  ");
        for x in 0..total {
            let top = is_dark(x, y);
            let bottom = if y + 1 < total {
                is_dark(x, y + 1)
            } else {
                false
            };
            // Light background (inverted for dark terminals: dark modules = space, light = block)
            let ch = match (top, bottom) {
                (false, false) => '█',
                (false, true) => '▀',
                (true, false) => '▄',
                (true, true) => ' ',
            };
            out.push(ch);
        }
        out.push('\n');
        y += 2;
    }
    Some(out)
}

pub fn build_oauth_authorize_url(
    api_base_url: &str,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
) -> Result<String> {
    let base = api_base_url.trim_end_matches('/');
    let mut url = Url::parse(&format!("{base}/oauth/authorize"))
        .context("Failed to construct Notion OAuth authorize URL")?;
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("response_type", "code")
        .append_pair("owner", "user")
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("state", state);
    Ok(url.to_string())
}

pub async fn validate_token_via_users_me(
    http: &reqwest::Client,
    api_base_url: &str,
    token: &str,
) -> Result<NotionUser> {
    let url = format!("{}/users/me", api_base_url.trim_end_matches('/'));
    let resp = http
        .get(&url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .header("Notion-Version", NOTION_API_VERSION)
        .send()
        .await
        .map_err(|err| {
            crate::http::transport_error(err, format!("Failed to reach Notion API at {url}"))
        })?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or_else(|_| serde_json::json!({}));
    if !status.is_success() {
        let msg = body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Authentication rejected");
        bail!("Notion token validation failed (HTTP {status}): {msg}");
    }
    Ok(parse_notion_user(&body))
}

pub async fn exchange_oauth_code(
    http: &reqwest::Client,
    api_base_url: &str,
    client_id: &str,
    client_secret: &str,
    code: &str,
    redirect_uri: &str,
    workspace_alias: Option<&str>,
) -> Result<StoredCredential> {
    let url = format!("{}/oauth/token", api_base_url.trim_end_matches('/'));
    let basic = B64_STANDARD.encode(format!("{client_id}:{client_secret}"));
    let payload = serde_json::json!({
        "grant_type": "authorization_code",
        "code": code,
        "redirect_uri": redirect_uri,
    });
    let resp = http
        .post(&url)
        .header(AUTHORIZATION, format!("Basic {basic}"))
        .header("Notion-Version", NOTION_API_VERSION)
        .header(CONTENT_TYPE, "application/json")
        .json(&payload)
        .send()
        .await
        .map_err(|err| {
            crate::http::transport_error(
                err,
                format!("Failed to exchange Notion OAuth token at {url}"),
            )
        })?;
    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .context("Failed to parse Notion OAuth token response JSON")?;
    if !status.is_success() {
        let msg = body
            .get("error_description")
            .or_else(|| body.get("message"))
            .or_else(|| body.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("OAuth token exchange failed");
        bail!("Notion OAuth exchange failed (HTTP {status}): {msg}");
    }

    let access_token = body
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow!("Notion OAuth response missing `access_token`"))?
        .to_string();
    let workspace_id = body
        .get("workspace_id")
        .and_then(Value::as_str)
        .unwrap_or("default")
        .to_string();
    let workspace_name = body
        .get("workspace_name")
        .and_then(Value::as_str)
        .unwrap_or("Notion Workspace")
        .to_string();
    let workspace_icon = body
        .get("workspace_icon")
        .and_then(Value::as_str)
        .map(str::to_string);
    let bot_id = body
        .get("bot_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let bot_name = body
        .get("owner")
        .and_then(|o| o.get("user"))
        .and_then(|u| u.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let alias = workspace_alias
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(sanitize_profile_slug)
        .unwrap_or_else(|| {
            let slug = sanitize_profile_slug(&workspace_name);
            if slug.is_empty() {
                "default".to_string()
            } else {
                slug
            }
        });

    Ok(StoredCredential {
        workspace_profile: alias,
        access_token,
        workspace_id,
        workspace_name,
        workspace_icon,
        bot_id,
        bot_name,
        auth_mode: "oauth".to_string(),
    })
}

pub fn parse_notion_user(val: &Value) -> NotionUser {
    let id = val
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let name = val
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Notion User")
        .to_string();
    let user_type = val
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("bot")
        .to_string();
    let avatar_url = val
        .get("avatar_url")
        .and_then(Value::as_str)
        .map(str::to_string);
    let email = val
        .get("person")
        .and_then(|p| p.get("email"))
        .and_then(Value::as_str)
        .or_else(|| {
            val.get("bot")
                .and_then(|b| b.get("owner"))
                .and_then(|o| o.get("user"))
                .and_then(|u| u.get("person"))
                .and_then(|p| p.get("email"))
                .and_then(Value::as_str)
        })
        .map(str::to_string);
    let workspace_name = val
        .get("bot")
        .and_then(|b| b.get("workspace_name"))
        .and_then(Value::as_str)
        .map(str::to_string);
    NotionUser {
        id,
        name,
        user_type,
        avatar_url,
        email,
        workspace_name,
    }
}

pub fn sanitize_profile_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

fn keyring_account(workspace_profile: &str) -> String {
    format!(
        "workspace:{}",
        workspace_profile.trim().to_ascii_lowercase()
    )
}

fn keyring_store_for_workspace(workspace_profile: &str) -> KeyringTokenStore<StoredCredential> {
    let slug = sanitize_profile_slug(workspace_profile);
    let scratch = credential_fallback_path().with_file_name(format!(
        ".credentials.{}.{}.tmp",
        if slug.is_empty() { "default" } else { &slug },
        std::process::id()
    ));
    KeyringTokenStore::new(
        KeyringStoreConfig::new(KEYRING_SERVICE_NAME, scratch)
            .with_account(keyring_account(workspace_profile))
            .with_disable_keyring_env("NOTION_DISABLE_KEYRING"),
    )
}

pub fn save_credential(cred: &StoredCredential) -> Result<()> {
    let store = keyring_store_for_workspace(&cred.workspace_profile);
    if store.should_use_keyring() {
        if let Ok(TokenBackend::Keyring) = store.save_with_backend(cred) {
            let _ =
                remove_credential_from_file(&credential_fallback_path(), &cred.workspace_profile);
            return Ok(());
        }
        let _ = fs::remove_file(&store.config().fallback_path);
    }
    save_credential_to_file(&credential_fallback_path(), cred)
}

pub fn load_credential(workspace_profile: &str) -> Result<Option<StoredCredential>> {
    let store = keyring_store_for_workspace(workspace_profile);
    if let Some(cred) = store.load_keyring() {
        return Ok(Some(cred));
    }
    load_credential_from_file(&credential_fallback_path(), workspace_profile)
}

pub fn delete_credential(workspace_profile: &str) -> Result<()> {
    let store = keyring_store_for_workspace(workspace_profile);
    let _ = store.clear();
    remove_credential_from_file(&credential_fallback_path(), workspace_profile)
}

fn save_credential_to_file(path: &Path, cred: &StoredCredential) -> Result<()> {
    let mut store = read_cred_file_store(path);
    store
        .workspaces
        .insert(cred.workspace_profile.to_ascii_lowercase(), cred.clone());
    let bytes = serde_json::to_vec_pretty(&store)?;
    write_atomic_0600(path, &bytes)
}

fn load_credential_from_file(
    path: &Path,
    workspace_profile: &str,
) -> Result<Option<StoredCredential>> {
    let store = read_cred_file_store(path);
    let key = workspace_profile.trim().to_ascii_lowercase();
    Ok(store.workspaces.get(&key).cloned())
}

fn remove_credential_from_file(path: &Path, workspace_profile: &str) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let mut store = read_cred_file_store(path);
    let key = workspace_profile.trim().to_ascii_lowercase();
    if store.workspaces.remove(&key).is_some() {
        let bytes = serde_json::to_vec_pretty(&store)?;
        write_atomic_0600(path, &bytes)?;
    }
    Ok(())
}

fn read_cred_file_store(path: &Path) -> CredentialFileStore {
    let Ok(raw) = fs::read_to_string(path) else {
        return CredentialFileStore::default();
    };
    serde_json::from_str::<CredentialFileStore>(&raw).unwrap_or_default()
}
