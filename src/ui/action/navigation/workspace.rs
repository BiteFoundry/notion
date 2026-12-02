//! Sidebar/display toggles, favorites, breadcrumbs, workspace sync, and theme/settings actions.

use crate::{
    sync::SyncCommand,
    ui::{
        app::{AppState, CanvasView, Focus, UiMsg, UiState},
        overlays::Overlay,
    },
};

use super::super::{dispatch, Action};

pub(super) fn try_dispatch(
    action: Action,
    app: &mut AppState,
    ui: &mut UiState,
) -> Result<bool, Action> {
    match action {
        Action::ToggleSidebar => {
            if ui.zoomed_pane.is_some() {
                ui.zoomed_pane = None;
                ui.show_sidebar = true;
            } else {
                ui.show_sidebar = !ui.show_sidebar;
            }
            app.config.show_sidebar = ui.show_sidebar;
            let _ = app.config.save();
            if !ui.show_sidebar && ui.focus == Focus::Sidebar {
                ui.focus = Focus::Canvas;
            }
        }
        Action::TogglePageWidth => {
            ui.page_width = ui.page_width.toggle();
            app.config.page_width = ui.page_width;
            let _ = app.config.save();
            ui.info(format!("Page width: {}", ui.page_width.label()));
        }
        Action::ToggleDensity => {
            ui.density = ui.density.toggle();
            app.config.density = ui.density;
            let _ = app.config.save();
            ui.info(format!("Density: {}", ui.density.label()));
        }
        Action::ToggleFavorite => toggle_favorite(app, ui),
        Action::ToggleSidebarFavorite { id, is_database } => {
            toggle_sidebar_favorite(id, is_database, app, ui);
        }
        Action::ToggleShowLinkUrls => {
            ui.show_inline_hrefs = !ui.show_inline_hrefs;
            app.config.show_inline_hrefs = ui.show_inline_hrefs;
            let _ = app.config.save();
            ui.info(if ui.show_inline_hrefs {
                "Inline link URLs: ON"
            } else {
                "Inline link URLs: OFF"
            });
        }
        Action::NavigateBack => navigate_back(app, ui),
        Action::NavigateBreadcrumb(idx) => navigate_breadcrumb(idx, app, ui),
        Action::OpenPageById(pid) => {
            if app.try_open_page(&pid, ui, true) {
                ui.focus = Focus::Canvas;
            }
        }
        Action::OpenDatabaseById(did) => {
            if app.try_open_database(&did, ui, true) {
                ui.focus = Focus::Canvas;
            }
        }
        Action::SwitchWorkspace(name) => switch_workspace(name, app, ui),
        Action::RefreshAll => {
            app.sync_ctrl.request(SyncCommand::RefreshAll);
            ui.info("Syncing Notion workspace...");
        }
        Action::FullResync => full_resync(app, ui),
        Action::SetTheme(preset) => {
            app.config.theme = preset;
            app.config.set_theme_name(None);
            ui.theme_before_picker = None;
            ui.theme = crate::ui::theme::Theme::detect(preset);
            app.clear_image_cache();
            let _ = app.config.save();
            ui.info(format!("Theme: {}", preset.label()));
            if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                return Ok(dispatch(Action::LoadPreviewImage, app, ui));
            }
        }
        Action::PreviewTheme(tokens) => {
            ui.theme = crate::ui::theme::Theme::from_tokens(&tokens);
            app.clear_image_cache();
        }
        Action::ApplyTheme { id, label, tokens } => {
            ui.theme_before_picker = None;
            ui.theme = crate::ui::theme::Theme::from_tokens(&tokens);
            app.config.set_theme_name(Some(id));
            app.clear_image_cache();
            let _ = app.config.save();
            ui.success(format!("Theme saved: {label}"));
            if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                return Ok(dispatch(Action::LoadPreviewImage, app, ui));
            }
        }
        Action::RevertTheme(fallback_tokens) => {
            if let Some(orig) = ui.theme_before_picker.take() {
                ui.theme = orig;
            } else if let Some(tokens) = fallback_tokens {
                ui.theme = crate::ui::theme::Theme::from_tokens(&tokens);
            } else {
                ui.theme = crate::ui::theme::Theme::resolve_theme(
                    app.config.theme,
                    app.config.theme_name.as_deref(),
                    None,
                    &crate::config::config_dir(),
                );
            }
            app.clear_image_cache();
        }
        Action::ToggleInlineImages => {
            app.config.inline_images = !app.config.inline_images;
            ui.inline_images = app.config.inline_images;
            let _ = app.config.save();
        }
        Action::ToggleNotify => {
            app.config.notify = !app.config.notify;
            let _ = app.config.save();
        }
        Action::CycleSyncInterval => {
            app.config.sync_poll_ms = match app.config.sync_poll_ms {
                0..=30_000 => 60_000,
                30_001..=90_000 => 120_000,
                _ => 30_000,
            };
            let _ = app.config.save();
        }
        other => return Err(other),
    }
    Ok(false)
}

