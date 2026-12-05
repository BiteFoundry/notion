//! Workspace, comments, users, daemon, doctor CLI handlers and shared operations.

use anyhow::{bail, Result};
use bitefoundry_runtime::cli::read_required_text_input;
use serde_json::{json, Value};

use crate::{
    auth::AuthManager,
    config::{self, AppConfig, WorkspaceProfile},
    daemon, img_preview,
    models::{coded, NotionComment, NotionSearchHit, NotionUser},
    notion::{NotionClient, SearchFilterObject},
    resolver,
    safe_text::{sanitize_terminal_inline, sanitize_terminal_text},
    storage::{notion::CachedComments, Storage},
    sync,
};

use super::{
    args::{CommentsCommand, DaemonCommand, UsersCommand, WorkspacesCommand},
    format::{
        list_envelope, offset_page, parse_offset_cursor, print_json, require_limit,
        search_hits_from_response, warn_more_results, ListPage,
    },
};

pub(super) async fn handle_workspaces_cmd(
    mut config: AppConfig,
    action: WorkspacesCommand,
) -> Result<()> {
    match action {
        WorkspacesCommand::List { json: as_json } => {
            let active = config.effective_workspace_name(None);
            if as_json {
                print_json(&json!({
                    "ok": true,
                    "active_workspace": active,
                    "workspaces": config.workspaces,
                }))?;
            } else if config.workspaces.is_empty() {
                println!("No workspaces configured yet. Run `notion login` to add one.");
            } else {
                for ws in &config.workspaces {
                    let mark = if ws.name.eq_ignore_ascii_case(&active) {
                        "*"
                    } else {
                        " "
                    };
                    let icon = ws.workspace_icon.as_deref().unwrap_or("🏢");
                    println!(
                        "{mark} {} {} — {} [{}] ({})",
                        sanitize_terminal_inline(icon),
                        sanitize_terminal_inline(&ws.name),
                        sanitize_terminal_inline(&ws.workspace_name),
                        sanitize_terminal_inline(&ws.auth_mode),
                        sanitize_terminal_inline(&ws.workspace_id)
                    );
                }
            }
            Ok(())
        }
        WorkspacesCommand::Use {
            name,
            json: as_json,
        } => {
            let Some(found) = config.find_workspace(&name).cloned() else {
                bail!("Workspace profile '{name}' not found. Run `notion workspaces list`.");
            };
            config.set_active_workspace(found.name.clone());
            config.save()?;
            if as_json {
                print_json(
                    &json!({ "ok": true, "active_workspace": found.name, "profile": found }),
                )?;
            } else {
                println!(
                    "Switched active workspace to '{}' ({}).",
                    sanitize_terminal_inline(&found.name),
                    sanitize_terminal_inline(&found.workspace_name)
                );
            }
            Ok(())
        }
        WorkspacesCommand::Add {
            name,
            token,
            no_activate,
            json: as_json,
        } => {
            let previous = config.effective_workspace_name(None);
            let auth = AuthManager::new(config, Some(name.clone()))?;
            let (cred, user) = auth
                .login_with_token(&token, Some(&name), !no_activate)
                .await?;
            let active = auth.config_active_workspace().await;
            if as_json {
                print_json(&json!({
                    "ok": true,
                    "workspace": cred.workspace_profile,
                    "bot": user,
                    "active_workspace": active,
                }))?;
            } else {
                println!(
                    "Added workspace '{}' ({}) authenticated as '{}'.",
                    sanitize_terminal_inline(&cred.workspace_profile),
                    sanitize_terminal_inline(&cred.workspace_name),
                    sanitize_terminal_inline(&user.name)
                );
                announce_active_workspace(&previous, &active, &cred.workspace_profile);
            }
            Ok(())
        }
        WorkspacesCommand::Remove {
            name,
            json: as_json,
        } => {
            let auth = AuthManager::new(config, Some(name.clone()))?;
            let removed = auth.logout(Some(&name)).await?;
            if as_json {
                print_json(&json!({ "ok": true, "removed": removed }))?;
            } else {
                println!("Removed workspace profile '{removed}'.");
            }
            Ok(())
        }
    }
}

