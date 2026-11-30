//! Hit-tested mouse click dispatch for overlays, panes, canvas blocks, databases, and buttons.

use ratatui::layout::{Position, Rect};

use crate::{
    models::{spans_plain_text, NotionBlockKind},
    ui::{
        action::{dispatch, find_media_index_for_block, Action},
        app::{is_block_inline_editable, AppState, BlockCursorInit, Focus, NarrowPane, UiState},
        chrome::{is_html_or_xml_ref, is_markdown_file_ref, is_previewable_markup_ref},
        hitmap::{ButtonId, DividerId, HitTarget},
        overlays::{image_preview::ImagePreviewOverlay, Overlay, OverlayKind, OverlayOutcome},
    },
};

use super::{dismiss_top_overlay, handle_scrollbar_click, pane_selection_rect};

pub(in crate::ui::action) fn handle_mouse_click(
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
