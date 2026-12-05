//! Iconic Notion Left Workspace Sidebar (`src/ui/nav_pane.rs`):
//! - ★ Favorites
//! - Workspace hierarchical collapsible tree (`▸`/`▾`, emoji/type icons, indent guides)
//! - Databases quick section
//! - Recent / Trash

use bitefoundry_tui_chrome::selection_offset as follow_selection_offset;
use bitefoundry_tui_mouse::{render_scrollbar, ScrollbarGeom, ScrollbarStyle};
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame,
};

use crate::models::NOT_SIGNED_IN_SUMMARY;
use crate::ui::{
    app::{AppState, CanvasView, Focus, UiState},
    hitmap::{HitMap, HitTarget, ScrollId},
};

/// Deepest indentation level drawn in the sidebar. Deeper pages keep rendering at this indent
/// (the tree itself is listed much deeper) so their labels never get pushed out of a narrow pane.
pub const SIDEBAR_MAX_INDENT_LEVEL: usize = 6;

/// Visual indent level for a sidebar tree depth; also positions the `SidebarToggle` arrow hit.
pub fn sidebar_indent_level(depth: usize) -> usize {
    depth.min(SIDEBAR_MAX_INDENT_LEVEL)
}

pub use crate::ui::chrome::selection_offset;

