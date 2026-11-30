//! Hit-tested mouse click dispatch for overlays, panes, canvas blocks, databases, and buttons.

mod canvas;
mod chrome;
mod overlay;

use ratatui::layout::Position;

use crate::ui::{
    action::{dispatch, Action},
    app::{AppState, Focus, UiState},
    hitmap::HitTarget,
};

use super::handle_scrollbar_click;

pub(in crate::ui::action) fn handle_mouse_click(
    target: HitTarget,
    col: u16,
    row: u16,
    alt_held: bool,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
    ui.drag_selection.clear();
    ui.item_drag.cancel();
    let click_pos = Position::new(col, row);

    if !ui.overlays.is_empty() {
        return overlay::handle_overlay_click(target, col, row, click_pos, app, ui);
    }

    match target {
        HitTarget::PaneDivider(id) => chrome::handle_pane_divider_click(id, col, ui),
        HitTarget::Scrollbar { id, geom } => handle_scrollbar_click(id, geom, row, app, ui),
        HitTarget::Pane(focus) => chrome::handle_pane_click(focus, click_pos, app, ui),
        HitTarget::SidebarWorkspaceRoot => {
            chrome::handle_pane_click(Focus::Sidebar, click_pos, app, ui);
        }
        HitTarget::SidebarRow(idx) => {
            return chrome::handle_sidebar_row_click(idx, click_pos, alt_held, app, ui);
        }
        HitTarget::SidebarToggle(idx) => chrome::handle_sidebar_toggle_click(idx, app, ui),
        HitTarget::BreadcrumbSegment(idx) => {
            return dispatch(Action::NavigateBreadcrumb(idx), app, ui);
        }
        HitTarget::CanvasBlock(idx) => {
            return canvas::handle_canvas_block_click(idx, col, row, click_pos, app, ui);
        }
        HitTarget::InlineEditorBody => canvas::handle_inline_editor_click(col, row, click_pos, ui),
        HitTarget::TodoToggle(idx) | HitTarget::ToggleBlock(idx) => {
            return canvas::handle_toggle_block_click(idx, col, row, click_pos, app, ui);
        }
        HitTarget::ChildCard(idx) => {
            if ui.block_editor.is_some() {
                app.commit_and_sync_block_editor(ui, true);
            }
            ui.focus = Focus::Canvas;
            return dispatch(Action::ActivateChildBlockAt(idx), app, ui);
        }
        HitTarget::MediaChip(idx) => return canvas::handle_media_chip_click(idx, app, ui),
        HitTarget::NotionButton(idx) => {
            if ui.block_editor.is_some() {
                app.commit_and_sync_block_editor(ui, true);
            }
            ui.focus = Focus::Canvas;
            ui.selected_block = idx;
            return dispatch(Action::ToggleActiveBlock, app, ui);
        }
        HitTarget::CodeHtmlPreview(idx) => {
            return canvas::handle_code_html_preview_click(idx, app, ui);
        }
        HitTarget::DbViewTab(mode) => return dispatch(Action::SetDbViewMode(mode), app, ui),
        HitTarget::DbRow(idx) => return chrome::handle_db_row_click(idx, click_pos, app, ui),
        HitTarget::DbBoardColumn(col_idx) => {
            chrome::handle_db_board_column_click(col_idx, click_pos, app, ui);
        }
        HitTarget::DbBoardCard { col: c, row: r } => {
            return chrome::handle_db_board_card_click(c, r, click_pos, alt_held, app, ui);
        }
        HitTarget::Button(btn) => return chrome::handle_button_click(btn, app, ui),
        HitTarget::OverlayBackdrop
        | HitTarget::OverlayBody
        | HitTarget::OverlayItem { .. }
        | HitTarget::ThemePickerFilter
        | HitTarget::ThemePickerRow(_) => {}
    }

    false
}
