//! Browser URL opening, media URL refresh, clipboard copy/paste, toast, and form attachment.

use std::path::PathBuf;

use crate::{
    models::NotionBlockKind,
    notion::media,
    parser::parse_slash_command_blocks,
    ui::app::{AppState, CanvasView, Focus, UiMsg, UiState},
};

use super::super::{
    copy_to_clipboard, dispatch, open_url_in_browser, selected_db_row_page, Action,
};

pub(super) fn try_dispatch(
    action: Action,
    app: &mut AppState,
    ui: &mut UiState,
) -> Result<bool, Action> {
    match action {
        Action::ShowToast(msg) => {
            ui.info(msg);
        }
        Action::OpenActiveInBrowser => return Ok(open_active_in_browser(app, ui)),
        Action::OpenUrl(url) => match open_url_in_browser(&url) {
            Ok(()) => ui.info(format!("Opened {url}")),
            Err(err) => ui.error(format!("Failed to open browser: {err}")),
        },
        Action::OpenMediaUrl {
            url,
            block_id,
            page_id,
        } => return Ok(open_media_url(url, block_id, page_id, app, ui)),
        Action::CopyUrlToClipboard(url) => copy_to_clipboard(&url, "Copied URL to clipboard", ui),
        Action::CopySelectionOrMarkdown => copy_selection_or_markdown(app, ui),
        Action::CopyActiveLink => copy_active_link(app, ui),
        Action::CopyActiveId => copy_active_id(app, ui),
        Action::PasteClipboard => return Ok(paste_clipboard(app, ui)),
        Action::AttachFormFile(path) => return Ok(attach_form_file(path, app, ui)),
        other => return Err(other),
    }
    Ok(false)
}

fn open_active_in_browser(app: &mut AppState, ui: &mut UiState) -> bool {
    let url = match app.active_view {
        CanvasView::Page => app.active_page_detail.as_ref().map(|d| d.page.url.clone()),
        CanvasView::Database => app.active_database().map(|d| d.url.clone()),
    };
    if let Some(u) = url.filter(|s| !s.trim().is_empty()) {
        return dispatch(Action::OpenUrl(u), app, ui);
    }
    ui.warning("No Notion URL available for the current item");
    false
}

fn open_media_url(
    url: String,
    block_id: Option<String>,
    page_id: Option<String>,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
    let bid = block_id.filter(|s| !s.trim().is_empty());
    if media::is_expiring_notion_s3_url(&url) {
        if let Some(bid) = bid {
            let client = app.client.clone();
            let ui_tx = app.ui_tx.clone();
            let pid = page_id
                .or_else(|| app.active_page_id.clone())
                .unwrap_or_default();
            ui.tasks.begin("open-media");
            tokio::spawn(async move {
                let mut target_url = url.clone();
                if let Ok(blk) = client.get_block(&bid, &pid).await {
                    if let Some(fresh_url) = media::extract_block_media_url(&blk.kind) {
                        let _ = ui_tx.send(UiMsg::MediaUrlRefreshed {
                            page_id: pid.clone(),
                            block_id: bid.clone(),
                            url: fresh_url.clone(),
                        });
                        target_url = fresh_url;
                    }
                }
                match open_url_in_browser(&target_url) {
                    Ok(()) => {
                        let _ = ui_tx.send(UiMsg::TaskDone {
                            label: "open-media".into(),
                            toast: format!("Opened {target_url}"),
                        });
                    }
                    Err(err) => {
                        let _ = ui_tx.send(UiMsg::TaskFailed {
                            label: "open-media".into(),
                            error: format!("Failed to open browser: {err}"),
                        });
                    }
                }
            });
            return false;
        }
    }
    dispatch(Action::OpenUrl(url), app, ui)
}

fn copy_selection_or_markdown(app: &mut AppState, ui: &mut UiState) {
    if app.active_view == CanvasView::Database {
        if let Some(row) = selected_db_row_page(app, ui) {
            let clip = if !row.url.trim().is_empty() {
                row.url.clone()
            } else {
                row.display_title().to_string()
            };
            copy_to_clipboard(&clip, "Copied database item to clipboard", ui);
        } else {
            ui.info("Select a database item to copy");
        }
        return;
    }
    if let Some(detail) = app.detail_for_block_action(ui) {
        let visible = AppState::visible_detail_blocks(&detail, ui);
        if let Some(vblk) = visible.get(ui.selected_block) {
            if let NotionBlockKind::Code { ref rich_text, .. } = vblk.block.kind {
                let code = crate::models::spans_plain_text(rich_text);
                copy_to_clipboard(&code, "Copied code block to clipboard", ui);
                return;
            }
        }
        let md = format!("# {}\n\n{}", detail.page.display_title(), detail.markdown);
        copy_to_clipboard(&md, "Copied page Markdown to clipboard", ui);
    }
}

