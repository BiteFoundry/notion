//! Top-level CLI command handlers dispatched from [`super::run_cli`].

use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
};

use anyhow::{bail, Result};
use serde_json::json;

use crate::{
    auth::{AuthManager, OAuthLoginOptions},
    config::AppConfig,
    notion::media,
    safe_text::sanitize_terminal_inline,
    sync, updater,
};

use super::{
    format::print_json,
    open_client, open_runtime,
    workspace::{announce_active_workspace, op_search, op_whoami},
};

pub(super) struct LoginArgs {
    pub token: Option<String>,
    pub oauth: bool,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub port: Option<u16>,
    pub redirect_uri: Option<String>,
    pub no_browser: bool,
    pub no_qr: bool,
    pub no_activate: bool,
    pub as_json: bool,
}

pub(super) async fn handle_login_cmd(
    config: AppConfig,
    workspace_override: Option<String>,
    args: LoginArgs,
) -> Result<()> {
    let auth = AuthManager::new(config.clone(), workspace_override.clone())?;
    let previous = config.effective_workspace_name(None);
    if args.oauth {
        let cid = args
            .client_id
            .or_else(|| std::env::var("NOTION_OAUTH_CLIENT_ID").ok())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| config.oauth_client_id.clone());
        let csec = args
            .client_secret
            .or_else(|| std::env::var("NOTION_OAUTH_CLIENT_SECRET").ok())
            .unwrap_or_default();
        let cred = auth
            .login_with_oauth(OAuthLoginOptions {
                client_id: cid,
                client_secret: csec,
                workspace_alias: workspace_override,
                port: args.port,
                redirect_uri: args.redirect_uri,
                no_browser: args.no_browser,
                no_qr: args.no_qr,
                activate: !args.no_activate,
            })
            .await?;
        let active = auth.config_active_workspace().await;
        if args.as_json {
            print_json(&json!({
                "ok": true,
                "auth_mode": cred.auth_mode,
                "workspace_profile": cred.workspace_profile,
                "workspace_id": cred.workspace_id,
                "workspace_name": cred.workspace_name,
                "workspace_icon": cred.workspace_icon,
                "bot_id": cred.bot_id,
                "active_workspace": active,
            }))?;
        } else {
            println!(
                "Connected via OAuth to workspace '{}' (profile: {})",
                sanitize_terminal_inline(&cred.workspace_name),
                sanitize_terminal_inline(&cred.workspace_profile)
            );
            announce_active_workspace(&previous, &active, &cred.workspace_profile);
        }
    } else {
        let raw_tok = if let Some(t) = args.token {
            t
        } else if let Ok(env_t) = std::env::var("NOTION_TOKEN") {
            if !env_t.trim().is_empty() {
                env_t
            } else {
                prompt_token_interactive(args.no_browser, args.no_qr)?
            }
        } else {
            prompt_token_interactive(args.no_browser, args.no_qr)?
        };
        let (cred, me) = auth
            .login_with_token(&raw_tok, workspace_override.as_deref(), !args.no_activate)
            .await?;
        let active = auth.config_active_workspace().await;
        if args.as_json {
            print_json(&json!({
                "ok": true,
                "auth_mode": cred.auth_mode,
                "workspace_profile": cred.workspace_profile,
                "workspace_id": cred.workspace_id,
                "workspace_name": cred.workspace_name,
                "bot": me,
                "active_workspace": active,
            }))?;
        } else {
            println!(
                "Authenticated as '{}' in workspace '{}' (profile: {})",
                sanitize_terminal_inline(&me.name),
                sanitize_terminal_inline(&cred.workspace_name),
                sanitize_terminal_inline(&cred.workspace_profile)
            );
            announce_active_workspace(&previous, &active, &cred.workspace_profile);
        }
    }
    Ok(())
}

pub(super) async fn handle_logout_cmd(
    config: AppConfig,
    workspace_override: Option<String>,
    as_json: bool,
) -> Result<()> {
    let auth = AuthManager::new(config, workspace_override.clone())?;
    let removed = auth.logout(workspace_override.as_deref()).await?;
    if as_json {
        print_json(&json!({ "ok": true, "removed_workspace": removed }))?;
    } else {
        println!("Logged out workspace profile '{removed}'.");
    }
    Ok(())
}

pub(super) async fn handle_whoami_cmd(
    config: &AppConfig,
    workspace_override: Option<String>,
    as_json: bool,
) -> Result<()> {
    let (auth, client) = open_client(config, workspace_override)?;
    let val = op_whoami(config, &auth, &client).await?;
    if as_json {
        print_json(&val)?;
    } else {
        println!(
            "Workspace: {} ({})\nUser/Bot:  {} ({})\nAuth Mode: {}",
            sanitize_terminal_inline(val["workspace_name"].as_str().unwrap_or("default")),
            sanitize_terminal_inline(val["workspace_profile"].as_str().unwrap_or("default")),
            sanitize_terminal_inline(val["user"]["name"].as_str().unwrap_or("Unknown")),
            sanitize_terminal_inline(val["user"]["user_type"].as_str().unwrap_or("bot")),
            sanitize_terminal_inline(val["auth_mode"].as_str().unwrap_or("unknown")),
        );
    }
    Ok(())
}

