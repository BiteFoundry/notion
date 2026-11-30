//! Activation and interactive block toggling handlers.

use crate::{
    models::{spans_plain_text, NotionBlockKind, RichTextSpan},
    ui::{
        app::{
            is_block_enter_editable, AppState, BlockCursorInit, CanvasView, Focus, NarrowPane,
            UiState,
        },
        chrome::{is_html_or_xml_ref, is_markdown_file_ref, is_previewable_markup_ref},
        overlays::Overlay,
    },
};

use super::super::{dispatch, find_media_index_for_block, selected_db_row_page, Action};

pub(super) fn try_dispatch(
    action: Action,
    app: &mut AppState,
    ui: &mut UiState,
) -> Result<bool, Action> {
    match action {
        Action::Activate => Ok(activate(app, ui)),
        Action::ToggleActiveBlock => Ok(toggle_active_block(app, ui)),
        Action::ToggleBlockAt(idx) => {
            ui.selected_block = idx;
            Ok(dispatch(Action::ToggleActiveBlock, app, ui))
        }
        Action::ActivateChildBlockAt(idx) => {
            ui.selected_block = idx;
            Ok(dispatch(Action::ToggleActiveBlock, app, ui))
        }
        other => Err(other),
    }
}

fn activate(app: &mut AppState, ui: &mut UiState) -> bool {
    match ui.focus {
        Focus::Sidebar => {
            let items = app.build_sidebar_items(ui);
            if let Some(item) = items.get(ui.sidebar_selected).cloned() {
                if item.is_section_header {
                    app.snap_sidebar_selection(ui);
                    return false;
                }
                let opened = if item.is_database {
                    app.try_open_database(&item.id, ui, true)
                } else {
                    app.try_open_page(&item.id, ui, true)
                };
                if opened {
                    ui.focus = Focus::Canvas;
                    ui.narrow_pane = NarrowPane::Canvas;
                }
            }
        }
        Focus::Canvas => match app.active_view {
            CanvasView::Page => {
                let visible = app.visible_blocks(ui);
                if let Some(vblk) = visible.get(ui.selected_block) {
                    if is_block_enter_editable(&vblk.block.kind) {
                        app.open_block_editor(ui, ui.selected_block, BlockCursorInit::End);
                        return false;
                    }
                }
                return dispatch(Action::ToggleActiveBlock, app, ui);
            }
            CanvasView::Database => {
                if let Some(page) = selected_db_row_page(app, ui) {
                    let _ = app.try_open_page(&page.id, ui, true);
                }
            }
        },
        Focus::Comments => {
            return dispatch(Action::SubmitCommentReply, app, ui);
        }
        Focus::Overlay => {}
    }
    false
}

fn toggle_active_block(app: &mut AppState, ui: &mut UiState) -> bool {
    let idx = ui.selected_block;
    let visible = app.visible_blocks(ui);
    let Some(vblk) = visible.get(idx) else {
        return false;
    };
    match &vblk.block.kind {
        NotionBlockKind::Toggle { .. }
        | NotionBlockKind::Heading1 {
            is_toggleable: true,
            ..
        }
        | NotionBlockKind::Heading2 {
            is_toggleable: true,
            ..
        }
        | NotionBlockKind::Heading3 {
            is_toggleable: true,
            ..
        } => {
            let id = vblk.block.id.clone();
            let children_unloaded = vblk.block.has_children && vblk.block.children.is_empty();
            if !ui.expanded_toggles.remove(&id) {
                ui.expanded_toggles.insert(id.clone());
                if children_unloaded {
                    app.hydrate_block_children(&id, ui);
                }
            }
            app.clamp_canvas_selection(ui);
        }
        NotionBlockKind::ToDo { checked, .. } => {
            let id = vblk.block.id.clone();
            let next = !*checked;
            app.toggle_todo_block(&id, next, ui);
        }
        NotionBlockKind::ChildPage { .. } => {
            let id = vblk.block.id.clone();
            app.open_page(&id, ui, true);
        }
        NotionBlockKind::ChildDatabase { .. } => {
            let id = vblk.block.id.clone();
            app.open_database(&id, ui, true);
        }
        NotionBlockKind::Image { url, .. } => {
            if is_html_or_xml_ref(url, None) {
                let title = url.rsplit('/').next().unwrap_or("HTML Preview").to_string();
                let u = url.clone();
                let bid = vblk.block.id.clone();
                let pid = app.active_page_id.clone();
                return dispatch(
                    Action::FetchHtmlPreview {
                        title,
                        url: u,
                        block_id: (!bid.is_empty()).then_some(bid),
                        page_id: pid,
                    },
                    app,
                    ui,
                );
            }
            return dispatch(Action::OpenImagePreview, app, ui);
        }
        NotionBlockKind::Video { url, .. } | NotionBlockKind::Audio { url, .. } => {
            let bid = vblk.block.id.clone();
            let u = url.clone();
            let pid = app.active_page_id.clone();
            return dispatch(
                Action::OpenMediaUrl {
                    url: u,
                    block_id: (!bid.is_empty()).then_some(bid),
                    page_id: pid,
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
            let bid = vblk.block.id.clone();
            let u = url.clone();
            let file_name = name.clone();
            return activate_file_block(bid, u, file_name, app, ui);
        }
        NotionBlockKind::Pdf { url, .. } => {
            let bid = vblk.block.id.clone();
            let u = url.clone();
            return activate_download_or_open_media(bid, u, app, ui);
        }
        NotionBlockKind::Button { rich_text } => {
            activate_button_block(rich_text, app, ui);
        }
        _ => {}
    }
    false
}

fn activate_file_block(
    bid: String,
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
                block_id: (!bid.is_empty()).then_some(bid),
                page_id: pid,
            },
            app,
            ui,
        );
    }
    activate_download_or_open_media(bid, url, app, ui)
}

fn activate_download_or_open_media(
    bid: String,
    url: String,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
    let media_idx = app
        .active_page_detail
        .as_ref()
        .and_then(|d| find_media_index_for_block(d, &bid, &url));
    if let Some(midx) = media_idx {
        return dispatch(Action::DownloadMedia(midx), app, ui);
    } else if !url.trim().is_empty() {
        return dispatch(
            Action::OpenMediaUrl {
                url,
                block_id: (!bid.is_empty()).then_some(bid),
                page_id: app.active_page_id.clone(),
            },
            app,
            ui,
        );
    }
    false
}

fn activate_button_block(rich_text: &[RichTextSpan], app: &AppState, ui: &mut UiState) {
    let raw_label = spans_plain_text(rich_text);
    let label = if raw_label.trim().is_empty() {
        "Button".to_string()
    } else {
        raw_label.trim().to_string()
    };
    let page_url = app
        .active_page_detail
        .as_ref()
        .map(|d| d.page.url.trim().to_string())
        .filter(|u| !u.is_empty());
    if let Some(url) = page_url {
        ui.info(format!(
            "⚡ '{label}': Notion REST API does not expose button triggers — open in Notion Web?"
        ));
        ui.overlays.push(Overlay::confirm(
            format!(
                "⚡ Button '{label}' runs Notion automations.\nNotion's public REST API does not expose button triggers.\nOpen this page in Notion Web?"
            ),
            Some(Action::OpenUrl(url)),
        ));
    } else {
        ui.info(format!(
            "⚡ '{label}': Notion public REST API does not expose button automation triggers"
        ));
    }
}
