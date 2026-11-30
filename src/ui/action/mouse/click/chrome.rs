//! Pane dividers, sidebar rows/toggles, database rows/board cards, and toolbar button clicks.

use ratatui::layout::Position;

use crate::ui::{
    action::{dispatch, Action},
    app::{AppState, Focus, NarrowPane, NotionDragPayload, UiState},
    hitmap::{ButtonId, DividerId, HitTarget},
    overlays::OverlayKind,
};

use super::super::pane_selection_rect;

pub(super) fn handle_pane_divider_click(id: DividerId, col: u16, ui: &mut UiState) {
    let current_w = match id {
        DividerId::Sidebar => ui
            .hitmap
            .region_of(HitTarget::Pane(Focus::Sidebar))
            .map(|r| r.width)
            .unwrap_or_else(|| {
                ui.sidebar_width_override
                    .unwrap_or(if ui.term_width >= 120 { 28 } else { 24 })
            }),
        DividerId::Comments => ui
            .hitmap
            .region_of(HitTarget::Pane(Focus::Comments))
            .map(|r| r.width)
            .unwrap_or_else(|| ui.comments_width_override.unwrap_or(34)),
    };
    ui.divider_drag.start(id, col, current_w);
}

pub(super) fn handle_pane_click(
    focus: Focus,
    click_pos: Position,
    app: &mut AppState,
    ui: &mut UiState,
) {
    if let Some(pane_rect) = pane_selection_rect(ui, focus) {
        ui.drag_selection.on_down(pane_rect, click_pos);
    }
    if focus != Focus::Canvas && ui.block_editor.is_some() {
        app.commit_and_sync_block_editor(ui, true);
    }
    if focus != Focus::Overlay && (focus != Focus::Comments || ui.comments_drawer_open) {
        ui.focus = focus;
    }
}

pub(super) fn handle_sidebar_row_click(
    idx: usize,
    click_pos: Position,
    alt_held: bool,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
    let kind = ui.mouse_clicks.record(click_pos);
    ui.focus = Focus::Sidebar;
    ui.sidebar_selected = idx;

    if alt_held {
        if let Some(pane_rect) = pane_selection_rect(ui, Focus::Sidebar) {
            ui.drag_selection.on_down(pane_rect, click_pos);
        }
        return false;
    }

    let items = app.sidebar_items_cached(ui);
    if let Some(item) = items.get(idx) {
        if kind.is_double() && item.collapsible {
            if !ui.collapsed_nodes.remove(&item.id) {
                ui.collapsed_nodes.insert(item.id.clone());
            }
            ui.collapsed_gen = ui.collapsed_gen.wrapping_add(1);
            return dispatch(Action::Activate, app, ui);
        }

        let is_movable_page = !item.is_section_header
            && !item.is_database
            && !item.archived
            && app
                .pages
                .iter()
                .find(|p| p.id == item.id)
                .is_some_and(|p| p.parent_type != "database_id");
        if is_movable_page {
            let current_parent_id = app.effective_parent_page_id(&item.id);
            ui.item_drag.begin_pending(
                NotionDragPayload::SidebarPage {
                    page_id: item.id.clone(),
                    title: item.label.clone(),
                    current_parent_id,
                },
                item.label.clone(),
                click_pos,
            );
            return false;
        }
    }

    if let Some(pane_rect) = pane_selection_rect(ui, Focus::Sidebar) {
        ui.drag_selection.on_down(pane_rect, click_pos);
    }
    dispatch(Action::Activate, app, ui)
}

pub(super) fn handle_sidebar_toggle_click(idx: usize, app: &mut AppState, ui: &mut UiState) {
    ui.focus = Focus::Sidebar;
    let items = app.sidebar_items_cached(ui);
    if let Some(item) = items.get(idx) {
        ui.sidebar_selected = idx;
        if item.collapsible {
            if !ui.collapsed_nodes.remove(&item.id) {
                ui.collapsed_nodes.insert(item.id.clone());
            }
            ui.collapsed_gen = ui.collapsed_gen.wrapping_add(1);
        }
    }
}

pub(super) fn handle_db_row_click(
    idx: usize,
    click_pos: Position,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
    let kind = ui.mouse_clicks.record(click_pos);
    if let Some(pane_rect) = pane_selection_rect(ui, Focus::Canvas) {
        ui.drag_selection.on_down(pane_rect, click_pos);
    }
    ui.focus = Focus::Canvas;
    ui.db_selected_row = idx;
    if kind.is_double() {
        ui.drag_selection.clear();
        return dispatch(Action::Activate, app, ui);
    }
    false
}

pub(super) fn handle_db_board_column_click(
    col_idx: usize,
    click_pos: Position,
    app: &mut AppState,
    ui: &mut UiState,
) {
    if let Some(pane_rect) = pane_selection_rect(ui, Focus::Canvas) {
        ui.drag_selection.on_down(pane_rect, click_pos);
    }
    ui.focus = Focus::Canvas;
    ui.db_board_col = col_idx;
    ui.db_board_row = 0;
    app.clamp_db_selection(ui);
}

