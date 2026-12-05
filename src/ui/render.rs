//! Top-level TUI frame renderer: breadcrumb bar, collapsible sidebar, adaptive
//! Page / Database canvas, status bar, and overlay stack.

use std::time::Instant;

use bitefoundry_tui_chrome::{render_which_key_for_leader, WHICH_KEY_TIMEOUT};
use bitefoundry_tui_mouse::{divider_hit_rect, render_drag_drop_overlay};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame,
};
use unicode_width::UnicodeWidthStr;

use crate::models::DatabaseViewMode;
use crate::ui::{
    action::{leader_title, NotionActionScope, NOTION_ACTIONS},
    app::{AppState, CanvasView, Focus, NarrowPane, UiState},
    hitmap::{ButtonId, DividerId, HitMap, HitTarget, ScrollId},
    nav_pane, notion_view, theme,
    toast::ToastKind,
};

pub fn draw(frame: &mut Frame, app: &mut AppState, ui: &mut UiState) -> Option<(u16, u16)> {
    let area = frame.area();
    ui.term_width = area.width;
    ui.term_height = area.height;
    ui.pending_pixel_graphics.clear();
    ui.cursor_pos = None;

    let mut hitmap = HitMap::new();
    hitmap.add(area, HitTarget::Pane(ui.focus));
    let theme = ui.theme.clone();

    frame.render_widget(
        Block::default()
            .borders(Borders::NONE)
            .style(Style::default().bg(theme.bg_canvas).fg(theme.fg_primary)),
        area,
    );

    if area.width < 12 || area.height < 4 {
        let status = Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1);
        draw_status_bar(frame, status, app, ui, &mut hitmap);
        ui.hitmap = hitmap;
        return None;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // Minimal Notion Top Breadcrumb Bar
            Constraint::Min(3),    // Sidebar + Main Canvas
            Constraint::Length(1), // Subtle Footer Status Bar
        ])
        .split(area);
    let top_bar = rows[0];
    let body = rows[1];
    let status = rows[2];

    notion_view::draw_breadcrumb_bar(frame, top_bar, app, ui, &mut hitmap);

    if ui.zoomed_pane == Some(Focus::Canvas) {
        notion_view::draw(frame, body, app, ui, &mut hitmap);
    } else if area.width < 80 {
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(2)])
            .split(body);
        draw_narrow_bar(frame, split[0], ui, &mut hitmap);
        match ui.narrow_pane {
            NarrowPane::Sidebar => nav_pane::draw(frame, split[1], app, ui, &mut hitmap),
            NarrowPane::Canvas => notion_view::draw(frame, split[1], app, ui, &mut hitmap),
        }
    } else if ui.show_sidebar {
        let default_nav_w = if area.width >= 120 { 28 } else { 24 };
        let max_nav_w = area.width.saturating_sub(37).max(16);
        let nav_w = ui
            .sidebar_width_override
            .map(|w| w.clamp(16, max_nav_w))
            .unwrap_or(default_nav_w);
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(nav_w),
                Constraint::Length(1),
                Constraint::Min(36),
            ])
            .split(body);
        nav_pane::draw(frame, cols[0], app, ui, &mut hitmap);
        let mut divider_hit = divider_hit_rect(cols[1].x, cols[1].y, cols[1].height, 1);
        let sidebar_has_sb = matches!(
            hitmap.hit(cols[0].y, cols[0].right().saturating_sub(1)),
            Some(HitTarget::Scrollbar {
                id: ScrollId::Sidebar,
                ..
            })
        );
        if sidebar_has_sb && divider_hit.x < cols[1].x && divider_hit.width > 1 {
            divider_hit.x = divider_hit.x.saturating_add(1);
            divider_hit.width = divider_hit.width.saturating_sub(1);
        }
        let divider_active = ui.divider_drag.active_id() == Some(DividerId::Sidebar)
            || ui.hover.is_hovered(divider_hit);
        let divider_glyph = if ui.icons.is_ascii() { "|" } else { "│" };
        let show_divider =
            divider_active || !theme.supports_tonal_surfaces() || ui.icons.is_ascii();
        if show_divider {
            draw_vertical_divider(frame, cols[1], &theme, divider_active, divider_glyph);
        }
        notion_view::draw(frame, cols[2], app, ui, &mut hitmap);
        hitmap.add(divider_hit, HitTarget::PaneDivider(DividerId::Sidebar));
    } else {
        notion_view::draw(frame, body, app, ui, &mut hitmap);
    }

    draw_status_bar(frame, status, app, ui, &mut hitmap);

    if ui.overlays.is_empty() && ui.item_drag.is_active() {
        let accent_style = Style::default()
            .bg(theme.bg_selected)
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD);
        let ghost_style = Style::default()
            .bg(theme.bg_elevated)
            .fg(theme.fg_primary)
            .add_modifier(Modifier::BOLD);
        let invalid_style = Style::default()
            .bg(theme.bg_elevated)
            .fg(theme.error)
            .add_modifier(Modifier::BOLD);
        render_drag_drop_overlay(
            frame.buffer_mut(),
            &ui.item_drag,
            accent_style,
            ghost_style,
            invalid_style,
        );
    }

    if ui.overlays.is_empty() {
        if let Some(leader) = ui.leader {
            if !leader.is_expired(Instant::now(), WHICH_KEY_TIMEOUT) {
                let scope = NotionActionScope::from_state(ui.focus(), app.active_view);
                let title = leader_title(leader.leader);
                let _ = render_which_key_for_leader(
                    frame.buffer_mut(),
                    body,
                    &NOTION_ACTIONS,
                    leader.leader,
                    scope,
                    title,
                    &ui.theme.styles,
                );
            }
        }
    }

    // Render overlay stack bottom-to-top
    let mut overlays = std::mem::take(&mut ui.overlays);
    if !overlays.is_empty() {
        // Active overlay owns focus & terminal cursor instead of inline canvas editor
        ui.cursor_pos = None;
        let last_idx = overlays.len().saturating_sub(1);
        for (idx, ov) in overlays.iter_mut().enumerate() {
            // Isolate modal hit-testing: clear underlying workspace / lower-overlay targets
            // and register a full-frame backdrop so clicks outside the active modal cleanly
            // dismiss it and NEVER click through to underlying buttons (`EditExternal`, etc.).
            hitmap.clear();
            hitmap.add(area, HitTarget::OverlayBackdrop);
            ui.pending_pixel_graphics.clear();
            let needs_scrim = !matches!(
                ov,
                crate::ui::overlays::Overlay::ContextMenu(_)
                    | crate::ui::overlays::Overlay::ThemePicker(_)
                    | crate::ui::overlays::Overlay::Confirm(_)
                    | crate::ui::overlays::Overlay::Help(_)
                    | crate::ui::overlays::Overlay::PathInput(_)
            );
            if needs_scrim && idx == last_idx {
                bitefoundry_tui_chrome::apply_backdrop_scrim(
                    frame.buffer_mut(),
                    area,
                    ui.theme.tokens(),
                );
            }
            if let Some(pos) = ov.draw(frame, area, app, ui, &mut hitmap) {
                ui.cursor_pos = Some(pos);
            }
        }
    }
    ui.overlays = overlays;

    ui.hitmap = hitmap;
    // Last visual pass: snapshot the selected pane's rows and highlight the drag selection.
    let sel_scroll = ui
        .drag_selection
        .pane()
        .map_or(0, |p| ui.selection_scroll(p));
    ui.drag_selection
        .record_and_highlight(frame.buffer_mut(), sel_scroll, Style::default());

    if let Some((cx, cy)) = ui.cursor_pos {
        frame.set_cursor_position((cx, cy));
    }
    ui.cursor_pos
}

