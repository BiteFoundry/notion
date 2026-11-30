//! Page canvas block, inline editor, toggle, media chip, and code HTML preview click handlers.

use ratatui::layout::Position;

use crate::{
    models::{spans_plain_text, NotionBlockKind},
    ui::{
        action::{dispatch, find_media_index_for_block, Action},
        app::{is_block_inline_editable, AppState, BlockCursorInit, Focus, UiState},
        chrome::{is_html_or_xml_ref, is_markdown_file_ref, is_previewable_markup_ref},
        overlays::{image_preview::ImagePreviewOverlay, Overlay},
    },
};

use super::super::pane_selection_rect;

pub(super) fn handle_canvas_block_click(
    idx: usize,
    col: u16,
    row: u16,
    click_pos: Position,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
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
    false
}

pub(super) fn handle_inline_editor_click(
    col: u16,
    row: u16,
    click_pos: Position,
    ui: &mut UiState,
) {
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

pub(super) fn handle_toggle_block_click(
    idx: usize,
    col: u16,
    row: u16,
    click_pos: Position,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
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
    dispatch(Action::ToggleBlockAt(idx), app, ui)
}

pub(super) fn handle_media_chip_click(idx: usize, app: &mut AppState, ui: &mut UiState) -> bool {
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
                    if let Some(ov) = ImagePreviewOverlay::from_notion_page(detail, media_idx) {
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
                let file_name = name.clone();
                return handle_media_file_chip(block_id, u, file_name, app, ui);
            }
            NotionBlockKind::Pdf { url, .. } => {
                let block_id = vblk.block.id.clone();
                let u = url.clone();
                return handle_media_download_or_open(block_id, u, app, ui);
            }
            _ => {}
        }
    }
    dispatch(Action::OpenImagePreview, app, ui)
}

fn handle_media_file_chip(
    block_id: String,
    url: String,
    name: Option<String>,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
    if is_previewable_markup_ref(&url, name.as_deref()) {
        let fallback = if is_markdown_file_ref(&url, name.as_deref()) {
            "Markdown File"
        } else {
            "HTML File"
        };
        let title = name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| fallback.to_string());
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
    handle_media_download_or_open(block_id, url, app, ui)
}

fn handle_media_download_or_open(
    block_id: String,
    url: String,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
    let media_idx = app
        .active_page_detail
        .as_ref()
        .and_then(|d| find_media_index_for_block(d, &block_id, &url));
    if let Some(midx) = media_idx {
        return dispatch(Action::DownloadMedia(midx), app, ui);
    }
    if !url.trim().is_empty() {
        return dispatch(
            Action::OpenMediaUrl {
                url,
                block_id: (!block_id.is_empty()).then_some(block_id),
                page_id: app.active_page_id.clone(),
            },
            app,
            ui,
        );
    }
    false
}

pub(super) fn handle_code_html_preview_click(
    idx: usize,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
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
    false
}