/// Says which workspace a login left active: a new profile takes over unless `--no-activate`.
pub(super) fn announce_active_workspace(previous: &str, active: &str, profile: &str) {
    if !active.eq_ignore_ascii_case(profile) {
        println!(
            "Active workspace stays '{}'. Switch with: notion workspaces use {}",
            sanitize_terminal_inline(active),
            sanitize_terminal_inline(profile)
        );
    } else if !previous.eq_ignore_ascii_case(active) {
        println!(
            "Active workspace is now '{}'.",
            sanitize_terminal_inline(active)
        );
    }
}

pub(super) async fn handle_comments_cmd(
    client: &NotionClient,
    storage: &Storage,
    action: CommentsCommand,
) -> Result<()> {
    match action {
        CommentsCommand::List {
            page,
            offline,
            limit,
            cursor,
            json: as_json,
        } => {
            let effective_limit = limit.unwrap_or(if as_json { 50 } else { usize::MAX });
            let list = op_list_comments(
                client,
                storage,
                &page,
                offline,
                effective_limit,
                cursor.as_deref(),
            )
            .await?;
            if as_json {
                print_json(&list_envelope("comments", &list))?;
            } else if list.items.is_empty() {
                println!("No comments on page.");
                warn_more_results(&list);
            } else {
                for c in &list.items {
                    println!(
                        "[{}] {}: {}",
                        sanitize_terminal_inline(&c.created_time),
                        sanitize_terminal_inline(&c.author),
                        sanitize_terminal_text(&c.body)
                    );
                }
                warn_more_results(&list);
            }
            Ok(())
        }
        CommentsCommand::Add {
            page,
            text,
            file,
            discussion,
            json: as_json,
        } => {
            let text = read_required_text_input(text.as_deref(), file.as_deref(), "Comment text")?;
            let comment =
                op_add_comment(client, storage, &page, discussion.as_deref(), &text).await?;
            if as_json {
                print_json(&comment)?;
            } else {
                println!(
                    "Added comment ({}) by {}.",
                    sanitize_terminal_inline(&comment.id),
                    sanitize_terminal_inline(&comment.author)
                );
            }
            Ok(())
        }
    }
}

pub(super) async fn handle_users_cmd(client: &NotionClient, action: UsersCommand) -> Result<()> {
    match action {
        UsersCommand::List {
            limit,
            cursor,
            json: as_json,
        } => {
            let effective_limit = limit.unwrap_or(if as_json { 50 } else { usize::MAX });
            let list = op_list_users(client, effective_limit, cursor.as_deref()).await?;
            if as_json {
                print_json(&list_envelope("users", &list))?;
            } else {
                for u in &list.items {
                    if let Some(email) = u.email.as_deref().filter(|s| !s.trim().is_empty()) {
                        println!(
                            "{} <{}> ({})",
                            sanitize_terminal_inline(&u.name),
                            sanitize_terminal_inline(email),
                            sanitize_terminal_inline(&u.id)
                        );
                    } else {
                        println!(
                            "{} ({})",
                            sanitize_terminal_inline(&u.name),
                            sanitize_terminal_inline(&u.id)
                        );
                    }
                }
                warn_more_results(&list);
            }
            Ok(())
        }
    }
}