/// Clickable target for a left status-bar hint (same action as its key).
fn status_hint_target(hint: &str) -> Option<HitTarget> {
    let btn = match hint {
        "1 Table" => return Some(HitTarget::DbViewTab(DatabaseViewMode::Table)),
        "2 Board" => return Some(HitTarget::DbViewTab(DatabaseViewMode::Board)),
        "3 List" => return Some(HitTarget::DbViewTab(DatabaseViewMode::List)),
        "[z] Unzoom" => ButtonId::ToggleZoom,
        "Ctrl+M Src" => ButtonId::ToggleEditorMode,
        "a Append" => ButtonId::QuickAppend,
        "e Full Edit" => ButtonId::EditPage,
        "n New" => ButtonId::NewChildPage,
        "C Comments" => ButtonId::ToggleComments,
        "Ctrl+K Find" => ButtonId::CommandPalette,
        "? Help" => ButtonId::Help,
        "f Filter" => ButtonId::DbFilter,
        "s Sort" => ButtonId::DbSort,
        _ => return None,
    };
    Some(HitTarget::Button(btn))
}

fn draw_vertical_divider(
    frame: &mut Frame,
    area: Rect,
    theme: &theme::Theme,
    highlighted: bool,
    glyph: &'static str,
) {
    let fg = if highlighted {
        theme.accent
    } else {
        theme.border
    };
    let lines: Vec<Line<'static>> = (0..area.height)
        .map(|_| Line::from(Span::styled(glyph, Style::default().fg(fg))))
        .collect();
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(theme.bg_canvas)),
        area,
    );
}

