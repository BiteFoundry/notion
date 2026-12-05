//! Authentication & Multi-Workspace credential registry for `@bitefoundry/notion`.
//!
//! Supports two auth modes cleanly:
//! 1. Internal Integration Token (`notion login --token ntn_...` / `NOTION_TOKEN`), validated via `GET /v1/users/me`.
//! 2. Public OAuth 2.0 (`notion login --oauth --client-id <id> --client-secret <secret>`),
//!    using localhost loopback callback + HTTP Basic-Auth exchange at `POST /v1/oauth/token`.
//!
//! Tokens are stored per workspace profile in the OS keyring (`bitefoundry-auth`, service `"notion-cli"`)
//! with automatic `0600` fallback file (`credentials.json`) for headless environments.

mod oauth;
#[cfg(test)]
mod tests;

use std::{sync::Arc, time::Duration};

use anyhow::{bail, Context, Result};
use bitefoundry_auth::{await_loopback_callback, generate_oauth_state, open_browser_if_allowed};
use serde::{Deserialize, Serialize};
use tokio::{net::TcpListener, sync::RwLock};

use crate::{
    config::{AppConfig, WorkspaceProfile},
    models::NotionUser,
};

pub use oauth::{
    build_oauth_authorize_url, delete_credential, exchange_oauth_code, load_credential,
    parse_notion_user, render_terminal_qr, sanitize_profile_slug, save_credential,
    validate_token_via_users_me,
};

const OAUTH_CALLBACK_TIMEOUT_SECS: u64 = 300;
pub const NOTION_INTEGRATIONS_URL: &str = "https://www.notion.so/profile/integrations";

/// Stored credential record for a single named Notion workspace profile.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredCredential {
    pub workspace_profile: String,
    pub access_token: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub workspace_icon: Option<String>,
    pub bot_id: Option<String>,
    pub bot_name: Option<String>,
    pub auth_mode: String,
}

impl std::fmt::Debug for StoredCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredCredential")
            .field("workspace_profile", &self.workspace_profile)
            .field("access_token", &"[REDACTED]")
            .field("workspace_id", &self.workspace_id)
            .field("workspace_name", &self.workspace_name)
            .field("bot_id", &self.bot_id)
            .field("auth_mode", &self.auth_mode)
            .finish()
    }
}

#[derive(Debug, Clone, Default)]
pub struct OAuthLoginOptions {
    pub client_id: String,
    pub client_secret: String,
    pub workspace_alias: Option<String>,
    pub port: Option<u16>,
    pub redirect_uri: Option<String>,
    pub no_browser: bool,
    pub no_qr: bool,
    /// Make the new profile the active workspace (`false` for `--no-activate`).
    pub activate: bool,
}

#[derive(Clone)]
pub struct AuthManager {
    config: Arc<RwLock<AppConfig>>,
    /// The `--workspace` given at launch. Shared by clones and cleared by a workspace switch.
    active_workspace_override: Arc<std::sync::RwLock<Option<String>>>,
    http: reqwest::Client,
    cached_cred: Arc<RwLock<Option<StoredCredential>>>,
    ephemeral: bool,
}

impl AuthManager {
    pub fn new(config: AppConfig, workspace_override: Option<String>) -> Result<Self> {
        let http = build_auth_http_client()?;
        let active_name = config.effective_workspace_name(workspace_override.as_deref());
        let loaded = load_credential(&active_name)?;
        Ok(Self {
            config: Arc::new(RwLock::new(config)),
            active_workspace_override: Arc::new(std::sync::RwLock::new(workspace_override)),
            http,
            cached_cred: Arc::new(RwLock::new(loaded)),
            ephemeral: false,
        })
    }

    pub fn from_token(config: AppConfig, token: impl Into<String>) -> Self {
        // The builder fails only when NOTION_EXTRA_CA_PEM cannot be loaded; NotionClient::new
        // reports that error, so this constructor stays infallible with a plain client.
        let http = build_auth_http_client().unwrap_or_else(|_| reqwest::Client::new());
        let ws = config.effective_workspace_name(None);
        let cred = StoredCredential {
            workspace_profile: ws.clone(),
            access_token: token.into(),
            workspace_id: ws.clone(),
            workspace_name: ws,
            workspace_icon: None,
            bot_id: None,
            bot_name: None,
            auth_mode: "integration".to_string(),
        };
        Self {
            config: Arc::new(RwLock::new(config)),
            active_workspace_override: Arc::default(),
            http,
            cached_cred: Arc::new(RwLock::new(Some(cred))),
            ephemeral: true,
        }
    }

    #[cfg(test)]
    pub fn unauthenticated(config: AppConfig) -> Self {
        let http = build_auth_http_client().unwrap_or_else(|_| reqwest::Client::new());
        Self {
            config: Arc::new(RwLock::new(config)),
            active_workspace_override: Arc::default(),
            http,
            cached_cred: Arc::new(RwLock::new(None)),
            ephemeral: true,
        }
    }