pub(super) async fn handle_search_cmd(
    config: &AppConfig,
    workspace_override: Option<String>,
    query: String,
    remote: bool,
    offline: bool,
    limit: usize,
    as_json: bool,
) -> Result<()> {
    let (_auth, client, storage) = open_runtime(config, workspace_override).await?;
    let hits = op_search(&client, &storage, &query, remote, offline, limit).await?;
    if as_json {
        print_json(&json!({ "ok": true, "count": hits.len(), "results": hits }))?;
    } else if hits.is_empty() {
        println!(
            "No matching Notion pages or databases for '{}'.",
            sanitize_terminal_inline(&query)
        );
    } else {
        for h in hits {
            let icon = h.icon.as_deref().unwrap_or(if h.item_type == "database" {
                "🗂"
            } else {
                "📄"
            });
            println!(
                "{} [{}] {} ({})",
                sanitize_terminal_inline(icon),
                sanitize_terminal_inline(&h.item_type),
                sanitize_terminal_inline(&h.title),
                sanitize_terminal_inline(&h.id)
            );
            if !h.snippet.trim().is_empty() {
                println!("    {}", sanitize_terminal_inline(h.snippet.trim()));
            }
        }
    }
    Ok(())
}

pub(super) async fn handle_download_cmd(
    config: &AppConfig,
    workspace_override: Option<String>,
    target: String,
    out_dir: Option<PathBuf>,
    as_json: bool,
) -> Result<()> {
    let (_auth, client) = open_client(config, workspace_override)?;
    let res = media::download_media_target(config, &client, &target, out_dir.as_deref()).await?;
    if as_json {
        print_json(&res)?;
    } else {
        println!(
            "Downloaded {} ({} bytes, {}) -> {}",
            sanitize_terminal_inline(&res.file_name),
            res.size_bytes,
            sanitize_terminal_inline(&res.mime_type),
            sanitize_terminal_inline(&res.path)
        );
    }
    Ok(())
}

pub(super) async fn handle_sync_cmd(
    config: &AppConfig,
    workspace_override: Option<String>,
    full: bool,
    as_json: bool,
) -> Result<()> {
    let (_auth, client, storage) = open_runtime(config, workspace_override).await?;
    let show_progress = !as_json && io::stderr().is_terminal();
    let started = std::time::Instant::now();
    let (ws_id, pages, databases, outcome) =
        sync::sync_workspace_tree_with_options(&client, &storage, full, |batch, p, d| {
            if show_progress {
                eprint!("\rSyncing workspace... batch {batch} ({p} pages, {d} databases)");
                let _ = io::stderr().flush();
            }
        })
        .await?;
    if show_progress {
        eprintln!(
            "\rSynced in {:.1}s                                          ",
            started.elapsed().as_secs_f64()
        );
    }
    if as_json {
        print_json(&json!({
            "ok": true,
            "workspace_id": ws_id,
            "pages_count": pages.len(),
            "databases_count": databases.len(),
            "incremental": !full,
            "fetched_count": outcome.fetched,
            "complete": true,
        }))?;
    } else {
        println!(
            "Synced workspace '{ws_id}': {} pages, {} databases.",
            pages.len(),
            databases.len()
        );
    }
    Ok(())
}

pub(super) async fn handle_update_cmd(
    config: &AppConfig,
    check: bool,
    force: bool,
    as_json: bool,
) -> Result<()> {
    let res = updater::check_or_apply_update(&config.github_repo, check, force).await?;
    if as_json {
        print_json(&res)?;
    } else if res.updated {
        println!(
            "Updated notion {} -> {} ({})",
            res.current_version,
            res.latest_version,
            res.binary_path.display()
        );
    } else if res.update_available {
        println!(
            "Update available: {} -> {} ({})",
            res.current_version, res.latest_version, res.release_url
        );
    } else {
        println!("notion {} is up to date.", res.current_version);
    }
    Ok(())
}

fn prompt_token_interactive(no_browser: bool, no_qr: bool) -> Result<String> {
    if !io::stdin().is_terminal() {
        bail!("No token provided. Pass `--token <ntn_...>` or set `NOTION_TOKEN`.");
    }

    let url = crate::auth::NOTION_INTEGRATIONS_URL;
    let env_no_browser = std::env::var("NOTION_NO_BROWSER")
        .ok()
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "yes"));
    let opened = if !no_browser && !env_no_browser {
        open::that(url).is_ok()
    } else {
        false
    };

    eprintln!("\nConnect Notion Workspace");
    eprintln!("────────────────────────────────────────────────────────────");
    if opened {
        eprintln!("  Opened Notion Integrations in your browser:");
    } else {
        eprintln!("  Open Notion Integrations in your browser:");
    }
    eprintln!("  {url}");
    if !no_qr {
        if let Some(qr) = crate::auth::render_terminal_qr(url) {
            eprintln!("\n  Or scan with your phone:\n{qr}");
        }
    }
    eprintln!("  1. Click \"New integration\" (Internal) and copy the secret (`ntn_...`).");
    eprintln!("  2. In Notion, share target pages/databases with your integration (`···` -> Connections).");
    eprintln!("  (Prefer OAuth 2.0? Run `notion login --oauth --client-id <ID> --client-secret <SECRET>`)");
    eprintln!("────────────────────────────────────────────────────────────");
    eprint!("Paste Notion Internal Integration Token (ntn_... or secret_...): ");
    io::stderr().flush()?;
    // Not echoed to the screen or scrollback. stdin is a terminal here; with stderr redirected,
    // console's `Term::stderr()` reads nothing, so that case keeps the plain read.
    let line = if io::stderr().is_terminal() {
        console::Term::stderr().read_secure_line()?
    } else {
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        line
    };
    let trimmed = line.trim().to_string();
    if trimmed.is_empty() {
        bail!("Token cannot be empty");
    }
    Ok(trimmed)
}