fn draw_narrow_bar(frame: &mut Frame, area: Rect, ui: &UiState, hitmap: &mut HitMap) {
    let theme = &ui.theme;
    let bar_bg = theme.bar_surface_bg();
    let tonal = theme.supports_tonal_surfaces() && !ui.icons.is_ascii();
    let pills = if tonal {
        [
            (" Sidebar ", NarrowPane::Sidebar, ButtonId::NarrowSidebar),
            (" Canvas ", NarrowPane::Canvas, ButtonId::NarrowCanvas),
        ]
    } else {
        [
            (" [Sidebar] ", NarrowPane::Sidebar, ButtonId::NarrowSidebar),
            (" [Canvas] ", NarrowPane::Canvas, ButtonId::NarrowCanvas),
        ]
    };
    let mut x = area.x;
    let mut spans = Vec::new();
    for (label, pane, btn) in pills {
        let active = ui.narrow_pane == pane;
        let style = if active {
            theme.selection().add_modifier(Modifier::BOLD)
        } else {
            Style::default().bg(bar_bg).fg(theme.fg_muted)
        };
        let w = (label.width() as u16).min(area.right().saturating_sub(x));
        if w == 0 {
            break;
        }
        spans.push(Span::styled(label, style));
        hitmap.add_line(x, area.y, w, HitTarget::Button(btn));
        x = x.saturating_add(w);
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(bar_bg)),
        area,
    );
}

