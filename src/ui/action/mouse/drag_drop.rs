//! Native item drag-and-drop resolution & execution for Kanban board cards and sidebar pages.

use bitefoundry_tui_mouse::{DragDropOutcome, DragStep, DropFeedback, DropPosition};
use ratatui::layout::{Position, Rect};
use serde_json::json;

use crate::ui::{
    action::{dispatch, editor, Action},
    app::{AppState, Focus, NotionDragPayload, NotionDropTarget, UiMsg, UiState},
    hitmap::HitTarget,
};

pub(super) fn handle_item_drag(col: u16, row: u16, app: &AppState, ui: &mut UiState) {
    let pos = Position::new(col, row);
    match ui.item_drag.on_drag(pos) {
        DragStep::Activated | DragStep::Moved => {
            if let Some(payload) = ui.item_drag.active_payload().cloned() {
                let feedback = resolve_drop_feedback(&payload, pos, app, ui);
                ui.item_drag.set_feedback(feedback);
            }
        }
        DragStep::NotEngaged | DragStep::StillPending => {}
    }
}

pub(super) fn handle_item_drop(col: u16, row: u16, app: &mut AppState, ui: &mut UiState) -> bool {
    let pos = Position::new(col, row);
    if let Some(payload) = ui.item_drag.active_payload().cloned() {
        let feedback = resolve_drop_feedback(&payload, pos, app, ui);
        ui.item_drag.set_feedback(feedback);
    }

    match ui.item_drag.on_up(pos) {
        DragDropOutcome::Ignored | DragDropOutcome::Cancelled => false,
        DragDropOutcome::ClickedWithoutDrag(NotionDragPayload::SidebarPage { .. }) => {
            dispatch(Action::Activate, app, ui)
        }
        DragDropOutcome::ClickedWithoutDrag(NotionDragPayload::BoardCard { .. }) => false,
        DragDropOutcome::Dropped { payload, target } => match (payload, target.target()) {
            (
                NotionDragPayload::BoardCard {
                    col: src_col,
                    row: src_row,
                    ..
                },
                NotionDropTarget::BoardColumn { col: dst_col, .. },
            ) => {
                editor::board_move_card_to_column(src_col, src_row, *dst_col, app, ui);
                false
            }
            (
                NotionDragPayload::SidebarPage { page_id, title, .. },
                NotionDropTarget::SidebarParentPage {
                    page_id: target_id,
                    title: target_title,
                },
            ) => {
                execute_sidebar_page_move(
                    page_id,
                    title,
                    Some((target_id.clone(), target_title.clone())),
                    app,
                    ui,
                );
                false
            }
            (
                NotionDragPayload::SidebarPage { page_id, title, .. },
                NotionDropTarget::WorkspaceRoot,
            ) => {
                execute_sidebar_page_move(page_id, title, None, app, ui);
                false
            }
            _ => false,
        },
    }
}

fn resolve_drop_feedback(
    payload: &NotionDragPayload,
    pos: Position,
    app: &AppState,
    ui: &UiState,
) -> Option<DropFeedback<NotionDropTarget>> {
    match payload {
        NotionDragPayload::BoardCard { col: src_col, .. } => {
            resolve_board_card_feedback(*src_col, pos, app, ui)
        }
        NotionDragPayload::SidebarPage {
            page_id,
            current_parent_id,
            ..
        } => resolve_sidebar_page_feedback(page_id, current_parent_id.as_deref(), pos, app, ui),
    }
}

fn resolve_board_card_feedback(
    src_col: usize,
    pos: Position,
    app: &AppState,
    ui: &UiState,
) -> Option<DropFeedback<NotionDropTarget>> {
    let dst_col = match ui.hitmap.hit(pos.y, pos.x)? {
        HitTarget::DbBoardColumn(col) | HitTarget::DbBoardCard { col, .. } => col,
        _ => return None,
    };
    if dst_col == src_col {
        return None;
    }
    let cols = app.build_board_columns(ui);
    let target_col = cols.get(dst_col)?;
    let rect = ui
        .hitmap
        .region_of(HitTarget::DbBoardColumn(dst_col))
        .unwrap_or_else(|| Rect::new(pos.x, pos.y, 1, 1));
    let target = NotionDropTarget::BoardColumn {
        col: dst_col,
        title: target_col.label.clone(),
    };
    if target_col.is_synthetic {
        Some(DropFeedback::invalid(
            DropPosition::Into(target),
            rect,
            format!("Cannot drop in {}", target_col.label),
        ))
    } else {
        Some(DropFeedback::valid(
            DropPosition::Into(target),
            rect,
            target_col.label.clone(),
        ))
    }
}

