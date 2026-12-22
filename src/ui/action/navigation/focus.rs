//! Focus cycling, zoom, leader chords, pane jumps, sidebar tree focus, and comments drawer.

use std::time::Instant;

use bitefoundry_tui_chrome::{LeaderState, WHICH_KEY_TIMEOUT};

use crate::ui::app::{AppState, CanvasView, Focus, NarrowPane, UiMsg, UiState};

use super::super::{
    can_show_comments_drawer, dispatch,
    registry::{NotionActionScope, NOTION_ACTIONS},
    Action,
};

pub(super) fn try_dispatch(
    action: Action,
    app: &mut AppState,
    ui: &mut UiState,
) -> Result<bool, Action> {
    match action {
        Action::Noop => {}
        Action::CloseOverlay => {
            if ui.item_drag.cancel() {
                ui.info("Cancelled drag");
            } else if ui.zoomed_pane.is_some() {
                ui.zoomed_pane = None;
            } else if ui.comments_drawer_open {
                ui.comments_drawer_open = false;
                ui.focus = Focus::Canvas;
            }
        }
        Action::ToggleZoom => {
            if ui.zoomed_pane.is_some() {
                ui.zoomed_pane = None;
            } else {
                if ui.focus != Focus::Canvas {
                    ui.focus = Focus::Canvas;
                }
                ui.narrow_pane = NarrowPane::Canvas;
                ui.zoomed_pane = Some(Focus::Canvas);
            }
        }
        Action::Unzoom => {
            ui.zoomed_pane = None;
        }
        Action::BeginLeader(ch) => {
            let scope = NotionActionScope::from_state(ui.focus(), app.active_view);
            if NOTION_ACTIONS.is_leader(ch, scope) {
                ui.leader = Some(LeaderState::new(ch, Instant::now()));
            }
        }
        Action::CancelLeader => {
            ui.leader = None;
        }
        Action::LeaderChord(chord) => {
            if let Some(leader) = ui.leader.take() {
                if !leader.is_expired(Instant::now(), WHICH_KEY_TIMEOUT) {
                    let scope = NotionActionScope::from_state(ui.focus(), app.active_view);
                    if let Some(action_id) =
                        NOTION_ACTIONS.resolve_leader_chord(leader.leader, chord, scope)
                    {
                        return Ok(dispatch(action_id.to_action(), app, ui));
                    }
                }
            }
        }
        Action::GoSidebar => {
            ui.sidebar_follow_selected = true;
            ui.zoomed_pane = None;
            ui.show_sidebar = true;
            ui.narrow_pane = NarrowPane::Sidebar;
            ui.focus = Focus::Sidebar;
            app.snap_sidebar_selection(ui);
        }
        Action::GoCanvas => {
            ui.narrow_pane = NarrowPane::Canvas;
            ui.focus = Focus::Canvas;
        }
        Action::GoDatabase => go_database(app, ui),
        Action::NextFocus => cycle_next_focus(app, ui),
        Action::PrevFocus => cycle_prev_focus(app, ui),
        Action::SetFocus(f) => {
            if f != Focus::Comments
                || (ui.comments_drawer_open && can_show_comments_drawer(app, ui))
            {
                ui.focus = f;
            }
        }
        Action::SidebarCollapseOrPrevFocus => sidebar_collapse_or_prev_focus(app, ui),
        Action::SidebarExpandOrNextFocus => sidebar_expand_or_next_focus(app, ui),
        Action::ToggleCommentsDrawer => toggle_comments_drawer(app, ui),
        Action::Input(ch) if ui.focus == Focus::Comments => {
            ui.comment_reply_input.push(ch);
        }
        Action::Paste(text) if ui.focus == Focus::Comments => {
            ui.comment_reply_input.push_str(&text);
        }
        Action::Backspace if ui.focus == Focus::Comments => {
            ui.comment_reply_input.pop();
            ui.resume_comment(app.active_page_id.as_ref());
        }
        Action::SubmitCommentReply => submit_comment_reply(app, ui),
        other => return Err(other),
    }
    Ok(false)
}

fn go_database(app: &mut AppState, ui: &mut UiState) {
    if app.active_view == CanvasView::Database {
        ui.narrow_pane = NarrowPane::Canvas;
        ui.focus = Focus::Canvas;
    } else if let Some(db_id) = app
        .active_database_id
        .clone()
        .or_else(|| app.databases.first().map(|d| d.id.clone()))
    {
        if app.try_open_database(&db_id, ui, true) {
            ui.narrow_pane = NarrowPane::Canvas;
            ui.focus = Focus::Canvas;
        }
    } else {
        ui.info("No Notion databases available in this workspace");
    }
}

