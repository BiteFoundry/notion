use std::sync::Arc;

use bitefoundry_tui_mouse::{divider_hit_rect, ScrollbarGeom};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap},
    Frame,
};

use crate::{
    config::PageWidthMode,
    models::{NotionPageDetail, NOT_SIGNED_IN_SUMMARY},
    ui::{
        app::{AppState, CanvasLinkHit, Focus, UiState},
        hitmap::{DividerId, HitMap, HitTarget, ScrollId},
        theme::Theme,
    },
};

use super::{
    cache::{
        remap_hit_target_block_idx, render_block_cached, PageCanvasCacheKey, PageCanvasScene,
        PageCanvasSceneCache, RenderedCanvasLine,
    },
    comments::draw_comments_drawer,
    inline_editor::draw_inline_page_editor,
    scene::build_page_canvas_scene,
    EDITORIAL_MAX_COLS,
};

pub(super) fn draw_page_workspace(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    ui: &mut UiState,
    hitmap: &mut HitMap,
) {
    if ui.comments_drawer_open && ui.zoomed_pane != Some(Focus::Canvas) && area.width >= 72 {
        let default_drawer_w = 34u16.min(area.width / 3).max(26);
        let max_drawer_w = area.width.saturating_sub(37).max(20);
        let drawer_w = ui
            .comments_width_override
            .map(|w| w.clamp(20, max_drawer_w))
            .unwrap_or(default_drawer_w);
        let split = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Min(36),
                Constraint::Length(1),
                Constraint::Length(drawer_w),
            ])
            .split(area);
        draw_page_canvas(frame, split[0], app, ui, hitmap);
        let mut divider_hit = divider_hit_rect(split[1].x, split[1].y, split[1].height, 1);
        let canvas_has_sb = matches!(
            hitmap.hit(split[0].y, split[0].right().saturating_sub(1)),
            Some(HitTarget::Scrollbar {
                id: ScrollId::Canvas | ScrollId::InlineEditor,
                ..
            })
        );
        if canvas_has_sb && divider_hit.x < split[1].x && divider_hit.width > 1 {
            divider_hit.x = divider_hit.x.saturating_add(1);
            divider_hit.width = divider_hit.width.saturating_sub(1);
        }
        let div_active = ui.divider_drag.active_id() == Some(DividerId::Comments)
            || ui.hover.is_hovered(divider_hit);
        if div_active || !ui.theme.supports_tonal_surfaces() || ui.icons.is_ascii() {
            let div_fg = if div_active {
                ui.theme.accent
            } else {
                ui.theme.border
            };
            let div_lines: Vec<Line<'static>> = (0..split[1].height)
                .map(|_| Line::from(Span::styled("│", Style::default().fg(div_fg))))
                .collect();
            frame.render_widget(
                Paragraph::new(div_lines).style(Style::default().bg(ui.theme.bg_canvas)),
                split[1],
            );
        }
        draw_comments_drawer(frame, split[2], app, ui, hitmap);
        hitmap.add(divider_hit, HitTarget::PaneDivider(DividerId::Comments));
    } else {
        draw_page_canvas(frame, area, app, ui, hitmap);
    }
}