pub(super) async fn handle_daemon_cmd(config: AppConfig, action: DaemonCommand) -> Result<()> {
    match action {
        DaemonCommand::Start { json: as_json } => {
            let status = daemon::ensure_daemon_started(&config).await?;
            if as_json {
                print_json(&status)?;
            } else {
                println!(
                    "Notion sync daemon running (pid: {:?}, transport: {:?})",
                    status.pid, status.transport
                );
            }
            Ok(())
        }
        DaemonCommand::Status { json: as_json } => {
            let status = daemon::query_daemon_status(&config).await?;
            if as_json {
                print_json(&status)?;
            } else if status.running {
                println!(
                    "Daemon running (pid: {:?}, clients: {}, summary: {})",
                    status.pid, status.attached_clients, status.sync_summary
                );
            } else {
                println!("Daemon is not running.");
            }
            Ok(())
        }
        DaemonCommand::Stop { json: as_json } => {
            let stopped = daemon::stop_daemon(&config).await?;
            if as_json {
                print_json(&json!({ "ok": true, "stopped": stopped }))?;
            } else if stopped {
                println!("Stopped Notion sync daemon.");
            } else {
                println!("Notion sync daemon was not running.");
            }
            Ok(())
        }
        DaemonCommand::Restart { json: as_json } => {
            let _ = daemon::stop_daemon(&config).await?;
            let status = daemon::ensure_daemon_started(&config).await?;
            if as_json {
                print_json(&status)?;
            } else {
                println!("Restarted Notion sync daemon (pid: {:?}).", status.pid);
            }
            Ok(())
        }
        DaemonCommand::Run => daemon::run_daemon_foreground(config).await,
    }
}

pub(super) async fn handle_doctor_cmd(
    config: &AppConfig,
    workspace_override: Option<String>,
    online: bool,
    as_json: bool,
) -> Result<()> {
    let auth = AuthManager::new(config.clone(), workspace_override)?;
    let ws_name = auth.active_workspace_name().await;
    let ws_id = auth.active_workspace_id().await;
    let cred = auth.current_credential().await;
    let db_file = config::db_path(Some(&ws_id));
    // Read-only probe: never create a missing DB or quarantine a corrupt one.
    let sqlite_error = if db_file.exists() {
        bitefoundry_sqlite::SqlitePool::open_readonly(&db_file)
            .err()
            .map(|err| format!("{err:#}"))
    } else {
        None
    };
    let db_on_network_fs = bitefoundry_sqlite::is_network_filesystem(&db_file);
    let caps = img_preview::detect_graphics_caps(config.image_protocol);
    let config_error =
        AppConfig::file_error(&config::config_file_path()).map(|err| format!("{err:#}"));

    let online_probe = if online {
        let client = NotionClient::new(config, auth.clone())?;
        match client.get_me().await {
            Ok(me) => Some(json!({ "ok": true, "user": me })),
            Err(err) => Some(json!({ "ok": false, "error": err.to_string() })),
        }
    } else {
        None
    };
    // Extra root certificates from NOTION_EXTRA_CA_PEM, SSL_CERT_FILE and NODE_EXTRA_CA_CERTS.
    let extra_ca = crate::http::inspect_ca_sources()?;

    let report = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "config_file": config::config_file_path(),
        "config_ok": config_error.is_none(),
        "config_error": config_error,
        "data_dir": config::data_dir(),
        "db_path": db_file,
        "sqlite_ok": sqlite_error.is_none(),
        "sqlite_error": sqlite_error,
        "db_on_network_fs": db_on_network_fs,
        "db_journal_mode_hint": db_on_network_fs.then_some("DELETE"),
        "api_base_url": config.effective_api_base_url(),
        "active_workspace": ws_name,
        "workspace_id": ws_id,
        "workspaces_count": config.workspaces.len(),
        "authenticated": cred.is_some(),
        "auth_mode": cred.as_ref().map(|c| c.auth_mode.clone()),
        "image_protocol": caps.protocol.as_str(),
        "cell_px": [caps.cell_px.0, caps.cell_px.1],
        "online_probe": online_probe,
        "extra_ca": extra_ca,
    });

    if as_json {
        print_json(&report)?;
    } else {
        println!("@bitefoundry/notion v{}", env!("CARGO_PKG_VERSION"));
        println!("  Config:         {}", config::config_file_path().display());
        if let Some(err) = &config_error {
            println!("  Config error:   {}", sanitize_terminal_inline(err));
        }
        println!(
            "  SQLite DB:      {} (ok: {})",
            db_file.display(),
            sqlite_error.is_none()
        );
        if let Some(err) = sqlite_error {
            println!("  SQLite error:   {}", sanitize_terminal_inline(&err));
        }
        println!("  DB on network filesystem: {db_on_network_fs}");
        if db_on_network_fs {
            println!("  SQLite journal: DELETE (safe rollback journal for network filesystems)");
        }
        println!(
            "  Workspace:      {} ({})",
            sanitize_terminal_inline(&ws_name),
            sanitize_terminal_inline(&ws_id)
        );
        println!("  Authenticated:  {}", cred.is_some());
        println!("  Image Protocol: {}", caps.protocol.label());
        for ca in &extra_ca {
            if ca.loaded_certs == 0 && !ca.warnings.is_empty() {
                println!(
                    "  Extra CA:       {} ({}) skipped: {}",
                    ca.env_var,
                    ca.source,
                    ca.warnings.join("; ")
                );
            } else {
                println!(
                    "  Extra CA:       {} ({}): {} certificate(s) trusted, {} skipped",
                    ca.env_var, ca.source, ca.loaded_certs, ca.skipped_certs
                );
            }
        }
        if let Some(probe) = &online_probe {
            println!("  Online Probe:   {probe}");
        }
    }
    Ok(())
}

