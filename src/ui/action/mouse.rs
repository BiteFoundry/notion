//! Mouse scroll routing, hover coalescing, drag-selection/OSC 52, pane-divider/scrollbar drag,
//! timed multi-click, and hit-tested click handling for the Notion TUI.

use bitefoundry_tui_mouse::{
    encode_osc52, encode_osc52_tmux, extract_selection_text, ScrollbarAction, ScrollbarGeom,
};
use ratatui::layout::{Position, Rect};

use crate::{
    models::{spans_plain_text, DatabaseViewMode, NotionBlockKind},
    ui::{
        app::{
            is_block_inline_editable, AppState, BlockCursorInit, CanvasView, Focus, NarrowPane,
            UiState,
        },
        chrome::{is_html_or_xml_ref, is_markdown_file_ref, is_previewable_markup_ref},
        hitmap::{ButtonId, DividerId, HitTarget, ScrollId},
        overlays::{image_preview::ImagePreviewOverlay, Overlay, OverlayKind, OverlayOutcome},
    },
};

use super::{dispatch, find_media_index_for_block, step_sidebar_selection, Action};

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
            apply_scrollbar_offset(id, new_offset, app, ui);
        }
        return;
    }

    let _ = ui.drag_selection.on_drag(Position::new(col, row));
}

pub(super) fn handle_mouse_up(col: u16, row: u16, _app: &mut AppState, ui: &mut UiState) {
    if let Some(id) = ui.divider_drag.active_id() {
        if let Some(final_w) = ui.divider_drag.end() {
            match id {
                DividerId::Sidebar => ui.sidebar_width_override = Some(final_w),
                DividerId::Comments => ui.comments_width_override = Some(final_w),
            }
        }
        return;
    }

    if ui.scrollbar_drag.end().is_some() {
        return;
    }

    if let Some((pane, anchor, cursor)) = ui.drag_selection.on_up(Position::new(col, row)) {
        if let Some(buf) = ui.last_frame_buf.as_ref() {
            let text = extract_selection_text(buf, pane, anchor, cursor);
            if !text.is_empty() {
                copy_selection_to_clipboard_and_osc52(&text, ui);
            }
        }
    }
}

fn copy_selection_to_clipboard_and_osc52(text: &str, ui: &mut UiState) {
    #[cfg(not(test))]
    {
        let _ = arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.to_string()));
    }
    let seq = if std::env::var_os("TMUX").is_some() {
        encode_osc52_tmux(text)
    } else {
        encode_osc52(text)
    };
    ui.pending_osc52 = Some(seq);
    let chars = text.chars().count();
    ui.success(format!("Copied selection ({chars} chars)"));
}

