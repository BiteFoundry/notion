//! Mouse scroll routing, hover coalescing, drag-selection/OSC 52, pane-divider/scrollbar drag,
//! timed multi-click, and hit-tested click handling for the Notion TUI.

mod click;
mod drag_drop;

use bitefoundry_tui_mouse::ScrollbarGeom;
use ratatui::layout::{Position, Rect};

use crate::{
    models::DatabaseViewMode,
    ui::{
        app::{AppState, CanvasView, Focus, UiState},
        hitmap::{DividerId, HitTarget, ScrollId},
        overlays::Overlay,
    },
};

use super::{dispatch, Action};

pub(super) use click::handle_mouse_click;

pub(super) fn handle_mouse_move(col: u16, row: u16, ui: &mut UiState) -> bool {
    let changed = ui.hover.set_coords(col, row);
    if matches!(ui.overlays.last(), Some(Overlay::ThemePicker(_))) {
        let next_hover = ui.theme_picker_layout.row_at(col, row);
        let picker_changed = ui.theme_picker_hover != next_hover;
        ui.theme_picker_hover = next_hover;
        return changed || picker_changed;
    }
    if ui.theme_picker_hover.is_some() {
        ui.theme_picker_hover = None;
        return true;
    }
    changed
}

pub(super) fn handle_mouse_drag(col: u16, row: u16, app: &mut AppState, ui: &mut UiState) {
    if ui.divider_drag.is_dragging() {
        match ui.divider_drag.active_id() {
            Some(DividerId::Sidebar) => {
                let max_w = ui.term_width.saturating_sub(37).max(16);
                if let Some(new_w) = ui.divider_drag.update(col, 16, max_w) {
                    ui.sidebar_width_override = Some(new_w);
                }
            }
            Some(DividerId::Comments) => {
                let max_w = ui.term_width.saturating_sub(37).max(20);
                if let Some(new_w) = ui.divider_drag.update_reversed(col, 20, max_w) {
                    ui.comments_width_override = Some(new_w);
                }
            }
            None => {}
        }
        return;
    }

    if let Some(new_offset) = ui.scrollbar_drag.update(row) {
        if let Some(id) = ui.scrollbar_drag.active_id() {
            apply_scrollbar_offset(id, new_offset, ui);
        }
        return;
    }

    if ui.item_drag.is_engaged() {
        drag_drop::handle_item_drag(col, row, app, ui);
        return;
    }

    let Some(pane) = ui.drag_selection.pane() else {
        return;
    };
    let pos = Position::new(col, row);
    let scroll = ui.selection_scroll(pane);
    let _ = ui.drag_selection.on_drag_at(pos, scroll);
    let delta = ui.drag_selection.edge_scroll_delta(row);
    let focus = ui.selection_focus(pane);
    let db_canvas = focus == Some(Focus::Canvas) && app.active_view == CanvasView::Database;
    if delta != 0 && focus.is_some() && !db_canvas {
        handle_mouse_scroll(delta as i16, pane.x, pane.y, app, ui);
        let scroll = ui.selection_scroll(pane);
        let _ = ui.drag_selection.on_drag_at(pos, scroll);
    }
}

pub(super) fn handle_mouse_up(col: u16, row: u16, app: &mut AppState, ui: &mut UiState) -> bool {
    if let Some(id) = ui.divider_drag.active_id() {
        if let Some(final_w) = ui.divider_drag.end() {
            match id {
                DividerId::Sidebar => ui.sidebar_width_override = Some(final_w),
                DividerId::Comments => ui.comments_width_override = Some(final_w),
            }
        }
        return false;
    }

    if ui.scrollbar_drag.end().is_some() {
        return false;
    }

    if ui.item_drag.is_engaged() {
        return drag_drop::handle_item_drop(col, row, app, ui);
    }

    // Commit the drag into a persistent `Selected` highlight; copying is explicit (Ctrl+C / y).
    if let Some(pane) = ui.drag_selection.pane() {
        let scroll = ui.selection_scroll(pane);
        let _ = ui.drag_selection.on_up_at(Position::new(col, row), scroll);
    }
    false
}