fn draw_status_bar(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    ui: &UiState,
    hitmap: &mut HitMap,
) {
    let theme = &ui.theme;
    let bg = theme.bar_surface_bg();
    let is_ascii = ui.icons.is_ascii();
    let tonal = theme.supports_tonal_surfaces() && !is_ascii;

    let mut right_pills: Vec<(&'static str, ButtonId)> = Vec::with_capacity(5);
    if area.width >= 85 && ui.is_zoomed() && ui.focus() != Focus::Overlay {
        right_pills.push((" [z] Unzoom ", ButtonId::ToggleZoom));
    }
    if area.width >= 68 && !ui.hover.capture_enabled {
        right_pills.push((" [Mouse: OFF] ", ButtonId::ToggleMouseCapture));
    }
    if area.width >= 68 {
        right_pills.push((" Ctrl+K Cmd ", ButtonId::CommandPalette));
    }
    if area.width >= 85 {
        right_pills.push((" Ctrl+S WS ", ButtonId::WorkspaceSwitcher));
    }
    let settings_label = if area.width < 68 {
        " [,] "
    } else {
        " , Settings "
    };
    right_pills.push((settings_label, ButtonId::Settings));
    let right_w: u16 = right_pills.iter().map(|(l, _)| l.width() as u16).sum();
    let left_w = area.width.saturating_sub(right_w);

    let mut left_spans: Vec<Span<'static>> = Vec::new();
    if let Some(toast) = ui.toasts.latest() {
        let fg = match toast.level {
            ToastKind::Info => theme.accent_soft,
            ToastKind::Success => theme.success,
            ToastKind::Warning => theme.warning,
            ToastKind::Error => theme.error,
        };
        let label = format!(" {} ", toast.message);
        let label = if is_ascii {
            label.replace('—', "-")
        } else {
            label
        };
        left_spans.push(Span::styled(
            label,
            Style::default().bg(bg).fg(fg).add_modifier(Modifier::BOLD),
        ));
    } else if let Some(task) = ui.tasks.first_running() {
        let spin = ui.icons.spinner_frame(ui.spinner_tick);
        left_spans.push(Span::styled(
            format!(" {spin} {}... ", task.label),
            Style::default().bg(bg).fg(theme.accent_soft),
        ));
    } else {
        let spin = if app.syncing || ui.poll_retrying {
            format!("{} ", ui.icons.spinner_frame(ui.spinner_tick))
        } else {
            String::new()
        };
        let focus_tag = match ui.focus {
            Focus::Sidebar => "Sidebar",
            Focus::Canvas if ui.inline_editor.is_some() || ui.block_editor.is_some() => "Editing",
            Focus::Canvas if app.active_view == CanvasView::Database => "Database",
            Focus::Canvas => "Page",
            Focus::Comments => "Comments",
            Focus::Overlay => "Overlay",
        };
        let zoomed = ui.is_zoomed() && ui.focus() != Focus::Overlay;
        let badge = if zoomed {
            if is_ascii {
                format!(" {spin}{} [{focus_tag} ZOOM] ", ui.icons.zoom)
            } else if tonal {
                format!(" {spin}{} {focus_tag}·ZOOM ", ui.icons.zoom)
            } else {
                format!(" {spin}{} [{focus_tag}·ZOOM] ", ui.icons.zoom)
            }
        } else if tonal {
            format!(" {spin}{focus_tag} ")
        } else {
            format!(" {spin}[{focus_tag}] ")
        };
        let raw_hints = if ui.block_editor.is_some() {
            "Enter New Block · Shift+Enter Newline · ↑/↓ Prev/Next Block · Ctrl+M Src · Ctrl+S Save · Esc Done"
        } else if ui.inline_editor.is_some() {
            "Ctrl+M Render · Ctrl+S Save · Esc Done/Discard · Ctrl+Z/Y Undo/Redo · Ctrl+V Paste · Ctrl+E $EDITOR"
        } else {
            match app.active_view {
                CanvasView::Page => {
                    "Click/Enter Edit Block · Ctrl+M Src · a Append · e Full Edit · n New · C Comments · Ctrl+K Find · ? Help"
                }
                CanvasView::Database => {
                    "1 Table · 2 Board · 3 List · f Filter · s Sort · m Move · n New · Ctrl+K Find"
                }
            }
        };
        let ascii_hints;
        let raw_hints = if is_ascii {
            ascii_hints = raw_hints.replace("↑/↓", "Up/Down");
            ascii_hints.as_str()
        } else {
            raw_hints
        };
        let gap_w = usize::from(tonal);
        let mut remaining = usize::from(left_w).saturating_sub(badge.width() + gap_w);
        let mut hints = String::new();
        let mut hint_x = area.x.saturating_add((badge.width() + gap_w) as u16);
        for hint in zoomed
            .then_some("[z] Unzoom")
            .into_iter()
            .chain(raw_hints.split(" · "))
        {
            let sep = if hints.is_empty() {
                ""
            } else if is_ascii {
                " | "
            } else {
                " · "
            };
            let width = sep.width() + hint.width();
            if width > remaining {
                break;
            }
            if let Some(target) = status_hint_target(hint) {
                let x = hint_x.saturating_add(sep.width() as u16);
                hitmap.add_line(x, area.y, hint.width() as u16, target);
            }
            hint_x = hint_x.saturating_add(width as u16);
            hints.push_str(sep);
            hints.push_str(hint);
            remaining -= width;
        }
        let badge_style = if tonal {
            theme.surface_keycap_style(false)
        } else {
            Style::default()
                .bg(bg)
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        };
        left_spans.push(Span::styled(badge, badge_style));
        if tonal && !hints.is_empty() {
            left_spans.push(Span::styled(" ", Style::default().bg(bg)));
        }
        left_spans.push(Span::styled(
            hints,
            Style::default().bg(bg).fg(theme.fg_muted),
        ));
    }

    frame.render_widget(
        Paragraph::new(Line::from(left_spans)).style(Style::default().bg(bg)),
        Rect::new(area.x, area.y, left_w, 1),
    );

    let mut rx = area.x.saturating_add(left_w);
    for (label, btn) in right_pills {
        let w = (label.width() as u16).min(area.right().saturating_sub(rx));
        if w == 0 {
            break;
        }
        frame.render_widget(
            Paragraph::new(Span::styled(
                label,
                Style::default().bg(bg).fg(theme.fg_muted),
            )),
            Rect::new(rx, area.y, w, 1),
        );
        hitmap.add_line(rx, area.y, w, HitTarget::Button(btn));
        rx = rx.saturating_add(w);
    }
}