fn apply_scrollbar_offset(id: ScrollId, new_offset: usize, app: &AppState, ui: &mut UiState) {
    match id {
        ScrollId::Sidebar => {
            let items = app.sidebar_items_cached(ui);
            if !items.is_empty() {
                let target = new_offset.min(items.len().saturating_sub(1));
                ui.sidebar_selected = step_sidebar_selection(&items, target, 0);
            }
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

fn handle_scrollbar_click(
    id: ScrollId,
    geom: ScrollbarGeom,
    row: u16,
    app: &AppState,
    ui: &mut UiState,
) {
    match geom.click_action(row) {
        ScrollbarAction::ThumbGrab { grab_offset } => {
            ui.scrollbar_drag.start(id, geom, grab_offset);
        }
        ScrollbarAction::PageUp => {
            let next = geom.scroll_offset.saturating_sub(geom.page_step());
            apply_scrollbar_offset(id, next, app, ui);
        }
        ScrollbarAction::PageDown => {
            let next = (geom.scroll_offset + geom.page_step()).min(geom.max_scroll());
            apply_scrollbar_offset(id, next, app, ui);
        }
        ScrollbarAction::JumpTo(offset) => {
            apply_scrollbar_offset(id, offset, app, ui);
        }
    }
}

fn pane_selection_rect(ui: &UiState, focus: Focus) -> Option<Rect> {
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

fn dismiss_top_overlay(app: &mut AppState, ui: &mut UiState) -> bool {
    let popped = ui.overlays.pop();
    ui.drag_selection.clear();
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
            let items = app.build_sidebar_items(ui);
            ui.sidebar_selected = step_sidebar_selection(&items, ui.sidebar_selected, delta);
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
                    let len = app.filtered_sorted_db_rows(ui).len();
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

pub(super) fn handle_mouse_click(
    target: HitTarget,
    col: u16,
    row: u16,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
    ui.drag_selection.clear();
    let click_pos = Position::new(col, row);

    if !ui.overlays.is_empty() {
        match target {
            HitTarget::OverlayBackdrop => return dismiss_top_overlay(app, ui),
            HitTarget::ThemePickerFilter => {
                if let Some(Overlay::ThemePicker(picker)) = ui.overlays.last_mut() {
                    picker.filter_active = true;
                }
                return false;
            }
            HitTarget::ThemePickerRow(idx) => {
                let kind = ui.mouse_clicks.record(click_pos);
                if let Some(Overlay::ThemePicker(picker)) = ui.overlays.last_mut() {
                    if picker.selected == idx || kind.is_double() {
                        let _ = picker.select_filtered(idx);
                        let next_action = if let Some(entry) = picker.confirm() {
                            Action::ApplyTheme {
                                id: entry.id.clone(),
                                label: entry.label.clone(),
                                tokens: Box::new(entry.tokens.clone()),
                            }
                        } else {
                            let fallback =
                                picker.original_entry().map(|e| Box::new(e.tokens.clone()));
                            Action::RevertTheme(fallback)
                        };
                        ui.overlays.pop();
                        ui.theme_picker_hover = None;
                        return dispatch(next_action, app, ui);
                    }
                    if let Some(entry) = picker.select_filtered(idx) {
                        let tokens = Box::new(entry.tokens.clone());
                        return dispatch(Action::PreviewTheme(tokens), app, ui);
                    }
                }
                return false;
            }
            HitTarget::Scrollbar { id, geom } => {
                handle_scrollbar_click(id, geom, row, app, ui);
                return false;
            }
            HitTarget::OverlayBody => {
                let outcome = match ui.overlays.last_mut() {
                    Some(Overlay::HtmlPreview(ov)) => ov.handle_click(col, row),
                    _ => {
                        if let Some(body_rect) = ui.hitmap.region_of(HitTarget::OverlayBody) {
                            let inner = Rect::new(
                                body_rect.x.saturating_add(1),
                                body_rect.y.saturating_add(1),
                                body_rect.width.saturating_sub(2),
                                body_rect.height.saturating_sub(2),
                            );
                            if inner.width > 0 && inner.height > 0 {
                                ui.drag_selection.on_down(inner, click_pos);
                            }
                        }
                        return false;
                    }
                };
                match outcome {
                    OverlayOutcome::Handled => return false,
                    OverlayOutcome::NotHandled => {
                        if let Some(body_rect) = ui.hitmap.region_of(HitTarget::OverlayBody) {
                            let inner = Rect::new(
                                body_rect.x.saturating_add(1),
                                body_rect.y.saturating_add(1),
                                body_rect.width.saturating_sub(2),
                                body_rect.height.saturating_sub(2),
                            );
                            if inner.width > 0 && inner.height > 0 {
                                ui.drag_selection.on_down(inner, click_pos);
                            }
                        }
                        return false;
                    }
                    OverlayOutcome::Close => {
                        let popped = ui.overlays.pop();
                        ui.active_pixel_graphic = None;
                        ui.pending_pixel_graphics.clear();
                        if matches!(
                            popped,
                            Some(Overlay::ImagePreview(_) | Overlay::HtmlPreview(_))
                        ) {
                            ui.bump_preview_request_seq();
                        }
                        return false;
                    }
                    OverlayOutcome::Dispatch(next) => return dispatch(next, app, ui),
                    OverlayOutcome::CloseAndDispatch(next) => {
                        let popped = ui.overlays.pop();
                        ui.active_pixel_graphic = None;
                        ui.pending_pixel_graphics.clear();
                        if matches!(
                            popped,
                            Some(Overlay::ImagePreview(_) | Overlay::HtmlPreview(_))
                        ) {
                            ui.bump_preview_request_seq();
                        }
                        return dispatch(next, app, ui);
                    }
                }
            }
            HitTarget::OverlayItem { index } => {
                if let Some(top) = ui.overlays.last_mut() {
                    top.select(index);
                }
                return dispatch(Action::Activate, app, ui);
            }
            HitTarget::Button(ButtonId::ConfirmOk) => {
                return dispatch(Action::Input('Y'), app, ui);
            }
            HitTarget::Button(ButtonId::ConfirmCancel) => {
                return dispatch(Action::CloseOverlay, app, ui);
            }
            HitTarget::Button(ButtonId::HtmlToggleMode) => {
                if let Some(Overlay::HtmlPreview(ov)) = ui.overlays.last_mut() {
                    ov.toggle_raw_mode();
                }
                return false;
            }
            HitTarget::Button(ButtonId::HtmlServeBrowser) => {
                if matches!(ui.overlays.last(), Some(Overlay::HtmlPreview(_))) {
                    return dispatch(Action::ServeActiveHtml, app, ui);
                }
                return dismiss_top_overlay(app, ui);
            }
            HitTarget::Button(ButtonId::ImagePrev) => {
                if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                    return dispatch(Action::CursorLeft, app, ui);
                }
                return dismiss_top_overlay(app, ui);
            }
            HitTarget::Button(ButtonId::ImageNext) => {
                if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                    return dispatch(Action::CursorRight, app, ui);
                }
                return dismiss_top_overlay(app, ui);
            }
            HitTarget::Button(ButtonId::ImageZoomOut) => {
                if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                    return dispatch(Action::Input('-'), app, ui);
                }
                return dismiss_top_overlay(app, ui);
            }
            HitTarget::Button(ButtonId::ImageZoomIn) => {
                if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                    return dispatch(Action::Input('+'), app, ui);
                }
                return dismiss_top_overlay(app, ui);
            }
            HitTarget::Button(ButtonId::ImageZoomReset) => {
                if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                    return dispatch(Action::Input('0'), app, ui);
                }
                return dismiss_top_overlay(app, ui);
            }
            HitTarget::Button(ButtonId::ImageProtocol) => {
                if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
                    return dispatch(Action::Input('p'), app, ui);
                }
                return dismiss_top_overlay(app, ui);
            }
            _ => return dismiss_top_overlay(app, ui),
        }
    }

    match target {
        HitTarget::PaneDivider(id) => {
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
        HitTarget::Scrollbar { id, geom } => {
            handle_scrollbar_click(id, geom, row, app, ui);
        }
        HitTarget::Pane(focus) => {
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
        HitTarget::SidebarRow(idx) => {
            let kind = ui.mouse_clicks.record(click_pos);
            if let Some(pane_rect) = pane_selection_rect(ui, Focus::Sidebar) {
                ui.drag_selection.on_down(pane_rect, click_pos);
            }
            ui.focus = Focus::Sidebar;
            ui.sidebar_selected = idx;
            if kind.is_double() {
                let items = app.sidebar_items_cached(ui);
                if let Some(item) = items.get(idx) {
                    if item.collapsible {
                        if !ui.collapsed_nodes.remove(&item.id) {
                            ui.collapsed_nodes.insert(item.id.clone());
                        }
                        ui.collapsed_gen = ui.collapsed_gen.wrapping_add(1);
                    }
                }
            }
            return dispatch(Action::Activate, app, ui);
        }
        HitTarget::SidebarToggle(idx) => {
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
        HitTarget::BreadcrumbSegment(idx) => {
            return dispatch(Action::NavigateBreadcrumb(idx), app, ui);
        }
        HitTarget::CanvasBlock(idx) => {
            let kind = ui.mouse_clicks.record(click_pos);
            if let Some(pane_rect) = pane_selection_rect(ui, Focus::Canvas) {
                ui.drag_selection.on_down(pane_rect, click_pos);
            }
            ui.focus = Focus::Canvas;
            ui.selected_block = idx;
            let visible = app.visible_blocks(ui);
            let already_editing_this = visible.get(idx).is_some_and(|vb| {
                ui.block_editor
                    .as_ref()
                    .is_some_and(|b| b.block_id == vb.block.id)
            });
            if !already_editing_this {
                if let Some(url) = ui
                    .canvas_link_hits
                    .iter()
                    .find(|h| h.rect.contains(click_pos))
                    .map(|h| h.url.clone())
                {
                    if ui.block_editor.is_some() {
                        app.commit_and_sync_block_editor(ui, true);
                    }
                    ui.drag_selection.clear();
                    return dispatch(Action::OpenUrl(url), app, ui);
                }
            }
            if visible
                .get(idx)
                .is_some_and(|vb| is_block_inline_editable(&vb.block.kind))
            {
                app.open_block_editor(ui, idx, BlockCursorInit::ScreenPos { col, row });
                if let Some(bed) = ui.block_editor.as_mut() {
                    if kind.is_triple() {
                        bed.composer.select_line_at_cursor();
                    } else if kind.is_double() {
                        bed.composer.select_word_at_cursor();
                    }
                }
            } else {
                if ui.block_editor.is_some() {
                    app.commit_and_sync_block_editor(ui, true);
                }
                if kind.is_double() {
                    return dispatch(Action::ToggleActiveBlock, app, ui);
                }
            }
        }
        HitTarget::InlineEditorBody => {
            let kind = ui.mouse_clicks.record(click_pos);
            if let Some(pane_rect) = pane_selection_rect(ui, Focus::Canvas) {
                ui.drag_selection.on_down(pane_rect, click_pos);
            }
            ui.focus = Focus::Canvas;
            if let Some(ed) = ui.inline_editor.as_mut() {
                ed.place_cursor_at_screen_pos(col, row);
                if kind.is_triple() {
                    ed.composer.select_line_at_cursor();
                } else if kind.is_double() {
                    ed.composer.select_word_at_cursor();
                }
            }
        }
        HitTarget::TodoToggle(idx) | HitTarget::ToggleBlock(idx) => {
            if let Some(pane_rect) = pane_selection_rect(ui, Focus::Canvas) {
                ui.drag_selection.on_down(pane_rect, click_pos);
            }
            ui.focus = Focus::Canvas;
            ui.selected_block = idx;
            let clicked_text_region = ui
                .canvas_block_layouts
                .iter()
                .find(|l| l.visible_idx == idx)
                .is_some_and(|lay| row > lay.first_screen_row || col >= lay.first_text_x);
            if clicked_text_region {
                let kind = ui.mouse_clicks.record(click_pos);
                let visible = app.visible_blocks(ui);
                let already_editing_this = visible.get(idx).is_some_and(|vb| {
                    ui.block_editor
                        .as_ref()
                        .is_some_and(|b| b.block_id == vb.block.id)
                });
                if !already_editing_this {
                    if let Some(url) = ui
                        .canvas_link_hits
                        .iter()
                        .find(|h| h.rect.contains(click_pos))
                        .map(|h| h.url.clone())
                    {
                        if ui.block_editor.is_some() {
                            app.commit_and_sync_block_editor(ui, true);
                        }
                        ui.drag_selection.clear();
                        return dispatch(Action::OpenUrl(url), app, ui);
                    }
                }
                if visible
                    .get(idx)
                    .is_some_and(|vb| is_block_inline_editable(&vb.block.kind))
                {
                    app.open_block_editor(ui, idx, BlockCursorInit::ScreenPos { col, row });
                    if let Some(bed) = ui.block_editor.as_mut() {
                        if kind.is_triple() {
                            bed.composer.select_line_at_cursor();
                        } else if kind.is_double() {
                            bed.composer.select_word_at_cursor();
                        }
                    }
                    return false;
                }
            }
            if ui.block_editor.is_some() {
                app.commit_and_sync_block_editor(ui, true);
            }
            ui.drag_selection.clear();
            return dispatch(Action::ToggleBlockAt(idx), app, ui);
        }
        HitTarget::ChildCard(idx) => {
            if ui.block_editor.is_some() {
                app.commit_and_sync_block_editor(ui, true);
            }
            ui.focus = Focus::Canvas;
            return dispatch(Action::ActivateChildBlockAt(idx), app, ui);
        }
        HitTarget::MediaChip(idx) => {
            if ui.block_editor.is_some() {
                app.commit_and_sync_block_editor(ui, true);
            }
            ui.focus = Focus::Canvas;
            ui.selected_block = idx;
            let visible = app.visible_blocks(ui);
            if let Some(vblk) = visible.get(idx) {
                match &vblk.block.kind {
                    NotionBlockKind::Image { url, caption, .. } => {
                        let block_id = vblk.block.id.clone();
                        let url = url.clone();
                        if is_html_or_xml_ref(&url, None) {
                            let cap = spans_plain_text(caption);
                            let title = if cap.trim().is_empty() {
                                "HTML Preview".to_string()
                            } else {
                                cap
                            };
                            let pid = app.active_page_id.clone();
                            return dispatch(
                                Action::FetchHtmlPreview {
                                    title,
                                    url,
                                    block_id: (!block_id.is_empty()).then_some(block_id),
                                    page_id: pid,
                                },
                                app,
                                ui,
                            );
                        }
                        if let Some(detail) = app.active_page_detail.as_ref() {
                            let media_idx = find_media_index_for_block(detail, &block_id, &url);
                            if let Some(ov) =
                                ImagePreviewOverlay::from_notion_page(detail, media_idx)
                            {
                                ui.overlays.push(Overlay::ImagePreview(ov));
                                return dispatch(Action::LoadPreviewImage, app, ui);
                            }
                        }
                        ui.info("No images on the current page");
                        return false;
                    }
                    NotionBlockKind::Video { url, .. } | NotionBlockKind::Audio { url, .. } => {
                        let block_id = vblk.block.id.clone();
                        let u = url.clone();
                        return dispatch(
                            Action::OpenMediaUrl {
                                url: u,
                                block_id: (!block_id.is_empty()).then_some(block_id),
                                page_id: app.active_page_id.clone(),
                            },
                            app,
                            ui,
                        );
                    }
                    NotionBlockKind::Bookmark { url, .. }
                    | NotionBlockKind::Embed { url, .. }
                    | NotionBlockKind::LinkPreview { url } => {
                        let u = url.clone();
                        return dispatch(Action::OpenUrl(u), app, ui);
                    }
                    NotionBlockKind::File { url, name, .. } => {
                        let block_id = vblk.block.id.clone();
                        let u = url.clone();
                        if is_previewable_markup_ref(&u, name.as_deref()) {
                            let fallback = if is_markdown_file_ref(&u, name.as_deref()) {
                                "Markdown File"
                            } else {
                                "HTML File"
                            };
                            let title = name
                                .clone()
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or_else(|| fallback.to_string());
                            let pid = app.active_page_id.clone();
                            return dispatch(
                                Action::FetchHtmlPreview {
                                    title,
                                    url: u,
                                    block_id: (!block_id.is_empty()).then_some(block_id),
                                    page_id: pid,
                                },
                                app,
                                ui,
                            );
                        }
                        let media_idx = app
                            .active_page_detail
                            .as_ref()
                            .and_then(|d| find_media_index_for_block(d, &block_id, &u));
                        if let Some(midx) = media_idx {
                            return dispatch(Action::DownloadMedia(midx), app, ui);
                        } else if !u.trim().is_empty() {
                            return dispatch(
                                Action::OpenMediaUrl {
                                    url: u,
                                    block_id: (!block_id.is_empty()).then_some(block_id),
                                    page_id: app.active_page_id.clone(),
                                },
                                app,
                                ui,
                            );
                        }
                        return false;
                    }
                    NotionBlockKind::Pdf { url, .. } => {
                        let block_id = vblk.block.id.clone();
                        let u = url.clone();
                        let media_idx = app
                            .active_page_detail
                            .as_ref()
                            .and_then(|d| find_media_index_for_block(d, &block_id, &u));
                        if let Some(midx) = media_idx {
                            return dispatch(Action::DownloadMedia(midx), app, ui);
                        } else if !u.trim().is_empty() {
                            return dispatch(
                                Action::OpenMediaUrl {
                                    url: u,
                                    block_id: (!block_id.is_empty()).then_some(block_id),
                                    page_id: app.active_page_id.clone(),
                                },
                                app,
                                ui,
                            );
                        }
                        return false;
                    }
                    _ => {}
                }
            }
            return dispatch(Action::OpenImagePreview, app, ui);
        }
        HitTarget::NotionButton(idx) => {
            if ui.block_editor.is_some() {
                app.commit_and_sync_block_editor(ui, true);
            }
            ui.focus = Focus::Canvas;
            ui.selected_block = idx;
            return dispatch(Action::ToggleActiveBlock, app, ui);
        }
        HitTarget::CodeHtmlPreview(idx) => {
            if ui.block_editor.is_some() {
                app.commit_and_sync_block_editor(ui, true);
            }
            ui.focus = Focus::Canvas;
            ui.selected_block = idx;
            let visible = app.visible_blocks(ui);
            if let Some(vblk) = visible.get(idx) {
                if let NotionBlockKind::Code {
                    rich_text,
                    language,
                    ..
                } = &vblk.block.kind
                {
                    let html = spans_plain_text(rich_text);
                    let page_title = app
                        .active_page_detail
                        .as_ref()
                        .map(|d| d.page.display_title().to_string())
                        .unwrap_or_else(|| "Code".to_string());
                    let title = format!("{page_title} ({language})");
                    return dispatch(Action::OpenHtmlPreview { title, html }, app, ui);
                }
            }
        }
        HitTarget::DbViewTab(mode) => {
            return dispatch(Action::SetDbViewMode(mode), app, ui);
        }
        HitTarget::DbRow(idx) => {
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
        }
        HitTarget::DbBoardColumn(col_idx) => {
            if let Some(pane_rect) = pane_selection_rect(ui, Focus::Canvas) {
                ui.drag_selection.on_down(pane_rect, click_pos);
            }
            ui.focus = Focus::Canvas;
            ui.db_board_col = col_idx;
            ui.db_board_row = 0;
            app.clamp_db_selection(ui);
        }
        HitTarget::DbBoardCard { col: c, row: r } => {
            let kind = ui.mouse_clicks.record(click_pos);
            if let Some(pane_rect) = pane_selection_rect(ui, Focus::Canvas) {
                ui.drag_selection.on_down(pane_rect, click_pos);
            }
            ui.focus = Focus::Canvas;
            ui.db_board_col = c;
            ui.db_board_row = r;
            if kind.is_double() {
                ui.drag_selection.clear();
                return dispatch(Action::Activate, app, ui);
            }
        }
        HitTarget::Button(btn) => match btn {
            ButtonId::WorkspaceSwitcher => {
                return dispatch(Action::OpenOverlay(OverlayKind::WorkspaceSwitcher), app, ui);
            }
            ButtonId::ToggleWidth => return dispatch(Action::TogglePageWidth, app, ui),
            ButtonId::SyncNow => return dispatch(Action::RefreshAll, app, ui),
            ButtonId::Help => return dispatch(Action::OpenOverlay(OverlayKind::Help), app, ui),
            ButtonId::Settings => {
                return dispatch(Action::OpenOverlay(OverlayKind::Settings), app, ui);
            }
            ButtonId::Search => return dispatch(Action::OpenSearch, app, ui),
            ButtonId::CommandPalette => {
                return dispatch(Action::OpenOverlay(OverlayKind::CommandPalette), app, ui);
            }
            ButtonId::ToggleSidebar => return dispatch(Action::ToggleSidebar, app, ui),
            ButtonId::ToggleFavorite => return dispatch(Action::ToggleFavorite, app, ui),
            ButtonId::ToggleComments => return dispatch(Action::ToggleCommentsDrawer, app, ui),
            ButtonId::QuickAppend => return dispatch(Action::OpenQuickAppend, app, ui),
            ButtonId::NewChildPage | ButtonId::DbNewItem => {
                return dispatch(Action::OpenNewPageModal, app, ui);
            }
            ButtonId::EditPage => return dispatch(Action::OpenPageEditor, app, ui),
            ButtonId::EditExternal => return dispatch(Action::RequestExternalEditor, app, ui),
            ButtonId::ToggleEditorMode => return dispatch(Action::ToggleEditorMode, app, ui),
            ButtonId::FinishInlineEdit => return dispatch(Action::FinishInlineEdit, app, ui),
            ButtonId::SaveInlineEdit => return dispatch(Action::SaveInlineEdit, app, ui),
            ButtonId::OpenWeb => return dispatch(Action::OpenActiveInBrowser, app, ui),
            ButtonId::LinkExtractor => return dispatch(Action::OpenLinkExtractor, app, ui),
            ButtonId::ToggleHrefs => return dispatch(Action::ToggleShowLinkUrls, app, ui),
            ButtonId::ImagePreview => return dispatch(Action::OpenImagePreview, app, ui),
            ButtonId::Attachments => {
                return dispatch(Action::OpenOverlay(OverlayKind::Attachments), app, ui);
            }
            ButtonId::DbFilter => return dispatch(Action::OpenDbFilter, app, ui),
            ButtonId::DbSort => return dispatch(Action::CycleDbSort, app, ui),
            ButtonId::NarrowSidebar => {
                ui.narrow_pane = NarrowPane::Sidebar;
                ui.focus = Focus::Sidebar;
                app.snap_sidebar_selection(ui);
            }
            ButtonId::NarrowCanvas => {
                ui.narrow_pane = NarrowPane::Canvas;
                ui.focus = Focus::Canvas;
            }
            ButtonId::ToggleMouseCapture => {
                return dispatch(Action::ToggleMouseCapture, app, ui);
            }
            ButtonId::ToggleZoom => return dispatch(Action::ToggleZoom, app, ui),
            ButtonId::ConfirmOk
            | ButtonId::ConfirmCancel
            | ButtonId::HtmlToggleMode
            | ButtonId::HtmlServeBrowser
            | ButtonId::ImagePrev
            | ButtonId::ImageNext
            | ButtonId::ImageZoomOut
            | ButtonId::ImageZoomIn
            | ButtonId::ImageZoomReset
            | ButtonId::ImageProtocol => {}
        },
        HitTarget::OverlayBackdrop
        | HitTarget::OverlayBody
        | HitTarget::OverlayItem { .. }
        | HitTarget::ThemePickerFilter
        | HitTarget::ThemePickerRow(_) => {}
    }

    false
}
