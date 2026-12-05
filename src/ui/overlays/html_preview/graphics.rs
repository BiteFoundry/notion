use std::borrow::Cow;
use std::sync::Arc;

use bitefoundry_html::RenderedGraphic;
use bitefoundry_media::rewrite_kitty_image_id;
use bitefoundry_tui_preview::CachedHtmlGraphic;
use ratatui::{layout::Rect, text::Line};

use crate::{
    img_preview::{self, FitBox, TerminalGraphicsCaps, TerminalImageProtocol},
    ui::app::{PendingPixelGraphic, UiState},
};

use super::HtmlPreviewOverlay;

impl HtmlPreviewOverlay {
    pub(super) fn render_inline_graphics(
        &mut self,
        graphics: &[RenderedGraphic],
        view_range: (usize, usize),
        bg_rgb: (u8, u8, u8),
        ui: &mut UiState,
        visible_lines: &mut [Line<'static>],
    ) -> Vec<Rect> {
        let mut pixel_skip_rects: Vec<Rect> = Vec::new();
        let content_w = self.body_rect.width;
        if graphics.is_empty() || content_w == 0 || self.body_rect.height == 0 {
            return pixel_skip_rects;
        }

        let (view_start, view_end) = view_range;
        let caps = ui.graphics_caps;
        let proto = caps.protocol;

        for g in graphics {
            if g.line_count == 0 {
                continue;
            }
            let g_start = g.line_start;
            let g_end = g.line_start.saturating_add(g.line_count);
            if g_end <= view_start || g_start >= view_end {
                continue;
            }

            self.ensure_cached_graphic(g, content_w, bg_rgb, caps);
            let cache_key = (g.node_id.0, content_w, proto);
            let Some(cached) = self.graphic_cache.get(&cache_key) else {
                continue;
            };

            let vis_start = g_start.max(view_start);
            let vis_end = g_end.min(view_end);
            if proto == TerminalImageProtocol::Halfblock {
                apply_halfblock_graphic(
                    cached,
                    g_start,
                    vis_start,
                    vis_end,
                    view_start,
                    visible_lines,
                );
            } else if let Some(g_rect) = enqueue_pixel_graphic(
                cached,
                g,
                self.body_rect,
                view_start,
                (vis_start, vis_end),
                proto,
                ui,
            ) {
                pixel_skip_rects.push(g_rect);
            }
        }

        pixel_skip_rects
    }

    fn ensure_cached_graphic(
        &mut self,
        g: &RenderedGraphic,
        content_w: u16,
        bg_rgb: (u8, u8, u8),
        caps: TerminalGraphicsCaps,
    ) {
        let proto = caps.protocol;
        let cell_px = caps.cell_px;
        let cache_key = (g.node_id.0, content_w, proto);
        let cache_hit = self.graphic_cache.get(&cache_key).is_some_and(|c| {
            Arc::ptr_eq(&c.source_bytes, &g.image_bytes)
                && c.cell_px == cell_px
                && c.bg_rgb == bg_rgb
        });
        if cache_hit {
            return;
        }

        // A resize or protocol switch leaves every older-width render unreachable.
        self.graphic_cache
            .retain(|&(_, w, p), _| w == content_w && p == proto);
        let slot_rows = g.line_count.min(u16::MAX as usize) as u16;
        let fit = FitBox::fixed(content_w, slot_rows);
        let decoded = if proto == TerminalImageProtocol::Halfblock {
            img_preview::decode_and_render_halfblocks_with_cell_px(
                &g.image_bytes,
                fit,
                bg_rgb,
                cell_px,
            )
        } else {
            img_preview::decode_and_render_for_protocol(&g.image_bytes, fit, bg_rgb, caps)
        };
        if let Ok(rendered_img) = decoded {
            self.graphic_cache.insert(
                cache_key,
                CachedHtmlGraphic {
                    source_bytes: Arc::clone(&g.image_bytes),
                    cell_px,
                    bg_rgb,
                    rendered: rendered_img,
                },
            );
        }
    }
}

fn apply_halfblock_graphic(
    cached: &CachedHtmlGraphic,
    g_start: usize,
    vis_start: usize,
    vis_end: usize,
    view_start: usize,
    visible_lines: &mut [Line<'static>],
) {
    for doc_row in vis_start..vis_end {
        let row_off = doc_row - g_start;
        let vis_idx = doc_row - view_start;
        if let Some(slot) = visible_lines.get_mut(vis_idx) {
            *slot = cached
                .rendered
                .lines
                .get(row_off)
                .cloned()
                .unwrap_or_default();
        }
    }
}

fn enqueue_pixel_graphic(
    cached: &CachedHtmlGraphic,
    g: &RenderedGraphic,
    body_rect: Rect,
    view_start: usize,
    vis_range: (usize, usize),
    proto: TerminalImageProtocol,
    ui: &mut UiState,
) -> Option<Rect> {
    let (vis_start, vis_end) = vis_range;
    let content_w = body_rect.width;
    let crop_top = (vis_start - g.line_start) as u16;
    let vis_rows = (vis_end - vis_start) as u16;
    let screen_y = body_rect.y.saturating_add((vis_start - view_start) as u16);

    let (raw_payload, draw_cols, draw_rows) = cached
        .rendered
        .viewport_pixel_payload(0, crop_top, content_w, vis_rows)?;
    let actual_cols = draw_cols.min(content_w);
    let actual_rows = draw_rows.min(vis_rows);
    if actual_cols == 0 || actual_rows == 0 {
        return None;
    }

    let payload = if proto == TerminalImageProtocol::Kitty {
        let kitty_index = 1u32.saturating_add((g.node_id.0 % 60_000) as u32);
        match rewrite_kitty_image_id(Cow::Borrowed(&raw_payload), kitty_index) {
            Cow::Owned(rewritten) => Arc::from(rewritten),
            Cow::Borrowed(_) => raw_payload,
        }
    } else {
        raw_payload
    };
    let g_rect = Rect::new(body_rect.x, screen_y, actual_cols, actual_rows);
    ui.pending_pixel_graphics.push(PendingPixelGraphic {
        cache_key: format!(
            "html:{}:{}:{}#crop:0,{},{},{}",
            g.node_id.0,
            content_w,
            proto.as_str(),
            crop_top,
            content_w,
            vis_rows
        ),
        rect: g_rect,
        protocol: proto,
        payload: Some(payload),
    });
    Some(g_rect)
}
