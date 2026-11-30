use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use unicode_width::UnicodeWidthStr;

use crate::ui::{
    app::{AppState, CanvasView, UiState},
    chrome::truncate_width,
    hitmap::{ButtonId, HitMap, HitTarget},
};

/// Renders the minimal 1-line Notion top breadcrumb bar.
pub fn draw_breadcrumb_bar(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    ui: &UiState,
    hitmap: &mut HitMap,
) {
    let theme = &ui.theme;
    let bg = theme.bg_header;

    let is_ascii = ui.icons.is_ascii();
    let search_pill = " [/ Find] ".to_string();
    let cmd_pill = if is_ascii {
        " [Cmd] ".to_string()
    } else {
        " [⌘] ".to_string()
    };
    let zoom_pill = ui.is_zoomed().then(|| " [z] Unzoom ".to_string());
    let width_pill = format!(" [Width: {}] ", ui.page_width.label());
    let sync_pill = if app.syncing {
        " [Syncing...] ".to_string()
    } else {
        " [Sync] ".to_string()
    };
    let help_pill = " [? Help] ".to_string();

    let show_extra_right = area.width >= 96;
    let right_total = (width_pill.width()
        + sync_pill.width()
        + help_pill.width()
        + zoom_pill.as_ref().map_or(0, |p| p.width())
        + if show_extra_right {
            search_pill.width() + cmd_pill.width()
        } else {
            0
        }) as u16;
    let left_w = area.width.saturating_sub(right_total);

    // Left breadcrumb segments
    let mut x = area.x;
    let max_x = area.x.saturating_add(left_w);
    let mut spans: Vec<Span<'static>> = Vec::new();

    let sb_label = if is_ascii {
        if ui.show_sidebar {
            " [=]"
        } else {
            " [=+]"
        }
    } else if ui.show_sidebar {
        " [☰]"
    } else {
        " [☰+]"
    };
    let sb_w = (sb_label.width() as u16).min(max_x.saturating_sub(x));
    if sb_w > 0 {
        spans.push(Span::styled(
            sb_label,
            Style::default().bg(bg).fg(theme.fg_muted),
        ));
        hitmap.add_line(x, area.y, sb_w, HitTarget::Button(ButtonId::ToggleSidebar));
        x = x.saturating_add(sb_w);
    }

    let ws_label = format!(
        " {} {} ",
        truncate_width(&app.workspace_name, 20),
        ui.icons.chevron_down
    );
    let ws_w = (ws_label.width() as u16).min(max_x.saturating_sub(x));
    if ws_w > 0 {
        spans.push(Span::styled(
            ws_label,
            Style::default()
                .bg(bg)
                .fg(theme.fg_primary)
                .add_modifier(Modifier::BOLD),
        ));
        hitmap.add_line(
            x,
            area.y,
            ws_w,
            HitTarget::Button(ButtonId::WorkspaceSwitcher),
        );
        x = x.saturating_add(ws_w);
    }

    let crumbs = app.breadcrumb_labels();
    for (idx, crumb) in crumbs.iter().enumerate() {
        if x >= max_x {
            break;
        }
        let sep = "/ ";
        spans.push(Span::styled(
            sep,
            Style::default().bg(bg).fg(theme.fg_subtle),
        ));
        x = x.saturating_add(sep.width() as u16);

        let seg = format!("{} ", truncate_width(crumb, 20));
        let seg_w = (seg.width() as u16).min(max_x.saturating_sub(x));
        if seg_w == 0 {
            break;
        }
        spans.push(Span::styled(
            seg,
            Style::default().bg(bg).fg(theme.fg_muted),
        ));
        hitmap.add_line(x, area.y, seg_w, HitTarget::BreadcrumbSegment(idx));
        x = x.saturating_add(seg_w);
    }

    let current_title = match app.active_view {
        CanvasView::Page => app
            .active_page_detail
            .as_ref()
            .map(|d| {
                let icon = d.page.display_icon();
                let icon = if is_ascii && !icon.is_ascii() {
                    ui.icons.doc
                } else {
                    icon
                };
                format!("{icon} {}", d.page.display_title())
            })
            .unwrap_or_else(|| {
                if is_ascii {
                    format!("{} Welcome", ui.icons.doc)
                } else {
                    "📄 Welcome".to_string()
                }
            }),
        CanvasView::Database => app
            .active_database()
            .map(|d| {
                let icon = d.display_icon();
                let icon = if is_ascii && !icon.is_ascii() {
                    "[DB]"
                } else {
                    icon
                };
                format!("{icon} {}", d.display_title())
            })
            .unwrap_or_else(|| {
                if is_ascii {
                    "[DB] Database".to_string()
                } else {
                    "🗂 Database".to_string()
                }
            }),
    };
    if x < max_x {
        spans.push(Span::styled(
            "/ ",
            Style::default().bg(bg).fg(theme.fg_subtle),
        ));
        let remain = max_x.saturating_sub(x + 2) as usize;
        spans.push(Span::styled(
            truncate_width(&current_title, remain),
            Style::default()
                .bg(bg)
                .fg(theme.fg_primary)
                .add_modifier(Modifier::BOLD),
        ));
    }

    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(bg)),
        Rect::new(area.x, area.y, left_w, 1),
    );

    // Right pills: ([z] Unzoom) [/ Find] [⌘] [Width: Centered|Full] [Sync] [? Help]
    let mut rx = area.x.saturating_add(left_w);
    let mut pills = Vec::with_capacity(6);
    if let Some(zp) = zoom_pill {
        pills.push((zp, ButtonId::ToggleZoom, theme.accent));
    }
    if show_extra_right {
        pills.push((search_pill, ButtonId::Search, theme.fg_muted));
        pills.push((cmd_pill, ButtonId::CommandPalette, theme.fg_muted));
    }
    pills.push((width_pill, ButtonId::ToggleWidth, theme.fg_muted));
    pills.push((
        sync_pill,
        ButtonId::SyncNow,
        if app.syncing {
            theme.accent_soft
        } else {
            theme.fg_muted
        },
    ));
    pills.push((help_pill, ButtonId::Help, theme.fg_muted));
    for (label, btn, fg) in pills {
        let w = (label.width() as u16).min(area.right().saturating_sub(rx));
        if w == 0 {
            break;
        }
        frame.render_widget(
            Paragraph::new(Span::styled(label, Style::default().bg(bg).fg(fg))),
            Rect::new(rx, area.y, w, 1),
        );
        hitmap.add_line(rx, area.y, w, HitTarget::Button(btn));
        rx = rx.saturating_add(w);
    }
}