fn draw_page_canvas(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    ui: &mut UiState,
    hitmap: &mut HitMap,
) {
    hitmap.add(area, HitTarget::Pane(Focus::Canvas));

    let theme = ui.theme.clone();
    frame.render_widget(
        Block::default()
            .borders(Borders::NONE)
            .style(Style::default().bg(theme.bg_canvas).fg(theme.fg_primary)),
        area,
    );

    if area.width < 12 || area.height < 3 {
        return;
    }

    let content_area = resolve_content_area(area, ui.page_width);

    let Some(detail) = app.active_page_detail.as_ref() else {
        ui.canvas_scroll = 0;
        ui.canvas_block_layouts.clear();
        ui.canvas_link_hits.clear();
        draw_empty_page_welcome(frame, content_area, app, ui);
        return;
    };

    if ui
        .inline_editor
        .as_ref()
        .is_some_and(|ed| ed.page_id == detail.page.id)
    {
        ui.canvas_block_layouts.clear();
        ui.canvas_link_hits.clear();
        draw_inline_page_editor(frame, area, content_area, &theme, ui, hitmap);
        return;
    }

    let has_active_block_editor = ui
        .block_editor
        .as_ref()
        .is_some_and(|b| b.page_id == detail.page.id);
    let scene = resolve_page_canvas_scene(
        app,
        detail,
        ui,
        &theme,
        content_area.width,
        has_active_block_editor,
    );
    let total_lines = scene.total_lines();
    let selected_idx = ui
        .selected_block
        .min(scene.visible_blocks.len().saturating_sub(1));
    let selected_line_range = if let Some(ref active) = scene.active_block_edit {
        scene.block_range_for(active.visible_idx)
    } else if !scene.visible_blocks.is_empty() {
        scene.block_range_for(selected_idx)
    } else {
        None
    };

    if ui.canvas_follow_selected {
        apply_canvas_follow_selected(
            ui,
            &scene,
            selected_line_range,
            content_area.height as usize,
        );
    }

    // Compute and clamp viewport scroll in-place so ScrollBottom / wheel down never outruns content
    let max_scroll = total_lines.saturating_sub(content_area.height as usize);
    let scroll = (ui.canvas_scroll as usize).min(max_scroll);
    ui.canvas_scroll = scroll as u16;

    // Viewport-only selection overlay: fetch/render ONLY the single selected block when visible,
    // without ever invalidating `PageCanvasScene` or sibling block caches on scroll/hover/focus.
    let selected_overlay = if ui.focus == Focus::Canvas && !has_active_block_editor {
        resolve_selected_overlay(
            ui,
            &scene,
            selected_idx,
            selected_line_range,
            scroll,
            content_area,
            &theme,
        )
    } else {
        None
    };

    render_canvas_viewport_lines(
        frame,
        &scene,
        selected_overlay.as_ref(),
        scroll,
        content_area,
        ui,
        hitmap,
    );
    sync_active_block_editor_geometry(&scene, ui, content_area, scroll);

    if total_lines > content_area.height as usize && area.width >= 4 {
        draw_canvas_scrollbar(
            frame,
            area,
            content_area.height as usize,
            total_lines,
            scroll,
            &theme,
            hitmap,
        );
    }
}

fn resolve_content_area(area: Rect, page_width: PageWidthMode) -> Rect {
    // Centered Editorial Measure (~88 cols) vs Full Width
    match page_width {
        PageWidthMode::Centered if area.width > EDITORIAL_MAX_COLS + 4 => {
            let pad = (area.width - EDITORIAL_MAX_COLS) / 2;
            Rect::new(area.x + pad, area.y, EDITORIAL_MAX_COLS, area.height)
        }
        _ => Rect::new(
            area.x + 2,
            area.y,
            area.width.saturating_sub(4).max(1),
            area.height,
        ),
    }
}

fn resolve_page_canvas_scene(
    app: &AppState,
    detail: &NotionPageDetail,
    ui: &mut UiState,
    theme: &Theme,
    content_width: u16,
    has_active_block_editor: bool,
) -> Arc<PageCanvasScene> {
    if has_active_block_editor {
        ui.canvas_scene_cache = None;
        return Arc::new(build_page_canvas_scene(
            app,
            detail,
            ui,
            theme,
            content_width,
        ));
    }

    let cache_key = PageCanvasCacheKey::from_state(app, detail, ui, theme, content_width);
    if let Some(hit) = ui
        .canvas_scene_cache
        .as_ref()
        .filter(|c| c.key == cache_key)
        .map(|c| Arc::clone(&c.scene))
    {
        return hit;
    }

    let built = Arc::new(build_page_canvas_scene(
        app,
        detail,
        ui,
        theme,
        content_width,
    ));
    ui.canvas_scene_cache = Some(PageCanvasSceneCache {
        key: cache_key,
        scene: Arc::clone(&built),
    });
    built
}