pub async fn op_whoami(
    config: &AppConfig,
    auth: &AuthManager,
    client: &NotionClient,
) -> Result<Value> {
    let user = client.get_me().await?;
    let cred = auth.current_credential().await;
    let profile = auth.active_workspace_name().await;
    let ws_id = auth.active_workspace_id().await;
    Ok(json!({
        "ok": true,
        "workspace_profile": profile,
        "workspace_id": ws_id,
        "workspace_name": user
            .workspace_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| {
                cred.as_ref()
                    .map(|c| c.workspace_name.clone())
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or_else(|| profile.clone()),
        "auth_mode": cred.as_ref().map(|c| c.auth_mode.clone()).unwrap_or_else(|| "token".into()),
        "api_base_url": config.effective_api_base_url(),
        "user": user,
    }))
}

/// Reads only the Notion pages `limit` needs and returns Notion's own continuation cursor.
/// A decimal cursor is the offset earlier releases returned; it still resumes from that row.
pub async fn op_list_users(
    client: &NotionClient,
    limit: usize,
    cursor: Option<&str>,
) -> Result<ListPage<NotionUser>> {
    require_limit(limit)?;
    let (mut skip, mut next) = match cursor {
        Some(raw) if raw.bytes().all(|b| b.is_ascii_digit()) => {
            (parse_offset_cursor(cursor)?, None)
        }
        other => (0, other.map(str::to_owned)),
    };
    let mut items = Vec::new();
    loop {
        // Ask for exactly what is still needed so every fetched page is fully consumed.
        let want = skip.saturating_add(limit - items.len()).min(100);
        let (users, more) = client.list_users_page(next.as_deref(), want).await?;
        if more.is_some() && more == next {
            bail!("Notion users response repeated its pagination cursor");
        }
        let dropped = skip.min(users.len());
        skip -= dropped;
        items.extend(users.into_iter().skip(dropped));
        next = more;
        if next.is_none() || items.len() >= limit {
            break;
        }
    }
    Ok(ListPage {
        items,
        has_more: next.is_some(),
        next_cursor: next,
        hint: None,
    })
}

pub fn op_list_workspaces(config: &AppConfig) -> Value {
    let active = config.effective_workspace_name(None);
    let list: Vec<&WorkspaceProfile> = config.workspaces.iter().collect();
    json!({
        "ok": true,
        "active_workspace": active,
        "workspaces": list,
    })
}

pub async fn op_search(
    client: &NotionClient,
    storage: &Storage,
    query: &str,
    remote: bool,
    offline: bool,
    limit: usize,
) -> Result<Vec<NotionSearchHit>> {
    let ws_id = client.auth().active_workspace_id().await;
    if remote && !offline {
        let resp = client
            .search_all(Some(query), SearchFilterObject::All, limit)
            .await?;
        let pages_to_save = resp.pages.clone();
        let dbs_to_save = resp.databases.clone();
        let _ = storage
            .blocking(move |st| {
                let _ = st.upsert_pages(&pages_to_save);
                let _ = st.upsert_databases(&dbs_to_save);
                Ok(())
            })
            .await;
        return Ok(search_hits_from_response(resp, limit));
    }

    let ws_local = ws_id.clone();
    let q_local = query.to_string();
    let (local, complete) = storage
        .blocking(move |st| {
            let local = st.search_local(&ws_local, &q_local, limit)?;
            let complete = sync::workspace_cache_complete(st, &ws_local);
            Ok((local, complete))
        })
        .await?;
    if offline || (!local.is_empty() && complete) {
        return Ok(local);
    }
    // Fallback to remote search when local cache is empty or incomplete
    let resp = client
        .search_all(Some(query), SearchFilterObject::All, limit)
        .await?;
    let pages_to_save = resp.pages.clone();
    let dbs_to_save = resp.databases.clone();
    let ws_ref = ws_id.clone();
    let q_ref = query.to_string();
    let refreshed = storage
        .blocking(move |st| {
            let _ = st.upsert_pages(&pages_to_save);
            let _ = st.upsert_databases(&dbs_to_save);
            st.search_local(&ws_ref, &q_ref, limit)
        })
        .await?;
    if !refreshed.is_empty() {
        return Ok(refreshed);
    }
    Ok(search_hits_from_response(resp, limit))
}

pub async fn op_list_comments(
    client: &NotionClient,
    storage: &Storage,
    page: &str,
    offline: bool,
    limit: usize,
    cursor: Option<&str>,
) -> Result<ListPage<NotionComment>> {
    require_limit(limit)?;
    let ws_id = client.auth().active_workspace_id().await;
    let id = resolver::resolve_page_id(storage, (!offline).then_some(client), &ws_id, page).await?;
    if offline {
        let ws_c = ws_id.clone();
        let id_c = id.clone();
        let cached = storage
            .blocking(move |st| st.load_cached_comments(&ws_c, &id_c))
            .await?;
        return match cached {
            CachedComments::NotFetched => Err(coded(
                "not_cached",
                format!("Comments of '{page}' not found in offline cache (not fetched)"),
            )),
            CachedComments::Failed(err) => Err(coded(
                "not_cached",
                format!(
                    "Comments of '{page}' not found in offline cache (last fetch failed: {err})"
                ),
            )),
            CachedComments::Complete(list) => offset_page(list, limit, cursor),
            CachedComments::Partial(list) => {
                let mut page_out = offset_page(list, limit, cursor)?;
                if !page_out.has_more {
                    page_out.has_more = true;
                    page_out.next_cursor = None;
                    page_out.hint = Some(format!(
                        "Only part of the comments is cached; read the rest online: notion comments list {id} --json --limit 100"
                    ));
                }
                Ok(page_out)
            }
        };
    }
    let (comments, has_more, next_cursor) = client.list_comments_page(&id, limit, cursor).await?;
    if cursor.is_none() && !has_more {
        let ws_c = ws_id.clone();
        let id_c = id.clone();
        let comments_c = comments.clone();
        let _ = storage
            .blocking(move |st| st.replace_page_comments(&ws_c, &id_c, &comments_c, true))
            .await;
    }
    Ok(ListPage {
        items: comments,
        has_more,
        next_cursor,
        hint: None,
    })
}

pub async fn op_add_comment(
    client: &NotionClient,
    storage: &Storage,
    page: &str,
    discussion_id: Option<&str>,
    text: &str,
) -> Result<NotionComment> {
    let ws_id = client.auth().active_workspace_id().await;
    let id = resolver::resolve_page_id_for_write(storage, client, &ws_id, page, false).await?;
    let comment = client.add_comment(Some(&id), discussion_id, text).await?;
    let ws_c = ws_id.clone();
    let id_c = id.clone();
    let comment_c = comment.clone();
    let _ = storage
        .blocking(move |st| st.append_cached_comment(&ws_c, &id_c, &comment_c))
        .await;
    Ok(comment)
}