    fn workspace_override(&self) -> Option<String> {
        self.active_workspace_override
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// The `NOTION_TOKEN` that takes precedence over the saved login, if one is set.
    fn env_token(&self) -> Option<String> {
        if self.ephemeral {
            return None;
        }
        std::env::var("NOTION_TOKEN")
            .ok()
            .map(|token| token.trim().to_string())
            .filter(|token| !token.is_empty())
    }

    pub async fn active_workspace_name(&self) -> String {
        let cfg = self.config.read().await;
        cfg.effective_workspace_name(self.workspace_override().as_deref())
    }

    /// The ID the local cache is partitioned by.
    ///
    /// A `NOTION_TOKEN` that differs from the saved login's token may belong to another
    /// workspace, so it gets a partition of its own, named by a hash of the token. Without a
    /// saved login, or with the same token, the ID is the saved or profile one.
    pub async fn active_workspace_id(&self) -> String {
        let env_token = self.env_token();
        if let Some(cred) = self.cached_cred.read().await.as_ref() {
            if let Some(token) = env_token
                .as_deref()
                .filter(|token| *token != cred.access_token)
            {
                return env_token_partition(token);
            }
            if !cred.workspace_id.trim().is_empty() {
                return cred.workspace_id.clone();
            }
        }
        let cfg = self.config.read().await;
        let name = cfg.effective_workspace_name(self.workspace_override().as_deref());
        cfg.find_workspace(&name)
            .map(|p| p.effective_workspace_id().to_string())
            .unwrap_or(name)
    }

    pub async fn current_credential(&self) -> Option<StoredCredential> {
        if let Some(token) = self.env_token() {
            let ws = self.active_workspace_name().await;
            return Some(StoredCredential {
                workspace_profile: ws.clone(),
                access_token: token,
                // The same ID the cache uses, so token and partition always agree.
                workspace_id: self.active_workspace_id().await,
                workspace_name: ws,
                workspace_icon: None,
                bot_id: None,
                bot_name: None,
                auth_mode: "env".to_string(),
            });
        }
        if let Some(cred) = self.cached_cred.read().await.clone() {
            return Some(cred);
        }
        if !self.ephemeral {
            let ws = self.active_workspace_name().await;
            if let Ok(Some(cred)) = load_credential(&ws) {
                *self.cached_cred.write().await = Some(cred.clone());
                return Some(cred);
            }
        }
        None
    }

    /// Returns the active Bearer token for Notion REST API calls.
    pub async fn access_token(&self) -> Result<String> {
        if let Some(cred) = self.current_credential().await {
            if !cred.access_token.trim().is_empty() {
                return Ok(cred.access_token);
            }
        }
        Err(crate::models::coded(
            "not_authenticated",
            "Not logged in to Notion. Run `notion login` (with an internal integration token or `--oauth`) or set `NOTION_TOKEN`.",
        ))
    }

    /// Switches active workspace in memory (used by TUI Workspace Switcher `Ctrl+S`).
    pub async fn switch_workspace(&self, workspace_name: &str) -> Result<Option<StoredCredential>> {
        let trimmed = workspace_name.trim().to_string();
        if trimmed.is_empty() {
            bail!("Workspace name cannot be empty");
        }
        {
            let mut cfg = self.config.write().await;
            cfg.set_active_workspace(trimmed.clone());
            if !self.ephemeral {
                let _ = cfg.save();
            }
        }
        // The launch override would keep naming the workspace that was just left.
        *self
            .active_workspace_override
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        let loaded = if self.ephemeral {
            self.cached_cred.read().await.clone()
        } else {
            load_credential(&trimmed)?
        };
        *self.cached_cred.write().await = loaded.clone();
        Ok(loaded)
    }

    /// Validates an Internal Integration Token via `GET /v1/users/me` and stores it in keyring + config.
    pub async fn login_with_token(
        &self,
        token: &str,
        workspace_alias: Option<&str>,
        activate: bool,
    ) -> Result<(StoredCredential, NotionUser)> {
        let clean_token = token.trim();
        if clean_token.is_empty() {
            bail!("Integration token cannot be empty");
        }

        let base_url = self.config.read().await.effective_api_base_url();
        let me = validate_token_via_users_me(&self.http, &base_url, clean_token).await?;

        let workspace_name = me
            .workspace_name
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                workspace_alias
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Notion Workspace")
                    .to_string()
            });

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

        let workspace_id = if !me.id.trim().is_empty() {
            format!(
                "ws-{}",
                &me.id.replace('-', "")[..me.id.replace('-', "").len().min(12)]
            )
        } else {
            alias.clone()
        };

        let cred = StoredCredential {
            workspace_profile: alias.clone(),
            access_token: clean_token.to_string(),
            workspace_id: workspace_id.clone(),
            workspace_name: workspace_name.clone(),
            workspace_icon: None,
            bot_id: Some(me.id.clone()),
            bot_name: Some(me.name.clone()),
            auth_mode: "integration".to_string(),
        };

