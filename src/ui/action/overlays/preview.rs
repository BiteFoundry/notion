//! Image and HTML preview overlays, async media fetching, protocol cycling, and downloads.

use bitefoundry_html::{sniff_content_kind, ContentKind};

use crate::{
    config::ImageProtocolPreference,
    models::{spans_plain_text, NotionBlockKind},
    notion::media,
    ui::{
        app::{AppState, CanvasView, UiMsg, UiState},
        chrome::{
            is_html_code_language, is_html_or_xml_ref, is_markdown_file_ref,
            is_previewable_markup_ref,
        },
        overlays::{image_preview::ImagePreviewOverlay, Overlay},
    },
};

use super::super::{dispatch, find_media_index_for_block, Action};

pub(super) fn try_dispatch(
    action: Action,
    app: &mut AppState,
    ui: &mut UiState,
) -> Result<bool, Action> {
    match action {
        Action::OpenImagePreview => return Ok(open_image_preview(app, ui)),
        Action::OpenImagePreviewAt(media_idx) => {
            return Ok(open_image_preview_at(media_idx, app, ui));
        }
        Action::OpenHtmlPreview { title, html } => open_html_preview(title, html, ui),
        Action::FetchHtmlPreview {
            title,
            url,
            block_id,
            page_id,
        } => fetch_html_preview(title, url, block_id, page_id, app, ui),
        Action::ServeActiveHtml => serve_active_html(app, ui),
        Action::LoadPreviewImage => load_preview_image(app, ui),
        Action::CycleImageProtocol => return Ok(cycle_image_protocol(app, ui)),
        Action::DownloadMedia(media_idx) => download_media(media_idx, app, ui),
        other => return Err(other),
    }
    Ok(false)
}