pub fn draw(frame: &mut Frame, area: Rect, app: &AppState, ui: &mut UiState, hitmap: &mut HitMap) {
    let theme = &ui.theme;
    let focused = ui.focus == Focus::Sidebar;

    hitmap.add(area, HitTarget::Pane(Focus::Sidebar));

    let sidebar_bg = theme.sidebar_surface_bg();
    frame.render_widget(
        Block::default()
            .borders(Borders::NONE)
            .style(Style::default().bg(sidebar_bg).fg(theme.fg_primary)),
        area,
    );

    if area.width < 6 || area.height < 2 {
        return;
    }

    let items = app.sidebar_items_cached(ui);
    let signed_out = app.sync_summary == NOT_SIGNED_IN_SUMMARY;
    if items.is_empty() || (signed_out && items.iter().all(|item| item.is_section_header)) {
        ui.sidebar_scroll = 0;
        let message = if signed_out {
            "  (Not signed in)"
        } else {
            "  (Syncing workspace...)"
        };
        frame.render_widget(
            Paragraph::new(Span::styled(message, theme.muted_style()))
                .style(Style::default().bg(sidebar_bg)),
            Rect::new(area.x, area.y + 1, area.width, 1),
        );
        return;
    }

    let visible_rows = area.height as usize;
    let raw_selected = ui.sidebar_selected.min(items.len().saturating_sub(1));
    let selected = if items[raw_selected].is_section_header {
        ((raw_selected + 1)..items.len())
            .find(|&i| !items[i].is_section_header)
            .or_else(|| {
                (0..raw_selected)
                    .rev()
                    .find(|&i| !items[i].is_section_header)
            })
            .unwrap_or(raw_selected)
    } else {
        raw_selected
    };
    let offset = if ui.sidebar_follow_selected {
        follow_selection_offset(selected, items.len(), visible_rows, ui.sidebar_scroll)
    } else {
        ui.sidebar_scroll
            .min(items.len().saturating_sub(visible_rows))
    };
    ui.sidebar_scroll = offset;
    let show_scrollbar = items.len() > visible_rows && area.width >= 8;
    let content_w = if show_scrollbar {
        area.width.saturating_sub(1)
    } else {
        area.width
    };

    for (row_idx, item) in items.iter().skip(offset).take(visible_rows).enumerate() {
        let idx = offset + row_idx;
        let y = area.y + row_idx as u16;
        let row_rect = Rect::new(area.x, y, content_w, 1);

        if item.is_section_header {
            let header = if item.icon.is_empty() {
                format!("  {}", item.label)
            } else if ui.icons.is_ascii() && !item.icon.is_ascii() {
                format!("  * {}", item.label)
            } else {
                format!("  {} {}", item.icon, item.label)
            };
            frame.render_widget(
                Paragraph::new(Span::styled(
                    crate::ui::chrome::truncate_width(&header, content_w as usize),
                    theme.muted_style().add_modifier(Modifier::BOLD),
                ))
                .style(Style::default().bg(theme.bg_sidebar)),
                row_rect,
            );
            if item.id == "__sec_workspace" {
                hitmap.add_line(area.x, y, content_w, HitTarget::SidebarWorkspaceRoot);
            }
            continue;
        }

        let is_active_open = match app.active_view {
            CanvasView::Page => {
                !item.is_database && app.active_page_id.as_deref() == Some(item.id.as_str())
            }
            CanvasView::Database => {
                item.is_database && app.active_database_id.as_deref() == Some(item.id.as_str())
            }
        };
        let is_sel = focused && idx == selected;

        let indent_level = sidebar_indent_level(item.depth);
        let indent = "  ".repeat(indent_level);
        let is_ascii = ui.icons.is_ascii();
        let arrow = if item.collapsible {
            if item.collapsed {
                format!("{} ", ui.icons.chevron_right)
            } else {
                format!("{} ", ui.icons.chevron_down)
            }
        } else if item.depth > 0 {
            if is_ascii {
                "|-".to_string()
            } else {
                "└ ".to_string()
            }
        } else {
            "  ".to_string()
        };

        let fav_suffix = if item.is_favorite {
            if is_ascii {
                " *"
            } else {
                " ★"
            }
        } else {
            ""
        };
        let icon_str: &str = if is_ascii && !item.icon.is_ascii() {
            if item.is_database {
                "[DB]"
            } else {
                ui.icons.doc
            }
        } else {
            item.icon.as_str()
        };
        let prefix = format!(" {indent}{arrow}{icon_str} ");
        let label_budget = (content_w as usize)
            .saturating_sub(
                unicode_width::UnicodeWidthStr::width(prefix.as_str()) + fav_suffix.len() + 1,
            )
            .max(4);
        let text = format!(
            "{prefix}{}{fav_suffix}",
            crate::ui::chrome::truncate_width(&item.label, label_budget)
        );

        let row_style = if is_sel {
            theme
                .selection()
                .fg(theme.fg_primary)
                .add_modifier(Modifier::BOLD)
        } else if is_active_open {
            Style::default()
                .bg(theme.bg_elevated)
                .fg(theme.accent_soft)
                .add_modifier(Modifier::BOLD)
        } else if item.archived {
            Style::default()
                .bg(theme.bg_sidebar)
                .fg(theme.fg_muted)
                .add_modifier(Modifier::DIM)
        } else {
            Style::default().bg(theme.bg_sidebar).fg(theme.fg_secondary)
        };

        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(text, row_style))).style(row_style),
            row_rect,
        );
        hitmap.add_line(area.x, y, content_w, HitTarget::SidebarRow(idx));
        if item.collapsible {
            let arrow_offset = (indent_level as u16).saturating_mul(2);
            let arrow_x = area.x.saturating_add(arrow_offset);
            let arrow_w = 3u16.min(content_w.saturating_sub(arrow_offset));
            if arrow_w > 0 {
                hitmap.add_line(arrow_x, y, arrow_w, HitTarget::SidebarToggle(idx));
            }
        }
    }

    if show_scrollbar {
        let track = Rect::new(area.right().saturating_sub(1), area.y, 1, area.height);
        let geom = ScrollbarGeom::new(track, items.len(), visible_rows, offset);
        render_scrollbar(
            frame.buffer_mut(),
            geom,
            Style::default().fg(theme.fg_muted).bg(theme.bg_sidebar),
            Style::default().fg(theme.divider).bg(theme.bg_sidebar),
            ScrollbarStyle::TrackAndThumb,
        );
        hitmap.add(
            track,
            HitTarget::Scrollbar {
                id: ScrollId::Sidebar,
                geom,
            },
        );
    }
}