pub(super) fn handle_db_board_card_click(
    col_idx: usize,
    row_idx: usize,
    click_pos: Position,
    alt_held: bool,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
    let kind = ui.mouse_clicks.record(click_pos);
    ui.focus = Focus::Canvas;
    ui.db_board_col = col_idx;
    ui.db_board_row = row_idx;

    if alt_held {
        if let Some(pane_rect) = pane_selection_rect(ui, Focus::Canvas) {
            ui.drag_selection.on_down(pane_rect, click_pos);
        }
        if kind.is_double() {
            ui.drag_selection.clear();
            return dispatch(Action::Activate, app, ui);
        }
        return false;
    }

    if kind.is_double() {
        ui.item_drag.cancel();
        ui.drag_selection.clear();
        return dispatch(Action::Activate, app, ui);
    }

    let cols = app.build_board_columns(ui);
    if let Some(card) = cols.get(col_idx).and_then(|col| col.cards.get(row_idx)) {
        ui.item_drag.begin_pending(
            NotionDragPayload::BoardCard {
                col: col_idx,
                row: row_idx,
                page_id: card.id.clone(),
                title: card.display_title().to_string(),
            },
            card.display_title().to_string(),
            click_pos,
        );
    }
    false
}

pub(super) fn handle_button_click(btn: ButtonId, app: &mut AppState, ui: &mut UiState) -> bool {
    match btn {
        ButtonId::WorkspaceSwitcher => {
            dispatch(Action::OpenOverlay(OverlayKind::WorkspaceSwitcher), app, ui)
        }
        ButtonId::ToggleWidth => dispatch(Action::TogglePageWidth, app, ui),
        ButtonId::SyncNow => dispatch(Action::RefreshAll, app, ui),
        ButtonId::Help => dispatch(Action::OpenOverlay(OverlayKind::Help), app, ui),
        ButtonId::Settings => dispatch(Action::OpenOverlay(OverlayKind::Settings), app, ui),
        ButtonId::Search => dispatch(Action::OpenSearch, app, ui),
        ButtonId::CommandPalette => {
            dispatch(Action::OpenOverlay(OverlayKind::CommandPalette), app, ui)
        }
        ButtonId::ToggleSidebar => dispatch(Action::ToggleSidebar, app, ui),
        ButtonId::ToggleFavorite => dispatch(Action::ToggleFavorite, app, ui),
        ButtonId::ToggleComments => dispatch(Action::ToggleCommentsDrawer, app, ui),
        ButtonId::QuickAppend => dispatch(Action::OpenQuickAppend, app, ui),
        ButtonId::NewChildPage | ButtonId::DbNewItem => dispatch(Action::OpenNewPageModal, app, ui),
        ButtonId::EditPage => dispatch(Action::OpenPageEditor, app, ui),
        ButtonId::EditExternal => dispatch(Action::RequestExternalEditor, app, ui),
        ButtonId::ToggleEditorMode => dispatch(Action::ToggleEditorMode, app, ui),
        ButtonId::FinishInlineEdit => dispatch(Action::FinishInlineEdit, app, ui),
        ButtonId::SaveInlineEdit => dispatch(Action::SaveInlineEdit, app, ui),
        ButtonId::OpenWeb => dispatch(Action::OpenActiveInBrowser, app, ui),
        ButtonId::LinkExtractor => dispatch(Action::OpenLinkExtractor, app, ui),
        ButtonId::ToggleHrefs => dispatch(Action::ToggleShowLinkUrls, app, ui),
        ButtonId::ImagePreview => dispatch(Action::OpenImagePreview, app, ui),
        ButtonId::Attachments => dispatch(Action::OpenOverlay(OverlayKind::Attachments), app, ui),
        ButtonId::DbFilter => dispatch(Action::OpenDbFilter, app, ui),
        ButtonId::DbSort => dispatch(Action::CycleDbSort, app, ui),
        ButtonId::NarrowSidebar => {
            ui.narrow_pane = NarrowPane::Sidebar;
            ui.focus = Focus::Sidebar;
            app.snap_sidebar_selection(ui);
            false
        }
        ButtonId::NarrowCanvas => {
            ui.narrow_pane = NarrowPane::Canvas;
            ui.focus = Focus::Canvas;
            false
        }
        ButtonId::ToggleMouseCapture => dispatch(Action::ToggleMouseCapture, app, ui),
        ButtonId::ToggleZoom => dispatch(Action::ToggleZoom, app, ui),
        ButtonId::ConfirmOk
        | ButtonId::ConfirmCancel
        | ButtonId::HtmlToggleMode
        | ButtonId::HtmlServeBrowser
        | ButtonId::ImagePrev
        | ButtonId::ImageNext
        | ButtonId::ImageZoomOut
        | ButtonId::ImageZoomIn
        | ButtonId::ImageZoomReset
        | ButtonId::ImageProtocol => false,
    }
}