fn open_image_preview(app: &mut AppState, ui: &mut UiState) -> bool {
    if app.active_view != CanvasView::Page {
        ui.info("Open a Notion page with images first");
        return false;
    }
    if let Some(detail) = app.detail_for_block_action(ui) {
        let visible = AppState::visible_detail_blocks(&detail, ui);
        if let Some(vblk) = visible.get(ui.selected_block) {
            match &vblk.block.kind {
                NotionBlockKind::Code {
                    rich_text,
                    language,
                    ..
                } if is_html_code_language(language) => {
                    let html = spans_plain_text(rich_text);
                    let title = format!("{} ({language})", detail.page.display_title());
                    drop(detail);
                    return dispatch(Action::OpenHtmlPreview { title, html }, app, ui);
                }
                NotionBlockKind::File { url, name, .. }
                    if is_previewable_markup_ref(url, name.as_deref()) =>
                {
                    let fallback = if is_markdown_file_ref(url, name.as_deref()) {
                        "Markdown File"
                    } else {
                        "HTML File"
                    };
                    let title = name
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| fallback.to_string());
                    let u = url.clone();
                    let bid = vblk.block.id.clone();
                    let pid = Some(detail.page.id.clone());
                    drop(detail);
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
                NotionBlockKind::Image { url, caption, .. } if is_html_or_xml_ref(url, None) => {
                    let cap = spans_plain_text(caption);
                    let title = if cap.trim().is_empty() {
                        "HTML Preview".to_string()
                    } else {
                        cap
                    };
                    let u = url.clone();
                    let bid = vblk.block.id.clone();
                    let pid = Some(detail.page.id.clone());
                    drop(detail);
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
                _ => {}
            }
        }
        let preferred_media_idx =
            visible
                .get(ui.selected_block)
                .and_then(|vblk| match &vblk.block.kind {
                    NotionBlockKind::Image { url, .. } | NotionBlockKind::File { url, .. } => {
                        find_media_index_for_block(&detail, &vblk.block.id, url)
                    }
                    _ => None,
                });
        let overlay = ImagePreviewOverlay::from_notion_page(&detail, preferred_media_idx);
        drop(detail);
        if let Some(ov) = overlay {
            ui.overlays.push(Overlay::ImagePreview(ov));
            return dispatch(Action::LoadPreviewImage, app, ui);
        }
        ui.info("No images on the current page");
    } else {
        ui.info("Open a Notion page with images first");
    }
    false
}

fn open_image_preview_at(media_idx: usize, app: &mut AppState, ui: &mut UiState) -> bool {
    if app.active_view != CanvasView::Page {
        ui.info("Open a Notion page with images first");
        return false;
    }
    if let Some(detail) = app.detail_for_block_action(ui) {
        let overlay = ImagePreviewOverlay::from_notion_page(&detail, Some(media_idx));
        drop(detail);
        if let Some(ov) = overlay {
            ui.overlays.push(Overlay::ImagePreview(ov));
            return dispatch(Action::LoadPreviewImage, app, ui);
        }
        ui.info("No images on the current page");
    } else {
        ui.info("Open a Notion page with images first");
    }
    false
}

fn open_html_preview(title: String, html: String, ui: &mut UiState) {
    ui.bump_preview_request_seq();
    if matches!(
        ui.overlays.last(),
        Some(Overlay::ImagePreview(_) | Overlay::HtmlPreview(_))
    ) {
        ui.overlays.pop();
        ui.active_pixel_graphic = None;
        ui.pending_pixel_graphics.clear();
    }
    ui.overlays.push(Overlay::html_preview(title, html));
}

fn fetch_html_preview(
    title: String,
    url: String,
    block_id: Option<String>,
    page_id: Option<String>,
    app: &AppState,
    ui: &mut UiState,
) {
    if url.trim().is_empty() {
        ui.warning("HTML file URL is empty");
        return;
    }
    let req_seq = ui.bump_preview_request_seq();
    let client = app.client.clone();
    let http = client.http_client().clone();
    let ui_tx = app.ui_tx.clone();
    let pid = page_id.unwrap_or_default();
    ui.tasks.begin("html");
    tokio::spawn(async move {
        let fetched = match media::fetch_media_bytes_cached(&http, &url).await {
            Ok(ok) => Ok(ok),
            Err(first_err) => {
                if let Some(bid) = block_id.filter(|s| !s.trim().is_empty()) {
                    if let Ok(blk) = client.get_block(&bid, &pid).await {
                        if let Some(fresh) = media::extract_block_media_url(&blk.kind) {
                            if fresh != url {
                                let _ = ui_tx.send(UiMsg::MediaUrlRefreshed {
                                    page_id: pid.clone(),
                                    block_id: bid.clone(),
                                    url: fresh.clone(),
                                });
                                media::fetch_media_bytes_cached(&http, &fresh).await
                            } else {
                                Err(first_err)
                            }
                        } else {
                            Err(first_err)
                        }
                    } else {
                        Err(first_err)
                    }
                } else {
                    Err(first_err)
                }
            }
        };
        match fetched {
            Ok((bytes, mime)) => {
                let effective_mime = if sniff_content_kind(Some(&mime), Some(&title), Some(&bytes))
                    == ContentKind::Markdown
                    || (sniff_content_kind(None, Some(&url), None) == ContentKind::Markdown
                        && !bitefoundry_html::looks_like_html_bytes(&bytes)
                        && !bitefoundry_html::looks_like_svg_bytes(&bytes))
                {
                    Some("text/markdown".to_string())
                } else if mime.trim().is_empty() {
                    None
                } else {
                    Some(mime)
                };
                let html = String::from_utf8_lossy(&bytes).into_owned();
                let _ = ui_tx.send(UiMsg::HtmlPreviewLoaded {
                    seq: req_seq,
                    title,
                    html,
                    mime: effective_mime,
                });
            }
            Err(err) => {
                let _ = ui_tx.send(UiMsg::TaskFailed {
                    label: "html".into(),
                    error: err.to_string(),
                });
            }
        }
    });
}

fn serve_active_html(app: &AppState, ui: &mut UiState) {
    if let Some(Overlay::HtmlPreview(ov)) = ui.overlays.last() {
        let title = ov.title.clone();
        let raw_html = ov.session.serve_html();
        let server = app.html_server.clone();
        let ui_tx = app.ui_tx.clone();
        ui.tasks.begin("html-serve");
        tokio::spawn(async move {
            match server.serve_html(&title, &raw_html).await {
                Ok(url) => {
                    let _ = ui_tx.send(UiMsg::HtmlServed { url });
                }
                Err(err) => {
                    let _ = ui_tx.send(UiMsg::TaskFailed {
                        label: "html-serve".into(),
                        error: err.to_string(),
                    });
                }
            }
        });
    }
}

fn load_preview_image(app: &AppState, ui: &mut UiState) {
    let req_seq = ui.bump_preview_request_seq();
    let Some(Overlay::ImagePreview(ov)) = ui.overlays.last() else {
        return;
    };
    let Some(target) = ov.current().cloned() else {
        return;
    };
    let fit = ov.fit_box(ui.term_width, ui.term_height);
    let caps = ui.graphics_caps;
    let bg_rgb = crate::img_preview::color_to_rgb(ui.theme.bg_elevated, (25, 25, 25));
    let cache_key = ov.cache_key(&target, ui.term_width, ui.term_height, caps);
    if app.image_cache.contains_key(&cache_key) {
        return;
    }

    let client = app.client.clone();
    let http = client.http_client().clone();
    let ui_tx = app.ui_tx.clone();
    let url = target.url.clone();
    let block_id = if !target.block_id.trim().is_empty() {
        target.block_id.clone()
    } else {
        app.active_page_detail
            .as_ref()
            .and_then(|d| d.media.get(target.media_index))
            .map(|m| m.block_id.clone())
            .unwrap_or_default()
    };
    let page_id = target.page_id.clone();
    let display_name = target.display_name.clone();

    tokio::spawn(async move {
        // First attempt cached/direct URL; if expired (Notion S3 URLs expire after 1h),
        // refresh the block from Notion API to get a fresh signed URL and retry once.
        let fetched = match media::fetch_media_bytes_cached(&http, &url).await {
            Ok(ok) => Ok(ok),
            Err(first_err) if !block_id.trim().is_empty() => {
                if let Ok(blk) = client.get_block(&block_id, &page_id).await {
                    if let Some(fresh_url) = media::extract_block_media_url(&blk.kind) {
                        if fresh_url != url {
                            let _ = ui_tx.send(UiMsg::MediaUrlRefreshed {
                                page_id: page_id.clone(),
                                block_id: block_id.clone(),
                                url: fresh_url.clone(),
                            });
                            media::fetch_media_bytes_cached(&http, &fresh_url).await
                        } else {
                            Err(first_err)
                        }
                    } else {
                        Err(first_err)
                    }
                } else {
                    Err(first_err)
                }
            }
            Err(err) => Err(err),
        };

        match fetched {
            Ok((bytes, mime)) => {
                let is_xml = mime == "application/xml"
                    || mime == "text/xml"
                    || media::looks_like_xml_bytes(&bytes);
                if is_xml {
                    let xml_src = String::from_utf8_lossy(&bytes).into_owned();
                    let _ = ui_tx.send(UiMsg::HtmlPreviewLoaded {
                        seq: req_seq,
                        title: display_name,
                        html: xml_src,
                        mime: Some(mime),
                    });
                    return;
                }
                match sniff_content_kind(Some(&mime), Some(&display_name), Some(&bytes)) {
                    ContentKind::Html | ContentKind::Markdown => {
                        let html = String::from_utf8_lossy(&bytes).into_owned();
                        let _ = ui_tx.send(UiMsg::HtmlPreviewLoaded {
                            seq: req_seq,
                            title: display_name,
                            html,
                            mime: Some(mime),
                        });
                    }
                    _ => {
                        let rendered = tokio::task::spawn_blocking(move || {
                            crate::img_preview::decode_and_render_for_protocol(
                                &bytes, fit, bg_rgb, caps,
                            )
                        })
                        .await;
                        match rendered {
                            Ok(Ok(img)) => {
                                let _ = ui_tx.send(UiMsg::ImageRendered {
                                    cache_key,
                                    rendered: Box::new(img),
                                });
                            }
                            Ok(Err(err)) => {
                                let _ = ui_tx.send(UiMsg::ImagePreviewFailed {
                                    seq: req_seq,
                                    error: format!("{err} (press 'o' to open in browser)"),
                                });
                            }
                            Err(join_err) => {
                                let _ = ui_tx.send(UiMsg::ImagePreviewFailed {
                                    seq: req_seq,
                                    error: format!("Image decode task failed: {join_err}"),
                                });
                            }
                        }
                    }
                }
            }
            Err(err) => {
                let _ = ui_tx.send(UiMsg::ImagePreviewFailed {
                    seq: req_seq,
                    error: format!("{err} (press 'o' to open in browser)"),
                });
            }
        }
    });
}

fn cycle_image_protocol(app: &mut AppState, ui: &mut UiState) -> bool {
    let next = ui.graphics_caps.protocol.next_manual();
    ui.graphics_caps.protocol = next;
    app.config.image_protocol = match next {
        crate::img_preview::TerminalImageProtocol::Kitty => ImageProtocolPreference::Kitty,
        crate::img_preview::TerminalImageProtocol::ITerm2 => ImageProtocolPreference::Iterm2,
        crate::img_preview::TerminalImageProtocol::Sixel => ImageProtocolPreference::Sixel,
        crate::img_preview::TerminalImageProtocol::Halfblock => ImageProtocolPreference::Halfblock,
    };
    let _ = app.config.save();
    ui.active_pixel_graphic = None;
    ui.info(format!("Image protocol: {}", next.label()));
    if matches!(ui.overlays.last(), Some(Overlay::ImagePreview(_))) {
        return dispatch(Action::LoadPreviewImage, app, ui);
    }
    false
}

fn download_media(media_idx: usize, app: &mut AppState, ui: &mut UiState) {
    if let Some(detail) = app.detail_for_block_action(ui) {
        if let Some(m) = detail.media.get(media_idx).cloned() {
            let cfg = app.config.clone();
            let client = app.client.clone();
            let ui_tx = app.ui_tx.clone();
            ui.tasks.begin("download");
            tokio::spawn(async move {
                let target = if m.block_id.is_empty() {
                    &m.url
                } else {
                    &m.block_id
                };
                match media::download_media_target(&cfg, &client, target, None).await {
                    Ok(dl) => {
                        let _ = ui_tx.send(UiMsg::TaskDone {
                            label: "download".into(),
                            toast: format!("Saved {}", dl.path),
                        });
                    }
                    Err(err) => {
                        let _ = ui_tx.send(UiMsg::TaskFailed {
                            label: "download".into(),
                            error: err.to_string(),
                        });
                    }
                }
            });
        }
    }
}