fn toggle_favorite(app: &mut AppState, ui: &mut UiState) {
    let ws = app.workspace_id.clone();
    match app.active_view {
        CanvasView::Page => {
            if let Some(ref pid) = app.active_page_id.clone() {
                if let Ok(fav) = app.storage.toggle_page_favorite(&ws, pid) {
                    if let Some(p) = app.pages.iter_mut().find(|p| p.id == *pid) {
                        p.is_favorite = fav;
                        app.bump_pages_gen();
                    }
                    if let Some(ref mut d) = app.active_page_detail {
                        d.page.is_favorite = fav;
                        app.bump_blocks_gen();
                    }
                    app.snap_sidebar_selection(ui);
                    ui.success(if fav {
                        "Added to Favorites ★"
                    } else {
                        "Removed from Favorites"
                    });
                }
            }
        }
        CanvasView::Database => {
            if let Some(ref did) = app.active_database_id.clone() {
                if let Ok(fav) = app.storage.toggle_database_favorite(&ws, did) {
                    if let Some(d) = app.databases.iter_mut().find(|d| d.id == *did) {
                        d.is_favorite = fav;
                        app.bump_dbs_gen();
                    }
                    app.snap_sidebar_selection(ui);
                    ui.success(if fav {
                        "Database added to Favorites ★"
                    } else {
                        "Database removed from Favorites"
                    });
                }
            }
        }
    }
}

fn toggle_sidebar_favorite(id: String, is_database: bool, app: &mut AppState, ui: &mut UiState) {
    let ws = app.workspace_id.clone();
    if is_database {
        if let Ok(fav) = app.storage.toggle_database_favorite(&ws, &id) {
            if let Some(d) = app.databases.iter_mut().find(|d| d.id == id) {
                d.is_favorite = fav;
                app.bump_dbs_gen();
            }
            app.snap_sidebar_selection(ui);
            ui.success(if fav {
                "Database added to Favorites ★"
            } else {
                "Database removed from Favorites"
            });
        }
    } else if let Ok(fav) = app.storage.toggle_page_favorite(&ws, &id) {
        if let Some(p) = app.pages.iter_mut().find(|p| p.id == id) {
            p.is_favorite = fav;
            app.bump_pages_gen();
        }
        if let Some(ref mut d) = app.active_page_detail {
            if d.page.id == id {
                d.page.is_favorite = fav;
                app.bump_blocks_gen();
            }
        }
        app.snap_sidebar_selection(ui);
        ui.success(if fav {
            "Added to Favorites ★"
        } else {
            "Removed from Favorites"
        });
    }
}

fn navigate_back(app: &mut AppState, ui: &mut UiState) {
    if app.nav_stack.is_empty() {
        return;
    }
    if ui.block_editor.is_some() {
        app.commit_and_sync_block_editor(ui, true);
    }
    if ui.inline_editor.is_some() && !app.close_inline_editor_and_flush(ui) {
        ui.focus = Focus::Canvas;
        ui.warning("Resolve or discard inline edits (Esc x2) before navigating back");
        return;
    }
    if let Some(prev) = app.nav_stack.pop() {
        match prev {
            crate::ui::app::NavTarget::Page(pid) => app.open_page(&pid, ui, false),
            crate::ui::app::NavTarget::Database(did) => app.open_database(&did, ui, false),
        }
    }
}

fn navigate_breadcrumb(idx: usize, app: &mut AppState, ui: &mut UiState) {
    if idx < app.nav_stack.len() {
        if ui.block_editor.is_some() {
            app.commit_and_sync_block_editor(ui, true);
        }
        if ui.inline_editor.is_some() && !app.close_inline_editor_and_flush(ui) {
            ui.focus = Focus::Canvas;
            ui.warning("Resolve or discard inline edits (Esc x2) before navigating");
            return;
        }
        let target = app.nav_stack[idx].clone();
        app.nav_stack.truncate(idx);
        match target {
            crate::ui::app::NavTarget::Page(pid) => app.open_page(&pid, ui, false),
            crate::ui::app::NavTarget::Database(did) => app.open_database(&did, ui, false),
        }
    }
}

fn switch_workspace(name: String, app: &AppState, ui: &mut UiState) {
    if ui.has_unsaved_edits() {
        ui.warning("Save or discard edits and wait for sync before switching workspaces");
        return;
    }
    let auth = app.auth.clone();
    let ui_tx = app.ui_tx.clone();
    let target_name = name;
    ui.tasks.begin("workspace");
    tokio::spawn(async move {
        match auth.switch_workspace(&target_name).await {
            Ok(_) => {
                let ws_id = auth.active_workspace_id().await;
                let _ = ui_tx.send(UiMsg::WorkspaceSwitched {
                    name: target_name,
                    workspace_id: ws_id,
                });
            }
            Err(err) => {
                let _ = ui_tx.send(UiMsg::TaskFailed {
                    label: "workspace".into(),
                    error: err.to_string(),
                });
            }
        }
    });
}

fn full_resync(app: &AppState, ui: &mut UiState) {
    // Runs here rather than as a SyncCommand so a daemon of an older version keeps
    // understanding every command this TUI sends. Capture the workspace ID bound to
    // `storage` so a mid-resync workspace switch aborts instead of polluting SQLite.
    let client = app.client.clone();
    let storage = app.storage.clone();
    let ui_tx = app.ui_tx.clone();
    let expected_ws = app.workspace_id.clone();
    ui.tasks.begin("full resync");
    ui.info("Rescanning the whole workspace...");
    tokio::spawn(async move {
        match crate::sync::sync_workspace_tree_with_options_for_workspace(
            &client,
            &storage,
            Some(&expected_ws),
            true,
            |_, _, _| {},
        )
        .await
        {
            Ok((ws_id, pages, databases, outcome)) => {
                let summaries = pages
                    .iter()
                    .map(crate::models::NotionPageSummary::from)
                    .collect();
                let _ = ui_tx.send(UiMsg::WorkspaceTreeRefreshed {
                    workspace_id: ws_id,
                    pages: summaries,
                    databases,
                    task_label: "full resync",
                    toast: format!("Full resync read {} items", outcome.fetched),
                });
            }
            Err(err) => {
                let _ = ui_tx.send(UiMsg::TaskFailed {
                    label: "full resync".into(),
                    error: err.to_string(),
                });
            }
        }
    });
}