        self.persist_workspace_login(&cred, activate).await?;
        Ok((cred, me))
    }

    /// Performs Notion Public OAuth 2.0 authorization via localhost loopback callback + HTTP Basic-Auth token exchange.
    pub async fn login_with_oauth(&self, opts: OAuthLoginOptions) -> Result<StoredCredential> {
        let client_id = opts.client_id.trim().to_string();
        let client_secret = opts.client_secret.trim().to_string();
        if client_id.is_empty() || client_secret.is_empty() {
            bail!("OAuth login requires both `--client-id` and `--client-secret`");
        }

        let port = opts.port.unwrap_or(0);
        let listener = TcpListener::bind(("127.0.0.1", port))
            .await
            .context("Failed to bind localhost OAuth callback listener")?;
        let bound_port = listener.local_addr()?.port();
        let redirect_uri = opts
            .redirect_uri
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("http://127.0.0.1:{bound_port}/callback"));

        let state = generate_oauth_state();
        let base_url = self.config.read().await.effective_api_base_url();
        let auth_url = build_oauth_authorize_url(&base_url, &client_id, &redirect_uri, &state)?;

        let opened =
            !opts.no_browser && open_browser_if_allowed(&auth_url, Some("NOTION_NO_BROWSER"));
        if opened {
            eprintln!("Opened Notion authorization page in your browser.");
        }
        eprintln!("Open this URL to authorize Notion:\n  {auth_url}");
        if !opts.no_qr {
            if let Some(qr) = render_terminal_qr(&auth_url) {
                eprintln!("\nOr scan this QR code:\n{qr}");
            }
        }
        eprintln!("Waiting for OAuth callback on {redirect_uri}...");

        let callback = await_loopback_callback(
            listener,
            &state,
            Duration::from_secs(OAUTH_CALLBACK_TIMEOUT_SECS),
            "Notion",
        )
        .await?;
        let cred = exchange_oauth_code(
            &self.http,
            &base_url,
            &client_id,
            &client_secret,
            &callback.code,
            &redirect_uri,
            opts.workspace_alias.as_deref(),
        )
        .await?;

        self.persist_workspace_login(&cred, opts.activate).await?;
        Ok(cred)
    }

    async fn persist_workspace_login(
        &self,
        cred: &StoredCredential,
        make_active: bool,
    ) -> Result<()> {
        if !self.ephemeral {
            // A config that cannot be saved must stop the login before the credential is stored.
            if let Some(err) = AppConfig::file_error(&crate::config::config_file_path()) {
                return Err(err.context("Login not saved"));
            }
            save_credential(cred)?;
            let mut cfg = self.config.write().await;
            // The first profile is active even with `--no-activate`: there is none to keep.
            let make_active = make_active || cfg.workspaces.is_empty();
            cfg.upsert_workspace(
                WorkspaceProfile {
                    name: cred.workspace_profile.clone(),
                    workspace_id: cred.workspace_id.clone(),
                    workspace_name: cred.workspace_name.clone(),
                    workspace_icon: cred.workspace_icon.clone(),
                    bot_id: cred.bot_id.clone(),
                    bot_name: cred.bot_name.clone(),
                    auth_mode: cred.auth_mode.clone(),
                    api_base_url: None,
                },
                make_active,
            );
            cfg.save()?;
        }
        *self.cached_cred.write().await = Some(cred.clone());
        Ok(())
    }

    /// The active profile the config names, ignoring this run's `--workspace` override.
    pub async fn config_active_workspace(&self) -> String {
        self.config.read().await.effective_workspace_name(None)
    }

    /// Removes stored credentials for the active (or specified) workspace profile.
    pub async fn logout(&self, workspace_name: Option<&str>) -> Result<String> {
        let target = match workspace_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(name) => name.to_string(),
            None => self.active_workspace_name().await,
        };
        if !self.ephemeral {
            delete_credential(&target)?;
            let mut cfg = self.config.write().await;
            cfg.remove_workspace(&target);
            cfg.save()?;
        }
        *self.cached_cred.write().await = None;
        Ok(target)
    }
}

/// Returns `true` when `err` (or any source in its chain) is an unauthenticated `CodedError`.
pub fn is_unauthenticated_error(err: &anyhow::Error) -> bool {
    err.chain()
        .find_map(|cause| cause.downcast_ref::<crate::models::CodedError>())
        .is_some_and(|ce| ce.code == "not_authenticated")
}

/// Cache partition for an environment token: `env-` and the first 48 bits of its SHA-256.
/// The token itself never reaches a path or a log.
fn env_token_partition(token: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = hex::encode(Sha256::digest(token.as_bytes()));
    format!("env-{}", &digest[..12])
}

fn build_auth_http_client() -> Result<reqwest::Client> {
    crate::http::client_builder()?
        .timeout(Duration::from_secs(30))
        .user_agent(format!("notion-cli/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .context("Failed to initialize auth HTTP client")
}