fn cycle_next_focus(app: &AppState, ui: &mut UiState) {
    if ui.zoomed_pane == Some(Focus::Canvas) {
        ui.focus = Focus::Canvas;
        return;
    }
    let comments_visible = ui.comments_drawer_open && can_show_comments_drawer(app, ui);
    ui.focus = match ui.focus {
        Focus::Sidebar => Focus::Canvas,
        Focus::Canvas => {
            if comments_visible {
                Focus::Comments
            } else if ui.show_sidebar {
                Focus::Sidebar
            } else {
                Focus::Canvas
            }
        }
        Focus::Comments => {
            if ui.show_sidebar {
                Focus::Sidebar
            } else {
                Focus::Canvas
            }
        }
        Focus::Overlay => Focus::Canvas,
    };
}

fn cycle_prev_focus(app: &AppState, ui: &mut UiState) {
    if ui.zoomed_pane == Some(Focus::Canvas) {
        ui.focus = Focus::Canvas;
        return;
    }
    let comments_visible = ui.comments_drawer_open && can_show_comments_drawer(app, ui);
    ui.focus = match ui.focus {
        Focus::Sidebar => {
            if comments_visible {
                Focus::Comments
            } else {
                Focus::Canvas
            }
        }
        Focus::Canvas => {
            if ui.show_sidebar {
                Focus::Sidebar
            } else if comments_visible {
                Focus::Comments
            } else {
                Focus::Canvas
            }
        }
        Focus::Comments => Focus::Canvas,
        Focus::Overlay => Focus::Canvas,
    };
}

fn sidebar_collapse_or_prev_focus(app: &mut AppState, ui: &mut UiState) {
    ui.sidebar_follow_selected = true;
    if ui.focus == Focus::Sidebar {
        let items = app.sidebar_items_cached(ui);
        if let Some(item) = items.get(ui.sidebar_selected) {
            if item.collapsible && !ui.collapsed_nodes.contains(&item.id) {
                ui.collapsed_nodes.insert(item.id.clone());
                ui.collapsed_gen = ui.collapsed_gen.wrapping_add(1);
                app.snap_sidebar_selection(ui);
            }
        }
    } else {
        ui.focus = Focus::Sidebar;
        app.snap_sidebar_selection(ui);
    }
}

fn sidebar_expand_or_next_focus(app: &mut AppState, ui: &mut UiState) {
    if ui.focus == Focus::Sidebar {
        ui.sidebar_follow_selected = true;
        let items = app.sidebar_items_cached(ui);
        if let Some(item) = items.get(ui.sidebar_selected) {
            if item.collapsible && ui.collapsed_nodes.contains(&item.id) {
                ui.collapsed_nodes.remove(&item.id);
                ui.collapsed_gen = ui.collapsed_gen.wrapping_add(1);
                app.snap_sidebar_selection(ui);
                return;
            }
        }
        ui.focus = Focus::Canvas;
    } else if ui.comments_drawer_open && can_show_comments_drawer(app, ui) {
        ui.focus = Focus::Comments;
    }
}

fn toggle_comments_drawer(app: &AppState, ui: &mut UiState) {
    if ui.comments_drawer_open {
        ui.comments_drawer_open = false;
        if ui.focus == Focus::Comments {
            ui.focus = Focus::Canvas;
        }
    } else if app.active_view != CanvasView::Page {
        ui.warning("Comments drawer is only available on pages");
    } else if !can_show_comments_drawer(app, ui) {
        ui.warning("Terminal too narrow for Comments drawer (need ≥72 canvas cols)");
    } else {
        ui.comments_drawer_open = true;
        ui.resume_comment(app.active_page_id.as_ref());
        ui.focus = Focus::Comments;
    }
}

fn submit_comment_reply(app: &AppState, ui: &mut UiState) {
    let text = ui.comment_reply_input.trim().to_string();
    if text.is_empty() {
        return;
    }
    if app.active_view != CanvasView::Page {
        ui.warning("Open a page to add a comment");
        return;
    }
    let Some(page_id) = app.active_page_id.clone() else {
        ui.warning("Open a page to add a comment");
        return;
    };
    ui.comment_reply_input.clear();
    ui.resume_comment(app.active_page_id.as_ref());
    let client = app.client.clone();
    let storage = app.storage.clone();
    let ui_tx = app.ui_tx.clone();
    ui.tasks.begin("comment");
    tokio::spawn(async move {
        let res = crate::cli::op_add_comment(&client, &storage, &page_id, None, &text).await;
        match res {
            Ok(comment) => {
                let _ = ui_tx.send(UiMsg::CommentAdded { page_id, comment });
            }
            Err(err) => {
                let _ = ui_tx.send(UiMsg::CommentSendFailed {
                    page_id,
                    text,
                    error: err.to_string(),
                });
            }
        }
    });
}