fn apply_canvas_follow_selected(
    ui: &mut UiState,
    scene: &PageCanvasScene,
    selected_line_range: Option<(usize, usize)>,
    view_h: usize,
) {
    // Keep the selected block (or active block-editor cursor line) visible when navigating
    // with keyboard, while allowing MouseScroll to roam freely.
    let mut desired_scroll = ui.canvas_scroll as usize;
    if let Some(ref active) = scene.active_block_edit {
        let cursor_line = active.text_start_line.saturating_add(active.cursor_row);
        if cursor_line < desired_scroll {
            desired_scroll = cursor_line;
        } else if cursor_line >= desired_scroll.saturating_add(view_h) {
            desired_scroll = cursor_line.saturating_add(1).saturating_sub(view_h);
        }
        ui.canvas_scroll = desired_scroll.min(u16::MAX as usize) as u16;
    } else if let Some((sel_start, sel_end)) = selected_line_range {
        if sel_start < desired_scroll {
            desired_scroll = sel_start;
        } else if sel_end >= desired_scroll.saturating_add(view_h) {
            desired_scroll = sel_end.saturating_add(1).saturating_sub(view_h);
        }
        ui.canvas_scroll = desired_scroll.min(u16::MAX as usize) as u16;
    }
    ui.canvas_follow_selected = false;
}

fn resolve_selected_overlay(
    ui: &UiState,
    scene: &PageCanvasScene,
    selected_idx: usize,
    selected_line_range: Option<(usize, usize)>,
    scroll: usize,
    content_area: Rect,
    theme: &Theme,
) -> Option<(usize, Arc<[RenderedCanvasLine]>)> {
    let view_end = scroll.saturating_add(content_area.height as usize);
    selected_line_range
        .filter(|&(start, end)| end >= scroll && start < view_end)
        .and_then(|_| {
            let vblk = scene.visible_blocks.get(selected_idx)?;
            let rendered = render_block_cached(
                vblk,
                true,
                content_area.width as usize,
                ui,
                theme,
                scene.theme_sig,
            );
            Some((selected_idx, rendered.lines))
        })
}

fn render_canvas_viewport_lines(
    frame: &mut Frame,
    scene: &PageCanvasScene,
    selected_overlay: Option<&(usize, Arc<[RenderedCanvasLine]>)>,
    scroll: usize,
    content_area: Rect,
    ui: &mut UiState,
    hitmap: &mut HitMap,
) {
    let view_h = content_area.height as usize;
    // Record screen geometry of visible blocks & inline links for direct click-to-edit and link clicks,
    // slicing only the viewport in O(log S + view_h) via `prefix_sums` binary search.
    ui.canvas_block_layouts.clear();
    ui.canvas_link_hits.clear();
    scene.collect_visible_block_layouts(scroll, view_h, content_area, &mut ui.canvas_block_layouts);

    scene.for_each_visible_line(
        scroll,
        view_h,
        |line_idx, seg_block_idx, local_idx, base| {
            let row_offset = line_idx - scroll;
            let y = content_area.y + row_offset as u16;
            let row_rect = Rect::new(content_area.x, y, content_area.width, 1);
            let rendered = match (seg_block_idx, selected_overlay) {
                (Some(b_idx), Some((sel_idx, overlay_lines))) if b_idx == *sel_idx => {
                    overlay_lines.get(local_idx).unwrap_or(base)
                }
                _ => base,
            };
            let remap = |hit: HitTarget| match seg_block_idx {
                Some(b_idx) => remap_hit_target_block_idx(hit, b_idx),
                None => hit,
            };
            frame.render_widget(Paragraph::new(rendered.line.clone()), row_rect);
            if let Some(hit) = rendered.target {
                hitmap.add_line(content_area.x, y, content_area.width, remap(hit));
            }
            for &(rel_x, w, hit) in &rendered.inline_hits {
                if rel_x < content_area.width {
                    let clamped_w = w.min(content_area.width.saturating_sub(rel_x));
                    if clamped_w > 0 {
                        hitmap.add_line(
                            content_area.x.saturating_add(rel_x),
                            y,
                            clamped_w,
                            remap(hit),
                        );
                    }
                }
            }
            for &(rel_x, w, ref url) in &rendered.inline_links {
                if rel_x < content_area.width {
                    let clamped_w = w.min(content_area.width.saturating_sub(rel_x));
                    if clamped_w > 0 {
                        ui.canvas_link_hits.push(CanvasLinkHit {
                            rect: Rect::new(content_area.x.saturating_add(rel_x), y, clamped_w, 1),
                            url: url.clone(),
                        });
                    }
                }
            }
        },
    );
}