fn apply_scrollbar_offset(id: ScrollId, new_offset: usize, ui: &mut UiState) {
    match id {
        ScrollId::Sidebar => {
            ui.sidebar_scroll = new_offset;
            ui.sidebar_follow_selected = false;
        }
        ScrollId::Canvas => {
            ui.canvas_follow_selected = false;
            ui.canvas_scroll = new_offset.min(u16::MAX as usize) as u16;
        }
        ScrollId::InlineEditor => {
            if let Some(ed) = ui.inline_editor.as_mut() {
                ed.follow_cursor = false;
                ed.scroll_y = new_offset.min(u16::MAX as usize) as u16;
            }
        }
        ScrollId::ImagePreview => {
            if let Some(Overlay::ImagePreview(ov)) = ui.overlays.last_mut() {
                ov.scroll_y = new_offset.min(u16::MAX as usize) as u16;
            }
        }
    }
}

pub(super) fn handle_scrollbar_click(
    id: ScrollId,
    geom: ScrollbarGeom,
    row: u16,
    ui: &mut UiState,
) {
    if let Some(next_offset) = ui.scrollbar_drag.handle_click(id, geom, row) {
        apply_scrollbar_offset(id, next_offset, ui);
    }
}

pub(super) fn begin_selection(ui: &mut UiState, focus: Focus, pos: Position) {
    if let Some(pane) = pane_selection_rect(ui, focus) {
        let scroll = ui.selection_scroll(pane);
        ui.drag_selection.on_down_at(pane, pos, scroll);
    }
}

pub(super) fn pane_selection_rect(ui: &UiState, focus: Focus) -> Option<Rect> {
    let mut rect = ui.hitmap.region_of(HitTarget::Pane(focus))?;
    if rect.width > 1 {
        let right_edge = rect.right().saturating_sub(1);
        if matches!(
            ui.hitmap.hit(rect.y, right_edge),
            Some(HitTarget::Scrollbar { .. })
        ) {
            rect.width = rect.width.saturating_sub(1);
        }
    }
    Some(rect)
}

pub(super) fn dismiss_top_overlay(app: &mut AppState, ui: &mut UiState) -> bool {
    let popped = ui.overlays.pop();
    ui.drag_selection.clear();
    ui.item_drag.cancel();
    ui.scrollbar_drag.cancel();
    if let Some(Overlay::ThemePicker(picker)) = popped {
        ui.theme_picker_hover = None;
        let fallback = picker.original_entry().map(|e| Box::new(e.tokens.clone()));
        return dispatch(Action::RevertTheme(fallback), app, ui);
    }
    ui.active_pixel_graphic = None;
    ui.pending_pixel_graphics.clear();
    if matches!(
        popped,
        Some(Overlay::ImagePreview(_) | Overlay::HtmlPreview(_))
    ) {
        ui.bump_preview_request_seq();
    }
    false
}