fn copy_active_link(app: &AppState, ui: &mut UiState) {
    let url = if ui.focus == Focus::Sidebar {
        let items = app.sidebar_items_cached(ui);
        items
            .get(ui.sidebar_selected)
            .filter(|it| !it.is_section_header)
            .and_then(|item| {
                if item.is_database {
                    app.databases
                        .iter()
                        .find(|d| d.id == item.id)
                        .map(|d| d.url.clone())
                } else {
                    app.pages
                        .iter()
                        .find(|p| p.id == item.id)
                        .map(|p| p.url.clone())
                }
            })
    } else {
        match app.active_view {
            CanvasView::Page => app.active_page_detail.as_ref().map(|d| d.page.url.clone()),
            CanvasView::Database => selected_db_row_page(app, ui)
                .map(|r| r.url)
                .filter(|u| !u.trim().is_empty())
                .or_else(|| app.active_database().map(|d| d.url.clone())),
        }
    };
    if let Some(u) = url.filter(|s| !s.trim().is_empty()) {
        copy_to_clipboard(&u, "Copied Notion URL to clipboard", ui);
    } else {
        ui.warning("No Notion URL available to copy");
    }
}

fn copy_active_id(app: &mut AppState, ui: &mut UiState) {
    let target: Option<(&str, String)> = if ui.focus == Focus::Sidebar {
        let items = app.sidebar_items_cached(ui);
        items
            .get(ui.sidebar_selected)
            .filter(|it| !it.is_section_header)
            .map(|item| {
                (
                    if item.is_database {
                        "Copied database ID to clipboard"
                    } else {
                        "Copied page ID to clipboard"
                    },
                    item.id.clone(),
                )
            })
    } else {
        match app.active_view {
            CanvasView::Page => app
                .detail_for_block_action(ui)
                .and_then(|detail| {
                    let visible = AppState::visible_detail_blocks(&detail, ui);
                    visible
                        .get(ui.selected_block)
                        .map(|vb| vb.block.id.clone())
                        .filter(|id| !id.trim().is_empty())
                        .map(|id| ("Copied block ID to clipboard", id))
                        .or_else(|| Some(("Copied page ID to clipboard", detail.page.id.clone())))
                })
                .or_else(|| {
                    app.active_page_id
                        .clone()
                        .map(|id| ("Copied page ID to clipboard", id))
                }),
            CanvasView::Database => selected_db_row_page(app, ui)
                .map(|r| ("Copied database item ID to clipboard", r.id))
                .or_else(|| {
                    app.active_database_id
                        .clone()
                        .map(|id| ("Copied database ID to clipboard", id))
                }),
        }
    };
    if let Some((msg, id)) = target {
        copy_to_clipboard(&id, msg, ui);
    } else {
        ui.warning("No Notion ID available to copy");
    }
}

fn paste_clipboard(app: &mut AppState, ui: &mut UiState) -> bool {
    if let Ok(mut cb) = arboard::Clipboard::new() {
        if let Ok(text) = cb.get_text() {
            if !text.trim().is_empty() {
                if ui.focus == Focus::Comments
                    && ui.comments_drawer_open
                    && app.active_view == CanvasView::Page
                {
                    ui.comment_reply_input.push_str(text.trim());
                } else if app.active_view == CanvasView::Page && app.active_page_id.is_some() {
                    return dispatch(Action::SubmitSlashAppend(text), app, ui);
                } else {
                    ui.warning("Open a page before pasting blocks");
                }
            }
        } else if let Ok(img) = cb.get_image() {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            match crate::ui::composer::save_clipboard_rgba_to_temp_png(
                &std::env::temp_dir(),
                ts,
                img.width as u32,
                img.height as u32,
                img.bytes.into_owned(),
            ) {
                Ok((path, _)) => {
                    ui.success(format!("Saved clipboard image -> {}", path.display()));
                }
                Err(err) => ui.error(err),
            }
        }
    }
    false
}

fn attach_form_file(path: PathBuf, app: &mut AppState, ui: &mut UiState) -> bool {
    if let Ok(content) = std::fs::read_to_string(&path) {
        let blocks = parse_slash_command_blocks(&content);
        if !blocks.is_empty() && app.active_view == CanvasView::Page && app.active_page_id.is_some()
        {
            return dispatch(Action::SubmitSlashAppend(content), app, ui);
        }
    }
    ui.info(format!("Selected file: {}", path.display()));
    false
}
