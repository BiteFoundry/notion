use std::borrow::Cow;
use std::collections::HashMap;
use std::io;

use anyhow::Result;
use bitefoundry_media::pixel_layer::{
    clamp_pixel_rect_above_status, mark_always_update_rects, parse_pixel_key,
    reconcile_and_emit_pixels, PixelLayerTracker,
};
use bitefoundry_tui_chrome::is_safe_terminal_area;
use bitefoundry_tui_chrome::terminal::SyncGuard;
use ratatui::backend::Backend;
use ratatui::layout::{Position, Rect};

use crate::{
    img_preview::{ActivePixelGraphic, RenderedTerminalImage},
    ui::{
        self,
        app::{AppState, UiState},
        overlays::Overlay,
    },
};

use super::TuiTerminal;

/// Pixel graphics may only render when `ImagePreview` (for non-HTML keys) or `HtmlPreview`
/// (for `html:` keys) is the topmost overlay (never beneath `Confirm`, `CommandPalette`, etc.).
pub(super) fn pixel_graphics_allowed_for_overlays(overlays: &[Overlay], cache_key: &str) -> bool {
    match overlays.last() {
        Some(Overlay::ImagePreview(_)) => !cache_key.starts_with("html:"),
        Some(Overlay::HtmlPreview(_)) => cache_key.starts_with("html:"),
        _ => false,
    }
}

fn collect_desired_pixels(
    app: &AppState,
    ui: &mut UiState,
) -> (Vec<ActivePixelGraphic>, Vec<Option<String>>) {
    let pending = std::mem::take(&mut ui.pending_pixel_graphics);
    let mut desired = Vec::new();
    let mut payloads = Vec::new();
    for pg in pending {
        if !pixel_graphics_allowed_for_overlays(&ui.overlays, &pg.cache_key) {
            continue;
        }
        let Some(fit) = clamp_pixel_rect_above_status(pg.rect, ui.term_width, ui.term_height)
        else {
            continue;
        };
        if let Some(payload) = pg.payload {
            desired.push(ActivePixelGraphic::new(
                pg.cache_key,
                fit,
                pg.protocol,
                payload.len(),
            ));
            payloads.push(Some(payload));
        } else {
            let parsed = parse_pixel_key(&pg.cache_key);
            let Some(rendered) = app.image_cache.get(parsed.base_key) else {
                continue;
            };
            let Some(payload_len) = rendered.pixel_payload.as_deref().map(str::len) else {
                continue;
            };
            let (draw_cols, draw_rows) = match parsed.crop {
                Some((sx, sy, vw, vh)) => rendered
                    .viewport_cell_dims(sx, sy, vw.min(fit.width), vh.min(fit.height))
                    .unwrap_or((fit.width, fit.height)),
                None if rendered.cols <= fit.width && rendered.rows <= fit.height => {
                    (rendered.cols, rendered.rows)
                }
                None => rendered
                    .viewport_cell_dims(0, 0, fit.width, fit.height)
                    .unwrap_or((fit.width, fit.height)),
            };
            let actual_w = draw_cols.min(fit.width);
            let actual_h = draw_rows.min(fit.height);
            if actual_w > 0 && actual_h > 0 {
                let rect = Rect::new(fit.x, fit.y, actual_w, actual_h);
                desired.push(ActivePixelGraphic::new(
                    pg.cache_key,
                    rect,
                    pg.protocol,
                    payload_len,
                ));
                payloads.push(None);
            }
        }
    }
    (desired, payloads)
}

fn resolve_app_pixel_payload<'a>(
    cache: &'a HashMap<String, RenderedTerminalImage>,
    cache_key: &str,
    fit_w: u16,
    fit_h: u16,
) -> Option<Cow<'a, str>> {
    let parsed = parse_pixel_key(cache_key);
    let rendered = cache.get(parsed.base_key)?;
    if let Some((sx, sy, vw, vh)) = parsed.crop {
        rendered
            .viewport_pixel_payload(sx, sy, vw.min(fit_w), vh.min(fit_h))
            .map(|(p, _, _)| Cow::Owned(p))
            .or_else(|| {
                (rendered.cols <= fit_w && rendered.rows <= fit_h)
                    .then(|| rendered.pixel_payload.as_deref().map(Cow::Borrowed))
                    .flatten()
            })
    } else if rendered.cols <= fit_w && rendered.rows <= fit_h {
        rendered.pixel_payload.as_deref().map(Cow::Borrowed)
    } else {
        rendered
            .viewport_pixel_payload(0, 0, fit_w, fit_h)
            .map(|(p, _, _)| Cow::Owned(p))
    }
}

pub(super) fn draw_frame(
    terminal: &mut TuiTerminal,
    app: &mut AppState,
    ui: &mut UiState,
    pixel_tracker: &mut PixelLayerTracker,
) -> Result<()> {
    let size = terminal.size()?;
    if !is_safe_terminal_area(Rect::new(0, 0, size.width, size.height)) {
        return Ok(());
    }

    let sync_guard = SyncGuard::begin()?;
    terminal.autoresize()?;
    let cursor_pos = {
        let mut frame = terminal.get_frame();
        ui::draw(&mut frame, app, ui)
    };
    ui.last_frame_buf = Some(terminal.current_buffer_mut().clone());

    let term_size = (ui.term_width, ui.term_height);
    let (desired, desired_payloads) = collect_desired_pixels(app, ui);
    terminal.backend_mut().flush()?;

    let mut stdout = io::stdout();
    let outcome = reconcile_and_emit_pixels(
        pixel_tracker,
        &mut stdout,
        &desired,
        term_size,
        |_w, plan| {
            if plan.erase_and_redraw {
                ui.active_pixel_graphic = None;
                mark_always_update_rects(terminal.current_buffer_mut(), &plan.erase_rects);
            }
            let draw_cursor = (!plan.emit_desired)
                .then(|| cursor_pos.map(|(cx, cy)| Position::new(cx, cy)))
                .flatten();
            terminal.apply_buffer_with_cursor(draw_cursor)?;
            terminal.backend_mut().flush()
        },
        |idx, graphic| {
            if let Some(prebuilt) = desired_payloads[idx].as_deref() {
                Some(Cow::Borrowed(prebuilt))
            } else {
                resolve_app_pixel_payload(
                    &app.image_cache,
                    &graphic.cache_key,
                    graphic.rect.width,
                    graphic.rect.height,
                )
            }
        },
    )?;

    if outcome.plan.emit_desired {
        ui.active_pixel_graphic = outcome
            .committed
            .first()
            .map(|g| (g.cache_key.clone(), g.rect, g.protocol));
        if let Some((cx, cy)) = cursor_pos {
            let _ = terminal.show_cursor();
            let _ = terminal.set_cursor_position((cx, cy));
        } else {
            let _ = terminal.hide_cursor();
        }
        terminal.backend_mut().flush()?;
    } else if desired.is_empty() {
        ui.active_pixel_graphic = None;
    }

    sync_guard.finish()?;
    Ok(())
}