fn resolve_sidebar_page_feedback(
    src_page_id: &str,
    current_parent_id: Option<&str>,
    pos: Position,
    app: &AppState,
    ui: &UiState,
) -> Option<DropFeedback<NotionDropTarget>> {
    match ui.hitmap.hit(pos.y, pos.x)? {
        HitTarget::SidebarWorkspaceRoot | HitTarget::Pane(Focus::Sidebar) => {
            Some(workspace_root_feedback(current_parent_id, ui, pos))
        }
        HitTarget::SidebarRow(target_idx) | HitTarget::SidebarToggle(target_idx) => {
            let items = app.sidebar_items_cached(ui);
            let target_item = items.get(target_idx)?;
            if target_item.is_section_header {
                return (target_item.id == "__sec_workspace")
                    .then(|| workspace_root_feedback(current_parent_id, ui, pos));
            }
            let rect = ui
                .hitmap
                .region_of(HitTarget::SidebarRow(target_idx))
                .unwrap_or_else(|| Rect::new(pos.x, pos.y, 1, 1));
            let target = NotionDropTarget::SidebarParentPage {
                page_id: target_item.id.clone(),
                title: target_item.label.clone(),
            };
            if target_item.is_database {
                return Some(DropFeedback::invalid(
                    DropPosition::Into(target),
                    rect,
                    "Cannot move into database",
                ));
            }
            if target_item.archived {
                return Some(DropFeedback::invalid(
                    DropPosition::Into(target),
                    rect,
                    "Cannot move into trash",
                ));
            }
            if target_item.id == src_page_id {
                return Some(DropFeedback::invalid(
                    DropPosition::Into(target),
                    rect,
                    "Cannot move into itself",
                ));
            }
            if current_parent_id == Some(target_item.id.as_str()) {
                return Some(DropFeedback::invalid(
                    DropPosition::Into(target),
                    rect,
                    "Already under this parent",
                ));
            }
            let is_db_row = app
                .pages
                .iter()
                .find(|p| p.id == target_item.id)
                .is_none_or(|p| p.parent_type == "database_id");
            if is_db_row {
                return Some(DropFeedback::invalid(
                    DropPosition::Into(target),
                    rect,
                    "Cannot move into database row",
                ));
            }
            if app.is_descendant_page(src_page_id, &target_item.id) {
                return Some(DropFeedback::invalid(
                    DropPosition::Into(target),
                    rect,
                    "Cannot move into descendant",
                ));
            }
            Some(DropFeedback::valid(
                DropPosition::Into(target),
                rect,
                target_item.label.clone(),
            ))
        }
        _ => None,
    }
}

fn workspace_root_feedback(
    current_parent_id: Option<&str>,
    ui: &UiState,
    pos: Position,
) -> DropFeedback<NotionDropTarget> {
    let rect = ui
        .hitmap
        .region_of(HitTarget::SidebarWorkspaceRoot)
        .or_else(|| {
            ui.hitmap
                .region_of(HitTarget::Pane(Focus::Sidebar))
                .map(|r| Rect::new(r.x, r.y, r.width, 1))
        })
        .unwrap_or_else(|| Rect::new(pos.x, pos.y, 1, 1));
    if current_parent_id.is_none() {
        DropFeedback::invalid(
            DropPosition::Into(NotionDropTarget::WorkspaceRoot),
            rect,
            "Already at workspace root",
        )
    } else {
        DropFeedback::valid(
            DropPosition::Into(NotionDropTarget::WorkspaceRoot),
            rect,
            "Workspace Root",
        )
    }
}

fn execute_sidebar_page_move(
    page_id: String,
    page_title: String,
    target_parent: Option<(String, String)>,
    app: &mut AppState,
    ui: &mut UiState,
) {
    let Some((prev_parent_type, prev_parent_id)) = app
        .pages
        .iter()
        .find(|p| p.id == page_id && !p.archived && p.parent_type != "database_id")
        .map(|p| (p.parent_type.clone(), p.parent_id.clone()))
    else {
        return;
    };

    if let Some((ref target_id, _)) = target_parent {
        if target_id == &page_id || app.is_descendant_page(&page_id, target_id) {
            ui.warning("Cannot move into descendant");
            return;
        }
    }

    let (new_parent_type, new_parent_id, parent_json, target_label) = match target_parent {
        Some((target_id, target_title)) => {
            if ui.collapsed_nodes.remove(&target_id) {
                ui.collapsed_gen = ui.collapsed_gen.wrapping_add(1);
            }
            (
                "page_id",
                Some(target_id.clone()),
                json!({ "type": "page_id", "page_id": target_id }),
                target_title,
            )
        }
        None => (
            "workspace",
            None,
            json!({ "type": "workspace", "workspace": true }),
            "Workspace Root".to_string(),
        ),
    };

    if let Some(p) = app.pages.iter_mut().find(|p| p.id == page_id) {
        p.parent_type = new_parent_type.to_string();
        p.parent_id = new_parent_id.clone();
    }
    if let Some(ref mut detail) = app.active_page_detail {
        if detail.page.id == page_id {
            detail.page.parent_type = new_parent_type.to_string();
            detail.page.parent_id = new_parent_id.clone();
            app.bump_blocks_gen();
        }
    }
    let _ = app.storage.update_page_parent(
        &app.workspace_id,
        &page_id,
        new_parent_type,
        new_parent_id.as_deref(),
    );
    app.bump_pages_gen();
    let rebuilt = app.sidebar_items_cached(ui);
    if let Some(new_idx) = rebuilt
        .iter()
        .position(|it| !it.is_section_header && !it.is_database && it.id == page_id)
    {
        ui.sidebar_selected = new_idx;
    }
    app.snap_sidebar_selection(ui);

    let client = app.client.clone();
    let ui_tx = app.ui_tx.clone();
    ui.tasks.begin("move page");
    tokio::spawn(async move {
        match client.move_page(&page_id, parent_json).await {
            Ok(_) => {
                let _ = ui_tx.send(UiMsg::PageMoved {
                    page_id,
                    page_title,
                    target_label,
                });
            }
            Err(err) => {
                let _ = ui_tx.send(UiMsg::PageMoveFailed {
                    page_id,
                    prev_parent_type,
                    prev_parent_id,
                    error: err.to_string(),
                });
            }
        }
    });
}