pub(super) fn handle_mouse_scroll(
    delta: i16,
    column: u16,
    row: u16,
    app: &mut AppState,
    ui: &mut UiState,
) {
    if delta == 0 {
        return;
    }
    let pos = Position::new(column, row);
    let hit = ui.hitmap.hit(row, column);
    let target_pane = match hit {
        Some(HitTarget::SidebarRow(_))
        | Some(HitTarget::SidebarToggle(_))
        | Some(HitTarget::SidebarWorkspaceRoot)
        | Some(HitTarget::Scrollbar {
            id: ScrollId::Sidebar,
            ..
        })
        | Some(HitTarget::Pane(Focus::Sidebar)) => Focus::Sidebar,
        Some(HitTarget::Pane(Focus::Comments)) if ui.comments_drawer_open => Focus::Comments,
        Some(HitTarget::CanvasBlock(_))
        | Some(HitTarget::InlineEditorBody)
        | Some(HitTarget::TodoToggle(_))
        | Some(HitTarget::ToggleBlock(_))
        | Some(HitTarget::ChildCard(_))
        | Some(HitTarget::MediaChip(_))
        | Some(HitTarget::NotionButton(_))
        | Some(HitTarget::CodeHtmlPreview(_))
        | Some(HitTarget::DbViewTab(_))
        | Some(HitTarget::DbRow(_))
        | Some(HitTarget::DbBoardColumn(_))
        | Some(HitTarget::DbBoardCard { .. })
        | Some(HitTarget::Scrollbar {
            id: ScrollId::Canvas | ScrollId::InlineEditor,
            ..
        })
        | Some(HitTarget::Pane(Focus::Canvas)) => Focus::Canvas,
        _ => {
            if ui.comments_drawer_open
                && ui
                    .hitmap
                    .region_of(HitTarget::Pane(Focus::Comments))
                    .is_some_and(|r| r.contains(pos))
            {
                Focus::Comments
            } else if ui
                .hitmap
                .region_of(HitTarget::Pane(Focus::Sidebar))
                .is_some_and(|r| r.contains(pos))
            {
                Focus::Sidebar
            } else if ui
                .hitmap
                .region_of(HitTarget::Pane(Focus::Canvas))
                .is_some_and(|r| r.contains(pos))
            {
                Focus::Canvas
            } else {
                match ui.focus {
                    Focus::Comments if ui.comments_drawer_open => Focus::Comments,
                    Focus::Sidebar => Focus::Sidebar,
                    _ => Focus::Canvas,
                }
            }
        }
    };

    match target_pane {
        Focus::Sidebar => {
            if let Some(pane) = ui.hitmap.region_of(HitTarget::Pane(Focus::Sidebar)) {
                let max_offset = app
                    .sidebar_items_cached(ui)
                    .len()
                    .saturating_sub(pane.height.into());
                ui.sidebar_scroll = ui
                    .sidebar_scroll
                    .saturating_add_signed(delta.into())
                    .min(max_offset);
                ui.sidebar_follow_selected = false;
            }
        }
        Focus::Comments => {
            let mag = delta.unsigned_abs();
            if delta < 0 {
                ui.comments_scroll = ui.comments_scroll.saturating_sub(mag);
            } else {
                ui.comments_scroll = ui.comments_scroll.saturating_add(mag);
            }
        }
        Focus::Canvas | Focus::Overlay => match app.active_view {
            CanvasView::Page => {
                if let Some(ed) = ui.inline_editor.as_mut() {
                    ed.follow_cursor = false;
                    let mag = delta.unsigned_abs();
                    if delta < 0 {
                        ed.scroll_y = ed.scroll_y.saturating_sub(mag);
                    } else {
                        ed.scroll_y = ed.scroll_y.saturating_add(mag);
                    }
                } else {
                    ui.canvas_follow_selected = false;
                    let mag = delta.unsigned_abs();
                    if delta < 0 {
                        ui.canvas_scroll = ui.canvas_scroll.saturating_sub(mag);
                    } else {
                        ui.canvas_scroll = ui.canvas_scroll.saturating_add(mag);
                    }
                }
            }
            CanvasView::Database => match ui.db_view_mode {
                DatabaseViewMode::Table | DatabaseViewMode::List => {
                    let len = app.filtered_sorted_db_row_refs(ui).len();
                    let max_idx = len.saturating_sub(1);
                    let steps = delta.unsigned_abs() as usize;
                    if delta < 0 {
                        ui.db_selected_row = ui.db_selected_row.saturating_sub(steps);
                    } else {
                        ui.db_selected_row = ui.db_selected_row.saturating_add(steps).min(max_idx);
                    }
                }
                DatabaseViewMode::Board => {
                    let cols = app.build_board_columns(ui);
                    let hovered_col = match hit {
                        Some(HitTarget::DbBoardCard { col, .. })
                        | Some(HitTarget::DbBoardColumn(col)) => Some(col),
                        _ => None,
                    };
                    if let Some(col_idx) = hovered_col {
                        if col_idx < cols.len() && ui.db_board_col != col_idx {
                            ui.db_board_col = col_idx;
                            ui.db_board_row = 0;
                        }
                    }
                    if !cols.is_empty() {
                        ui.db_board_col = ui.db_board_col.min(cols.len() - 1);
                    }
                    if let Some(col) = cols.get(ui.db_board_col) {
                        let max_row = col.cards.len().saturating_sub(1);
                        let cur = ui.db_board_row.min(max_row);
                        if delta < 0 {
                            ui.db_board_row = cur.saturating_sub(1);
                        } else {
                            ui.db_board_row = cur.saturating_add(1).min(max_row);
                        }
                    }
                }
            },
        },
    }
}