fn sync_active_block_editor_geometry(
    scene: &PageCanvasScene,
    ui: &mut UiState,
    content_area: Rect,
    scroll: usize,
) {
    let view_end = scroll.saturating_add(content_area.height as usize);
    // Update active in-place block editor screen geometry and expose exact hardware terminal cursor.
    if let (Some(ref active), Some(bed)) = (&scene.active_block_edit, ui.block_editor.as_mut()) {
        bed.last_text_x = content_area.x.saturating_add(active.prefix_w);
        bed.last_first_screen_row = content_area
            .y
            .saturating_add(active.text_start_line.saturating_sub(scroll) as u16);
        bed.last_screen_rows = active.total_text_rows;
        bed.last_wrap_width = active.wrap_w;
        bed.last_visual_lines = active.visual_lines.clone();
        bed.last_cursor_visual_row = active.cursor_row;

        let cursor_line_idx = active.text_start_line.saturating_add(active.cursor_row);
        if ui.focus == Focus::Canvas && cursor_line_idx >= scroll && cursor_line_idx < view_end {
            let cy = content_area
                .y
                .saturating_add((cursor_line_idx - scroll) as u16)
                .min(content_area.bottom().saturating_sub(1));
            let cx = content_area
                .x
                .saturating_add(active.prefix_w)
                .saturating_add(active.cursor_col as u16)
                .min(content_area.right().saturating_sub(1));
            ui.cursor_pos = Some((cx, cy));
        }
    }
}

fn draw_canvas_scrollbar(
    frame: &mut Frame,
    area: Rect,
    content_h: usize,
    total_lines: usize,
    scroll: usize,
    theme: &Theme,
    hitmap: &mut HitMap,
) {
    let max_scroll = total_lines.saturating_sub(content_h);
    let mut sb_state = ScrollbarState::new(max_scroll.saturating_add(1))
        .position(scroll)
        .viewport_content_length(content_h);
    let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
        .begin_symbol(None)
        .end_symbol(None)
        .track_symbol(Some("│"))
        .thumb_symbol("┃")
        .track_style(Style::default().fg(theme.divider).bg(theme.bg_canvas))
        .thumb_style(Style::default().fg(theme.fg_muted).bg(theme.bg_canvas));
    frame.render_stateful_widget(scrollbar, area, &mut sb_state);
    let track = Rect::new(area.right().saturating_sub(1), area.y, 1, area.height);
    let geom = ScrollbarGeom::new(track, total_lines, content_h, scroll);
    hitmap.add(
        track,
        HitTarget::Scrollbar {
            id: ScrollId::Canvas,
            geom,
        },
    );
}

fn draw_empty_page_welcome(frame: &mut Frame, area: Rect, app: &AppState, ui: &UiState) {
    let theme = &ui.theme;
    let (doc, bullet, dash) = if ui.icons.is_ascii() {
        (ui.icons.doc, "*", "-")
    } else {
        ("📄", "•", "—")
    };
    let intro = if app.sync_summary == NOT_SIGNED_IN_SUMMARY {
        "Not signed in. Run `notion login` in a terminal."
    } else {
        "Select a page or database from the Workspace sidebar, or press:"
    };
    let lines = vec![
        Line::from(""),
        Line::from(Span::styled(
            format!("{doc}  Welcome to @bitefoundry/notion"),
            Style::default()
                .fg(theme.fg_primary)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled(intro, theme.muted_style())),
        Line::from(format!(
            "  {bullet} Ctrl+K / Ctrl+P  {dash} Quick Find & Command Palette"
        )),
        Line::from(format!(
            "  {bullet} Ctrl+S           {dash} Switch Notion Workspace"
        )),
        Line::from(format!(
            "  {bullet} Ctrl+R           {dash} Sync Workspace from Notion API"
        )),
        Line::from(format!(
            "  {bullet} ?                {dash} View all keyboard shortcuts"
        )),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}
