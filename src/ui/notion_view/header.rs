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
    let bg = theme.bar_surface_bg();

    let is_ascii = ui.icons.is_ascii();
    let tonal = theme.supports_tonal_surfaces() && !is_ascii;
    let search_pill = if tonal {
        " / Find ".to_string()
    } else {
        " [/ Find] ".to_string()
    };
    let cmd_pill = if is_ascii {
        " [Cmd] ".to_string()
    } else if tonal {
        " ⌘ ".to_string()
    } else {
        " [⌘] ".to_string()
    };
    let zoom_pill = ui.is_zoomed().then(|| {
        if tonal {
            " z Unzoom ".to_string()
        } else {
            " [z] Unzoom ".to_string()
        }
    });
    let width_pill = if tonal {
        format!(" Width: {} ", ui.page_width.label())
    } else {
        format!(" [Width: {}] ", ui.page_width.label())
    };
    let sync_pill = if app.syncing {
        if tonal {
            " Syncing... ".to_string()
        } else {
            " [Syncing...] ".to_string()
        }
    } else if tonal {
        " Sync ".to_string()
    } else {
        " [Sync] ".to_string()
    };
    let help_pill = if tonal {
        " ? Help ".to_string()
    } else {
        " [? Help] ".to_string()
    };

    let mut pills = Vec::with_capacity(6);
    if let Some(zp) = zoom_pill.filter(|_| area.width >= 68) {
        pills.push((zp, ButtonId::ToggleZoom, theme.accent));
    }
    if area.width >= 96 {
        pills.push((search_pill, ButtonId::Search, theme.fg_muted));
        pills.push((cmd_pill, ButtonId::CommandPalette, theme.fg_muted));
    }
    if area.width >= 85 {
        pills.push((width_pill, ButtonId::ToggleWidth, theme.fg_muted));
    }
    if area.width >= 68 {
        let sync_color = if app.syncing {
            theme.accent_soft
        } else {
            theme.fg_muted
        };
        pills.push((sync_pill, ButtonId::SyncNow, sync_color));
    }
    if area.width >= 85 {
        pills.push((help_pill, ButtonId::Help, theme.fg_muted));
    }
    let right_w: u16 = pills.iter().map(|(label, _, _)| label.width() as u16).sum();
    let left_w = area.width.saturating_sub(right_w);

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
    } else if tonal {
        if ui.show_sidebar {
            " ☰ "
        } else {
            " ☰+ "
        }
    } else if ui.show_sidebar {
        " [☰]"
    } else {
        " [☰+]"
    };
    let sb_w = (sb_label.width() as u16).min(max_x.saturating_sub(x));
    if sb_w > 0 {
        let sb_style = if tonal {
            theme.surface_pill_label_style(false)
        } else {
            Style::default().bg(bg).fg(theme.fg_muted)
        };
        spans.push(Span::styled(sb_label, sb_style));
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

    let crumb_end = if area.width < 85 {
        let title_width = (current_title.width() + 2).min(usize::from(left_w / 2));
        max_x.saturating_sub(title_width as u16)
    } else {
        max_x
    };
    let crumbs = app.breadcrumb_labels();
    for (idx, crumb) in crumbs.iter().enumerate() {
        let sep = "/ ";
        let seg = format!("{} ", truncate_width(crumb, 20));
        let seg_w = seg.width() as u16;
        if seg_w + sep.width() as u16 > crumb_end.saturating_sub(x) {
            break;
        }
        spans.push(Span::styled(
            sep,
            Style::default().bg(bg).fg(theme.fg_subtle),
        ));
        x = x.saturating_add(sep.width() as u16);

        spans.push(Span::styled(
            seg,
            Style::default().bg(bg).fg(theme.fg_muted),
        ));
        hitmap.add_line(x, area.y, seg_w, HitTarget::BreadcrumbSegment(idx));
        x = x.saturating_add(seg_w);
    }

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

    let mut rx = area.x.saturating_add(left_w);
    for (idx, (label, btn, fg)) in pills.into_iter().enumerate() {
        let w = (label.width() as u16).min(area.right().saturating_sub(rx));
        if w == 0 {
            break;
        }
        let st = if tonal {
            let mut s = theme.surface_pill_label_style(false);
            if btn == ButtonId::ToggleZoom || (btn == ButtonId::SyncNow && app.syncing) {
                s = s.fg(fg);
            }
            s
        } else {
            Style::default().bg(bg).fg(fg)
        };
        frame.render_widget(
            Paragraph::new(Span::styled(label, st)),
            Rect::new(rx, area.y, w, 1),
        );
        hitmap.add_line(rx, area.y, w, HitTarget::Button(btn));
        rx = rx.saturating_add(w);
        if tonal && idx + 1 < 6 && rx < area.right() {
            // Preserve crisp bar-bg separator between adjacent pills when space allows.
            let _ = idx;
        }
    }
}
